# C1/C2 fix: the machine folder (Phase 10 security review, area C)

2026-12-21. `ProgramData\<product>` is user-creatable, so a standard user could pre-create it (junction, planted package or
`policy.toml`, writable subfolder). Before: the MSI ran `icacls /T` as SYSTEM through such junctions (C1) and adopted the folder (C2).

- **Install** (`scripts/build-msi.ps1`, generates `packaging/windows/suite.wxs`): `Machine_quarantine` runs before `CreateFolders`. If the
  folder exists and anything in its tree is a reparse point, is not owned by SYSTEM/Administrators, or has a non-admin writer, it is
  renamed to `<product>.untrusted-<time>` (never followed, never deleted; a failed rename fails the install). Chosen over "fail the
  install": the install completes with a clean folder, and IT can inspect or restore the old one. The MSI creates the two folders, and
  `icacls` (owner, then DACL) runs on those two only, with no `/T` and `/L`, right after `CreateFolders`. `Machine_verify` repeats the
  check after the lock and fails the install if something got in meanwhile.
- **Runtime** (`crates/suite-core`): `plugins::trust` now checks `policy.toml` and every folder and file below `plugins` with
  `winsec::tree_is_admin_only` (admin owner, no other writer, no reparse point). One bad entry makes the machine folder ignored and
  the policy closed, with the reason on stderr once (fail closed; a per-package skip would need state the roots do not carry).
  `plugins::scan` never follows a symlink or junction.
- IT files must be owned by Administrators or SYSTEM (an elevated copy does that); a file owned by a personal admin account is refused.
- Not run: the SYSTEM-context install, upgrade and repair on the VM (WP4/WP12, `scripts/msi-test.ps1`), and the positive case (an
  admin-owned tree passes), which needs elevation. Planned VM check: junction as `Hoshiya` and inside `plugins`, canary ACL unchanged.
