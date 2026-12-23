//! Finds and ends processes, with the tools that each system brings.

use std::{path::Path, process::Stdio, time::Duration};

use tokio::{process::Command, time::timeout};

const LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq)]
pub struct Owner {
    pub pid: u32,
    pub name: String,
}

/// Lets a program go on when Pony ends, and hides its window.
pub fn detach(command: &mut Command) {
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    command.process_group(0);
}

/// Gives a program its options. cmd reads the text after `/c` in its own way, and wants quotes
/// around all of it.
pub fn pass(command: &mut Command, program: &Path, args: &[String]) {
    #[cfg(windows)]
    if let [first, text] = args
        && first.eq_ignore_ascii_case("/c")
        && program
            .file_stem()
            .is_some_and(|name| name.eq_ignore_ascii_case("cmd"))
    {
        command.raw_arg(format!("/d /s /c \"{text}\""));
        return;
    }
    let _ = program;
    command.args(args);
}

pub async fn output(program: &str, args: &[&str]) -> Result<String, String> {
    output_within(LIMIT, program, args).await
}

pub async fn output_within(
    limit: Duration,
    program: &str,
    args: &[&str],
) -> Result<String, String> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    detach(&mut command);
    let output = timeout(limit, command.output()).await;
    let output = output.map_err(|_| format!("{program} does not answer."))?;
    let output = output.map_err(|error| format!("Cannot run {program}: {error}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Which process listens on a port of this computer.
pub async fn listening(port: u16) -> Result<Option<Owner>, String> {
    if cfg!(windows) {
        let table = output("netstat", &["-ano", "-p", "TCP"]).await?;
        let Some(pid) = read_netstat(&table, port) else {
            return Ok(None);
        };
        let name = read_tasklist(&task(&pid.to_string()).await?);
        let name = name.unwrap_or_else(|| format!("process {pid}"));
        return Ok(Some(Owner { pid, name }));
    }
    let only = format!("-iTCP:{port}");
    let list = output("lsof", &["-nP", &only, "-sTCP:LISTEN", "-Fpc"]).await?;
    Ok(read_lsof(&list))
}

/// The columns are the protocol, both addresses, the state in the user's language, and the process.
fn read_netstat(table: &str, port: u16) -> Option<u32> {
    let end = format!(":{port}");
    table.lines().find_map(|line| {
        let columns: Vec<_> = line.split_whitespace().collect();
        let [_, own, other, .., pid] = columns[..] else {
            return None;
        };
        // Only a process that listens has no other side.
        (own.ends_with(&end) && other.ends_with(":0")).then(|| pid.parse().ok())?
    })
}

fn read_lsof(list: &str) -> Option<Owner> {
    let find = |mark| list.lines().find_map(|line| line.strip_prefix(mark));
    Some(Owner {
        pid: find('p')?.parse().ok()?,
        name: find('c').unwrap_or("another program").into(),
    })
}

/// The program that runs as this process, or `None` if there is none.
pub async fn program_of(pid: u32) -> Option<String> {
    let pid = pid.to_string();
    if cfg!(windows) {
        return read_tasklist(&task(&pid).await.ok()?);
    }
    let list = output("ps", &["-o", "stat=,comm=", "-p", &pid])
        .await
        .ok()?;
    let (state, path) = list.trim().split_once(char::is_whitespace)?;
    // One that has ended, but whose end nobody has noticed, does not run.
    let name = path.trim().rsplit('/').next()?;
    (!state.starts_with('Z')).then(|| name.to_owned())
}

async fn task(pid: &str) -> Result<String, String> {
    let filter = format!("PID eq {pid}");
    output("tasklist", &["/FI", &filter, "/FO", "CSV", "/NH"]).await
}

/// Without such a process, there is a sentence instead of a line with quotes.
fn read_tasklist(list: &str) -> Option<String> {
    let (name, _) = list.trim_start().strip_prefix('"')?.split_once('"')?;
    Some(name.into())
}

/// Ends a process and the ones that it started.
pub async fn end(pid: u32) -> Result<(), String> {
    let pid = pid.to_string();
    if cfg!(windows) {
        // Programs without a window cannot be asked.
        output("taskkill", &["/PID", &pid, "/T", "/F"]).await?;
    } else {
        output("kill", &[&pid]).await?;
    }
    Ok(())
}

/// Ends a process that Pony started with [`detach`], and the ones that it started. A command can
/// be a shell or a tool that has the server as a child.
pub async fn end_all(pid: u32) -> Result<(), String> {
    if cfg!(windows) {
        return end(pid).await;
    }
    // The one of the shell takes a group on every system.
    output("sh", &["-c", &format!("kill -s TERM -- -{pid}")]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_of_the_systems_are_read() {
        let table = "\r\nAktive Verbindungen\r\n\r\n  Proto  Lokale Adresse         Remoteadresse          Status           PID\r\n  \
                     TCP    127.0.0.1:50112        127.0.0.1:8080         HERGESTELLT     77\r\n  \
                     TCP    127.0.0.1:18080        0.0.0.0:0              ABHÖREN         5\r\n  \
                     TCP    127.0.0.1:8080         127.0.0.1:50112        HERGESTELLT     4242\r\n  \
                     TCP    127.0.0.1:8080         0.0.0.0:0              ABHÖREN         4242\r\n";
        assert_eq!(read_netstat(table, 8080), Some(4242));
        assert_eq!(read_netstat(table, 80), None);
        let owner = read_lsof("p12\ncllama-server\nf3\n").unwrap();
        assert_eq!((owner.pid, owner.name.as_str()), (12, "llama-server"));
        assert_eq!(read_lsof(""), None);
        let list = "\r\n\"llama-server.exe\",\"4242\",\"Console\",\"1\",\"900,000 K\"\r\n";
        assert_eq!(read_tasklist(list).as_deref(), Some("llama-server.exe"));
        assert_eq!(read_tasklist("INFO: No tasks are running."), None);
    }
}
