use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::Command,
};

use crate::Options;

#[derive(Debug)]
pub enum System {}

impl System {
    pub fn new(_: &Options, _: &Path) -> Result<Self, String> {
        Err("there is none for this operating system".into())
    }

    pub fn network(&self) -> Result<(), &str> {
        match *self {}
    }

    pub fn pipes(&self) -> Result<(), &str> {
        match *self {}
    }

    pub fn prepare(&self, _: &Options, _: &Path, _: &[PathBuf]) -> io::Result<()> {
        match *self {}
    }

    pub fn closed_path(&self, _: &Options, _: &Path, _: &str) -> Option<String> {
        match *self {}
    }

    pub fn command(&self, _: &Options, _: &Path, _: &[PathBuf]) -> Command {
        match *self {}
    }
}

pub fn run_helper(_: impl Iterator<Item = OsString>) -> io::Result<i32> {
    Err(io::ErrorKind::Unsupported.into())
}

pub use crate::no_setup::*;
