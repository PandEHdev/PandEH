//! Optional repack: loose-image galleries to stored (uncompressed) .cbz and
//! back. One archive is one file open per gallery on the share.
//!
//! Safety: the new copy is written under a temporary name and every entry is
//! verified against its source by checksum before anything is renamed. The
//! original is then moved to a holding area, with a note of where its new copy
//! went. A folder and the archive made of it have the same date, either way round. A drive
//! that goes away midway (a network share, after hibernation) is waited for when a
//! [`Control`] is given, and nothing is deleted while it can't be seen what became of a
//! move. Emptying the holding area checks every original against its copy again
//! and deletes only those whose copy is still there and still matches. The
//! fingerprint covers the contained files, so a repacked gallery keeps its
//! identity, tags and progress.

use crate::scan::abs_path;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// A time for an archive entry, in local time as zip keeps it: a file's own modified time,
/// or now. Without one, entries show the format's earliest date, 1 January 1980.
pub fn entry_time(modified: Option<SystemTime>) -> zip::DateTime {
    let at = modified.unwrap_or_else(SystemTime::now);
    let unix = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let secs = unix + crate::platform::utc_offset_secs();
    let (y, m, d) = crate::log::civil(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    zip::DateTime::from_date_and_time(
        y.clamp(1980, 2107) as u16,
        m as u8,
        d as u8,
        (rem / 3600) as u8,
        (rem % 3600 / 60) as u8,
        (rem % 60) as u8,
    )
    .unwrap_or_default()
}

/// A file's entry time ([`entry_time`] of its modified time).
pub fn file_time(path: &Path) -> zip::DateTime {
    entry_time(std::fs::metadata(path).and_then(|m| m.modified()).ok())
}

/// The other way round: when an archive says a file was last changed, if it does.
fn entry_modified(at: Option<zip::DateTime>) -> Option<SystemTime> {
    // The format's earliest date stands for none.
    let at = at.filter(|t| t.year() > 1980)?;
    let days = crate::log::days(at.year() as i64, at.month() as i64, at.day() as i64);
    let local =
        days * 86_400 + at.hour() as i64 * 3600 + at.minute() as i64 * 60 + at.second() as i64;
    let unix = u64::try_from(local - crate::platform::utc_offset_secs()).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(unix))
}

/// For a long run of packing: how it is stopped, and what it says while it waits.
pub struct Control<'a> {
    pub stop: &'a AtomicBool,
    pub say: &'a dyn Fn(&str),
}

/// Stopped by the user: not a failure.
#[derive(Debug)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stopped")
    }
}

impl std::error::Error for Stopped {}

/// Whether this error is a full disk: the next gallery would only meet the same.
pub fn is_full(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<std::io::Error>())
        .any(|e| {
            matches!(
                e.kind(),
                std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded
            )
        })
}

/// Whether this error is a stop asked for.
pub fn is_stop(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Stopped>().is_some()
}

impl Control<'_> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// A pause that a stop ends at once.
    fn pause(&self, ms: u64) {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        while !self.stopped() && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Until the library folder can be reached, however long that takes. False: stopped.
    fn wait_for(&self, root: &Path) -> bool {
        let mut said = false;
        loop {
            if self.stopped() {
                return false;
            }
            if std::fs::metadata(root).is_ok_and(|m| m.is_dir()) {
                return true;
            }
            if !said {
                said = true;
                (self.say)(&format!("Waiting for {} to be back", root.display()));
            }
            self.pause(2000);
        }
    }
}

fn check_stop(control: Option<&Control>) -> Result<()> {
    match control {
        Some(c) if c.stopped() => Err(Stopped.into()),
        _ => Ok(()),
    }
}

/// Pack or unpack (`work`), again when the drive went away under it.
fn steadily(
    root: &Path,
    control: &Control,
    mut work: impl FnMut() -> Result<String>,
) -> Result<String> {
    let mut tries = 0;
    loop {
        if !control.wait_for(root) {
            return Err(Stopped.into());
        }
        let e = match work() {
            Ok(rel) => return Ok(rel),
            // Trying again would meet the copy already made.
            Err(e) if is_stop(&e) || e.to_string() == LOST_SIGHT => return Err(e),
            Err(e) => e,
        };
        tries += 1;
        let away = e
            .chain()
            .filter_map(|c| c.downcast_ref::<std::io::Error>())
            .any(crate::platform::went_away)
            || std::fs::metadata(root).is_err();
        // Once it went away, what is wrong just after it is back is most likely the same.
        if tries > 5 || !(away || tries > 1) {
            return Err(e);
        }
        control.pause(3000);
    }
}

/// `pack_as`, for a long run: see [`Control`].
pub fn pack_steadily(root: &Path, rel: &str, ext: &str, control: &Control) -> Result<String> {
    steadily(root, control, || pack_with(root, rel, ext, Some(control)))
}

/// `unpack`, for a long run: see [`Control`].
pub fn unpack_steadily(root: &Path, rel: &str, control: &Control) -> Result<String> {
    steadily(root, control, || unpack_with(root, rel, Some(control)))
}

/// How a rename ended. A share can carry one out and lose the connection before saying so.
#[derive(Debug)]
enum Move {
    Done,
    /// It is still where it was.
    Stayed(std::io::Error),
    /// Neither can be seen.
    Unknown(std::io::Error),
}

/// Rename, and on an error look at what became of it.
fn move_to(root: &Path, from: &Path, to: &Path, control: Option<&Control>) -> Move {
    let Err(e) = crate::platform::rename_with_retry(from, to) else {
        return Move::Done;
    };
    for _ in 0..5 {
        if std::fs::metadata(from).is_ok() {
            return Move::Stayed(e);
        }
        if std::fs::metadata(to).is_ok() {
            return Move::Done;
        }
        match control {
            Some(c) if c.wait_for(root) => c.pause(500),
            _ => break,
        }
    }
    Move::Unknown(e)
}

pub const HOLDING_DIR: &str = ".pandeh-holding";
/// Beside each held original: the root-relative path of the copy that replaced it.
const NOTE_EXT: &str = ".copied-to";

fn checksum(bytes: &[u8]) -> blake3::Hash {
    blake3::hash(bytes)
}

fn into_holding(root: &Path, original: &Path, copy_rel: &str, control: Option<&Control>) -> Move {
    let dir = root.join(HOLDING_DIR);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        // Not tried: but gone for certain only if it can be seen where it was.
        return match std::fs::metadata(original) {
            Ok(_) => Move::Stayed(e),
            Err(_) => Move::Unknown(e),
        };
    }
    let name = original
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut dest = dir.join(&name);
    let mut n = 1;
    while dest.exists() || note_for(&dest).exists() {
        n += 1;
        dest = dir.join(format!("{name} ({n})"));
    }
    let moved = move_to(root, original, &dest, control);
    if matches!(moved, Move::Done) {
        // Without the note the original is simply never deleted automatically.
        for _ in 0..3 {
            if std::fs::write(note_for(&dest), copy_rel).is_ok() {
                break;
            }
            match control {
                Some(c) if c.wait_for(root) => c.pause(500),
                _ => break,
            }
        }
    }
    moved
}

fn note_for(held: &Path) -> PathBuf {
    let mut s = held.as_os_str().to_owned();
    s.push(NOTE_EXT);
    PathBuf::from(s)
}

/// Pack the folder gallery at `rel` into `<folder>.cbz`. Returns the archive's root-relative path.
pub fn pack(root: &Path, rel: &str) -> Result<String> {
    pack_as(root, rel, "cbz")
}

/// Pack the folder gallery at `rel` into `<folder>.<ext>` (`cbz` or `zip`: the same stored
/// archive either way, only the name differs). Returns the archive's root-relative path.
pub fn pack_as(root: &Path, rel: &str, ext: &str) -> Result<String> {
    pack_with(root, rel, ext, None)
}

fn pack_with(root: &Path, rel: &str, ext: &str, control: Option<&Control>) -> Result<String> {
    let _on = crate::log::on_file(rel);
    let folder = abs_path(root, rel);
    let date = std::fs::metadata(&folder).and_then(|m| m.modified()).ok();
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for e in std::fs::read_dir(&folder)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            bail!(
                "{} contains sub-folders; only flat galleries can be packed",
                folder.display()
            );
        }
        files.push((e.file_name().to_string_lossy().into_owned(), e.path()));
    }
    if files.is_empty() {
        bail!("{} is empty", folder.display());
    }
    files.sort_by(|a, b| crate::natsort::natural_cmp(&a.0, &b.0));
    let archive = PathBuf::from(format!("{}.{ext}", folder.display()));
    let tmp = crate::platform::temp_beside(&archive);
    if archive.exists() {
        bail!("{} already exists", archive.display());
    }
    let mut sums = Vec::with_capacity(files.len());
    let write = |sums: &mut Vec<blake3::Hash>| -> Result<()> {
        let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&tmp)?));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(true);
        for (name, path) in &files {
            check_stop(control)?;
            let bytes = std::fs::read(path)?;
            sums.push(checksum(&bytes));
            zip.start_file(name.as_str(), opts.last_modified_time(file_time(path)))?;
            zip.write_all(&bytes)?;
        }
        zip.finish()?.flush()?;
        Ok(())
    };
    if let Err(e) = write(&mut sums) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.context("packing failed; the original folder was not touched"));
    }
    // Read the archive back and compare every entry with what was read from the folder.
    let verify = || -> Result<()> {
        let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(&tmp)?))?;
        if zip.len() != files.len() {
            bail!(
                "archive has {} entries, folder has {}",
                zip.len(),
                files.len()
            );
        }
        for (i, (name, _)) in files.iter().enumerate() {
            check_stop(control)?;
            let mut entry = zip.by_index(i)?;
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut bytes)?;
            if checksum(&bytes) != sums[i] {
                bail!("{name} does not match its source after packing");
            }
        }
        drop(zip);
        crate::platform::sync_file(&tmp)?;
        // Its folder's date, or the archive would look as if it were from today.
        if let Some(date) = date {
            let _ = crate::platform::set_modified(&tmp, date);
        }
        Ok(())
    };
    if let Err(e) = verify() {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.context("verification failed; the original folder was not touched"));
    }
    match move_to(root, &tmp, &archive, control) {
        Move::Done => {}
        Move::Stayed(e) | Move::Unknown(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(anyhow::Error::from(e).context("the original folder was not touched"));
        }
    }
    // Both copies left in place would show up as two galleries: if the original
    // cannot be moved aside, the new archive goes instead. Only if it is still there, though:
    // otherwise the new archive may be all the library has.
    match into_holding(root, &folder, &format!("{rel}.{ext}"), control) {
        Move::Done => {}
        Move::Stayed(e) => {
            let _ = std::fs::remove_file(&archive);
            return Err(anyhow::Error::from(e)
                .context("the folder is still in use, so it was left as it was"));
        }
        Move::Unknown(e) => return Err(anyhow::Error::from(e).context(LOST_SIGHT)),
    }
    Ok(format!("{rel}.{ext}"))
}

const LOST_SIGHT: &str = "the drive went away while the original was being moved to the holding area, so both copies were kept";

/// Unpack the archive gallery at `rel` into a folder beside it. Returns the folder's root-relative path.
pub fn unpack(root: &Path, rel: &str) -> Result<String> {
    unpack_with(root, rel, None)
}

fn unpack_with(root: &Path, rel: &str, control: Option<&Control>) -> Result<String> {
    let archive = abs_path(root, rel);
    let date = std::fs::metadata(&archive).and_then(|m| m.modified()).ok();
    let stem = rel.rsplit_once('.').map_or(rel, |(s, _)| s);
    let folder = abs_path(root, stem);
    let tmp = crate::platform::temp_beside(&folder);
    if folder.exists() {
        bail!("{} already exists", folder.display());
    }
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let extract = || -> Result<()> {
        let mut zip =
            zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(&archive)?))?;
        for i in 0..zip.len() {
            check_stop(control)?;
            let mut entry = zip.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            // Flatten: only the file name is used, so nothing can escape the folder.
            let name = entry.name()?.replace('\\', "/");
            let base = name.rsplit('/').next().unwrap_or(&name).to_string();
            if base.is_empty() || base == ".." {
                continue;
            }
            // "C:name" would be a file on drive C, not in this folder; "a:b" a hidden stream.
            if base == "." || base.contains([':', '\0']) {
                bail!("the archive holds a file name that cannot be used: {base:?}");
            }
            let out = tmp.join(&base);
            if out.exists() {
                bail!("two entries are both named {base}");
            }
            let size = entry.size();
            let bytes = crate::io::read_at_most(&mut entry, size, 4 << 30)
                .with_context(|| format!("reading {base}"))?;
            std::fs::write(&out, &bytes)?;
            if let Some(at) = entry_modified(entry.last_modified()).or(date) {
                let _ = crate::platform::set_modified(&out, at);
            }
            // Verify what landed on disk.
            if checksum(&std::fs::read(&out)?) != checksum(&bytes) {
                bail!("{base} does not match the archive after unpacking");
            }
        }
        // Last: every file written into it gives a folder today's date.
        if let Some(date) = date {
            let _ = crate::platform::set_modified(&tmp, date);
        }
        Ok(())
    };
    if let Err(e) = extract() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e.context("unpacking failed; the archive was not touched"));
    }
    match move_to(root, &tmp, &folder, control) {
        Move::Done => {}
        Move::Stayed(e) | Move::Unknown(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(anyhow::Error::from(e).context("the archive was not touched"));
        }
    }
    match into_holding(root, &archive, stem, control) {
        Move::Done => {}
        Move::Stayed(e) => {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(anyhow::Error::from(e)
                .context("the archive is still in use, so it was left as it was"));
        }
        Move::Unknown(e) => return Err(anyhow::Error::from(e).context(LOST_SIGHT)),
    }
    Ok(stem.to_string())
}

/// Originals waiting in the holding area: (path, size in bytes).
pub fn holding(root: &Path) -> Vec<(PathBuf, u64)> {
    fn size(p: &Path) -> u64 {
        match std::fs::metadata(p) {
            Ok(m) if m.is_dir() => std::fs::read_dir(p)
                .map(|d| d.flatten().map(|e| size(&e.path())).sum())
                .unwrap_or(0),
            Ok(m) => m.len(),
            Err(_) => 0,
        }
    }
    let mut held: Vec<(PathBuf, u64)> = std::fs::read_dir(root.join(HOLDING_DIR))
        .into_iter()
        .flat_map(|d| d.flatten())
        .filter(|e| !e.file_name().to_string_lossy().ends_with(NOTE_EXT))
        .map(|e| (e.path(), size(&e.path())))
        .collect();
    held.sort();
    held
}

/// A cheap summary of a copy (sizes, file count, newest modified time), taken
/// when it was checked and compared again just before its original is deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp(u64, u64, Option<SystemTime>);

fn stamp(p: &Path) -> Result<Stamp> {
    let md = std::fs::metadata(p)?;
    if !md.is_dir() {
        return Ok(Stamp(md.len(), 1, md.modified().ok()));
    }
    let (mut bytes, mut count, mut newest) = (0, 0, None);
    for e in std::fs::read_dir(p)? {
        let md = e?.metadata()?;
        bytes += md.len();
        count += 1;
        newest = newest.max(md.modified().ok());
    }
    Ok(Stamp(bytes, count, newest))
}

#[derive(Clone, Debug)]
pub enum Verdict {
    /// Every file of the original is in the copy, byte for byte.
    Ready(Stamp),
    /// Not to be deleted, and why.
    Kept(String),
}

/// One held original after checking it against the copy that replaced it.
#[derive(Clone, Debug)]
pub struct HeldCheck {
    pub root: PathBuf,
    pub held: PathBuf,
    pub size: u64,
    /// Root-relative path of the copy, when the holding area recorded one.
    pub copy: Option<String>,
    pub verdict: Verdict,
}

fn hash_file(p: &Path) -> Result<blake3::Hash> {
    let mut h = blake3::Hasher::new();
    std::io::copy(&mut std::fs::File::open(p)?, &mut h)?;
    Ok(h.finalize())
}

/// Checksums of a flat folder's files, by name.
fn folder_hashes(dir: &Path) -> Result<HashMap<String, blake3::Hash>> {
    let mut out = HashMap::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type()?.is_dir() {
            bail!("{name} is a sub-folder");
        }
        let hash = hash_file(&e.path()).with_context(|| format!("reading {name}"))?;
        out.insert(name, hash);
    }
    Ok(out)
}

/// Checksums of an archive's files, by file name (folders inside flattened, as unpacking does).
fn archive_hashes(file: &Path) -> Result<HashMap<String, blake3::Hash>> {
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(file)?))?;
    let mut out = HashMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.replace('\\', "/");
        let base = name.rsplit('/').next().unwrap_or(&name).to_string();
        if base.is_empty() || base == ".." {
            continue;
        }
        let mut h = blake3::Hasher::new();
        std::io::copy(&mut entry, &mut h).with_context(|| format!("reading {base}"))?;
        if out.insert(base.clone(), h.finalize()).is_some() {
            bail!("two entries are both named {base}");
        }
    }
    Ok(out)
}

fn check_one(root: &Path, held: &Path) -> (Option<String>, Verdict) {
    let kept = |why: String| Verdict::Kept(why);
    let Ok(rel) = std::fs::read_to_string(note_for(held)) else {
        return (None, kept("there is no record of what replaced it".into()));
    };
    let rel = rel.trim().to_string();
    if rel.is_empty()
        || rel
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return (Some(rel), kept("its record is damaged".into()));
    }
    let copy = abs_path(root, &rel);
    let verdict = (|| -> Result<Verdict> {
        let original_is_folder = held.is_dir();
        if !copy.exists() {
            return Ok(kept(format!("{rel} is gone")));
        }
        if copy.is_dir() == original_is_folder {
            return Ok(kept(format!(
                "{rel} is not the {} it should be",
                if original_is_folder {
                    "archive"
                } else {
                    "folder"
                }
            )));
        }
        let before = stamp(&copy)?;
        let (original, replacement) = if original_is_folder {
            (
                folder_hashes(held).context("reading the original")?,
                archive_hashes(&copy).with_context(|| format!("reading {rel}"))?,
            )
        } else {
            (
                archive_hashes(held).context("reading the original")?,
                folder_hashes(&copy).with_context(|| format!("reading {rel}"))?,
            )
        };
        let mut names: Vec<&String> = original.keys().collect();
        names.sort();
        for name in names {
            match replacement.get(name) {
                None => return Ok(kept(format!("{name} is missing from {rel}"))),
                Some(h) if *h != original[name] => {
                    return Ok(kept(format!("{name} differs in {rel}")))
                }
                Some(_) => {}
            }
        }
        if stamp(&copy)? != before {
            return Ok(kept(format!("{rel} changed while it was being checked")));
        }
        Ok(Verdict::Ready(before))
    })()
    .unwrap_or_else(|e| kept(format!("{e:#}")));
    (Some(rel), verdict)
}

/// Check every held original under `root` against its copy. Reads both in full.
pub fn check_holding(root: &Path) -> Vec<HeldCheck> {
    check_held(root, holding(root), &AtomicBool::new(false), &|_| {})
}

/// The same for these of its originals ([`holding`]), saying which is next; stopped, those
/// checked so far.
pub fn check_held(
    root: &Path,
    held: Vec<(PathBuf, u64)>,
    stop: &AtomicBool,
    say: &dyn Fn(usize),
) -> Vec<HeldCheck> {
    let mut out = Vec::with_capacity(held.len());
    for (i, (held, size)) in held.into_iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        say(i);
        let (copy, verdict) = check_one(root, &held);
        out.push(HeldCheck {
            root: root.to_path_buf(),
            held,
            size,
            copy,
            verdict,
        });
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct EmptyReport {
    pub deleted: usize,
    pub freed: u64,
    /// Originals left in place: (name, why).
    pub kept: Vec<(String, String)>,
}

/// Permanently delete the originals `checks` found ready. Each copy must look
/// exactly as it did when checked; anything else is kept. Only on explicit user confirmation.
pub fn empty_checked(checks: &[HeldCheck]) -> EmptyReport {
    let mut report = EmptyReport::default();
    for c in checks {
        let name = c
            .held
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut keep = |why: String| report.kept.push((name.clone(), why));
        let Verdict::Ready(was) = &c.verdict else {
            if let Verdict::Kept(why) = &c.verdict {
                keep(why.clone());
            }
            continue;
        };
        // Never anything outside the holding area.
        if c.held.parent() != Some(c.root.join(HOLDING_DIR).as_path()) {
            keep("it is not in the holding area".into());
            continue;
        }
        let Some(rel) = &c.copy else { continue };
        match stamp(&abs_path(&c.root, rel)) {
            Ok(now) if now == *was => {}
            _ => {
                keep(format!("{rel} changed after it was checked"));
                continue;
            }
        }
        let removed = if c.held.is_dir() {
            std::fs::remove_dir_all(&c.held)
        } else {
            std::fs::remove_file(&c.held)
        };
        match removed {
            Ok(()) => {
                let _ = std::fs::remove_file(note_for(&c.held));
                report.deleted += 1;
                report.freed += c.size;
            }
            Err(e) => {
                // Partly deleted is still checked again next time, against the same copy.
                report
                    .kept
                    .push((name, format!("could not be deleted: {e}")));
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A share that did the rename but lost the connection before answering: seen as done.
    #[test]
    fn a_move_that_failed_is_looked_into() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::write(&b, "moved already").unwrap();
        assert!(matches!(move_to(tmp.path(), &a, &b, None), Move::Done));
        std::fs::remove_file(&b).unwrap();
        assert!(matches!(
            move_to(tmp.path(), &a, &b, None),
            Move::Unknown(_)
        ));
        // Still there, and the place it should go to is not.
        std::fs::write(&a, "here").unwrap();
        let nowhere = tmp.path().join("none").join("b");
        assert!(matches!(
            move_to(tmp.path(), &a, &nowhere, None),
            Move::Stayed(_)
        ));
    }
}
