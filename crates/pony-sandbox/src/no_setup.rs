//! For systems that can block the network without a setup.

use std::{io, path::Path};

fn no_setup() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "only Windows needs a setup for the sandbox",
    )
}

pub fn describe_setup(_: bool) -> io::Result<String> {
    Err(no_setup())
}

pub fn change_setup(_: bool) -> io::Result<()> {
    Err(no_setup())
}

pub fn close_folders(_: &Path) -> io::Result<()> {
    Err(no_setup())
}
