//! Windows folder trust for the machine plugin folder, and the real `ProgramData` path. The only unsafe code of suite-core; each
//! block says why it is sound. Memory that Windows allocates is copied out and freed before the function returns.
use std::ffi::c_void;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetAce, OWNER_SECURITY_INFORMATION,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath};

/// SYSTEM, Administrators.
const OWNERS: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];
/// Write, append, EA, attributes, delete-child, delete, write-DAC, write-owner, generic write and generic all.
const WRITE: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x4000_0000 | 0x1000_0000;
/// An allow entry of a DACL: the SID text and the access mask.
type Ace = (String, u32);
const REPARSE_POINT: u32 = 0x400;

/// `%PROGRAMDATA%` as Windows reports it, not as the environment of this process says (a user can change the environment).
pub fn program_data() -> Option<PathBuf> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: the folder id is a valid constant, the token is null (the current user) and `p` is a valid out pointer.
    let hr =
        unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, std::ptr::null_mut(), &mut p) };
    if p.is_null() {
        return None;
    }
    // SAFETY: on success `p` is a NUL-terminated UTF-16 string allocated by Windows; read to the NUL, copy, then free it once
    // (the call allocates `p` even on some failures, and CoTaskMemFree accepts it).
    let s = unsafe {
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        let s = std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n));
        CoTaskMemFree(p.cast());
        s
    };
    (hr >= 0 && !s.is_empty()).then(|| s.into())
}

/// `Ok` when `path` is owned by SYSTEM or Administrators, nobody else holds a write right on it, and it is not a reparse point.
/// `Err` carries the reason.
pub fn folder_is_admin_only(path: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    let md = std::fs::symlink_metadata(path).map_err(|e| format!("cannot read it: {e}"))?;
    if md.file_attributes() & REPARSE_POINT != 0 {
        return Err("it is a link or junction".into());
    }
    let (owner, dacl) =
        folder_security(path).map_err(|e| format!("cannot read its permissions: {e}"))?;
    verdict(&owner, dacl.as_deref())
}

/// [`folder_is_admin_only`] for `path` and everything below it (files too), never following a reparse point: one found anywhere is
/// refused, like any entry that is not admin-owned or that someone else may write. `Err` names the entry and the reason.
pub fn tree_is_admin_only(path: &Path) -> Result<(), String> {
    walk(path, &folder_is_admin_only)
}

fn walk(path: &Path, ok: &dyn Fn(&Path) -> Result<(), String>) -> Result<(), String> {
    ok(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if path.is_dir() {
        // `ok` refused every reparse point above, so `is_dir` and `read_dir` act on a real folder
        for e in std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
            walk(&e.map_err(|e| e.to_string())?.path(), ok)?;
        }
    }
    Ok(())
}

/// The decision, on plain data: the owner must be SYSTEM or Administrators, and nobody else (a service SID aside) may hold a write
/// right. A NULL DACL (everybody) is unsafe.
fn verdict(owner: &str, dacl: Option<&[Ace]>) -> Result<(), String> {
    if !OWNERS.contains(&owner) {
        return Err(format!(
            "it is owned by {owner}, not by Administrators or SYSTEM"
        ));
    }
    let Some(aces) = dacl else {
        return Err("it has no access list (everybody may write)".into());
    };
    match aces.iter().find(|(sid, mask)| {
        mask & WRITE != 0 && !OWNERS.contains(&sid.as_str()) && !sid.starts_with("S-1-5-80-")
    }) {
        Some((sid, _)) => Err(format!("{sid} may write to it")),
        None => Ok(()),
    }
}

/// `S-1-...` text of the SID at `psid`.
///
/// # Safety
/// `psid` must point to a valid SID.
unsafe fn sid_text(psid: *mut c_void) -> std::io::Result<String> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: the caller guarantees a valid SID; `p` is a valid out pointer.
    if unsafe { ConvertSidToStringSidW(psid, &mut p) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: on success `p` is a NUL-terminated UTF-16 string allocated by Windows; read to the NUL, then free it once.
    Ok(unsafe {
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        let t = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
        LocalFree(p.cast());
        t
    })
}

/// The owner SID and the allow entries (SID, mask) of the DACL that apply to the folder itself (`None`: a NULL DACL).
fn folder_security(path: &Path) -> std::io::Result<(String, Option<Vec<Ace>>)> {
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let (mut owner, mut dacl, mut sd) = (
        std::ptr::null_mut::<c_void>(),
        std::ptr::null_mut::<ACL>(),
        std::ptr::null_mut::<c_void>(),
    );
    // SAFETY: `w` is NUL-terminated and outlives the call; the out pointers are valid. `owner` and `dacl` point into `sd`.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            w.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != 0 {
        return Err(std::io::Error::from_raw_os_error(rc as i32));
    }
    let read = || -> std::io::Result<(String, Option<Vec<Ace>>)> {
        if owner.is_null() {
            return Err(std::io::Error::other("no owner"));
        }
        // SAFETY: `owner` is the valid owner SID inside `sd`, which is alive until the LocalFree below.
        let owner = unsafe { sid_text(owner)? };
        if dacl.is_null() {
            return Ok((owner, None));
        }
        let mut aces = vec![];
        // SAFETY: `dacl` is a valid ACL inside `sd`.
        for i in 0..unsafe { (*dacl).AceCount } as u32 {
            let mut ace: *mut c_void = std::ptr::null_mut();
            // SAFETY: `i` is below the ACL's entry count; `ace` is a valid out pointer.
            if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: an allow ACE is {type u8, flags u8, size u16, mask u32, SID...}; the header is read first and the SID
            // only for the two allow types (0 and 9), whose layout this is. The SID lies inside the ACL, inside `sd`.
            unsafe {
                let h = ace as *const u8;
                let (ty, flags) = (*h, *h.add(1));
                if (ty == 0 || ty == 9) && flags & 0x08 == 0 {
                    let mask = (h.add(4) as *const u32).read_unaligned();
                    aces.push((sid_text(h.add(8) as *mut c_void)?, mask));
                }
            }
        }
        Ok((owner, Some(aces)))
    };
    let r = read();
    // SAFETY: `sd` was allocated by GetNamedSecurityInfoW and nothing points into it any more.
    unsafe { LocalFree(sd) };
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_made_by_a_user_is_refused() {
        let d = std::env::temp_dir().join(format!("core-winsec-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let e = folder_is_admin_only(&d).unwrap_err();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(e.contains("owned by") || e.contains("may write"), "{e}");
    }

    #[test]
    fn the_tree_walk_refuses_a_junction_below_the_root() {
        let d = std::env::temp_dir().join(format!("core-walk-{}", std::process::id()));
        let (real, link) = (d.join("real"), d.join("a").join("link"));
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .output()
            .unwrap()
            .status
            .success();
        // the real check would stop at the user-owned root; this one looks only at reparse points
        let no_links = |p: &Path| {
            use std::os::windows::fs::MetadataExt;
            let m = std::fs::symlink_metadata(p).map_err(|e| e.to_string())?;
            if m.file_attributes() & REPARSE_POINT != 0 {
                return Err("it is a link or junction".to_string());
            }
            Ok(())
        };
        let r = walk(&d, &no_links);
        let _ = std::fs::remove_dir(&link); // removes the junction, not its target
        std::fs::remove_dir_all(&d).unwrap();
        assert!(made, "mklink /J failed");
        assert!(r.unwrap_err().contains("link or junction"));
    }

    #[test]
    fn the_verdict_needs_an_admin_owner_and_no_other_writer() {
        let a = |s: &str, m| (s.to_string(), m);
        let good = [a("S-1-5-18", 0x1f01ff), a("S-1-5-32-545", 0x1200a9)];
        assert!(verdict("S-1-5-32-544", Some(&good)).is_ok());
        assert!(verdict("S-1-5-21-1-2-3-1001", Some(&good)).is_err());
        assert!(verdict("S-1-5-32-544", None).is_err());
        let bad = [a("S-1-5-18", 0x1f01ff), a("S-1-5-32-545", 0x2)];
        assert!(verdict("S-1-5-32-544", Some(&bad)).is_err());
    }

    #[test]
    fn program_data_is_an_absolute_existing_folder() {
        let p = program_data().unwrap();
        assert!(p.is_absolute() && p.is_dir(), "{p:?}");
    }
}
