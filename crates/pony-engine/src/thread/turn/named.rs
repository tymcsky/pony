//! Shows the model the files that a request names. Small models otherwise take several steps to open the only file
//! that they were told about, and guess what is in it meanwhile.

use pony_tools::Access;

use super::Worker;
use crate::{hooks::HookEvent, permissions::Verdict};

const READ: &str = "read_file";

impl Worker {
    /// What to add to a message that names files.
    pub fn about_named_files(&self, message: &str) -> Vec<String> {
        let context = &self.config.context;
        let named = pony_tools::named_files(&context.root, message);
        let mut told: Vec<String> = named.note.into_iter().collect();
        // Someone who wants to know about each file that is read has to hear of these too.
        let hooks = &self.config.hooks;
        let is_watched = [HookEvent::BeforeTool, HookEvent::AfterTool]
            .into_iter()
            .any(|event| hooks.has(event, Some(READ)));
        if is_watched || !self.tools.contains_key(READ) {
            return told;
        }
        let may_read = |access: &Access| matches!(self.shared.gate.check(access), Verdict::Allow);
        let files = named.files.iter();
        let files = files.filter_map(|file| {
            let file = pony_tools::paths::canonical(file).ok()?;
            may_read(&Access::Read(file.clone())).then(|| pony_tools::shown(context, &file))?
        });
        let files: Vec<String> = files.collect();
        if !files.is_empty() {
            told.push(format!(
                "Pony has read this for you, so there is no need to read it again. It is what the files hold now, \
                 and no message of the person:\n{}",
                files.join("\n")
            ));
        }
        told
    }
}
