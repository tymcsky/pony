//! What happens to a command that auto mode does not let out of the sandbox. Small models ask to leave it
//! for commands that work in it just as well, and would have to do without them.

use pony_protocol::Mode;
use pony_tools::{Access, Prepared};

use super::{Call, Worker};
use crate::permissions::Verdict;

/// Follows the result. It comes last, because a failed command can carry the advice to leave the sandbox.
pub(super) const RAN_INSIDE: &str = "\n\n[Auto mode did not allow this command outside the sandbox, so it ran inside \
     it. Leave out outside_sandbox, because asking for it again changes nothing. If the command cannot work \
     inside, go on without it and say so in your answer.]";

impl Worker {
    /// The same command for the sandbox, if it was refused only for leaving it and needs no other look.
    pub(super) fn inside_instead(&self, call: &Call, refused: &Prepared) -> Option<Prepared> {
        let gate = &self.shared.gate;
        // What a rule forbids stays forbidden, and in another mode the person said no.
        let was_checked = gate.mode() == Mode::Auto
            && matches!(refused.access, Access::Unsandboxed(_))
            && matches!(gate.check(&refused.access), Verdict::Ask { .. });
        if !was_checked {
            return None;
        }
        let mut input = call.input.clone();
        input.as_object_mut()?.remove("outside_sandbox")?;
        let tool = self.tools.get(&call.name)?;
        // An error means that it cannot work inside, so the refusal says more.
        let inside = tool.prepare(input, &self.config.context).ok()?;
        let is_fine = matches!(inside.access, Access::Shell(_))
            && gate.check(&inside.access) == Verdict::Allow;
        is_fine.then_some(inside)
    }
}
