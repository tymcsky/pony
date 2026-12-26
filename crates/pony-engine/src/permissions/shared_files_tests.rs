//! Tests for commands that read the files of a Pony project, which are in Pony's own folder.

use std::fs;

use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    gate: Gate,
}

/// A session in auto mode that belongs to the project `mine-1`.
fn fixture(shell: ShellKind) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let user = paths::canonical(dir.path()).unwrap();
    let (root, home) = (user.join("work"), user.join(".pony"));
    let mine = home.join("projects/mine-1");
    for folder in [&root, &mine.join("files"), &home.join("projects/other-2")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(mine.join("files/plan.md"), "").unwrap();
    fs::write(home.join("projects/other-2/a.md"), "").unwrap();
    fs::write(home.join("config.toml"), "").unwrap();
    let gate = Gate::new(root, home, shell, Rules::default())
        .with_kept(Keeps::Everything)
        .with_readable(vec![mine])
        .with_user_folder(Some(user.to_str().unwrap().into()));
    gate.set_mode(Mode::Auto);
    Fixture { _dir: dir, gate }
}

impl Fixture {
    fn allows(&self, script: &str) {
        for gate in [&self.gate, &self.gate.for_agent(false)] {
            let verdict = gate.check(&Access::Shell(script.into()));
            assert_eq!(verdict, Verdict::Allow, "{script}");
        }
    }

    fn asks_the_person(&self, script: &str) {
        let verdict = self.gate.check(&Access::Shell(script.into()));
        let asks = matches!(verdict, Verdict::Ask { person: true, .. });
        assert!(asks, "{script}: {verdict:?}");
    }
}

#[test]
fn powershell_reads_the_files_of_its_own_project() {
    let f = fixture(ShellKind::PowerShell);
    for script in [
        r"Get-ChildItem $env:USERPROFILE\.pony\projects\mine-1\files -Recurse -Force | Select-Object FullName, Length",
        r#"ls "$env:USERPROFILE\.pony\projects\mine-1" -Force 2>$null"#,
        r"Get-Content ~\.pony\projects\mine-1\files\plan.md",
        r"ls $HOME\.pony\projects\mine-1\files\*.md | Get-Content",
    ] {
        f.allows(script);
    }
}

#[test]
fn powershell_asks_about_everything_else_there() {
    let f = fixture(ShellKind::PowerShell);
    for script in [
        r"ls $env:USERPROFILE\.pony",
        r"ls $env:USERPROFILE\.pony\projects",
        r"ls $env:USERPROFILE\.pony\projects\* -Recurse",
        r"gc $env:USERPROFILE\.pony\config.toml",
        r"gc $env:USERPROFILE\.pony\projects\other-2\a.md",
        r"gc $env:USERPROFILE\.pony\projects\mine-1\..\..\config.toml",
        r"gc $env:USERPROFILE\.pony\projects\mine-1\files\plan.md, $env:USERPROFILE\.pony\config.toml",
        r"rm $env:USERPROFILE\.pony\projects\mine-1\files\plan.md",
        r"ls $env:USERPROFILE\.pony\projects\mine-1\files | Remove-Item",
        r"gc $env:USERPROFILE\.pony\projects\mine-1\files\plan.md > $env:USERPROFILE\.pony\config.toml",
        r"ls $env:USERPROFILE\.pony\projects\mine-1; Set-Content $env:USERPROFILE\.pony\config.toml x",
        r"$env:USERPROFILE = 'C:\x'; ls $env:USERPROFILE\.pony\projects\mine-1",
        r"ls $env:USERPROFILE\.pony\projects\mine-1\$(rm x)",
    ] {
        f.asks_the_person(script);
    }
}

#[cfg(unix)]
#[test]
fn other_shells_follow_the_same_rules() {
    let f = fixture(ShellKind::Posix);
    for script in [
        "ls -la ~/.pony/projects/mine-1/files",
        "cat \"$HOME/.pony/projects/mine-1/files/plan.md\" | head -n 5",
        "ls $HOME/.pony/projects/mine-1 2>/dev/null",
    ] {
        f.allows(script);
    }
    let link = f.gate.home.join("projects/mine-1/files/link");
    std::os::unix::fs::symlink(f.gate.home.join("config.toml"), link).unwrap();
    for script in [
        "ls ~/.pony",
        "cat ~/.pony/config.toml",
        "cat ~/.pony/projects/other-2/a.md",
        "cat ~/.pony/projects/mine-1/../../config.toml",
        "cat ~/.pony/projects/mine-1/files/link",
        "cat ~/.pony/projects/mine-1/files/plan.md > ~/.pony/config.toml",
        "rm ~/.pony/projects/mine-1/files/plan.md",
        "ls ~/.pony/projects/mine-1 && touch ~/.pony/x",
        "HOME=/x; ls ~/.pony/projects/mine-1",
    ] {
        f.asks_the_person(script);
    }
}

#[test]
fn a_rule_still_sees_what_the_person_wrote() {
    let mut f = fixture(ShellKind::Posix);
    f.gate.rules.deny = vec!["shell(cat ~/.pony/*)".parse().unwrap()];
    let script = "cat ~/.pony/projects/mine-1/files/plan.md";
    let verdict = f.gate.check(&Access::Shell(script.into()));
    assert!(matches!(verdict, Verdict::Deny { .. }), "{verdict:?}");
}

#[test]
fn changes_to_the_tools_of_the_project_can_be_checked() {
    let mut f = fixture(ShellKind::PowerShell);
    let mine = f.gate.home.join("projects/mine-1");
    f.gate.tools = Some(mine.join("tools"));
    let asks_person = |gate: &Gate, path: &str| {
        let verdict = gate.check(&Access::Write(mine.join(path)));
        match verdict {
            Verdict::Ask { person, .. } => person,
            other => panic!("{path}: {other:?}"),
        }
    };
    for gate in [&f.gate, &f.gate.for_agent(false)] {
        assert!(!asks_person(gate, "tools/capture.ps1"));
        for path in [
            "tools/engine/.git/config",
            "tools/.pony/config.toml",
            "tools-2/a.ps1",
            "project.json",
            "../other-2/tools/a.ps1",
            "../../config.toml",
        ] {
            assert!(asks_person(gate, path), "{path}");
        }
    }
    f.gate.set_mode(Mode::Plan);
    let verdict = f.gate.check(&Access::Write(mine.join("tools/a.ps1")));
    assert!(matches!(verdict, Verdict::Deny { .. }), "{verdict:?}");
}

#[test]
fn the_artifacts_of_the_project_change_like_its_files() {
    let mut f = fixture(ShellKind::PowerShell);
    let mine = f.gate.home.join("projects/mine-1");
    f.gate.artifacts = Some(mine.join("artifacts"));
    let write = |gate: &Gate, path: &str| gate.check(&Access::Write(mine.join(path)));
    for gate in [&f.gate, &f.gate.for_agent(false)] {
        assert_eq!(write(gate, "artifacts/notes.md"), Verdict::Allow);
        for path in ["artifacts/.git/config", "artifacts-2/a.md", "project.json"] {
            let verdict = write(gate, path);
            let asks = matches!(verdict, Verdict::Ask { person: true, .. });
            assert!(asks, "{path}: {verdict:?}");
        }
    }
    let script = format!("copy a.png {}", mine.join("artifacts/a.png").display());
    let verdict = f.gate.check(&Access::Shell(script));
    assert!(
        !matches!(verdict, Verdict::Ask { person: true, .. }),
        "{verdict:?}"
    );
    f.gate.set_mode(Mode::Ask);
    let verdict = write(&f.gate, "artifacts/notes.md");
    assert!(
        matches!(verdict, Verdict::Ask { person: false, .. }),
        "{verdict:?}"
    );
    f.gate.set_mode(Mode::Plan);
    let verdict = write(&f.gate, "artifacts/notes.md");
    assert!(matches!(verdict, Verdict::Deny { .. }), "{verdict:?}");
}

#[test]
fn a_deletion_that_the_sandbox_stops_does_not_ask() {
    let mut f = fixture(ShellKind::PowerShell);
    let script = r"Remove-Item .pony/clickpath.txt -Force";
    f.asks_the_person(script);
    f.gate.sandboxed = true;
    for gate in [&f.gate, &f.gate.for_agent(false)] {
        let verdict = gate.check(&Access::Shell(script.into()));
        assert!(
            matches!(&verdict, Verdict::Deny { reason } if reason.contains("outside_sandbox")),
            "{verdict:?}"
        );
    }
    // Outside the sandbox it works, so that is for the person to decide.
    let outside = f.gate.check(&Access::Unsandboxed(script.into()));
    assert!(matches!(outside, Verdict::Ask { person: true, .. }));
    f.asks_the_person(r"Remove-Item .git/config");
}
