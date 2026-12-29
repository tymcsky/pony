//! Finds the names of the tests that failed in the output of a test run.

use std::collections::BTreeSet;

/// The tests that failed, by the names that the usual runners for scripts, Python, Ruby and Go print. Empty also
/// if the runner is another one.
pub fn failing_tests(output: &str) -> BTreeSet<String> {
    output.lines().filter_map(failing_test).collect()
}

fn failing_test(line: &str) -> Option<String> {
    let line = without_number(line).trim();
    let name = if let Some(rest) = line.strip_prefix("not ok ") {
        // `not ok 3 - reads a file`
        let (_, name) = rest.split_once(" - ")?;
        if ["# TODO", "# SKIP"].iter().any(|word| name.contains(word)) {
            return None;
        }
        name
    } else if let Some(name) = line.strip_prefix("✖ ").or(line.strip_prefix("✕ ")) {
        name
    } else if let Some(name) = line.strip_prefix("--- FAIL: ") {
        name
    } else if let Some(rest) = line.strip_prefix("FAILED ").or(line.strip_prefix("ERROR ")) {
        // `FAILED tests/test_a.py::test_b - assert 1 == 2`
        let name = rest.split(" - ").next()?;
        name.contains(".py").then_some(name)?
    } else if let Some(name) = line.strip_prefix("FAIL: ").or(line.strip_prefix("ERROR: ")) {
        // `FAIL: test_b (test_a.Case.test_b)`
        name.ends_with(')').then_some(name)?
    } else if let Some(name) = line.strip_prefix("● ") {
        name.contains(" › ").then_some(name)?
    } else if let Some(name) = line.strip_prefix("FAIL ") {
        // Go writes tabs here, and only names the package.
        (!name.contains('\t')).then_some(name)?
    } else {
        // `rspec ./spec/a_spec.rb:12 # Price is right`
        line.strip_prefix("rspec ./")?.split_once(" # ")?.1
    };
    let name = without_time(name).trim();
    (!name.is_empty() && name != "failing tests:").then(|| name.to_owned())
}

/// Lines from the middle of a long output have their number in front.
fn without_number(line: &str) -> &str {
    match line.split_once('\t') {
        Some((number, rest)) if number.parse::<usize>().is_ok() => rest,
        _ => line,
    }
}

/// `reads a file (1.25ms)` is the same test in each run.
fn without_time(name: &str) -> &str {
    let time = name
        .strip_suffix("s)")
        .and_then(|rest| rest.rsplit_once(" ("));
    match time {
        Some((name, time)) if time.starts_with(|c: char| c.is_ascii_digit()) => name,
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_failed_tests_are_found() {
        let output = "✔ adds (0.1ms)\n✖ reads a file (1.25ms)\n✖ failing tests:\n    not ok 3 - inner\n\
                      not ok 4 - later # TODO\n--- FAIL: TestPrice (0.00s)\nFAIL\texample.com/a\t0.1s\n\
                      12\tFAILED tests/test_a.py::test_b - assert 1 == 2\nERROR tests/test_c.py\n\
                      ERROR: test_d (test_a.Case.test_d)\n  ● Price › is right\n  ● Console\n \
                      FAIL  src/a.test.ts > price > is new\nrspec ./spec/a_spec.rb:12 # Price is old\n\
                      ERROR could not connect";
        let found: Vec<_> = failing_tests(output).into_iter().collect();
        let wanted = [
            "Price is old",
            "Price › is right",
            "TestPrice",
            "inner",
            "reads a file",
            "src/a.test.ts > price > is new",
            "test_d (test_a.Case.test_d)",
            "tests/test_a.py::test_b",
            "tests/test_c.py",
        ];
        assert_eq!(found, wanted);
    }
}
