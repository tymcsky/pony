//! Gives the new text of an edit the indentation of the file, if the old text had another one.

use std::collections::HashMap;

/// `found` are the lines of the file that `old` means.
pub fn fitted(found: &[&str], old: &[&str], new: &str) -> Option<String> {
    shifted(found, old, new)
        .or_else(|| rescaled(found, old, new))
        .or_else(|| translated(found, old, new))
}

/// The new text, if the old one was off by the same amount in every line.
fn shifted(found: &[&str], old: &[&str], new: &str) -> Option<String> {
    let mut shift = None;
    for (line, old) in found.iter().zip(old) {
        if line.trim().is_empty() {
            continue;
        }
        let (has, wants) = (indentation(line), indentation(old));
        let one = match (has.strip_suffix(wants), wants.strip_suffix(has)) {
            (Some(more), _) => (more, ""),
            (_, Some(less)) => ("", less),
            _ => return None,
        };
        if *shift.get_or_insert(one) != one {
            return None;
        }
    }
    let (more, less) = shift?;
    let mut text = String::new();
    for line in new.split_inclusive('\n') {
        if line.trim().is_empty() {
            text.push_str(line);
        } else {
            text.push_str(more);
            text.push_str(line.strip_prefix(less)?);
        }
    }
    Some(text)
}

fn indentation(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// The new text, if a step of the indentation is another one in the file, such as a tab for two spaces. One line
/// with an indentation is enough to know that.
fn rescaled(found: &[&str], old: &[&str], new: &str) -> Option<String> {
    let pairs = found.iter().zip(old);
    let pairs: Vec<(&str, &str)> = pairs
        .filter(|(line, _)| !line.trim().is_empty())
        .map(|(line, old)| (indentation(line), indentation(old)))
        .collect();
    let deep = pairs.iter().filter(|(_, wants)| !wants.is_empty());
    let (step, wanted_step) = steps(deep.min_by_key(|(_, wants)| wants.len())?);
    if step.is_empty() {
        return None;
    }
    let rescale = |wants: &str| {
        let times = wants.len() / wanted_step.len();
        (wants == wanted_step.repeat(times)).then(|| step.repeat(times))
    };
    // A line can go further in by some spaces, to stand below a part of the one above it.
    let rescaled_line = |line: &str| {
        let wants = indentation(line);
        let aligned = wants.len() - wants.trim_end_matches(' ').len();
        let extra = match wanted_step.contains(' ') {
            true => wants.len() % wanted_step.len(),
            false => aligned,
        };
        let (steps, rest) = line.split_at_checked(wants.len() - extra)?;
        rescale(steps).map(|steps| steps + rest)
    };
    if !pairs
        .iter()
        .all(|(has, wants)| rescale(wants).as_deref() == Some(has))
    {
        return None;
    }
    let mut text = String::new();
    for line in new.split_inclusive('\n') {
        if line.trim().is_empty() {
            text.push_str(line);
        } else {
            text.push_str(&rescaled_line(line)?);
        }
    }
    Some(text)
}

/// What one step is in the file and in the old text. Several tabs are several steps.
fn steps<'a>((has, wants): &(&'a str, &'a str)) -> (&'a str, &'a str) {
    let is_tabs = wants.bytes().all(|sign| sign == b'\t');
    let is_even = has.len().is_multiple_of(wants.len());
    let is_same = has.bytes().all(|sign| has.as_bytes()[0] == sign);
    match is_tabs && is_even && is_same {
        true => (&has[..has.len() / wants.len()], &wants[..1]),
        false => (has, wants),
    }
}

/// The new text, if each indentation in the old one stands for one in the file. Some models mix tabs and spaces
/// that way.
fn translated(found: &[&str], old: &[&str], new: &str) -> Option<String> {
    let mut known = HashMap::new();
    let pairs = found.iter().zip(old);
    for (line, old) in pairs.filter(|(line, _)| !line.trim().is_empty()) {
        let has = indentation(line);
        if *known.entry(indentation(old)).or_insert(has) != has {
            return None;
        }
    }
    let translate = |wants: &str| {
        let fitting = known.iter().filter(|(old, _)| wants.starts_with(**old));
        let (old, has) = fitting.max_by_key(|(old, _)| old.len())?;
        let deeper = &wants[old.len()..];
        // Without a line that shows it, nobody knows how wide a tab is.
        let is_clear = deeper.is_empty() || (!old.is_empty() && !deeper.contains('\t'));
        is_clear.then(|| format!("{has}{deeper}"))
    };
    let mut text = String::new();
    for line in new.split_inclusive('\n') {
        if !line.trim().is_empty() {
            text.push_str(&translate(indentation(line))?);
        }
        text.push_str(match line.trim().is_empty() {
            true => line,
            false => line.trim_start(),
        });
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_step_is_translated_at_every_depth() {
        let found = ["fn a() {\n", "  b();\n", "}\n"];
        let expected = "fn a() {\n  if c {\n    b();\n  }\n}";
        let old = ["fn a() {\n", "\tb();\n", "}\n"];
        let new = "fn a() {\n\tif c {\n\t\tb();\n\t}\n}";
        assert_eq!(fitted(&found, &old, new).unwrap(), expected);
        let old = ["fn a() {\n", "    b();\n", "}\n"];
        let new = "fn a() {\n    if c {\n        b();\n    }\n}";
        assert_eq!(fitted(&found, &old, new).unwrap(), expected);

        let new = "fn a() {\n\tb(c\n\t\t  ? 1\n\t\t  : 2);\n}";
        let expected = "fn a() {\n  b(c\n      ? 1\n      : 2);\n}";
        let old = ["fn a() {\n", "\tb();\n", "}\n"];
        assert_eq!(fitted(&found, &old, new).unwrap(), expected);

        // A line without indentation shows no step.
        let flat = ["a:\n", "b();\n"];
        assert_eq!(fitted(&flat, &["a:\n", "\tb();\n"], "\t\tc();"), None);

        // Only a deep line is there, and the file has tabs.
        let fit = |new| fitted(&["\t\tb();\n"], &["        b();\n"], new);
        assert_eq!(fit("        c();").unwrap(), "\t\tc();");
        let deep = fitted(&["    b();\n"], &["\t\tb();\n"], "\tif c {\n\t\tb();");
        assert_eq!(deep.unwrap(), "  if c {\n    b();");
    }

    #[test]
    fn mixed_tabs_and_spaces_are_translated() {
        let found = [
            "fn a() {\n",
            "  let b = 0;\n",
            "  for c in d {\n",
            "    b += c;\n",
            "  }\n",
            "}\n",
        ];
        let old = [
            "fn a() {\n",
            "\t let b = 0;\n",
            "\t for c in d {\n",
            "\t   b += c;\n",
            "\t }\n",
            "}\n",
        ];
        let new = "fn a() {\n\t let b = 1;\n\n\t if d {\n\t   b += 2;\n\t     f();\n\t }\n}";
        let expected = "fn a() {\n  let b = 1;\n\n  if d {\n    b += 2;\n      f();\n  }\n}";
        assert_eq!(fitted(&found, &old, new).unwrap(), expected);
        // Nothing shows what this one means.
        assert_eq!(fitted(&found, &old, "fn a() {\n\t\tb();\n}"), None);
        // The same indentation stands for two.
        let old = [
            "fn a() {\n",
            " let b = 0;\n",
            " for c in d {\n",
            " b += c;\n",
            " }\n",
            "}\n",
        ];
        assert_eq!(fitted(&found, &old, "fn a() {\n b();\n}"), None);
    }
}
