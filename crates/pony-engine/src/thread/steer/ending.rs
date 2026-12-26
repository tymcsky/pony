//! Tells from an answer that the model is not done, although it made no call.

use serde_json::Value;

/// Names that a model gives to what it wants to do next.
const STEPS: [&str; 9] = [
    "plan", "steps", "tasks", "action", "actions", "command", "commands", "tool", "tools",
];
/// Names of a call that was not understood, beside which its values stand.
const CALLS: [&str; 5] = [
    "arguments",
    "parameters",
    "tool_calls",
    "tool_name",
    "tool_input",
];

/// Whether an answer is nothing but calls or a plan as JSON. Small models write that when they lose the form
/// for real calls.
pub fn is_written_call(text: &str) -> bool {
    let text = text.trim();
    // Nobody writes to a person like that, whatever is in it. In a block it can be a file that they wanted to see.
    if text.starts_with('{') && text.contains(':') {
        return true;
    }
    let inner = text
        .strip_prefix("```")
        .and_then(|text| text.strip_suffix("```"))
        .map(|text| text.strip_prefix("json").unwrap_or(text).trim());
    let text = inner.unwrap_or(text);
    let is_call = |name: &str| {
        let is_pony = name.contains('_') && pony_tool(name);
        STEPS.contains(&name) || CALLS.contains(&name) || is_pony
    };
    let names = match serde_json::from_str(text) {
        Ok(Value::Object(object)) => object.into_iter().map(|(name, _)| name).collect(),
        Ok(Value::Array(list)) => names_in(&list),
        // It may be cut off, or have a mistake.
        _ if text.starts_with('{') => broken_names(text),
        _ => Vec::new(),
    };
    names.iter().any(|name| is_call(name))
}

/// Whether such an answer is a task list on which nothing is open. Then the work is done, and only the answer is
/// missing.
pub fn is_finished_list(text: &str) -> bool {
    const DONE: [&str; 3] = ["done", "completed", "complete"];
    let mut quoted = text.split('"').skip(1).step_by(2);
    let mut statuses = Vec::new();
    while let Some(word) = quoted.next() {
        if word == "status" {
            statuses.extend(quoted.next());
        }
    }
    !statuses.is_empty() && statuses.iter().all(|status| DONE.contains(status))
}

fn pony_tool(name: &str) -> bool {
    [
        "update_tasks",
        "read_file",
        "write_file",
        "edit_file",
        "web_search",
        "web_fetch",
    ]
    .contains(&name)
}

fn names_in(list: &[Value]) -> Vec<String> {
    let objects = list.iter().filter_map(Value::as_object);
    objects.flat_map(|object| object.keys().cloned()).collect()
}

/// The names in JSON that cannot be read: quoted words with a colon behind them.
fn broken_names(text: &str) -> Vec<String> {
    let mut quoted = text.split('"').skip(1).step_by(2);
    let mut after = text.split('"').skip(2).step_by(2);
    let mut names = Vec::new();
    while let (Some(name), Some(next)) = (quoted.next(), after.next()) {
        if next.trim_start().starts_with(':') {
            names.push(name.to_owned());
        }
    }
    names
}

/// Whether an answer ends by saying what comes next, such as "Now let me read the parser:".
pub fn announces(text: &str) -> bool {
    const STARTS: [&str; 7] = [
        "let me ",
        "let's ",
        "i'll ",
        "i will ",
        "i'm going to ",
        "i am going to ",
        "i need to ",
    ];
    const LEAD_INS: [&str; 7] = ["now", "next", "first", "then", "so", "ok", "okay"];
    /// These offer something, or leave the next step to the person.
    const OFFERS: [&str; 8] = [
        "let me know",
        " if you",
        " when you",
        " once you",
        " after you",
        " until you",
        " wait ",
        " you to ",
    ];

    let line = text.lines().rev().find(|line| !line.trim().is_empty());
    let line = line.unwrap_or_default().trim().to_lowercase();
    let line = line.replace('’', "'");
    let ends = [". ", "! ", "? "].iter().filter_map(|end| line.rfind(end));
    let mut last = line[ends.max().map_or(0, |end| end + 2)..].trim();
    if last.ends_with('?') || OFFERS.iter().any(|offer| last.contains(offer)) {
        return false;
    }
    while let Some((word, rest)) = last.split_once(' ') {
        if !LEAD_INS.contains(&word.trim_end_matches(',')) {
            break;
        }
        last = rest;
    }
    STARTS.iter().any(|start| last.starts_with(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_announced_step_is_told_from_an_answer() {
        for text in [
            "Let me look at the parser:",
            "The gate is fine. Now let me check the sandbox.",
            "I found two files.\n\nNext, I’ll read `turn.rs`.",
            "OK, I need to see the tests first.",
        ] {
            assert!(announces(text), "{text}");
        }
        for text in [
            "The bug is in `turn.rs`:12.",
            "Fixed. Let me know what you think.",
            "I'll wait for your answer.",
            "I will change it if you agree.",
            "Should I go on? Let me ask: do you want both?",
            "Let me explain. The parser reads one line at a time.",
            "These files changed:\n- a.rs\n- b.rs",
            "",
        ] {
            assert!(!announces(text), "{text}");
        }
    }

    #[test]
    fn a_list_without_open_tasks_is_finished() {
        let list = |last: &str| {
            format!(
                r#"{{"tasks": [{{"title": "a", "status": "done"}}, {{"title": "b", "status": "{last}"}}]}}"#
            )
        };
        assert!(is_finished_list(&list("completed")));
        assert!(!is_finished_list(&list("pending")));
        assert!(!is_finished_list(r#"{"plan": "Look around"}"#));
    }

    #[test]
    fn a_call_that_is_only_text_is_no_answer() {
        for text in [
            r#"{"plan": "First, look around.", "tasks": [{"title": "Look", "status": "pending"}]}"#,
            "```json\n{\"commands\": [{\"action\": \"ls\"}]}\n```",
            r#"[{"name": "shell", "arguments": {"command": "ls"}}]"#,
            r#"{"index.js": "We need to see it", "tests": likely there}"#,
            // The end is missing.
            r#"{"note": "We begin", "update_tasks": [{"title": "Look""#,
        ] {
            assert!(is_written_call(text), "{text}");
        }
        for text in [
            "```\n{\"name\": \"pony\", \"version\": \"1.0\"}\n```",
            "The file has these settings:\n```json\n{\"command\": \"ls\"}\n```",
            "[1, 2]",
            "Done.",
        ] {
            assert!(!is_written_call(text), "{text}");
        }
    }
}
