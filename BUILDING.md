# Building PandEH

PandEH is written in Rust. Windows is the platform it is made and tested
for. Linux and macOS are not released or supported yet; what is known of them is below.

## Windows

1. **Visual Studio Build Tools** (2022 or later), the free download from Microsoft. In the
   installer, tick **Desktop development with C++**: it brings the MSVC compiler and linker
   and the Windows SDK, which Rust uses on Windows.
2. **Rust**, from <https://rustup.rs>: run `rustup-init.exe` and accept the defaults (the
   stable toolchain, `x86_64-pc-windows-msvc`). Any recent stable Rust works; the
   project is built with Rust 1.99.
3. In a terminal, in this folder:

   ```
   cargo build --release
   ```

   The first build downloads the libraries it uses (listed in `Cargo.lock`, so the
   versions are exactly those of this release) and takes a few minutes. It makes:

   - `target\release\pandeh.exe`: the program. It needs nothing else beside it (the
     C runtime is linked in, see `.cargo\config.toml`), so it can be copied anywhere.
   - `target\release\peh.exe`: the command-line tool (index, scan, test libraries,
     benchmarks; `peh --help`).

4. Optional: `cargo test --workspace` runs the tests.

### A release zip

`scripts\package.ps1` builds the program the way releases are made (its build paths
taken out of the executable) and packs it with the README, the license and a short
start-here note into `dist\PandEH-<version>-windows-x64.zip`:

```
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

`-TestLibrary` makes one with a small generated library beside the program as well;
`-Source` makes the source zip (this folder as it is in git).

## Linux

The build needs GTK 3, xkbcommon and Wayland development files for the file dialogs and
the window. On Debian or Ubuntu:

```
sudo apt-get install -y build-essential pkg-config libgtk-3-dev libxkbcommon-dev libwayland-dev
cargo build --release
```

It builds, but not all of its tests pass there yet. Some features are Windows-only (the Recycle Bin, AVIF and HEIC through Windows'
decoders, the browser list for links); the rest works.

## macOS

`cargo build --release` with the Xcode command-line tools installed
(`xcode-select --install`). It is not tested there.

## After changing a dependency

`python scripts/third-party.py` writes `THIRD-PARTY-LICENSES.txt` anew: the libraries built
into the program, with their notices. A test fails when it is out of date.

## Where things are

`README.md` describes the program and, under Development, the crates and the benchmarks.
`CHANGELOG.md` lists what changed in each version. The browser companion is
`companion/pandeh.user.js`, built into the program (Settings → Browser companion
installs it).
