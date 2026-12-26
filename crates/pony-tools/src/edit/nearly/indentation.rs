//! Gives the new text of an edit the indentation of the file, if the old text had another one.

use std::collections::HashMap;

/// `found` are the lines of the file that `old` means.
pub fn fitted(found: &[&str], old: &[&str], new: &str) -> Option<String> {
    shifted(found, old, new).or_else(|| translated(found, old, new))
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
