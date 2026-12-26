# Screenshots of the program for the release page and the README: dist\screenshots\*.png
#
#   powershell -ExecutionPolicy Bypass -File scripts\screenshots.ps1
#
# Everything shown comes from `peh showcase`: a made-up library of generated landscapes
# with safe-for-work tags, ratings, collections, a comment and tag highlights. It is
# built in a folder of its own (C:\Users\Public\PandEH showcase, deleted and made
# again each run), never from your library or your data folder. Needs the release build
# (cargo build --release).

param([string]$Size = '1600x1000')

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$peh = Join-Path $root 'target\release\peh.exe'
$app = Join-Path $root 'target\release\pandeh.exe'
foreach ($exe in @($peh, $app)) {
    if (-not (Test-Path $exe)) { throw "$exe is missing: run cargo build --release first" }
}

# Folder paths show in the pictures (the details panel, the Dupe Checker), so the showcase
# lives where the path names no one: under the Public profile, not your own.
$showcase = Join-Path $env:PUBLIC 'PandEH showcase'
if ($showcase -match [regex]::Escape($env:USERNAME)) { throw "the showcase path $showcase names the user; pick another" }
if (Test-Path $showcase) { Remove-Item -Recurse -Force $showcase }
& $peh showcase --out $showcase
if ($LASTEXITCODE -ne 0) { throw "peh showcase failed" }
$data = Join-Path $showcase 'data'

$out = Join-Path $root 'dist\screenshots'
if (Test-Path $out) { Get-ChildItem $out -Filter *.png | Remove-Item -Force }
New-Item -ItemType Directory -Force $out | Out-Null

# (file, extra arguments): each run starts the app on the showcase, waits, and saves the window.
$shots = @(
    @('library.png', @('--details', '--wait', '4')),
    @('list.png', @('--view', 'Compact', '--details', '--wait', '3')),
    @('tag-highlights.png', @('--view', 'Compact', '--tagstyles', '--wait', '3')),
    @('reader.png', @('--open', '0', '--page', '4', '--wait', '3')),
    @('reader-double.png', @('--open', '0', '--page', '2', '--mode', 'double', '--wait', '3')),
    @('reader-strip.png', @('--open', '1', '--page', '3', '--strip', '--wait', '3')),
    @('setup-wizard.png', @('--wizard', '1', '--wait', '2')),
    @('dupe-checker.png', @('--dupes-compare', '--wait', '6')),
    @('settings.png', @('--tools', 'settings', '--settings-page', 'Reader', '--wait', '2')),
    @('statistics.png', @('--tools', 'stats', '--wait', '3')),
    # Made-up downloads (addresses that can never resolve): last, as the later runs would
    # show them going on.
    @('downloads.png', @('--downloads', '--demo-downloads', '--wait', '3'))
)
foreach ($s in $shots) {
    $file = Join-Path $out $s[0]
    $argv = @('--screenshot', $file, '--data-dir', $data, '--window', $Size) + $s[1]
    # Piped, so PowerShell waits for the window to close (it does not wait for a windowed program otherwise).
    & $app @argv | Out-Null
    if (-not (Test-Path $file)) { throw "no screenshot for $($s[0])" }
    Write-Host "  $($s[0])"
}
Write-Host "Screenshots in $out"
