<#
.SYNOPSIS
  Why does the Office add-in not show up? Read-only checks on the PC where it is missing (docs/ms-addin/install.md,
  "Troubleshooting"). Run it AS THE USER who does not see the add-in (not as another admin account), with Word closed or open:
    powershell -ExecutionPolicy Bypass -File diagnose.ps1            # report only
    powershell -ExecutionPolicy Bypass -File diagnose.ps1 -Fix       # also: LoadBehavior back to 3, our Disabled Items entries removed
  Prints "PROBLEM:" lines for what blocks the add-in and a summary. Writes nothing unless -Fix is given.
.PARAMETER Fix
  Repairs only what Office itself changes after a failed load: LoadBehavior 2/0 -> 3 (HKCU; HKLM too when elevated) and the
  add-in's entries under Resiliency\DisabledItems (HKCU). Policies, AppLocker and installation scope are reported, never changed.
#>
param([switch]$Fix)
$ErrorActionPreference = 'Continue'
$ids = Join-Path $PSScriptRoot 'addin-ids.ps1'
if (Test-Path $ids) { . $ids }
if (-not $ProgId) { $ProgId = 'UzTranslit.OfficeAddin'; $Clsid = '{B1F8F147-98CA-4DF8-8C5D-E2E2D4E4E3A8}' }
$DllName = 'UzTranslit.OfficeAddin.dll'
$Apps = @('Word', 'Excel', 'PowerPoint')
$problems = New-Object System.Collections.Generic.List[string]
function Problem($s) { $problems.Add($s); Write-Host "PROBLEM: $s" -ForegroundColor Red }
function Info($s) { Write-Host "  $s" }
function Head($s) { Write-Host ""; Write-Host "== $s" -ForegroundColor Cyan }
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

$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Head 'User and Windows'
Info "user: $($id.Name)  elevated: $admin  64-bit Windows: $([Environment]::Is64BitOperatingSystem)"
Info "Windows: $((Get-CimInstance Win32_OperatingSystem -ErrorAction SilentlyContinue).Caption)"

Head '.NET Framework 4'
$ndp = Open-Key 'LocalMachine' 'Registry64' 'SOFTWARE\Microsoft\NET Framework Setup\NDP\v4\Full'
$rel = if ($ndp) { $ndp.GetValue('Release') } else { $null }
if (-not $rel) { Problem '.NET Framework 4.x is not installed: the add-in (managed COM, mscoree) cannot load.' }
else { Info ".NET 4 release $rel (528040+ = 4.8)" }

Head 'Office'
$officeBits = $null
foreach ($app in @(@{n = 'Word'; e = 'WINWORD.EXE' }, @{n = 'Excel'; e = 'EXCEL.EXE' }, @{n = 'PowerPoint'; e = 'POWERPNT.EXE' })) {
  $exe = $null
  foreach ($v in 'Registry64', 'Registry32') {
    $k = Open-Key 'LocalMachine' $v "SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\$($app.e)"
    if ($k -and $k.GetValue('')) { $exe = $k.GetValue(''); break }
  }
  if ($exe -and (Test-Path $exe)) {
    $b = Pe-Bits $exe; if ($app.n -eq 'Word') { $officeBits = $b }
    Info "$($app.n): $((Get-Item $exe).VersionInfo.ProductVersion), $b-bit, $exe"
  } else { Info "$($app.n): not found" }
}
$c2r = Open-Key 'LocalMachine' 'Registry64' 'SOFTWARE\Microsoft\Office\ClickToRun\Configuration'
if ($c2r) { Info "Click-to-Run: $($c2r.GetValue('VersionToReport')) $($c2r.GetValue('Platform'))" }
if (-not $officeBits) { Problem 'Word was not found (App Paths). Is desktop Word installed (not the Store/web version)?' }

Head 'Registration (what Office reads)'
$found = @{}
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
      if (-not $ok) { Problem "The COM class ($hive, $v) points to a missing file: $path. Reinstall the add-in." }
      else {
        $dir = Split-Path $path
        foreach ($a in 'x86', 'x64') { if (-not (Test-Path (Join-Path $dir "$a\uz_translit_ffi.dll"))) { Problem "missing $a\uz_translit_ffi.dll next to the add-in ($dir)." } }
        try {
          $zone = Get-Content -Path $path -Stream Zone.Identifier -ErrorAction Stop
          if ($zone -match 'ZoneId=3') { Problem "The add-in DLL carries the internet mark (Zone.Identifier): .NET may refuse to load it. Unblock-File `"$path`"." }
        } catch { }
      }
    }
  }
}
if ($found.Keys.Count -eq 0) {
  Problem "The add-in is not registered for this user ($($id.Name)) nor for the machine. A per-user install (the default MSI) only works for the account that ran it: install it while logged on as this user, or use the per-machine MSI (-machine.msi) for all users."
}

Head 'Installed for other users of this PC?'
$others = @()
foreach ($p in Get-ChildItem 'C:\Users' -Directory -ErrorAction SilentlyContinue) {
  $hit = Get-ChildItem (Join-Path $p.FullName 'AppData\Local\Programs\*\OfficeAddin\UzTranslit.OfficeAddin.dll') -ErrorAction SilentlyContinue
  if ($hit) { $others += $p.Name; Info "per-user copy in profile: $($p.Name)" }
}
$me = Split-Path $env:USERPROFILE -Leaf
if ($others.Count -gt 0 -and ($others -notcontains $me) -and -not ($found.Keys | Where-Object { $_ -like 'LocalMachine*' })) {
  Problem "The add-in was installed per-user for another account ($($others -join ', ')), not for $me. Install it as $me, or install the per-machine MSI."
}
if (-not $admin) { Info '(not elevated: other profiles may be unreadable; run elevated to see them)' }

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
          if ($Fix) { try { $w = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', 'Registry64').OpenSubKey($path, $true); $w.DeleteValue($n); Info "  fixed: removed $n" } catch { Info "  fix failed: $_" } }
        }
      }
    }
  }
}

Head 'Policies (domain or local)'
foreach ($hive in 'CurrentUser', 'LocalMachine') {
  foreach ($ver in '14.0', '15.0', '16.0') {
    foreach ($app in $Apps) {
      foreach ($sub in 'Resiliency', 'Security', 'Security\Trusted Locations') {
        $k = Open-Key $hive 'Registry64' "Software\Policies\Microsoft\Office\$ver\$($app.ToLower())\$sub"
        if (-not $k) { continue }
        $names = $k.GetValueNames()
        if ($names.Count) { Info ("{0} {1} {2}\{3}: {4}" -f $hive, $ver, $app, $sub, (($names | ForEach-Object { "$_=$($k.GetValue($_))" }) -join '; ')) }
        if ($sub -eq 'Resiliency' -and $k.GetValue('RestrictToList') -eq 1) {
          $list = Open-Key $hive 'Registry64' "Software\Policies\Microsoft\Office\$ver\$($app.ToLower())\Resiliency\AddinList"
          $allowed = $list -and ($list.GetValueNames() -contains $ProgId)
          if (-not $allowed) { Problem "Policy 'Block all unmanaged add-ins' is on for $app ($hive, $ver) and $ProgId is not in 'List of managed add-ins'. Add it there with value 1 (install.md, 'List of managed add-ins')." }
        }
        if ($sub -eq 'Resiliency' -and ($list = Open-Key $hive 'Registry64' "Software\Policies\Microsoft\Office\$ver\$($app.ToLower())\Resiliency\AddinList")) {
          $v = $list.GetValue($ProgId); if ($v -ne $null -and "$v" -eq '0') { Problem "Policy 'List of managed add-ins' blocks $ProgId in $app ($hive, $ver) (value 0)." }
        }
        if ($sub -eq 'Security' -and ($k.GetValue('DisableAllAddins') -eq 1 -or $k.GetValue('disablealladdins') -eq 1)) { Problem "Policy disables all application add-ins in $app ($hive, $ver)." }
      }
    }
  }
}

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
      if ($r -and $r.PolicyDecision -ne 'Allowed') { Problem "AppLocker blocks $p for $($id.Name). Allow it (path rule for the install folder, or a hash rule; the release DLLs are unsigned)." }
    }
  } else { Info 'AppLocker DLL rules: not enforced' }
} catch { Info "AppLocker: not checked ($($_.Exception.Message))" }

Head 'Word right now'
try {
  $w = [Runtime.InteropServices.Marshal]::GetActiveObject('Word.Application')
  $ai = $null; foreach ($a in $w.COMAddIns) { if ($a.ProgId -eq $ProgId) { $ai = $a } }
  if ($ai) { Info "Word lists the add-in: Connect=$($ai.Connect)"; if (-not $ai.Connect) { Problem 'Word knows the add-in but it is not connected (failed to load or turned off).' } }
  else { Info 'Word is running and does not list the add-in at all (not registered where this Word looks).' }
} catch { Info 'Word is not running (start Word and run again to see its own view).' }

if ($Fix) {
  Head 'Fix: LoadBehavior'
  foreach ($key in @($found.Keys)) {
    $hive, $v, $app = $key -split '\|'
    if ($found[$key] -eq 3) { continue }
    if ($hive -eq 'LocalMachine' -and -not $admin) { Info "skip $key (needs elevation)"; continue }
    try { [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, $v).OpenSubKey("Software\Microsoft\Office\$app\Addins\$ProgId", $true).SetValue('LoadBehavior', 3, 'DWord'); Info "fixed: $key LoadBehavior=3" } catch { Info "fix failed for ${key}: $_" }
  }
}

Head 'Summary'
if ($problems.Count -eq 0) { Write-Host 'No blocker found. Open Word > File > Options > Add-ins and send which list shows the add-in (Active / Inactive / Disabled) and the "Load Behavior" text.' -ForegroundColor Green }
else { Write-Host "$($problems.Count) problem(s) found, see the PROBLEM lines above." -ForegroundColor Yellow }
