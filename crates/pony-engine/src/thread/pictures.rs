//! Pictures in a conversation, and models and servers that cannot take them.

use pony_protocol::model::{Block, Message};
use pony_providers::{ErrorKind, ProviderError};

/// About how many tokens a picture of 1280x720 pixels has. Servers do not say it beforehand.
pub const TOKENS: u64 = 1_500;
pub const DROPPED: &str = "\n[This old picture was dropped to make room. Look again only if you \
                           need it again.]";
const LEFT_OUT: &str = "[There is a picture here, but you cannot see it.]";

pub fn count(blocks: &[Block]) -> usize {
    let has_picture = |block: &&Block| {
        matches!(
            block,
            Block::Image { .. } | Block::ToolResult { image: Some(_), .. }
        )
    };
    blocks.iter().filter(has_picture).count()
}

/// Puts a remark in place of each picture, and returns how many there were.
pub fn leave_out(messages: &mut [Message]) -> usize {
    let mut found = 0;
    for block in messages.iter_mut().flat_map(|m| &mut m.content) {
        match block {
            Block::Image { .. } => {
                let text = LEFT_OUT.into();
                *block = Block::Text { text };
            }
            Block::ToolResult { text, image, .. } => {
                if image.take().is_none() {
                    continue;
                }
                text.push('\n');
                text.push_str(LEFT_OUT);
            }
            _ => continue,
        }
        found += 1;
    }
    found
}

/// Whether a server failed because of a picture: it was started without the file for them, or it
/// cannot read this kind, such as WebP. There is no code for it, so the message has to do.
pub fn is_refusal(error: &ProviderError) -> bool {
    let kinds = [
        ErrorKind::InvalidRequest,
        ErrorKind::Unavailable,
        ErrorKind::Other,
    ];
    let message = error.message.to_lowercase();
    let words = ["image", "mmproj", "bitmap", "multimodal", "mtmd"];
    !error.too_long
        && kinds.contains(&error.kind)
        && words.iter().any(|word| message.contains(word))
}
