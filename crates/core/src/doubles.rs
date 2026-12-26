//! Galleries with pages in them twice: usually two copies of the same download
//! merged into one folder (a gallery whose files were renamed on the site, unpacked
//! over the old one). The doubled pages throw off reading and, worse, the lookup's
//! page counts.
//!
//! Found in three steps, each kept so the next launch shows it at once: pages of
//! exactly the same size within one gallery, from the index (listed right away as not
//! checked); then the start, middle and end of those files, which clears pictures that
//! only share a size (a CG set's variants with other text or another expression); then
//! the whole files of those still standing. Nothing is removed unless the files are
//! byte-for-byte the same.

use crate::io::{read_page, PageSource};
use crate::natsort::natural_cmp;
use crate::scan::{abs_path, KIND_FOLDER};
use crate::trash::{self, DeleteMode};
use anyhow::{bail, Result};
use rusqlite::{params, Connection};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How far a gallery's doubled pages have been checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Checked {
    /// Only pages of the same size, from the index: not looked at yet.
    Size,
    /// The same at the start, middle and end of each file: very likely copies.
    Quick,
    /// Byte-for-byte the same.
    Full,
    /// Not the same files, but the pictures look alike (re-saved, resized or converted
    /// copies), compared by eye with a perceptual hash. Only on request.
    Similar,
}

impl Checked {
    fn from_level(level: Option<i64>) -> Self {
        match level {
            None => Checked::Size,
            Some(1) => Checked::Quick,
            Some(3) => Checked::Similar,
            Some(_) => Checked::Full,
        }
    }
}

/// A gallery with doubled pages (or, until checked, pages of the same size).
#[derive(Clone, Debug)]
pub struct Doubled {
    pub gallery_id: i64,
    pub title: String,
    pub pages: i64,
    /// Pages that are copies of another (as far as checked): what removing the copies would take away.
    pub extra: i64,
    pub kind: i64,
    pub root_id: i64,
    pub path: String,
    pub linked: bool,
    pub checked: Checked,
    /// The copies pair two naming schemes (two downloads merged), rather than repeats within
    /// one set of names (a CG set with JP, EN and textless versions repeating its frames).
    pub merged: bool,
    /// Pages of the linked gallery on its site (0: not linked, or not known).
    pub site_pages: i64,
}

/// Enough repeats (`extra`, an SQL expression) to call a gallery doubled, not just a
/// blank page or two that match: at least three extra pages, or a quarter of the gallery.
fn enough(extra: &str) -> String {
    format!("({extra} >= 3 OR ({extra} >= 1 AND {extra} * 4 >= g.page_count))")
}

/// Galleries' pages of the same size beyond the first of each size.
const CANDIDATES: &str = "SELECT gallery_id, COUNT(*) - COUNT(DISTINCT size_bytes) AS extra FROM pages WHERE size_bytes > 0 GROUP BY gallery_id";

/// Bytes read at each of the start, middle and end of a file by the quick check.
const SAMPLE: u64 = 16 * 1024;

/// A hash of a file's start, middle and end (all of it when small), and its length.
fn sample_hash(path: &Path) -> Result<blake3::Hash> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut h = blake3::Hasher::new();
    h.update(&len.to_le_bytes());
    if len <= SAMPLE * 3 {
        let mut all = Vec::with_capacity(len as usize);
        f.read_to_end(&mut all)?;
        h.update(&all);
    } else {
        let mut buf = vec![0u8; SAMPLE as usize];
        for at in [0, len / 2 - SAMPLE / 2, len - SAMPLE] {
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut buf)?;
            h.update(&buf);
        }
    }
    Ok(h.finalize())
}

/// Which way `verify` is checking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Pieces of each file: clears pictures that only share a size.
    Quick,
    /// Whole files: confirms the copies.
    Full,
}

/// Group a gallery's candidate sets by contents (`quick`: pieces of each file, folders
/// only). Returns (extra copies, sets of page numbers).
fn compare(
    root: &Path,
    rel: &str,
    kind: i64,
    sets: &[Vec<Copy>],
    quick: bool,
) -> (i64, Vec<Vec<i64>>) {
    let dir = abs_path(root, rel);
    let mut extra = 0;
    let mut found = Vec::new();
    for set in sets {
        let mut same: HashMap<blake3::Hash, Vec<i64>> = HashMap::new();
        for c in set {
            let hash = if quick {
                sample_hash(&dir.join(&c.filename)).ok()
            } else {
                read_page(&PageSource::new(root, rel, kind, &c.filename))
                    .ok()
                    .map(|b| blake3::hash(&b))
            };
            if let Some(hash) = hash {
                same.entry(hash).or_default().push(c.idx);
            }
        }
        for mut idx in same.into_values().filter(|v| v.len() > 1) {
            idx.sort();
            extra += idx.len() as i64 - 1;
            found.push(idx);
        }
    }
    found.sort();
    (extra, found)
}

fn save(
    conn: &Connection,
    gid: i64,
    fp: &str,
    extra: i64,
    found: &[Vec<i64>],
    level: i64,
) -> Result<()> {
    let sets = found
        .iter()
        .map(|s| s.iter().map(i64::to_string).collect::<Vec<_>>().join(","))
        .collect::<Vec<_>>()
        .join(";");
    conn.execute(
        "INSERT OR REPLACE INTO doubles_checked(gallery_id, fingerprint, extra, sets, level) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![gid, fp, extra, sets, level],
    )?;
    Ok(())
}

/// Check the candidates not checked since their files last changed, in two passes:
/// first pieces of each same-size file (clearing pictures that only share a size;
/// archives are read whole here, as they cannot be read in pieces), then the whole
/// files of those still standing. Remembers what each pass found. Galleries under a
/// root missing from `roots` (offline) wait. `each` hears (stage, checked, of how many)
/// before each pass and after every gallery, and stops the work by returning false.
/// Returns how many galleries were checked.
pub fn verify(
    conn: &Connection,
    roots: &HashMap<i64, PathBuf>,
    each: &mut dyn FnMut(Stage, usize, usize) -> bool,
) -> Result<usize> {
    type Todo = (i64, String, i64, String, i64);
    let fetch = |sql: &str| -> Result<Vec<Todo>> {
        let mut st = conn.prepare(sql)?;
        let rows = st.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    let mut checked = 0;
    // Pieces first.
    let todo = fetch(&format!(
        "SELECT g.id, g.fingerprint, g.root_id, g.path, g.kind FROM ({CANDIDATES}) x JOIN galleries g ON g.id=x.gallery_id
          WHERE g.missing=0 AND g.id NOT IN (SELECT gallery_id FROM delete_queue) AND {}
            AND NOT EXISTS (SELECT 1 FROM doubles_checked c WHERE c.gallery_id=g.id AND c.fingerprint=g.fingerprint)",
        enough("x.extra")
    ))?;
    let todo: Vec<Todo> = todo
        .into_iter()
        .filter(|t| roots.contains_key(&t.2))
        .collect();
    if !todo.is_empty() && !each(Stage::Quick, 0, todo.len()) {
        return Ok(0);
    }
    for (n, (gid, fp, root_id, rel, kind)) in todo.iter().enumerate() {
        let root = &roots[root_id];
        let quick = *kind == KIND_FOLDER;
        let (extra, found) = compare(root, rel, *kind, &size_sets(conn, *gid)?, quick);
        save(conn, *gid, fp, extra, &found, if quick { 1 } else { 2 })?;
        checked += 1;
        if !each(Stage::Quick, n + 1, todo.len()) {
            return Ok(checked);
        }
    }
    // Then whole files, of the galleries the pieces left standing.
    let todo = fetch(&format!(
        "SELECT g.id, g.fingerprint, g.root_id, g.path, g.kind FROM doubles_checked c JOIN galleries g ON g.id=c.gallery_id AND g.fingerprint=c.fingerprint
          WHERE g.missing=0 AND c.level=1 AND {}",
        enough("c.extra")
    ))?;
    let todo: Vec<Todo> = todo
        .into_iter()
        .filter(|t| roots.contains_key(&t.2))
        .collect();
    if !todo.is_empty() && !each(Stage::Full, 0, todo.len()) {
        return Ok(checked);
    }
    for (n, (gid, fp, root_id, rel, kind)) in todo.iter().enumerate() {
        let (extra, found) = compare(&roots[root_id], rel, *kind, &sets(conn, *gid)?, false);
        save(conn, *gid, fp, extra, &found, 2)?;
        checked += 1;
        if !each(Stage::Full, n + 1, todo.len()) {
            break;
        }
    }
    Ok(checked)
}

/// Galleries with enough doubled pages: those checked (most certain first), and those
/// with enough pages of the same size not checked yet. Galleries marked "not doubled"
/// are left out until their files change.
pub fn find(conn: &Connection) -> Result<Vec<Doubled>> {
    find_where(conn, None)
}

/// These galleries, with any copies at all (not only enough to list on their own): for
/// checking chosen galleries. Galleries marked "not doubled" are left out.
pub fn find_some(conn: &Connection, ids: &[i64]) -> Result<Vec<Doubled>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    find_where(conn, Some(ids))
}

fn find_where(conn: &Connection, ids: Option<&[i64]>) -> Result<Vec<Doubled>> {
    let (size_ok, copies_ok, only) = match ids {
        None => (enough("x.extra"), enough("c.extra"), String::new()),
        Some(ids) => (
            "x.extra >= 1".to_string(),
            "c.extra >= 1".to_string(),
            format!(
                " AND g.id IN ({})",
                ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
            ),
        ),
    };
    let mut st = conn.prepare(&format!(
        "SELECT g.id, g.display_title, g.page_count, COALESCE(c.extra, x.extra), g.kind, g.root_id, g.path, g.source_url IS NOT NULL, c.level, g.site_pages
         FROM ({CANDIDATES}) x JOIN galleries g ON g.id=x.gallery_id
         LEFT JOIN doubles_checked c ON c.gallery_id=g.id AND c.fingerprint=g.fingerprint
         WHERE g.missing=0 AND g.id NOT IN (SELECT gallery_id FROM delete_queue) AND ((({size_ok}) AND (c.gallery_id IS NULL OR {copies_ok})) OR (c.level=3 AND {copies_ok})){only}
           AND NOT EXISTS (SELECT 1 FROM doubles_ignored i WHERE i.gallery_id=g.id AND i.fingerprint=g.fingerprint)
         ORDER BY CASE c.level WHEN 2 THEN 3 WHEN 3 THEN 2 WHEN 1 THEN 1 ELSE 0 END DESC, 4 DESC, g.display_title COLLATE NOCASE"
    ))?;
    let rows = st.query_map([], |r| {
        Ok(Doubled {
            gallery_id: r.get(0)?,
            title: r.get(1)?,
            pages: r.get(2)?,
            extra: r.get(3)?,
            kind: r.get(4)?,
            root_id: r.get(5)?,
            path: r.get(6)?,
            linked: r.get(7)?,
            checked: Checked::from_level(r.get(8)?),
            merged: true,
            site_pages: r.get(9)?,
        })
    })?;
    let mut rows: Vec<Doubled> = rows.collect::<rusqlite::Result<_>>()?;
    for d in &mut rows {
        let sets = if d.checked == Checked::Size {
            size_sets(conn, d.gallery_id)?
        } else {
            sets(conn, d.gallery_id)?
        };
        d.merged = by_site_pages(d).unwrap_or_else(|| looks_merged(&sets, d.kind == KIND_FOLDER));
    }
    Ok(rows)
}

/// One page of a set of copies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub idx: i64,
    pub filename: String,
    pub size: i64,
    /// When the file was last changed (nanoseconds since 1970). In an archive every page has
    /// the archive's time.
    pub mtime: i64,
}

/// A gallery's pages grouped by size, sets of two or more only, in page order.
pub fn size_sets(conn: &Connection, gallery_id: i64) -> Result<Vec<Vec<Copy>>> {
    let mut st = conn.prepare_cached("SELECT idx, filename, size_bytes, mtime FROM pages WHERE gallery_id=?1 AND size_bytes > 0 ORDER BY idx")?;
    let rows = st.query_map([gallery_id], |r| {
        Ok(Copy {
            idx: r.get(0)?,
            filename: r.get(1)?,
            size: r.get(2)?,
            mtime: r.get(3)?,
        })
    })?;
    let mut by_size: HashMap<i64, Vec<Copy>> = HashMap::new();
    let mut order = Vec::new();
    for c in rows {
        let c = c?;
        if !by_size.contains_key(&c.size) {
            order.push(c.size);
        }
        by_size.entry(c.size).or_default().push(c);
    }
    Ok(order
        .into_iter()
        .filter_map(|s| by_size.remove(&s))
        .filter(|v| v.len() > 1)
        .collect())
}

/// A gallery's sets of copies, in page order, as far as `verify` has checked them
/// (none before it has looked, or after the files changed).
pub fn sets(conn: &Connection, gallery_id: i64) -> Result<Vec<Vec<Copy>>> {
    let sets: Option<String> = conn
        .query_row(
            "SELECT c.sets FROM doubles_checked c JOIN galleries g ON g.id=c.gallery_id AND g.fingerprint=c.fingerprint WHERE c.gallery_id=?1",
            [gallery_id],
            |r| r.get(0),
        )
        .ok();
    let Some(sets) = sets.filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let pages: HashMap<i64, Copy> = {
        let mut st = conn.prepare_cached(
            "SELECT idx, filename, size_bytes, mtime FROM pages WHERE gallery_id=?1",
        )?;
        let rows = st.query_map([gallery_id], |r| {
            Ok(Copy {
                idx: r.get(0)?,
                filename: r.get(1)?,
                size: r.get(2)?,
                mtime: r.get(3)?,
            })
        })?;
        rows.flatten().map(|c| (c.idx, c)).collect()
    };
    Ok(sets
        .split(';')
        .map(|s| {
            s.split(',')
                .filter_map(|i| i.parse::<i64>().ok())
                .filter_map(|i| pages.get(&i).cloned())
                .collect::<Vec<_>>()
        })
        .filter(|s| s.len() > 1)
        .collect())
}

/// "These are not doubled": hidden from the list until the gallery's files change.
pub fn ignore(conn: &Connection, gallery_id: i64) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO doubles_ignored(gallery_id, fingerprint) SELECT id, fingerprint FROM galleries WHERE id=?1",
        [gallery_id],
    )?;
    Ok(())
}

/// Which copy of a picture stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    ShorterNames,
    LongerNames,
    /// The copy saved first (the oldest file).
    Oldest,
    /// The copy saved last (the newest file).
    Newest,
    /// The biggest file (of look-alike copies, usually the better one).
    Largest,
}

/// What removing the copies did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    pub removed: usize,
    /// Pages the same size as another but with different contents: left alone.
    pub different: usize,
}

fn file_name_len(name: &str) -> usize {
    name.rsplit('/').next().unwrap_or(name).chars().count()
}

/// Remove the extra copies of a folder gallery's doubled pages, keeping one of each
/// picture (by `keep`). Only files whose contents are identical to the one kept go,
/// in the way the delete queue removes galleries (`mode`). The index catches up at
/// the next scan.
pub fn remove_copies(
    conn: &Connection,
    gallery_id: i64,
    root: &Path,
    keep: Keep,
    mode: DeleteMode,
) -> Result<Removed> {
    let (kind, rel): (i64, String) = conn.query_row(
        "SELECT kind, path FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if kind != KIND_FOLDER {
        bail!("the pages are inside an archive; unpack it first, or fix it by hand");
    }
    let dir = abs_path(root, &rel);
    // Look-alike copies are not the same files: they go by the sets the picture check found.
    let level: Option<i64> = conn
        .query_row("SELECT c.level FROM doubles_checked c JOIN galleries g ON g.id=c.gallery_id AND g.fingerprint=c.fingerprint WHERE c.gallery_id=?1", [gallery_id], |r| r.get(0))
        .ok();
    if level == Some(3) {
        return remove_look_alikes(conn, gallery_id, root, &dir, keep, mode);
    }
    let mut out = Removed::default();
    for set in size_sets(conn, gallery_id)? {
        // Group the set by contents.
        let mut same: HashMap<blake3::Hash, Vec<Copy>> = HashMap::new();
        for c in &set {
            if c.filename
                .split(['/', '\\'])
                .any(|p| p == ".." || p.is_empty())
            {
                bail!("unexpected file name: {}", c.filename);
            }
            match std::fs::read(dir.join(&c.filename)) {
                // The time on disk now, for keeping the oldest or newest (the index's may be older).
                Ok(bytes) => {
                    let mut c = c.clone();
                    if let Ok(t) =
                        std::fs::metadata(dir.join(&c.filename)).and_then(|m| m.modified())
                    {
                        c.mtime = t
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_nanos() as i64);
                    }
                    same.entry(blake3::hash(&bytes)).or_default().push(c)
                }
                Err(_) => out.different += 1,
            }
        }
        for mut group in same.into_values() {
            if group.len() < 2 {
                out.different += group.len();
                continue;
            }
            group.sort_by(|a, b| keep_order(keep, a, b));
            for c in &group[1..] {
                trash::remove_file(root, &dir.join(&c.filename), mode, gallery_id)?;
                out.removed += 1;
            }
        }
    }
    Ok(out)
}

/// Words in file names that tell versions of one picture apart within a set: languages,
/// text or no text, censoring. Two copies whose names differ only by these are meant to
/// be there.
const VERSION_WORDS: &[&str] = &[
    "jp",
    "jpn",
    "ja",
    "jap",
    "japanese",
    "en",
    "eng",
    "english",
    "cn",
    "chn",
    "zh",
    "chs",
    "cht",
    "chinese",
    "kr",
    "kor",
    "ko",
    "korean",
    "es",
    "spa",
    "spanish",
    "fr",
    "french",
    "de",
    "german",
    "ru",
    "russian",
    "pt",
    "portuguese",
    "textless",
    "notext",
    "no",
    "text",
    "nt",
    "txt",
    "raw",
    "clean",
    "cleaned",
    "sfx",
    "nosfx",
    "censored",
    "uncensored",
    "mosaic",
    "nomosaic",
    "decensored",
    "ver",
    "version",
    "日本語",
    "英語",
    "中文",
    "中国語",
    "韓国語",
    "文字なし",
    "文字無し",
    "文字あり",
    "差分",
    "無修正",
    "修正",
    "モザイク",
    "セリフなし",
    "セリフ無し",
    "テキストなし",
    "汉化",
    "漢化",
    "無字",
    "无字",
];

/// A file name's words (digits taken out, lowercased) and the widths of its numbers.
fn name_shape(name: &str) -> (Vec<String>, Vec<usize>) {
    let lower = name.to_lowercase();
    let words = lower
        .split(|c: char| !c.is_alphanumeric())
        .map(|w| {
            w.chars()
                .filter(|c| !c.is_ascii_digit())
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect();
    let widths = lower
        .split(|c: char| !c.is_ascii_digit())
        .filter(|d| !d.is_empty())
        .map(str::len)
        .collect();
    (words, widths)
}

/// Whether two names of one picture come from two naming schemes (a merged download:
/// "001 [Circle] Long name.jpg" and "001.jpg", or "01.jpg" and "001.jpg") rather than
/// one scheme ("012.jpg" and "045.jpg") or versions told apart by a word ("jp_012" and
/// "en_012", "EN/012" and "Textless/012").
fn two_schemes(a: &str, b: &str) -> bool {
    let ((wa, na), (wb, nb)) = (name_shape(a), name_shape(b));
    if wa == wb {
        return na != nb;
    }
    let mut differs = wa
        .iter()
        .filter(|w| !wb.contains(w))
        .chain(wb.iter().filter(|w| !wa.contains(w)));
    !differs.all(|w| VERSION_WORDS.contains(&w.as_str()))
}

/// Names that differ only by version words (JP, EN, textless …): versions on purpose.
fn version_words_only(a: &str, b: &str) -> bool {
    let ((wa, _), (wb, _)) = (name_shape(a), name_shape(b));
    wa != wb && !two_schemes(a, b)
}

/// Two copies saved this far apart were saved at different times (zip archives keep
/// times to 2 seconds).
const SAME_TIME_NS: i64 = 2_000_000_000;

/// Whether a pair of copies looks like two downloads merged: two naming schemes, or
/// (`times`: a folder, whose files keep their own times) saved at different times,
/// unless the names tell versions apart by a word. Copies made on purpose in one set
/// share a name scheme and were saved together.
fn pair_merged(a: &Copy, b: &Copy, times: bool) -> bool {
    if version_words_only(&a.filename, &b.filename) {
        return false;
    }
    two_schemes(&a.filename, &b.filename) || (times && (a.mtime - b.mtime).abs() > SAME_TIME_NS)
}

/// Copies that mostly look like two downloads merged (see `pair_merged`), not a set
/// repeating some of its own pictures on purpose. `times`: the gallery is a folder.
pub fn looks_merged(sets: &[Vec<Copy>], times: bool) -> bool {
    let pairs: Vec<bool> = sets
        .iter()
        .filter(|s| s.len() > 1)
        .map(|s| pair_merged(&s[0], &s[1], times))
        .collect();
    !pairs.is_empty() && pairs.iter().filter(|m| **m).count() * 2 >= pairs.len()
}

/// What the linked gallery's page count on its site says, when it says anything: as
/// many pages there as here means the repeats are part of the gallery as uploaded (not
/// merged); more here, and about the copies' worth more, means two downloads merged.
pub fn by_site_pages(d: &Doubled) -> Option<bool> {
    if !d.linked || d.site_pages <= 0 {
        return None;
    }
    if d.site_pages == d.pages {
        return Some(false);
    }
    (d.pages > d.site_pages && d.pages - d.extra <= d.site_pages).then_some(true)
}

/// Compare these galleries' same-size pages in full now, whatever their number (for
/// checking chosen galleries): those not compared in full since their files changed.
/// Galleries under a root missing from `roots` (offline) wait. Returns how many were compared.
pub fn check_now(conn: &Connection, roots: &HashMap<i64, PathBuf>, ids: &[i64]) -> Result<usize> {
    let mut done = 0;
    for &gid in ids {
        let Some((fp, root_id, rel, kind)) = conn
            .query_row(
                "SELECT g.fingerprint, g.root_id, g.path, g.kind FROM galleries g WHERE g.id=?1 AND g.missing=0
                   AND NOT EXISTS (SELECT 1 FROM doubles_checked c WHERE c.gallery_id=g.id AND c.fingerprint=g.fingerprint AND c.level>=2)",
                [gid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)),
            )
            .ok()
        else {
            continue;
        };
        let Some(root) = roots.get(&root_id) else {
            continue;
        };
        let candidates = size_sets(conn, gid)?;
        if candidates.is_empty() {
            continue;
        }
        let (extra, found) = compare(root, &rel, kind, &candidates, false);
        save(conn, gid, &fp, extra, &found, 2)?;
        done += 1;
    }
    Ok(done)
}

/// Why a gallery is not on the Doubled pages list (or None when it should be).
pub fn explain(conn: &Connection, gallery_id: i64) -> Result<Option<String>> {
    let Some((pages, fp, missing)) = conn
        .query_row(
            "SELECT page_count, fingerprint, missing FROM galleries WHERE id=?1",
            [gallery_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        )
        .ok()
    else {
        return Ok(Some("It is no longer in the library.".into()));
    };
    if missing {
        return Ok(Some("Its folder or archive is missing.".into()));
    }
    let marked: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1)",
        [gallery_id],
        |r| r.get(0),
    )?;
    if marked {
        return Ok(Some(
            "It is marked for deletion (Tools → Delete queue), so it is left out.".into(),
        ));
    }
    let ignored: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM doubles_ignored WHERE gallery_id=?1 AND fingerprint=?2)",
        params![gallery_id, fp],
        |r| r.get(0),
    )?;
    if ignored {
        return Ok(Some(
            "It was marked Not doubled (it comes back if its files change).".into(),
        ));
    }
    // The pictures compared (when no file was an exact copy of another).
    let by_eye: Option<i64> = conn
        .query_row(
            "SELECT extra FROM doubles_checked WHERE gallery_id=?1 AND fingerprint=?2 AND level=3",
            params![gallery_id, fp],
            |r| r.get(0),
        )
        .ok();
    match by_eye {
        Some(0) => return Ok(Some(format!("No page is an exact copy of another, and compared by picture, no two of its {pages} pages look alike either."))),
        Some(_) => return Ok(None),
        None => {}
    }
    let same_size: i64 = conn.query_row(
        "SELECT COUNT(*) - COUNT(DISTINCT size_bytes) FROM pages WHERE gallery_id=?1 AND size_bytes > 0",
        [gallery_id],
        |r| r.get(0),
    )?;
    if same_size == 0 {
        return Ok(Some(format!(
            "None of its {pages} pages has the same file size as another, so none is an exact copy. (Copies that were saved again, resized or converted differ in size, and are not found.)"
        )));
    }
    let checked: Option<(i64, i64)> = conn
        .query_row(
            "SELECT extra, level FROM doubles_checked WHERE gallery_id=?1 AND fingerprint=?2",
            params![gallery_id, fp],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    match checked {
        None => Ok(Some(format!("{same_size} of its pages share a size with another, but the files have not been compared yet (an offline folder, or the check is still running)."))),
        Some((0, _)) => Ok(Some(format!(
            "{same_size} of its pages share a size with another, but compared, none is an exact copy: they are different pictures."
        ))),
        Some((extra, level)) => {
            let enough = extra >= 3 || extra * 4 >= pages;
            let how = if level >= 2 { "exact copies" } else { "very likely copies" };
            Ok((!enough).then(|| {
                format!("{extra} of its {pages} pages are {how}: the full list needs 3 or a quarter of the gallery (a blank page or two often repeat), so it shows only when checked by itself.")
            }))
        }
    }
}

/// Which copy of a set comes first (stays), by `keep`; ties by name.
fn keep_order(keep: Keep, a: &Copy, b: &Copy) -> std::cmp::Ordering {
    let (la, lb) = (file_name_len(&a.filename), file_name_len(&b.filename));
    let first = match keep {
        Keep::ShorterNames => la.cmp(&lb),
        Keep::LongerNames => lb.cmp(&la),
        Keep::Oldest => a.mtime.cmp(&b.mtime),
        Keep::Newest => b.mtime.cmp(&a.mtime),
        Keep::Largest => b.size.cmp(&a.size),
    };
    first.then_with(|| natural_cmp(&a.filename, &b.filename))
}

/// Remove the look-alike copies the picture check found (a folder gallery), keeping one
/// of each set by `keep`, with sizes and times read from the disk now.
fn remove_look_alikes(
    conn: &Connection,
    gallery_id: i64,
    root: &Path,
    dir: &Path,
    keep: Keep,
    mode: DeleteMode,
) -> Result<Removed> {
    let mut out = Removed::default();
    for set in sets(conn, gallery_id)? {
        let mut group: Vec<Copy> = Vec::new();
        for mut c in set {
            if c.filename
                .split(['/', '\\'])
                .any(|p| p == ".." || p.is_empty())
            {
                bail!("unexpected file name: {}", c.filename);
            }
            let Ok(md) = std::fs::metadata(dir.join(&c.filename)) else {
                continue;
            };
            c.size = md.len() as i64;
            if let Ok(t) = md.modified() {
                c.mtime = t
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos() as i64);
            }
            group.push(c);
        }
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| keep_order(keep, a, b));
        for c in &group[1..] {
            trash::remove_file(root, &dir.join(&c.filename), mode, gallery_id)?;
            out.removed += 1;
        }
    }
    Ok(out)
}

/// Differing bits (of 256) up to which two pages count as the same picture: re-saved,
/// resized or converted copies stay well under it; different pictures are near half.
pub const LOOK_ALIKE_BITS: u32 = 20;

/// A 256-bit difference hash of a picture: shrunk to 17x16 grey, each bit says whether a
/// pixel is brighter than its right-hand neighbour. Survives resizing and re-saving.
pub fn picture_hash(img: &crate::decode::Rgba) -> Result<[u64; 4]> {
    let small = crate::decode::resize(img.clone(), 17, 16)?;
    let grey: Vec<u32> = small
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0] as u32 * 30 + p[1] as u32 * 59 + p[2] as u32 * 11)
        .collect();
    let mut h = [0u64; 4];
    for y in 0..16 {
        for x in 0..16 {
            if grey[y * 17 + x] > grey[y * 17 + x + 1] {
                let bit = y * 16 + x;
                h[bit / 64] |= 1 << (bit % 64);
            }
        }
    }
    Ok(h)
}

fn hash_distance(a: &[u64; 4], b: &[u64; 4]) -> u32 {
    a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
}

/// Compare a gallery's pages by picture (for one with no exact copies): each page's
/// perceptual hash, from its cached thumbnail when there is one (under `thumbs_dir`),
/// otherwise from the page itself. Pages within `LOOK_ALIKE_BITS` of each other form a
/// set; what was found is kept (as look-alike, level 3) until the files change, when it
/// finds more than the exact check did.
/// Returns how many pages are look-alike copies, or None when it could not look (offline).
pub fn check_similar(
    conn: &Connection,
    roots: &HashMap<i64, PathBuf>,
    thumbs_dir: &Path,
    gallery_id: i64,
) -> Result<Option<i64>> {
    let (fp, root_id, rel, kind): (String, i64, String, i64) = conn.query_row(
        "SELECT fingerprint, root_id, path, kind FROM galleries WHERE id=?1 AND missing=0",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let Some(root) = roots.get(&root_id) else {
        return Ok(None);
    };
    let pages = crate::query::pages(conn, gallery_id)?;
    let mut hashes: Vec<(i64, [u64; 4])> = Vec::new();
    for p in &pages {
        let thumb = crate::thumbs::thumb_path(thumbs_dir, &fp, p.idx, p.size_bytes, p.mtime);
        let img = match std::fs::read(&thumb)
            .ok()
            .and_then(|b| crate::decode::decode_webp(&b).ok())
        {
            Some(img) => Some(img),
            None => read_page(&PageSource::new(root, &rel, kind, &p.filename))
                .ok()
                .and_then(|b| crate::formats::decode(&b).ok())
                .map(|d| d.img),
        };
        if let Some(h) = img.and_then(|img| picture_hash(&img).ok()) {
            hashes.push((p.idx, h));
        }
    }
    // Sets of pages within reach of each other.
    let mut parent: Vec<usize> = (0..hashes.len()).collect();
    fn root_of(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..hashes.len() {
        for j in i + 1..hashes.len() {
            if hash_distance(&hashes[i].1, &hashes[j].1) <= LOOK_ALIKE_BITS {
                let (a, b) = (root_of(&mut parent, i), root_of(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut groups: HashMap<usize, Vec<i64>> = HashMap::new();
    for (i, h) in hashes.iter().enumerate() {
        let r = root_of(&mut parent, i);
        groups.entry(r).or_default().push(h.0);
    }
    let mut found: Vec<Vec<i64>> = groups
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|mut g| {
            g.sort();
            g
        })
        .collect();
    found.sort();
    let extra: i64 = found.iter().map(|g| g.len() as i64 - 1).sum();
    // Kept when it finds more than the exact check did (look-alike sets include exact
    // copies), or to note that the pictures were compared too when neither found any.
    let before: Option<i64> = conn
        .query_row(
            "SELECT extra FROM doubles_checked WHERE gallery_id=?1 AND fingerprint=?2",
            params![gallery_id, fp],
            |r| r.get(0),
        )
        .ok();
    if before.is_none_or(|b| extra > b || (extra == 0 && b == 0)) {
        save(conn, gallery_id, &fp, extra, &found, 3)?;
    }
    Ok(Some(extra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_downloads_and_sets_that_repeat_on_purpose() {
        assert!(two_schemes(
            "001 [Circle] A long gallery name.jpg",
            "001.jpg"
        ));
        assert!(two_schemes("01.jpg", "001.jpg"));
        assert!(two_schemes("image_001.png", "001.png"));
        // One scheme: a CG set repeating a frame.
        assert!(!two_schemes("012.jpg", "045.jpg"));
        assert!(!two_schemes("cg_012.png", "cg_045.png"));
        // Versions told apart by a word, in the name or a subfolder.
        assert!(!two_schemes("jp_012.jpg", "en_012.jpg"));
        assert!(!two_schemes("EN/012.jpg", "Textless/012.jpg"));
        assert!(!two_schemes("012_日本語.jpg", "012_文字なし.jpg"));
        assert!(!two_schemes("012 (no text).jpg", "012 (english).jpg"));
        let at = |a: &str, ta: i64, b: &str, tb: i64| {
            vec![
                Copy {
                    idx: 0,
                    filename: a.into(),
                    size: 1,
                    mtime: ta,
                },
                Copy {
                    idx: 1,
                    filename: b.into(),
                    size: 1,
                    mtime: tb,
                },
            ]
        };
        let set = |a: &str, b: &str| at(a, 0, b, 0);
        assert!(looks_merged(
            &[
                set("1 long name.jpg", "1.jpg"),
                set("2 long name.jpg", "2.jpg")
            ],
            true
        ));
        assert!(!looks_merged(
            &[set("jp/003.jpg", "en/003.jpg"), set("004.jpg", "031.jpg")],
            true
        ));
        // Times: one scheme, but saved a day apart, is two downloads merged; saved together,
        // a set repeating its frames. Within 2 seconds counts as together (zip times).
        let day = 86_400 * 1_000_000_000;
        assert!(looks_merged(
            &[
                at("004.jpg", 0, "031.jpg", day),
                at("005.jpg", 0, "032.jpg", day)
            ],
            true
        ));
        assert!(!looks_merged(
            &[
                at("004.jpg", 0, "031.jpg", 1_500_000_000),
                at("005.jpg", 0, "032.jpg", 0)
            ],
            true
        ));
        // Not for archives, whose pages all carry the archive's time.
        assert!(!looks_merged(&[at("004.jpg", 0, "031.jpg", day)], false));
        // Version words still mean versions, whenever they were saved.
        assert!(!looks_merged(
            &[at("jp/003.jpg", 0, "textless/003.jpg", day)],
            true
        ));
    }
}
