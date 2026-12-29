//! The Problems list (wrong extensions, damaged and unreadable files) and
//! the opt-in tools that fix them. Nothing here runs unless the user asks.

use crate::formats;
use crate::scan::{abs_path, KIND_FOLDER};
use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{params, Connection};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Problem {
    pub gallery_id: i64,
    pub page: i64,
    /// `wrong_extension` (detail = the correct extension), `name_taken` (its right name is
    /// another file's already: detail = that name), `damaged`, or `unreadable`.
    pub kind: String,
    pub detail: String,
    pub title: String,
    pub filename: String,
    pub root_id: i64,
    pub gallery_path: String,
    pub gallery_kind: i64,
}

pub fn record(
    conn: &Connection,
    gallery_id: i64,
    page: i64,
    kind: &str,
    detail: &str,
) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO problems(gallery_id, page, kind, detail) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(gallery_id, page, kind) DO UPDATE SET detail=excluded.detail",
    )?
    .execute(params![gallery_id, page, kind, detail])?;
    Ok(())
}

pub fn clear(conn: &Connection, gallery_id: i64, page: i64, kind: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM problems WHERE gallery_id=?1 AND page=?2 AND kind=?3",
        params![gallery_id, page, kind],
    )?;
    Ok(())
}

/// Whether this problem is listed.
pub fn listed(conn: &Connection, gallery_id: i64, page: i64, kind: &str) -> bool {
    conn.prepare_cached("SELECT 1 FROM problems WHERE gallery_id=?1 AND page=?2 AND kind=?3")
        .and_then(|mut s| s.exists(params![gallery_id, page, kind]))
        .unwrap_or(false)
}

pub fn list(conn: &Connection) -> Result<Vec<Problem>> {
    let mut st = conn.prepare(
        "SELECT p.gallery_id, p.page, p.kind, p.detail, g.display_title, pg.filename, g.root_id, g.path, g.kind
         FROM problems p JOIN galleries g ON g.id=p.gallery_id
         JOIN pages pg ON pg.gallery_id=p.gallery_id AND pg.idx=p.page
         WHERE g.missing=0 ORDER BY p.kind, g.display_title COLLATE NOCASE, p.page",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Problem {
            gallery_id: r.get(0)?,
            page: r.get(1)?,
            kind: r.get(2)?,
            detail: r.get(3)?,
            title: r.get(4)?,
            filename: r.get(5)?,
            root_id: r.get(6)?,
            gallery_path: r.get(7)?,
            gallery_kind: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn file_of(p: &Problem, root: &Path) -> Result<PathBuf> {
    if p.gallery_kind != KIND_FOLDER {
        bail!("files inside an archive cannot be changed; unpack the gallery first");
    }
    Ok(abs_path(root, &p.gallery_path).join(&p.filename))
}

/// Rename a file to the extension its content calls for. The gallery's next
/// scan picks up the new name; its tags and progress stay (same folder).
pub fn fix_extension(conn: &Connection, p: &Problem, root: &Path) -> Result<()> {
    if p.gallery_kind != KIND_FOLDER {
        let (_, skipped) = fix_archive_extensions(conn, std::slice::from_ref(p), root)?;
        return match skipped.first() {
            Some(why) => bail!("{why}"),
            None => Ok(()),
        };
    }
    let old = file_of(p, root)?;
    let new_name = renamed(&p.filename, &p.detail);
    let new = old.with_file_name(&new_name);
    if new.exists() {
        // Two files for one page, most likely: left for the user to decide (the wrongly
        // named one can be deleted from the Problems list).
        taken(conn, p, &new_name)?;
        bail!("{} already exists", new.display());
    }
    std::fs::rename(&old, &new).with_context(|| format!("renaming {}", old.display()))?;
    conn.execute(
        "UPDATE pages SET filename=?3 WHERE gallery_id=?1 AND idx=?2",
        params![p.gallery_id, p.page, new_name],
    )?;
    clear(conn, p.gallery_id, p.page, "wrong_extension")
}

/// Remove the wrongly named copy of a page whose right name another file has (a
/// `name_taken` problem), as the delete queue removes files (`mode`). The index catches up
/// at the next scan.
pub fn remove_copy(
    conn: &Connection,
    p: &Problem,
    root: &Path,
    mode: crate::trash::DeleteMode,
) -> Result<()> {
    if p.kind != "name_taken" {
        bail!("only a copy whose right name is taken is removed this way");
    }
    let path = file_of(p, root)?;
    crate::trash::remove_file(root, &path, mode, p.gallery_id)?;
    clear(conn, p.gallery_id, p.page, "name_taken")
}

/// The wrong extension can't be put right: `name` is taken. Listed as that instead.
fn taken(conn: &Connection, p: &Problem, name: &str) -> Result<()> {
    clear(conn, p.gallery_id, p.page, "wrong_extension")?;
    record(conn, p.gallery_id, p.page, "name_taken", name)
}

/// `name` with its extension swapped for `ext` (kept folders inside an archive included).
fn renamed(name: &str, ext: &str) -> String {
    let base_at = name.rfind('/').map_or(0, |i| i + 1);
    let stem = match name[base_at..].rfind('.') {
        Some(dot) => &name[..base_at + dot],
        None => name,
    };
    format!("{stem}.{ext}")
}

/// Rename entries of an archive (by their place in it). It is written again beside itself with
/// the entries copied as they are (nothing recompressed), read back in full, and only then put
/// in the original's place, keeping its date.
pub(crate) fn rename_entries(
    archive: &Path,
    renames: &std::collections::HashMap<usize, String>,
) -> Result<()> {
    let modified = std::fs::metadata(archive)
        .and_then(|m| m.modified())
        .with_context(|| format!("reading {}", archive.display()))?;
    let tmp = crate::platform::temp_beside(archive);
    let mut src = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(archive)?))?;
    let count = src.len();
    let write = |src: &mut zip::ZipArchive<std::io::BufReader<std::fs::File>>| -> Result<()> {
        let mut out = zip::ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&tmp)?));
        out.set_raw_comment(src.comment().to_vec().into_boxed_slice())?;
        for i in 0..src.len() {
            let entry = src.by_index_raw(i)?;
            match renames.get(&i) {
                Some(new) => out.raw_copy_file_rename(entry, new.as_str())?,
                None => out.raw_copy_file(entry)?,
            }
        }
        std::io::Write::flush(&mut out.finish()?)?;
        Ok(())
    };
    if let Err(e) = write(&mut src) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.context(format!(
            "rewriting {} failed; it was left as it was",
            archive.display()
        )));
    }
    drop(src);
    // Every entry read back in full (each one's checksum is checked on the way), under the right name.
    let verify = || -> Result<()> {
        let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(&tmp)?))?;
        if zip.len() != count {
            bail!(
                "the new archive has {} entries instead of {count}",
                zip.len()
            );
        }
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            if let Some(new) = renames.get(&i) {
                if entry.name()?.replace('\\', "/") != *new {
                    bail!("{new} was not renamed");
                }
            }
            std::io::copy(&mut entry, &mut std::io::sink())?;
        }
        Ok(())
    };
    let keep_date = || -> std::io::Result<()> {
        std::fs::File::options()
            .write(true)
            .open(&tmp)?
            .set_modified(modified)
    };
    // On the disk before it takes the place of the only copy.
    let ready = verify()
        .and_then(|()| keep_date().map_err(Into::into))
        .and_then(|()| Ok(crate::platform::sync_file(&tmp)?));
    if let Err(e) = ready {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.context(format!(
            "checking the rewritten {} failed; it was left as it was",
            archive.display()
        )));
    }
    std::fs::rename(&tmp, archive).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        anyhow::Error::from(e).context(format!(
            "{} is in use, so it was left as it was",
            archive.display()
        ))
    })
}

/// Give pages inside one .zip/.cbz gallery their real extensions (`rename_entries`). Returns
/// how many were renamed and why any were left (a name already taken, an entry not found).
pub fn fix_archive_extensions(
    conn: &Connection,
    probs: &[Problem],
    root: &Path,
) -> Result<(usize, Vec<String>)> {
    let first = probs.first().ok_or_else(|| anyhow!("nothing to fix"))?;
    if first.gallery_kind == KIND_FOLDER
        || probs
            .iter()
            .any(|p| p.gallery_id != first.gallery_id || p.kind != "wrong_extension")
    {
        bail!("only wrong extensions in one archive can be fixed together");
    }
    let archive = abs_path(root, &first.gallery_path);
    let mut skipped = Vec::new();
    let mut renames: std::collections::HashMap<usize, (String, &Problem)> =
        std::collections::HashMap::new();
    {
        let src = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(&archive)?))?;
        let names: Vec<String> = (0..src.len())
            .map(|i| {
                src.name_for_index(i)
                    .and_then(|n| n.ok())
                    .unwrap_or_default()
                    .replace('\\', "/")
            })
            .collect();
        let mut taken: std::collections::HashSet<String> =
            names.iter().map(|n| n.to_lowercase()).collect();
        for p in probs {
            let Some(i) = names.iter().position(|n| *n == p.filename) else {
                skipped.push(format!(
                    "{} is no longer in {}",
                    p.filename,
                    archive.display()
                ));
                continue;
            };
            let new = renamed(&p.filename, &p.detail);
            if !taken.insert(new.to_lowercase()) {
                self::taken(conn, p, &new)?;
                skipped.push(format!("{new} already exists in {}", archive.display()));
                continue;
            }
            renames.insert(i, (new, p));
        }
        if renames.is_empty() {
            bail!("{}", skipped.join("; "));
        }
    }
    let new: std::collections::HashMap<usize, String> =
        renames.iter().map(|(i, (n, _))| (*i, n.clone())).collect();
    rename_entries(&archive, &new)?;
    for (new, p) in renames.values() {
        conn.execute(
            "UPDATE pages SET filename=?3 WHERE gallery_id=?1 AND idx=?2",
            params![p.gallery_id, p.page, new],
        )?;
        clear(conn, p.gallery_id, p.page, "wrong_extension")?;
    }
    // The archive's new size and the gallery's identity (which goes by page names), as a
    // scan would find them; its date is unchanged, so a scan might not look again.
    let size = std::fs::metadata(&archive)
        .map(|m| m.len() as i64)
        .unwrap_or(0);
    let pages: Vec<(String, i64)> = {
        let mut st = conn.prepare("SELECT filename, size_bytes FROM pages WHERE gallery_id=?1")?;
        let rows = st.query_map([first.gallery_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let fp = crate::fingerprint::fingerprint(pages.iter().map(|(n, s)| (n.as_str(), *s)));
    conn.execute(
        "UPDATE galleries SET size_bytes=?2, fingerprint=?3 WHERE id=?1",
        params![first.gallery_id, size, fp],
    )?;
    Ok((renames.len(), skipped))
}

/// Re-save the recoverable part of a damaged image as a clean file. The
/// original stays beside it with a `.bak` suffix.
pub fn repair(conn: &Connection, p: &Problem, root: &Path) -> Result<()> {
    let path = file_of(p, root)?;
    let bytes = std::fs::read(&path)?;
    let decoded = formats::decode(&bytes)?;
    let img = decoded.img;
    let mut clean = Vec::new();
    if decoded.format == formats::Format::Png {
        image::write_buffer_with_format(
            &mut std::io::Cursor::new(&mut clean),
            &img.data,
            img.w,
            img.h,
            image::ExtendedColorType::Rgba8,
            image::ImageFormat::Png,
        )?;
    } else {
        let rgb: Vec<u8> = img
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|px| [px[0], px[1], px[2]])
            .collect();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut clean, 92).encode(
            &rgb,
            img.w,
            img.h,
            image::ExtendedColorType::Rgb8,
        )?;
    }
    // The page is there under its own name at every moment: the backup is written first, then
    // the clean file takes the original's place in one step.
    let backup = PathBuf::from(format!("{}.bak", path.display()));
    let tmp = crate::platform::temp_beside(&path);
    let put = |to: &Path, bytes: &[u8]| -> std::io::Result<()> {
        std::fs::write(&tmp, bytes)
            .and_then(|()| crate::platform::sync_file(&tmp))
            .and_then(|()| std::fs::rename(&tmp, to))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
    };
    // One with the same content is from a repair that was cut short here.
    let mut made = false;
    if !backup.exists() {
        put(&backup, &bytes)?;
        // Dated as the original was.
        let dated = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .and_then(|t| {
                std::fs::File::options()
                    .write(true)
                    .open(&backup)?
                    .set_modified(t)
            });
        let _ = dated;
        made = true;
    } else if std::fs::read(&backup)? != bytes {
        bail!("{} already exists", backup.display());
    }
    if let Err(e) = put(&path, &clean) {
        if made {
            let _ = std::fs::remove_file(&backup);
        }
        return Err(e.into());
    }
    clear(conn, p.gallery_id, p.page, "damaged")
}

/// Opt-in check of every page in folder galleries: reads each file's first
/// bytes and records extension mismatches. `only` limits it to those galleries.
/// Returns (files checked, mismatches).
pub fn verify_extensions(
    conn: &Connection,
    roots: &[(i64, PathBuf)],
    only: Option<&[i64]>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(usize, usize)> {
    let only: Option<std::collections::HashSet<i64>> =
        only.map(|ids| ids.iter().copied().collect());
    type Row = (i64, i64, String, i64, String, i64);
    let rows: Vec<Row> = {
        // In gallery order, so each archive is opened once for all its pages.
        let mut st = conn.prepare(
            "SELECT g.id, p.idx, p.filename, g.root_id, g.path, g.kind FROM pages p JOIN galleries g ON g.id=p.gallery_id
             WHERE g.missing=0 ORDER BY g.id, p.idx",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|r| only.as_ref().is_none_or(|o| o.contains(&r.0)))
        .collect();
    let total = rows.len();
    let (mut checked, mut found) = (0, 0);
    // The archive being read: its gallery, and its entries by name (None: it couldn't be opened).
    type Open = (
        zip::ZipArchive<std::io::BufReader<std::fs::File>>,
        std::collections::HashMap<String, usize>,
    );
    let mut open: Option<(i64, Option<Open>)> = None;
    for (n, (gid, idx, name, root_id, path, kind)) in rows.into_iter().enumerate() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        if n % 250 == 0 {
            crate::log::progress(format!(
                "Checking file extensions: {n} of {total} files, {found} wrong so far"
            ));
        }
        let Some((_, root)) = roots.iter().find(|r| r.0 == root_id) else {
            continue;
        };
        let mut head = [0u8; 32];
        let n = if kind == KIND_FOLDER {
            let file = abs_path(root, &path).join(&name);
            let _permit = crate::io::SHARE_IO.acquire();
            match std::fs::File::open(&file).and_then(|mut f| f.read(&mut head)) {
                Ok(n) => n,
                Err(_) => continue,
            }
        } else {
            if open.as_ref().is_none_or(|o| o.0 != gid) {
                let _permit = crate::io::SHARE_IO.acquire();
                let zip = std::fs::File::open(abs_path(root, &path))
                    .ok()
                    .and_then(|f| zip::ZipArchive::new(std::io::BufReader::new(f)).ok());
                let zip = zip.map(|z| {
                    let names = (0..z.len())
                        .filter_map(|i| Some((z.name_for_index(i)?.ok()?.replace('\\', "/"), i)))
                        .collect();
                    (z, names)
                });
                open = Some((gid, zip));
            }
            let Some((_, Some((zip, names)))) = open.as_mut() else {
                continue;
            };
            let Some(&i) = names.get(&name) else { continue };
            let _permit = crate::io::SHARE_IO.acquire();
            match zip
                .by_index(i)
                .map_err(std::io::Error::other)
                .and_then(|mut e| e.read(&mut head))
            {
                Ok(n) => n,
                Err(_) => continue,
            }
        };
        checked += 1;
        if let Some(format) = formats::sniff(&head[..n]) {
            if formats::wrong_extension(&name, format) {
                record(conn, gid, idx, "wrong_extension", format.extensions()[0])?;
                found += 1;
            }
        }
    }
    Ok((checked, found))
}

/// Look up one problem (after the list was shown, before acting on it).
pub fn get(conn: &Connection, gallery_id: i64, page: i64, kind: &str) -> Result<Problem> {
    list(conn)?
        .into_iter()
        .find(|p| p.gallery_id == gallery_id && p.page == page && p.kind == kind)
        .ok_or_else(|| anyhow!("that problem is no longer listed"))
}
