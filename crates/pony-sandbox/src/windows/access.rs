//! Reads and changes who may use files and folders.

use std::{
    io,
    path::Path,
    ptr::{null, null_mut},
};

use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL,
    Authorization::{
        DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, SE_FILE_OBJECT,
        SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
    },
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce, INHERITED_ACE,
    InitializeSecurityDescriptor, NO_INHERITANCE, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR,
    SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED, SECURITY_DESCRIPTOR, SetFileSecurityW,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
};

use super::{Local, Sid, check, check_code, wide};

/// The permissions of a file, and the memory that holds them.
fn permissions(path: &Path) -> io::Result<(*mut ACL, Local)> {
    let (mut list, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: the path ends with a zero, and the results are only used while `Local` lives.
    check_code(unsafe {
        GetNamedSecurityInfoW(
            wide(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut list,
            null_mut(),
            &mut descriptor,
        )
    })?;
    Ok((list, Local(descriptor)))
}

/// Whether the file itself, not a folder above it, has an entry for the identity.
pub fn has_entry(path: &Path, sid: &Sid, deny: bool) -> io::Result<bool> {
    let (list, _memory) = permissions(path)?;
    if list.is_null() {
        return Ok(false);
    }
    // SAFETY: `list` is valid while `_memory` lives, and `GetAce` checks the index. Both kinds of
    // entries that are looked at have the same layout.
    unsafe {
        for index in 0..u32::from((*list).AceCount) {
            let mut ace = null_mut();
            check(GetAce(list, index, &mut ace))?;
            let header = *ace.cast::<ACE_HEADER>();
            const { assert!(size_of::<ACCESS_ALLOWED_ACE>() == size_of::<ACCESS_DENIED_ACE>()) };
            let own = u32::from(header.AceFlags) & INHERITED_ACE == 0;
            if own && header.AceType == u8::from(deny) {
                let start = &raw const (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart;
                if EqualSid(start.cast_mut().cast(), sid.get()) != 0 {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

pub fn has_entries(path: &Path, sids: &[&Sid]) -> io::Result<bool> {
    for sid in sids {
        if !has_entry(path, sid, false)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Entries that allow the same to several identities.
pub fn entries(sids: &[&Sid], access: u32, inherit: bool) -> Vec<EXPLICIT_ACCESS_W> {
    let entries = sids.iter().map(|sid| entry(sid, access, false, inherit));
    entries.collect()
}

pub fn entry(sid: &Sid, access: u32, deny: bool, inherit: bool) -> EXPLICIT_ACCESS_W {
    EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: if deny { DENY_ACCESS } else { GRANT_ACCESS },
        grfInheritance: match inherit {
            true => CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
            false => NO_INHERITANCE,
        },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.get().cast(),
        },
    }
}

/// Adds entries to a folder without looking at what is in it, which would take very long for the
/// user's whole folder.
pub fn change_only(path: &Path, entries: &[EXPLICIT_ACCESS_W]) -> io::Result<()> {
    let (list, _memory) = permissions(path)?;
    let mut new = null_mut();
    // SAFETY: the identities of the entries and `list` are alive, `Local` frees the new list, and
    // `descriptor` is initialized before it is used.
    unsafe {
        check_code(SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            list,
            &mut new,
        ))?;
        let new = Local(new.cast());
        let mut descriptor: SECURITY_DESCRIPTOR = std::mem::zeroed();
        let start: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
        check(InitializeSecurityDescriptor(start, 1))?;
        check(SetSecurityDescriptorDacl(start, 1, new.0.cast(), 0))?;
        // Keep saying that the other entries come from the folder above.
        let inherited = SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
        check(SetSecurityDescriptorControl(start, inherited, inherited))?;
        check(SetFileSecurityW(
            wide(path).as_ptr(),
            DACL_SECURITY_INFORMATION,
            start,
        ))
    }
}

/// Changes the permissions of a file, or of a folder and everything in it.
pub fn change(path: &Path, entries: &[EXPLICIT_ACCESS_W]) -> io::Result<()> {
    let (list, _memory) = permissions(path)?;
    let mut new = null_mut();
    // SAFETY: the identities of the entries and `list` are alive, and `Local` frees the new list.
    unsafe {
        check_code(SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            list,
            &mut new,
        ))?;
        let new = Local(new.cast());
        check_code(SetNamedSecurityInfoW(
            wide(path).as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new.0.cast(),
            null(),
        ))
    }
}
