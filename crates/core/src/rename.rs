//! Renaming a gallery's folder or archive on disk, by hand. The library follows
//! at once (path, folder name, and the title and tags read from the name, unless
//! the title was set by hand or comes from a site), so no scan is needed and
//! nothing is seen as missing.

use crate::scan::{abs_path, KIND_ARCHIVE};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

/// A name Windows accepts for a file or folder: characters it forbids become their
/// full-width look-alikes (as E-Hentai's own archive names do), spaces are tidied,
/// it is kept to 180 characters, and it does not end in a dot or space.
pub fn safe_file_name(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| match c {
            '<' => '＜',
            '>' => '＞',
            ':' => '：',
            '"' => '＂',
            '/' => '／',
            '\\' => '＼',
            '|' => '｜',
            '?' => '？',
            '*' => '＊',
            c if (c as u32) < 32 => ' ',
            c => c,
        })
        .collect();
    let mut s: String = mapped.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 180 {
        s = s.chars().take(180).collect();
    }
    s.trim_end_matches(['.', ' ']).to_string()
}

/// A gallery's archive extension (".zip", ".cbz" …), or "" for a folder.
pub(crate) fn extension(kind: i64, name: &str) -> String {
    if kind != KIND_ARCHIVE {
        return String::new();
    }
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 5 => name[i..].to_string(),
        _ => String::new(),
    }
}

/// The name a gallery's folder or archive has now, without an archive's extension.
pub fn current_stem(conn: &Connection, gallery_id: i64) -> Result<String> {
    let (name, kind): (String, i64) = conn.query_row(
        "SELECT folder_name, kind FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let ext = extension(kind, &name);
    Ok(name[..name.len() - ext.len()].to_string())
}

/// Rename a gallery's folder or archive to `stem` (an archive keeps its extension),
/// in the same place. Returns the new name. Nothing changes when the name is the
/// same; another file or folder already there with that name is never replaced.
pub fn rename_gallery(conn: &Connection, gallery_id: i64, stem: &str) -> Result<String> {
    rename_keeping(conn, gallery_id, stem, true)
}

/// galleries.title_source: 0 read from the name or the site; 1 typed by hand (F2);
/// 2 read from a name the user gave it by hand (a linked gallery's, so the site's title
/// does not replace it). Anything but 0 is kept by scans and lookups.
pub const TITLE_TYPED: i64 = 1;
pub const TITLE_FROM_RENAME: i64 = 2;

/// A rename typed by the user for this one gallery (to mend a badly made name, as a rule):
/// the title shown follows the new name even when the gallery is linked to a site,
/// unless the title was set by hand.
pub fn rename_by_hand(conn: &Connection, gallery_id: i64, stem: &str) -> Result<String> {
    rename_keeping(conn, gallery_id, stem, false)
}

fn rename_keeping(
    conn: &Connection,
    gallery_id: i64,
    stem: &str,
    keep_site_title: bool,
) -> Result<String> {
    let found: Option<(String, String, i64, String)> = conn
        .query_row(
            &format!("SELECT {}, g.path, g.kind, g.folder_name FROM galleries g JOIN roots r ON r.id=g.root_id WHERE g.id=?1", crate::db::ROOT_PATH),
            [gallery_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((root, rel, kind, old_name)) = found else {
        bail!("no such gallery")
    };
    let stem = safe_file_name(stem);
    if stem.is_empty() {
        bail!("the new name is empty");
    }
    let new_name = format!("{stem}{}", extension(kind, &old_name));
    if new_name == old_name {
        return Ok(new_name);
    }
    let parent = rel.rsplit_once('/').map_or("", |(p, _)| p);
    let new_rel = if parent.is_empty() {
        new_name.clone()
    } else {
        format!("{parent}/{new_name}")
    };
    let root = Path::new(&root);
    let (from, to) = (abs_path(root, &rel), abs_path(root, &new_rel));
    if !from.exists() {
        bail!(
            "{} is not there right now (offline, or moved?)",
            from.display()
        );
    }
    // Only the letters' case differs: the same file to Windows, so it goes by way of a temporary name.
    let case_only = new_name.to_lowercase() == old_name.to_lowercase();
    if to.exists() && !case_only {
        bail!(
            "there is already a {} called {new_name} there",
            if to.is_dir() { "folder" } else { "file" }
        );
    }
    let busy =
        |e: std::io::Error| anyhow::anyhow!("{e} (is it open in the reader or another program?)");
    if case_only {
        let temp = abs_path(
            root,
            &format!(
                "{}.renaming",
                if parent.is_empty() {
                    old_name.clone()
                } else {
                    format!("{parent}/{old_name}")
                }
            ),
        );
        crate::platform::rename_with_retry(&from, &temp).map_err(busy)?;
        if let Err(e) = crate::platform::rename_with_retry(&temp, &to) {
            // Not left under the name in between.
            let _ = crate::platform::rename_with_retry(&temp, &from);
            return Err(busy(e));
        }
    } else {
        crate::platform::rename_with_retry(&from, &to)
            .map_err(busy)
            .with_context(|| format!("renaming {}", from.display()))?;
    }
    conn.execute(
        "UPDATE galleries SET path=?2, folder_name=?3 WHERE id=?1",
        params![gallery_id, new_rel, new_name],
    )?;
    // The title and name-derived tags follow, as after a rename found by a scan; a gallery
    // linked to a site keeps showing the site's title, unless the user typed the new name.
    let (title, linked, source): (String, bool, i64) = conn.query_row(
        "SELECT display_title, source_url IS NOT NULL, title_source FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    crate::meta::apply_import(conn, gallery_id, &new_name, &[], false)?;
    if linked && keep_site_title {
        conn.execute(
            "UPDATE galleries SET display_title=?2 WHERE id=?1",
            params![gallery_id, title],
        )?;
    } else if !keep_site_title && source != TITLE_TYPED {
        // Renamed by hand to fix the name: the title read from it stays, even on a linked
        // gallery whose site title would otherwise come back with the next lookup (kept as
        // TITLE_FROM_RENAME, so the next rename by hand changes it again; one typed stays).
        let from_name = crate::meta::default_title(&new_name);
        let kept = if linked { TITLE_FROM_RENAME } else { 0 };
        conn.execute(
            "UPDATE galleries SET display_title=?2, title_source=?3 WHERE id=?1",
            params![gallery_id, from_name, kept],
        )?;
    }
    // A download saved as this file is shown under its new name.
    let (old_abs, new_abs) = (from.display().to_string(), to.display().to_string());
    conn.execute(
        "UPDATE downloads SET dest=?2 WHERE dest=?1",
        params![old_abs, new_abs],
    )?;
    crate::log::info("library", format!("Renamed {old_abs} to {new_name}"));
    Ok(new_name)
}

/// Where a bulk rename takes each gallery's new name from. A naming template built
/// from the tags would be another kind here: `stem_for` is all it has to answer.
#[derive(Clone, Debug, PartialEq)]
pub enum NameSource {
    /// The title shown in the library, when it is not just read from the name: a
    /// site's title (E-Hentai's is a full name, "(C99) [Circle (Artist)] Title [English]"),
    /// or one set by hand.
    ShownTitle,
    /// A naming template ([`crate::meta::fill_parts`]), filled per gallery by [`gallery_parts`].
    Template(String),
}

/// The template a new user starts with: E-Hentai's naming convention.
pub const DEFAULT_TEMPLATE: &str =
    "({event}) [{circle} ({artist})] {title} ({parody}) [{language}] {extras}";

/// The naming template last used (kept in the settings).
pub fn saved_template(conn: &Connection) -> String {
    crate::db::get_setting(conn, "rename_template")
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_TEMPLATE.to_string())
}

pub fn save_template(conn: &Connection, template: &str) -> Result<()> {
    crate::db::set_setting(conn, "rename_template", template.trim())?;
    Ok(())
}

/// "mizuno kai" → "Mizuno Kai": tags are kept lowercase, names are not written so.
fn capitalized(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Language tags that say how, not which, and Japanese, which names leave out.
const NOT_WRITTEN_LANGUAGES: &[&str] = &[
    "translated",
    "rewrite",
    "speechless",
    "text cleaned",
    "japanese",
];
/// Parody tags names leave out.
const NOT_WRITTEN_PARODIES: &[&str] = &["original", "original work"];

/// The parts a template is filled with, for one gallery. Each comes first from the
/// name as already written (the title shown, then the file's name), which keeps the
/// writing ("Mizuno Kai", not "mizuno kai") and the parts no tag holds (the event,
/// a translation group, "[Digital]"); the tags fill in what both lack: artist,
/// circle (group), parody and language.
pub fn gallery_parts(conn: &Connection, gallery_id: i64) -> Result<crate::meta::NameParts> {
    let (shown, folder): (String, String) = conn.query_row(
        "SELECT display_title, folder_name FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let tags: Vec<(String, String)> = crate::tags::for_gallery(conn, gallery_id)?
        .into_iter()
        .map(|t| (t.namespace, t.name))
        .collect();
    Ok(parts_with_tags(&shown, &folder, &tags))
}

/// As [`gallery_parts`], from the names and (namespace, name) tags themselves: a
/// download names itself so from its title and the tags its site gave.
pub fn parts_with_tags(
    shown: &str,
    folder: &str,
    tags: &[(String, String)],
) -> crate::meta::NameParts {
    use crate::meta::name_parts;
    // "[Name]" alone reads as the artist; when the tags say that name is a circle
    // (a group tag, and no artist tag), it is the circle.
    let has = |ns: &str, name: &str| {
        tags.iter()
            .any(|(n, t)| n == ns && t.eq_ignore_ascii_case(name.trim()))
    };
    let settle = |mut p: crate::meta::NameParts| {
        if let (None, Some(m)) = (&p.circle, &p.artist) {
            if has("group", m) && !has("artist", m) {
                p.circle = p.artist.take();
            }
        }
        p
    };
    let (a, b) = (settle(name_parts(shown)), settle(name_parts(folder)));
    let tagged = |ns: &str, skip: &[&str]| -> Option<String> {
        let names: Vec<String> = tags
            .iter()
            .filter(|(n, t)| n == ns && !skip.contains(&t.as_str()))
            .map(|(_, t)| capitalized(t))
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    // A language already written in the name, somewhere the name's parts miss it
    // ("… [English] + Extra chapter"), is not written twice.
    let written = |l: &String| {
        let lower = |s: &str| s.to_lowercase();
        let l = lower(l);
        [shown, folder]
            .iter()
            .any(|n| lower(n).contains(&format!("[{l}]")) || lower(n).contains(&format!("({l})")))
    };
    let first_language = || {
        tags.iter()
            .find(|(n, t)| n == "language" && !NOT_WRITTEN_LANGUAGES.contains(&t.as_str()))
            .map(|(_, t)| capitalized(t))
            .filter(|l| !written(l))
    };
    let mut circle = a.circle.or(b.circle).or_else(|| tagged("group", &[]));
    let artist = a.artist.or(b.artist).or_else(|| tagged("artist", &[]));
    // One name that is both the group and the artist is written once: "[Name]".
    if circle
        .as_ref()
        .zip(artist.as_ref())
        .is_some_and(|(c, a)| c.eq_ignore_ascii_case(a))
    {
        circle = None;
    }
    crate::meta::NameParts {
        event: a.event.or(b.event),
        circle,
        artist,
        title: if a.title.trim().is_empty() {
            b.title
        } else {
            a.title
        },
        parody: a
            .parody
            .or(b.parody)
            .or_else(|| tagged("parody", NOT_WRITTEN_PARODIES)),
        language: a.language.or(b.language).or_else(first_language),
        extras: if a.extras.is_empty() {
            b.extras
        } else {
            a.extras
        },
    }
}

impl NameSource {
    pub fn label(&self) -> &'static str {
        match self {
            NameSource::ShownTitle => "The title shown (from the site, or set by you)",
            NameSource::Template(_) => "A naming template, filled from the names and tags",
        }
    }

    /// The new name (without extension) for a gallery, or why it is left alone.
    fn stem_for(
        &self,
        conn: &Connection,
        gallery_id: i64,
    ) -> Result<std::result::Result<String, String>> {
        match self {
            NameSource::ShownTitle => {
                let (title, by_hand, linked): (String, bool, bool) =
                    conn.query_row("SELECT display_title, title_source<>0, source_url IS NOT NULL FROM galleries WHERE id=?1", [gallery_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                Ok(if !(linked || by_hand) {
                    Err("no site title: not linked to a site, and no title set by hand".into())
                } else if title.trim().is_empty() {
                    Err("its title is empty".into())
                } else {
                    Ok(title)
                })
            }
            NameSource::Template(template) => {
                let parts = gallery_parts(conn, gallery_id)?;
                if parts.title.trim().is_empty() {
                    return Ok(Err("no title to put in the template".into()));
                }
                let folder: String = conn.query_row(
                    "SELECT folder_name FROM galleries WHERE id=?1",
                    [gallery_id],
                    |r| r.get(0),
                )?;
                Ok(Ok(crate::meta::fill_parts(template, &parts, &folder)))
            }
        }
    }
}

/// One gallery in a bulk rename: its name now, and the new one (with extension) or why not.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    pub gallery_id: i64,
    pub old: String,
    pub new: std::result::Result<String, String>,
}

/// What each gallery would be renamed to, checked before anything changes: names
/// already taken on disk, or by another gallery in this batch, are left alone.
pub fn propose(conn: &Connection, ids: &[i64], source: &NameSource) -> Result<Vec<Proposal>> {
    let mut out = Vec::new();
    // New paths in this batch (lowercase: Windows does not tell case apart).
    let mut claimed: std::collections::HashSet<(i64, String)> = std::collections::HashSet::new();
    for &id in ids {
        let row: Option<(String, String, i64, String)> = conn
            .query_row(
                &format!("SELECT {}, g.path, g.kind, g.folder_name FROM galleries g JOIN roots r ON r.id=g.root_id WHERE g.id=?1", crate::db::ROOT_PATH),
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((root, rel, kind, old)) = row else {
            continue;
        };
        let new = match source.stem_for(conn, id)? {
            Err(why) => Err(why),
            Ok(stem) => {
                let stem = safe_file_name(&stem);
                let name = format!("{stem}{}", extension(kind, &old));
                let parent = rel.rsplit_once('/').map_or("", |(p, _)| p);
                let new_rel = if parent.is_empty() {
                    name.clone()
                } else {
                    format!("{parent}/{name}")
                };
                let root_id: i64 =
                    conn.query_row("SELECT root_id FROM galleries WHERE id=?1", [id], |r| {
                        r.get(0)
                    })?;
                let case_only = name.to_lowercase() == old.to_lowercase();
                if stem.is_empty() {
                    Err("the new name would be empty".into())
                } else if name == old {
                    Err("already named so".into())
                } else if !claimed.insert((root_id, new_rel.to_lowercase())) {
                    Err(format!("another gallery here would also be called {name}"))
                } else if !case_only && abs_path(Path::new(&root), &new_rel).exists() {
                    Err(format!("there is already something called {name} there"))
                } else {
                    Ok(name)
                }
            }
        };
        out.push(Proposal {
            gallery_id: id,
            old,
            new,
        });
    }
    Ok(out)
}

/// What a bulk rename (or its undoing) did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BulkOutcome {
    pub batch: i64,
    pub renamed: usize,
    /// (name, why) for the ones that could not be renamed.
    pub failed: Vec<(String, String)>,
}

fn stem_of(name: &str, kind: i64) -> String {
    name[..name.len() - extension(kind, name).len()].to_string()
}

/// Rename the galleries that have a new name, each kept in the rename log under one
/// batch number, so the batch can be undone.
pub fn apply(conn: &Connection, proposals: &[Proposal]) -> Result<BulkOutcome> {
    let batch: i64 = conn.query_row(
        "SELECT COALESCE(MAX(batch), 0) + 1 FROM rename_log",
        [],
        |r| r.get(0),
    )?;
    let mut out = BulkOutcome {
        batch,
        ..Default::default()
    };
    for p in proposals {
        let Ok(new) = &p.new else { continue };
        let kind: i64 = conn.query_row(
            "SELECT kind FROM galleries WHERE id=?1",
            [p.gallery_id],
            |r| r.get(0),
        )?;
        match rename_gallery(conn, p.gallery_id, &stem_of(new, kind)) {
            Ok(done) => {
                conn.execute(
                    "INSERT INTO rename_log(batch, gallery_id, old_name, new_name, at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![batch, p.gallery_id, p.old, done, crate::now_ms()],
                )?;
                out.renamed += 1;
            }
            Err(e) => out.failed.push((p.old.clone(), format!("{e:#}"))),
        }
    }
    crate::log::info(
        "library",
        format!(
            "Bulk rename {batch}: {} renamed, {} could not be",
            out.renamed,
            out.failed.len()
        ),
    );
    Ok(out)
}

/// The latest bulk rename not undone yet: (batch, galleries, when).
pub fn last_batch(conn: &Connection) -> Result<Option<(i64, i64, i64)>> {
    Ok(conn
        .query_row(
            "SELECT batch, COUNT(*), MAX(at) FROM rename_log WHERE undone=0 GROUP BY batch ORDER BY batch DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

/// Put a bulk rename's galleries back to their old names. One renamed again since
/// (its name is not what the batch gave it) is left as it is.
pub fn undo_batch(conn: &Connection, batch: i64) -> Result<BulkOutcome> {
    let rows: Vec<(i64, String, String)> = {
        let mut st = conn.prepare(
            "SELECT gallery_id, old_name, new_name FROM rename_log WHERE batch=?1 AND undone=0",
        )?;
        let rows = st.query_map([batch], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut out = BulkOutcome {
        batch,
        ..Default::default()
    };
    for (id, old, new) in rows {
        let now: Option<(String, i64)> = conn
            .query_row(
                "SELECT folder_name, kind FROM galleries WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match now {
            Some((name, kind)) if name == new => {
                match rename_gallery(conn, id, &stem_of(&old, kind)) {
                    Ok(_) => out.renamed += 1,
                    Err(e) => {
                        out.failed.push((new.clone(), format!("{e:#}")));
                        continue;
                    }
                }
            }
            Some(_) => out
                .failed
                .push((new.clone(), "renamed again since: left as it is".into())),
            None => out
                .failed
                .push((new.clone(), "no longer in the library".into())),
        }
        conn.execute(
            "UPDATE rename_log SET undone=1 WHERE batch=?1 AND gallery_id=?2",
            params![batch, id],
        )?;
    }
    crate::log::info(
        "library",
        format!(
            "Undid bulk rename {batch}: {} put back, {} not",
            out.renamed,
            out.failed.len()
        ),
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn galleries_are_renamed_to_their_titles_in_bulk_and_the_batch_undone() {
        let dir = std::env::temp_dir().join(format!("peh-bulk-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::db::open_in_memory().unwrap();
        let root = crate::db::add_root(
            &conn,
            "lib",
            &dir.display().to_string(),
            crate::db::RootRole::Library,
        )
        .unwrap();
        // (file, title shown, linked to a site)
        let galleries = [
            ("a1b2c3.zip", "[Circle (Artist)] Some Title [English]", true),
            ("unlinked.zip", "unlinked", false),
            ("Twin one.zip", "Same Name", true),
            ("Twin two.zip", "Same Name", true),
            ("Already.zip", "Already", true),
        ];
        let mut ids = Vec::new();
        for (file, title, linked) in galleries {
            std::fs::write(dir.join(file), b"PK").unwrap();
            conn.execute(
                "INSERT INTO galleries(root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at, source_url)
                 VALUES (?1, ?2, 1, ?2, ?3, ?2, 1, 2, 0, 0, ?4)",
                params![root, file, title, linked.then_some("https://e-hentai.org/g/1/a/")],
            )
            .unwrap();
            ids.push(conn.last_insert_rowid());
        }
        let plan = propose(&conn, &ids, &NameSource::ShownTitle).unwrap();
        let new: Vec<std::result::Result<&str, &str>> = plan
            .iter()
            .map(|p| {
                p.new
                    .as_deref()
                    .map_err(|e| e.split(':').next().unwrap_or(e))
            })
            .collect();
        assert_eq!(new[0], Ok("[Circle (Artist)] Some Title [English].zip"));
        assert_eq!(new[1], Err("no site title"));
        assert_eq!(new[2], Ok("Same Name.zip"));
        assert!(
            new[3].is_err(),
            "the second of two with one name is left alone"
        );
        assert_eq!(new[4], Err("already named so"));

        let done = apply(&conn, &plan).unwrap();
        assert_eq!((done.renamed, done.failed.len()), (2, 0));
        assert!(dir
            .join("[Circle (Artist)] Some Title [English].zip")
            .exists());
        // The site's title stays shown after the rename.
        let title: String = conn
            .query_row(
                "SELECT display_title FROM galleries WHERE id=?1",
                [ids[0]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "[Circle (Artist)] Some Title [English]");
        assert_eq!(
            last_batch(&conn).unwrap().map(|b| (b.0, b.1)),
            Some((done.batch, 2))
        );

        let undone = undo_batch(&conn, done.batch).unwrap();
        assert_eq!(undone.renamed, 2);
        assert!(dir.join("a1b2c3.zip").exists() && dir.join("Twin one.zip").exists());
        assert_eq!(last_batch(&conn).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_template_is_filled_from_the_written_name_first_and_the_tags_after() {
        let conn = crate::db::open_in_memory().unwrap();
        let root = crate::db::add_root(&conn, "lib", "x", crate::db::RootRole::Library).unwrap();
        let add = |folder: &str, title: &str, tags: &[(&str, &str)]| -> i64 {
            conn.execute(
                "INSERT INTO galleries(root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
                 VALUES (?1, ?2, 1, ?2, ?3, ?2, 1, 2, 0, 0)",
                params![root, folder, title],
            )
            .unwrap();
            let id = conn.last_insert_rowid();
            for (ns, n) in tags {
                crate::tags::add(&conn, id, ns, n, crate::tags::SOURCE_IMPORTED).unwrap();
            }
            id
        };
        let t = NameSource::Template(DEFAULT_TEMPLATE.to_string());
        // A bare download: everything but the title comes from the tags, written as names are.
        let a = add(
            "Don't Drift Off.zip",
            "Don’t Drift Off! I’m Only the Ferry Keeper!",
            &[
                ("artist", "mizuno kai"),
                ("language", "english"),
                ("language", "translated"),
                ("parody", "original"),
            ],
        );
        // A name with an event, a circle and extras: those are kept; the artist comes from the tags.
        let b = add(
            "(C99) [Some Circle] The Title [Digital].zip",
            "The Title",
            &[("artist", "someone"), ("group", "some circle")],
        );
        let plan = propose(&conn, &[a, b], &t).unwrap();
        assert_eq!(
            plan[0].new.as_deref(),
            Ok("[Mizuno Kai] Don’t Drift Off! I’m Only the Ferry Keeper! [English].zip")
        );
        assert_eq!(
            plan[1].new.as_deref(),
            Ok("(C99) [Some Circle (Someone)] The Title [Digital].zip")
        );
        // A template of one's own.
        let mine = NameSource::Template("{artist} - {title}".into());
        assert_eq!(
            propose(&conn, &[a], &mine).unwrap()[0].new.as_deref(),
            Ok("Mizuno Kai - Don’t Drift Off! I’m Only the Ferry Keeper!.zip")
        );
    }

    #[test]
    fn names_windows_refuses_are_made_safe() {
        assert_eq!(safe_file_name("A: B | C?  "), "A： B ｜ C？");
        assert_eq!(safe_file_name("Ends with a dot."), "Ends with a dot");
    }

    #[test]
    fn a_gallery_is_renamed_on_disk_and_in_the_library() {
        let dir = std::env::temp_dir().join(format!("peh-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/Old Name.zip"), b"PK").unwrap();
        std::fs::write(dir.join("sub/Taken.zip"), b"PK").unwrap();
        let conn = crate::db::open_in_memory().unwrap();
        let root = crate::db::add_root(
            &conn,
            "lib",
            &dir.display().to_string(),
            crate::db::RootRole::Library,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO galleries(root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
             VALUES (?1, 'sub/Old Name.zip', 1, 'Old Name.zip', 'Old Name', 'fp', 1, 2, 0, 0)",
            [root],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        assert_eq!(current_stem(&conn, id).unwrap(), "Old Name");
        // Taken: refused, nothing changes.
        assert!(rename_gallery(&conn, id, "Taken").is_err());
        assert!(dir.join("sub/Old Name.zip").exists());

        assert_eq!(
            rename_gallery(&conn, id, "[Artist] New: Title [English]").unwrap(),
            "[Artist] New： Title [English].zip"
        );
        assert!(dir.join("sub/[Artist] New： Title [English].zip").exists());
        let (path, title): (String, String) = conn
            .query_row(
                "SELECT path, display_title FROM galleries WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(path, "sub/[Artist] New： Title [English].zip");
        assert_eq!(title, "New： Title");
        let tags: Vec<String> = crate::tags::for_gallery(&conn, id)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect();
        assert!(tags.contains(&"artist:artist".to_string()), "{tags:?}");

        // Only the case changes.
        rename_gallery(&conn, id, "[ARTIST] New： Title [English]").unwrap();
        assert!(std::fs::read_dir(dir.join("sub")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("[ARTIST]")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_typed_by_hand_gives_a_linked_gallery_its_title_but_not_one_set_by_hand() {
        let dir = std::env::temp_dir().join(format!("peh-rename-hand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::db::open_in_memory().unwrap();
        let root = crate::db::add_root(
            &conn,
            "lib",
            &dir.display().to_string(),
            crate::db::RootRole::Library,
        )
        .unwrap();
        let mut ids = Vec::new();
        for (file, source) in [("Site Name.zip", 0), ("Mine.zip", 1)] {
            std::fs::write(dir.join(file), b"PK").unwrap();
            conn.execute(
                "INSERT INTO galleries(root_id, path, kind, folder_name, display_title, title_source, fingerprint, page_count, size_bytes, mtime, added_at, source_url)
                 VALUES (?1, ?2, 1, ?2, 'Garden Walk Broken', ?3, ?2, 1, 2, 0, 0, 'https://e-hentai.org/g/1/a/')",
                params![root, file, source],
            )
            .unwrap();
            ids.push(conn.last_insert_rowid());
        }
        let title = |id: i64| -> String {
            conn.query_row(
                "SELECT display_title FROM galleries WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        // Renamed by something else (a batch, a download): the site's title stays.
        rename_gallery(&conn, ids[0], "[Sample Circle] Garden Walk [English]").unwrap();
        assert_eq!(title(ids[0]), "Garden Walk Broken");
        // Typed by the user: the title follows the new name.
        rename_by_hand(
            &conn,
            ids[0],
            "[Sample Circle] Garden Walk Mended [English]",
        )
        .unwrap();
        assert_eq!(title(ids[0]), "Garden Walk Mended");
        // and stays when the site's title would come back (kept as from a rename) ...
        let source: i64 = conn
            .query_row(
                "SELECT title_source FROM galleries WHERE id=?1",
                [ids[0]],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(source, TITLE_FROM_RENAME);
        rename_gallery(&conn, ids[0], "[Sample Circle] Garden Walk Batch [English]").unwrap();
        assert_eq!(title(ids[0]), "Garden Walk Mended");
        // ... but the next rename by hand changes it again.
        rename_by_hand(
            &conn,
            ids[0],
            "[Sample Circle] Garden Walk Chapter 6 [English]",
        )
        .unwrap();
        assert_eq!(title(ids[0]), "Garden Walk Chapter 6");
        // A title set by hand stays whatever the name.
        rename_by_hand(&conn, ids[1], "[Sample Circle] Other Name [English]").unwrap();
        assert_eq!(title(ids[1]), "Garden Walk Broken");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
