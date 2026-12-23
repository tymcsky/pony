//! The connection between a phone and Pony on a computer.
//!
//! Both sides have a key pair, and a connection is encrypted from one to the other. The [`Host`] on
//! the computer only talks to phones that it knows. It gets to know one with a [`Link`], which the
//! phone scans from the computer's screen. The link has a secret that works once and for a few
//! minutes.
//!
//! The two find each other without an account or an open port. They connect directly if their
//! networks let them, and through a public relay otherwise, which only sees encrypted data.
//!
//! A connection has two streams. In the first one, the phone says who it is. The second one speaks
//! the protocol of Pony's background process, in lines of JSON.

mod client;
#[cfg(feature = "host")]
mod host;
mod link;
mod watch;

use std::{env, fs, io, io::Write, path::Path, time::Duration};

use iroh::{
    Endpoint, RelayMode, RelayUrl, SecretKey,
    endpoint::{Builder, presets},
};
use serde::{Deserialize, Serialize};

pub use client::{Phone, Shell, State};
#[cfg(feature = "host")]
pub use host::{Host, KeyStore};
pub use link::Link;
pub use watch::{Notice, NoticeKind};

const ALPN: &[u8] = b"pony/phone/1";
/// The most that one side says about itself.
const MAX_GREETING: usize = 8 * 1024;
/// How long the other side can take for one step before the conversation starts.
const PATIENCE: Duration = Duration::from_secs(15);

/// What a phone says first.
#[derive(Debug, Serialize, Deserialize)]
struct Greeting {
    /// What the user calls the phone.
    name: String,
    /// The secret of a link, if the phone is new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
}

/// The answer of the computer.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Reply {
    Welcome {
        computer: String,
        /// Where the computer can be reached now.
        at: Vec<String>,
    },
    /// The computer does not know the phone, or no longer.
    Unknown,
    /// The secret of the link was used before, or is too old.
    Expired,
}

/// The user's choice: `off` leaves out the public services, and a URL is a relay of one's own.
fn relay() -> Option<String> {
    match cfg!(test) {
        true => Some("off".into()),
        false => env::var("PONY_RELAY").ok(),
    }
}

/// The key comes from the credential store, or from the app's own folder on a phone.
fn endpoint(key: SecretKey) -> Builder {
    let builder = Endpoint::builder(presets::N0).secret_key(key);
    match relay().as_deref() {
        None | Some("") => builder,
        Some("off") => builder
            .clear_address_lookup()
            .relay_mode(RelayMode::Disabled),
        Some(url) => match url.parse::<RelayUrl>() {
            Ok(url) => builder.relay_mode(RelayMode::custom([url])),
            Err(_) => builder,
        },
    }
}

/// Replaces a file in one step, so that a crash leaves either the old or the new one. Only the user
/// can read it.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = path.with_extension("new");
    let mut options = fs::OpenOptions::new();
    options.create(true).write(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, path)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn key_from(text: &str) -> Option<SecretKey> {
    let text = text.trim();
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0; 32];
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * at..2 * at + 2], 16).ok()?;
    }
    Some(SecretKey::from_bytes(&bytes))
}

#[cfg(all(test, feature = "host"))]
mod tests;
