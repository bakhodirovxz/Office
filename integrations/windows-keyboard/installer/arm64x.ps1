# Builds kbd.dll for the ARM64 package: an ARM64X pure forwarder without code, after Microsoft's recipe
# (https://learn.microsoft.com/windows/arm/arm64x-build). An ARM64 process gets kbd_arm64.dll, an x64 process kbd_x64.dll.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.ARM64 -property installationPath
if (-not $vs) { throw 'no Visual Studio with the MSVC ARM64 tools' }
# the ARM64 developer prompt's environment (cross tools on an x64 PC)
cmd /c "`"$vs\VC\Auxiliary\Build\vcvarsall.bat`" x64_arm64 >nul && set" | ForEach-Object { if ($_ -match '^([^=]+)=(.*)$') { Set-Item "env:$($Matches[1])" $Matches[2] } }
$w = Join-Path (Split-Path $Out) 'fwd'; New-Item -ItemType Directory -Force $w | Out-Null
function Run($exe) { & $exe @args; if ($LASTEXITCODE) { throw "$exe $args -> $LASTEXITCODE" } }
Push-Location $w
try {
  Set-Content empty.cpp ''
  $exports = 'DllGetClassObject', 'DllCanUnloadNow', 'DllRegisterServer', 'DllUnregisterServer'
  foreach ($a in 'x64', 'arm64') { Set-Content "$a.def" (@('EXPORTS') + ($exports | ForEach-Object { "  $_ = kbd_$a.$_" })) }
  Run cl.exe /c /Foempty_arm64.obj empty.cpp
  Run cl.exe /c /arm64EC /Foempty_x64.obj empty.cpp
  Run lib.exe /machine:x64 /def:x64.def /out:kbd_x64.lib
  Run lib.exe /machine:arm64 /def:arm64.def /out:kbd_arm64.lib
  Run link.exe /dll /noentry /machine:arm64x /defArm64Native:arm64.def /def:x64.def empty_arm64.obj empty_x64.obj /out:$Out kbd_arm64.lib kbd_x64.lib
} finally { Pop-Location }
Remove-Item -Recurse $w
Get-ChildItem (Split-Path $Out) | Where-Object { $_.Name -like 'kbd.*' -and $_.FullName -ne $Out } | Remove-Item   # import library of the forwarder
