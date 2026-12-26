//! Works out what the files look like after some parts of one have moved to another, with imports that fit.

use std::{collections::BTreeSet, path::Path};

use crate::{
    edit::several::FileChange,
    imports::{
        bindings::{self, ALL, Binding},
        pieces::{self, Piece},
    },
    paths, search, syntax, word,
};

pub struct Plan {
    pub changes: Vec<FileChange>,
    /// What is left for the model to do or to know.
    pub notes: Vec<String>,
}

struct Move<'a> {
    root: &'a Path,
    from: &'a Path,
    to: &'a Path,
    names: BTreeSet<String>,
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
    let mut changes = this.follow(&mut notes);
    if !was_exported.is_empty() {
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
        Ok(Texts {
            source: rest,
            target,
            moved,
        })
    }

    /// Which of the names others could take from the file.
    fn exported_in(&self, source: &str) -> Vec<String> {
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
        let used = bindings::mentioned(self.from, &texts.moved);
        texts.source = pieces::unlisted(self.from, &texts.source, &self.names);
        let left = pieces::of(self.from, &texts.source).unwrap_or_default();
        let still_used = bindings::mentioned(self.from, &texts.source);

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

    /// Imports whose style the target takes on: its own, or those of the source.
    fn like(&self, texts: &Texts) -> Vec<Binding> {
        let own = bindings::of(self.to, &texts.target);
        match own.is_empty() && self.from.parent() == self.to.parent() {
            true => bindings::of(self.from, &texts.source),
            false => own,
        }
    }

    /// Lets all other files take the names from their new place.
    fn follow(&self, notes: &mut Vec<String>) -> Vec<FileChange> {
        let mut changes = Vec::new();
        for path in search::walk(self.root) {
            let ending = |path: &Path| path.extension().map(|ending| ending == "py");
            let is_same_language =
                syntax::parse(&path, b"").is_some() && ending(&path) == ending(self.from);
            if !is_same_language || path == self.from || path == self.to {
                continue;
            }
            let Some(before) = read(&path) else {
                continue;
            };
            if !self.names.iter().any(|name| word::has(&before, name)) {
                continue;
            }
            let after = self.redirected(&path, &before, notes);
            if after != before {
                changes.push(FileChange {
                    path,
                    before: Some(before),
                    after,
                });
            }
        }
        changes
    }

    fn redirected(&self, path: &Path, before: &str, notes: &mut Vec<String>) -> String {
        let is_from = |binding: &Binding| {
            bindings::file_of(self.root, path, &binding.source).as_deref() == Some(self.from)
        };
        let mut code = before.to_owned();
        let own = bindings::of(path, before);
        for binding in own.iter().filter(|binding| is_from(binding)) {
            if binding.remote == ALL {
                let uses = |name: &String| before.contains(&format!("{}.{name}", binding.local));
                notes.extend(self.names.iter().filter(|name| uses(name)).map(|name| {
                    format!(
                        "{} uses {}.{name}, so correct that by hand.",
                        paths::display(self.root, path),
                        binding.local
                    )
                }));
            }
            if !self.names.contains(&binding.remote) {
                continue;
            }
            let like = (binding.source.as_str(), self.from);
            let source = bindings::source_of(self.root, path, self.to, Some(like));
            let Some(source) = source else { continue };
            // First the new one, so that it takes on the style of the old one.
            code = bindings::with(path, &code, &binding.from(source), before);
            code = bindings::without(path, &code, &|other| {
                is_from(other)
                    && (&other.local, &other.remote, other.verb)
                        == (&binding.local, &binding.remote, binding.verb)
            });
        }
        code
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

fn read(path: &Path) -> Option<String> {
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
