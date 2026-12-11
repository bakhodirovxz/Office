<#
.SYNOPSIS
  Why does the Office add-in not show up, and repair what Office itself changed (docs/ms-addin/install.md, "Troubleshooting").
  Run it AS THE USER who does not see the add-in (not as another admin account), with Word closed or open:
    powershell -ExecutionPolicy Bypass -File diagnose.ps1            # report only, writes nothing
    powershell -ExecutionPolicy Bypass -File diagnose.ps1 -Fix       # also repair (see -Fix)
  The MSI installs this script next to the add-in and runs it (-Installer); its Start-menu shortcut runs it with -Gui;
  a per-machine install runs it once per user at logon with -Quiet (Active Setup). Prints "PROBLEM:" lines and a summary.
.PARAMETER Fix
  Repairs only what Office itself changes after a failed or slow load: LoadBehavior 2/0 -> 3 (HKCU; HKLM too when elevated),
  the add-in's entries under Resiliency\DisabledItems (HKCU), the internet mark on the DLL, and adds the add-in to
  Resiliency\DoNotDisableAddinList (HKCU, Office 2013+). Policies, AppLocker and installation scope are reported, never changed.
.PARAMETER Gui
  Start menu: -Fix, then one message box (in the Office UI language) with the result.
.PARAMETER Installer
  MSI custom action: -Fix, output goes to the MSI log; a message box only for problems it cannot fix and only when the
  install has a full or reduced UI (-UiLevel 4 or 5), so a silent (/qn) or basic (/qb, /passive) install never waits.
  The box is owned by the window of the msiexec client (-ClientPid), so the install's progress window cannot cover it.
.PARAMETER Quiet
  Active Setup at logon: only the repairs, no slow checks, no message box.
.PARAMETER Lang
  Force the message language (en, uz_latn, uz_cyrl, ru); default: the Office UI language, else the Windows one.
.PARAMETER PolicyRoot
  Test hook: read the Office policies from this key (HKCU and HKLM) instead of Software\Policies\Microsoft\Office, which a
  standard user cannot write.
#>
param([switch]$Fix, [switch]$Gui, [switch]$Installer, [int]$UiLevel = 0, [int]$ClientPid = 0, [switch]$Quiet, [string]$Lang,
  [string]$PolicyRoot = 'Software\Policies\Microsoft\Office')
$ErrorActionPreference = 'Continue'
if ($Gui -or $Installer -or $Quiet) { $Fix = $true }
# WixQuietExec reads OEM bytes, writes them back as OEM and the MSI log reads them as ANSI: send ANSI so names survive.
if ($Installer) { try { [Console]::OutputEncoding = [Text.Encoding]::Default } catch { } }
$ids = Join-Path $PSScriptRoot 'addin-ids.ps1'
if (Test-Path $ids) { . $ids }
if (-not $ProgId) { $ProgId = 'UzTranslit.OfficeAddin'; $Clsid = '{B1F8F147-98CA-4DF8-8C5D-E2E2D4E4E3A8}' }
$DllName = 'UzTranslit.OfficeAddin.dll'
$Apps = @('Word', 'Excel', 'PowerPoint')
$problems = New-Object System.Collections.Generic.List[string]
$unfixed = [ordered]@{}   # what the user must have fixed by someone else: kind -> message parameters (setup.<kind> in i18n/msaddin.tsv)
$fixed = 0
function Say($s, $color) { if ($Quiet) { return }; if ($color) { Write-Host $s -ForegroundColor $color } else { Write-Host $s } }
function Problem($s, $kind, $p = @{}) {
  $problems.Add($s); Say "PROBLEM: $s" Red
  if ($kind -and -not $unfixed.Contains($kind)) { $unfixed[$kind] = $p }
}
function Info($s) { Say "  $s" }
# No blank first line: WixQuietExec (WiX qtexec.cpp) takes the output as UTF-16 unless the first two bytes it reads are
# printable or spaces, and a lone "`n" arrives as a 1-byte first read.
function Head($s) { if ($script:headed) { Say '' }; $script:headed = $true; Say "== $s" Cyan }
function Open-Key($hive, $view, $path) {
  try { return [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, $view).OpenSubKey($path) } catch { return $null }
}
function Pe-Bits($exe) {
  try {
    $fs = [IO.File]::OpenRead($exe); $br = New-Object IO.BinaryReader($fs)
    $fs.Position = 0x3C; $pe = $br.ReadInt32(); $fs.Position = $pe + 4; $m = $br.ReadUInt16(); $fs.Close()
    if ($m -eq 0x8664) { return 64 } elseif ($m -eq 0x14C) { return 32 }
  } catch { }
  return $null
}
# The account that owns the desktop of this session: differs from the running account when the installer was started with
# "Run as" another (admin) account. $null when it cannot be read (a standard account may not see another user's process).
function Desktop-User {
  try {
    $sid = [Diagnostics.Process]::GetCurrentProcess().SessionId
    $ex = Get-CimInstance Win32_Process -Filter "Name='explorer.exe' AND SessionId=$sid" -ErrorAction Stop | Select-Object -First 1
    if ($ex) { $o = Invoke-CimMethod -InputObject $ex -MethodName GetOwner -ErrorAction Stop; if ($o.User) { return "$($o.Domain)\$($o.User)" } }
  } catch { }
  return $null
}

$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Head 'User and Windows'
Info "user: $($id.Name)  elevated: $admin  64-bit Windows: $([Environment]::Is64BitOperatingSystem)  mode: $(if ($Installer) { "installer (UILevel $UiLevel)" } elseif ($Gui) { 'gui' } elseif ($Fix) { 'fix' } else { 'report' })"
if (-not $Quiet) { Info "Windows: $((Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue).Caption)" }

Head '.NET Framework 4'
$ndp = Open-Key 'LocalMachine' 'Registry64' 'SOFTWARE\Microsoft\NET Framework Setup\NDP\v4\Full'
$rel = if ($ndp) { $ndp.GetValue('Release') } else { $null }
if (-not $rel) { Problem '.NET Framework 4.x is not installed: the add-in (managed COM, mscoree) cannot load.' 'dotnet' }
else { Info ".NET 4 release $rel (528040+ = 4.8)" }

Head 'Office'
$officeBits = $null; $anyOffice = $false
foreach ($app in @(@{n = 'Word'; e = 'WINWORD.EXE' }, @{n = 'Excel'; e = 'EXCEL.EXE' }, @{n = 'PowerPoint'; e = 'POWERPNT.EXE' })) {
  $exe = $null
  foreach ($v in 'Registry64', 'Registry32') {
    $k = Open-Key 'LocalMachine' $v "SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\$($app.e)"
    if ($k -and $k.GetValue('')) { $exe = $k.GetValue(''); break }
  }
  if ($exe -and (Test-Path $exe)) {
    $b = Pe-Bits $exe; if ($app.n -eq 'Word') { $officeBits = $b }; $anyOffice = $true
    Info "$($app.n): $((Get-Item $exe).VersionInfo.ProductVersion), $b-bit, $exe"
  } else { Info "$($app.n): not found" }
}
$c2r = Open-Key 'LocalMachine' 'Registry64' 'SOFTWARE\Microsoft\Office\ClickToRun\Configuration'
if ($c2r) { Info "Click-to-Run: $($c2r.GetValue('VersionToReport')) $($c2r.GetValue('Platform'))" }
if (-not $anyOffice) { Problem 'Word, Excel and PowerPoint were not found (App Paths). Is desktop Office installed (not the Store/web version)?' 'no_office' }

Head 'Registration (what Office reads)'
$found = @{}; $installDir = $null
foreach ($hive in 'CurrentUser', 'LocalMachine') {
  foreach ($v in 'Registry64', 'Registry32') {
    $cls = Open-Key $hive $v "Software\Classes\CLSID\$Clsid\InprocServer32"
    $cb = if ($cls) { $cls.GetValue('CodeBase') } else { $null }
    foreach ($app in $Apps) {
      $k = Open-Key $hive $v "Software\Microsoft\Office\$app\Addins\$ProgId"
      if ($k) {
        $lb = $k.GetValue('LoadBehavior'); $found["$hive|$v|$app"] = $lb
        Info ("{0,-12} {1,-10} {2,-10} LoadBehavior={3}" -f $hive, $v, $app, $lb)
        if ($lb -ne 3) { Problem "$app ($hive, $v): LoadBehavior=$lb, not 3: Office turned the add-in off after a failed or slow load, or a user unticked it (File > Options > Add-ins). -Fix sets it back to 3." }
      }
    }
    if ($cb) {
      $path = ([Uri]$cb).LocalPath
      $ok = Test-Path $path
      Info ("{0,-12} {1,-10} COM class -> {2} (exists: {3})" -f $hive, $v, $path, $ok)
      if (-not $ok) { Problem "The COM class ($hive, $v) points to a missing file: $path. Reinstall the add-in." 'reinstall' }
      else {
        $dir = Split-Path $path; $installDir = $dir
        foreach ($a in 'x86', 'x64') { if (-not (Test-Path (Join-Path $dir "$a\uz_translit_ffi.dll"))) { Problem "missing $a\uz_translit_ffi.dll next to the add-in ($dir)." 'reinstall' } }
        try {
          $zone = Get-Content -Path $path -Stream Zone.Identifier -ErrorAction Stop
          if ($zone -match 'ZoneId=3') {
            if ($Fix) {
              try { Remove-Item -Path $path -Stream Zone.Identifier -ErrorAction Stop; $fixed++; Info "fixed: removed the internet mark from $path" }
              catch { Problem "The add-in DLL carries the internet mark (Zone.Identifier) and it could not be removed: $path." 'reinstall' }
            } else { Problem "The add-in DLL carries the internet mark (Zone.Identifier): .NET may refuse to load it. Unblock-File `"$path`"." }
          }
        } catch { }
      }
    }
  }
}
$machine = [bool]($found.Keys | Where-Object { $_ -like 'LocalMachine*' })
if ($found.Keys.Count -eq 0) {
  Problem "The add-in is not registered for this user ($($id.Name)) nor for the machine. A per-user install (the default MSI) only works for the account that ran it: install it while logged on as this user, or use the per-machine MSI (-machine.msi) for all users." 'other_user' @{ user = $id.Name }
}
if (-not $Quiet -and -not $machine) {
  $desk = Desktop-User
  if ($desk -and $desk -ne $id.Name) {
    Problem "This runs as $($id.Name), but $desk owns the desktop of this session: a per-user install registers the add-in for $($id.Name) only, so $desk will not see it. Install as $desk, or use the per-machine MSI." 'other_user' @{ user = $desk }
  }
}

if (-not $Quiet) {
  Head 'Installed for other users of this PC?'
  $others = @()
  foreach ($p in Get-ChildItem 'C:\Users' -Directory -ErrorAction SilentlyContinue) {
    $hit = Get-ChildItem (Join-Path $p.FullName "AppData\Local\Programs\*\OfficeAddin\$DllName") -ErrorAction SilentlyContinue
    if ($hit) { $others += $p.Name; Info "per-user copy in profile: $($p.Name)" }
  }
  $me = Split-Path $env:USERPROFILE -Leaf
  if ($others.Count -gt 0 -and ($others -notcontains $me) -and -not $machine) {
    Problem "The add-in was installed per-user for another account ($($others -join ', ')), not for $me. Install it as $me, or install the per-machine MSI." 'other_user' @{ user = $id.Name }
  }
  if (-not $admin) { Info '(not elevated: other profiles may be unreadable; run elevated to see them)' }
}

Head 'Disabled by Office (Disabled Items, Resiliency)'
foreach ($ver in '14.0', '15.0', '16.0') {
  foreach ($app in $Apps) {
    $path = "Software\Microsoft\Office\$ver\$app\Resiliency\DisabledItems"
    $k = Open-Key 'CurrentUser' 'Registry64' $path
    if (-not $k) { continue }
    foreach ($n in $k.GetValueNames()) {
      $b = $k.GetValue($n)
      if ($b -is [byte[]]) {
        $s = [Text.Encoding]::Unicode.GetString($b)
        if ($s -match [regex]::Escape($ProgId) -or $s -match [regex]::Escape($DllName)) {  # entries are documents or add-ins; ours names the DLL and ProgId
          Problem "Office $ver $app hard-disabled the add-in after a crash or hang (Disabled Items). -Fix removes the entry; or File > Options > Add-ins > Manage: Disabled Items > Enable."
          if ($Fix) { try { $w = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', 'Registry64').OpenSubKey($path, $true); $w.DeleteValue($n); $fixed++; Info "  fixed: removed $n" } catch { Info "  fix failed: $_" } }
        }
      }
    }
  }
}

Head 'Policies (domain or local)'
$policyApps = @()
foreach ($hive in 'CurrentUser', 'LocalMachine') {
  foreach ($ver in '14.0', '15.0', '16.0') {
    foreach ($app in $Apps) {
      foreach ($sub in 'Resiliency', 'Security', 'Security\Trusted Locations') {
        $k = Open-Key $hive 'Registry64' "$PolicyRoot\$ver\$($app.ToLower())\$sub"
        if (-not $k) { continue }
        $names = $k.GetValueNames()
        if ($names.Count) { Info ("{0} {1} {2}\{3}: {4}" -f $hive, $ver, $app, $sub, (($names | ForEach-Object { "$_=$($k.GetValue($_))" }) -join '; ')) }
        $list = if ($sub -eq 'Resiliency') { Open-Key $hive 'Registry64' "$PolicyRoot\$ver\$($app.ToLower())\Resiliency\AddinList" } else { $null }
        if ($sub -eq 'Resiliency' -and $k.GetValue('RestrictToList') -eq 1) {
          $allowed = $list -and ($list.GetValueNames() -contains $ProgId)
          if (-not $allowed) { $policyApps += $app; Problem "Policy 'Block all unmanaged add-ins' is on for $app ($hive, $ver) and $ProgId is not in 'List of managed add-ins'. Add it there with value 1 (install.md, 'List of managed add-ins')." }
        }
        if ($list) {
          $v = $list.GetValue($ProgId); if ($v -ne $null -and "$v" -eq '0') { $policyApps += $app; Problem "Policy 'List of managed add-ins' blocks $ProgId in $app ($hive, $ver) (value 0)." }
        }
        if ($sub -eq 'Security' -and ($k.GetValue('DisableAllAddins') -eq 1 -or $k.GetValue('disablealladdins') -eq 1)) { $policyApps += $app; Problem "Policy disables all application add-ins in $app ($hive, $ver)." }
      }
    }
  }
}
if ($policyApps) { $unfixed['policy'] = @{ apps = (($policyApps | Select-Object -Unique) -join ', '); progid = $ProgId } }

if (-not $Quiet) {
  Head 'AppLocker / application control'
  try {
    $pol = Get-AppLockerPolicy -Effective -ErrorAction Stop
    $dllRules = $pol.RuleCollections | Where-Object { $_.RuleCollectionType -eq 'Dll' }
    if ($dllRules -and $dllRules.EnforcementMode -eq 'Enabled') {
      Info 'AppLocker DLL rules: Enforced'
      $paths = @()
      foreach ($hive in 'CurrentUser', 'LocalMachine') { foreach ($v in 'Registry64', 'Registry32') {
        $cls = Open-Key $hive $v "Software\Classes\CLSID\$Clsid\InprocServer32"
        if ($cls -and $cls.GetValue('CodeBase')) { $p = ([Uri]$cls.GetValue('CodeBase')).LocalPath; $paths += $p; $paths += (Join-Path (Split-Path $p) 'x64\uz_translit_ffi.dll'); $paths += (Join-Path (Split-Path $p) 'x86\uz_translit_ffi.dll') }
      } }
      foreach ($p in ($paths | Select-Object -Unique)) {
        if (-not (Test-Path $p)) { continue }
        $r = Test-AppLockerPolicy -PolicyObject $pol -Path $p -User $id.Name -ErrorAction SilentlyContinue
        Info "  $p : $($r.PolicyDecision)"
        if ($r -and $r.PolicyDecision -ne 'Allowed') { Problem "AppLocker blocks $p for $($id.Name). Allow it (path rule for the install folder, or a hash rule; the release DLLs are unsigned)." 'applocker' @{ path = (Split-Path $p) } }
      }
    } else { Info 'AppLocker DLL rules: not enforced' }
  } catch { Info "AppLocker: not checked ($($_.Exception.Message))" }

  Head 'Word right now'
  try {
    $w = [Runtime.InteropServices.Marshal]::GetActiveObject('Word.Application')
    $ai = $null; foreach ($a in $w.COMAddIns) { if ($a.ProgId -eq $ProgId) { $ai = $a } }
    if ($ai) { Info "Word lists the add-in: Connect=$($ai.Connect)"; if (-not $ai.Connect) { Problem 'Word knows the add-in but it is not connected (failed to load or turned off; after a fix, restart Word).' } }
    else { Info 'Word is running and does not list the add-in at all (not registered where this Word looks, or started before the install).' }
  } catch { Info 'Word is not running (start Word and run again to see its own view).' }
}

if ($Fix) {
  Head 'Fix: LoadBehavior'
  foreach ($key in @($found.Keys)) {
    $hive, $v, $app = $key -split '\|'
    if ($found[$key] -eq 3) { continue }
    if ($hive -eq 'LocalMachine' -and -not $admin) { Problem "$key LoadBehavior=$($found[$key]) needs an administrator (repair the per-machine install)." 'reinstall'; continue }
    try { [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, $v).OpenSubKey("Software\Microsoft\Office\$app\Addins\$ProgId", $true).SetValue('LoadBehavior', 3, 'DWord'); $fixed++; Info "fixed: $key LoadBehavior=3" } catch { Info "fix failed for ${key}: $_" }
  }
  # Office 2013+ turns off add-ins it finds slow at startup unless they are listed here (HKCU only; KB 2758876,
  # https://learn.microsoft.com/troubleshoot/outlook/performance/add-ins-are-user-re-enabled-after-being-disabled ; value 1 =
  # boot load). It does not stop the crash/hang hard-disable (Disabled Items): that one only -Fix or the user can undo.
  Head 'Fix: keep enabled (Resiliency\DoNotDisableAddinList)'
  if ($found.Keys.Count) {
    foreach ($ver in '15.0', '16.0') { foreach ($app in $Apps) {
      if ($ver -eq '15.0' -and -not (Open-Key 'CurrentUser' 'Registry64' "Software\Microsoft\Office\15.0\$app")) { continue }   # no Office 2013 settings: leave no keys
      try {
        $k = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', 'Registry64').CreateSubKey("Software\Microsoft\Office\$ver\$app\Resiliency\DoNotDisableAddinList")
        if ($k.GetValue($ProgId) -ne 1) { $k.SetValue($ProgId, 1, 'DWord'); Info "set: $ver $app" }
      } catch { Info "could not set $ver ${app}: $_" }
    } }
  }
}

Head 'Summary'
if ($problems.Count -eq 0) { Say 'No blocker found. Open Word > File > Options > Add-ins and send which list shows the add-in (Active / Inactive / Disabled) and the "Load Behavior" text.' Green }
else { Say "$($problems.Count) problem(s) found, see the PROBLEM lines above." Yellow }
Say "RESULT: fixed=$fixed unfixed=$(@($unfixed.Keys) -join ',')"

# ---- the message box (Start menu, or an install with a UI): plain words from i18n/msaddin.tsv
$showBox = $Gui -or ($Installer -and $UiLevel -ge 4 -and $unfixed.Count)
if (-not $showBox) { exit 0 }
function Ui-Lcid {
  foreach ($ver in '16.0', '15.0', '14.0') {
    $k = Open-Key 'CurrentUser' 'Registry64' "Software\Microsoft\Office\$ver\Common\LanguageResources"
    if (-not $k) { continue }
    $tag = $k.GetValue('UILanguageTag'); if ($tag) { try { return [Globalization.CultureInfo]::GetCultureInfo($tag).LCID } catch { } }
    $l = $k.GetValue('UILanguage'); if ($l) { return [int]$l }
  }
  return [Globalization.CultureInfo]::CurrentUICulture.LCID
}
if (-not $Lang) {  # same mapping as src/Catalog.cs LangOf
  $lcid = Ui-Lcid; $primary = $lcid -band 0x3FF
  $Lang = if ($primary -eq 0x43) { if (($lcid -shr 10) -eq 2) { 'uz_cyrl' } else { 'uz_latn' } } elseif ($primary -eq 0x19) { 'ru' } else { 'en' }
}
$cat = @{}
$tsv = @((Join-Path $PSScriptRoot 'msaddin.tsv'), (Join-Path $PSScriptRoot '..\..\i18n\msaddin.tsv')) | Where-Object { Test-Path $_ } | Select-Object -First 1
if ($tsv) {
  $rows = Get-Content $tsv -Encoding UTF8
  $head = $rows[0].Split("`t"); $ctx = [Array]::IndexOf($head, 'context'); $en = [Array]::IndexOf($head, 'source_en')
  $col = if ($Lang -eq 'en') { $en } else { [Array]::IndexOf($head, $Lang) }; if ($col -lt 0) { $col = $en }
  foreach ($r in $rows | Select-Object -Skip 1) { $f = $r.Split("`t"); if ($f.Length -gt $col) { $cat[$f[$ctx]] = if ($f[$col]) { $f[$col] } else { $f[$en] } } }
}
$brandFile = Join-Path $PSScriptRoot 'brand-name.txt'
$brand = if (Test-Path $brandFile) { (Get-Content $brandFile -Encoding UTF8 -TotalCount 1).Trim() } else {
  [regex]::Match((Get-Content (Join-Path $PSScriptRoot '..\..\brand\brand.toml') -Raw -Encoding UTF8), '(?m)^name\s*=\s*"([^"]*)"').Groups[1].Value }
function T($c, $p = @{}) {
  $s = if ($cat[$c]) { $cat[$c] } else { $c }
  $p = @{ brand = $brand; shortcut = "$brand Office add-in" } + $p   # the shortcut is named like the MSI product (installer/addin.wxs)
  foreach ($k in $p.Keys) { $s = $s.Replace("{$k}", "$($p[$k])") }
  $s
}
if ($unfixed.Count) {
  $lines = @(T 'setup.problems') + ($unfixed.Keys | ForEach-Object { [char]0x2022 + ' ' + (T "setup.$_" $unfixed[$_]) })
  if ($fixed) { $lines += T 'setup.fixed' }
  $text = ($lines -join "`n`n") + "`n`n" + (T 'setup.recheck'); $icon = 0x30   # MB_ICONWARNING
} elseif ($fixed) { $text = T 'setup.fixed'; $icon = 0x40 }
else { $text = T 'setup.ok'; $icon = 0x40 }
Add-Type -Namespace AddinCheck -Name Box -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int MessageBoxW(IntPtr h, string text, string caption, uint type);
delegate bool EnumProc(IntPtr h, IntPtr l);
[DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p, IntPtr l);
[DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
public static IntPtr WindowOf(int pid) {
  IntPtr r = IntPtr.Zero;
  EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) { r = h; return false; } return true; }, IntPtr.Zero);
  return r;
}
'@
# The installer's progress window is topmost and covered an unowned box (seen 2026-12-10): during an install the box is
# owned by the msiexec client's window, which keeps it above that window. MB_TOPMOST | MB_SETFOREGROUND.
$owner = if ($Installer -and $ClientPid) { [AddinCheck.Box]::WindowOf($ClientPid) } else { [IntPtr]::Zero }
Say "message box: owner window $owner"
[void][AddinCheck.Box]::MessageBoxW($owner, $text, (T 'setup.title'), (0x40000 -bor 0x10000 -bor $icon))
exit 0
