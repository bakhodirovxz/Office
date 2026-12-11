# Invokes the first UI Automation element whose name is like -Name (PowerShell wildcards, e.g. '*: Sample text' in any UI language) in the windows of one process (egui exposes its widgets through AccessKit).
#   powershell -File scripts/plugins/uia-invoke.ps1 -ProcessId <pid> -Name <text> [-Wait 20] [-Locate]
# One JSON line: { found, name, how } (with -Locate nothing is invoked; instead `at`: the element's centre relative to the window's client area and
# `window`: that area's size, both in physical pixels, for a click through the app's own control channel). Exit 0 when found, 2 when not.
# Our code, MIT OR Apache-2.0.
param([Parameter(Mandatory)][int]$ProcessId, [Parameter(Mandatory)][string]$Name, [int]$Wait = 20, [switch]$Locate)
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]
$byPid = New-Object System.Windows.Automation.PropertyCondition($A::ProcessIdProperty, $ProcessId)
$hit = $null
for ($i = 0; $i -lt $Wait -and -not $hit; $i++) {
  $top = $null
  foreach ($w in $A::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, $byPid)) {
    $hit = @($w.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -like $Name })[0]
    if ($hit) { $top = $w; break }
  }
  if (-not $hit) { Start-Sleep -Seconds 1 }
}
if (-not $hit) { '{"found":false}'; exit 2 }
if ($Locate) {
  $r = $hit.Current.BoundingRectangle
  $c = $top.FindFirst([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)   # the window's first AccessKit node: its left/top is the client origin, its width close to the client's (a few points off at most)
  $t = if ($c) { $c.Current.BoundingRectangle } else { $top.Current.BoundingRectangle }
  '{"found":true,"name":' + (ConvertTo-Json $hit.Current.Name -Compress) + ',"at":[' + [int]($r.X + $r.Width / 2 - $t.X) + ',' + [int]($r.Y + $r.Height / 2 - $t.Y) + '],"window":[' + [int]$t.Width + ',' + [int]$t.Height + ']}'
  exit 0
}
$p = $null
if ($hit.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); $how = 'invoke' }
else { '{"found":true,"how":"no invoke pattern"}'; exit 3 }
'{"found":true,"name":' + (ConvertTo-Json $hit.Current.Name -Compress) + ',"how":"' + $how + '"}'
