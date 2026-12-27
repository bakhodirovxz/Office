//! One product's setup EXE: writes the embedded MSI to a temporary folder, runs Windows Installer on it and says how it ended.
//! Arguments go to msiexec as they are (`/qn /norestart` for a silent install, which shows nothing); the exit code is msiexec's.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
const CATALOG: &str = include_str!("../../../i18n/setup.tsv");

/// A text of `i18n/setup.tsv` in the language of `tag`, English when there is none.
#[cfg(any(windows, test))]
fn text(context: &str, tag: &str) -> String {
    let row = CATALOG
        .lines()
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .find(|c| c.get(1) == Some(&context))
        .expect("a setup.tsv row");
    let col = match tag {
        "uz-Latn" | "uz-Latn-2026" => 3,
        "uz-Cyrl" => 5,
        "ru" => 7,
        _ => 2,
    };
    row[col].replace("\\n", "\n")
}

/// The message for an msiexec exit code; `None` when the person cancelled.
#[cfg(any(windows, test))]
fn outcome(code: i32) -> Option<&'static str> {
    match code {
        0 => Some("setup.done"),
        1641 | 3010 => Some("setup.restart"),
        1602 => None,
        _ => Some("setup.failed"),
    }
}

#[cfg(windows)]
fn main() {
    std::process::exit(win::run());
}
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod win {
    use super::{outcome, text};
    use std::io::{self, Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::MAX_PATH;
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemDirectoryW, IMAGE_FILE_MACHINE_ARM64,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, IsWow64Process2};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, MB_ICONERROR, MB_ICONINFORMATION, MB_SETFOREGROUND, MessageBoxW,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    include!(concat!(env!("OUT_DIR"), "/payload.rs"));

    pub fn run() -> i32 {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let quiet = args.iter().any(|a| {
            let a = a.to_string_lossy().to_ascii_lowercase();
            ["/q", "-q", "/passive", "-passive"]
                .iter()
                .any(|q| a.starts_with(q))
        });
        let locale = sys_locale::get_locale();
        let tag = suite_core::lang::LangChoice::Auto
            .resolve(locale.as_deref())
            .tag();
        let say = |key: &str, fill: &[(&str, &str)], bad: bool| {
            if !quiet {
                let t = fill
                    .iter()
                    .fold(text(key, tag), |t, (k, v)| t.replace(k, v));
                message(&t, bad);
            }
        };
        let log = std::env::temp_dir().join(format!(
            "{}-setup.log",
            NAME.to_lowercase().replace(' ', "-")
        ));
        match install(&args, &log) {
            Ok(code) => {
                if let Some(key) = outcome(code) {
                    let fill = [
                        ("{name}", NAME),
                        ("{code}", &code.to_string()),
                        ("{log}", &log.to_string_lossy()),
                    ];
                    say(key, &fill, key == "setup.failed");
                }
                code
            }
            Err(e) => {
                say(
                    "setup.unpack",
                    &[("{name}", NAME), ("{error}", &e.to_string())],
                    true,
                );
                1
            }
        }
    }

    fn install(args: &[std::ffi::OsString], log: &Path) -> io::Result<i32> {
        let arm = !MSI_ARM64.1.is_empty() && arm64_pc();
        let (file, msi) = if arm { MSI_ARM64 } else { MSI };
        if msi.is_empty() {
            return Err(io::Error::other("built without a package"));
        }
        let dir = Folder::new()?;
        // The MSI's own file name: Windows Installer refuses (1603) to install the same version again from another name, so with this one the
        // EXE also works over an MSI installed by hand; Windows shows it too when it asks for administrator rights.
        let path = dir.0.join(file);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&path)?
            .write_all(msi)?;
        // Installed with administrator rights from a folder other programs of this person can write to: hold the file so that nobody can
        // change, delete or move it until Windows Installer is done, then check that it is still ours.
        const FILE_SHARE_READ: u32 = 1;
        let mut held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)?;
        if !same(&mut held, msi)? {
            return Err(io::Error::other("the package was changed on disk"));
        }
        let status = std::process::Command::new(system_dir().join("msiexec.exe"))
            .arg("/i")
            .arg(&path)
            .arg("/l*")
            .arg(log)
            .args(args)
            .status()?;
        Ok(status.code().unwrap_or(1))
    }

    fn same(f: &mut impl Read, want: &[u8]) -> io::Result<bool> {
        let (mut at, mut buf) = (0, vec![0; 1 << 20]);
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Ok(at == want.len());
            }
            if want.get(at..at + n) != Some(&buf[..n]) {
                return Ok(false);
            }
            at += n;
        }
    }

    /// A new folder under %TEMP%, removed at the end (after the held file is closed).
    struct Folder(PathBuf);
    impl Folder {
        fn new() -> io::Result<Folder> {
            let t = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
            let p = std::env::temp_dir().join(format!("setup-{}-{t:x}", std::process::id()));
            std::fs::create_dir(&p)?;
            Ok(Folder(p))
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[allow(unsafe_code)]
    fn system_dir() -> PathBuf {
        let mut b = [0u16; MAX_PATH as usize];
        // SAFETY: the buffer is valid for the length passed.
        let n = unsafe { GetSystemDirectoryW(b.as_mut_ptr(), b.len() as u32) } as usize;
        PathBuf::from(String::from_utf16_lossy(&b[..n.min(b.len())]))
    }

    /// The PC's own processor: this x64 program runs emulated on an ARM64 one.
    #[allow(unsafe_code)]
    fn arm64_pc() -> bool {
        let (mut process, mut native) = (0u16, 0u16);
        // SAFETY: a pseudo handle and two valid out pointers.
        let ok = unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, &mut native) };
        ok != 0 && native == IMAGE_FILE_MACHINE_ARM64
    }

    #[allow(unsafe_code)]
    fn message(t: &str, bad: bool) {
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let icon = if bad {
            MB_ICONERROR
        } else {
            MB_ICONINFORMATION
        };
        // Windows Installer had the focus and gave it to another window, which would cover the message; MB_TOPMOST does not help
        // (measured on Windows 11), a topmost owner does.
        // SAFETY: NUL-terminated strings that live through the calls; the hidden owner is of a system class and goes with the process.
        unsafe {
            let owner = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w("STATIC").as_ptr(),
                w(NAME).as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            MessageBoxW(
                owner,
                w(t).as_ptr(),
                w(NAME).as_ptr(),
                icon | MB_SETFOREGROUND,
            );
        }
    }

    #[test]
    fn a_changed_package_is_not_the_same() {
        let want = vec![7u8; (1 << 20) + 5];
        let mut other = want.clone();
        assert!(same(&mut &other[..], &want).unwrap());
        *other.last_mut().unwrap() = 8;
        assert!(!same(&mut &other[..], &want).unwrap());
        assert!(!same(&mut &want[1..], &want).unwrap());
        assert!(!same(&mut &[want.clone(), vec![0]].concat()[..], &want).unwrap());
    }
}

#[test]
fn every_outcome_has_a_text_in_every_language() {
    for code in [0, 1641, 3010, 1603, 1722] {
        for tag in ["en", "ru", "uz-Latn", "uz-Cyrl"] {
            assert!(
                text(outcome(code).unwrap(), tag).contains("{name}"),
                "{code} {tag}"
            );
        }
    }
    assert!(text("setup.unpack", "uz-Cyrl").contains("{error}"));
    assert_eq!(outcome(1602), None);
}
