//! Delete from the app: a mark-for-deletion queue that is reviewed first.
//!
//! Local drives use the Recycle Bin. On a network share the default is a
//! permanent delete (as in Windows); the optional alternative moves the
//! gallery into a hidden trash folder on the share, purged after 30 days.

use crate::scan::abs_path;
use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

pub const TRASH_DIR: &str = ".pandeh-trash";
pub const TRASH_DAYS: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteMode {
    RecycleBin,
    Permanent,
    TrashFolder,
}

/// How a gallery under `root` gets deleted.
pub fn mode_for(root: &Path, share_trash_folder: bool) -> DeleteMode {
    // On non-Windows systems `is_network_path` is always true; the Recycle Bin is used there.
    if cfg!(windows) && crate::platform::is_network_path(root) {
        if share_trash_folder {
            DeleteMode::TrashFolder
        } else {
            DeleteMode::Permanent
        }
    } else {
        DeleteMode::RecycleBin
    }
}

/// Why a gallery was put in the delete queue, shown in the queue's list.
pub mod reason {
    pub const BY_YOU: &str = "Marked by you";
    pub const DUPLICATE: &str = "Duplicate: another copy kept (Dupe Checker)";
    pub const NEWER_VERSION: &str = "Replaced by a newer version";
    pub const OLDER_KEPT: &str = "An older version kept instead (Dupe Checker)";
    pub const NEWER_DOWNLOAD: &str = "Replaced by a newer version downloaded";
    pub const SET_ASIDE: &str = "Older version set aside by one from the inbox";
}

/// Put a gallery in the delete queue, marked by the user.
pub fn queue(conn: &Connection, gallery_id: i64) -> Result<()> {
    queue_because(conn, gallery_id, reason::BY_YOU)
}

/// Put a gallery in the delete queue for this reason (one there already keeps its own).
pub fn queue_because(conn: &Connection, gallery_id: i64, why: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO delete_queue(gallery_id, added_at, reason) VALUES (?1, ?2, ?3)",
        params![gallery_id, crate::now_ms(), why],
    )?;
    Ok(())
}

pub fn unqueue(conn: &Connection, gallery_id: i64) -> Result<()> {
    conn.execute("DELETE FROM delete_queue WHERE gallery_id=?1", [gallery_id])?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Queued {
    pub gallery_id: i64,
    pub title: String,
    pub root_id: i64,
    pub path: String,
    pub page_count: i64,
    pub size_bytes: i64,
    /// When it was put in the queue (ms), and why (empty: queued before reasons were kept).
    pub added_at: i64,
    pub reason: String,
}

pub fn queued(conn: &Connection) -> Result<Vec<Queued>> {
    let mut st = conn.prepare(
        "SELECT g.id, g.display_title, g.root_id, g.path, g.page_count, g.size_bytes, q.added_at, q.reason
         FROM delete_queue q JOIN galleries g ON g.id=q.gallery_id ORDER BY q.added_at, g.id",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Queued {
            gallery_id: r.get(0)?,
            title: r.get(1)?,
            root_id: r.get(2)?,
            path: r.get(3)?,
            page_count: r.get(4)?,
            size_bytes: r.get(5)?,
            added_at: r.get(6)?,
            reason: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Delete one gallery's files and forget it. Refuses anything that is not
/// strictly inside the root.
pub fn delete_gallery(
    conn: &Connection,
    gallery_id: i64,
    root: &Path,
    mode: DeleteMode,
) -> Result<()> {
    let _on = crate::log::on_gallery(gallery_id);
    let rel: String = conn.query_row(
        "SELECT path FROM galleries WHERE id=?1",
        [gallery_id],
        |r| r.get(0),
    )?;
    if rel.is_empty() || rel.split('/').any(|c| c == ".." || c.is_empty()) {
        return Err(anyhow!("refusing to delete the library folder itself"));
    }
    let target = abs_path(root, &rel);
    if target.exists() {
        match mode {
            DeleteMode::RecycleBin => trash::delete(&target)
                .with_context(|| format!("moving {} to the Recycle Bin", target.display()))?,
            DeleteMode::Permanent if target.is_dir() => {
                // Out of the library in one step, then its files one by one: cut short, no
                // half gallery is left. What remains goes at the next start (purge_trash:
                // the 0 in front is a date long past).
                let dir = root.join(TRASH_DIR);
                std::fs::create_dir_all(&dir)?;
                hide(&dir);
                let going = dir.join(format!("0-{gallery_id}-{}", unix_secs()));
                crate::platform::rename_with_retry(&target, &going)
                    .with_context(|| format!("deleting {} (is it open?)", target.display()))?;
                if let Err(e) = std::fs::remove_dir_all(&going) {
                    crate::log::warn(
                        "library",
                        format!("Some deleted files are still on the share; they go at the next start: {e}"),
                    );
                }
                // Only when nothing else is in it.
                let _ = std::fs::remove_dir(&dir);
            }
            DeleteMode::Permanent => std::fs::remove_file(&target)?,
            DeleteMode::TrashFolder => {
                let dir = root.join(TRASH_DIR);
                std::fs::create_dir_all(&dir)?;
                hide(&dir);
                let name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                std::fs::rename(&target, dir.join(format!("{}-{name}", unix_secs())))?;
            }
        }
    }
    let numbers = gallery_numbers(conn, gallery_id)?;
    let (root_id, name, kind): (i64, String, i64) = conn.query_row(
        "SELECT root_id, folder_name, kind FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    conn.execute("DELETE FROM galleries WHERE id=?1", [gallery_id])?;
    take_back_name(conn, root_id, &rel, &name, kind, &numbers);
    Ok(())
}

/// The site gallery numbers a gallery is linked to.
fn gallery_numbers(conn: &Connection, gallery_id: i64) -> Result<Vec<String>> {
    let urls: Vec<String> = conn
        .prepare("SELECT url FROM gallery_sources WHERE gallery_id=?1")?
        .query_map([gallery_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(urls
        .iter()
        .filter_map(|u| crate::chain::gallery_ids(u).map(|(n, _)| n.to_string()))
        .collect())
}

/// A copy saved beside the one just deleted as "<its name> (2)" because the name was taken
/// (a newer or fuller download of the same gallery, which replaced it) takes the plain name
/// back: one in the same folder, linked to the same site gallery.
fn take_back_name(
    conn: &Connection,
    root_id: i64,
    rel: &str,
    name: &str,
    kind: i64,
    numbers: &[String],
) {
    if numbers.is_empty() {
        return;
    }
    let stem = &name[..name.len() - crate::rename::extension(kind, name).len()];
    let parent = rel.rsplit_once('/').map_or("", |(p, _)| p);
    let Ok(mut st) = conn.prepare(
        "SELECT id, path, folder_name, kind FROM galleries WHERE root_id=?1 AND missing=0",
    ) else {
        return;
    };
    let Ok(rows) = st.query_map([root_id], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
        ))
    }) else {
        return;
    };
    let candidate = rows.flatten().find(|(id, path, other, other_kind)| {
        let other_stem = &other[..other.len() - crate::rename::extension(*other_kind, other).len()];
        let numbered = other_stem
            .strip_prefix(stem)
            .and_then(|rest| rest.strip_prefix(" ("))
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        numbered
            && path.rsplit_once('/').map_or("", |(p, _)| p) == parent
            && gallery_numbers(conn, *id)
                .is_ok_and(|theirs| theirs.iter().any(|n| numbers.contains(n)))
    });
    drop(st);
    if let Some((id, ..)) = candidate {
        if let Err(e) = crate::rename::rename_gallery(conn, id, stem) {
            crate::log::warn(
                "library",
                format!("Could not give the newer copy its name back ({stem}): {e:#}"),
            );
        }
    }
}

/// Remove one file inside a gallery under `root`, the way galleries are deleted
/// (`mode`). Refuses anything outside the root.
pub fn remove_file(root: &Path, path: &Path, mode: DeleteMode, gallery_id: i64) -> Result<()> {
    if !path.starts_with(root) || path == root || !path.is_file() {
        return Err(anyhow!("refusing to remove {}", path.display()));
    }
    match mode {
        DeleteMode::RecycleBin => trash::delete(path)
            .with_context(|| format!("moving {} to the Recycle Bin", path.display()))?,
        DeleteMode::Permanent => std::fs::remove_file(path)?,
        DeleteMode::TrashFolder => {
            let dir = root.join(TRASH_DIR);
            std::fs::create_dir_all(&dir)?;
            hide(&dir);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            std::fs::rename(
                path,
                dir.join(format!("{}-{gallery_id}-{name}", unix_secs())),
            )?;
        }
    }
    Ok(())
}

/// Mark the trash folder hidden on Windows (a leading dot is enough elsewhere): set
/// directly, once, with no program started (an `attrib` per file flashed a console
/// window each time and took the focus).
fn hide(dir: &Path) {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::{
            GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN,
            FILE_FLAGS_AND_ATTRIBUTES, INVALID_FILE_ATTRIBUTES,
        };
        let path = HSTRING::from(dir);
        // SAFETY: plain calls with a valid, NUL-terminated wide path.
        unsafe {
            let attrs = GetFileAttributesW(&path);
            if attrs != INVALID_FILE_ATTRIBUTES && attrs & FILE_ATTRIBUTE_HIDDEN.0 == 0 {
                let _ = SetFileAttributesW(
                    &path,
                    FILE_FLAGS_AND_ATTRIBUTES(attrs | FILE_ATTRIBUTE_HIDDEN.0),
                );
            }
        }
    }
    let _ = dir;
}

/// Remove trash-folder entries older than `TRASH_DAYS`. Returns how many were purged.
pub fn purge_trash(root: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(root.join(TRASH_DIR)) else {
        return 0;
    };
    let cutoff = unix_secs().saturating_sub(TRASH_DAYS * 86_400);
    let mut purged = 0;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(stamp) = name.split('-').next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        if stamp < cutoff {
            let path: PathBuf = e.path();
            let ok = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            purged += ok.is_ok() as usize;
        }
    }
    purged
}

/// Galleries that have waited in the delete queue longer than `days`: (gallery, its root).
pub fn overdue(conn: &Connection, days: u64, now_ms: i64) -> Result<Vec<(i64, i64)>> {
    let cutoff = now_ms - days as i64 * 86_400_000;
    let mut st = conn.prepare("SELECT g.id, g.root_id FROM delete_queue q JOIN galleries g ON g.id=q.gallery_id WHERE q.added_at < ?1 ORDER BY q.added_at")?;
    let rows = st.query_map([cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
