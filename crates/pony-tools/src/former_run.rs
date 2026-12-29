//! Runs a command on another copy of the project, such as on the files as they were before a request.

use std::{fs, io, path::Path, time::Duration};

use tokio_util::sync::CancellationToken;

use crate::{ToolContext, aside, paths};

/// Folders with what a project needs to run. Git leaves them out, so a copy does not have them.
const DEPENDENCIES: [&str; 4] = ["node_modules", ".venv", "venv", "vendor"];
/// How far below the project folder a part of it can have its own ones.
const MAX_DEPTH: usize = 3;

/// How a command ended.
pub struct Ended {
    pub succeeded: bool,
    pub output: String,
}

/// Runs a command in `copy`, a folder with files of the project, with the installed packages of the project.
/// `None` if that is not possible, if the command could reach the project instead of the copy, or if it did not
/// end in time.
pub async fn run_in_copy(
    context: &ToolContext,
    copy: &Path,
    command: &str,
    timeout: Duration,
    cancel: CancellationToken,
) -> Option<Ended> {
    if command.contains(context.root.to_str()?) {
        return None;
    }
    let (from, to) = (context.root.clone(), copy.to_owned());
    let linked = tokio::task::spawn_blocking(move || link_dependencies(&from, &to, 0)).await;
    if !linked.ok()?.ok()? {
        return None;
    }
    // Commands can see the temporary folder in another place.
    let shown = match &context.sandbox {
        Some(sandbox) => sandbox.shown(copy),
        None => copy.to_owned(),
    };
    let folder = shown.to_str().filter(|path| !path.contains('\''))?;
    let script = format!("cd '{folder}'; {command}");
    // A package that is installed as a link to its source would lead back to the project.
    let python = std::env::join_paths([shown.clone(), shown.join("src")]).ok()?;
    let env = [("PYTHONPATH", python)];
    let running = aside::run(context, &script, None, &env, timeout, cancel).await;
    running.ok()?.await
}

/// Makes the packages of the project available in the copy too. False if one of them is only a link to a part of
/// the project, because the copy would then use that part as it is now.
fn link_dependencies(from: &Path, to: &Path, depth: usize) -> io::Result<bool> {
    for name in DEPENDENCIES {
        let (installed, link) = (from.join(name), to.join(name));
        if !installed.is_dir() || link.exists() {
            continue;
        }
        if leads_back(&installed, from)? {
            return Ok(false);
        }
        make_link(&installed, &link)?;
    }
    if depth == MAX_DEPTH {
        return Ok(true);
    }
    for entry in fs::read_dir(to)? {
        let entry = entry?;
        // This is false for the links from above.
        if entry.file_type()?.is_dir() {
            let inner = from.join(entry.file_name());
            if !link_dependencies(&inner, &entry.path(), depth + 1)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whether one of these packages is a link to a folder of the project, as in a workspace of npm.
fn leads_back(installed: &Path, project: &Path) -> io::Result<bool> {
    let installed = paths::canonical(installed)?;
    let project = paths::canonical(project)?;
    let top = project
        .ancestors()
        .find(|folder| folder.join(".git").exists());
    let top = top.unwrap_or(&project);
    let mut folders = vec![installed.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with('@') {
                folders.push(path);
                continue;
            }
            // A link that leads nowhere cannot be used.
            let target = paths::canonical(&path).unwrap_or_default();
            let is_package = target
                .components()
                .any(|part| DEPENDENCIES.iter().any(|name| part.as_os_str() == *name));
            if target.starts_with(top) && !target.starts_with(&installed) && !is_package {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(unix)]
fn make_link(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Unlike other links, this needs no special right.
#[cfg(windows)]
fn make_link(target: &Path, link: &Path) -> io::Result<()> {
    junction::create(target, link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[tokio::test]
    async fn a_copy_uses_its_own_files_and_the_packages_of_the_project() {
        let print =
            "import one from 'one';\nimport { two } from './two.mjs';\nconsole.log(one + two);\n";
        let project = Project::new(&[
            ("node_modules/one/package.json", r#"{"main": "index.js"}"#),
            ("node_modules/one/index.js", "module.exports = 1;\n"),
            ("two.mjs", "export const two = 200;\n"),
        ]);
        let copy = tempfile::tempdir().unwrap();
        fs::write(copy.path().join("print.mjs"), print).unwrap();
        fs::write(copy.path().join("two.mjs"), "export const two = 2;\n").unwrap();
        let run = |command: String| {
            let limit = Duration::from_secs(60);
            let cancel = CancellationToken::new();
            let (context, copy) = (&project.context, copy.path());
            async move { run_in_copy(context, copy, &command, limit, cancel).await }
        };
        let ended = run("node print.mjs".into()).await.unwrap();
        assert!(ended.succeeded, "{}", ended.output);
        assert_eq!(ended.output.trim(), "3");
        assert!(!run("node missing.mjs".into()).await.unwrap().succeeded);
        let root = project.context.root.clone();
        assert!(
            run(format!("node {}", root.join("two.mjs").display()))
                .await
                .is_none()
        );
        // The packages themselves stay when the copy goes.
        drop(copy);
        assert!(root.join("node_modules/one/index.js").exists());
    }

    #[test]
    fn a_package_that_is_a_part_of_the_project_leads_back() {
        let project = Project::new(&[
            ("node_modules/one/index.js", ""),
            ("node_modules/@ours/readme.txt", ""),
            ("packages/two/index.js", ""),
        ]);
        let root = &project.context.root;
        let copy = tempfile::tempdir().unwrap();
        assert!(link_dependencies(root, copy.path(), 0).unwrap());
        make_link(
            &root.join("packages/two"),
            &root.join("node_modules/@ours/two"),
        )
        .unwrap();
        let copy = tempfile::tempdir().unwrap();
        assert!(!link_dependencies(root, copy.path(), 0).unwrap());
    }
}
