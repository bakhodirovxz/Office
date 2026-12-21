//! Windows folder trust for the machine plugin folder, and the real `ProgramData` path. The only unsafe code of suite-core; each
//! block says why it is sound. Memory that Windows allocates is copied out and freed before the function returns.
use std::ffi::c_void;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LUID, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACL, AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GetAce, LUID_AND_ATTRIBUTES,
    LookupPrivilegeValueW, OWNER_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED, SECURITY_ATTRIBUTES,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo,
    GetFileInformationByHandle, OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE,
    SetFileInformationByHandle,
};
use windows_sys::Win32::System::Com::{CoCreateGuid, CoTaskMemFree};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath};

/// SYSTEM, Administrators.
const OWNERS: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];
/// Write, append, EA, attributes, delete-child, delete, write-DAC, write-owner, generic write and generic all.
const WRITE: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x100 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x4000_0000 | 0x1000_0000;
/// An allow entry of a DACL: the SID text and the access mask.
type Ace = (String, u32);
const REPARSE_POINT: u32 = 0x400;
/// NT SERVICE\TrustedInstaller, the one service that may also write (Windows' own folders carry it).
const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
/// How many folders deep the trust checks go below `plugins` (a package is one or two deep, its own folders a few more).
pub(crate) const MAX_DEPTH: usize = 16;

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
/// `Err` carries the reason. Looked at through one handle that never follows a reparse point.
pub fn folder_is_admin_only(path: &Path) -> Result<(), String> {
    match inspect(path, &OWNERS) {
        Seen::Good { .. } => Ok(()),
        Seen::Missing => Err("cannot read it: it does not exist".into()),
        Seen::Bad { why, .. } => Err(why),
    }
}

/// `ok` for `path` and everything below it (files too), at most [`MAX_DEPTH`] folders deep. `ok` refuses reparse points, so the
/// walk never follows one. `Err` names the entry and the reason.
pub(crate) fn walk(path: &Path, ok: &dyn Fn(&Path) -> Result<(), String>) -> Result<(), String> {
    walk_at(path, ok, 0)
}

fn walk_at(
    path: &Path,
    ok: &dyn Fn(&Path) -> Result<(), String>,
    depth: usize,
) -> Result<(), String> {
    ok(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if path.is_dir() {
        if depth >= MAX_DEPTH {
            return Err(format!("{}: it is nested too deep", path.display()));
        }
        // `ok` refused every reparse point above, so `is_dir` and `read_dir` act on a real folder
        for e in std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
            walk_at(&e.map_err(|e| e.to_string())?.path(), ok, depth + 1)?;
        }
    }
    Ok(())
}

/// The decision, on plain data: the owner must be one of `owners`, and nobody else (TrustedInstaller aside) may hold a write
/// right. A NULL DACL (everybody) is unsafe.
fn verdict(owners: &[&str], owner: &str, dacl: Option<&[Ace]>) -> Result<(), String> {
    if !owners.contains(&owner) {
        return Err(format!(
            "it is owned by {owner}, not by Administrators or SYSTEM"
        ));
    }
    let Some(aces) = dacl else {
        return Err("it has no access list (everybody may write)".into());
    };
    match aces.iter().find(|(sid, mask)| {
        mask & WRITE != 0 && !owners.contains(&sid.as_str()) && sid != TRUSTED_INSTALLER
    }) {
        Some((sid, _)) => Err(format!("{sid} may write to it")),
        None => Ok(()),
    }
}

/// What is at a path, seen through one handle opened on the entry itself (a link is looked at, never followed).
#[derive(Debug, PartialEq)]
enum Seen {
    Missing,
    Good {
        dir: bool,
    },
    /// `real_dir`: a folder that is not a reparse point (it may hold something IT put there)
    Bad {
        why: String,
        real_dir: bool,
    },
}

/// A handle closed on drop.
struct H(HANDLE);
impl Drop for H {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a handle this module opened and nothing else closes.
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Opens the entry itself (`OPEN_REPARSE_POINT`; `BACKUP_SEMANTICS` opens folders, and with the backup and restore privileges
/// enabled it also gets past a DACL that denies the caller). Every share mode, so it never blocks anyone.
fn open(path: &Path, access: u32) -> std::io::Result<H> {
    let w = wide(path.as_os_str());
    // SAFETY: `w` is NUL-terminated and outlives the call; no security attributes, no template.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error());
    }
    Ok(H(h))
}

fn inspect(path: &Path, owners: &[&str]) -> Seen {
    let bad = |why: String| Seen::Bad {
        why,
        real_dir: false,
    };
    let h = match open(path, READ_CONTROL | FILE_READ_ATTRIBUTES) {
        Ok(h) => h,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Seen::Missing,
        Err(e) => return bad(format!("cannot open it: {e}")),
    };
    let mut info: BY_HANDLE_FILE_INFORMATION = Default::default();
    // SAFETY: `h` is an open handle and `info` a valid out structure.
    if unsafe { GetFileInformationByHandle(h.0, &mut info) } == 0 {
        return bad(format!(
            "cannot read it: {}",
            std::io::Error::last_os_error()
        ));
    }
    let dir = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    if info.dwFileAttributes & REPARSE_POINT != 0 {
        return bad("it is a link or junction".into());
    }
    let r = security(&h)
        .map_err(|e| format!("cannot read its permissions: {e}"))
        .and_then(|(owner, dacl)| verdict(owners, &owner, dacl.as_deref()));
    match r {
        Ok(()) => Seen::Good { dir },
        Err(why) => Seen::Bad { why, real_dir: dir },
    }
}

// ---- the installer's side: make the machine folder (MSI custom action, docs/phase7/c1-c2-fix.md) ----

/// Who may own the machine folders and the security descriptor they are created with.
pub(crate) struct Rules<'a> {
    pub owners: &'a [&'a str],
    pub sddl: &'a str,
}

/// Owner Administrators; SYSTEM and Administrators full, Users read and execute; inherited by what IT adds, nothing inherited from
/// `ProgramData` (whose Users entry may add files and folders).
pub(crate) const MACHINE: Rules<'static> = Rules {
    owners: &OWNERS,
    sddl: "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)",
};

/// How often a folder that someone keeps re-creating is moved aside before giving up.
const ROUNDS: usize = 8;

/// Makes `top` (`ProgramData\<product>`) and `top\plugins` folders of Administrators, as SYSTEM, without following anything a user
/// planted. A `top` that is a link or that a user may own or write is renamed aside (`<name>.untrusted-<guid>`, never followed or
/// deleted) unless it holds `policy` (then the install stops: IT's policy is never dropped silently). The folders are created with
/// their security descriptor, so there is no moment when a user may write to them. Under a good `top`, a bad `policy` stops the
/// install and every bad entry below `plugins` is moved aside into `top`. Each change is reported to `log`. `Err` is the reason.
pub(crate) fn prepare(
    top: &Path,
    policy: &str,
    rules: &Rules,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    let pol = top.join(policy);
    let keep_policy = |real_dir: bool| match real_dir && std::fs::symlink_metadata(&pol).is_ok() {
        true => Err(format!(
            "it holds {policy}, so it may be IT's: give it and everything in it owner Administrators and no other writer (or move it away), then run the installer again"
        )),
        false => Ok(()),
    };
    ensure_dir(top, rules, log, &keep_policy)?;
    // `top` is good now: only administrators can add, rename or remove what is in it, so nothing below can be swapped meanwhile
    match inspect(&pol, rules.owners) {
        Seen::Missing | Seen::Good { dir: false } => {}
        Seen::Good { dir: true } => return Err(format!("{}: it is a folder", pol.display())),
        Seen::Bad { why, .. } => {
            return Err(format!(
                "{}: {why}. Give it owner Administrators and no other writer (or remove it), then run the installer again",
                pol.display()
            ));
        }
    }
    let plugins = top.join("plugins");
    ensure_dir(&plugins, rules, log, &|_| Ok(()))?;
    sweep(&plugins, top, 1, rules, log)
}

/// `path` becomes a good folder: kept when it is one, created when missing, renamed aside (after `guard`) otherwise, and looked at
/// again each round, so a folder re-created by someone between two steps is caught.
fn ensure_dir(
    path: &Path,
    rules: &Rules,
    log: &mut dyn FnMut(String),
    guard: &dyn Fn(bool) -> Result<(), String>,
) -> Result<(), String> {
    let parent = path.parent().ok_or("no parent folder")?;
    for _ in 0..ROUNDS {
        let (why, real_dir) = match inspect(path, rules.owners) {
            Seen::Good { dir: true } => return Ok(()),
            Seen::Missing => {
                match create_dir(path, rules.sddl) {
                    Ok(()) => log(format!("created {}", path.display())),
                    // someone was faster: look again
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
                }
                continue;
            }
            Seen::Good { dir: false } => ("it is a file".to_string(), false),
            Seen::Bad { why, real_dir } => (why, real_dir),
        };
        guard(real_dir).map_err(|e| format!("{}: {why}; {e}", path.display()))?;
        let to = rename_aside(path, parent)?;
        log(format!(
            "{}: {why}; moved aside to {}",
            path.display(),
            to.display()
        ));
    }
    Err(format!(
        "{}: someone re-created it {ROUNDS} times while the installer made it; run the installer again",
        path.display()
    ))
}

/// Every entry below the good folder `dir`: a bad one (or a folder [`MAX_DEPTH`] deep) is moved aside into `aside`, a good folder is
/// looked into.
fn sweep(
    dir: &Path,
    aside: &Path,
    depth: usize,
    rules: &Rules,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    let list: Vec<PathBuf> = std::fs::read_dir(dir)
        .and_then(|r| r.map(|e| e.map(|e| e.path())).collect())
        .map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for p in list {
        let why = match inspect(&p, rules.owners) {
            Seen::Missing | Seen::Good { dir: false } => continue,
            Seen::Good { dir: true } if depth < MAX_DEPTH => {
                sweep(&p, aside, depth + 1, rules, log)?;
                continue;
            }
            Seen::Good { dir: true } => "it is nested too deep".to_string(),
            Seen::Bad { why, .. } => why,
        };
        let to = rename_aside(&p, aside)?;
        log(format!(
            "{}: {why}; moved aside to {}",
            p.display(),
            to.display()
        ));
    }
    Ok(())
}

/// Creates the folder with the security descriptor `sddl` in one step (it never exists with another one).
fn create_dir(path: &Path, sddl: &str) -> std::io::Result<()> {
    let s = wide(sddl.as_ref());
    let mut sd: *mut c_void = std::ptr::null_mut();
    // SAFETY: `s` is NUL-terminated; `sd` is a valid out pointer, freed below.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            s.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let w = wide(path.as_os_str());
    // SAFETY: `w` is NUL-terminated; `sa` and the descriptor it points to are alive during the call.
    let ok = unsafe { CreateDirectoryW(w.as_ptr(), &sa) } != 0;
    let e = std::io::Error::last_os_error();
    // SAFETY: `sd` was allocated by the conversion above and is not used any more.
    unsafe { LocalFree(sd) };
    if ok { Ok(()) } else { Err(e) }
}

/// Renames the entry at `path` itself (a link, never its target) to `<to_dir>\<name>.untrusted-<guid>`, a name nobody can guess
/// ahead. Same volume only. Returns the new path.
/// `rename_once` with a short retry on a sharing violation: an antivirus or indexer scan of a folder that was just made holds it
/// briefly without FILE_SHARE_DELETE (os error 32, seen under load). A user holding it for good still ends in the stated error.
fn rename_aside(path: &Path, to_dir: &Path) -> Result<PathBuf, String> {
    const SHARING_VIOLATION: i32 = 32;
    let mut tries = 0;
    loop {
        match rename_once(path, to_dir) {
            Err((_, Some(SHARING_VIOLATION))) if tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            r => return r.map_err(|(e, _)| e),
        }
    }
}

fn rename_once(path: &Path, to_dir: &Path) -> Result<PathBuf, (String, Option<i32>)> {
    let name = format!(
        "{}.untrusted-{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        guid().map_err(|e| (e, None))?
    );
    let fail = |e: std::io::Error| {
        let code = e.raw_os_error();
        (format!("cannot move {} aside: {e}", path.display()), code)
    };
    let h = open(path, DELETE | SYNCHRONIZE).map_err(fail)?;
    // the full target path: kernel32 refuses a name relative to a RootDirectory handle (ERROR_INVALID_PARAMETER, seen here). Its
    // folders are trusted (`ProgramData`, or the good machine folder), so resolving it by name follows nothing a user made.
    let to = to_dir.join(&name);
    let n: Vec<u16> = to.as_os_str().encode_wide().collect();
    let head = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    // kernel32 wants the whole struct plus the name (ERROR_INVALID_PARAMETER with the name counted from `head` only)
    let size = size_of::<FILE_RENAME_INFO>() + n.len() * 2;
    // u64 words: FILE_RENAME_INFO needs 8-byte alignment
    let mut buf = vec![0u64; size.div_ceil(8)];
    let info = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: `buf` is zeroed, aligned and `size` bytes long: the header, then the name (not NUL-terminated, length in bytes).
    // RootDirectory stays null and ReplaceIfExists false.
    unsafe {
        (*info).FileNameLength = (n.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(
            n.as_ptr(),
            buf.as_mut_ptr().cast::<u8>().add(head).cast(),
            n.len(),
        );
    }
    // SAFETY: `h` is open with DELETE; `buf` holds a FILE_RENAME_INFO of `size` bytes.
    if unsafe { SetFileInformationByHandle(h.0, FileRenameInfo, buf.as_ptr().cast(), size as u32) }
        == 0
    {
        return Err(fail(std::io::Error::last_os_error()));
    }
    Ok(to)
}

/// A random GUID as 32 hex digits.
fn guid() -> Result<String, String> {
    let mut g = windows_sys::core::GUID::from_u128(0);
    // SAFETY: `g` is a valid out structure.
    if unsafe { CoCreateGuid(&mut g) } < 0 {
        return Err("cannot make a random name".into());
    }
    Ok(format!(
        "{:08x}{:04x}{:04x}{}",
        g.data1,
        g.data2,
        g.data3,
        g.data4
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ))
}

/// Enables the backup and restore privileges of this process when it holds them (SYSTEM does), so a DACL that denies SYSTEM can
/// neither hide a folder's owner nor stop the rename. Without them the checks still run (and a denying DACL fails the install).
/// shortcut: the whole process, not one thread; the MSI runs the custom action in its own short-lived server process.
pub(crate) fn enable_backup_restore() {
    let mut tok: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle of this process; `tok` is a valid out pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut tok) } == 0 {
        return;
    }
    let tok = H(tok);
    for name in ["SeBackupPrivilege", "SeRestorePrivilege"] {
        let w = wide(name.as_ref());
        let mut luid = LUID {
            LowPart: 0,
            HighPart: 0,
        };
        // SAFETY: `w` is NUL-terminated; `luid` is a valid out structure.
        if unsafe { LookupPrivilegeValueW(std::ptr::null(), w.as_ptr(), &mut luid) } == 0 {
            continue;
        }
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        // SAFETY: `tok` is open with TOKEN_ADJUST_PRIVILEGES; `tp` is a valid one-entry list; no previous state wanted.
        unsafe {
            AdjustTokenPrivileges(tok.0, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut())
        };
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

/// The owner SID and the allow entries (SID, mask) of the DACL that apply to the entry itself (`None`: a NULL DACL).
fn security(h: &H) -> std::io::Result<(String, Option<Vec<Ace>>)> {
    let (mut owner, mut dacl, mut sd) = (
        std::ptr::null_mut::<c_void>(),
        std::ptr::null_mut::<ACL>(),
        std::ptr::null_mut::<c_void>(),
    );
    // SAFETY: `h` is open with READ_CONTROL; the out pointers are valid. `owner` and `dacl` point into `sd`.
    let rc = unsafe {
        GetSecurityInfo(
            h.0,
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
    // SAFETY: `sd` was allocated by GetSecurityInfo and nothing points into it any more.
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
        assert!(verdict(&OWNERS, "S-1-5-32-544", Some(&good)).is_ok());
        assert!(verdict(&OWNERS, "S-1-5-21-1-2-3-1001", Some(&good)).is_err());
        assert!(verdict(&OWNERS, "S-1-5-32-544", None).is_err());
        let bad = [a("S-1-5-18", 0x1f01ff), a("S-1-5-32-545", 0x2)];
        assert!(verdict(&OWNERS, "S-1-5-32-544", Some(&bad)).is_err());
        // TrustedInstaller may write; any other service SID may not
        assert!(
            verdict(
                &OWNERS,
                "S-1-5-32-544",
                Some(&[a(TRUSTED_INSTALLER, 0x1f01ff)])
            )
            .is_ok()
        );
        assert!(
            verdict(
                &OWNERS,
                "S-1-5-32-544",
                Some(&[a("S-1-5-80-1-2-3-4-5", 0x2)])
            )
            .is_err()
        );
    }

    // ---- `prepare`, unelevated: "admin" is this user (a standard user cannot make Administrators the owner) ----

    fn me() -> String {
        let o = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let t = String::from_utf8_lossy(&o.stdout);
        t.trim()
            .rsplit(',')
            .next()
            .unwrap()
            .trim_matches('"')
            .to_string()
    }

    fn base(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("core-prep-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn run(top: &Path, me: &str) -> (Result<(), String>, Vec<String>) {
        let owners = [me];
        let sddl = format!("O:{me}D:PAI(A;OICI;FA;;;{me})(A;OICI;0x1200a9;;;BU)");
        let rules = Rules {
            owners: &owners,
            sddl: &sddl,
        };
        let mut log = vec![];
        let r = prepare(top, "policy.toml", &rules, &mut |l| log.push(l));
        (r, log)
    }

    fn junction(link: &Path, target: &Path) {
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "mklink /J failed");
    }

    fn aside(dir: &Path, name: &str) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&format!("{name}.untrusted-"))
            })
            .collect()
    }

    fn grant_everyone_write(p: &Path) {
        let ok = std::process::Command::new("icacls")
            .arg(p)
            .args(["/grant", "*S-1-1-0:(W)"])
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "icacls failed");
    }

    #[test]
    fn a_junction_as_the_folder_is_moved_aside_and_never_followed() {
        let (me, d) = (me(), base("junction"));
        let (target, top) = (d.join("target"), d.join("Prod"));
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("canary"), "x").unwrap();
        junction(&top, &target);
        let (r, log) = run(&top, &me);
        let moved = aside(&d, "Prod");
        let target_left = std::fs::read_dir(&target).unwrap().count();
        let top_seen = inspect(&top, &[me.as_str()]);
        let plugins_seen = inspect(&top.join("plugins"), &[me.as_str()]);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(r, Ok(()), "{log:?}");
        assert_eq!(moved.len(), 1, "{log:?}");
        assert_eq!(target_left, 1, "nothing was made in the junction's target");
        assert_eq!(top_seen, Seen::Good { dir: true });
        assert_eq!(plugins_seen, Seen::Good { dir: true });
        assert!(log[0].contains("link or junction"), "{log:?}");
    }

    #[test]
    fn a_user_folder_is_moved_aside_unless_it_holds_a_policy() {
        let (me, d) = (me(), base("userdir"));
        let top = d.join("Prod");
        std::fs::create_dir_all(top.join("plugins")).unwrap();
        grant_everyone_write(&top);
        std::fs::write(top.join("policy.toml"), "").unwrap();
        let (r1, _) = run(&top, &me);
        let kept = top.join("policy.toml").exists() && aside(&d, "Prod").is_empty();
        std::fs::remove_file(top.join("policy.toml")).unwrap();
        let (r2, log) = run(&top, &me);
        let moved = aside(&d, "Prod").len();
        let good = inspect(&top, &[me.as_str()]) == Seen::Good { dir: true };
        std::fs::remove_dir_all(&d).unwrap();
        let e = r1.unwrap_err();
        assert!(e.contains("may write") && e.contains("policy.toml"), "{e}");
        assert!(kept, "IT's policy is never moved aside");
        assert_eq!(r2, Ok(()), "{log:?}");
        assert!(moved == 1 && good, "{log:?}");
    }

    #[test]
    fn under_a_good_folder_only_bad_entries_below_plugins_move_and_a_bad_policy_stops() {
        let (me, d) = (me(), base("sweep"));
        let (top, target) = (d.join("Prod"), d.join("target"));
        std::fs::create_dir_all(&target).unwrap();
        assert_eq!(run(&top, &me).0, Ok(()));
        let p = top.join("plugins");
        std::fs::create_dir_all(p.join("pkg").join("w")).unwrap();
        std::fs::write(p.join("pkg").join("plugin.toml"), "x").unwrap();
        grant_everyone_write(&p.join("pkg").join("w"));
        junction(&p.join("evil"), &target);
        std::fs::write(top.join("policy.toml"), "").unwrap();
        let (r, log) = run(&top, &me);
        let left = (
            p.join("pkg").join("plugin.toml").exists(),
            p.join("pkg").join("w").exists(),
            p.join("evil").exists(),
        );
        let moved = (aside(&top, "w").len(), aside(&top, "evil").len());
        // a second run finds nothing to do
        let (r2, log2) = run(&top, &me);
        grant_everyone_write(&top.join("policy.toml"));
        let (r3, _) = run(&top, &me);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(r, Ok(()), "{log:?}");
        assert_eq!(left, (true, false, false), "{log:?}");
        assert_eq!(moved, (1, 1), "{log:?}");
        assert!(r2.is_ok() && log2.is_empty(), "{log2:?}");
        let e = r3.unwrap_err();
        assert!(e.contains("policy.toml") && e.contains("may write"), "{e}");
    }

    #[test]
    fn a_folder_re_created_during_the_install_never_passes() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let me = me();
        let mut raced = 0;
        for i in 0..20 {
            let d = base(&format!("race{i}"));
            let top = d.join("Prod");
            let stop = std::sync::Arc::new(AtomicBool::new(false));
            let attacker = {
                let (top, stop) = (top.clone(), stop.clone());
                // what a user does: re-create the folder as their own the moment it is gone
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let _ = std::fs::create_dir(&top);
                    }
                })
            };
            // the user is first, then keeps going while the installer works
            while !top.exists() {
                std::thread::yield_now();
            }
            let (r, log) = run(&top, &me);
            stop.store(true, Ordering::Relaxed);
            attacker.join().unwrap();
            let seen = inspect(&top, &[me.as_str()]);
            std::fs::remove_dir_all(&d).unwrap();
            let rounds = log.iter().filter(|l| l.contains("moved aside")).count();
            raced += usize::from(rounds > 1);
            match r {
                Ok(()) => assert_eq!(seen, Seen::Good { dir: true }, "{log:?}"),
                Err(e) => assert!(e.contains("re-created"), "{e}"),
            }
        }
        // the first move aside is certain; a second one means the user re-created the folder between the move and the create
        assert!(
            raced > 0,
            "the user never won a round: the race was not exercised"
        );
    }

    #[test]
    fn program_data_is_an_absolute_existing_folder() {
        let p = program_data().unwrap();
        assert!(p.is_absolute() && p.is_dir(), "{p:?}");
    }
}
