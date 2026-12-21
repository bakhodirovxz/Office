//! `MachineFolder`, a deferred MSI custom action run as SYSTEM before `CreateFolders`: `suite_core::plugins::prepare_machine_folder`
//! makes `ProgramData\<product>` and its `plugins` folder. Each change goes to the MSI log; a failure is an MSI error message (a
//! dialog in a full-UI install, a line in the log and the event log otherwise) and fails the install. A DLL, not an EXE, because
//! only a DLL custom action gets the install handle that `MsiProcessMessage` needs.
#![cfg(windows)]
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLMESSAGE, INSTALLMESSAGE_ERROR, INSTALLMESSAGE_INFO, MSIHANDLE, MsiCloseHandle,
    MsiCreateRecord, MsiProcessMessage, MsiRecordSetStringW,
};

const ERROR_INSTALL_FAILURE: u32 = 1603;

/// The entry point named in the MSI's CustomAction table (`DllEntry`).
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "system" fn MachineFolder(h: MSIHANDLE) -> u32 {
    let r = std::panic::catch_unwind(|| {
        suite_core::plugins::prepare_machine_folder(&mut |l| {
            say(h, INSTALLMESSAGE_INFO, &format!("machine folder: {l}"))
        })
    })
    .unwrap_or_else(|_| Err("internal error".into()));
    match r {
        Ok(()) => 0,
        Err(e) => {
            say(
                h,
                INSTALLMESSAGE_ERROR,
                &format!("The machine plugin folder could not be prepared: {e}"),
            );
            ERROR_INSTALL_FAILURE
        }
    }
}

/// One MSI message. The text goes in field 1 under the template `[1]`, so brackets in a path are not formatted.
#[allow(unsafe_code)]
fn say(h: MSIHANDLE, kind: INSTALLMESSAGE, text: &str) {
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (tpl, txt) = (w("[1]"), w(text));
    // SAFETY: `h` is the install handle the MSI passed in; the record is created, filled with NUL-terminated strings that outlive
    // the calls, sent and closed here.
    unsafe {
        let rec = MsiCreateRecord(1);
        if rec == 0 {
            return;
        }
        MsiRecordSetStringW(rec, 0, tpl.as_ptr());
        MsiRecordSetStringW(rec, 1, txt.as_ptr());
        MsiProcessMessage(h, kind, rec);
        MsiCloseHandle(rec);
    }
}
