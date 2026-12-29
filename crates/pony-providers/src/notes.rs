//! Puts what stands behind tool results where the templates of open models expect it.
//!
//! A text behind the results becomes a message of the user for them. llama-server even puts it in front of the
//! results. The template of Qwen and others then takes it for a new question, and leaves out all that the model
//! thought before it. The model starts to think again, and the server has to read the conversation again.

use std::borrow::Cow;

use pony_protocol::model::{Block, Message, Role};

/// Adds the notes of Pony to the last result, and gives a message of the person its own place behind the results.
pub fn arrange(message: &Message) -> Vec<Cow<'_, Message>> {
    let is_result = |block: &Block| matches!(block, Block::ToolResult { .. });
    let last = message.content.iter().rposition(is_result);
    let Some(last) = last.filter(|_| message.role == Role::User) else {
        return vec![Cow::Borrowed(message)];
    };
    let (results, others) = message.content.split_at(last + 1);
    if others.is_empty() {
        return vec![Cow::Borrowed(message)];
    }
    let mut results = results.to_vec();
    let notes: Option<Vec<&str>> = others.iter().map(note).collect();
    let Some(notes) = notes else {
        return vec![
            Cow::Owned(Message::user(results)),
            Cow::Owned(Message::user(others.to_vec())),
        ];
    };
    if let Some(Block::ToolResult { text, .. }) = results.last_mut() {
        for note in notes {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(note);
        }
    }
    vec![Cow::Owned(Message::user(results))]
}

fn note(block: &Block) -> Option<&str> {
    let Block::Text { text } = block else {
        return None;
    };
    let is_note = text.starts_with("<note>") && text.trim_end().ends_with("</note>");
    is_note.then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Block {
        Block::Text { text: text.into() }
    }

    fn result(text: &str) -> Block {
        Block::ToolResult {
            tool_use_id: "1".into(),
            text: text.into(),
            image: None,
            is_error: false,
        }
    }

    fn arranged(blocks: Vec<Block>) -> Vec<Vec<Block>> {
        let message = Message::user(blocks);
        let messages = arrange(&message).into_iter();
        messages
            .map(|message| message.into_owned().content)
            .collect()
    }

    #[test]
    fn a_note_belongs_to_the_result() {
        let note = "<note>\nIt is still wrong.\n</note>";
        let together = arranged(vec![result("a"), result("b"), text(note)]);
        let with_note = result(&format!("b\n\n{note}"));
        assert_eq!(together, [vec![result("a"), with_note]]);
    }

    #[test]
    fn a_message_of_the_person_comes_behind_the_results() {
        let blocks = vec![result("a"), text("<note>\nx\n</note>"), text("Stop that")];
        let apart = arranged(blocks.clone());
        assert_eq!(apart, [blocks[..1].to_vec(), blocks[1..].to_vec()]);
    }

    #[test]
    fn other_messages_stay_as_they_are() {
        for blocks in [
            vec![text("<note>\nx\n</note>"), text("Hi")],
            vec![result("a")],
        ] {
            assert_eq!(arranged(blocks.clone()), [blocks]);
        }
    }
}
