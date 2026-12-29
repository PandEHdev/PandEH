//! New versions of PandEH itself: what the newest release on GitHub is, and putting it in place
//! of the program that runs. Only looked for when the user asks, or has turned it on.
//!
//! What keeps a download honest: it comes over HTTPS from this project's own releases and
//! nowhere else, and is the file GitHub lists there, by its SHA-256. That guards against a
//! damaged or swapped download, not against someone who can publish releases in the project's
//! name. Releases are built on GitHub's machines, which keeps a record of it for each zip
//! (`gh attestation verify`).

use crate::Transport;
use anyhow::{bail, ensure, Context, Result};
use pandeh_core::log as L;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const PAGE: &str = "https://github.com/PandEHdev/PandEH/releases";
const LATEST: &str = "https://api.github.com/repos/PandEHdev/PandEH/releases/latest";
const FILES: &str = "https://github.com/PandEHdev/PandEH/releases/download/";

/// For trying an update without publishing one: a server on this computer standing in for
/// GitHub (PANDEH_TEST_UPDATES, its address). Not in a release build, whatever the environment.
pub(crate) fn stand_in() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("PANDEH_TEST_UPDATES")
        .ok()
        .filter(|a| a.starts_with("http://127.0.0.1:"))
}

fn address(real: &str) -> String {
    match stand_in() {
        Some(at) => real.replacen("https://", &format!("{at}/"), 1),
        None => real.to_string(),
    }
}

/// The program is about 40 MB; anything near this is not it.
const MAX_PROGRAM: u64 = 300 << 20;
/// Release notes are shown up to here.
const MAX_NOTES: usize = 20_000;

pub type Version = (u32, u32, u32);

/// "1.2.3" or "v1.2.3".
pub fn parse_version(s: &str) -> Option<Version> {
    let mut it = s
        .trim()
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// A published release with a download for this system.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// What changed, as written on the release's page (Markdown).
    pub notes: String,
    pub size: u64,
    pub url: String,
    pub sha256: String,
}

impl Release {
    pub fn name(&self) -> String {
        let (a, b, c) = self.version;
        format!("{a}.{b}.{c}")
    }
}

/// The newest release. None when there is none, or none for this system.
pub fn latest(t: &dyn Transport) -> Result<Option<Release>> {
    let r = t.get(&address(LATEST), None)?;
    match r.status {
        200 => {}
        404 => return Ok(None),
        403 | 429 => {
            bail!("GitHub asks to wait (too many requests from this address); try again in an hour")
        }
        s => bail!("GitHub answered with HTTP {s}"),
    }
    read(&r.body)
}

fn read(body: &str) -> Result<Option<Release>> {
    let v: Value = serde_json::from_str(body).context("GitHub's answer could not be read")?;
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return Ok(None);
    }
    let tag = v["tag_name"].as_str().unwrap_or("");
    let version = parse_version(tag).context("the newest release has no version number")?;
    let (a, b, c) = version;
    // The one name a release's zip has (scripts/package.ps1).
    let file = format!("PandEH-{a}.{b}.{c}-windows-x64.zip");
    let Some(asset) = v["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["name"].as_str() == Some(&file))
    else {
        return Ok(None);
    };
    // Not taken from the answer: it can only be this file of this release.
    let url = address(&format!("{FILES}v{a}.{b}.{c}/{file}"));
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("GitHub gives no checksum for the download")?
        .to_lowercase();
    let notes = v["body"].as_str().unwrap_or("");
    // The checksum at their end is for those who download by hand.
    let notes = notes.split("**SHA-256**").next().unwrap_or("").trim();
    Ok(Some(Release {
        version,
        notes: notes.chars().take(MAX_NOTES).collect(),
        size: asset["size"].as_u64().unwrap_or(0),
        url,
        sha256,
    }))
}

/// Where the program it replaced is kept until the new one has started.
fn old_program(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// Put a release's program in the place of `exe`, once the downloaded zip is found to be the
/// one GitHub lists. The running program can't be written over, but it can be renamed: it
/// becomes `pandeh.exe.old` beside it (see `clean_up`), and goes on running until it is closed.
/// Nothing else in the folder is touched, and refused or failed, the program stays as it was.
pub fn install(release: &Release, zip: &[u8], exe: &Path) -> Result<()> {
    let got = pandeh_core::filehash::sha256(zip);
    ensure!(
        got == release.sha256,
        "the file downloaded is not the one GitHub lists, so nothing was changed (its SHA-256 is {got})"
    );
    let program = program_in(zip)?;
    let temp = pandeh_core::platform::temp_beside(exe);
    let written = std::fs::write(&temp, &program)
        .and_then(|()| pandeh_core::platform::sync_file(&temp))
        .with_context(|| {
            format!(
                "the new version could not be written to {}",
                exe.parent().unwrap_or(exe).display()
            )
        });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    swap(&temp, exe).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// `new` takes `exe`'s name, and `exe` is put aside; back again when that fails.
fn swap(new: &Path, exe: &Path) -> Result<()> {
    let old = old_program(exe);
    if old.exists() {
        std::fs::remove_file(&old).with_context(|| format!("{} is in the way", old.display()))?;
    }
    std::fs::rename(exe, &old).context("the running program could not be renamed")?;
    if let Err(e) = std::fs::rename(new, exe) {
        std::fs::rename(&old, exe).with_context(|| {
            format!(
                "the program is now named {}: rename it back by hand",
                old.display()
            )
        })?;
        return Err(e).context("the new version could not take the program's place");
    }
    Ok(())
}

/// The program in a release's zip: `<one folder>/pandeh.exe`.
fn program_in(zip: &[u8]) -> Result<Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip)).context("not a zip file")?;
    let is_it = |n: &str| {
        n.split_once('/')
            .is_some_and(|(folder, file)| !folder.is_empty() && file == "pandeh.exe")
    };
    let at = (0..z.len())
        .find(|&i| {
            z.by_index(i)
                .is_ok_and(|f| f.name().is_ok_and(|n| is_it(&n)))
        })
        .context("there is no pandeh.exe in the release")?;
    let file = z.by_index(at)?;
    let mut out = Vec::new();
    // Counted as it unpacks: the size a zip claims can be wrong.
    file.take(MAX_PROGRAM + 1).read_to_end(&mut out)?;
    ensure!(
        out.len() as u64 <= MAX_PROGRAM,
        "the program in the release is far too big"
    );
    ensure!(
        out.starts_with(b"MZ"),
        "pandeh.exe in the release is not a Windows program"
    );
    Ok(out)
}

/// The new version runs: the program it replaced can go. Left for the next start when it is
/// still closing.
pub fn clean_up(exe: &Path) {
    let old = old_program(exe);
    if !old.exists() {
        return;
    }
    match std::fs::remove_file(&old) {
        Ok(()) => L::info("app", "Updated: the version before is removed"),
        Err(e) => L::info("app", format!("{} is still in use: {e}", old.display())),
    }
}
