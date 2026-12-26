//! Decides about a change of several files at once.

use std::path::PathBuf;

use super::{Gate, Verdict};

impl Gate {
    /// The strictest answer for one of the files, because all of them change or none.
    pub(super) fn check_write_all(&self, paths: &[PathBuf]) -> Verdict {
        let mut strictest = Verdict::Allow;
        for path in paths {
            match self.check_write(path) {
                Verdict::Allow => {}
                deny @ Verdict::Deny { .. } => return deny,
                ask @ Verdict::Ask { person: true, .. } => strictest = ask,
                ask if strictest == Verdict::Allow => strictest = ask,
                Verdict::Ask { .. } => {}
            }
        }
        strictest
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use pony_protocol::Mode;
    use pony_tools::{Access, ShellKind};

    use super::*;
    use crate::Rules;

    #[test]
    fn one_file_decides_for_all() {
        let root = Path::new(if cfg!(windows) { r"C:\p" } else { "/p" });
        let rules = Rules {
            ask: vec!["edit(asks.js)".parse().unwrap()],
            deny: vec!["edit(kept.js)".parse().unwrap()],
            ..Rules::default()
        };
        let gate = Gate::new(root.into(), root.join("home"), ShellKind::Posix, rules);
        let check = |names: &[&str]| {
            let paths = names.iter().map(|name| root.join(name)).collect();
            gate.check(&Access::WriteAll(paths))
        };
        assert!(matches!(
            check(&["a.js"]),
            Verdict::Ask { person: false, .. }
        ));
        gate.set_mode(Mode::AcceptEdits);
        assert_eq!(check(&["a.js", "b.js"]), Verdict::Allow);
        assert!(matches!(
            check(&["asks.js", "b.js"]),
            Verdict::Ask { person: true, .. }
        ));
        assert!(matches!(
            check(&["asks.js", "kept.js"]),
            Verdict::Deny { .. }
        ));
    }
}
