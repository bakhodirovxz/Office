# Code signing policy

This is the code signing policy of the Hoshiya project. It is linked from the project home page (the repository README)
and from every release page.

**Status: no code signing certificate yet.** Releases are unsigned, so Windows SmartScreen warns; verify every download
against the `SHA256SUMS` file of its release. The project applied to the SignPath Foundation; on 2026-11-24 the Foundation
declined for now because the project is new and not yet widely known, and invited a new application later. This policy
describes how signing will work once a certificate is in place, whichever certificate that is.

**For release 1.0.0** (owner decisions of 2026-12-21, `docs/phase10/PLAN.md` P10-O3 to P10-O5):
- The public Windows MSI of the suite is **unsigned** and comes with a `SHA256SUMS` file. The project will apply to the SignPath
  Foundation again with the 1.0.0 release. The suite MSI and its executables are therefore not in the table below yet; the table lists
  the products whose signing is already set up.
- An organisation that deploys the MSI on its own computers may sign it with its own certificate (for example one issued by its own
  certificate authority) and trust that certificate by group policy. That signature belongs to the organisation. It does not make
  the project's download signed, and the project does not provide or hold such a certificate.
- The Android app is signed with a release key that the project owner makes and keeps offline (see "Other signatures").
- No commercial certificate is bought unless a customer requires it.

## What is signed

Only our own binaries, built from this repository by a GitHub Actions workflow on a GitHub-hosted runner. No locally built
file is signed with a code signing certificate, and no third-party binary is signed. (The Android app and the first-party plugins are
signed with offline keys by the owner; see "Other signatures".)

| Product | Files | Built by |
|---|---|---|
| Office add-in (Word, Excel, PowerPoint) | `UzTranslit.OfficeAddin.dll`; `x86\uz_translit_ffi.dll`, `x64\uz_translit_ffi.dll`; the per-user and per-machine MSIs | `.github/workflows/ms-addin.yml` on branch `office-addin` |
| Windows keyboard (Uzbek 2026 Latin input) | `x64\kbd.dll`, `x86\kbd.dll`; the per-machine MSI | `.github/workflows/keyboard.yml` on branch `keyboard-release` |

The DLLs are signed first; the MSIs are then built from the signed DLLs and signed. The Rust DLLs link the Rust standard
library and, statically, the Microsoft C runtime of the MSVC toolchain (redistributable, as in any MSVC-built program);
licences are in `NOTICE`. The add-in host uses only the .NET Framework that ships with Windows. Product name and version
in every file come from one place, `brand/brand.toml` (`[product]`), and match the signing configuration. Windows shows the publisher named in the certificate.

All our code is licensed MIT OR Apache-2.0 (OSI-approved). There is no proprietary code.

## Other signatures

These are not code signing certificates and are not issued by a signing service. They are keys that the project owner makes and keeps
offline, on a machine that is not used to build, with two offline copies. The keys are never stored in the repository, on a build
machine or in a CI secret, and the owner runs or attends the signing step.

| What | Key | Where the public part is |
|---|---|---|
| Android app (`.apk`, release build) | an RSA 4096 key in a keystore made with `keytool`; there is no Android App Bundle because there is no store channel | the certificate of the APK (`apksigner verify --print-certs`); the application id is fixed and permanent once published |
| First-party plugins (`plugin.wasm` packages) | an Ed25519 key | `brand/brand.toml` `[plugins] publisher_keys`, built into the products; until the key exists the list is empty and a server needs an administrator's key for our plugins (`docs/plugins.md` section 9.1) |

A plugin signature proves who made a package, not that it is safe; every plugin also needs its SHA-256 pin (`docs/plugins.md`
section 13). Every release file, signed or not, is listed in `SHA256SUMS`.

## Team roles

The project has one maintainer, who owns the repository.

| Role | Members |
|---|---|
| Authors (commit to the repository) | [bakhodirovxz](https://github.com/bakhodirovxz) |
| Reviewers (review every change from a non-committer before it is merged) | [bakhodirovxz](https://github.com/bakhodirovxz) |
| Approvers (approve every signing request by hand) | [bakhodirovxz](https://github.com/bakhodirovxz) |

Every member uses multi-factor authentication on GitHub and on the signing service.

## Privacy statement

This program will not transfer any information to other networked systems unless specifically requested by the user or
the person installing or operating it.

- The Office add-in converts text inside the open document on the user's computer. It has no network code, no telemetry
  and no update check.
- The keyboard changes letters as the user types, inside the application that has the focus. It has no network code, no
  telemetry and no update check. It writes nothing to disk unless the user turns on its diagnostic log
  (`HKCU\Software\Hoshiya\Keyboard`, `Debug` = 1): that log stays on the user's computer in `%TEMP%` and records key codes
  and timings for troubleshooting.

## What the installers change

Each MSI is removed completely by its own uninstaller (Windows "Apps & features" or `msiexec /x`). Neither closes or restarts
running applications.

**Office add-in** (per user, or per machine for Group Policy):
- files in `%LOCALAPPDATA%\Programs\Hoshiya\OfficeAddin\` (per user) or `%ProgramFiles%\Hoshiya\OfficeAddin\` (per machine);
- the COM registration of one class and one add-in key per Office application (Word, Excel, PowerPoint), under HKCU (per
  user) or HKLM (per machine), in both registry views. Details: `docs/ms-addin/install.md` on branch `office-addin`.

**Windows keyboard** (per machine; needs administrator rights):
- files in `%ProgramFiles%\Hoshiya\Keyboard\x64` and `\x86`;
- the COM registration of the input processor and its Text Services Framework profile for Uzbek (Latin), under HKLM, for
  64-bit and 32-bit applications;
- the keyboard is added to the installing user's input list, and through a Windows Active Setup entry
  (`HKLM\SOFTWARE\Microsoft\Active Setup\Installed Components`) to every other user's input list at their next logon;
- uninstall removes the files, the registration, the Active Setup entry and the keyboard from the installing user and from
  every logged-on user. Users who are not logged on keep an inert entry in their input list until they remove it in
  Settings > Time & language; the keyboard no longer exists for Windows, so it does nothing. Details:
  `integrations/windows-keyboard/README.md` on branch `keyboard-release`.
