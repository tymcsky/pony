//! Gives each project a Windows user of its own.
//!
//! Windows lets a program use a pipe that another one made without saying who may use it only if
//! the user of both is among the identities that restrict the command. Naming that user opens
//! everything that belongs to it, so no other project may have the same one.
//!
//! The setup adds a fixed number of users. A project keeps its user for as long as its folder
//! exists. The folder is known by the number that the file system gives it, because a folder that
//! was only renamed still has files that belong to the user.

use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::null,
};

use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        ExtendedFileIdType, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_128, FILE_ID_DESCRIPTOR,
        FILE_ID_DESCRIPTOR_0, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandleEx, OpenFileById,
    },
};

use super::{Handle, account, check};

const LIST: &str = "projects";
const NEW_LIST: &str = "projects.new";
const LOCK: &str = "projects.lock";
/// What [`choose`] leaves in the folder of the saved users.
pub const FILES: [&str; 3] = [LIST, NEW_LIST, LOCK];

/// What the file system calls a folder, whatever its name is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Id {
    volume: u64,
    file: u128,
}

/// The user of a project.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    user: String,
    id: Id,
    /// The project may change other folders too. They outlive it and have files of its user, so
    /// nobody else gets that user.
    keep: bool,
    path: PathBuf,
}

impl Entry {
    fn read(line: &str) -> Option<Self> {
        let mut parts = line.splitn(5, '\t');
        let mut next = || parts.next();
        Some(Entry {
            user: next()?.into(),
            id: Id {
                volume: u64::from_str_radix(next()?, 16).ok()?,
                file: u128::from_str_radix(next()?, 16).ok()?,
            },
            keep: next()? == "keep",
            path: next()?.into(),
        })
    }

    fn line(&self) -> String {
        let keep = if self.keep { "keep" } else { "free" };
        let (Id { volume, file }, path) = (self.id, self.path.display());
        format!("{}\t{volume:x}\t{file:x}\t{keep}\t{path}\n", self.user)
    }
}

/// Finds the user of a project among the names of all of them, or gives it one. `None` if there is
/// none left. `more` says that the project may change other folders too.
pub fn choose(users: &[&str], root: &Path, more: bool) -> io::Result<Option<String>> {
    let folder = account::folder()?;
    let lock = File::create(folder.join(LOCK))?;
    lock.lock()?;
    let text = match fs::read_to_string(folder.join(LIST)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        text => text?,
    };
    // Without a line, its user would be given to a second project.
    let damaged = || io::Error::other("the list of projects is damaged");
    let entries = text
        .lines()
        .map(|line| Entry::read(line).ok_or_else(damaged));
    let mut entries = entries.collect::<io::Result<Vec<_>>>()?;
    let id = id(&open(root)?)?;
    let Some(user) = pick(users, &entries, root, id, is_gone) else {
        return Ok(None);
    };
    let before = entries.iter().find(|entry| entry.id == id);
    let entry = Entry {
        user: user.clone(),
        id,
        keep: more || before.is_some_and(|entry| entry.keep),
        path: root.into(),
    };
    if before != Some(&entry) {
        entries.retain(|entry| entry.user != user);
        // The oldest one stays at the top.
        entries.push(entry);
        let text: String = entries.iter().map(Entry::line).collect();
        fs::write(folder.join(NEW_LIST), text)?;
        fs::rename(folder.join(NEW_LIST), folder.join(LIST))?;
    }
    Ok(Some(user))
}

/// Prefers users that never had a project, because a file that was moved out of a deleted project
/// still belongs to its user.
fn pick(
    users: &[&str],
    entries: &[Entry],
    root: &Path,
    id: Id,
    is_gone: impl Fn(&Entry) -> bool,
) -> Option<String> {
    if let Some(entry) = entries.iter().find(|entry| entry.id == id) {
        return Some(entry.user.clone());
    }
    // The folder was deleted, and made again.
    let again = entries.iter().find(|entry| entry.path == root);
    if let Some(entry) = again.filter(|entry| is_gone(entry)) {
        return Some(entry.user.clone());
    }
    let is_new = |user: &&&str| entries.iter().all(|entry| entry.user != **user);
    if let Some(user) = users.iter().find(is_new) {
        return Some((*user).into());
    }
    let mut old = entries.iter().filter(|entry| !entry.keep);
    old.find(|entry| is_gone(entry))
        .map(|entry| entry.user.clone())
}

fn open(folder: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.access_mode(FILE_READ_ATTRIBUTES);
    options
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
}

fn id(file: &File) -> io::Result<Id> {
    let mut info = FILE_ID_INFO::default();
    let size = size_of_val(&info) as u32;
    // SAFETY: the handle is open, and `info` is the structure that this class fills.
    check(unsafe {
        let info = (&raw mut info).cast();
        GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo, info, size)
    })?;
    Ok(Id {
        volume: info.VolumeSerialNumber,
        file: u128::from_le_bytes(info.FileId.Identifier),
    })
}

/// Whether a file with this number is on the drive that `drive` is on.
fn exists(drive: &File, file: u128) -> io::Result<bool> {
    let name = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: ExtendedFileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 {
            ExtendedFileId: FILE_ID_128 {
                Identifier: file.to_le_bytes(),
            },
        },
    };
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // SAFETY: `drive` is open, `name` lives until the call returns, and `Handle` closes the result.
    let handle = unsafe {
        OpenFileById(
            drive.as_raw_handle(),
            &name,
            FILE_READ_ATTRIBUTES,
            share,
            null(),
            FILE_FLAG_BACKUP_SEMANTICS,
        )
    };
    if handle != INVALID_HANDLE_VALUE {
        drop(Handle(handle));
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_INVALID_PARAMETER | ERROR_FILE_NOT_FOUND) => Ok(false),
        _ => Err(error),
    }
}

/// Whether a project was deleted. A drive that is not connected right now does not count.
fn is_gone(entry: &Entry) -> bool {
    let look = || {
        let drive = entry.path.ancestors().last().unwrap_or(&entry.path);
        let drive = open(drive)?;
        let known = id(&drive)?;
        // A drive that cannot look for numbers at all does not even find itself.
        let works = known.volume == entry.id.volume && exists(&drive, known.file)?;
        io::Result::Ok(works && !exists(&drive, entry.id.file)?)
    };
    // If Windows does not say, the folder may still be there.
    look().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USERS: [&str; 2] = ["a", "b"];

    fn entry(user: &str, file: u128, path: &str) -> Entry {
        Entry {
            user: user.into(),
            id: Id { volume: 1, file },
            keep: false,
            path: path.into(),
        }
    }

    fn pick_for(entries: &[Entry], path: &str, file: u128, gone: &[u128]) -> Option<String> {
        let id = Id { volume: 1, file };
        pick(&USERS, entries, Path::new(path), id, |entry| {
            gone.contains(&entry.id.file)
        })
    }

    #[test]
    fn lines_can_be_read_again() {
        let mut entry = entry("a", u128::MAX, r"C:\some folder");
        entry.keep = true;
        assert_eq!(Entry::read(entry.line().trim_end()), Some(entry));
        assert_eq!(Entry::read("a\t1"), None);
    }

    #[test]
    fn two_projects_never_share_a_user() {
        let mut entries = vec![entry("a", 1, r"C:\x")];
        assert_eq!(pick_for(&entries, r"C:\y", 2, &[]).unwrap(), "b");
        entries.push(entry("b", 2, r"C:\y"));
        assert_eq!(pick_for(&entries, r"C:\z", 3, &[]), None);
        // The folder of the first one was renamed, and another one has its old name now.
        assert_eq!(pick_for(&entries, r"C:\x", 3, &[]), None);
        assert_eq!(pick_for(&entries, r"C:\new", 1, &[]).unwrap(), "a");
    }

    #[test]
    fn a_deleted_project_makes_room() {
        let mut entries = vec![entry("a", 1, r"C:\x")];
        assert_eq!(pick_for(&entries, r"C:\x", 3, &[1]).unwrap(), "a");
        // An unused one is better.
        assert_eq!(pick_for(&entries, r"C:\z", 3, &[1]).unwrap(), "b");
        entries.push(entry("b", 2, r"C:\y"));
        assert_eq!(pick_for(&entries, r"C:\z", 3, &[1, 2]).unwrap(), "a");
        entries[0].keep = true;
        assert_eq!(pick_for(&entries, r"C:\z", 3, &[1]), None);
    }

    #[test]
    fn deleted_folders_are_told_from_renamed_ones() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        fs::create_dir(&old).unwrap();
        let mut entry = entry("a", 0, "");
        entry.id = id(&open(&old).unwrap()).unwrap();
        entry.path = old.clone();
        assert!(!is_gone(&entry));
        fs::rename(&old, &new).unwrap();
        assert!(!is_gone(&entry));
        fs::remove_dir(&new).unwrap();
        assert!(is_gone(&entry));
    }
}
