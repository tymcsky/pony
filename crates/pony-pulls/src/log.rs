//! The part of a check's log that says what went wrong.

/// How much of a log the agent gets.
const MAX_END: usize = 5_000;
const MAX_EARLIER: usize = 3_000;
const MAX_LINE: usize = 400;
/// How many lines around a mistake belong to it.
const AROUND: usize = 3;

/// Returns the step that failed in a log of GitHub Actions: its end, and the lines before it that
/// look like mistakes.
pub fn failure(log: &str) -> String {
    let lines: Vec<String> = log.lines().map(clean).collect();
    let last = lines.iter().rposition(|line| line.starts_with("##[error]"));
    let end = last.map_or(lines.len(), |last| last + 1);
    let is_step = |line: &String| line.starts_with("##[group]Run ");
    let start = lines[..end].iter().rposition(is_step).unwrap_or(0);
    let step = &lines[start..end];

    let mut size = 0;
    let fits = step.iter().rev().take_while(|line| {
        size += line.len() + 1;
        size <= MAX_END
    });
    let (earlier, tail) = step.split_at(step.len() - fits.count());

    let mut picked = vec![false; earlier.len()];
    for (at, line) in earlier.iter().enumerate() {
        let line = line.to_lowercase();
        if ["error", "fail", "panic"].iter().any(|w| line.contains(w)) {
            let from = at.saturating_sub(AROUND);
            let to = (at + AROUND + 1).min(earlier.len());
            picked[from..to].fill(true);
        }
    }
    let mut text = String::new();
    let mut skipped = false;
    for (line, picked) in earlier.iter().zip(picked) {
        if !picked || text.len() + line.len() > MAX_EARLIER {
            skipped = true;
            continue;
        }
        if std::mem::take(&mut skipped) {
            text.push_str("[…]\n");
        }
        text.push_str(line);
        text.push('\n');
    }
    if skipped {
        text.push_str("[…]\n");
    }
    text + &tail.join("\n")
}

/// A line without its time and colors.
fn clean(line: &str) -> String {
    let line = line.trim_start_matches('\u{feff}');
    let line = match line.split_once(' ') {
        Some((time, rest)) if time.ends_with('Z') && time.contains('T') && time.len() > 19 => rest,
        _ => line,
    };
    let mut text = String::new();
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '\u{1b}' => {
                if letters.next() == Some('[') {
                    letters.by_ref().find(|c| c.is_ascii_alphabetic());
                }
            }
            '\t' => text.push('\t'),
            c if c.is_control() => {}
            c => text.push(c),
        }
        if text.len() > MAX_LINE {
            text.push('…');
            break;
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_failed_step_is_found() {
        let log = "2026-01-01T00:00:00.1234567Z ##[group]Run cargo fmt\n\
                   2026-01-01T00:00:01.1234567Z fine\n\
                   2026-01-01T00:00:02.1234567Z ##[group]Run cargo test\n\
                   2026-01-01T00:00:03.1234567Z \u{1b}[31mtest a ... FAILED\u{1b}[0m\n\
                   2026-01-01T00:00:04.1234567Z ##[error]Process completed with exit code 1.\n\
                   2026-01-01T00:00:05.1234567Z Cleaning up";
        assert_eq!(
            failure(log),
            "##[group]Run cargo test\ntest a ... FAILED\n##[error]Process completed with exit code 1."
        );
    }

    #[test]
    fn mistakes_far_from_the_end_are_kept() {
        let mut log = String::from("##[group]Run test\nerror: the cause\n");
        for number in 0..2000 {
            log.push_str(&format!("line {number}\n"));
        }
        log.push_str("##[error]Exit 1");
        let found = failure(&log);
        assert!(found.contains("error: the cause"), "{found}");
        assert!(found.contains("[…]") && found.ends_with("##[error]Exit 1"));
        assert!(found.len() < MAX_END + MAX_EARLIER + 100);
    }
}
