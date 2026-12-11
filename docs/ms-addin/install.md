# Office add-in: build, install, sign

The add-in (Word, Excel, PowerPoint; see [PLAN.md](PLAN.md)) ships as its own MSI.
Everything here is in `integrations/ms-office/`. The product name, vendor and version come from `brand/brand.toml`
(MSI product name: `<brand> Office add-in`); identity and the frozen UpgradeCode are in `addin-ids.ps1`.

## Build

Needs: Rust (rustup) with the `i686-pc-windows-msvc` and `x86_64-pc-windows-msvc` targets, Visual Studio or the
Build Tools (MSVC linker, MSBuild's Roslyn `csc.exe`, found with vswhere or given as `CSC`), the Windows SDK (`rc.exe`)
and WiX 5.0.2 (`dotnet tool install --global wix --version 5.0.2`, or `WIX` / `-Wix`) with its Util extension
(`wix extension add -g WixToolset.Util.wixext/5.0.2`, or the `.dll` path in `WIX_UTIL_EXT` / `-UtilExt`; it provides
WixQuietExec for the install-time check). `OFFICE_TARGET` is the build output root (any folder).

```powershell
$env:OFFICE_TARGET = 'D:\build\office-addin'   # any folder
# 1. the add-in itself (DLL + x86/x64 FFI DLLs) -> $env:OFFICE_TARGET\ms-office\addin
bash integrations/ms-office/build.sh
# 2. the MSI -> $env:OFFICE_TARGET\ms-office\msi\<id>-office-addin-<version>-x64.msi
powershell -File integrations/ms-office/build-msi.ps1
# per-machine-default variant for Group Policy (-machine suffix)
powershell -File integrations/ms-office/build-msi.ps1 -PerMachine
```

`build-msi.ps1` options: `-AddinDir`, `-Out`, `-Wix` (WiX 5.0.2; default `WIX`, PATH or the dotnet global tool), `-Version` (override
brand.toml, e.g. to test an upgrade), and the signing options below. It reads the assembly full name from the built DLL.
The package is built `-arch x64` (it must write both registry views), so **32-bit Windows is not supported**; 32-bit Office
on 64-bit Windows is (the 32-bit view is registered, and the add-in loads `x86\uz_translit_ffi.dll`).
`wix msi validate <msi>` works offline. Expected messages: ICE61 (same-version upgrades allowed); ICE57 on component `R64`
(the Start-menu shortcut sits in the HKMU component so it follows the install scope; ICE57 cannot evaluate a
per-user-or-machine key path); and, in the per-user package only, ICE105 warnings for the Active Setup key (HKLM, installed
only when `ALLUSERS=1`).

## Install

| Case | Command | Files | Registry |
|---|---|---|---|
| Per-user (default, no admin) | `msiexec /i X.msi` | `%LOCALAPPDATA%\Programs\<brand>\OfficeAddin\` | HKCU |
| Per-machine (IT) | `msiexec /i X.msi ALLUSERS=1 MSIINSTALLPERUSER=""` (elevated) | `%ProgramFiles%\<brand>\OfficeAddin\` | HKLM |
| GPO Software Installation | assign `...-machine.msi` (built with `-PerMachine`) | `%ProgramFiles%\<brand>\OfficeAddin\` | HKLM |

GPO software installation cannot pass properties, hence the separate `-PerMachine` package. Silent install/uninstall with a log:

```powershell
msiexec /i X.msi /qn /l*v install.log
msiexec /x X.msi /qn /l*v uninstall.log      # or: msiexec /x {ProductCode}
```

A newer MSI (higher version) replaces the installed one (MajorUpgrade; the same version also reinstalls). Do not mix
scopes for the same user: uninstall the per-user copy before installing per machine.
Office loads the add-in at its next start; close Office before installing to see it at once.

## What the MSI writes

Same layout as `register.ps1` (the dev tool), under `HKMU` (HKCU per-user, HKLM per-machine), in **both** the 64-bit and the
32-bit registry view:

- `Software\Classes\CLSID\{B1F8F147-...}`: default, `ProgId`, `Implemented Categories`, `InprocServer32` (`mscoree.dll`,
  `ThreadingModel`, `Class`, `Assembly`, `RuntimeVersion`, `CodeBase` = `file:///<install dir>\UzTranslit.OfficeAddin.dll`).
- `Software\Classes\UzTranslit.OfficeAddin\CLSID`.
- `Software\Microsoft\Office\{Word,Excel,PowerPoint}\Addins\UzTranslit.OfficeAddin`: `FriendlyName`, `Description`, `LoadBehavior=3`.
- Files: `UzTranslit.OfficeAddin.dll`, `x86\` and `x64\uz_translit_ffi.dll`, `brand-name.txt`, `NOTICE`, `LICENSE-MIT`, `LICENSE-APACHE`,
  and the check: `diagnose.ps1`, `addin-ids.ps1`, `msaddin.tsv` (its strings).
- Start menu: `<brand> Office add-in` (all-users menu for a per-machine install), which runs the check (below).
- HKCU (64-bit view): `Software\Microsoft\Office\16.0\{Word,Excel,PowerPoint}\Resiliency\DoNotDisableAddinList`, value
  `UzTranslit.OfficeAddin` = 1 (DWORD).
- Per-machine only: `HKLM\Software\Microsoft\Active Setup\Installed Components\<UpgradeCode>` (`StubPath`, `Version` = the
  product version, `IsInstalled`).

Uninstall removes the files, the install folders, the shortcut and every key above (`ForceDeleteOnUninstall`). Not removed:
what the check wrote itself into each user's HKCU (`DoNotDisableAddinList` for users of a per-machine install, and the 15.0
values on PCs with Office 2013 settings); a value naming an add-in that is gone does nothing.

## The install-time check: what it repairs and what it shows (0.2.2)

An MSI that installs without an error does not guarantee that Office loads the add-in. At the end of every install and
repair, as the installing user, the MSI runs `diagnose.ps1 -Installer` (custom action `AddinCheck`, WixQuietExec: no window,
its output goes to the MSI log as `WixQuietExec:` lines, ending in `RESULT: fixed=<n> unfixed=<kinds>`). It never fails or
rolls back the install.

| Cause | What happens |
|---|---|
| Office hard-disabled the add-in after a crash or hang (*Disabled Items*, `HKCU\...\<ver>\<App>\Resiliency\DisabledItems`) | **repaired**: our entries removed (Word/Excel/PowerPoint, Office 2010-365) |
| `LoadBehavior` not 3 (soft-disabled after a failed load, or unticked) | **repaired**: the MSI rewrites 3; the check also fixes it in HKCU (HKLM when elevated) |
| Office 2013+ turning off a slow-starting add-in | **prevented** where Office supports it: `Resiliency\DoNotDisableAddinList` = 1 ([KB 2758876](https://learn.microsoft.com/troubleshoot/outlook/performance/add-ins-are-user-re-enabled-after-being-disabled), HKCU only). It does not prevent the crash/hang hard-disable (Microsoft: "You cannot prevent ... disabling add-ins ... [when] the add-in crashes"); only the policy below does |
| Internet mark (`Zone.Identifier`) on the DLL | **repaired** when the user can write the file |
| Policy blocks it ("Block all unmanaged add-ins" without our ProgId, "List of managed add-ins" = 0, all add-ins disabled) | **shown** |
| AppLocker DLL rules block the install folder | **shown** |
| .NET Framework 4 missing | **shown** |
| Installed under another account ("Run as" an admin: the per-user registration goes to that account) | **shown** (the desktop's owner differs from the installing account) |
| No desktop Word, Excel or PowerPoint | **shown** |
| Missing files, broken registration, HKLM `LoadBehavior` without elevation | **shown** ("install it again") |

**Shown** = one message box at the end of the install, in the Office UI language (uz-Latn, uz-Cyrl, ru, en; strings
`setup.*` in `i18n/msaddin.tsv`), only when the install has a full or reduced UI (`UILevel` 4 or 5: a double-click,
`/qf`, `/qr`). Silent and basic installs (`/qn`, `/qb`, `/passive`, GPO, Intune, SCCM) never show it and never wait; the
same problems are in the MSI log. Nothing is shown when everything was fine or was repaired.

**Later, as any user, without admin rights:** Start menu > `<brand> Office add-in` runs `diagnose.ps1 -Gui`: it repairs the
same things, then shows one box (no problem / repaired, restart Office / the list of what someone else must fix).

**Per-machine installs:** the MSI cannot reach other users' HKCU (where Disabled Items lives), so it registers an **Active
Setup** component: at each user's next logon (and again after each upgrade) Windows runs `diagnose.ps1 -Quiet` once as that
user (repairs only, no checks, no window; about 2 s on the test PC). Chosen over a Run key or a scheduled task (every logon,
for ever) and over a check inside the add-in (a disabled add-in never runs). A user disabled later reruns the Start-menu
entry. With the "List of managed add-ins" policy = 1 (below) Office never disables it in the first place.

Test hooks (not for production): `ADDINCHECK_ARGS` passes extra arguments to the script, e.g.
`ADDINCHECK_ARGS="-PolicyRoot Software\TestPolicies"` (read policies from a key a standard user can write) or `"-Lang uz_cyrl"`.

Limits: the check runs in Windows PowerShell 5.1 (Windows 8.1 has 4.0, also fine), which a Group Policy execution policy of
`AllSigned`, or AppLocker script rules (Constrained Language mode) for the per-user folder, can stop: then the install still
succeeds, the MSI log shows the failure, and nothing is repaired. The Start-menu entry has the PowerShell icon and an English
product name (MSI shortcut names are not localized at run time).

## Signing

```powershell
# development certificate (files only, never put in a store; password in dev-codesign.pfx.password.txt, DEV ONLY)
powershell -File integrations/ms-office/new-dev-cert.ps1      # -> $env:OFFICE_TARGET\certs\dev-codesign.{pfx,cer} (or -OutDir)
# sign while building: the 3 DLLs (staged copies, never the build output) before packaging, the MSI after
powershell -File integrations/ms-office/build-msi.ps1 -Pfx <pfx> -PfxPasswordFile <txt>     # or -PfxPassword (SecureString)
powershell -File integrations/ms-office/build-msi.ps1 -Thumbprint <sha1> [-Store LocalMachine]
# sign any files
powershell -File integrations/ms-office/sign.ps1 -Pfx <pfx> -PfxPasswordFile <txt> a.dll b.msi
```

`sign.ps1`: SHA-256, RFC 3161 timestamp (default `http://timestamp.sectigo.com`, the one that answered from the test PC;, retries the timestamp server, prints signer and timestamp, then runs
`signtool verify /pa`. A self-signed certificate is expected to fail `verify /pa` (untrusted root): that prints
"signed, chain not trusted on this PC" and exits 0. Any other verify failure exits 1.

### Free signing for IT

No paid certificate is needed inside an organisation:

1. **Internal AD CS code-signing certificate** (preferred). Domain PCs
   already trust the enterprise root, so `verify /pa` passes and no further GPO is needed beyond publishing the signer to
   Trusted Publishers.
2. **Self-signed certificate** (`new-dev-cert.ps1` style, but generate it for real use on a protected machine): push the
   `.cer` by GPO into *Trusted Root Certification Authorities* and *Trusted Publishers* (Computer Configuration >
   Windows Settings > Security Settings > Public Key Policies). Never hand out the `.pfx`.

**AppLocker:** a publisher rule on the signing certificate's subject (a "Windows Installer" rule for the
MSI, a "DLL" rule for the add-in DLLs) allows the MSI and the three DLLs without hash rules, and survives updates.
The add-in's DLLs are signed, so a DLL rule collection with a publisher rule is satisfied.

**Office Trust Center:** "Require that application add-ins are signed by a Trusted Publisher" is checked against the
registered server of the COM add-in; for a managed add-in that server is `mscoree.dll` (Microsoft-signed), not our DLL, so
the setting does not block it. Signing our DLLs matters for AppLocker/WDAC and SmartScreen, not for this Trust Center check.

### Office "List of managed add-ins" policy

To force the add-in on (and stop users disabling it), set per app, under
`HKCU\Software\Policies\Microsoft\Office\16.0\<app>\Resiliency\AddinList` the value **name = ProgId, data = "1"** (string):

| App | Key | Name | Data |
|---|---|---|---|
| Word | `...\16.0\word\Resiliency\AddinList` | `UzTranslit.OfficeAddin` | `1` |
| Excel | `...\16.0\excel\Resiliency\AddinList` | `UzTranslit.OfficeAddin` | `1` |
| PowerPoint | `...\16.0\powerpoint\Resiliency\AddinList` | `UzTranslit.OfficeAddin` | `1` |

Use the ADMX policy "List of managed add-ins" (Microsoft Office 2016 > Manage Restricted Permissions / per-app Miscellaneous)
or a GPO registry preference. `16.0` covers Office 2016, 2019, 2021 and Microsoft 365; Office 2010 is `14.0`, 2013 is `15.0`.

### Open-source signing service

SignPath Foundation offers free code signing for open-source projects. It is the chosen path for releases (2026-11-05): the CI workflow `.github/workflows/ms-addin.yml` and `docs/ms-addin/CODE-SIGNING-POLICY.md` are prepared; applying, MFA and the first release are the maintainer's steps (`docs/ms-addin/PLAN.md` section 12). Nothing has been sent to SignPath.

## Troubleshooting: installed without an error, but the tab is not in Word

Since 0.2.2 the installer runs this check itself (see "The install-time check" above), and the user can rerun it from the
Start menu (`<brand> Office add-in`). By hand: run `integrations/ms-office/diagnose.ps1` (also installed next to the add-in)
on that PC, **logged on as the user who does not see the add-in** (read-only; `-Fix` repairs only what Office itself
changed). It checks, in this order of likelihood:

1. **Office disabled it.** After a crash or a hang while the add-in was loaded (0.2.0 froze Word for minutes on large text-box
   documents; fixed in 0.2.1), Office puts it under *Disabled Items* (`HKCU\Software\Microsoft\Office\<ver>\<App>\Resiliency\DisabledItems`)
   or sets `LoadBehavior` to 2. A reinstall does not clear either. Word: File > Options > Add-ins > Manage: *Disabled Items* >
   Go > select it > Enable (or COM Add-ins > tick it), or `diagnose.ps1 -Fix`. Seen on the dev PC on 2026-12-10. Note: with
   such a record Word 2019 still reports the add-in as connected (`COMAddIns(...).Connect = True`) but builds no ribbon tab,
   so "Connect=True" alone does not prove the tab is visible. A Word started for automation (`New-Object -ComObject`)
   ignores Disabled Items altogether. (A record Word honours: type 1, the lower-case DLL path; checked 2026-12-10.)
2. **Installed for another account.** The default MSI is per-user: an install run by an admin account (or "Run as") registers
   the add-in for that account only. Install as the user, or deploy the per-machine MSI.
3. **Policy:** "Block all unmanaged add-ins" without our ProgId in "List of managed add-ins" (see above), or all add-ins disabled.
4. **AppLocker/WDAC** blocking the DLLs in the install folder (the release DLLs are unsigned, see Signing).
5. **.NET Framework 4.x** missing, or the DLL carrying the internet mark (`Unblock-File`).

For a fleet, the "List of managed add-ins" policy with value `1` prevents 1-3: Office then always loads the add-in and never
disables it.

## Tested / not tested (2026-11-05)

Tested on the dev PC: build, `wix msi validate`, per-user install, upgrade, uninstall, signing with the dev certificate.
**Not tested:** per-machine install (needs admin), the GPO variant, 32-bit Windows (unsupported), Office actually loading
the installed add-in (Office was deliberately not started), a CodeBase under `Program Files` (path with a space).

## Tested / not tested: the install-time check (0.2.2, 2026-12-10, dev PC: Windows 10 22H2, Office 2019 C2R x86, no admin)

`integrations/ms-office/test/msi-repair.ps1 -Msi <per-user msi>` (needs Word, none running): plants a Disabled Items record
for the DLL and Word `LoadBehavior=2`, shows that an interactive Word then has no tab, installs with `/qn`, and checks the
log, the registry and that Word loads the add-in **and shows its tab**; then plants a test policy and checks that a `/qn`
install finishes on its own with the problem in the log. All checks passed.

Also tested by hand: the message box with a full UI install (owned by the installer window, above it; one before the fix
was covered by the topmost progress window), the four languages, the Start-menu entry (repaired a planted record; "no
problem" box), the Active Setup command line run as a user (repaired a record and `LoadBehavior=2` in 0.7 s),
`wix msi validate` of both packages (messages listed under Build).

**Not tested:** the per-machine package installed (needs admin: Active Setup at a real logon, the all-users Start menu,
HKLM `LoadBehavior`), a real "Run as" install under another account (the desktop-owner check), real Group Policy, AppLocker
or WDAC, PowerShell `AllSigned`/Constrained Language mode, Office 2010/2013, Windows 8.1/11, a machine without .NET 4.
