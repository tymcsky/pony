//! Edits that put back what they take out. A small model sends them when it has read a mistake as if it were
//! right, and then sends them again, so the answer says what is still wrong.

use crate::{ToolContext, clip};

const FAILURE_BYTES: usize = 900;

pub fn answer(context: &ToolContext, name: &str) -> String {
    let same = format!(
        "old_text and new_text are the same, so this changes nothing in {name}. In new_text, write \
         differently what is wrong."
    );
    match &*context.failure.lock().unwrap() {
        Some(failure) => format!(
            "{same} The last command that failed printed:\n{}",
            clip(failure.trim(), FAILURE_BYTES)
        ),
        None => same,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{edit::EditFile, read::ReadFile, shell::RunCommand, testing::Project};

    #[tokio::test]
    async fn the_answer_says_what_is_still_wrong() {
        let project = Project::new(&[("a.js", "const HOUR = 360;\n")]);
        let run = RunCommand::new(&project.context.shell, None);
        let edit = async |new: &str| {
            let input = json!({"path": "a.js", "old_text": "HOUR = 360", "new_text": new});
            project.call(&EditFile, input).await.text
        };
        project.call(&ReadFile, json!({"path": "a.js"})).await;
        assert!(!edit("HOUR = 360").await.contains("failed"));

        let command = json!({"command": "echo 'a.js:1 gives 360, not 3600'; exit 1"});
        project.call(&run, command).await;
        let answer = edit("HOUR = 360").await;
        assert!(answer.contains("nothing in a.js"), "{answer}");
        assert!(answer.contains("gives 360, not 3600"), "{answer}");
        assert!(answer.contains("a.js:1: const HOUR"), "{answer}");

        // After a change, nobody knows if it still fails.
        edit("HOUR = 3600").await;
        assert_eq!(*project.context.failure.lock().unwrap(), None);
    }
}
