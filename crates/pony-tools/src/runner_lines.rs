//! Leaves out what Node and its test runner write about themselves in the output of a failed command. It is
//! longer than the failure, and a small model took the time of a test for the value that the test got.

/// What the runner says about a failed test beside the error.
const DETAILS: [&str; 6] = [
    "duration_ms:",
    "type: 'test'",
    "type: 'suite'",
    "failureType:",
    "code: 'ERR_",
    "name: 'AssertionError'",
];

pub fn left_out(output: &str) -> String {
    let mut kept = String::with_capacity(output.len());
    // The details of a test stand between `---` and `...`.
    let mut details: Option<Vec<&str>> = None;
    for line in output.split_inclusive('\n') {
        if is_inside_node(line) {
            continue;
        }
        match (&mut details, line.trim()) {
            (None, "---") => details = Some(vec![line]),
            (None, _) => kept.push_str(line),
            (Some(lines), "...") => {
                // Nothing but the start is left of a test that passed.
                if lines.len() > 1 {
                    lines.push(line);
                    kept.extend(lines.iter().copied());
                }
                details = None;
            }
            (Some(_), text) if DETAILS.iter().any(|detail| text.starts_with(detail)) => {}
            (Some(lines), _) => lines.push(line),
        }
    }
    kept.extend(details.into_iter().flatten());
    kept
}

/// Whether a line of a stack is in Node's own code: `at Test.run (node:internal/test_runner/test:1047:25)`.
fn is_inside_node(line: &str) -> bool {
    let line = line.trim();
    let ends_with_place = line
        .strip_suffix(')')
        .is_some_and(|line| line.ends_with(|c: char| c.is_ascii_digit()));
    line.starts_with("at node:") || line.contains("(node:") && ends_with_place
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_failure_is_left_of_a_test_run() {
        let output = "\
TAP version 13
# Subtest: reads
not ok 1 - reads
  ---
  duration_ms: 1.028231
  type: 'test'
  location: '/p/test/a.test.js:5:1'
  failureType: 'testCodeFailure'
  error: |-
    360 !== 5400
  code: 'ERR_ASSERTION'
  name: 'AssertionError'
  expected: 5400
  stack: |-
    TestContext.<anonymous> (file:///p/test/a.test.js:6:10)
    Test.run (node:internal/test_runner/test:1047:25)
    async startSubtest (node:internal/test_runner/harness:296:3)
  ...
ok 2 - writes
  ---
  duration_ms: 0.2
  type: 'test'
  ...
# fail 1
";
        let expected = "\
TAP version 13
# Subtest: reads
not ok 1 - reads
  ---
  location: '/p/test/a.test.js:5:1'
  error: |-
    360 !== 5400
  expected: 5400
  stack: |-
    TestContext.<anonymous> (file:///p/test/a.test.js:6:10)
  ...
ok 2 - writes
# fail 1
";
        assert_eq!(left_out(output), expected);
    }

    #[test]
    fn a_stack_keeps_the_lines_of_the_project() {
        let output = "TypeError: a is not a function\n    at f (file:///p/a.js:7:28)\n    \
                      at runScript (node:internal/vm:209:10)\n    at node:internal/main/eval:74:3\n";
        let expected = "TypeError: a is not a function\n    at f (file:///p/a.js:7:28)\n";
        assert_eq!(left_out(output), expected);
    }

    #[test]
    fn other_output_stays() {
        for output in [
            "duration_ms: 5\nat home (see node: x)\n",
            "---\nname: a\ntype: 'x'\n",
            "no line end",
            "import a (node:fs)\n",
        ] {
            assert_eq!(left_out(output), output);
        }
    }
}
