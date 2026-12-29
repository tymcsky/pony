//! Writes `expect(a).toBe(b)` as `assert.equal(a, b)`, for tests that have no Jest.

use std::{ops::Range, path::Path};

use tree_sitter::Node;

use super::super::exports::{children, text};
use crate::{syntax, word};

/// The code without `expect`. `None` if something in it has no clear counterpart, so that nothing is half done.
pub fn replaced(path: &Path, code: &str) -> Option<String> {
    let (tree, _) = syntax::parse(path, code.as_bytes())?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut new: Vec<(Range<usize>, String)> = Vec::new();
    let mut left = vec![tree.root_node()];
    while let Some(node) = left.pop() {
        match checked(node, code) {
            Some(check) => new.push((node.byte_range(), check.written()?)),
            None => left.extend(children(node)),
        }
    }
    new.sort_by_key(|(at, _)| at.start);
    let mut result = code.to_owned();
    // From the end, so that the places before stay right.
    for (at, text) in new.into_iter().rev() {
        result.replace_range(at, &text);
    }
    (!word::has(&result, "expect")).then_some(result)
}

/// `expect(value).not.matcher(wanted)`
struct Check<'a> {
    value: Node<'a>,
    is_not: bool,
    matcher: &'a str,
    wanted: Option<Node<'a>>,
    code: &'a str,
}

fn checked<'a>(call: Node<'a>, code: &'a str) -> Option<Check<'a>> {
    let (member, wanted) = called(call)?;
    let matcher = text(member.child_by_field_name("property")?, code);
    let mut object = member.child_by_field_name("object")?;
    let is_not = object.kind() == "member_expression"
        && text(object.child_by_field_name("property")?, code) == "not";
    if is_not {
        object = object.child_by_field_name("object")?;
    }
    let (expect, values) = called(object)?;
    let [value] = values[..] else {
        return None;
    };
    (text(expect, code) == "expect" && wanted.len() <= 1).then(|| Check {
        value,
        is_not,
        matcher,
        wanted: wanted.first().copied(),
        code,
    })
}

/// What a call calls, and with what.
fn called(call: Node) -> Option<(Node, Vec<Node>)> {
    let is_call = call.kind() == "call_expression";
    let function = call.child_by_field_name("function").filter(|_| is_call)?;
    let arguments = call.child_by_field_name("arguments")?;
    Some((function, children(arguments)))
}

impl Check<'_> {
    fn written(&self) -> Option<String> {
        let value = text(self.value, self.code);
        let wanted = self.wanted.map(|wanted| text(wanted, self.code));
        let kind = self.wanted.map_or("", |wanted| wanted.kind());
        let one = self.operand(self.value);
        let not = |yes: &'static str, no: &'static str| if self.is_not { no } else { yes };
        let equal = not("equal", "notEqual");
        let is_true = |test: String| match self.is_not {
            true => format!("assert.ok(!({test}))"),
            false => format!("assert.ok({test})"),
        };
        Some(match (self.matcher, wanted) {
            ("toBe", Some(wanted)) => format!("assert.{equal}({value}, {wanted})"),
            ("toEqual" | "toStrictEqual", Some(wanted)) => {
                let name = not("deepEqual", "notDeepEqual");
                format!("assert.{name}({value}, {wanted})")
            }
            ("toBeTrue", None) => format!("assert.{equal}({value}, true)"),
            ("toBeFalse", None) => format!("assert.{equal}({value}, false)"),
            ("toBeString" | "toBeNumber" | "toBeBoolean" | "toBeFunction", None) => {
                let kind = self.matcher["toBe".len()..].to_lowercase();
                format!("assert.{equal}(typeof {one}, \"{kind}\")")
            }
            ("toBeTypeOf", Some(wanted)) => {
                format!("assert.{equal}(typeof {one}, {wanted})")
            }
            ("toBeInstanceOf", Some(wanted)) => is_true(format!("{one} instanceof {wanted}")),
            ("toBeNaN", None) => is_true(format!("Number.isNaN({value})")),
            ("toBeNull", None) => format!("assert.{equal}({value}, null)"),
            ("toBeUndefined", None) => format!("assert.{equal}({value}, undefined)"),
            ("toBeDefined", None) => {
                format!("assert.{}({value}, undefined)", not("notEqual", "equal"))
            }
            ("toBeTruthy", None) => is_true(value.into()),
            ("toBeFalsy", None) => is_true(format!("!{one}")),
            ("toHaveLength", Some(wanted)) => format!("assert.{equal}({one}.length, {wanted})"),
            ("toMatch", Some(wanted)) if kind == "regex" => {
                format!("assert.{}({value}, {wanted})", not("match", "doesNotMatch"))
            }
            ("toContain", Some(wanted)) => is_true(format!("{one}.includes({wanted})")),
            (
                "toBeGreaterThan"
                | "toBeGreaterThanOrEqual"
                | "toBeLessThan"
                | "toBeLessThanOrEqual",
                Some(_),
            ) => {
                let sign = match self.matcher {
                    "toBeGreaterThan" => ">",
                    "toBeGreaterThanOrEqual" => ">=",
                    "toBeLessThan" => "<",
                    _ => "<=",
                };
                is_true(format!("{one} {sign} {}", self.operand(self.wanted?)))
            }
            ("toThrow" | "toThrowError", None) => {
                format!("assert.{}({value})", not("throws", "doesNotThrow"))
            }
            // A text would have to be all of the message here, and only a part of it in Jest.
            ("toThrow" | "toThrowError", Some(wanted))
                if !self.is_not && matches!(kind, "regex" | "identifier") =>
            {
                format!("assert.throws({value}, {wanted})")
            }
            _ => return None,
        })
    }

    /// The code in a form that can stand beside a sign or a dot.
    fn operand(&self, node: Node) -> String {
        let code = text(node, self.code);
        match node.kind() {
            "identifier"
            | "call_expression"
            | "member_expression"
            | "string"
            | "array"
            | "subscript_expression" => code.into(),
            "number" if Some(node) == self.wanted => code.into(),
            _ => format!("({code})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(code: &str) -> Option<String> {
        replaced(Path::new("a.test.js"), code)
    }

    #[test]
    fn checks_have_a_counterpart() {
        for (jest, node) in [
            ("expect(f('a')).toBe('b');", "assert.equal(f('a'), 'b');"),
            (
                "expect(a).not.toEqual([1]);",
                "assert.notDeepEqual(a, [1]);",
            ),
            (
                "expect(a + b).toBeGreaterThan(2);",
                "assert.ok((a + b) > 2);",
            ),
            (
                "expect(a).not.toContain('x');",
                "assert.ok(!(a.includes('x')));",
            ),
            ("expect(a).toHaveLength(3);", "assert.equal(a.length, 3);"),
            ("expect(a).toBeFalsy();", "assert.ok(!a);"),
            (
                "expect(a).toBeString();",
                "assert.equal(typeof a, \"string\");",
            ),
            (
                "expect(a).toBeInstanceOf(Map);",
                "assert.ok(a instanceof Map);",
            ),
            ("expect(a).toBeDefined();", "assert.notEqual(a, undefined);"),
            ("expect(a).toMatch(/b/);", "assert.match(a, /b/);"),
            (
                "expect(() => f()).toThrow(TypeError);",
                "assert.throws(() => f(), TypeError);",
            ),
            (
                "test('a', () => { expect(a).toBe(1); expect(b).toBeNull(); });",
                "test('a', () => { assert.equal(a, 1); assert.equal(b, null); });",
            ),
        ] {
            assert_eq!(written(jest).as_deref(), Some(node));
        }
    }

    #[test]
    fn nothing_is_half_done() {
        for code in [
            "expect(a).toBe(1); expect(f).toHaveBeenCalled();",
            "expect(f).toThrow('a part');",
            "expect.extend({}); expect(a).toBe(1);",
            "await expect(p).resolves.toBe(1);",
        ] {
            assert_eq!(written(code), None, "{code}");
        }
    }
}
