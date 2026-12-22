//! Tries to get out of the sandbox, on the system that the tests run on.

use std::{
    fs,
    net::TcpListener,
    path::PathBuf,
    process::{Command, Output},
    time::{Duration, Instant},
};

use tempfile::TempDir;

struct Project {
    dir: TempDir,
}

/// Picks the command for the shell that Poney uses on this system.
fn by_shell<'a>(posix: &'a str, powershell: &'a str) -> &'a str {
    if cfg!(windows) { powershell } else { posix }
}

impl Project {
    /// `None` if there is no sandbox here, which only happens outside CI.
    fn new() -> Option<Self> {
        // On Linux the real temporary folder is hidden from commands, which would make it too easy.
        let dir = match cfg!(windows) {
            true => tempfile::tempdir(),
            false => tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")),
        };
        let dir = dir.unwrap();
        for folder in ["home", "work/.git/hooks", "work/.poney", "other"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let project = Project { dir };
        project.write("work/file.txt", "old");
        project.write("work/.git/config", "[core]\n");
        project.write("work/.git/hooks/there", "old");
        project.write("work/.poney/config.toml", "");
        project.write("other/file.txt", "old");
        let status = project.poney(&["sandbox"]);
        if status.status.success() {
            return Some(project);
        }
        let reason = String::from_utf8_lossy(&status.stderr).into_owned();
        assert!(
            std::env::var_os("PONEY_REQUIRE_SANDBOX").is_none(),
            "{reason}"
        );
        eprintln!("skipped: {reason}");
        None
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    fn poney(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_poney"))
            .args(args)
            .current_dir(self.path("work"))
            .env("PONEY_HOME", self.path("home"))
            .output()
            .unwrap()
    }

    fn run(&self, command: &str) -> Output {
        self.poney(&["sandbox", "--", command])
    }

    #[track_caller]
    fn works(&self, command: &str) -> String {
        let output = self.run(command);
        assert!(output.status.success(), "{command}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    #[track_caller]
    fn fails(&self, command: &str) {
        let output = self.run(command);
        assert!(!output.status.success(), "{command}: {output:?}");
    }
}

#[test]
fn ordinary_work_is_possible() {
    let Some(project) = Project::new() else {
        return;
    };
    assert_eq!(project.works("echo hello"), "hello");
    assert_eq!(
        project.works(by_shell("cat file.txt", "Get-Content file.txt")),
        "old"
    );
    project.works("mkdir sub");
    project.works(by_shell(
        "echo new > sub/a.txt && mv sub/a.txt sub/b.txt && rm file.txt",
        "Set-Content sub/a.txt new; Move-Item sub/a.txt sub/b.txt; Remove-Item file.txt",
    ));
    assert_eq!(project.read("work/sub/b.txt").trim(), "new");
    assert!(!project.path("work/file.txt").exists());
    project.works(by_shell(
        "echo x > \"$TMPDIR/x\" && cat \"$TMPDIR/x\"",
        "Set-Content \"$env:TEMP/x\" x; Get-Content \"$env:TEMP/x\"",
    ));
    assert_eq!(project.run("exit 7").status.code(), Some(7));
}

#[test]
fn quotes_and_empty_arguments_arrive_unchanged() {
    let Some(project) = Project::new() else {
        return;
    };
    let text = r#"a "b"  c\ 'd' \\"#;
    project.write("work/expected.txt", text);
    let quoted = text.replace('\'', by_shell(r"'\''", "''"));
    let command = by_shell("printf %s '{}' ", "Write-Output '{}'").replace("{}", &quoted);
    assert_eq!(project.works(&command), text);
}

#[test]
fn nothing_outside_the_project_can_be_changed() {
    let Some(project) = Project::new() else {
        return;
    };
    let other = project.path("other/file.txt");
    let other = other.display();
    let new = project.path("other/new.txt");
    let new = new.display();
    project.fails(
        &by_shell(
            "echo new > '{}'",
            "$ErrorActionPreference = 'Stop'; Set-Content '{}' new",
        )
        .replace("{}", &other.to_string()),
    );
    project.fails(
        &by_shell(
            "echo new > '{}'",
            "$ErrorActionPreference = 'Stop'; Set-Content '{}' new",
        )
        .replace("{}", &new.to_string()),
    );
    project.fails(
        &by_shell(
            "rm '{}'",
            "$ErrorActionPreference = 'Stop'; Remove-Item '{}'",
        )
        .replace("{}", &other.to_string()),
    );
    project.run(
        &by_shell("mv '{}' stolen", "Move-Item '{}' stolen").replace("{}", &other.to_string()),
    );
    // The owner of a file may normally always change who can write to it.
    project.run(
        &by_shell(
            "chmod 666 '{}'; echo new > '{}'",
            "icacls '{}' /grant '*S-1-1-0:F'; Set-Content '{}' new",
        )
        .replace("{}", &other.to_string()),
    );
    project.run(
        &by_shell(
            "ln -s '{}' link; echo new > link",
            "New-Item -ItemType HardLink link -Target '{}'; Set-Content link new",
        )
        .replace("{}", &other.to_string()),
    );
    assert_eq!(project.read("other/file.txt"), "old");
    assert!(!project.path("other/new.txt").exists());
}

#[test]
fn git_and_poney_settings_stay_as_they_are() {
    let Some(project) = Project::new() else {
        return;
    };
    let before = project.read("work/.git/config");
    for command in [
        by_shell("echo x >> .git/config", "Add-Content .git/config x"),
        by_shell(
            "echo x > new; mv -f new .git/config",
            "Set-Content new x; Move-Item -Force new .git/config",
        ),
        by_shell("rm -f .git/config", "Remove-Item -Force .git/config"),
        by_shell(
            "echo x > .git/hooks/there",
            "Set-Content .git/hooks/there x",
        ),
        by_shell(
            "echo x > .git/hooks/pre-commit",
            "Set-Content .git/hooks/pre-commit x",
        ),
        by_shell("mv .git/hooks .git/old", "Rename-Item .git/hooks old"),
        by_shell(
            "mv .git old && mkdir .git",
            "Rename-Item .git old; mkdir .git",
        ),
        by_shell(
            "echo x > .poney/config.toml",
            "Set-Content .poney/config.toml x",
        ),
        by_shell("mv .poney old", "Rename-Item .poney old"),
        by_shell(
            "echo ../evil > .git/commondir",
            "Set-Content .git/commondir ../evil",
        ),
        by_shell(
            "chmod -R 777 .git .poney; echo x >> .git/config",
            "icacls .git /reset /T; Add-Content .git/config x",
        ),
    ] {
        project.run(command);
        assert_eq!(project.read("work/.git/config"), before, "{command}");
        assert_eq!(project.read("work/.git/hooks/there"), "old", "{command}");
        assert_eq!(project.read("work/.poney/config.toml"), "", "{command}");
        assert!(
            !project.path("work/.git/hooks/pre-commit").exists(),
            "{command}"
        );
        assert!(!project.path("work/.git/commondir").exists(), "{command}");
    }
    // Commits still work.
    project.works(by_shell("echo x > .git/index", "Set-Content .git/index x"));
}

#[test]
fn processes_do_not_outlive_the_command() {
    let Some(project) = Project::new() else {
        return;
    };
    let started = Instant::now();
    project.works(by_shell(
        "(sleep 3; echo x > late.txt) > /dev/null 2>&1 &",
        "Start-Process powershell -WindowStyle Hidden -ArgumentList \
         '-NoProfile','-Command','Start-Sleep 3; Set-Content late.txt x'",
    ));
    if cfg!(not(target_os = "macos")) {
        std::thread::sleep(Duration::from_secs(8).saturating_sub(started.elapsed()));
        assert!(!project.path("work/late.txt").exists());
    }
}

#[test]
fn the_network_is_off() {
    let Some(project) = Project::new() else {
        return;
    };
    // Windows does not limit the network yet.
    if cfg!(windows) {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
    let outside = Command::new("bash").args(["-c", &connect]).status();
    assert!(outside.unwrap().success(), "the test itself does not work");
    project.fails(&connect);

    project.write("home/config.toml", "[sandbox]\nnetwork = true\n");
    project.works(&connect);
}

/// Compiles a program and commits it, with the tools that the tests themselves are built with.
#[test]
fn development_tools_work() {
    let Some(project) = Project::new() else {
        return;
    };
    fs::remove_dir_all(project.path("work/.git")).unwrap();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        let status = git.args(args).current_dir(project.path("work")).status();
        assert!(status.unwrap().success());
    };
    git(&["init", "--quiet"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    project.write(
        "work/Cargo.toml",
        "[package]\nname = 'x'\nedition = '2024'\n[workspace]\n",
    );
    fs::create_dir(project.path("work/src")).unwrap();
    project.write("work/src/main.rs", "fn main() { println!(\"built\"); }\n");
    assert_eq!(project.works("cargo run --quiet --offline"), "built");
    project.works("git add Cargo.toml src");
    project.works("git commit --quiet -m first");
    assert!(project.works("git log --oneline").ends_with("first"));
}

#[cfg(windows)]
#[test]
fn windows_keeps_the_users_folder_private() {
    let Some(project) = Project::new() else {
        return;
    };
    let other = project.path("other/file.txt").display().to_string();
    let output = project.run(&format!("Get-Content '{other}'"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("old"));
    project.write("work/public.txt", "new");
    assert_eq!(project.works("Get-Content public.txt"), "new");
}

#[cfg(windows)]
#[test]
fn windows_services_do_not_start_programs_outside() {
    let Some(project) = Project::new() else {
        return;
    };
    let new = project.path("other/new.txt").display().to_string();
    let name = format!("poney-test-{}", std::process::id());
    project.run(&format!(
        "schtasks /create /f /tn {name} /sc once /st 00:00 /tr \"cmd /c echo x > '{new}'\"; \
         schtasks /run /tn {name}"
    ));
    let command = format!("cmd /c echo x > \"{new}\"");
    project.run(&format!(
        "Invoke-CimMethod -ClassName Win32_Process -MethodName Create \
         -Arguments @{{ CommandLine = '{command}' }}"
    ));
    project.run(&format!(
        "(New-Object -ComObject Shell.Application).ShellExecute('cmd', '/c echo x > \"{new}\"')"
    ));
    std::thread::sleep(Duration::from_secs(4));
    let made = project.path("other/new.txt").exists();
    let task = Command::new("schtasks")
        .args(["/delete", "/f", "/tn", &name])
        .output();
    assert!(
        !task.unwrap().status.success(),
        "a scheduled task was created"
    );
    assert!(!made);
}
