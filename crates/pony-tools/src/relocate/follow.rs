//! Corrects the other files of the project after some parts of one have moved.

use std::path::Path;

use super::plan::{Move, read};
use crate::{
    edit::several::FileChange,
    imports::{
        self,
        bindings::{self, ALL, Binding},
        mentioned, nested,
    },
    paths, search, syntax, word,
};

impl Move<'_> {
    /// Lets all other files take the names from their new place.
    pub fn follow(&self, public: &[(String, bool)], notes: &mut Vec<String>) -> Vec<FileChange> {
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
            // A file that takes everything does not have to name it.
            let is_user =
                before.contains('*') || self.names.iter().any(|name| word::has(&before, name));
            if !is_user {
                continue;
            }
            let after = self.redirected(&path, &before, public, notes);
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

    /// For a file that takes or passes on all names of the old place at once.
    fn with_all(
        &self,
        path: &Path,
        code: &str,
        all: &Binding,
        public: &[(String, bool)],
    ) -> String {
        let like = (all.source.as_str(), self.from);
        let Some(source) = bindings::source_of(self.root, path, self.to, Some(like)) else {
            return code.into();
        };
        let mut code = code.to_owned();
        for (name, is_type) in public {
            let verb = match (all.is_passed_on(), is_type) {
                (true, true) => "export type",
                (true, false) => "export",
                (false, _) => "import",
            };
            let binding = Binding::new(name, source.clone(), verb);
            code = bindings::with(path, &code, &binding, &code);
        }
        code
    }

    fn redirected(
        &self,
        path: &Path,
        before: &str,
        public: &[(String, bool)],
        notes: &mut Vec<String>,
    ) -> String {
        let is_from = |binding: &Binding| {
            bindings::file_of(self.root, path, &binding.source).as_deref() == Some(self.from)
        };
        let mut code = before.to_owned();
        let own = bindings::of(path, before);
        for binding in own.iter().filter(|binding| is_from(binding)) {
            if binding.local == ALL {
                code = self.with_all(path, &code, binding, public);
                continue;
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
        for binding in own.iter().filter(|binding| !binding.is_passed_on()) {
            if let Some((source, module)) = self.whole_module(path, binding) {
                code = self.members(path, &code, (binding, &source, &module), public, notes);
            }
        }
        nested::redirected(path, &code, &|binding| {
            let like = (binding.source.as_str(), self.from);
            let is_meant = is_from(binding) && self.names.contains(&binding.remote);
            is_meant.then(|| bindings::source_of(self.root, path, self.to, Some(like)))?
        })
    }

    /// If a name stands for all of the old place: how an import names that, and how the code does.
    fn whole_module(&self, path: &Path, binding: &Binding) -> Option<(String, String)> {
        let is_from =
            |source: &str| bindings::file_of(self.root, path, source).as_deref() == Some(self.from);
        if binding.remote == ALL && binding.local != ALL {
            // In Python, `import a.b` is used as `a.b.c`.
            let is_long = binding.source.starts_with(&format!("{}.", binding.local));
            let is_long = is_long && !imports::is_script(path);
            let module = if is_long {
                &binding.source
            } else {
                &binding.local
            };
            return is_from(&binding.source).then(|| (binding.source.clone(), module.clone()));
        }
        if imports::is_script(path) || binding.local == ALL {
            return None;
        }
        let dot = if binding.source.ends_with('.') {
            ""
        } else {
            "."
        };
        let source = format!("{}{dot}{}", binding.source, binding.remote);
        is_from(&source).then(|| (source, binding.local.clone()))
    }

    /// Lets code that says `shop.price` take `price` from its new place.
    fn members(
        &self,
        path: &Path,
        before: &str,
        (binding, source, module): (&Binding, &str, &str),
        public: &[(String, bool)],
        notes: &mut Vec<String>,
    ) -> String {
        let mut code = before.to_owned();
        for name in &self.names {
            let member = format!("{module}.{name}");
            let is_own = |at: &usize| !before[..*at].ends_with('.');
            let uses = word::places(before, &member).filter(is_own).count();
            if uses == 0 {
                continue;
            }
            let place = bindings::source_of(self.root, path, self.to, Some((source, self.from)));
            let new = place.and_then(|place| match imports::is_script(path) {
                true => {
                    let is_type = |(other, is_type): &(String, bool)| other == name && *is_type;
                    let is_type = public.iter().any(is_type);
                    let verb = if is_type { "import type" } else { "import" };
                    // Something else may have the same name.
                    let is_free = word::places(before, name).count() == uses;
                    is_free.then(|| (name.clone(), Binding::new(name, place, verb)))
                }
                false => {
                    let module = Binding::module(&place);
                    let is_free = !mentioned::by(path, before).contains(&module.local);
                    is_free.then(|| (format!("{}.{name}", module.local), module))
                }
            });
            let Some((new, import)) = new else {
                notes.push(format!(
                    "{} uses {member}, so correct that by hand.",
                    paths::display(self.root, path)
                ));
                continue;
            };
            code = word::replace(&code, &member, &new);
            code = bindings::with(path, &code, &import, before);
        }
        if code == before || mentioned::by(path, &code).contains(&binding.local) {
            return code;
        }
        bindings::without(path, &code, &|other| {
            (&other.local, &other.source) == (&binding.local, &binding.source)
        })
    }
}
