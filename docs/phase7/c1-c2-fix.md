# C1/C2 fix: the machine folder (Phase 10 security review, area C)

2026-12-21. `ProgramData\<product>` is user-creatable, so a standard user could pre-create it (junction, planted package or
`policy.toml`, writable subfolder). Before: the MSI ran `icacls /T` as SYSTEM through such junctions (C1) and adopted the folder (C2).

The first attempt (`d5f28867`: PowerShell quarantine, `CreateFolders`, `icacls /L` lock, PowerShell verify) left C1 open. Its
re-check found: a race between the rename and `CreateFolders` in which the user re-creates the folder as a mount point (`icacls /L`
protects only the last path component) (R1, High); folders made by `CreateFolders` inherit `ProgramData`'s Users add-file/add-folder
entry until the lock, and a handle opened meanwhile keeps that right (R2); one bad entry moved IT's whole tree aside, `policy.toml`
with it, with the reason visible nowhere (R3); a user could block the install (R4); PowerShell under Constrained Language Mode (R5);
any `S-1-5-80-*` service accepted as a writer, unbounded walk, no test of a bad child under a good folder (R6). This is the rework.

## Install: one custom action, `Machine_folder`

- **What runs.** A DLL custom action, `services/machine-ca` (`MachineFolder`), deferred, `Impersonate="no"` (SYSTEM),
  `Before="CreateFolders"`, condition `NOT REMOVE~="ALL"` (install, repair, upgrade, modify), `Return="check"`. No PowerShell, no
  `icacls`. The logic is `suite-core` `winsec::prepare` (`crates/suite-core/src/winsec.rs`), the same module whose
  `folder_is_admin_only`/`walk` the hosts use at runtime, so install and runtime apply one rule (`verdict`). The folder name is
  `suite_core::PRODUCT` and the base is Windows' `FOLDERID_ProgramData`, both the ones the runtime uses (`plugins::machine_dir`).
- **How it looks at an entry.** One handle, `CreateFileW(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)`, all share modes; attributes
  (`GetFileInformationByHandle`) and owner/DACL (`GetSecurityInfo`) come from that handle, so a link is looked at, never followed. The
  backup and restore privileges are enabled first (SYSTEM holds them), so a DACL that denies SYSTEM neither hides the owner nor stops
  the rename.
- **Top folder.** Good = a real folder, owner Administrators or SYSTEM, no other writer (TrustedInstaller aside). Missing: created by
  `CreateDirectoryW` **with its security descriptor** (`O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)`): it never
  exists with an inherited Users write entry, so there is no window for R2. Bad (a link, a file, a user owner, a user writer, a DACL we
  cannot read): renamed aside, through a handle on the entry itself, to `<name>.untrusted-<32 hex GUID>` (never followed, never
  deleted), then looked at again. Each round looks again, so a folder re-created between the rename and the create (R1) is caught: the
  create fails with "already exists", the next round moves the new one aside. After 8 rounds the install stops ("someone re-created
  it"). Once our folder exists only administrators can rename, remove or add to it (Users have no delete-child on `ProgramData`), so
  nothing below it can change while the action runs.
- **Refinement of the reviewed design:** a bad top folder that is a real folder and holds `policy.toml` is **not** moved aside: the
  install stops with the reason. Moving it would silently drop IT's policy (back to the defaults, user installs on), which is R3's
  complaint; a planted `policy.toml` can block the install that way, which is R4-class (IT reads the reason and removes it).
- **Under a good top folder (upgrade, repair).** Nothing that passes is changed. `policy.toml`, if present, must pass (a real file, admin
  owner, no other writer), else the install stops with the reason. `plugins` is made like the top folder. Every entry below `plugins`
  is looked at through a handle; a bad one (or a folder 16 deep) is moved aside into the top folder as `<name>.untrusted-<guid>` (out of
  `plugins`, where the runtime would still see it); good folders are looked into. One bad package no longer costs IT the whole tree.
- **Where IT sees it.** A DLL custom action, unlike an EXE one, gets the install handle: every move and creation is an
  `INSTALLMESSAGE_INFO` line in the MSI log (`msiexec /l*v`: "machine folder: ..."), and a failure is an `INSTALLMESSAGE_ERROR`
  message (a dialog in a full-UI install, the log in `/qn`; Windows Installer normally also writes such errors to the Application
  event log as MsiInstaller events: to confirm on the VM) and returns 1603, which rolls the install back.
- **Build.** `scripts/build.sh services cli --release --msvc` builds the DLL into `$OFFICE_TARGET/msvc/machine-ca` with
  `+crt-static` (msiexec loads it from `C:\Windows\Installer`, where no `vcruntime140.dll` is next to it). `scripts/build-msi.ps1`
  checks it imports no C runtime and exports `MachineFolder`, and signs it with the exes when signing.
- **Not rolled back:** a folder moved aside and the folders created stay if a later action fails (harmless: admin-only, or renamed
  out of the way). Uninstall leaves the two empty, admin-only folders (seen on a clean Windows 10, 2026-12-25): the
  action makes them before `CreateFolders`, so Windows Installer does not count them as its own. Harmless, not changed.

## Runtime (`crates/suite-core`)

- `plugins::trust` checks the top folder, `policy.toml` and everything below `plugins` (`winsec::walk`, at most 16 folders deep, a
  deeper one is refused) with `winsec::folder_is_admin_only`, now on one handle (no window between "is it a link" and "whose is it").
  One bad entry closes the machine folder (the closed policy; the MSI moves bad entries aside, so this means a change after the
  install). The reason is said once on stderr and is now also a row of the Plugins page ("machine folder: ignored, plugin settings
  locked: <entry>: <reason>"), through the existing "package that did not load" row; no UI change.
- `plugins::scan` never follows a symlink or junction (from `d5f28867`).
- Only TrustedInstaller (`S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464`) may write besides SYSTEM and
  Administrators; other service SIDs (`S-1-5-80-*`) are refused.
- IT files must be owned by Administrators or SYSTEM (an elevated copy does that; `robocopy /COPYALL` from a share or a personal admin
  account as owner does not: `icacls <dir> /setowner *S-1-5-32-544 /T` fixes it, then rerun the installer or restart the app).

## Status of the re-check findings

| | Finding | Now |
|---|---|---|
| R1 | race rename → `CreateFolders`, `icacls /L` follows a parent mount point | closed: no `icacls`; create with SD, check through a non-following handle, bounded loop (race test below) |
| R2 | inherited Users write until the lock | closed: the folders are born with their final DACL (`D:PAI`, nothing inherited) |
| R3 | whole tree moved, `policy.toml` with it, reason invisible | closed: only bad entries below `plugins` move; bad `policy.toml` stops the install; MSI log + error message; runtime reason in the UI |
| R4 | user blocks the install | partly: deny-SYSTEM DACL handled (backup/restore privileges), GUID names cannot be pre-created. Still possible: an open handle without share-delete on the folder (rename fails), a planted `policy.toml`, a re-create loop that wins 8 rounds: each stops the install with a stated reason (Low, accepted) |
| R5 | PowerShell under CLM | closed: native DLL. AppLocker default rules allow `%WINDIR%\Installer`; a WDAC policy needs the DLL signed like the exes |
| R6 | `S-1-5-80-*`, unbounded walk, no bad-child test | closed: TrustedInstaller only, depth 16, `one_bad_entry_deep_below_a_good_machine_folder_closes_it` |

## Tests (this PC, standard user, `E:\office-target\tmp`)

`cargo test -p suite-core --lib` (`winsec::tests`, `plugins::tests`). Unelevated, "admin" is the test user (a standard user cannot
make Administrators an owner), the rest is the real code:
- `a_junction_as_the_folder_is_moved_aside_and_never_followed`: the junction is renamed, its target gets nothing, the new folders pass.
- `a_user_folder_is_moved_aside_unless_it_holds_a_policy`: Everyone-writable folder with `policy.toml` stops with the reason and is
  left in place; without it, moved aside and re-made.
- `under_a_good_folder_only_bad_entries_below_plugins_move_and_a_bad_policy_stops`: a junction and an Everyone-writable folder below
  `plugins` move into the top folder, a good package stays, a second run changes nothing, a writable `policy.toml` stops.
- `a_folder_re_created_during_the_install_never_passes`: a thread re-creates the folder in a loop while `prepare` runs (20 runs; the
  re-create won at least one round in 20 of 20 runs, three repeats): every run ends with a good folder or the "re-created" error,
  never a bad folder.
- `one_bad_entry_deep_below_a_good_machine_folder_closes_it` (per-entry check injected, walk and decision real), the verdict with
  TrustedInstaller and another `S-1-5-80-*` SID, and the Plugins-page row.

MSI built unelevated (2026-12-21, `build-msi.ps1` with this branch's CA DLL and older p1 exes as stand-ins, nothing installed):
the CustomAction table has one machine row, `Machine_folder`, type 3073 (DLL in the Binary table + deferred + no impersonation),
source `B_machine_ca`, target `MachineFolder`; InstallExecuteSequence 3699, just before CreateFolders (3700), after
RemoveExistingProducts (1401); no `icacls` or PowerShell rows. The Binary is the built DLL (same SHA-256); `dumpbin` shows no C
runtime import (msi, kernel32, advapi32, shell32, combase, ole32, ntdll only).

## VM checklist (WP4/WP12, elevated, then a standard user; `msiexec /i <msi> /l*v install.log`)

For each: plant as described, install (or repair with `/fa`), read the "machine folder:" lines in the log, then
`icacls C:\ProgramData\<product>` and `icacls C:\ProgramData\<product>\plugins` (owner Administrators, `SY:(OI)(CI)F`,
`BA:(OI)(CI)F`, `BU:(OI)(CI)RX`, no inherited entries), and that the canary's ACL is unchanged (`icacls <canary> /save` before/after).
1. Junction as the folder (standard user): `mklink /J C:\ProgramData\<product> C:\Users\<user>\canary`. Expect: moved aside, new folder.
2. Mount point to `\RPC Control` with an object-manager symlink `plugins` -> a canary file (symboliclink-testing-tools
   `CreateMountPoint` / `CreateSymlink`). Expect: moved aside; the canary unchanged.
3. Race: standard user runs a loop re-creating the folder (`for /l %i in (0,0,1) do @mkdir C:\ProgramData\<product> 2>nul`) during the
   install. Expect: install succeeds with a good folder, or fails with "re-created" (never a bad folder).
4. Deny-SYSTEM: standard user creates the folder and `icacls <dir> /deny *S-1-5-18:(F)`. Expect: moved aside (privileges).
5. Open handle: standard user holds a handle on the folder without share-delete. Expect: install fails, log names the folder.
6. IT tree copied with `robocopy /COPYALL` (owner a personal admin) holding packages and `policy.toml`. Expect: install stops with
   "holds policy.toml" and the owner in the message; after `icacls ... /setowner *S-1-5-32-544 /T` it passes and nothing moves.
7. Good tree, one planted bad package below `plugins` (Everyone write), then repair. Expect: only that package moved into the top folder
   as `.untrusted-<guid>`, `policy.toml` and the other packages unchanged; the app lists the packages and the policy applies.
8. Bad `policy.toml` (Everyone write) in a good tree, upgrade. Expect: install fails with the reason; nothing moved.
9. `/qn` install of case 8: the reason is in the log (and check whether the Application event log has an MsiInstaller entry with it).
10. After a closed-folder case at runtime: the Plugins page shows the "machine folder" row with the reason.
