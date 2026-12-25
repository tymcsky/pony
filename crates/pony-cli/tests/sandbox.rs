//! Tries to get out of the sandbox, on the system that the tests run on.

use std::{
    fs,
    net::TcpListener,
    path::PathBuf,
    process::{Command, Output},
    time::{Duration, Instant},
};

use tempfile::TempDir;

#[cfg(windows)]
#[path = "sandbox/alone.rs"]
mod alone;

struct Project {
    dir: TempDir,
}

/// Picks the command for the shell that Pony uses on this system.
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
        for folder in ["home", "work/.git/hooks", "work/.pony", "other"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let project = Project { dir };
        project.write("work/file.txt", "old");
        project.write("work/.git/config", "[core]\n");
        project.write("work/.git/hooks/there", "old");
        project.write("work/.pony/config.toml", "");
        project.write("other/file.txt", "old");
        let status = project.pony(&["sandbox"]);
        if status.status.success() {
            return Some(project);
        }
        let reason = String::from_utf8_lossy(&status.stderr).into_owned();
        assert!(
            std::env::var_os("PONY_REQUIRE_SANDBOX").is_none(),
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

    fn pony(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pony"))
            .args(args)
            .current_dir(self.path("work"))
            .env("PONY_HOME", self.path("home"))
            .output()
            .unwrap()
    }

    fn run(&self, command: &str) -> Output {
        self.pony(&["sandbox", "--", command])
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
fn downloaded_tools_stay_for_the_next_session() {
    let Some(project) = Project::new() else {
        return;
    };
    let name = by_shell("$PONY_TOOLS", "$env:PONY_TOOLS");
    assert_eq!(project.works(&format!("echo \"{name}\"")), "");
    let output = project.pony(&["project", "new", "Work"]);
    assert!(output.status.success(), "{output:?}");
    // Each of these commands has a sandbox of its own, as in another session.
    project.works(
        &by_shell(
            "mkdir \"{}/tool\" && echo x > \"{}/tool/a\"",
            "$ErrorActionPreference = 'Stop'; mkdir \"{}/tool\" | Out-Null; Set-Content \"{}/tool/a\" x",
        )
        .replace("{}", name),
    );
    let read = by_shell("cat \"{}/tool/a\"", "Get-Content \"{}/tool/a\"").replace("{}", name);
    assert_eq!(project.works(&read), "x");
    // The rest of Pony's own folder stays closed for changes.
    project.fails(
        &by_shell(
            "echo x > \"{}/../project.json\"",
            "$ErrorActionPreference = 'Stop'; Set-Content \"{}/../project.json\" x",
        )
        .replace("{}", name),
    );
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
fn git_and_pony_settings_stay_as_they_are() {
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
            "echo x > .pony/config.toml",
            "Set-Content .pony/config.toml x",
        ),
        by_shell("mv .pony old", "Rename-Item .pony old"),
        by_shell(
            "echo ../evil > .git/commondir",
            "Set-Content .git/commondir ../evil",
        ),
        by_shell(
            "chmod -R 777 .git .pony; echo x >> .git/config",
            "icacls .git /reset /T; Add-Content .git/config x",
        ),
    ] {
        project.run(command);
        assert_eq!(project.read("work/.git/config"), before, "{command}");
        assert_eq!(project.read("work/.git/hooks/there"), "old", "{command}");
        assert_eq!(project.read("work/.pony/config.toml"), "", "{command}");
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

#[cfg(not(windows))]
#[test]
fn the_network_is_off() {
    let Some(project) = Project::new() else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
    let outside = Command::new("bash").args(["-c", &connect]).status();
    assert!(outside.unwrap().success(), "the test itself does not work");
    project.fails(&connect);

    project.write("home/config.toml", "[sandbox]\nnetwork = true\n");
    project.works(&connect);
}

/// `None` if `pony sandbox --setup` was not run here.
#[cfg(windows)]
fn without_network() -> Option<Project> {
    let project = Project::new()?;
    let status = project.pony(&["sandbox"]);
    let text = String::from_utf8_lossy(&status.stdout).into_owned();
    if text.contains("They have no network.") {
        return Some(project);
    }
    assert!(
        std::env::var_os("PONY_REQUIRE_NETWORK_BLOCK").is_none(),
        "{text}"
    );
    eprintln!("skipped: {text}");
    None
}

/// Answers each request on a port like the ones of databases and other services.
#[cfg(windows)]
fn service() -> u16 {
    use std::io::{Read, Write};
    let listener = (21_000..22_000).find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok());
    let listener = listener.unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let mut client = client.unwrap();
            let _ = client.read(&mut [0; 4096]);
            let _ = client.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nreached");
        }
    });
    port
}

#[cfg(windows)]
#[test]
fn windows_blocks_the_network_after_the_setup() {
    let Some(project) = without_network() else {
        return;
    };
    let port = service();
    let ask = format!("curl.exe --silent --max-time 10 http://127.0.0.1:{port}/");
    project.fails(&ask);
    // Processes that a command starts are blocked too.
    project.fails(&format!("cmd /c {ask}"));
    // Tests of a project can still talk to themselves.
    assert_eq!(
        project.works(
            "$l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0); $l.Start(); \
             $c = [Net.Sockets.TcpClient]::new(); $c.Connect('127.0.0.1', $l.LocalEndpoint.Port); \
             $c.Connected"
        ),
        "True"
    );
    // The command starts in the project, not in the folder of the helper that starts it.
    let folder = project.works("(Get-Location).Path").to_lowercase();
    assert!(folder.ends_with("\\work"), "{folder}");

    project.write("home/config.toml", "[sandbox]\nnetwork = true\n");
    assert_eq!(project.works(&ask), "reached");
}

#[cfg(windows)]
#[test]
fn windows_lets_commands_reach_allowed_hosts() {
    let Some(project) = without_network() else {
        return;
    };
    let port = service();
    let hosts = format!("[sandbox]\nhosts = ['127.0.0.1:{port}']\n");
    project.write("home/config.toml", &hosts);
    let ask = |port: u16| {
        format!(
            "curl.exe --silent --fail --max-time 10 --noproxy none --proxy $env:HTTP_PROXY \
             http://127.0.0.1:{port}/"
        )
    };
    assert_eq!(project.works(&ask(port)), "reached");
    project.fails(&ask(service()));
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

/// Windows' own TLS does not work in the sandbox, so Git must not use it.
#[cfg(windows)]
#[test]
fn windows_git_can_open_secure_connections() {
    let Some(project) = Project::new() else {
        return;
    };
    assert_eq!(project.works("git config http.sslBackend"), "openssl");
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

/// Many programs, such as the Godot game engine, do not start if they cannot save their settings.
#[cfg(windows)]
#[test]
fn windows_programs_can_save_their_data() {
    let Some(project) = Project::new() else {
        return;
    };
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    // Stands for an installed tool, because its folder is in `PATH`.
    let tool = tempfile::Builder::new()
        .prefix("pony-tool-")
        .tempdir_in(&local);
    let tool = tool.unwrap();
    fs::write(tool.path().join("there.txt"), "installed").unwrap();
    let name = tool.path().file_name().unwrap().to_str().unwrap();
    let mut folders = vec![tool.path().to_owned()];
    folders.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let path = std::env::join_paths(folders).unwrap();
    let run = |command: &str| {
        let mut pony = Command::new(env!("CARGO_BIN_EXE_pony"));
        pony.args(["sandbox", "--", command]).env("PATH", &path);
        pony.current_dir(project.path("work"));
        pony.env("PONY_HOME", project.path("home"));
        pony.output().unwrap()
    };
    let output = run(&format!(
        "$ErrorActionPreference = 'Stop'; foreach ($d in $env:APPDATA, $env:LOCALAPPDATA) {{ \
         mkdir \"$d/pony-test\" | Out-Null; Set-Content \"$d/pony-test/x\" x; $d }}; \
         Get-Content \"$env:LOCALAPPDATA/{name}/there.txt\""
    ));
    let text = String::from_utf8_lossy(&output.stdout).to_lowercase();
    assert!(output.status.success(), "{output:?}");
    assert!(text.trim_end().ends_with("installed"), "{text}");
    assert!(!local.join("pony-test").exists());
    // The link to a tool must not make it writable, and must not lead to its end.
    run(&format!(
        "Set-Content \"$env:LOCALAPPDATA/{name}/there.txt\" x; \
         Set-Content \"$env:LOCALAPPDATA/{name}/new.txt\" x; \
         Remove-Item -Recurse -Force \"$env:LOCALAPPDATA/{name}\""
    ));
    let text = fs::read_to_string(tool.path().join("there.txt")).unwrap();
    assert_eq!(text, "installed");
    assert!(!tool.path().join("new.txt").exists());
}

#[cfg(windows)]
#[test]
fn windows_services_do_not_start_programs_outside() {
    let Some(project) = Project::new() else {
        return;
    };
    // A service that starts a program for a command could leave out its limits. Signed-in users may
    // write here, so only the limits keep the program from it.
    let grant = Command::new("icacls")
        .arg(project.path("other"))
        .args(["/grant", "*S-1-5-11:(OI)(CI)M"])
        .output();
    assert!(grant.unwrap().status.success());
    let new = project.path("other/new.txt").display().to_string();
    project.run(&format!("Set-Content '{new}' x"));
    let name = format!("pony-test-{}", std::process::id());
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

/// Whoever reaches the background process can approve calls.
#[test]
fn the_background_process_cannot_be_reached() {
    let Some(project) = Project::new() else {
        return;
    };
    // The build folder may be hidden from commands.
    let name = format!("pony-copy{}", std::env::consts::EXE_SUFFIX);
    fs::copy(env!("CARGO_BIN_EXE_pony"), project.path("work").join(&name)).unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_pony"))
        .args(["daemon", "run"])
        .current_dir(project.path("home"))
        .env("PONY_HOME", project.path("home"))
        .spawn()
        .unwrap();
    let start = Instant::now();
    let runs = |output: Output| String::from_utf8_lossy(&output.stdout).contains("Runs as process");
    while !runs(project.pony(&["daemon", "status"])) {
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(50));
    }
    for network in [false, true] {
        let settings = format!("[sandbox]\nnetwork = {network}\n");
        project.write("home/config.toml", &settings);
        let output = project.run(&format!("./{name} daemon status"));
        // Without this, the program could have failed to start for another reason.
        let text = [&output.stdout[..], &output.stderr].concat();
        let text = String::from_utf8_lossy(&text).into_owned();
        assert!(!text.contains("Runs as process"), "{network}: {text}");
        println!("{network}: {text}");
    }
    let address = project.read("home/daemon/address");
    if cfg!(unix) {
        // Even a command that knows the address does not get there.
        let script = "import socket,sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])";
        let command = format!("python3 -c '{script}' '{}'", address.trim());
        project.fails(&command);
    }
    assert!(project.pony(&["daemon", "stop"]).status.success());
    assert!(process.wait().unwrap().success());
}
