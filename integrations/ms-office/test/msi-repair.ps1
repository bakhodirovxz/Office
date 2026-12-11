<#
.SYNOPSIS
  The MSI's own repair and report (installer/addin.wxs "AddinCheck", diagnose.ps1 -Installer), per-user, silent:
  1. plants what Office leaves after a crash (a Disabled Items entry naming the add-in DLL, LoadBehavior=2), installs the MSI
     with /qn, and checks the log, the registry, and that a Word of its own then loads the add-in (COMAddIns Connect=True)
     and shows its ribbon tab; when the add-in was installed before, the tab must be missing before the install (the plant
     really disables it);
  2. plants an Office policy the installer cannot fix (RestrictToList=1, under a test key: a standard user cannot write
     Software\Policies) and installs again with /qn: it must not wait for anyone, and the log must name the problem.
  Every planted value is removed in `finally`. If the add-in was not installed before, it is uninstalled at the end.
  Needs Word, and no Word running. Word is started interactively on a scratch document and quit by the test (a Word started
  for automation, as by New-Object -ComObject, ignores Disabled Items).
.PARAMETER Msi  the per-user MSI (build-msi.ps1).
#>
param([Parameter(Mandatory = $true)][string]$Msi)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
. (Join-Path $here '..\addin-ids.ps1')
$Msi = (Resolve-Path $Msi).Path
if (Get-Process WINWORD -ErrorAction SilentlyContinue) { throw 'close Word first: the check starts its own Word' }
$cu = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', 'Registry64')
$disabledKey = 'Software\Microsoft\Office\16.0\Word\Resiliency\DisabledItems'
$plantName = 'HoshiyaTest' + (Get-Random -Maximum 99999)
$policyRoot = 'Software\AddinCheckTestPolicies'
$wasInstalled = $null -ne $cu.OpenSubKey("Software\Classes\CLSID\$Clsid")
$logDir = Split-Path $Msi
$rc = 0
function Check($ok, $what) { if ($ok) { Write-Output "ok   $what" } else { Write-Output "FAIL $what"; $script:rc = 1 } }
function Install($log, $extra) {
  $a = @('/i', "`"$Msi`"", '/qn', '/l*v', "`"$log`"") + $extra
  $t = [Diagnostics.Stopwatch]::StartNew()
  $p = Start-Process msiexec -ArgumentList $a -PassThru; $p.WaitForExit(300000) | Out-Null   # not -Wait: it also waits for child processes
  Write-Host "install $([IO.Path]::GetFileName($log)): exit $($p.ExitCode), $($t.ElapsedMilliseconds) ms"   # not the return value
  if ($p.ExitCode) { throw "msiexec failed ($($p.ExitCode))" }
  (Get-Content $log -Encoding Unicode) -join "`n"
}
$doc = Join-Path $logDir 'repair-test.docx'
$brand = (Get-Content (Join-Path $here '..\..\..\brand\brand.toml') -Raw) -replace '(?s).*?\nname = "([^"]*)".*', '$1'   # the ribbon tab's name
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class WordWin {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
  [DllImport("oleacc.dll")] static extern int AccessibleObjectFromWindow(IntPtr hwnd, uint id, ref Guid iid, [MarshalAs(UnmanagedType.IDispatch)] out object o);
  // The Word object model of the Word that owns this main window (its document pane, OBJID_NATIVEOM), or null.
  public static object Window(IntPtr main) {
    IntPtr h = FindWindowEx(FindWindowEx(FindWindowEx(main, IntPtr.Zero, "_WwF", null), IntPtr.Zero, "_WwB", null), IntPtr.Zero, "_WwG", null);
    if (h == IntPtr.Zero) return null;
    Guid iid = new Guid("00020400-0000-0000-C000-000000000046"); object o;
    return AccessibleObjectFromWindow(h, 0xFFFFFFF0, ref iid, out o) == 0 ? o : null;
  }
}
'@
function Word-Connect {
  if (-not (Test-Path $doc)) { $w = New-Object -ComObject Word.Application; $d = $w.Documents.Add(); $d.SaveAs2($doc, 16); $d.Close(); $w.Quit() }
  $exe = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\WINWORD.EXE').'(default)'
  $p = Start-Process $exe -ArgumentList '/q', "`"$doc`"" -PassThru
  try {
    # Through the window, not BindToMoniker/GetActiveObject: Word registers in the running object table only later, and
    # BindToMoniker would then start a second, /Automation Word (which ignores Disabled Items) and report on that one.
    $w = $null
    for ($i = 0; $i -lt 90 -and -not $w; $i++) { Start-Sleep -Milliseconds 500; $p.Refresh(); if ($p.MainWindowHandle -ne 0) { $x = [WordWin]::Window($p.MainWindowHandle); if ($x) { $w = $x.Application } } }
    if (-not $w) { throw 'no Word window' }
    Start-Sleep 5   # COM add-ins and the ribbon load after the document window
    $c = $null; foreach ($a in $w.COMAddIns) { if ($a.ProgId -eq $ProgId) { $c = [bool]$a.Connect } }
    # The tab is what the user sees, and what Disabled Items takes away: with a honoured record Word 2019 still reports
    # Connect=True but builds no tab (checked 2026-12-10).
    $A = [Windows.Automation.AutomationElement]
    $cond = New-Object Windows.Automation.AndCondition (New-Object Windows.Automation.PropertyCondition $A::NameProperty, $brand), (New-Object Windows.Automation.PropertyCondition $A::ControlTypeProperty, ([Windows.Automation.ControlType]::TabItem))
    $tab = [bool]$A::FromHandle($p.MainWindowHandle).FindFirst('Descendants', $cond)
    return "Connect=$c tab=$tab"
  } finally {
    try { $w.Quit([ref]0) } catch { }
    if (-not $p.WaitForExit(20000)) { Stop-Process -Id $p.Id -Force }
  }
}

try {
  # --- 1. what Office leaves behind: a Disabled Items record (type 1 = COM add-in, path length, name length, the lower-case DLL
  # path, a name; UTF-16; Word 2019 honours this shape, checked 2026-12-10) + LoadBehavior 2
  $path = Join-Path $env:LOCALAPPDATA "Programs\$brand\OfficeAddin\UzTranslit.OfficeAddin.dll"
  $p = [Text.Encoding]::Unicode.GetBytes("$($path.ToLower())`0"); $n = [Text.Encoding]::Unicode.GetBytes("test entry`0")
  $rec = [BitConverter]::GetBytes([int]1) + [BitConverter]::GetBytes($p.Length) + [BitConverter]::GetBytes($n.Length) + $p + $n
  $cu.CreateSubKey($disabledKey).SetValue($plantName, [byte[]]$rec, 'Binary')
  if ($wasInstalled) { $c = Word-Connect; Check ($c -like '*tab=False') "before the install, the planted record alone takes the tab away ($c)" }
  foreach ($v in 'Registry64', 'Registry32') {
    $k = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', $v).OpenSubKey("Software\Microsoft\Office\Word\Addins\$ProgId", $true)
    if ($k) { $k.SetValue('LoadBehavior', 2, 'DWord') }
  }
  $log = Join-Path $logDir 'repair-fix.log'
  $text = Install $log @()
  Check ($text -match 'WixQuietExec:.*fixed: removed ' + $plantName) 'log: the planted Disabled Items entry was removed'
  Check ($text -match 'WixQuietExec:.*RESULT: fixed=\d+ unfixed=\s') 'log: RESULT with nothing left unfixed'
  Check ($null -eq $cu.OpenSubKey($disabledKey).GetValue($plantName)) 'registry: the entry is gone'
  foreach ($v in 'Registry64', 'Registry32') {
    $lb = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', $v).OpenSubKey("Software\Microsoft\Office\Word\Addins\$ProgId").GetValue('LoadBehavior')
    Check ($lb -eq 3) "registry: Word LoadBehavior=3 ($v)"
  }
  Check ($cu.OpenSubKey('Software\Microsoft\Office\16.0\Word\Resiliency\DoNotDisableAddinList').GetValue($ProgId) -eq 1) 'registry: DoNotDisableAddinList'
  $c = Word-Connect
  Check ($c -eq 'Connect=True tab=True') "Word loads the add-in and shows its tab ($c)"

  # --- 2. what it cannot fix: a policy. /qn must not wait; the log names it.
  $cu.CreateSubKey("$policyRoot\16.0\word\Resiliency").SetValue('RestrictToList', 1, 'DWord')
  $log = Join-Path $logDir 'repair-policy.log'
  $text = Install $log @("ADDINCHECK_ARGS=`"-PolicyRoot $policyRoot`"")
  Check ($text -match "WixQuietExec:.*PROBLEM: Policy 'Block all unmanaged add-ins' is on for Word") 'log: the policy problem'
  Check ($text -match 'WixQuietExec:.*RESULT: fixed=\d+ unfixed=policy') 'log: RESULT unfixed=policy'
} finally {
  $k = $cu.OpenSubKey($disabledKey, $true); if ($k -and $null -ne $k.GetValue($plantName)) { $k.DeleteValue($plantName) }
  if ($cu.OpenSubKey($policyRoot)) { $cu.DeleteSubKeyTree($policyRoot) }
  if (-not $wasInstalled) {
    $p = Start-Process msiexec -ArgumentList @('/x', "`"$Msi`"", '/qn') -PassThru; $p.WaitForExit()
    Write-Output "uninstalled (was not installed before): exit $($p.ExitCode)"
  }
}
exit $rc
