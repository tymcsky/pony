//! Finds and ends processes, with the tools that each system brings.

use std::{process::Stdio, time::Duration};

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

pub async fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    detach(&mut command);
    let output = timeout(LIMIT, command.output()).await;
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
        let filter = format!("PID eq {pid}");
        let list = output("tasklist", &["/FI", &filter, "/FO", "CSV", "/NH"]).await?;
        let name = list.trim_start().strip_prefix('"');
        let name = name.and_then(|rest| rest.split_once('"'));
        let name = name.map_or_else(|| format!("process {pid}"), |(name, _)| name.into());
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

pub async fn is_alive(pid: u32) -> bool {
    let pid = pid.to_string();
    if cfg!(windows) {
        let filter = format!("PID eq {pid}");
        let list = output("tasklist", &["/FI", &filter, "/FO", "CSV", "/NH"]).await;
        return list.is_ok_and(|list| list.contains(&format!("\"{pid}\"")));
    }
    let list = output("ps", &["-o", "stat=", "-p", &pid]).await;
    // One that has ended, but whose end nobody has noticed, is not alive.
    list.is_ok_and(|list| !list.trim().is_empty() && !list.trim().starts_with('Z'))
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
    }
}
