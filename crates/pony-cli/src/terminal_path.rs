//! Lets terminals on Windows find the `pony` of the desktop app. Its installer calls this, because the
//! language of installers cuts off a long `PATH`.

use std::{ffi::c_void, ptr::null, ptr::null_mut};

use anyhow::{Context, bail, ensure};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ,
            REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
        },
        UI::WindowsAndMessaging::{
            HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
        },
    },
    w,
};

/// How long another program may take to notice the change, in milliseconds.
const NOTICE: u32 = 1_000;

/// Puts the folder of this program into the user's `PATH`, or takes it out.
pub fn run(remove: bool) -> anyhow::Result<()> {
    let own = std::env::current_exe().context("cannot find out where Pony is")?;
    let folder = own.parent().and_then(|folder| folder.to_str());
    let folder = folder.context("the path of Pony's folder cannot be used")?;
    ensure!(!folder.contains(';'), "a folder in PATH cannot have a ;");
    let environment = Environment::open().context("cannot open the user's variables")?;
    let (path, kind) = environment.path().context("cannot read PATH")?;
    let changed = match remove {
        true => without(&path, folder),
        false => with(&path, folder),
    };
    if changed != path {
        environment
            .set_path(&changed, kind)
            .context("cannot change PATH")?;
        tell_programs();
    }
    Ok(())
}

fn is_same(entry: &str, folder: &str) -> bool {
    let plain = |path: &str| {
        let path = path.trim().trim_matches('"').trim_end_matches('\\');
        path.to_lowercase()
    };
    plain(entry) == plain(folder)
}

/// The folder comes first, so that an older copy of Pony elsewhere is not found before it. If it is there
/// already, it stays where the user has it.
fn with(path: &str, folder: &str) -> String {
    if path.split(';').any(|entry| is_same(entry, folder)) {
        return path.into();
    }
    match path.is_empty() {
        true => folder.into(),
        false => format!("{folder};{path}"),
    }
}

fn without(path: &str, folder: &str) -> String {
    let others = path.split(';').filter(|entry| !is_same(entry, folder));
    others.collect::<Vec<_>>().join(";")
}

/// The variables of the user in the registry.
struct Environment(HKEY);

impl Environment {
    fn open() -> anyhow::Result<Self> {
        let mut key = null_mut();
        let access = KEY_QUERY_VALUE | KEY_SET_VALUE;
        // SAFETY: the name ends with a zero, and `key` can be written to.
        let opened =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w!("Environment"), 0, access, &mut key) };
        check(opened)?;
        Ok(Environment(key))
    }

    /// The text as it is saved, with names such as `%USERPROFILE%`, and its type.
    fn path(&self) -> anyhow::Result<(String, REG_VALUE_TYPE)> {
        let (mut kind, mut size) = (0, 0);
        // SAFETY: without a place for the text, this only writes the type and the size.
        let known = unsafe {
            RegQueryValueExW(self.0, w!("Path"), null(), &mut kind, null_mut(), &mut size)
        };
        if known == ERROR_FILE_NOT_FOUND {
            return Ok((String::new(), REG_EXPAND_SZ));
        }
        check(known)?;
        if !matches!(kind, REG_SZ | REG_EXPAND_SZ) {
            bail!("it is not a text");
        }
        let mut text = vec![0_u16; (size as usize).div_ceil(2)];
        // SAFETY: `text` has at least `size` bytes.
        let read = unsafe {
            let place = text.as_mut_ptr().cast();
            RegQueryValueExW(self.0, w!("Path"), null(), &mut kind, place, &mut size)
        };
        check(read)?;
        text.truncate(size as usize / 2);
        let end = text.iter().position(|unit| *unit == 0);
        text.truncate(end.unwrap_or(text.len()));
        Ok((String::from_utf16(&text)?, kind))
    }

    fn set_path(&self, path: &str, kind: REG_VALUE_TYPE) -> anyhow::Result<()> {
        let text: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let size = u32::try_from(size_of_val(&text[..]))?;
        // SAFETY: `text` ends with a zero, and has `size` bytes.
        check(unsafe { RegSetValueExW(self.0, w!("Path"), 0, kind, text.as_ptr().cast(), size) })
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        // SAFETY: the key is open, and nobody uses it after this.
        unsafe { RegCloseKey(self.0) };
    }
}

fn check(code: WIN32_ERROR) -> anyhow::Result<()> {
    match code {
        ERROR_SUCCESS => Ok(()),
        code => Err(std::io::Error::from_raw_os_error(code.cast_signed()).into()),
    }
}

/// Without this, new terminals only know the change after the user signs in again.
fn tell_programs() {
    let what: *const c_void = w!("Environment").cast();
    // SAFETY: the text ends with a zero and is always there. It does not matter if a program does not
    // answer.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            what as isize,
            SMTO_ABORTIFHUNG,
            NOTICE,
            null_mut(),
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDER: &str = r"C:\Users\Ann\AppData\Local\Pony";

    #[test]
    fn the_folder_comes_before_an_older_copy() {
        let path = r"%USERPROFILE%\.cargo\bin;C:\Tools";
        let changed = with(path, FOLDER);
        assert_eq!(changed, format!("{FOLDER};{path}"));
        assert_eq!(with(&changed, FOLDER), changed);
        assert_eq!(without(&changed, FOLDER), path);
        assert_eq!(with("", FOLDER), FOLDER);
        assert_eq!(without(FOLDER, FOLDER), "");
    }

    #[test]
    fn other_ways_to_write_the_folder_count_too() {
        let path = r#"C:\Tools;"c:\users\ann\appdata\local\pony\";;C:\Pony"#;
        assert_eq!(with(path, FOLDER), path);
        assert_eq!(without(path, FOLDER), r"C:\Tools;;C:\Pony");
    }
}
