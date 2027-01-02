//! Duplicate detection: exact matches by fingerprint, near matches by a
//! perceptual hash of the covers (then, when asked, of a few pages inside: see
//! `check_pages`). Only reports; never deletes.

use crate::decode::{self, Rgba};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 64-bit difference hash: the image shrunk to 9x8 gray, each bit says
/// whether a pixel is brighter than its right-hand neighbor.
pub fn dhash(img: &Rgba) -> Result<u64> {
    let small = decode::resize(img.clone(), 9, 8)?;
    let gray: Vec<u32> = small
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[0] as u32 * 30 + p[1] as u32 * 59 + p[2] as u32 * 11)
        .collect();
    let mut hash = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            hash = (hash << 1) | (gray[y * 9 + x] > gray[y * 9 + x + 1]) as u64;
        }
    }
    Ok(hash)
}

/// Hash covers that have a cached thumbnail and no (or a stale) hash.
/// Reads only the local thumbnail cache. Returns how many were hashed.
pub fn update_hashes(conn: &Connection, thumbs_dir: &Path) -> Result<usize> {
    let todo: Vec<(i64, String)> = {
        let mut st = conn.prepare(
            "SELECT g.id, g.fingerprint, g.cover_page, p.size_bytes, p.mtime, h.key
             FROM galleries g JOIN pages p ON p.gallery_id=g.id AND p.idx=g.cover_page
             LEFT JOIN cover_hashes h ON h.gallery_id=g.id WHERE g.missing=0",
        )?;
        let rows = st.query_map([], |r| {
            let path = crate::thumbs::thumb_path(
                Path::new(""),
                &r.get::<_, String>(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
            );
            Ok((
                r.get::<_, i64>(0)?,
                path.to_string_lossy().into_owned(),
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
        rows.flatten()
            .filter(|(_, key, have)| have.as_deref() != Some(key.as_str()))
            .map(|(id, key, _)| (id, key))
            .collect()
    };
    let mut done = 0;
    for (id, key) in todo {
        let Ok(bytes) = std::fs::read(thumbs_dir.join(&key)) else {
            continue;
        };
        let Ok(img) = decode::decode_webp(&bytes) else {
            continue;
        };
        let hash = dhash(&img)?;
        conn.prepare_cached(
            "INSERT INTO cover_hashes(gallery_id, hash, key) VALUES (?1, ?2, ?3)
             ON CONFLICT(gallery_id) DO UPDATE SET hash=excluded.hash, key=excluded.key",
        )?
        .execute(params![id, hash as i64, key])?;
        done += 1;
    }
    Ok(done)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub ids: Vec<i64>,
    /// Same fingerprint (every file with the same name and size) rather than similar covers.
    pub exact: bool,
    /// How likely the group is one gallery kept twice, 0 to about 1.4: identical files
    /// first, and a folder name ending in "(1)" or a copy the site has tagged "already
    /// uploaded" raises it. The list is sorted by it.
    pub score: f64,
    /// What the score rests on, for the list ("covers alike", "same page count", and so on).
    pub reasons: Vec<String>,
}

/// The numbers in a name's title (volume, chapter, part), brackets and a "(1)" copy number
/// aside, sorted: "Title 2 | Other Title 2" gives ["2", "2"].
pub fn title_numbers(name: &str) -> Vec<String> {
    let title = crate::meta::parse_folder_name(name)
        .title
        .unwrap_or_default()
        .to_lowercase();
    let mut out: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_digit()))
        .map(|w| {
            let n = w.trim_start_matches('0');
            if n.is_empty() { "0" } else { n }.to_string()
        })
        .collect();
    out.sort();
    out
}

/// Each gallery's language, as stated: by its language tags (from the name's "[English]"
/// and the like, or the site's). None when it states none (many names don't follow the
/// convention, so no tag says nothing), or it has no words (textless, speechless): such a
/// gallery goes with any language. "translated", "rewrite" and "text cleaned" say how,
/// not which, so don't count.
pub fn languages(conn: &Connection) -> Result<HashMap<i64, Option<Vec<String>>>> {
    let mut by: HashMap<i64, Vec<String>> = HashMap::new();
    let mut st = conn.prepare("SELECT gt.gallery_id, t.name FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE t.namespace='language'")?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (gid, name) = row?;
        by.entry(gid).or_default().push(name.to_lowercase());
    }
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM galleries")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids
        .into_iter()
        .map(|gid| (gid, stated(by.remove(&gid).unwrap_or_default())))
        .collect())
}

/// One gallery's language as [`languages`] has it (None: not stated, or without words).
pub fn language_of(conn: &Connection, gallery_id: i64) -> Result<Option<Vec<String>>> {
    let mut st = conn.prepare_cached("SELECT t.name FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND t.namespace='language'")?;
    let names: Vec<String> = st
        .query_map([gallery_id], |r| r.get::<_, String>(0))?
        .map(|n| n.map(|n| n.to_lowercase()))
        .collect::<rusqlite::Result<_>>()?;
    Ok(stated(names))
}

fn stated(names: Vec<String>) -> Option<Vec<String>> {
    let mut l: Vec<String> = names
        .into_iter()
        .filter(|n| !matches!(n.as_str(), "translated" | "rewrite" | "text cleaned"))
        .collect();
    if l.is_empty()
        || l.iter()
            .any(|n| n.contains("textless") || n == "speechless")
    {
        return None;
    }
    l.sort();
    l.dedup();
    Some(l)
}

/// A gallery's language tags as `languages` gives them: None when it has none (or has no
/// words), else sorted, without "translated" and the like.
fn language_list(names: Vec<String>) -> Option<Vec<String>> {
    stated(names.into_iter().map(|n| n.to_lowercase()).collect())
}

/// Which copy of a duplicate group to keep, rule by rule (Settings → Dupe Checker), then
/// the most pages and the biggest. Each rule is off unless set; while it is off, copies it
/// would tell apart (another language, another edition) are never grouped as duplicates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prefer {
    /// A language to keep over the others ("english"); empty: off. Copies without a
    /// language tag come after it, other languages last.
    pub language: String,
    /// Uncensored or decensored copies over censored ones.
    pub uncensored: bool,
    /// Some(true): colorized copies over black and white; Some(false): the other way.
    pub color: Option<bool>,
    /// Copies the site hasn't tagged "already uploaded" over ones it has. Unlike the others,
    /// it changes nothing about which copies are grouped.
    pub first_upload: bool,
}

impl Prefer {
    pub const SETTING: &'static str = "dupe_prefer";

    /// Kept as "lang=english;uncen=1;color=1;first=1" (color=0 prefers black and white).
    pub fn parse(s: &str) -> Prefer {
        let mut p = Prefer::default();
        for part in s.split(';') {
            match part.split_once('=') {
                Some(("lang", v)) => p.language = v.trim().to_lowercase(),
                Some(("uncen", v)) => p.uncensored = v == "1",
                Some(("color", v)) => p.color = Some(v == "1"),
                Some(("first", v)) => p.first_upload = v == "1",
                _ => {}
            }
        }
        p
    }

    pub fn to_setting(&self) -> String {
        let mut parts = Vec::new();
        if !self.language.is_empty() {
            parts.push(format!("lang={}", self.language));
        }
        if self.uncensored {
            parts.push("uncen=1".to_string());
        }
        if let Some(c) = self.color {
            parts.push(format!("color={}", c as u8));
        }
        if self.first_upload {
            parts.push("first=1".to_string());
        }
        parts.join(";")
    }

    /// The rules in words, for the AI check's question; empty when none is on.
    pub fn describe(&self) -> String {
        let mut rules = Vec::new();
        if !self.language.is_empty() {
            rules.push(format!("keep a copy in {} over copies in other languages (copies with no language stated next)", self.language));
        }
        if self.uncensored {
            rules.push("keep an uncensored or decensored copy over a censored one".to_string());
        }
        match self.color {
            Some(true) => rules.push("keep a colorized copy over black and white".to_string()),
            Some(false) => {
                rules.push("keep a black and white copy over a colorized one".to_string())
            }
            None => {}
        }
        if self.first_upload {
            rules.push(
                "keep a copy the site has not tagged already uploaded over one it has".to_string(),
            );
        }
        if rules.is_empty() {
            return String::new();
        }
        rules.push("then the copy with the most pages, then the biggest".to_string());
        rules.join("; ")
    }

    pub fn load(conn: &Connection) -> Prefer {
        crate::db::get_setting(conn, Self::SETTING)
            .map(|s| Prefer::parse(&s))
            .unwrap_or_default()
    }

    /// Two copies whose editions differ may be grouped: every difference is one a rule
    /// that is on chooses between.
    pub fn editions_may_differ(&self, a: &[&str], b: &[&str]) -> bool {
        let differ = a
            .iter()
            .filter(|e| !b.contains(e))
            .chain(b.iter().filter(|e| !a.contains(e)));
        differ.into_iter().all(|e| match *e {
            "decensored" | "uncensored" => self.uncensored,
            "colorized" => self.color.is_some(),
            _ => false,
        })
    }

    /// Two copies in different languages may be grouped: one of them is in the language
    /// to keep (an English copy and a Japanese one; never Japanese and Chinese).
    fn languages_may_differ(
        &self,
        a: Option<&Option<Vec<String>>>,
        b: Option<&Option<Vec<String>>>,
    ) -> bool {
        let has = |l: Option<&Option<Vec<String>>>| matches!(l, Some(Some(v)) if v.contains(&self.language));
        !self.language.is_empty() && (has(a) || has(b))
    }
}

/// What the preference rules look at in one copy.
#[derive(Clone, Debug)]
pub struct CopyFacts {
    pub id: i64,
    pub languages: Option<Vec<String>>,
    pub editions: Vec<&'static str>,
    /// Tagged "already uploaded" by the site.
    pub already_uploaded: bool,
    pub pages: i64,
    pub size: i64,
}

/// The facts of these galleries, in that order (missing ones left out).
pub fn copy_facts(conn: &Connection, ids: &[i64]) -> Result<Vec<CopyFacts>> {
    let mut out = Vec::new();
    for &id in ids {
        let Some((name, title, pages, size)) = conn
            .query_row("SELECT folder_name, display_title, page_count, size_bytes FROM galleries WHERE id=?1", [id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?
        else {
            continue;
        };
        let langs: Vec<String> = conn
            .prepare_cached("SELECT t.name FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND t.namespace='language'")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut editions = crate::meta::editions_in(&name);
        editions.extend(crate::meta::editions_in(&title));
        editions.sort_unstable();
        editions.dedup();
        out.push(CopyFacts {
            id,
            languages: language_list(langs),
            editions,
            already_uploaded: already_uploaded(conn, id)?,
            pages,
            size,
        });
    }
    Ok(out)
}

/// The copy the rules choose, and the rule that chose it ("English", "uncensored",
/// "colorized", "black and white", "not already uploaded", "most pages", "biggest"). None
/// when the two best tie.
pub fn preferred(copies: &[CopyFacts], p: &Prefer) -> Option<(i64, String)> {
    let key = |c: &CopyFacts| -> [i64; 6] {
        let lang = if p.language.is_empty() {
            0
        } else {
            match &c.languages {
                Some(l) if l.contains(&p.language) => 0,
                None => 1,
                Some(_) => 2,
            }
        };
        let uncen = (p.uncensored
            && !c
                .editions
                .iter()
                .any(|e| *e == "decensored" || *e == "uncensored")) as i64;
        let color = p
            .color
            .map_or(0, |want| (c.editions.contains(&"colorized") != want) as i64);
        let repost = (p.first_upload && c.already_uploaded) as i64;
        [lang, uncen, color, repost, -c.pages, -c.size]
    };
    let mut ranked: Vec<(&CopyFacts, [i64; 6])> = copies.iter().map(|c| (c, key(c))).collect();
    ranked.sort_by_key(|r| r.1);
    let (best, second) = (ranked.first()?, ranked.get(1)?);
    let rule = (0..6).find(|&i| best.1[i] != second.1[i])?;
    let why = match rule {
        0 => {
            let mut l = p.language.clone();
            if let Some(f) = l.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            l
        }
        1 => "uncensored".to_string(),
        2 if p.color == Some(true) => "colorized".to_string(),
        2 => "black and white".to_string(),
        3 => "not already uploaded".to_string(),
        4 => "most pages".to_string(),
        _ => "biggest".to_string(),
    };
    Some((best.0.id, why))
}

/// Said of a group with a copy the site tagged "already uploaded".
const REPOST: &str = "tagged already uploaded on the site";

/// Whether E-Hentai's `other:already uploaded` is on this gallery: the site already had the
/// same gallery when this one was uploaded.
pub fn already_uploaded(conn: &Connection, gallery_id: i64) -> Result<bool> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM tags t JOIN gallery_tags gt ON gt.tag_id=t.id
              WHERE t.namespace='other' AND t.name='already uploaded' AND gt.gallery_id=?1)",
        )?
        .query_row([gallery_id], |r| r.get(0))?)
}

/// Rank higher the groups holding a copy tagged "already uploaded", and say so. Never kept
/// with the group (tags come and go with lookups): done each time groups are shown. A
/// translation or another edition, grouped only for the rules on which copy to keep, is not
/// what the tag is about.
pub fn rank_reposts(conn: &Connection, groups: &mut [Group]) -> Result<()> {
    for g in groups.iter_mut() {
        let has = |r: &str| g.reasons.iter().any(|x| x == r);
        if has(REPOST) || has("another language") || has("another edition") {
            continue;
        }
        for &id in &g.ids {
            if already_uploaded(conn, id)? {
                g.score += 0.2;
                g.reasons.push(REPOST.to_string());
                break;
            }
        }
    }
    groups.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.ids.cmp(&b.ids)));
    Ok(())
}

/// Two galleries' languages allow them to be copies of one: the same, or one without words.
fn same_language(a: Option<&Option<Vec<String>>>, b: Option<&Option<Vec<String>>>) -> bool {
    match (a, b) {
        (Some(Some(a)), Some(Some(b))) => a == b,
        _ => true,
    }
}

fn find_root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

const ARCHIVE_EXTS: [&str; 6] = ["zip", "cbz", "rar", "cbr", "7z", "cb7"];

/// The name without an archive extension.
fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if ARCHIVE_EXTS.contains(&ext.to_ascii_lowercase().as_str()) => stem,
        _ => name,
    }
}

/// A folder or archive name saved a second time: "Title (1)", "Title (2).zip".
/// Returns the name without that ending (and without an archive extension).
pub fn saved_twice(name: &str) -> Option<&str> {
    let rest = stem(name).trim_end().strip_suffix(')')?;
    let (base, num) = rest.rsplit_once('(')?;
    (!num.is_empty()
        && num.len() <= 3
        && num.bytes().all(|b| b.is_ascii_digit())
        && !base.trim().is_empty())
    .then(|| base.trim_end())
}

/// Two folder names that are one gallery saved twice: one is the other plus "(n)",
/// or both are the same name with different numbers.
fn same_name_saved_twice(a: &str, b: &str) -> bool {
    let base = |s: &str| saved_twice(s).unwrap_or(stem(s)).trim().to_lowercase();
    (saved_twice(a).is_some() || saved_twice(b).is_some()) && base(a) == base(b)
}

/// Groups of probable duplicates, most likely first. `max_distance` is the number of
/// differing cover hash bits tolerated for a near match (6 is a good default). Near
/// matches are look-alike covers with a similar page count; a folder name ending in
/// "(1)" ranks a group higher.
pub fn find(conn: &Connection, max_distance: u32) -> Result<Vec<Group>> {
    let mut groups = Vec::new();
    // Exact: same fingerprint.
    let mut by_fp: HashMap<String, Vec<i64>> = HashMap::new();
    let rows: Vec<(i64, String, i64, Option<i64>, String)> = {
        let mut st = conn.prepare(
            "SELECT g.id, g.fingerprint, g.page_count, h.hash, g.folder_name FROM galleries g
             LEFT JOIN cover_hashes h ON h.gallery_id=g.id WHERE g.missing=0 ORDER BY g.id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let names: HashMap<i64, &str> = rows.iter().map(|r| (r.0, r.4.as_str())).collect();
    let editions: HashMap<i64, Vec<&'static str>> = rows
        .iter()
        .map(|r| (r.0, crate::meta::editions_in(&r.4)))
        .collect();
    let numbers: HashMap<i64, Vec<String>> =
        rows.iter().map(|r| (r.0, title_numbers(&r.4))).collect();
    let langs = languages(conn)?;
    let prefer = Prefer::load(conn);
    for (id, fp, _, _, _) in &rows {
        by_fp.entry(fp.clone()).or_default().push(*id);
    }
    let mut exact: Vec<Vec<i64>> = by_fp.into_values().filter(|v| v.len() > 1).collect();
    exact.sort();
    let in_exact: std::collections::HashSet<(i64, i64)> = exact
        .iter()
        .flat_map(|g| g.iter().flat_map(move |a| g.iter().map(move |b| (*a, *b))))
        .collect();
    for ids in exact {
        let mut reasons = vec!["the same file list".to_string()];
        let twice = ids.iter().any(|g| saved_twice(names[g]).is_some());
        if twice {
            reasons.push("a name ending in (n)".to_string());
        }
        groups.push(Group {
            ids,
            exact: true,
            score: 1.0 + if twice { 0.2 } else { 0.0 },
            reasons,
        });
    }

    // Near: similar cover and a similar page count.
    let ignored = not_paired(conn)?;
    let hashed: Vec<(i64, i64, u64)> = rows
        .iter()
        .filter_map(|(id, _, pages, h, _)| Some((*id, *pages, (*h)? as u64)))
        // A blank cover hashes to all zeros or ones and would match every other blank one.
        .filter(|(_, _, h)| h.count_ones() > 4 && h.count_zeros() > 4)
        .collect();
    let mut parent: Vec<usize> = (0..hashed.len()).collect();
    // Every pair that matched: (first index, score, reasons).
    let mut pairs: Vec<(usize, f64, Vec<String>)> = Vec::new();
    for i in 0..hashed.len() {
        let (a, pa, ha) = hashed[i];
        for (j, &(b, pb, hb)) in hashed.iter().enumerate().skip(i + 1) {
            let distance = (ha ^ hb).count_ones();
            if distance > max_distance {
                continue;
            }
            let (lo, hi) = (pa.min(pb) as f64, pa.max(pb).max(1) as f64);
            if lo / hi < 0.8
                || in_exact.contains(&(a, b))
                || ignored.contains(&(a.min(b), a.max(b)))
            {
                continue;
            }
            // Another edition (decensored, uncensored, colorized) is another release, however
            // alike the covers: not a duplicate.
            // (Unless a preference rule chooses between them: then they are grouped, for it.)
            let other_edition = editions[&a] != editions[&b];
            if other_edition && !prefer.editions_may_differ(&editions[&a], &editions[&b]) {
                continue;
            }
            // Chapters or volumes of one work often share a cover and a length: titles
            // numbered differently are different galleries.
            if numbers[&a] != numbers[&b] {
                continue;
            }
            // A translation isn't a copy of the original, nor of another language's.
            let other_language = !same_language(langs.get(&a), langs.get(&b));
            if other_language && !prefer.languages_may_differ(langs.get(&a), langs.get(&b)) {
                continue;
            }
            let twice = same_name_saved_twice(names[&a], names[&b]);
            let cover = 1.0 - distance as f64 / (max_distance + 1) as f64;
            let score = 0.6 * cover + 0.4 * (lo / hi) + if twice { 0.2 } else { 0.0 };
            let mut reasons = vec![if distance == 0 {
                "same cover".to_string()
            } else {
                "covers alike".to_string()
            }];
            reasons.push(if pa == pb {
                "same page count".to_string()
            } else {
                format!("{pa} and {pb} pages")
            });
            if twice {
                reasons.push("a name ending in (n)".to_string());
            }
            if other_language {
                reasons.push("another language".to_string());
            }
            if other_edition {
                reasons.push("another edition".to_string());
            }
            pairs.push((i, score, reasons));
            let (ri, rj) = (find_root(&mut parent, i), find_root(&mut parent, j));
            parent[ri] = rj;
        }
    }
    let mut near: HashMap<usize, (Vec<i64>, f64, Vec<String>)> = HashMap::new();
    for (i, h) in hashed.iter().enumerate() {
        let root = find_root(&mut parent, i);
        near.entry(root)
            .or_insert_with(|| (Vec::new(), 0.0, Vec::new()))
            .0
            .push(h.0);
    }
    // A group's score and reasons are its best pair's.
    for (i, score, reasons) in pairs {
        let e = near
            .get_mut(&find_root(&mut parent, i))
            .expect("every index has a root");
        if score > e.1 {
            e.1 = score;
            e.2 = reasons;
        }
    }
    // A copy without words pairs with any language, so it could join two languages' copies
    // into one group: split by language, the wordless going with the language most have.
    for (ids, score, reasons) in near.into_values().filter(|g| g.0.len() > 1) {
        let mut by: Vec<(Vec<String>, Vec<i64>)> = Vec::new();
        let mut wordless = Vec::new();
        for id in ids {
            // Keeping one language over the others: the group stays whole, for that rule.
            if !prefer.language.is_empty() {
                wordless.push(id);
                continue;
            }
            match langs.get(&id) {
                Some(Some(l)) => match by.iter_mut().find(|b| &b.0 == l) {
                    Some(b) => b.1.push(id),
                    None => by.push((l.clone(), vec![id])),
                },
                _ => wordless.push(id),
            }
        }
        by.sort_by_key(|b| std::cmp::Reverse(b.1.len()));
        match by.first_mut() {
            Some(main) => main.1.append(&mut wordless),
            None => by.push((Vec::new(), wordless)),
        }
        for (_, mut ids) in by.into_iter().filter(|b| b.1.len() > 1) {
            ids.sort_unstable();
            groups.push(Group {
                ids,
                exact: false,
                score,
                reasons: reasons.clone(),
            });
        }
    }
    drop_grouped(conn, &mut groups)?;
    groups.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.ids.cmp(&b.ids)));
    Ok(groups)
}

/// Two pictures this close (bits of 64 differing) are the same page; unrelated pages differ by
/// about half.
const PAGE_ALIKE: u32 = 12;
/// Where inside a gallery pages are compared (fractions of its length), past the cover.
const PAGE_SAMPLES: [f64; 2] = [0.35, 0.65];

/// What `check_pages` reads of a gallery: where it is, and its page names by index.
struct Pages {
    root: PathBuf,
    path: String,
    kind: i64,
    names: Vec<String>,
}

struct PageReader<'a> {
    conn: &'a Connection,
    roots: &'a HashMap<i64, PathBuf>,
    galleries: HashMap<i64, Option<Pages>>,
    hashes: HashMap<(i64, usize), Option<u64>>,
}

/// The setting that keeps what `check_pages` found, so a search reads only pairs it hasn't
/// compared: a line a pair, its two fingerprints (which change with the files) and 1 when
/// their pages differ, 0 when alike. Raise the number when the comparing itself changes.
pub const COMPARED: &str = "dupe_pages_compared_1";

/// Pairs compared before, by their galleries' fingerprints (the lower first): do they differ.
struct Compared {
    pairs: HashMap<(String, String), bool>,
    fingerprints: HashMap<i64, String>,
    added: bool,
}

impl Compared {
    fn load(conn: &Connection) -> Result<Compared> {
        let text = crate::db::get_setting(conn, COMPARED).unwrap_or_default();
        let pairs = text
            .lines()
            .filter_map(|l| {
                let mut w = l.split(' ');
                let pair = (w.next()?.to_string(), w.next()?.to_string());
                Some((pair, w.next()? == "1"))
            })
            .collect();
        let fingerprints = conn
            .prepare("SELECT id, fingerprint FROM galleries")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Compared {
            pairs,
            fingerprints,
            added: false,
        })
    }

    fn key(&self, a: i64, b: i64) -> Option<(String, String)> {
        let (a, b) = (self.fingerprints.get(&a)?, self.fingerprints.get(&b)?);
        Some((a.min(b).clone(), a.max(b).clone()))
    }

    /// As `PageReader::differ`, read only the first time. What couldn't be read isn't kept.
    fn differ(&mut self, reader: &mut PageReader, a: i64, b: i64) -> Option<bool> {
        let key = self.key(a, b);
        if let Some(known) = key.as_ref().and_then(|k| self.pairs.get(k)) {
            return Some(*known);
        }
        let differ = reader.differ(a, b)?;
        if let Some(k) = key {
            self.pairs.insert(k, differ);
            self.added = true;
        }
        Some(differ)
    }

    /// Kept for the next search, less the pairs whose files have changed or gone.
    fn save(&self, conn: &Connection) -> Result<()> {
        if !self.added {
            return Ok(());
        }
        let here: std::collections::HashSet<&String> = self.fingerprints.values().collect();
        let mut lines: Vec<String> = self
            .pairs
            .iter()
            .filter(|((a, b), _)| here.contains(a) && here.contains(b))
            .map(|((a, b), differ)| format!("{a} {b} {}", *differ as u8))
            .collect();
        lines.sort_unstable();
        crate::db::set_setting(conn, COMPARED, &lines.join("\n"))
    }
}

impl PageReader<'_> {
    fn pages(&mut self, gid: i64) -> Option<&Pages> {
        if !self.galleries.contains_key(&gid) {
            let read = || -> Result<Option<Pages>> {
                let (root_id, path, kind): (i64, String, i64) = self.conn.query_row(
                    "SELECT root_id, path, kind FROM galleries WHERE id=?1",
                    [gid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                let mut st = self.conn.prepare_cached(
                    "SELECT filename FROM pages WHERE gallery_id=?1 ORDER BY idx",
                )?;
                let names = st
                    .query_map([gid], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(self.roots.get(&root_id).map(|root| Pages {
                    root: root.clone(),
                    path,
                    kind,
                    names,
                }))
            };
            let pages = read().ok().flatten();
            self.galleries.insert(gid, pages);
        }
        self.galleries.get(&gid).and_then(Option::as_ref)
    }

    fn len(&mut self, gid: i64) -> usize {
        self.pages(gid).map_or(0, |p| p.names.len())
    }

    /// A page's picture hash (None: unreadable).
    fn hash(&mut self, gid: i64, idx: usize) -> Option<u64> {
        if let Some(h) = self.hashes.get(&(gid, idx)) {
            return *h;
        }
        let h = self.pages(gid).and_then(|p| {
            let name = p.names.get(idx)?;
            let bytes =
                crate::io::read_page(&crate::io::PageSource::new(&p.root, &p.path, p.kind, name))
                    .ok()?;
            dhash(&decode::decode(&bytes).ok()?).ok()
        });
        self.hashes.insert((gid, idx), h);
        h
    }

    /// Whether two look-alike galleries' pages inside differ: Some(true) when every page
    /// compared is clearly another picture, Some(false) when one matches, None when they
    /// couldn't be read (or are too short to tell). Each page of `a` is compared with the
    /// pages around the same place in `b` (by index, and by share of the length), so a
    /// page more or less doesn't throw it off.
    fn differ(&mut self, a: i64, b: i64) -> Option<bool> {
        let (na, nb) = (self.len(a), self.len(b));
        if na < 4 || nb < 4 {
            return None;
        }
        for f in PAGE_SAMPLES {
            let ia = ((na as f64 * f) as usize).clamp(1, na - 1);
            let ha = self.hash(a, ia)?;
            let ib = ((nb as f64 * f) as usize).clamp(1, nb - 1);
            let mut near: Vec<usize> = [ia, ib]
                .iter()
                .flat_map(|c| [*c, c.saturating_sub(1), c + 1])
                .filter(|k| *k >= 1 && *k < nb)
                .collect();
            near.sort_unstable();
            near.dedup();
            // The likeliest first: the same index and share.
            near.sort_by_key(|k| (*k != ia && *k != ib, *k));
            let mut read_any = false;
            for k in near {
                if let Some(hb) = self.hash(b, k) {
                    read_any = true;
                    if (ha ^ hb).count_ones() <= PAGE_ALIKE {
                        return Some(false);
                    }
                }
            }
            if !read_any {
                return None;
            }
        }
        Some(true)
    }
}

/// Look-alike groups checked page by page: covers and page counts alike can still be
/// different galleries (a series' chapters often share a cover). For each pair a few
/// pages inside are compared by picture; copies whose pages are all clearly different
/// are split apart, and a group left with one goes. Groups of the same files, and pairs
/// whose pages can't be read, stay as found. Pairs compared in an earlier search aren't read
/// again (see `COMPARED`). `each(done, of)` follows along; false stops (the rest kept as found).
pub fn check_pages(
    conn: &Connection,
    roots: &HashMap<i64, PathBuf>,
    groups: Vec<Group>,
    each: &mut dyn FnMut(usize, usize) -> bool,
) -> Vec<Group> {
    let of = groups.iter().filter(|g| !g.exact).count();
    let mut reader = PageReader {
        conn,
        roots,
        galleries: HashMap::new(),
        hashes: HashMap::new(),
    };
    let mut compared = Compared::load(conn).unwrap_or_else(|_| Compared {
        pairs: HashMap::new(),
        fingerprints: HashMap::new(),
        added: false,
    });
    let (mut done, mut stopped) = (0, false);
    let mut out = Vec::new();
    for g in groups {
        if g.exact || stopped {
            out.push(g);
            continue;
        }
        done += 1;
        if !each(done, of) {
            stopped = true;
            out.push(g);
            continue;
        }
        let n = g.ids.len();
        let mut parent: Vec<usize> = (0..n).collect();
        let mut seen_alike = vec![false; n];
        for i in 0..n {
            for j in i + 1..n {
                match compared.differ(&mut reader, g.ids[i], g.ids[j]) {
                    Some(true) => continue,
                    Some(false) => {
                        seen_alike[i] = true;
                        seen_alike[j] = true;
                    }
                    None => {}
                }
                let (ri, rj) = (find_root(&mut parent, i), find_root(&mut parent, j));
                parent[ri] = rj;
            }
        }
        let mut parts: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..n {
            let r = find_root(&mut parent, i);
            parts.entry(r).or_default().push(i);
        }
        let mut parts: Vec<Vec<usize>> = parts.into_values().filter(|p| p.len() > 1).collect();
        parts.sort();
        for p in parts {
            let mut reasons = g.reasons.clone();
            if p.iter().all(|i| seen_alike[*i]) {
                reasons.push("pages inside alike".to_string());
            }
            out.push(Group {
                ids: p.iter().map(|i| g.ids[*i]).collect(),
                exact: false,
                score: g.score,
                reasons,
            });
        }
    }
    // Only a shortcut: not kept, the next search reads them again.
    if let Err(e) = compared.save(conn) {
        crate::log::warn(
            "tools",
            format!("The pages compared could not be kept: {e:#}"),
        );
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.ids.cmp(&b.ids)));
    out
}

/// Groups that include at least one of `ids`: the duplicates of those
/// galleries, wherever in the library they are.
pub fn find_for(conn: &Connection, max_distance: u32, ids: &[i64]) -> Result<Vec<Group>> {
    let wanted: std::collections::HashSet<i64> = ids.iter().copied().collect();
    Ok(find(conn, max_distance)?
        .into_iter()
        .filter(|g| g.ids.iter().any(|id| wanted.contains(id)))
        .collect())
}

/// Pairs (the lower number first) the user settled as they are: not duplicates or versions of
/// one another, or in one gallery group.
pub(crate) fn not_paired(conn: &Connection) -> Result<std::collections::HashSet<(i64, i64)>> {
    let mut out = crate::groups::pairs(conn)?;
    let mut st = conn.prepare("SELECT a, b FROM dupe_ignored")?;
    for row in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
        out.insert(row?);
    }
    Ok(out)
}

/// `not_paired` for one pair.
pub(crate) fn is_not_paired(conn: &Connection, a: i64, b: i64) -> Result<bool> {
    let ignored = conn
        .prepare_cached("SELECT 1 FROM dupe_ignored WHERE a=?1 AND b=?2")?
        .exists([a.min(b), a.max(b)])?;
    Ok(ignored || crate::groups::together(conn, &[a, b])?)
}

/// Leave out the duplicates whose copies are all in one gallery group: kept side by side on
/// purpose.
fn drop_grouped(conn: &Connection, groups: &mut Vec<Group>) -> Result<()> {
    let mut settled = Vec::new();
    for g in groups.iter() {
        settled.push(crate::groups::together(conn, &g.ids)?);
    }
    let mut settled = settled.into_iter();
    groups.retain(|_| !settled.next().unwrap_or(false));
    Ok(())
}

/// Remember that these galleries are not duplicates of each other. The saved groups they
/// were in go too.
pub fn ignore(conn: &Connection, ids: &[i64]) -> Result<()> {
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            conn.execute(
                "INSERT OR IGNORE INTO dupe_ignored(a, b) VALUES (?1, ?2)",
                params![a.min(b), a.max(b)],
            )?;
        }
    }
    for id in ids {
        conn.execute("DELETE FROM dupe_groups WHERE group_no IN (SELECT group_no FROM dupe_groups WHERE gallery_id=?1)", [id])?;
    }
    Ok(())
}

/// "Not duplicates", kept for undo.
pub fn not_duplicates(conn: &Connection, ids: &[i64]) -> Result<()> {
    let summary = format!("Not duplicates: {}", crate::history::names(conn, ids));
    crate::history::not_related(conn, "not duplicates", ids, &summary)?;
    Ok(())
}

/// The copy with the most pages, then the biggest, then the first listed.
pub fn most_pages(conn: &Connection, ids: &[i64]) -> Result<Option<i64>> {
    let mut best: Option<((i64, i64), i64)> = None;
    for &id in ids {
        let size: Option<(i64, i64)> = conn
            .prepare_cached("SELECT page_count, size_bytes FROM galleries WHERE id=?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some(size) = size.filter(|s| best.is_none_or(|b| *s > b.0)) {
            best = Some((size, id));
        }
    }
    Ok(best.map(|b| b.1))
}

/// Groups of duplicates of which one copy was kept, and what moved to those.
#[derive(Debug, Default)]
pub struct Kept {
    pub tags: usize,
    pub collections: usize,
    pub links: usize,
    /// Copies put in the delete queue.
    pub queued: usize,
    /// Groups left alone, as nothing chose a copy.
    pub left: usize,
    /// The groups done, and the copy kept of each.
    pub settled: Vec<(Vec<i64>, Option<i64>)>,
}

impl Kept {
    /// Keep `best` of `ids`: what is the user's on the others moves to it, and they go to the
    /// delete queue. Counted only when all of it was done.
    pub fn keep(&mut self, conn: &Connection, ids: &[i64], best: Option<i64>) -> Result<()> {
        let Some(best) = best else {
            self.left += 1;
            return Ok(());
        };
        let mut used = Vec::new();
        for &other in ids.iter().filter(|g| **g != best) {
            used.push(crate::versions::use_instead(
                conn,
                other,
                best,
                crate::trash::reason::DUPLICATE,
                "Kept one copy of two",
            )?);
        }
        for u in used {
            self.tags += u.carried.tags;
            self.collections += u.carried.collections;
            self.links += u.carried.links;
            self.queued += u.queued as usize;
        }
        self.settled.push((ids.to_vec(), Some(best)));
        Ok(())
    }
}

/// Keep a search's groups (see `saved`). A search of the whole library (`scope` None)
/// replaces what was kept; one for chosen galleries replaces only the groups that
/// included any of them.
pub fn save(conn: &Connection, groups: &[Group], scope: Option<&[i64]>, now_ms: i64) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    match scope {
        None => {
            tx.execute("DELETE FROM dupe_groups", [])?;
        }
        Some(ids) => {
            for id in ids {
                tx.execute("DELETE FROM dupe_groups WHERE group_no IN (SELECT group_no FROM dupe_groups WHERE gallery_id=?1)", [id])?;
            }
        }
    }
    let first: i64 = tx.query_row(
        "SELECT COALESCE(MAX(group_no), 0) + 1 FROM dupe_groups",
        [],
        |r| r.get(0),
    )?;
    for (next, g) in (first..).zip(groups) {
        for id in &g.ids {
            tx.execute(
                "INSERT OR REPLACE INTO dupe_groups(group_no, gallery_id, fingerprint, exact, score, reasons, found_at)
                 SELECT ?1, id, fingerprint, ?2, ?3, ?4, ?5 FROM galleries WHERE id=?6",
                params![next, g.exact, g.score, g.reasons.join("\n"), now_ms, id],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The groups kept from the last searches, most likely first: members whose files changed
/// since (another fingerprint), that went missing or were deleted are left out, and a group
/// left with fewer than two is gone.
pub fn saved(conn: &Connection) -> Result<Vec<Group>> {
    let mut st = conn.prepare(
        "SELECT d.group_no, d.gallery_id, d.exact, d.score, d.reasons, g.folder_name FROM dupe_groups d JOIN galleries g ON g.id=d.gallery_id
          WHERE g.missing=0 AND g.fingerprint=d.fingerprint ORDER BY d.group_no, d.gallery_id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, bool>(2)?,
            r.get::<_, f64>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
        ))
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let langs = languages(conn)?;
    // A group's language: its first member's with one (one without words goes with it).
    let mut group_lang: HashMap<i64, Vec<String>> = HashMap::new();
    for (no, id, ..) in &rows {
        if let Some(Some(l)) = langs.get(id) {
            group_lang.entry(*no).or_insert_with(|| l.clone());
        }
    }
    // (group, editions, title numbers, language): a look-alike group kept before these
    // counted is split by them.
    type Key = (i64, Vec<&'static str>, Vec<String>, Vec<String>);
    let mut groups: Vec<(Key, Group)> = Vec::new();
    for (no, id, exact, score, reasons, name) in rows {
        let lang = match langs.get(&id) {
            Some(Some(l)) => l.clone(),
            _ => group_lang.get(&no).cloned().unwrap_or_default(),
        };
        let key = if exact {
            (no, Vec::new(), Vec::new(), Vec::new())
        } else {
            (
                no,
                crate::meta::editions_in(&name),
                title_numbers(&name),
                lang,
            )
        };
        match groups
            .iter_mut()
            .rev()
            .take_while(|g| g.0 .0 == no)
            .find(|g| g.0 == key)
        {
            Some(g) => g.1.ids.push(id),
            None => groups.push((
                key,
                Group {
                    ids: vec![id],
                    exact,
                    score,
                    reasons: reasons.lines().map(str::to_string).collect(),
                },
            )),
        }
    }
    let mut out: Vec<Group> = groups
        .into_iter()
        .map(|g| g.1)
        .filter(|g| g.ids.len() > 1)
        .collect();
    drop_grouped(conn, &mut out)?;
    rank_reposts(conn, &mut out)?;
    Ok(out)
}

/// SQL (galleries aliased `g`): in a kept duplicate group that still holds two or more
/// unchanged galleries the user did not hide, not all in one gallery group. Used by the `internal:dupe checker` marker.
pub const IN_SAVED_GROUP: &str = "EXISTS (SELECT 1 FROM dupe_groups d WHERE d.gallery_id=g.id AND d.fingerprint=g.fingerprint
    AND (SELECT COUNT(DISTINCT COALESCE((SELECT -gi.group_id FROM gallery_group_items gi WHERE gi.gallery_id=og.id), og.id))
           FROM dupe_groups o JOIN galleries og ON og.id=o.gallery_id
          WHERE o.group_no=d.group_no AND o.fingerprint=og.fingerprint AND og.missing=0
            AND og.id NOT IN (SELECT hgt.gallery_id FROM tags ht JOIN gallery_tags hgt ON hgt.tag_id=ht.id WHERE ht.namespace='internal' AND ht.name='hidden')) >= 2)";

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(seed: u32, w: u32, h: u32) -> Rgba {
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                let v = ((fx * (3.0 + seed as f32) + fy * (1.0 + seed as f32 * 0.7)).sin() * 120.0
                    + 128.0) as u8;
                data.extend_from_slice(&[v, v / 2, 255 - v, 255]);
            }
        }
        Rgba { w, h, data }
    }

    #[test]
    fn chapters_sharing_a_cover_are_told_apart_by_their_numbers_and_pages() {
        assert_eq!(
            title_numbers("[Circle (Artist)] Sample Story 2 | Sample Tale 2 [English] (1)"),
            vec!["2", "2"]
        );
        assert_eq!(
            title_numbers("[Circle] Sample Story Vol.03 [English]"),
            vec!["3"]
        );
        assert!(title_numbers("(C99) [Circle] Sample Story [English]").is_empty());

        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO roots(id, name, path, role) VALUES (1, 'r', ?1, 'library')",
            [dir.path().to_string_lossy()],
        )
        .unwrap();
        // 1 and 2: the same gallery saved twice (2 re-saved smaller); 3: another chapter with
        // the same cover and length, its title not numbered differently (so only its pages tell).
        let galleries: [(i64, &str, [u32; 6]); 3] = [
            (1, "Sample Story", [1, 2, 3, 4, 5, 6]),
            (2, "Sample Story (1)", [1, 2, 3, 4, 5, 6]),
            (3, "Sample Story Extra", [1, 12, 13, 14, 15, 16]),
        ];
        for (id, name, seeds) in galleries {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 1, ?2, 0, ?2, ?2, ?3, 6, 0, 0, 0)",
                params![id, name, format!("fp{id}")],
            )
            .unwrap();
            for (idx, seed) in seeds.iter().enumerate() {
                let side = if id == 2 { 300 } else { 400 };
                let img = picture(*seed, side, side * 7 / 5);
                let file = format!("{:03}.png", idx + 1);
                image::save_buffer(
                    dir.path().join(name).join(&file),
                    &img.data,
                    img.w,
                    img.h,
                    image::ColorType::Rgba8,
                )
                .unwrap();
                conn.execute("INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, ?2, ?3, 0, 0)", params![id, idx as i64, file]).unwrap();
            }
        }
        let roots: HashMap<i64, PathBuf> = [(1, dir.path().to_path_buf())].into();
        let found = Group {
            ids: vec![1, 2, 3],
            exact: false,
            score: 1.0,
            reasons: vec!["same cover".into(), "same page count".into()],
        };
        let mut seen = Vec::new();
        let checked = check_pages(&conn, &roots, vec![found], &mut |n, of| {
            seen.push((n, of));
            true
        });
        assert_eq!(checked.len(), 1);
        assert_eq!(checked[0].ids, vec![1, 2]);
        assert!(checked[0]
            .reasons
            .contains(&"pages inside alike".to_string()));
        assert_eq!(seen, vec![(1, 1)]);
        // Searched again with a folder gone: nothing is read, what was found before still holds.
        std::fs::remove_dir_all(dir.path().join("Sample Story Extra")).unwrap();
        let group = |ids: Vec<i64>| Group {
            ids,
            exact: false,
            score: 1.0,
            reasons: vec![],
        };
        let again = check_pages(&conn, &roots, vec![group(vec![1, 2, 3])], &mut |_, _| true);
        assert_eq!((again.len(), again[0].ids.clone()), (1, vec![1, 2]));
        // Its files changed since: read, not remembered.
        conn.execute("UPDATE galleries SET fingerprint='fp3b' WHERE id=3", [])
            .unwrap();
        // Unreadable pages: left as found.
        let again = check_pages(
            &conn,
            &roots,
            vec![Group {
                ids: vec![1, 3],
                exact: false,
                score: 1.0,
                reasons: vec![],
            }],
            &mut |_, _| true,
        );
        assert_eq!(again[0].ids, vec![1, 3]);
    }

    #[test]
    fn similar_pictures_hash_close_and_different_ones_far() {
        let a = dhash(&picture(1, 400, 560)).unwrap();
        // The same picture at another size and slightly darker.
        let mut scaled = picture(1, 300, 420);
        for v in scaled.data.iter_mut() {
            *v = (*v as f32 * 0.93) as u8;
        }
        let b = dhash(&scaled).unwrap();
        let c = dhash(&picture(5, 400, 560)).unwrap();
        assert!(
            (a ^ b).count_ones() <= 4,
            "same picture: {} bits",
            (a ^ b).count_ones()
        );
        assert!(
            (a ^ c).count_ones() > 12,
            "different picture: {} bits",
            (a ^ c).count_ones()
        );
    }
}

#[cfg(test)]
mod saved_tests {
    use super::*;
    use crate::status::Marker;

    #[test]
    fn look_alike_copies_in_different_languages_are_not_duplicates() {
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO roots(name, path, role) VALUES ('r', '/r', 'library')",
            [],
        )
        .unwrap();
        // 1 Japanese, 2 and 3 English, 4 without words, 5 saying no language (goes with any).
        for (id, name, lang) in [
            (1, "[Circle] Sample Story [Japanese]", "japanese"),
            (2, "[Circle] Sample Story [English]", "english"),
            (3, "[Circle] Sample Story [English] (1)", "english"),
            (4, "[Circle] Sample Story [Textless]", "textless narrative"),
            (5, "[Circle] Sample Story (2)", ""),
        ] {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 1, ?2, 0, ?2, ?2, ?3, 26, 0, 0, 0)",
                params![id, name, format!("fp{id}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cover_hashes(gallery_id, hash, key) VALUES (?1, ?2, 'k')",
                params![id, 0x0F0F_3C3C_5A5A_6969_i64],
            )
            .unwrap();
            if !lang.is_empty() {
                crate::tags::add(&conn, id, "language", lang, crate::tags::SOURCE_IMPORTED)
                    .unwrap();
                crate::tags::add(
                    &conn,
                    id,
                    "language",
                    "translated",
                    crate::tags::SOURCE_IMPORTED,
                )
                .unwrap();
            }
        }
        let found: Vec<Vec<i64>> = find(&conn, 6)
            .unwrap()
            .iter()
            .map(|g| g.ids.clone())
            .collect();
        // The two English copies together (with those stating no language, which go with
        // either); the Japanese one never with the English.
        assert!(
            found
                .iter()
                .all(|g| !(g.contains(&1) && (g.contains(&2) || g.contains(&3)))),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|g| g.contains(&2) && g.contains(&3) && g.contains(&5)),
            "{found:?}"
        );
        // A group kept from before is split by language.
        save(
            &conn,
            &[Group {
                ids: vec![1, 2, 3],
                exact: false,
                score: 1.0,
                reasons: vec![],
            }],
            None,
            1,
        )
        .unwrap();
        assert_eq!(
            saved(&conn)
                .unwrap()
                .iter()
                .map(|g| g.ids.clone())
                .collect::<Vec<_>>(),
            vec![vec![2, 3]]
        );
    }

    #[test]
    fn numbered_chapters_with_one_cover_are_not_duplicates() {
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO roots(name, path, role) VALUES ('r', '/r', 'library')",
            [],
        )
        .unwrap();
        for (id, name) in [
            (1, "[Circle] Sample Story 1 | Sample Tale 1 [English]"),
            (2, "[Circle] Sample Story 2 | Sample Tale 2 [English]"),
            (3, "[Circle] Sample Story 2 | Sample Tale 2 [English] (1)"),
        ] {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 1, ?2, 0, ?2, ?2, ?3, 26, 0, 0, 0)",
                params![id, name, format!("fp{id}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cover_hashes(gallery_id, hash, key) VALUES (?1, ?2, 'k')",
                params![id, 0x0F0F_3C3C_5A5A_6969_i64],
            )
            .unwrap();
        }
        // Chapter 2 saved twice is a duplicate; chapter 1 isn't one of chapter 2.
        assert_eq!(
            find(&conn, 6)
                .unwrap()
                .iter()
                .map(|g| g.ids.clone())
                .collect::<Vec<_>>(),
            vec![vec![2, 3]]
        );
        save(
            &conn,
            &[Group {
                ids: vec![1, 2, 3],
                exact: false,
                score: 1.0,
                reasons: vec![],
            }],
            None,
            1,
        )
        .unwrap();
        assert_eq!(
            saved(&conn)
                .unwrap()
                .iter()
                .map(|g| g.ids.clone())
                .collect::<Vec<_>>(),
            vec![vec![2, 3]]
        );
    }

    #[test]
    fn look_alike_copies_of_another_edition_are_not_duplicates() {
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO roots(name, path, role) VALUES ('r', '/r', 'library')",
            [],
        )
        .unwrap();
        let names = [
            "[Circle (Artist)] Sample Story [English] [Digital]",
            "[Circle (Artist)] Sample Story [English] [Decensored] [Digital]",
            "[Circle (Artist)] Sample Story [English] [Digital] (1)",
            "[Circle (Artist)] Sample Story [English] [Colorized]",
        ];
        for (i, name) in names.iter().enumerate() {
            let id = i as i64 + 1;
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 1, ?2, 0, ?2, ?2, ?3, 43, 0, 0, 0)",
                params![id, name, format!("fp{id}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cover_hashes(gallery_id, hash, key) VALUES (?1, ?2, 'k')",
                params![id, 0x0F0F_3C3C_5A5A_6969_i64],
            )
            .unwrap();
        }
        // The same cover and pages: only the two of one edition are duplicates.
        let found = find(&conn, 6).unwrap();
        assert_eq!(
            found.iter().map(|g| g.ids.clone()).collect::<Vec<_>>(),
            vec![vec![1, 3]]
        );
        // A group kept from before is split by edition when read.
        let old = Group {
            ids: vec![1, 2, 3, 4],
            exact: false,
            score: 0.9,
            reasons: vec!["same cover".into()],
        };
        save(&conn, &[old], None, 1).unwrap();
        assert_eq!(
            saved(&conn)
                .unwrap()
                .iter()
                .map(|g| g.ids.clone())
                .collect::<Vec<_>>(),
            vec![vec![1, 3]]
        );
        // The same files are duplicates whatever the names say.
        conn.execute(
            "UPDATE galleries SET fingerprint='same' WHERE id IN (1, 2)",
            [],
        )
        .unwrap();
        assert!(find(&conn, 6)
            .unwrap()
            .iter()
            .any(|g| g.exact && g.ids == vec![1, 2]));
    }

    #[test]
    fn groups_are_kept_and_follow_changed_files() {
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO roots(name, path, role) VALUES ('r', '/r', 'library')",
            [],
        )
        .unwrap();
        for i in 1..=5 {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 1, ?2, 0, ?2, ?2, ?3, 10, 0, 0, 0)",
                params![i, format!("g{i}"), format!("fp{i}")],
            )
            .unwrap();
        }
        let group = |ids: &[i64], score: f64| Group {
            ids: ids.to_vec(),
            exact: false,
            score,
            reasons: vec!["covers alike".into(), "same page count".into()],
        };
        save(
            &conn,
            &[group(&[1, 2], 0.9), group(&[3, 4, 5], 0.8)],
            None,
            1,
        )
        .unwrap();
        assert_eq!(
            saved(&conn).unwrap(),
            [group(&[1, 2], 0.9), group(&[3, 4, 5], 0.8)]
        );
        let marked = |id: i64| {
            crate::status::of(&conn, id)
                .unwrap()
                .iter()
                .any(|(m, _)| *m == Marker::DupeChecker)
        };
        assert!(marked(1) && marked(4));
        let (_, why) = crate::status::of(&conn, 1)
            .unwrap()
            .into_iter()
            .find(|(m, _)| *m == Marker::DupeChecker)
            .unwrap();
        assert_eq!(
            why,
            "duplicate gallery: 2 copies (covers alike, same page count)"
        );

        // A hidden copy leaves the list, and a group with one copy left is settled.
        crate::internal::set(&conn, 2, crate::internal::HIDDEN, true).unwrap();
        crate::internal::set(&conn, 5, crate::internal::HIDDEN, true).unwrap();
        assert!(!marked(1) && !marked(2) && marked(3) && marked(4) && !marked(5));
        assert_eq!(
            saved(&conn).unwrap().len(),
            2,
            "kept, for when it is shown again"
        );
        crate::internal::set(&conn, 2, crate::internal::HIDDEN, false).unwrap();
        crate::internal::set(&conn, 5, crate::internal::HIDDEN, false).unwrap();
        assert!(marked(1) && marked(2) && marked(5));

        // Gallery 2's files changed: its group is down to one, and gone. 5 changed: 3 and 4 stay.
        conn.execute(
            "UPDATE galleries SET fingerprint='new' WHERE id IN (2, 5)",
            [],
        )
        .unwrap();
        assert_eq!(saved(&conn).unwrap(), [group(&[3, 4], 0.8)]);
        assert!(!marked(1) && marked(3) && !marked(5));

        // A search of chosen galleries replaces only the groups they were in.
        save(&conn, &[group(&[1, 3], 0.95)], Some(&[3]), 2).unwrap();
        assert_eq!(saved(&conn).unwrap(), [group(&[1, 3], 0.95)]);
        // Not duplicates: the group goes.
        ignore(&conn, &[1, 3]).unwrap();
        assert!(saved(&conn).unwrap().is_empty());
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn names_saved_twice() {
        assert_eq!(saved_twice("Title (1)"), Some("Title"));
        assert_eq!(
            saved_twice("[Artist] Title [English] (2).zip"),
            Some("[Artist] Title [English]")
        );
        assert_eq!(saved_twice("Title(3)"), Some("Title"));
        assert_eq!(saved_twice("Title (Fate Grand Order)"), None);
        assert_eq!(saved_twice("(C99) Title"), None);
        assert_eq!(saved_twice("(1)"), None);
        assert!(same_name_saved_twice("Title", "Title (1)"));
        assert!(same_name_saved_twice("Title (1).zip", "title (2)"));
        assert!(!same_name_saved_twice("Title", "Title"));
        assert!(!same_name_saved_twice("Title 2", "Title (1)"));
    }
}
