//! Finds out whether two files would need each other to start, and what else has to move so that they do not.

use std::{collections::BTreeSet, path::Path};

use crate::imports::{loose, mentioned, pieces};

type Names = BTreeSet<String>;

/// What the parts of a file need of each other.
pub struct Needs {
    parts: Vec<Part>,
    /// What stands outside of the parts needs.
    rest: Names,
    /// Names that neither move nor can be made again in the other file.
    fixed: Names,
}

struct Part {
    names: Names,
    needs: Names,
    /// Names of the file to which it gives another value. That does not work through an import.
    changes: Names,
}

impl Needs {
    pub fn of(path: &Path, code: &str) -> Self {
        let pieces = pieces::of(path, code).unwrap_or_default();
        let all = pieces.iter().flat_map(|piece| piece.names.iter().cloned());
        let all: Names = all.collect();
        let (rest, _) = pieces::cut(code, &pieces.iter().collect::<Vec<_>>(), "");
        let rest = pieces::unlisted(path, &rest, &all);
        let loose = loose::of(path, code).into_iter();
        let loose = loose.filter(|loose| !loose.is_import);
        let mut fixed: Names = loose.flat_map(|loose| loose.names).collect();
        let default = pieces.iter().filter(|piece| piece.is_default);
        fixed.extend(default.flat_map(|piece| piece.names.iter().cloned()));
        fixed.extend(all.into_iter().filter(|name| is_own(name)));
        // A type is gone when the program runs, so that it does not matter where it is.
        let parts = pieces.iter().filter(|piece| !piece.is_type);
        let parts = parts.map(|piece| {
            let (_, code) = pieces::cut(code, &[piece], "");
            Part {
                names: piece.names.iter().cloned().collect(),
                needs: mentioned::by(path, &code),
                changes: pieces::assigned(path, &code),
            }
        });
        Self {
            parts: parts.collect(),
            rest: mentioned::by(path, &rest),
            fixed,
        }
    }

    /// The fewest names with which these can move, so that only one of the files needs the other.
    pub fn whole(&self, names: &Names) -> Option<Names> {
        let with_needed = grown(names, |names| {
            let needs = self.needed_by(names);
            self.names_if(|part| {
                !part.names.is_disjoint(&needs) || !part.changes.is_disjoint(names)
            })
        });
        let with_users = grown(names, |names| {
            let changes = self.changed_by(names);
            self.names_if(|part| {
                !part.needs.is_disjoint(names)
                    || !part.names.is_disjoint(&changes)
                    || !part.changes.is_disjoint(names)
            })
        });
        let is_free = self.needed_by(&with_needed).is_disjoint(&self.fixed);
        let with_needed = is_free.then_some(with_needed);
        let with_users = Some(with_users).filter(|names| self.rest.is_disjoint(names));
        let ways = [with_needed, with_users].into_iter().flatten();
        ways.filter(|way| way.is_disjoint(&self.fixed))
            .min_by_key(Names::len)
    }

    fn needed_by(&self, names: &Names) -> Names {
        let moving = self.parts.iter().filter(|p| !p.names.is_disjoint(names));
        moving.flat_map(|part| part.needs.iter().cloned()).collect()
    }

    fn changed_by(&self, names: &Names) -> Names {
        let moving = self.parts.iter().filter(|p| !p.names.is_disjoint(names));
        moving
            .flat_map(|part| part.changes.iter().cloned())
            .collect()
    }

    fn names_if(&self, is_meant: impl Fn(&Part) -> bool) -> Names {
        let parts = self.parts.iter().filter(|part| is_meant(part));
        parts.flat_map(|part| part.names.iter().cloned()).collect()
    }
}

/// Adds what `more` finds for the names, until nothing is new.
fn grown(names: &Names, more: impl Fn(&Names) -> Names) -> Names {
    let mut names = names.clone();
    loop {
        let new = more(&names);
        if new.is_subset(&names) {
            return names;
        }
        names.extend(new);
    }
}

/// Names such as `__all__` say something about the file that they are in.
pub fn is_own(name: &str) -> bool {
    name.starts_with("__") && name.ends_with("__")
}
