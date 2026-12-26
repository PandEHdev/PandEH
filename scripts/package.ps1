# Builds a release zip: dist\PandEH-<version>-windows-x64.zip
#
#   powershell -ExecutionPolicy Bypass -File scripts\package.ps1
#
# The build is made in its own target folder with the source paths that Rust
# keeps for error messages rewritten, so the executable carries no trace of the
# folders (or user name) it was built from. The zip holds only the program,
# README, licenses and a short start-here note: no settings, index or sign-ins.

#   -TestLibrary: also put a small generated library beside the program, for trying it
#   out (a VM, say): dist\PandEH-<version>-windows-x64-test-library.zip
#   -Preview: a build for trying out what is not released yet, named after the commit
#   (dist\PandEH-<version>-preview-<commit>-windows-x64.zip), so a released zip of
#   the same version is never overwritten. Tracked files must be committed first.
#   -Source: the source code instead, as committed in git (BUILDING.md says how to build
#   it): dist\PandEH-<version>-source.zip. Only files git tracks go in, so nothing
#   ignored or untracked (notes, temporary folders, builds) can slip in.

param([switch]$TestLibrary, [switch]$Source, [switch]$Preview)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

if ($Source) {
    # The zip is a commit: tracked files with changes not committed would be left out
    # silently, so it refuses instead.
    $dirty = git status --porcelain --untracked-files=no
    if ($dirty) { throw "tracked files have uncommitted changes; commit them first:`n$dirty" }
    $commit = (git rev-parse --short HEAD).Trim()
    New-Item -ItemType Directory -Force (Join-Path $root 'dist') | Out-Null
    $zip = Join-Path $root "dist\PandEH-$version-source.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    git archive --format=zip --prefix="PandEH-$version-source/" -o $zip HEAD
    if ($LASTEXITCODE -ne 0) { throw "git archive failed" }
    Write-Host "Source of $version (commit $commit): $zip"
    Get-Item $zip | Select-Object FullName, Length
    return
}
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $HOME '.rustup' }

# RUSTFLAGS replaces .cargo\config.toml's flags, so the static C runtime is repeated here.
$flags = @(
    '-C', 'target-feature=+crt-static',
    "--remap-path-prefix=$root=pandeh",
    "--remap-path-prefix=$cargoHome=cargo",
    "--remap-path-prefix=$rustupHome=rustup",
    # The debug-symbols path written into the exe: the file name only.
    '-C', 'link-arg=/PDBALTPATH:%_PDB%'
)
$env:RUSTFLAGS = ($flags | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join ' '
$env:CARGO_TARGET_DIR = Join-Path $root 'target\package'

cargo build --release -p pandeh
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
$exe = Join-Path $env:CARGO_TARGET_DIR 'release\pandeh.exe'

# Nothing of the build machine left in the program.
$bytes = [System.IO.File]::ReadAllBytes($exe)
$text = [System.Text.Encoding]::ASCII.GetString($bytes)
foreach ($leak in @($root, $cargoHome, $rustupHome, $HOME, $env:USERNAME)) {
    if ($leak -and $text.IndexOf($leak, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw "the executable still contains '$leak'"
    }
}

$label = $version
if ($Preview) {
    $dirty = git status --porcelain --untracked-files=no
    if ($dirty) { throw "tracked files have uncommitted changes; commit them first:`n$dirty" }
    $label = "$version-preview-$((git rev-parse --short HEAD).Trim())"
}
$name = "PandEH-$label-windows-x64"
$stage = Join-Path $root "target\package\$name"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory $stage | Out-Null
Copy-Item $exe, README.md, CHANGELOG.md, LICENSE, THIRD-PARTY-LICENSES.txt $stage
# The note is shared with the CI release build (where a workflow makes the zip itself).
(Get-Content -Raw -Encoding utf8 (Join-Path $PSScriptRoot 'start-here.txt')).Replace('{label}', $label) |
    Set-Content -Encoding utf8 -NoNewline (Join-Path $stage 'Start here.txt')

if ($TestLibrary) {
    # Generated pictures (no real galleries), made by the project's own generator. Built in
    # the ordinary target folder: the generator is not shipped.
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    $lib = Join-Path $stage 'Test library'
    cargo run -q --release -p pandeh-tool -- gen --out $lib -n 14 -m 18 --size 900x1280 --inbox-pct 30 --archive-pct 20 --seed 7
    if ($LASTEXITCODE -ne 0) { throw "generating the test library failed" }
    $galleries = Join-Path $lib 'library'
    $folders = @(Get-ChildItem -LiteralPath $galleries -Directory | Sort-Object Name)
    # For the Dupe Checker: a gallery saved twice ("(1)"), and one with its pages in it twice
    # under two naming schemes (two downloads merged).
    $twice = $folders[0]
    Copy-Item -LiteralPath $twice.FullName -Destination (Join-Path $galleries "$($twice.Name) (1)") -Recurse
    $doubled = $folders[1]
    foreach ($f in Get-ChildItem -LiteralPath $doubled.FullName -File) {
        Copy-Item -LiteralPath $f.FullName -Destination (Join-Path $doubled.FullName ("{0} [Test Circle] long original name{1}" -f $f.BaseName, $f.Extension))
    }
    @"
A small made-up library for trying PandEH: generated pictures, no real galleries.

  library\   galleries to add as a library folder
  inbox\     galleries to add as an inbox (they count as unread)

In PandEH: Settings > Library folders..., add "library", then add "inbox" with
"Inbox" ticked. Some galleries are .cbz archives.

For the Dupe Checker (top bar):
  "$($twice.Name)" is also there as "$($twice.Name) (1)": Duplicate galleries.
  "$($doubled.Name)" has every page twice, under two naming schemes: Doubled pages.
"@ | Set-Content -Encoding utf8 (Join-Path $lib 'About this test library.txt')
    $name = "$name-test-library"
}

$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$zip = Join-Path $dist "$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
# Entries named by hand: Windows PowerShell's Compress-Archive and ZipFile both
# write backslashes into the paths, which unzip tools elsewhere misread.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::Open($zip, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    $top = Split-Path -Leaf $stage
    foreach ($file in Get-ChildItem -LiteralPath $stage -File -Recurse) {
        # Folders inside the stage (the test library) keep their place, with forward slashes.
        $rel = $file.FullName.Substring($stage.Length + 1).Replace('\', '/')
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file.FullName, "$top/$rel", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally {
    $archive.Dispose()
}
Get-Item $zip | Select-Object FullName, Length
