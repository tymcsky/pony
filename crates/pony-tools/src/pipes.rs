//! Programs that cannot read the output of what they start. In the Windows sandbox, that
//! takes a Windows user for the project, see [`pony_sandbox::Sandbox::pipe_problem`]. Node needs it for its child
//! processes.

use crate::ToolContext;

/// What to tell the model if a command failed for this reason.
pub(crate) fn hint(context: &ToolContext, outside: bool, output: &str) -> Option<String> {
    let sandbox = context.sandbox.as_ref().filter(|_| !outside)?;
    (sandbox.pipe_problem().is_some() && is_refused(output)).then(|| {
        "[The sandbox caused this, and not the project: programs in it cannot start others and read \
         their output. For Node's tests, use `node --test --test-isolation=none`, or \
         `--experimental-test-isolation=none` if Node 22 does not know that. Run anything else again \
         with outside_sandbox.]"
            .into()
    })
}

/// Node names the call and the code, such as `spawn EPERM` or `spawnSync cmd.exe EPERM`.
fn is_refused(output: &str) -> bool {
    output.lines().any(|line| {
        let after = line.split_once("spawn").map(|(_, after)| after);
        after.is_some_and(|after| after.contains("EPERM"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refused_start_counts() {
        assert!(is_refused("Error: spawn EPERM\n    at ChildProcess.spawn"));
        assert!(is_refused("Error: spawnSync C:\\node.exe EPERM"));
        assert!(!is_refused("Error: spawn python ENOENT"));
        assert!(!is_refused(
            "Error: EPERM: operation not permitted, open 'a'"
        ));
    }
}
