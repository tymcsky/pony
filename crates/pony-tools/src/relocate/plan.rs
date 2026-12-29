//! Works out what the files look like after some parts of one have moved to another, with imports that fit.

use std::{collections::BTreeSet, path::Path};

use serde_json::json;

use super::circle::{self, Needs};
use crate::{
    edit::several::FileChange,
    imports::{
        self,
        bindings::{self, Binding},
        loose, mentioned, nested,
        pieces::{self, Piece},
        public,
    },
    paths, syntax,
};

pub struct Plan {
    pub changes: Vec<FileChange>,
    /// What is left for the model to do or to know.
    pub notes: Vec<String>,
}

pub struct Move<'a> {
    pub root: &'a Path,
    pub from: &'a Path,
    pub to: &'a Path,
    pub names: BTreeSet<String>,
}

/// What the two files have in them. All line ends are `\n` here.
struct Texts {
    source: String,
    target: String,
    moved: String,
}

pub fn plan(root: &Path, from: &Path, to: &Path, names: &[String]) -> Result<Plan, String> {
    let shown = |path: &Path| paths::display(root, path);
    let before = read(from).ok_or_else(|| format!("Cannot read {}.", shown(from)))?;
    let old_target = match to.exists() {
        true => Some(read(to).ok_or_else(|| format!("Cannot read {}.", shown(to)))?),
        false => None,
    };
    let source = before.replace("\r\n", "\n");
    let mut notes = Vec::new();
    let mut names: BTreeSet<String> = names.iter().cloned().collect();
    while let Some(name) = changed_too(from, &source, &names) {
        notes.push(format!(
            "{name} moved too, because this code changes it, which it cannot do with an import."
        ));
        names.insert(name);
    }
    let this = Move {
        root,
        from,
        to,
        names,
    };
    let target = old_target.as_deref().unwrap_or_default();
    let target = target.replace("\r\n", "\n");
    let was_exported = this.exported_in(&source);
    let mut texts = this.cut(&source, target)?;
    this.link(&mut texts, &source);
    this.no_circle(&texts, &source)?;
    let public = this.exported_types(&texts, &was_exported);
    let mut changes = this.follow(&public, &mut notes);
    if !was_exported.is_empty() && imports::is_script(from) {
        let list = was_exported.join(", ");
        notes.push(format!(
            "{} no longer exports {list}. The imports in the project are corrected. If others need it from there, \
             add: {}",
            shown(from),
            this.passed_on(&list, &texts.source)
        ));
    }
    let is_windows = |text: &str| text.contains("\r\n");
    let ends = |text: String, is_windows: bool| match is_windows {
        true => text.replace('\n', "\r\n"),
        false => text,
    };
    let from_is_windows = is_windows(&before);
    let to_is_windows = old_target.as_deref().map_or(from_is_windows, is_windows);
    let target = join(&texts.target, &texts.moved, gap(to));
    changes.insert(
        0,
        FileChange {
            path: to.into(),
            before: old_target,
            after: ends(target, to_is_windows),
        },
    );
    changes.insert(
        0,
        FileChange {
            path: from.into(),
            after: ends(texts.source, from_is_windows),
            before: Some(before),
        },
    );
    Ok(Plan { changes, notes })
}

impl Move<'_> {
    /// Takes the parts out of the source, if they can go without the rest.
    fn cut(&self, source: &str, target: String) -> Result<Texts, String> {
        let shown = |path: &Path| paths::display(self.root, path);
        let all = pieces::of(self.from, source).ok_or_else(|| {
            format!(
                "Nothing was moved: {} has a syntax error.",
                shown(self.from)
            )
        })?;
        let has = |piece: &&Piece| piece.names.iter().any(|name| self.names.contains(name));
        let wanted: Vec<&Piece> = all.iter().filter(has).collect();
        let found = names_of(&wanted);
        if let Some(name) = found.iter().find(|name| circle::is_own(name)) {
            return Err(format!(
                "Nothing was moved: {name} belongs to the file that it is in."
            ));
        }
        let missing: Vec<&String> = self.names.difference(&found).collect();
        if let Some(name) = missing.first() {
            return Err(format!(
                "Nothing was moved: {} does not define {name} at its top level. It defines {}.",
                shown(self.from),
                list(&names_of(&all.iter().collect::<Vec<_>>()))
            ));
        }
        if let Some(extra) = found.difference(&self.names).next() {
            return Err(format!(
                "Nothing was moved: {extra} is made in the same statement as another name, so move both."
            ));
        }
        if let Some(piece) = wanted.iter().find(|piece| piece.is_default) {
            return Err(format!(
                "Nothing was moved: {} is the default export. Do this one by hand.",
                list(&piece.names.iter().cloned().collect())
            ));
        }
        let there = pieces::of(self.to, &target)
            .ok_or_else(|| format!("Nothing was moved: {} has a syntax error.", shown(self.to)))?;
        // A model may have written a copy before it moves the code. That one gives way.
        let is_double = |piece: &&Piece| piece.names.iter().any(|name| found.contains(name));
        let doubles: Vec<&Piece> = there.iter().filter(is_double).collect();
        let is_copy = |piece: &&Piece| wanted.iter().any(|own| own.is_same(source, piece, &target));
        if let Some(other) = doubles.iter().find(|piece| !is_copy(piece)) {
            return Err(format!(
                "Nothing was moved: {} already has its own {}.",
                shown(self.to),
                list(&names_of(&[other]))
            ));
        }
        let (target, _) = pieces::cut(&target, &doubles, "");
        let listed = pieces::listed(self.from, source);
        let renamed = |(name, other): &&(String, String)| found.contains(name) && name != other;
        if let Some((name, other)) = listed.iter().find(renamed) {
            return Err(format!(
                "Nothing was moved: {name} is exported as {other}. Do this one by hand."
            ));
        }
        let (rest, moved) = pieces::cut(source, &wanted, gap(self.from));
        let changed = pieces::assigned(self.from, &rest);
        if let Some(name) = changed.intersection(&found).next() {
            let users = names_of(
                &all.iter()
                    .filter(|piece| {
                        let (_, code) = pieces::cut(source, &[piece], "");
                        !has(piece) && pieces::assigned(self.from, &code).contains(name)
                    })
                    .collect::<Vec<_>>(),
            );
            return Err(format!(
                "Nothing was moved: {name} is changed by {}, which stays. Add it to names, or leave {name} there.",
                list(&users)
            ));
        }
        let moved = self.with_loose(source, &target, moved)?;
        Ok(Texts {
            source: rest,
            target,
            moved,
        })
    }

    /// Adds imports that stand in a `try` or an `if` to the code that needs them.
    fn with_loose(&self, source: &str, target: &str, moved: String) -> Result<String, String> {
        let used = mentioned::by(self.from, &moved);
        let mut above = String::new();
        for loose in loose::of(self.from, source) {
            let Some(name) = loose.names.intersection(&used).next() else {
                continue;
            };
            let code = &source[loose.at];
            // Python can import any name, and a script only what is exported.
            if !loose.is_import && !imports::is_script(self.from) {
                continue;
            }
            let is_far = self.from.parent() != self.to.parent() && code.contains("from .");
            if !loose.is_import || is_far {
                return Err(format!(
                    "Nothing was moved: this code uses {name}, which has to stay. Do this one by hand."
                ));
            }
            if !target.contains(code) {
                above.push_str(&format!("{code}\n\n"));
            }
        }
        Ok(above + &moved)
    }

    /// Two files that need each other to start do not work.
    fn no_circle(&self, texts: &Texts, before: &str) -> Result<(), String> {
        let needs = |path: &Path, code: &str, other: &Path| -> BTreeSet<String> {
            let own = bindings::of(path, code).into_iter();
            let own = own.filter(|binding| !binding.verb.ends_with("type"));
            own.filter(|b| bindings::file_of(self.root, path, &b.source).as_deref() == Some(other))
                .map(|binding| binding.local)
                .collect()
        };
        let target = needs(self.to, &texts.target, self.from);
        // The new file may not be there yet.
        let used = mentioned::by(self.from, &texts.source);
        let source: BTreeSet<String> = used.intersection(&self.names).cloned().collect();
        if target.is_empty() || source.is_empty() {
            return Ok(());
        }
        let is_at_load = |code: &str, names: &BTreeSet<String>| {
            !mentioned::at_load(self.from, code).is_disjoint(names)
        };
        if imports::is_script(self.from)
            && !is_at_load(&texts.moved, &target)
            && !is_at_load(&texts.source, &source)
        {
            return Ok(());
        }
        let shown = |path: &Path| paths::display(self.root, path);
        let (from, to) = (shown(self.from), shown(self.to));
        let what = match Needs::of(self.from, before).whole(&self.names) {
            Some(names) => format!(
                "Move together what belongs together, with move_code and {}, or leave it all in {from}.",
                json!({"names": names, "from": from, "to": to})
            ),
            None => format!("Leave {} in {from}.", list(&self.names)),
        };
        Err(format!(
            "Nothing was moved: {to} would need {} from {from}, which needs {} from {to}, and two files that \
             import each other do not start. {what}",
            list(&target),
            list(&source)
        ))
    }

    /// Which of the names others could take from the file.
    fn exported_in(&self, source: &str) -> Vec<String> {
        if !imports::is_script(self.from) {
            let names = public::among(self.from, source, &self.names);
            return names.into_iter().collect();
        }
        let pieces = pieces::of(self.from, source).unwrap_or_default();
        let own = pieces.iter().filter(|piece| piece.is_exported);
        let mut names = names_of(&own.collect::<Vec<_>>());
        names.extend(
            pieces::listed(self.from, source)
                .into_iter()
                .map(|(name, _)| name),
        );
        self.names.intersection(&names).cloned().collect()
    }

    fn passed_on(&self, names: &str, source: &str) -> String {
        let to = self.source(self.from, self.to, &bindings::of(self.from, source));
        format!("export {{ {names} }} from \"{}\";", to.unwrap_or_default())
    }

    /// How `path` writes an import of `target`, in the way of the ones that it has.
    fn source(&self, path: &Path, target: &Path, own: &[Binding]) -> Option<String> {
        let like = own.iter().find_map(|binding| {
            let file = bindings::file_of(self.root, path, &binding.source)?;
            Some((binding.source.clone(), file))
        });
        let like = like.as_ref().map(|(source, file)| (&**source, &**file));
        bindings::source_of(self.root, path, target, like)
    }

    /// Gives both files the imports that they need now, and takes away those that only the moved code needed.
    fn link(&self, texts: &mut Texts, before: &str) {
        let own = bindings::of(self.from, before);
        let used = mentioned::by(self.from, &texts.moved);
        if self.from.parent() != self.to.parent() {
            texts.moved = nested::redirected(self.from, &texts.moved, &|binding| {
                let file = bindings::file_of(self.root, self.from, &binding.source)?;
                bindings::source_of(self.root, self.to, &file, None)
            });
        }
        texts.source = match imports::is_script(self.from) {
            true => pieces::unlisted(self.from, &texts.source, &self.names),
            false => public::without(self.from, &texts.source, &self.names),
        };
        let left = pieces::of(self.from, &texts.source).unwrap_or_default();
        let still_used = mentioned::by(self.from, &texts.source);

        // The target has these itself now.
        texts.target = bindings::without(self.to, &texts.target, &|binding| {
            self.names.contains(&binding.local)
                && bindings::file_of(self.root, self.to, &binding.source).as_deref()
                    == Some(self.from)
        });
        let mut needed: Vec<Binding> = Vec::new();
        for binding in own
            .iter()
            .filter(|b| !b.is_passed_on() && used.contains(&b.local))
        {
            let file = bindings::file_of(self.root, self.from, &binding.source);
            let source = match &file {
                Some(file) if file == self.to => continue,
                Some(file) if self.from.parent() != self.to.parent() => self
                    .source(self.to, file, &bindings::of(self.to, &texts.target))
                    .unwrap_or_else(|| binding.source.clone()),
                _ => binding.source.clone(),
            };
            needed.push(binding.from(source));
        }
        let mut shared = BTreeSet::new();
        for piece in &left {
            for name in piece.names.iter().filter(|name| used.contains(*name)) {
                let source = self.source(self.to, self.from, &self.like(texts));
                let verb = if piece.is_type {
                    "import type"
                } else {
                    "import"
                };
                needed.extend(source.map(|source| Binding::new(name, source, verb)));
                shared.insert(name.clone());
            }
        }
        for name in self.loose_names(&texts.source).intersection(&used) {
            let source = self.source(self.to, self.from, &self.like(texts));
            needed.extend(source.map(|source| Binding::new(name, source, "import")));
        }
        for binding in &needed {
            texts.target = bindings::with(self.to, &texts.target, binding, before);
        }

        texts.source = bindings::without(self.from, &texts.source, &|binding| {
            let is_unused = used.contains(&binding.local) && !still_used.contains(&binding.local);
            is_unused && !binding.is_passed_on()
        });
        let listed = pieces::listed(self.from, &texts.source);
        shared.retain(|name| !listed.iter().any(|(listed, _)| listed == name));
        texts.source = pieces::exported(self.from, &texts.source, &shared);
        let moved = pieces::of(self.from, &texts.moved).unwrap_or_default();
        for name in still_used.intersection(&self.names) {
            let is_type = |piece: &Piece| piece.is_type && piece.names.contains(name);
            let verb = match moved.iter().any(is_type) {
                true => "import type",
                false => "import",
            };
            if let Some(source) = self.source(self.from, self.to, &own) {
                let binding = Binding::new(name, source, verb);
                texts.source = bindings::with(self.from, &texts.source, &binding, before);
            }
        }
        let wanted = &self.names;
        let is_wanted =
            |name: &String| still_used.contains(name) || self.exported_in(before).contains(name);
        let public = wanted.iter().filter(|name| is_wanted(name)).cloned();
        texts.moved = pieces::exported(self.from, &texts.moved, &public.collect());
    }

    /// What the source makes in other ways than by parts, apart from imports.
    fn loose_names(&self, source: &str) -> BTreeSet<String> {
        let loose = loose::of(self.from, source).into_iter();
        let loose = loose.filter(|loose| !loose.is_import);
        loose.flat_map(|loose| loose.names).collect()
    }

    /// Imports whose style the target takes on: its own, or those of the source.
    fn like(&self, texts: &Texts) -> Vec<Binding> {
        let own = bindings::of(self.to, &texts.target);
        match own.is_empty() && self.from.parent() == self.to.parent() {
            true => bindings::of(self.from, &texts.source),
            false => own,
        }
    }

    /// Which of the names others can take, and whether each is only a type.
    fn exported_types(&self, texts: &Texts, public: &[String]) -> Vec<(String, bool)> {
        let moved = pieces::of(self.from, &texts.moved).unwrap_or_default();
        let is_type = |name: &String| {
            let mut own = moved.iter().filter(|piece| piece.names.contains(name));
            own.all(|piece| piece.is_type)
        };
        let public = public.iter();
        public.map(|name| (name.clone(), is_type(name))).collect()
    }
}

/// A name that stays in the file although the code that moves gives it another value.
fn changed_too(from: &Path, source: &str, names: &BTreeSet<String>) -> Option<String> {
    let all = pieces::of(from, source)?;
    let moves = |piece: &&Piece| piece.names.iter().any(|name| names.contains(name));
    let (wanted, left): (Vec<&Piece>, Vec<&Piece>) = all.iter().partition(moves);
    let (_, moved) = pieces::cut(source, &wanted, "");
    let changed = pieces::assigned(from, &moved);
    changed.intersection(&names_of(&left)).next().cloned()
}

pub fn read(path: &Path) -> Option<String> {
    let is_small = path.metadata().ok()?.len() <= syntax::MAX_BYTES as u64;
    is_small.then(|| std::fs::read_to_string(path).ok())?
}

fn names_of(pieces: &[&Piece]) -> BTreeSet<String> {
    let names = pieces.iter().flat_map(|piece| piece.names.iter());
    names.cloned().collect()
}

fn list(names: &BTreeSet<String>) -> String {
    match names.is_empty() {
        true => "nothing".into(),
        false => names.iter().cloned().collect::<Vec<_>>().join(", "),
    }
}

/// What stands between two parts of a file.
fn gap(path: &Path) -> &'static str {
    match path.extension().is_some_and(|ending| ending == "py") {
        true => "\n\n",
        false => "\n",
    }
}

fn join(before: &str, after: &str, gap: &str) -> String {
    let before = before.trim_end();
    match before.is_empty() {
        true => after.into(),
        false => format!("{before}\n{gap}{after}"),
    }
}
