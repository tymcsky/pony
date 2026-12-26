//! What a Python module gives to `from x import *`: the names in its `__all__`, or all without a `_`.

use std::{collections::BTreeSet, ops::Range, path::Path};

use tree_sitter::Node;

use super::exports::{children, text};
use crate::syntax;

/// Which of the names are for everyone.
pub fn among(path: &Path, code: &str, names: &BTreeSet<String>) -> BTreeSet<String> {
    let listed = listed(path, code);
    let is_public = |name: &&String| match &listed {
        Some(lists) => {
            let mut listed = lists.iter().flat_map(|list| &list.names);
            listed.any(|(other, _)| other == *name)
        }
        None => !name.starts_with('_'),
    };
    names.iter().filter(is_public).cloned().collect()
}

/// The code without these names in `__all__`.
pub fn without(path: &Path, code: &str, names: &BTreeSet<String>) -> String {
    let mut code = code.to_owned();
    // From the end, so that the places before stay right.
    for list in listed(path, &code).unwrap_or_default().into_iter().rev() {
        let gone = |(name, _): &&(String, Range<usize>)| names.contains(name);
        if !list.has_brackets && !list.names.is_empty() && list.names.iter().all(|n| gone(&n)) {
            code.replace_range(list.at, "()");
            continue;
        }
        for (_, at) in list.names.iter().rev().filter(gone) {
            code.replace_range(at.clone(), "");
        }
    }
    code
}

struct List {
    /// Each name with its place and that of the comma.
    names: Vec<(String, Range<usize>)>,
    at: Range<usize>,
    has_brackets: bool,
}

/// What stands in `__all__`. `None` if there is no `__all__`.
fn listed(path: &Path, code: &str) -> Option<Vec<List>> {
    let (tree, _) = syntax::parse(path, code.as_bytes())?;
    let statements = children(tree.root_node()).into_iter();
    let lists = statements.filter_map(|statement| {
        let list = list(statement, code)?;
        let mut names = Vec::new();
        let mut left = vec![list];
        while let Some(node) = left.pop() {
            if node.kind() != "string" {
                left.extend(children(node));
                continue;
            }
            let name = text(node, code).trim_matches(['"', '\'']).to_owned();
            names.push((name, node.start_byte()..end(node, code)));
        }
        names.sort_by_key(|(_, at)| at.start);
        Some(List {
            names,
            at: list.byte_range(),
            has_brackets: !matches!(list.kind(), "string" | "expression_list"),
        })
    });
    let lists: Vec<List> = lists.collect();
    (!lists.is_empty()).then_some(lists)
}

/// What the statement gives to `__all__`.
fn list<'a>(statement: Node<'a>, code: &str) -> Option<Node<'a>> {
    let change = statement.named_child(0)?;
    let is_all = matches!(change.kind(), "assignment" | "augmented_assignment")
        && text(change.child_by_field_name("left")?, code) == "__all__";
    is_all.then(|| change.child_by_field_name("right"))?
}

/// Behind the comma of a name, and behind the line if nothing else is in it.
fn end(name: Node, code: &str) -> usize {
    let after = &code[name.end_byte()..];
    let rest = after.strip_prefix(',').unwrap_or(after);
    let rest = rest.trim_start_matches([' ', '\t']);
    let line = &code[..name.start_byte()];
    let is_first = line.trim_end_matches([' ', '\t']).ends_with('\n');
    match rest.strip_prefix('\n') {
        Some(rest) if is_first => code.len() - rest.trim_start_matches([' ', '\t']).len(),
        _ => code.len() - rest.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_leave_the_list() {
        let names = ["a", "_b", "c"].map(String::from).into();
        let path = Path::new("a.py");
        for (code, expected, public) in [
            ("__all__ = ['a', 'd']\n", "__all__ = ['d']\n", vec!["a"]),
            ("__all__ = 'a',\n", "__all__ = ()\n", vec!["a"]),
            (
                "__all__ = (\n    \"d\",\n    \"c\",\n)\n__all__ += [\"_b\"]\n",
                "__all__ = (\n    \"d\",\n    )\n__all__ += []\n",
                vec!["_b", "c"],
            ),
            ("d = ['a']\n", "d = ['a']\n", vec!["a", "c"]),
        ] {
            assert_eq!(without(path, code, &names), expected);
            assert_eq!(
                among(path, code, &names).into_iter().collect::<Vec<_>>(),
                public
            );
        }
    }
}
