//! Tells the model how to use the accounts that the person is signed in to. The sandbox hides them, so
//! that programs in it say that nobody is signed in, and models then ask the person to do it again.

use crate::ToolContext;

/// What `gh` says without an account, or with one that no longer works.
const NO_ACCOUNT: [&str; 4] = [
    "not logged into any github hosts",
    "to get started with github cli",
    "gh auth login",
    "bad credentials",
];
/// The command that signs the person in, which is also in the title of its background command.
const SIGN_IN: &str = "gh auth login";
/// What Git says if a server does not let it in.
const NOT_LET_IN: [&str; 5] = [
    "could not read username",
    "could not read password",
    "authentication failed",
    "permission denied (publickey",
    "host key verification failed",
];
/// What Git says if it does not know whose name belongs on a commit.
const NO_NAME: [&str; 2] = ["please tell me who you are", "author identity unknown"];

/// What the person does, and how the model waits for it. Models stop a sign-in that takes long, and then
/// the person confirms a code that nobody waits for any more.
fn how_to_wait(context: &ToolContext) -> String {
    format!(
        "Give the person the code and the link https://github.com/login/device, and say that after \
         entering the code they also have to press Authorize. The code is valid for 15 minutes. Until \
         the command ends, do not stop it or start another one, because that makes their code \
         worthless. {}",
        context.background.how_to_wait()
    )
}

/// What to tell the model about a command that it has just started in the background.
pub(crate) fn after_start(script: &str, context: &ToolContext) -> Option<String> {
    starts_sign_in(script).then(|| {
        let wait = how_to_wait(context);
        format!("Read the code with background_output and wait_seconds 5. {wait}")
    })
}

/// Why a command cannot work in the sandbox. `None` if nothing speaks against it.
pub(crate) fn problem(script: &str, context: &ToolContext) -> Option<String> {
    let hides = context.sandbox.as_ref()?.hides_accounts();
    (hides && uses_account(script)).then(|| {
        "The command did not run, because the sandbox hides the person's GitHub account from gh. It \
         would say that nobody is signed in, even if they are. Run it again with outside_sandbox."
            .into()
    })
}

/// What to tell the model if the output of a command shows that an account or a name was missing.
pub(crate) fn hint(context: &ToolContext, outside: bool, output: &str) -> Option<String> {
    // Windows PowerShell breaks lines anywhere between two words.
    let words: Vec<_> = output.split_whitespace().collect();
    let output = words.join(" ").to_lowercase();
    let says = |signs: &[&str]| signs.iter().any(|sign| output.contains(sign));
    let sandbox = context.sandbox.as_ref();
    let is_hidden = !outside && sandbox.is_some_and(|sandbox| sandbox.hides_accounts());
    let apart = match sandbox {
        Some(_) => " and outside_sandbox",
        None => "",
    };
    if says(&NO_NAME) {
        let how = match sandbox {
            Some(_) => ", with outside_sandbox, because .git/config is read-only in the sandbox",
            None => "",
        };
        return Some(format!(
            "[Git needs a name and an address for commits. If gh is signed in, take login and id from \
             `gh api user`, and set user.name to the login and user.email to \
             ID+LOGIN@users.noreply.github.com with `git config` for this project only{how}. \
             Otherwise ask the person. Do not make them up.]"
        ));
    }
    if is_hidden && (says(&NO_ACCOUNT) || says(&NOT_LET_IN)) {
        return Some(
            "[The sandbox probably caused this: it hides the accounts that the person is signed in \
             to. Run the command again with outside_sandbox before you ask them to sign in.]"
                .into(),
        );
    }
    if !says(&NO_ACCOUNT) {
        return None;
    }
    let jobs = context.background.list();
    let running = jobs
        .iter()
        .find(|job| job.end.is_none() && job.title.contains(SIGN_IN));
    Some(match running {
        Some(job) => format!(
            "[The sign-in still waits for the person, as background command {}. {}]",
            job.id,
            how_to_wait(context)
        ),
        None => format!(
            "[gh has no account that works here. Start `gh auth login --hostname github.com \
             --git-protocol https --web` with background{apart}. The person confirms it in their \
             browser. Do not look for saved passwords or tokens instead.]"
        ),
    })
}

/// Whether a command runs `gh` for something that needs an account.
pub(crate) fn uses_account(script: &str) -> bool {
    // Not `-h`, which is short for `--hostname` in `gh auth`.
    let only_tells = |arg: &String| ["--version", "version", "--help", "help"].contains(&&**arg);
    let calls = calls_of_gh(script);
    calls
        .iter()
        .any(|args| !args.is_empty() && !args.iter().any(only_tells))
}

fn starts_sign_in(script: &str) -> bool {
    let calls = calls_of_gh(script);
    calls
        .iter()
        .any(|args| args.starts_with(&["auth".into(), "login".into()]))
}

/// What a script passes to `gh`, for each time that it runs it.
fn calls_of_gh(script: &str) -> Vec<Vec<String>> {
    let args = |words: Vec<String>| {
        let words = match &words[..] {
            // PowerShell: `$user = gh api user`
            [name, equals, rest @ ..] if name.starts_with('$') && equals == "=" => rest,
            words => words,
        };
        let (program, args) = words.split_first()?;
        let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
        let is_gh = matches!(&*name.to_lowercase(), "gh" | "gh.exe");
        is_gh.then(|| args.to_vec())
    };
    commands(script).into_iter().filter_map(args).collect()
}

/// The words of each command in a script. This only has to find programs, so it knows no more of the
/// syntax than quotes and what stands between commands.
fn commands(script: &str) -> Vec<Vec<String>> {
    let mut commands = vec![Vec::new()];
    let mut word = String::new();
    let mut quote = None;
    // The last one ends the last word.
    for c in script.chars().chain(['\n']) {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() || ";|&(){}".contains(c) => {
                if !word.is_empty()
                    && let Some(words) = commands.last_mut()
                {
                    words.push(std::mem::take(&mut word));
                }
                if c == '\n' || !c.is_whitespace() {
                    commands.push(Vec::new());
                }
            }
            None => word.push(c),
        }
    }
    commands
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::{RunCommand, Sandbox, Tool, testing::Project};

    #[test]
    fn commands_that_need_the_account_are_found() {
        for script in [
            "gh auth status",
            "git --version; gh auth status -h github.com",
            "cd src && GH.exe pr list",
            r#"& "C:\Program Files\GitHub CLI\gh.exe" repo view"#,
            "$user = gh api user --jq .login",
            "$user = (gh api user | ConvertFrom-Json)",
            "if ($?) { gh repo create game --private }",
        ] {
            assert!(uses_account(script), "{script}");
        }
        for script in [
            "gh --version",
            "git --version; gh --version",
            "gh help repo",
            "gh repo create --help",
            "where.exe gh",
            "rg 'x; gh auth status' src",
            "git commit -m 'Use gh for releases'",
            "./gh/build.sh all",
        ] {
            assert!(!uses_account(script), "{script}");
        }
    }

    #[test]
    fn without_a_sandbox_gh_may_run() {
        let project = Project::new(&[]);
        assert_eq!(problem("gh auth status", &project.context), None);
    }

    #[tokio::test]
    async fn gh_only_runs_outside_a_sandbox_that_hides_its_account() {
        let mut project = Project::new(&[]);
        let sandbox = Sandbox::new(pony_sandbox::Options {
            root: project.context.root.clone(),
            home: project.context.root.join("home"),
            ..Default::default()
        });
        // Not every computer has one.
        let Ok(sandbox) = sandbox else { return };
        let shell = RunCommand::new(&project.context.shell, Some(&sandbox));
        project.context.sandbox = Some(Arc::new(sandbox));
        let prepare = |outside: bool| {
            let input = json!({"command": "gh auth status", "outside_sandbox": outside});
            shell.prepare(input, &project.context)
        };
        assert!(matches!(prepare(false), Err(why) if why.contains("outside_sandbox")));
        assert!(prepare(true).is_ok());
        // Nobody should be asked to sign in only because the sandbox hides the account.
        let refused = "fatal: could not read Username for 'https://github.com'";
        let text = hint(&project.context, false, refused).unwrap();
        assert!(text.contains("before you ask them"), "{text}");
    }

    #[tokio::test]
    async fn a_sign_in_that_runs_is_left_alone() {
        let project = Project::new(&[]);
        let signed_out = "You are not logged into any GitHub hosts. To log in, run: gh auth login";
        let before = hint(&project.context, true, signed_out).unwrap();
        assert!(before.contains("Start `gh auth login"), "{before}");

        // It only waits, as gh does, so that the test needs no network.
        let shell = RunCommand::new(&project.context.shell, None);
        let wait = json!({"command": "sleep 60 # gh auth login", "background": true});
        assert!(!project.call(&shell, wait).await.is_error);
        let text = hint(&project.context, true, signed_out).unwrap();
        assert!(text.contains("background command 1"), "{text}");
        assert!(!text.contains("Start `gh"), "{text}");
        project.context.background.stop(1).unwrap();
        project.context.background.wait(1).await;
        assert_eq!(hint(&project.context, true, signed_out), Some(before));

        let started = after_start(
            "gh auth login --hostname github.com --web",
            &project.context,
        )
        .unwrap();
        assert!(started.contains("press Authorize"), "{started}");
        assert_eq!(after_start("gh auth status", &project.context), None);
    }

    #[test]
    fn a_missing_account_or_name_is_explained() {
        let project = Project::new(&[]);
        let hint = |output: &str| hint(&project.context, true, output);
        let signed_out =
            "You are not logged into any GitHub\r\nhosts. To log in, run: gh auth login";
        let text = hint(signed_out).unwrap();
        assert!(text.contains("--web` with background."), "{text}");
        let text = hint("Author identity unknown\n\n*** Please tell me who you are.").unwrap();
        assert!(text.contains("users.noreply.github.com"), "{text}");
        assert_eq!(hint("Logged in to github.com account ada"), None);
        // Outside the sandbox, Git's own words are clear enough.
        assert_eq!(hint("fatal: Authentication failed for 'x'"), None);
    }
}
