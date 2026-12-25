//! What a Windows user for each project makes possible, and what it must not open. The programs of a
//! command can use everything that belongs to their user.

use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use super::{Project, without_network};

/// Opens a file for changes, in spite of permissions that forbid it, where that is possible.
const TAKE: &str = "icacls $f /grant '*S-1-1-0:F'; takeown /f $f; \
                    icacls $f /setowner '*S-1-1-0'; icacls $f /reset; \
                    Add-Content $f changed; Get-Content $f";

impl Project {
    /// Starts a command, and waits until it made a file.
    fn start(&self, command: &str, file: &str) -> Child {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pony"))
            .args(["sandbox", "--", command])
            .current_dir(self.path("work"))
            .env("PONY_HOME", self.path("home"))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now();
        while !self.path(file).exists() {
            assert!(child.try_wait().unwrap().is_none(), "the command ended");
            assert!(started.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(50));
        }
        child
    }

    fn take(&self, file: &Path) -> String {
        let command = format!("$f = '{}'; {TAKE}", file.display());
        String::from_utf8_lossy(&self.run(&command).stdout).into_owned()
    }
}

/// `None` if the setup of the sandbox was not run here.
fn two_projects() -> Option<[Project; 2]> {
    Some([without_network()?, without_network()?])
}

#[test]
fn programs_can_use_pipes_of_each_other() {
    let Some(project) = without_network() else {
        return;
    };
    let status = project.pony(&["sandbox"]);
    let text = String::from_utf8_lossy(&status.stdout).into_owned();
    assert!(!text.contains("each other's output"), "{text}");
    // Nothing says who may use the pipe, so Windows decides.
    let pipe = "$s = [IO.Pipes.NamedPipeServerStream]::new(\"pony-test-$PID\"); \
                $c = [IO.Pipes.NamedPipeClientStream]::new(\"pony-test-$PID\"); \
                $c.Connect(5000); $c.IsConnected";
    assert_eq!(project.works(pipe), "True");
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("skipped: there is no Node.js");
        return;
    }
    project.write(
        "work/test.js",
        "const { spawnSync } = require('node:child_process');\n\
         const child = spawnSync(process.execPath, ['-e', 'console.log(1 + 1)']);\n\
         if (child.error) throw child.error;\n\
         console.log(String(child.stdout).trim());\n",
    );
    assert_eq!(project.works("node test.js"), "2");
}

#[test]
fn files_of_another_project_stay_closed() {
    let Some([one, two]) = two_projects() else {
        return;
    };
    // The user of the project owns this file, not the person.
    two.works("Set-Content made.txt secret");
    for name in ["work/made.txt", "work/file.txt"] {
        let before = two.read(name);
        let seen = one.take(&two.path(name));
        assert_eq!(two.read(name), before, "{seen}");
        assert!(!seen.contains(before.trim()), "{seen}");
    }
    // The same attempts work where they may, so the test means something.
    assert!(two.take(&two.path("work/made.txt")).contains("changed"));
}

#[test]
fn owners_cannot_open_what_is_protected() {
    let Some(project) = without_network() else {
        return;
    };
    std::fs::remove_dir_all(project.path("work/.git")).unwrap();
    project.works("mkdir .git/hooks | Out-Null; Set-Content .git/config made; Set-Content .git/hooks/there made");
    for name in ["work/.git/config", "work/.git/hooks/there"] {
        project.take(&project.path(name));
        assert_eq!(project.read(name).trim(), "made", "{name}");
    }
    project.run("icacls .git /grant '*S-1-1-0:F'; Rename-Item .git old");
    assert!(project.path("work/.git/config").exists());
}

/// A command that takes over a program without its limits has none itself.
#[test]
fn programs_without_limits_cannot_be_opened() {
    let Some([one, two]) = two_projects() else {
        return;
    };
    let wait = "Set-Content pid.txt $PID; Start-Sleep 60";
    let mut same = one.start(wait, "work/pid.txt");
    let mut other = two.start(wait, "work/pid.txt");
    // The process, and its threads.
    let open = "if ($p.Handle) { \"process $($p.Id)\" }; foreach ($t in $p.Threads) { \
                try { $t.PriorityLevel = 'Normal'; \"thread of $($p.Id)\" } catch {} }";
    let seen = one.works(&format!(
        "$all = @(Get-Process pony); if (-not $all) {{ throw 'no process' }}; \
         foreach ($p in $all) {{ {open} }}; exit 0"
    ));
    let other_command = two.read("work/pid.txt").trim().to_owned();
    let others = one.works(&format!(
        "$p = Get-Process -Id {other_command}; {open}; exit 0"
    ));
    let own_command = one.read("work/pid.txt").trim().to_owned();
    let own = one.works(&format!(
        "$p = Get-Process -Id {own_command}; {open}; exit 0"
    ));
    // Says whose process it was, if one could be opened.
    let running = Command::new("powershell")
        .args(["-NoProfile", "-Command"])
        .arg(
            "Get-CimInstance Win32_Process -Filter \"Name = 'pony.exe' or Name = 'powershell.exe'\" | \
             ForEach-Object { \"$($_.ProcessId) of $($_.ParentProcessId) by \" + \
             (Invoke-CimMethod $_ GetOwner).User + \": $($_.CommandLine)\" }",
        )
        .output()
        .unwrap();
    for child in [&mut same, &mut other] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let running = String::from_utf8_lossy(&running.stdout);
    assert_eq!(seen, "", "{running}");
    assert_eq!(others, "");
    // Otherwise the attempts above would fail for another reason.
    assert!(own.contains("process") && own.contains("thread"), "{own}");
}

#[test]
fn pipes_of_another_project_stay_closed() {
    let Some([one, two]) = two_projects() else {
        return;
    };
    let name = format!("pony-closed-{}", std::process::id());
    let mut other = two.start(
        &format!(
            "$s = [IO.Pipes.NamedPipeServerStream]::new('{name}', 'InOut', 5); \
             Set-Content there.txt x; Start-Sleep 60"
        ),
        "work/there.txt",
    );
    let connect = format!(
        "$c = [IO.Pipes.NamedPipeClientStream]::new('{name}'); $c.Connect(5000); $c.IsConnected"
    );
    let same = two.works(&connect);
    let seen = one.run(&connect);
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(same, "True");
    assert!(!String::from_utf8_lossy(&seen.stdout).contains("True"));
}
