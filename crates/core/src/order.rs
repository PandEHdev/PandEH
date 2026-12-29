//! Pages in the gallery's order. An archive's pages are shown by name, and a gallery's file
//! names on the site often don't sort in its order: the site's own archives put the page
//! number in front then ("01_005.jpg", "02_001.jpg"), and so does an image by image download.
//! Up to 1.1.1 those didn't. Their files are in the right order inside the archive all the
//! same, so what each should be called can still be told (`number_pages`).

use crate::natsort::natural_cmp;
use crate::scan::{abs_path, KIND_ARCHIVE};
use crate::{internal, query};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What a gallery's pages (number, file name; in order) are called in its archive: the site's
/// names when they sort in page order, else each with its page number in front.
pub fn names(pages: &[(i64, String)]) -> Vec<String> {
    let in_order = pages.windows(2).all(|w| {
        let (a, b) = (&w[0].1, &w[1].1);
        natural_cmp(a, b).is_lt() && a.to_lowercase() != b.to_lowercase()
    });
    if in_order {
        return pages.iter().map(|p| p.1.clone()).collect();
    }
    let width = pages.last().map_or(1, |p| p.0.to_string().len());
    let numbered = |(n, name): &(i64, String)| format!("{n:0width$}_{name}");
    pages.iter().map(numbered).collect()
}

/// The names in an archive of nothing but pictures, in the order they were put in. None for
/// any other: it isn't as an image by image download was packed.
fn packed(archive: &Path) -> Result<Option<Vec<String>>> {
    let file = std::io::BufReader::new(std::fs::File::open(archive)?);
    let zip = zip::ZipArchive::new(file)?;
    let mut out = Vec::with_capacity(zip.len());
    for i in 0..zip.len() {
        let name = zip.name_for_index(i).context("an entry without a name")??;
        let picture = crate::scan::is_picture(&name);
        if !picture || name.contains(['/', '\\']) || name.starts_with('.') {
            return Ok(None);
        }
        out.push(name.into_owned());
    }
    Ok(Some(out))
}

/// What the pages should be called, where that isn't what they are called.
fn better(now: &[String]) -> Option<Vec<String>> {
    let pages: Vec<(i64, String)> = (1..).zip(now.iter().cloned()).collect();
    Some(names(&pages)).filter(|new| new != now)
}

/// The galleries whose pages are shown out of order, among those downloaded image by image,
/// and how many archives couldn't be read. Reads each one's list of files, as long as
/// `go_on` (done, of how many) says so.
pub fn out_of_order(
    conn: &Connection,
    roots: &HashMap<i64, PathBuf>,
    go_on: &dyn Fn(usize, usize) -> bool,
) -> Result<(Vec<i64>, usize)> {
    let mut ids: Vec<i64> = internal::marked(conn, internal::IMAGE_DOWNLOAD)?
        .into_iter()
        .collect();
    ids.sort();
    let (mut wrong, mut unread) = (Vec::new(), 0);
    for (n, id) in ids.iter().enumerate() {
        if !go_on(n, ids.len()) {
            break;
        }
        let Some(g) = query::gallery(conn, *id)?.filter(|g| g.kind == KIND_ARCHIVE) else {
            continue;
        };
        let here: bool =
            conn.query_row("SELECT missing=0 FROM galleries WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        let Some(root) = roots.get(&g.root_id).filter(|_| here) else {
            continue;
        };
        match packed(&abs_path(root, &g.path)) {
            Ok(Some(now)) if better(&now).is_some() => wrong.push(*id),
            Ok(_) => {}
            Err(e) => {
                unread += 1;
                crate::log::warn("tools", format!("Page order of {}: {e:#}", g.folder_name));
            }
        }
    }
    Ok((wrong, unread))
}

/// Put the page numbers in front of the file names in this gallery's archive. False: its
/// pages are in order already.
pub fn number_pages(conn: &Connection, id: i64, root: &Path) -> Result<bool> {
    change(conn, id, root, true, better)
}

/// `number_pages` taken back. False: they aren't numbered.
pub fn unnumber_pages(conn: &Connection, id: i64, root: &Path) -> Result<bool> {
    change(conn, id, root, false, |now| {
        let width = now.len().to_string().len();
        let old: Option<Vec<String>> = (1..)
            .zip(now)
            .map(|(n, name)| name.strip_prefix(&format!("{n:0width$}_")))
            .map(|old| old.map(str::to_string))
            .collect();
        // Only what `number_pages` made.
        old.filter(|old| better(old).as_deref() == Some(now))
    })
}

/// Rename a gallery's pages inside its archive (which keeps its date), and bring the library
/// up to date with it. `first_covers`: the first page becomes the cover, unless another was picked.
fn change(
    conn: &Connection,
    id: i64,
    root: &Path,
    first_covers: bool,
    to: impl Fn(&[String]) -> Option<Vec<String>>,
) -> Result<bool> {
    let Some(g) = query::gallery(conn, id)? else {
        bail!("it is no longer in the library");
    };
    if g.kind != KIND_ARCHIVE {
        return Ok(false);
    }
    let archive = abs_path(root, &g.path);
    let Some(now) = packed(&archive)? else {
        return Ok(false);
    };
    let Some(new) = to(&now) else {
        return Ok(false);
    };
    let (cover, last, read_at): (i64, i64, Option<i64>) = conn.query_row(
        "SELECT cover_page, last_page, last_read_at FROM galleries WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let made = std::fs::metadata(&archive)?.modified()?;
    let renames: HashMap<usize, String> = new.iter().cloned().enumerate().collect();
    crate::problems::rename_entries(&archive, &renames)?;

    // Where each page shown before is shown now.
    let shown = |names: &[String]| -> Vec<usize> {
        let mut at: Vec<usize> = (0..names.len()).collect();
        at.sort_by(|a, b| natural_cmp(&names[*a], &names[*b]));
        at
    };
    let (before, after) = (shown(&now), shown(&new));
    let moved = |page: i64| -> i64 {
        let entry = usize::try_from(page).ok().and_then(|p| before.get(p));
        entry
            .and_then(|e| after.iter().position(|a| a == e))
            .map_or(page, |p| p as i64)
    };
    let problems: Vec<(i64, String, String)> = {
        let mut st = conn.prepare("SELECT page, kind, detail FROM problems WHERE gallery_id=?1")?;
        let rows = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    crate::scan::repacked(conn, id, root, &g.path)?;
    let tx = conn.unchecked_transaction()?;
    let cover = if first_covers && cover == 0 {
        0
    } else {
        moved(cover)
    };
    // The place in it: where the reading stopped, if it was read since it was downloaded. One
    // that came from the older copy is a place in the right order; one read to the end stays so.
    let made_ms = made
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let ended = last + 1 >= now.len() as i64;
    let last = if !ended && read_at.is_some_and(|at| at > made_ms) {
        moved(last)
    } else {
        last
    };
    tx.execute(
        "UPDATE galleries SET cover_page=MIN(?2, page_count - 1), last_page=MIN(?3, page_count - 1) WHERE id=?1",
        params![id, cover, last],
    )?;
    tx.execute("DELETE FROM page_hashes WHERE gallery_id=?1", [id])?;
    tx.execute("DELETE FROM problems WHERE gallery_id=?1", [id])?;
    for (page, kind, detail) in problems {
        tx.execute(
            "INSERT OR REPLACE INTO problems(gallery_id, page, kind, detail) VALUES (?1, ?2, ?3, ?4)",
            params![id, moved(page), kind, detail],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_numbered_only_when_their_names_do_not_sort_in_order() {
        let names = |list: &[&str]| {
            let pages: Vec<_> = (1..).zip(list.iter().map(|n| n.to_string())).collect();
            names(&pages)
        };
        let fine = ["1.jpg", "2.png", "10.jpg"];
        assert_eq!(names(&fine), fine);
        assert_eq!(names(&["b.jpg", "a.jpg"]), ["1_b.jpg", "2_a.jpg"]);
        assert_eq!(names(&["1.jpg", "1.jpg"]), ["1_1.jpg", "2_1.jpg"]);
        assert_eq!(names(&["A.jpg", "a.jpg"]), ["1_A.jpg", "2_a.jpg"]);
        let many: Vec<String> = (1..=12).rev().map(|n| format!("{n}.jpg")).collect();
        let many = names(&many.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(
            (many[0].as_str(), many[11].as_str()),
            ("01_12.jpg", "12_1.jpg")
        );
    }
}
