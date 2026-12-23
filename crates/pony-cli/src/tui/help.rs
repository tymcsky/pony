//! What `/help` shows.

/// What most people need, on one screen.
pub const HELP: &str = "\
/model [name]    show the models, or switch to one
/mode [name]     what is allowed without asking: ask, accept-edits, plan or auto
/undo            take back the last turn, with its changes to files
/btw <question>  ask something on the side, also while Pony works
/attach <file>   attach a picture, a PDF or any other file to the next message
/tasks           what goes on: the steps, the agents and the commands in the background
/review [what]   look for bugs in the current changes, or in what you name
/commit          commit the changes
/config          your settings
/new             start a new session
/quit            leave
/help all        every command

Tab takes the message that Pony suggests. Shift+Tab switches the mode. Enter sends, also while Pony works. Ctrl+J starts a new line, and so does \\ before Enter.
Esc stops the current work. Ctrl+C twice leaves.";

/// Every command, for `/help all`.
pub const ALL: &str = "\
/model [name]    show the models, or switch to one
/effort <level>  low, medium, high, xhigh or max
/mode [name]     what is allowed without asking: ask, accept-edits, plan or auto
/btw <question>  ask something on the side, also while Pony works. It does not hear of it.
                 /btw alone forgets these questions
/undo            take back the last turn, with its changes to files
/undo files      take back only the changes to files
/rewind          list your messages. /rewind <number> goes back to before one of them, with
                 the files and the chat. /rewind <number> files or chat takes only one of both
/redo            bring back the files that the last undo changed
/merge           bring the changes into the project, if you started with pony --copy
/follow-up       other work that Pony suggested. /follow-up <number> does it here, and
                 /follow-up <number> new in a new session
/compact         replace the conversation with a summary, to make room
/tasks           what goes on: the steps, the agents that work and the commands in the
                 background. /tasks <number> shows what a command printed, and
                 /tasks stop <name or number> ends an agent or a command
/context         what fills the context
/agents          the agents that Pony started. /agents stop <name> ends one's work, and
                 /agents tell <name> <message> tells it something
/skills          the skills that Pony found. /<name> uses one
/mcp             the MCP servers and their tools
/config [name] [value]  your settings, one of them, or a new value for it. /config keys lists all
/models          the models on this computer. /models start <name> and /models stop <name>
/schedule        the tasks that start a session at set times. /schedule daily 09:00 <prompt>
                 adds one. /schedule help says what else there is
/sandbox         whether commands are sandboxed
/cost            what this session has used
/attach <file>   attach a picture, a PDF or any other file to the next message
/init            write an AGENTS.md that tells Pony about this project
/review [what]   look for bugs in the current changes, or in what you name
/coordinate <goal>  let several agents work on a goal at the same time
/commit          commit the changes
/rename <name>   name this session
/branch [name]   go on in a copy, and keep this session as it is
/export [file]   write this session as Markdown
/memory          what Pony noted about this project
/pr              the pull request of this branch, and its checks
/pr open         let Pony open one
/pr fix [off]    let Pony fix failed checks, review comments and conflicts, and push that
/pr merge [off]  merge it once everything is ready, while Pony runs
/new, /clear     start a new session
/quit            leave

Tab takes the message that Pony suggests. Shift+Tab switches the mode. Enter sends, also while Pony works. Ctrl+J starts a new line, and so does \\ before Enter.
Esc stops the current work. Ctrl+C twice leaves.";

#[cfg(test)]
mod tests {
    use super::*;

    /// The commands at the start of the lines, without what follows them.
    fn commands(help: &str) -> Vec<&str> {
        help.lines()
            .filter(|line| line.starts_with('/'))
            .filter_map(|line| line.split([' ', ',']).next())
            .collect()
    }

    #[test]
    fn the_short_help_names_commands_of_the_long_one() {
        let all = commands(ALL);
        for command in commands(HELP) {
            assert!(command == "/help" || all.contains(&command), "{command}");
        }
        assert!(commands(HELP).len() < all.len() / 2);
    }
}
