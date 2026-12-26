//! Imports in Python that stand in a function, a class or a `try`, where they belong and stay.

use std::path::Path;

use super::{
    bindings::{self, Binding},
    exports::children,
    script,
};
use crate::syntax;

/// The code, with each such name taken from where `place` says. `None` leaves it as it is.
pub fn redirected(path: &Path, code: &str, place: &dyn Fn(&Binding) -> Option<String>) -> String {
    if script::is_script(path) {
        return code.into();
    }
    let Some((tree, _)) = syntax::parse(path, code.as_bytes()) else {
        return code.into();
    };
    let mut new = Vec::new();
    let mut left: Vec<_> = children(tree.root_node())
        .into_iter()
        .filter(|statement| !statement.kind().starts_with("import"))
        .collect();
    while let Some(node) = left.pop() {
        if node.kind() != "import_from_statement" {
            left.extend(children(node));
            continue;
        }
        let names = bindings::in_python(node, code);
        let lines = lines(&names, place);
        if let Some(lines) = lines {
            let line = code[..node.start_byte()].rsplit('\n').next();
            let indent = line.filter(|line| line.trim().is_empty());
            let gap = indent.map_or("; ".to_owned(), |indent| format!("\n{indent}"));
            new.push((node.byte_range(), lines.join(&gap)));
        }
    }
    new.sort_by_key(|(at, _)| at.start);
    let mut code = code.to_owned();
    // From the end, so that the places before stay right.
    for (at, text) in new.into_iter().rev() {
        code.replace_range(at, &text);
    }
    code
}

/// One statement for each place that the names come from now. `None` if nothing changes.
fn lines(names: &[Binding], place: &dyn Fn(&Binding) -> Option<String>) -> Option<Vec<String>> {
    let mut lines: Vec<(String, Vec<String>)> = Vec::new();
    let mut is_new = false;
    for name in names {
        let new = place(name).filter(|new| *new != name.source);
        is_new |= new.is_some();
        let source = new.unwrap_or_else(|| name.source.clone());
        match lines.iter_mut().find(|(other, _)| *other == source) {
            Some((_, names)) => names.push(name.written()),
            None => lines.push((source, vec![name.written()])),
        }
    }
    let lines = lines.into_iter();
    let lines = lines.map(|(source, names)| format!("from {source} import {}", names.join(", ")));
    is_new.then(|| lines.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_meant_names_move() {
        let code = "from x import a\ndef f():\n    from x import (a, b as c)\n    try: from x import a\n    \
                    finally: pass\n    from y import a\n";
        let place = |binding: &Binding| {
            (binding.source == "x" && binding.remote == "a").then(|| ".z".to_owned())
        };
        assert_eq!(
            redirected(Path::new("a.py"), code, &place),
            "from x import a\ndef f():\n    from .z import a\n    from x import b as c\n    try: from .z import a\n    \
             finally: pass\n    from y import a\n"
        );
    }
}
