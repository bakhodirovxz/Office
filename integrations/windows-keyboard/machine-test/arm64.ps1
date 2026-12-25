# The keyboard packages on an ARM64 Windows 11 hosted runner (.github/workflows/keyboard.yml, job arm64). It installs machine-wide
# and sends keys: never run it on a desktop you use. -In: the downloaded artifacts (keyboard-unsigned, keyboard-harness).
param([Parameter(Mandatory)][string]$In)
$ErrorActionPreference = 'Stop'
$fail = 0
function Check($what, $ok) { Write-Host "$(if ($ok) { 'PASS' } else { 'FAIL' })  $what"; if (-not $ok) { $script:fail++ } }
New-Item -ItemType Directory -Force logs | Out-Null
function Msi($verb, $msi, $log) {
  $p = Start-Process msiexec.exe -ArgumentList "/$verb `"$msi`" /qn /norestart /l*v logs\$log" -Wait -PassThru
  Write-Host "msiexec /$verb $(Split-Path -Leaf $msi) -> $($p.ExitCode)"; $p.ExitCode
}
$clsid = '{E384AABE-7F88-4BB2-BFB5-3AA607601E3E}'
$dir = "$env:ProgramFiles\Hoshiya\Keyboard"
Write-Host "machine: $((Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE), $([Environment]::OSVersion.Version)"

# 1. what a user of the published x64 package 0.4.0 gets on this machine
$old = "$PWD\hoshiya-keyboard-0.4.0-x64.msi"
Invoke-WebRequest 'https://github.com/bakhodirovxz/Office/releases/download/keyboard-v0.4.0/hoshiya-keyboard-0.4.0-x64.msi' -OutFile $old
$rc = Msi i $old old-x64.log
Check 'published 0.4.0 x64 installs' ($rc -eq 0)
$out = (& "$In\keyboard-harness\arm64.exe" com-load 2>&1 | Out-String).Trim(); $native = $LASTEXITCODE
& "$In\keyboard-harness\x64.exe" com-load; $emulated = $LASTEXITCODE
Check "... but serves x64 processes only (arm64: $out)" ($native -ne 0 -and $emulated -eq 0)

# 2. the new x64 package says which one to take
$x64 = (Get-Item "$In\keyboard-unsigned\*-x64.msi").FullName; $arm = (Get-Item "$In\keyboard-unsigned\*-arm64.msi").FullName
$rc = Msi i $x64 new-x64.log
Check 'new x64 package refuses and names -arm64.msi' ($rc -eq 1603 -and (Select-String -Path logs\new-x64.log -SimpleMatch 'ends in -arm64.msi' -Quiet))

# 3. the ARM64 package, over the x64 0.4.0
$rc = Msi i $arm arm64.log
Check 'ARM64 package installs' ($rc -eq 0)
Get-ChildItem -Recurse -File $dir -ErrorAction SilentlyContinue | ForEach-Object { "  $($_.FullName) $($_.Length)" }
foreach ($v in @('Registry64', "$dir\arm64\kbd.dll"), @('Registry32', "$dir\x86\kbd.dll")) {
  $k = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', $v[0]).OpenSubKey("SOFTWARE\Classes\CLSID\$clsid\InprocServer32")
  $got = if ($k) { $k.GetValue('') }
  Check "$($v[0]) COM server is $($v[1]) (got $got)" ($got -eq $v[1])
}
$h = "$In\keyboard-harness"
foreach ($c in @('arm64', 'kbd_arm64.dll'), @('x64', 'kbd_x64.dll'), @('x86', 'x86\kbd.dll')) {
  $out = (& "$h\$($c[0]).exe" com-load 2>&1 | Out-String).Trim()
  Check "$($c[0]) process loads the keyboard: $out" ($LASTEXITCODE -eq 0 -and $out -like "*$($c[1])")
}
$out = & "$h\arm64.exe" enum 2>&1 | Out-String; Write-Host $out
Check 'Windows lists the keyboard' ($out -match 'E384AABE')

# 4. typing in Notepad: needs a desktop that accepts keys, which a hosted runner may not give, so it is reported, not counted
Get-Process WWAHost -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 3   # a first-run page in front of the runner's desktop
try { & "$h\arm64.exe" wait-unlock 1; & "$h\arm64.exe" suite notepad 2>&1 | Tee-Object logs\suite.log } catch { Write-Host "suite: $_" }

# 5. uninstall
$rc = Msi x $arm uninstall.log
Check 'uninstall' ($rc -eq 0)
Check 'no files left' (-not (Get-ChildItem -Recurse -File $dir -ErrorAction SilentlyContinue))
foreach ($v in 'Registry64', 'Registry32') {
  $b = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', $v)
  Check "$v clean" (-not ($b.OpenSubKey("SOFTWARE\Classes\CLSID\$clsid") -or $b.OpenSubKey("SOFTWARE\Microsoft\CTF\TIP\$clsid")))
}
Write-Host "$fail failed"; if ($fail) { exit 1 }
