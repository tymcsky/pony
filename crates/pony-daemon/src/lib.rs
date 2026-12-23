//! How clients reach the background process that holds Pony's sessions.
//!
//! The process outlives the terminal or window that started it, and all clients see the same
//! sessions. [`Client`] connects to it, and starts it if it does not run. [`serve`] is the other
//! side, which hands the requests to a [`Service`].
//!
//! Whoever can send requests can also approve commands, so only the user's own programs may
//! connect. Commands in the sandbox cannot: on Linux and macOS they do not reach the socket, and on
//! Windows they may not write to the pipe.

mod client;
mod server;
mod socket;

pub use client::{Client, ConnectError, Incoming, Program};
pub use server::{Service, serve, talk};
pub use socket::{Listener, Stream};

use std::{fs, path::Path, time::UNIX_EPOCH};

/// A mark of a program file that changes when the program is updated.
pub fn build_of(program: &Path) -> String {
    let Ok(file) = fs::metadata(program) else {
        return String::new();
    };
    let changed = file.modified().ok();
    let changed = changed.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    let changed = changed.map_or(0, |time| time.as_millis());
    format!("{changed:x}-{:x}", file.len())
}

/// The folder with what clients need to find the process.
fn folder(home: &Path) -> std::path::PathBuf {
    home.join("daemon")
}

#[cfg(test)]
mod tests;
