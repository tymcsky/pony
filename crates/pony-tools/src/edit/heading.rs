//! Says below which heading of a Markdown file a change is. A small model put its line for "Unreleased" below the
//! last version, and did not notice, because the lines around a change do not always reach up to the heading.

use std::path::Path;

/// `shown` is what the model sees of the file, with the numbers of the lines. `None` if that has the heading, or
/// if there is none.
pub fn note(path: &Path, after: &[u8], shown: &str) -> Option<String> {
    let ending = path.extension()?.to_str()?.to_lowercase();
    if !["md", "markdown", "mdx"].contains(&ending.as_str()) {
        return None;
    }
    let first: usize = shown.split('\t').next()?.parse().ok()?;
    let is_shown = shown
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .any(|(_, line)| is_heading(line));
    if is_shown {
        return None;
    }
    let text = std::str::from_utf8(after).ok()?;
    let mut heading = None;
    let mut is_code = false;
    for line in text.lines().take(first.checked_sub(1)?) {
        is_code ^= line.trim_start().starts_with("```");
        if !is_code && is_heading(line) {
            heading = Some(line.trim());
        }
    }
    Some(format!("[This is below the heading \"{}\".]\n", heading?))
}

fn is_heading(line: &str) -> bool {
    let text = line.trim_start_matches('#');
    (1..=6).contains(&(line.len() - text.len())) && text.starts_with(' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_heading_that_is_not_shown_is_named() {
        let text = "# Changes\n\n## New\n\n## 1.0\n\n```\n# no heading\n```\n- Add a\n- Add b\n";
        let note = |name: &str, shown: &str| note(Path::new(name), text.as_bytes(), shown);
        let shown = "9\t```\n10\t- Add a\n11\t- Add b\n";
        let said = note("a.md", shown).unwrap();
        assert!(said.contains("\"## 1.0\""), "{said}");
        assert_eq!(note("a.py", shown), None);
        assert_eq!(note("a.md", "3\t## New\n4\t\n"), None);
        assert_eq!(note("a.md", "1\tText\n"), None);
    }
}
