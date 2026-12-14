# Phase 9 WP2 done-check (PLAN D8): desktop Word opens, saves and reopens a document whose comments, footnotes, lists and
# tracked changes carry ids from three co-editing members' ranges (2^21 and up). Synthetic text only.
#   powershell -ExecutionPolicy Bypass -File scripts/coedit/word-roundtrip.ps1 -Dir E:/office-target/p9-engine/word -Target E:/office-target/p9-engine/docs
param([Parameter(Mandatory = $true)][string]$Dir, [Parameter(Mandatory = $true)][string]$Target)
$ErrorActionPreference = 'Stop'
$root = (git rev-parse --show-toplevel)
$env:COEDIT_WORD_DIR = $Dir
$env:CARGO_TARGET_DIR = $Target
New-Item -ItemType Directory -Force $Dir | Out-Null
Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $Dir 'room.docx'), (Join-Path $Dir 'word.docx')
cargo test --manifest-path "$root/domains/docs/Cargo.toml" -p docs-coedit --test word -- --ignored --exact make --nocapture
if ($LASTEXITCODE -ne 0) { throw 'make failed' }
# our own Word instance only (its PID is the one process that was not there before; nothing else is touched)
$before = @(Get-Process WINWORD -ErrorAction SilentlyContinue | ForEach-Object Id)
$word = New-Object -ComObject Word.Application
Start-Sleep 2
$mine = @(Get-Process WINWORD -ErrorAction SilentlyContinue | Where-Object { $before -notcontains $_.Id } | ForEach-Object Id)
$word.Visible = $false
$word.DisplayAlerts = 0
try {
    [string]$in = (Resolve-Path (Join-Path $Dir 'room.docx')).Path
    $doc = $word.Documents.Open($in, $false, $false)
    "Word opened room.docx: {0} comments, {1} revisions, {2} footnotes, {3} lists" -f $doc.Comments.Count, $doc.Revisions.Count, $doc.Footnotes.Count, $doc.Lists.Count
    [string]$out = Join-Path (Resolve-Path $Dir).Path 'word.docx'
    $ff = 16   # wdFormatXMLDocument
    $doc.SaveAs2([ref]$out, [ref]$ff)
    $doc.Close([ref]0)
    $doc = $word.Documents.Open($out, $false, $true)
    "Word reopened word.docx: {0} comments, {1} revisions, {2} footnotes, {3} lists" -f $doc.Comments.Count, $doc.Revisions.Count, $doc.Footnotes.Count, $doc.Lists.Count
    $doc.Close([ref]0)
} finally {
    try { $word.Quit() } catch {}
    try { [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($word) } catch {}
    [GC]::Collect(); [GC]::WaitForPendingFinalizers(); Start-Sleep 2
    if ($mine.Count -eq 1) { Get-Process -Id $mine[0] -ErrorAction SilentlyContinue | Stop-Process -Force }
}
cargo test --manifest-path "$root/domains/docs/Cargo.toml" -p docs-coedit --test word -- --ignored --exact check --nocapture
if ($LASTEXITCODE -ne 0) { throw 'check failed' }
