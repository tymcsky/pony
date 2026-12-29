//! Shows the model the files that a request names, and at the start all of a tiny project. Small models otherwise take several steps to open the only file
//! that they were told about, and guess what is in it meanwhile.

use pony_tools::{Access, Named};

use super::Worker;
use crate::{hooks::HookEvent, permissions::Verdict};

const READ: &str = "read_file";

impl Worker {
    /// What to add to a message that names files, as `named` says.
    pub fn about_named_files(&self, named: &Named) -> Vec<String> {
        let context = &self.config.context;
        let mut told: Vec<String> = named.note.clone().into_iter().collect();
        // Someone who wants to know about each file that is read has to hear of these too.
        let hooks = &self.config.hooks;
        let is_watched = [HookEvent::BeforeTool, HookEvent::AfterTool]
            .into_iter()
            .any(|event| hooks.has(event, Some(READ)));
        if is_watched || !self.tools.contains_key(READ) {
            return told;
        }
        let may_read = |access: &Access| matches!(self.shared.gate.check(access), Verdict::Allow);
        let all = match self.messages.is_empty() {
            true => pony_tools::tiny_project(&context.root),
            false => Vec::new(),
        };
        // A file that is shown already is not shown again.
        let files = named.files.iter().chain(&all);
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
