//! Moving finished galleries out of an inbox folder into a library folder.
//!
//! This is the one place the app moves a gallery on disk by itself, and only
//! when the user has switched it on. It is a rename on the same volume, never a
//! copy: if the rename cannot be done, the gallery stays where it is.

use crate::db::{self, RootRole};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection};
use std::path::PathBuf;

/// Galleries in inbox folders that have been read to the end.
pub fn finished_in_inbox(conn: &Connection) -> Result<Vec<i64>> {
    let mut st = conn.prepare(
        "SELECT g.id FROM galleries g JOIN roots r ON r.id=g.root_id
         WHERE r.role='inbox' AND g.finished=1 AND g.missing=0 ORDER BY g.id",
    )?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Move one gallery from its inbox folder to the top of library folder `dest_root`.
/// Returns where it went. Its rating, tags and history stay with it.
pub fn move_to_library(conn: &Connection, gallery_id: i64, dest_root: i64) -> Result<PathBuf> {
    move_out_of_inbox(conn, gallery_id, dest_root).map(|m| m.to)
}

/// What moving a gallery out of the inbox did.
#[derive(Debug)]
pub struct Moved {
    pub to: PathBuf,
    /// An older version of the same gallery had its name in the library: (its id, the name
    /// it had there, whether it was put in the delete queue now). It was renamed aside and queued.
    pub set_aside: Option<(i64, String, bool)>,
}

/// The library copy under the same name, when it is known to be an older version of this
/// gallery: both linked into the same chain of versions on the site, it to an older one.
fn older_version_at(
    conn: &Connection,
    gallery_id: i64,
    dest_root: i64,
    name: &str,
) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT g.id FROM galleries g
               JOIN gallery_chain old ON old.gallery_id=g.id
               JOIN gallery_chain new ON new.gallery_id=?1
              WHERE g.root_id=?2 AND g.path=?3 AND g.missing=0 AND g.id<>?1
                AND old.first_gid=new.first_gid AND old.gid < new.gid",
            params![gallery_id, dest_root, name],
            |r| r.get(0),
        )
        .ok())
}

/// A free name in `dir` for an older version set aside: "Name (older version).zip", then
/// "(older version 2)" and so on.
fn aside_name(
    conn: &Connection,
    dir: &std::path::Path,
    dest_root: i64,
    name: &str,
    is_file: bool,
) -> String {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if is_file && !s.is_empty() && e.len() <= 5 => {
            (s.to_string(), format!(".{e}"))
        }
        _ => (name.to_string(), String::new()),
    };
    (1..)
        .map(|n| if n == 1 { format!("{stem} (older version){ext}") } else { format!("{stem} (older version {n}){ext}") })
        .find(|c| {
            !dir.join(c).exists()
                && !conn.query_row("SELECT EXISTS(SELECT 1 FROM galleries WHERE root_id=?1 AND path=?2 AND missing=0)", params![dest_root, c], |r| r.get::<_, bool>(0)).unwrap_or(true)
        })
        .unwrap_or_else(|| format!("{stem} (older version){ext}"))
}

/// The move itself. When the name is taken in the library by a known older version of the
/// same gallery, that copy is renamed aside and queued for deletion first; any other copy
/// under the name stops the move.
pub fn move_out_of_inbox(conn: &Connection, gallery_id: i64, dest_root: i64) -> Result<Moved> {
    let roots = db::list_roots(conn)?;
    let (root_id, rel): (i64, String) = conn.query_row(
        "SELECT root_id, path FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let from_root = roots
        .iter()
        .find(|r| r.id == root_id)
        .context("the gallery's folder is not known")?;
    let to_root = roots
        .iter()
        .find(|r| r.id == dest_root)
        .context("the library folder to move to is not known")?;
    if from_root.role != RootRole::Inbox {
        bail!("the gallery is not in an inbox folder");
    }
    if to_root.role != RootRole::Library {
        bail!("{} is not a library folder", to_root.name);
    }
    let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
    let src = crate::scan::abs_path(std::path::Path::new(&from_root.path), &rel);
    let dst = std::path::Path::new(&to_root.path).join(&name);
    if !src.exists() {
        bail!("{} cannot be reached", src.display());
    }
    let mut set_aside = None;
    let taken: i64 = conn.query_row(
        "SELECT COUNT(*) FROM galleries WHERE root_id=?1 AND path=?2 AND missing=0",
        params![dest_root, name],
        |r| r.get(0),
    )?;
    if taken > 0 || dst.exists() {
        // Only a copy known to be an older version gives way; a name alone proves nothing.
        let Some(old) = older_version_at(conn, gallery_id, dest_root, &name)? else {
            bail!("{} already exists", dst.display());
        };
        let dir = std::path::Path::new(&to_root.path);
        let aside = aside_name(conn, dir, dest_root, &name, dst.is_file());
        crate::platform::rename_with_retry(&dst, &dir.join(&aside))
            .with_context(|| format!("setting aside the older version {}", dst.display()))?;
        conn.execute(
            "DELETE FROM galleries WHERE root_id=?1 AND path=?2 AND missing=1",
            params![dest_root, aside],
        )?;
        conn.execute(
            "UPDATE galleries SET path=?2 WHERE id=?1",
            params![old, aside],
        )?;
        let was_queued: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1)",
            [old],
            |r| r.get(0),
        )?;
        crate::trash::queue_because(conn, old, crate::trash::reason::SET_ASIDE)?;
        set_aside = Some((old, name.clone(), aside, was_queued));
    }
    // A page may still be open for a moment after the reader lets go of it.
    if let Err(e) = crate::platform::rename_with_retry(&src, &dst) {
        // The older version goes back where it was.
        if let Some((old, name, aside, was_queued)) = &set_aside {
            let dir = std::path::Path::new(&to_root.path);
            if crate::platform::rename_with_retry(&dir.join(aside), &dst).is_ok() {
                conn.execute(
                    "UPDATE galleries SET path=?2 WHERE id=?1",
                    params![old, name],
                )?;
            }
            if !was_queued {
                crate::trash::unqueue(conn, *old)?;
            }
        }
        return Err(e).with_context(|| format!("moving {} to {}", src.display(), dst.display()));
    }
    let set_aside = set_aside.map(|(old, name, _, was_queued)| (old, name, !was_queued));
    // A leftover record of something that used to be at the destination would block the update.
    conn.execute(
        "DELETE FROM galleries WHERE root_id=?1 AND path=?2 AND missing=1",
        params![dest_root, name],
    )?;
    conn.execute(
        "UPDATE galleries SET root_id=?2, path=?3 WHERE id=?1",
        params![gallery_id, dest_root, name],
    )?;
    Ok(Moved { to: dst, set_aside })
}

/// Move a gallery to `dest_rel` under root `dest_root` (any folder PandEH knows): how a
/// move from the inbox is undone. Its rating, tags and history stay with it.
pub fn move_gallery(
    conn: &Connection,
    gallery_id: i64,
    dest_root: i64,
    dest_rel: &str,
) -> Result<PathBuf> {
    let roots = db::list_roots(conn)?;
    let (root_id, rel): (i64, String) = conn.query_row(
        "SELECT root_id, path FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let from_root = roots
        .iter()
        .find(|r| r.id == root_id)
        .context("the gallery's folder is not known")?;
    let to_root = roots
        .iter()
        .find(|r| r.id == dest_root)
        .context("the folder to move to is not known")?;
    let src = crate::scan::abs_path(std::path::Path::new(&from_root.path), &rel);
    let dst = crate::scan::abs_path(std::path::Path::new(&to_root.path), dest_rel);
    if !src.exists() {
        bail!("{} cannot be reached", src.display());
    }
    let taken: i64 = conn.query_row(
        "SELECT COUNT(*) FROM galleries WHERE root_id=?1 AND path=?2 AND missing=0 AND id<>?3",
        params![dest_root, dest_rel, gallery_id],
        |r| r.get(0),
    )?;
    if taken > 0 || dst.exists() {
        bail!("{} already exists", dst.display());
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::platform::rename_with_retry(&src, &dst)
        .with_context(|| format!("moving {} to {}", src.display(), dst.display()))?;
    conn.execute(
        "DELETE FROM galleries WHERE root_id=?1 AND path=?2 AND missing=1",
        params![dest_root, dest_rel],
    )?;
    conn.execute(
        "UPDATE galleries SET root_id=?2, path=?3 WHERE id=?1",
        params![gallery_id, dest_root, dest_rel],
    )?;
    Ok(dst)
}
