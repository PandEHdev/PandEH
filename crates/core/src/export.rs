//! Getting metadata out of (and back into) the database.
//!
//! - Library export: one JSON file with every gallery's metadata, keyed by
//!   fingerprint and folder name. Re-importable on another machine; also the
//!   scheduled backup.
//! - Export with metadata: a copy of selected galleries, as a folder or .cbz,
//!   with `ComicInfo.xml` and `info.json` included. Originals are not touched.

use crate::{collections, styles, tags};
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn export_library(conn: &Connection) -> Result<Value> {
    export_library_for(conn, None)
}

/// The same, for some galleries only (collections keep just those members).
pub fn export_library_for(conn: &Connection, only: Option<&[i64]>) -> Result<Value> {
    let only: Option<std::collections::HashSet<i64>> =
        only.map(|ids| ids.iter().copied().collect());
    let mut galleries = Vec::new();
    let mut st = conn.prepare(
        "SELECT id, fingerprint, folder_name, display_title, title_source, favorite, rating, last_page, last_read_at,
                read_count, finished, source_url, added_at, page_count, user_comment FROM galleries ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        if only.as_ref().is_some_and(|o| !o.contains(&id)) {
            continue;
        }
        let tag_list: Vec<Value> = tags::for_gallery(conn, id)?
            .into_iter()
            .map(|t| json!({"namespace": t.namespace, "name": t.name, "user": t.source == tags::SOURCE_USER}))
            .collect();
        // The gallery number and token of E-Hentai / ExHentai links spelled out, for other programs.
        let sources: Vec<Value> = crate::db::sources(conn, id)?
            .into_iter()
            .map(|(url, site)| match crate::chain::gallery_ids(&url) {
                Some((gid, token)) => json!({"url": url, "site": site, "gid": gid, "token": token}),
                None => json!({"url": url, "site": site}),
            })
            .collect();
        let versions = crate::chain::export_json(conn, id)?;
        galleries.push(json!({
            "fingerprint": r.get::<_, String>(1)?,
            "folder_name": r.get::<_, String>(2)?,
            "title": r.get::<_, String>(3)?,
            "title_edited": r.get::<_, i64>(4)? != 0,
            "favorite": r.get::<_, i64>(5)? != 0,
            "rating": r.get::<_, f64>(6)?,
            "last_page": r.get::<_, i64>(7)?,
            "last_read_at": r.get::<_, Option<i64>>(8)?,
            "read_count": r.get::<_, i64>(9)?,
            "finished": r.get::<_, i64>(10)? != 0,
            "source_url": r.get::<_, Option<String>>(11)?,
            "added_at": r.get::<_, i64>(12)?,
            "page_count": r.get::<_, i64>(13)?,
            "comment": r.get::<_, String>(14)?,
            "tags": tag_list,
            "sources": sources,
            "versions": versions,
        }));
    }
    let mut cols = Vec::new();
    for c in collections::list(conn)? {
        let mut st = conn.prepare(
            "SELECT g.fingerprint, g.id FROM collection_items ci JOIN galleries g ON g.id=ci.gallery_id WHERE ci.collection_id=?1 ORDER BY ci.position",
        )?;
        let rows: Vec<(String, i64)> = st
            .query_map([c.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let items: Vec<String> = rows
            .into_iter()
            .filter(|(_, id)| only.as_ref().is_none_or(|o| o.contains(id)))
            .map(|(fp, _)| fp)
            .collect();
        if only.is_some() && items.is_empty() {
            continue;
        }
        cols.push(json!({"name": c.name, "items": items}));
    }
    // Gallery groups, each its copies' fingerprints with the one that opens first.
    let mut groups = Vec::new();
    for g in crate::groups::list(conn)? {
        let mut items = Vec::new();
        for id in g.ids() {
            if only.as_ref().is_none_or(|o| o.contains(&id)) {
                items.push(conn.query_row(
                    "SELECT fingerprint FROM galleries WHERE id=?1",
                    [id],
                    |r| r.get::<_, String>(0),
                )?);
            }
        }
        if items.len() > 1 {
            groups.push(json!({"own_order": g.own_order, "items": items}));
        }
    }
    let searches: Vec<Value> = tags::saved_searches(conn)?
        .into_iter()
        .map(|s| json!({"name": s.name, "query": s.query}))
        .collect();
    let mut doc = json!({
        "format": FORMAT,
        "version": 1,
        "exported_at": crate::now_ms(),
        "galleries": galleries,
        "collections": cols,
        "groups": groups,
        "saved_searches": searches,
    });
    // The whole library also carries its folders, settings and tag highlights, for setting up
    // another computer.
    if only.is_none() {
        let folders: Vec<Value> = crate::db::list_roots(conn)?
            .into_iter()
            .map(|r| json!({"name": r.name, "path": r.path, "role": r.role.as_str()}))
            .collect();
        let mut settings = serde_json::Map::new();
        let mut st = conn.prepare("SELECT key, value FROM settings ORDER BY key")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let key: String = r.get(0)?;
            if carried_setting(&key) {
                settings.insert(key, Value::String(r.get(1)?));
            }
        }
        doc["folders"] = Value::Array(folders);
        doc["settings"] = Value::Object(settings);
        doc["tag_highlights"] = highlights(conn)?;
    }
    Ok(doc)
}

/// Every tagset with its tags, as in Tag highlights.
fn highlights(conn: &Connection) -> Result<Value> {
    let mut sets = Vec::new();
    for set in styles::tagsets(conn)? {
        let tags: Vec<Value> = styles::styles(conn, set.id)?
            .into_iter()
            .map(|s| {
                json!({"namespace": s.namespace, "name": s.name, "color": s.color,
                    "weight": s.weight, "hidden": s.hidden, "watched": s.watched})
            })
            .collect();
        sets.push(
            json!({"name": set.name, "enabled": set.enabled, "color": set.color, "tags": tags}),
        );
    }
    Ok(Value::Array(sets))
}

/// Tag highlights from an export. A tagset that isn't here, or that nobody has changed, comes
/// in as it was; one in use here only gets the tags it lacks.
fn merge_highlights(conn: &Connection, doc: &Value) -> Result<()> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    for set in list(&doc["tag_highlights"]) {
        let Some(name) = set["name"].as_str().filter(|n| !n.trim().is_empty()) else {
            continue;
        };
        let id = styles::create_tagset(conn, name)?;
        let here = styles::styles(conn, id)?;
        let mut have: std::collections::HashSet<String> = here.iter().map(|s| s.label()).collect();
        // A new library's own tagset lists the categories, each in its usual color.
        if here.iter().all(styles::is_usual_category) {
            for s in &here {
                styles::delete_style(conn, id, s.tag_id)?;
            }
            have.clear();
            let (on, color) = (set["enabled"].as_bool(), set["color"].as_str());
            styles::update_tagset(conn, id, name, on.unwrap_or(true), color.unwrap_or(""))?;
        }
        for t in list(&set["tags"]) {
            let (ns, tag) = (t["namespace"].as_str(), t["name"].as_str());
            let label = tags::label(ns.unwrap_or(""), tag.unwrap_or(""));
            if tag.is_none_or(|t| t.trim().is_empty()) || !have.insert(label.clone()) {
                continue;
            }
            let flag = |k: &str| t[k].as_bool().unwrap_or(false);
            let color = t["color"].as_str().unwrap_or("");
            let weight = t["weight"].as_i64().unwrap_or(10);
            styles::set_style(conn, id, &label, color, weight, flag("hidden"))?;
            if flag("watched") {
                let (ns, tag) = tags::split(&label);
                let tag_id = conn.query_row(
                    "SELECT id FROM tags WHERE namespace=?1 AND name=?2",
                    params![ns, tag],
                    |r| r.get(0),
                )?;
                styles::set_watched(conn, id, tag_id, true)?;
            }
        }
    }
    Ok(())
}

/// Settings a library export takes to another computer: preferences only. Not secrets (the
/// browser companion's key, the lock password), not this computer's own (window places, the
/// graphics card, the browser program), not running state (image limit counts, a lookup
/// left running), and not the move destination (a folder number here). Of downloading newer
/// versions by itself, the limits and choices but not whether it is on: it spends GP, so it is
/// turned on again on each computer.
const CARRIED_SETTINGS: &[&str] = &[
    "anim_browser_timing",
    "anim_speed",
    "backup_days",
    "bindings",
    "blur",
    "cache_gb",
    "click_turns",
    "companion_enabled",
    "companion_port",
    "details",
    "download_at_once",
    "download_cbz",
    "download_dir",
    "download_image_ceiling",
    "download_image_gap",
    "download_image_originals",
    "download_template",
    "fit_mode",
    "group_ranking",
    "hide_sidebar",
    "ignore_sizes",
    "lookup_auto_covers",
    "lookup_comments",
    "lookup_cover_search",
    "lookup_enabled",
    "lookup_fav_notes",
    "lookup_languages",
    "lookup_maker_search",
    "lookup_search_in",
    "lookup_sites",
    "lookup_update_check",
    "mode",
    "move_finished",
    "newer_day_limit",
    "newer_day_mb",
    "newer_free_only",
    "newer_free_week",
    "newer_gallery_limit",
    "newer_way",
    "pack_format",
    "prefetch_inbox",
    "progress_bar",
    "quick_jump",
    "random",
    "remember_place",
    "rename_template",
    "rescan_minutes",
    "resume_downloads",
    "resume_lookup",
    "rtl",
    "scale_filter",
    "scaled_decode",
    "share_trash_folder",
    "show_hidden",
    "show_grouped",
    "show_hidden_galleries",
    "skip_marked",
    "skip_pages",
    "slideshow_secs",
    "sort",
    "sort_desc",
    "strip",
    "text_bump",
    "tile_w",
    "title_parts",
    "undo_keep",
    "upscale_denoise",
    "upscale_keep",
    "upscale_mb",
    "upscale_timeout",
    "upscale_tta",
    "upscale_visible_only",
    "upscaler",
    "versions_by_content",
    "view",
];

/// Whether a setting goes with a library export (each lookup site's pace included).
pub fn carried_setting(key: &str) -> bool {
    let base = key.split_once(':').map_or(key, |(b, _)| b);
    CARRIED_SETTINGS.contains(&key)
        || [
            "lookup_search_ms",
            "lookup_api_ms",
            "lookup_cap",
            "lookup_cap_on",
        ]
        .contains(&base)
}

pub fn export_library_to(conn: &Connection, path: &Path) -> Result<usize> {
    export_library_for_to(conn, None, path)
}

pub fn export_library_for_to(
    conn: &Connection,
    only: Option<&[i64]>,
    path: &Path,
) -> Result<usize> {
    let doc = export_library_for(conn, only)?;
    let n = doc["galleries"].as_array().map_or(0, Vec::len);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(&doc)?;
    let tmp = crate::platform::temp_beside(path);
    let written = std::fs::write(&tmp, bytes)
        .and_then(|()| crate::platform::sync_file(&tmp))
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(n)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub matched: usize,
    pub unmatched: usize,
}

/// What marks an export file as one.
const FORMAT: &str = "pandeh-library";

fn is_export(doc: &Value) -> bool {
    doc["format"] == FORMAT
}

/// Merge an exported library into this database. Galleries are matched by
/// fingerprint, then by folder name. Nothing is removed: favorites, ratings,
/// tags, progress, collections and tag highlights are added to what is already there.
pub fn import_library(conn: &mut Connection, doc: &Value) -> Result<ImportReport> {
    merge(conn, doc).map(|(report, _)| report)
}

/// The import itself, also giving back the galleries not found here (each as in the file).
fn merge(conn: &mut Connection, doc: &Value) -> Result<(ImportReport, Vec<Value>)> {
    anyhow::ensure!(is_export(doc), "not a PandEH library export");
    let tx = conn.transaction()?;
    let mut report = ImportReport::default();
    let mut unmatched = Vec::new();
    let find = |tx: &Connection, g: &Value| -> Option<i64> {
        let by = |sql: &str, key: &str| tx.query_row(sql, [g[key].as_str()?], |r| r.get(0)).ok();
        by(
            "SELECT id FROM galleries WHERE fingerprint=?1 ORDER BY missing LIMIT 1",
            "fingerprint",
        )
        .or_else(|| {
            by(
                "SELECT id FROM galleries WHERE folder_name=?1 ORDER BY missing LIMIT 1",
                "folder_name",
            )
        })
    };
    for g in doc["galleries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let Some(id) = find(&tx, g) else {
            report.unmatched += 1;
            unmatched.push(g.clone());
            continue;
        };
        report.matched += 1;
        tx.execute(
            "UPDATE galleries SET favorite=MAX(favorite, ?2), rating=CASE WHEN ?3>0 THEN ?3 ELSE rating END,
                    read_count=MAX(read_count, ?4), finished=MAX(finished, ?5),
                    source_url=COALESCE(source_url, ?6) WHERE id=?1",
            params![
                id,
                g["favorite"].as_bool().unwrap_or(false),
                g["rating"].as_f64().map(tags::half_star).unwrap_or(0.0),
                g["read_count"].as_i64().unwrap_or(0),
                g["finished"].as_bool().unwrap_or(false),
                g["source_url"].as_str()
            ],
        )?;
        // A comment comes in where there is none here.
        if let Some(c) = g["comment"]
            .as_str()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            tx.execute(
                "UPDATE galleries SET user_comment=?2 WHERE id=?1 AND user_comment=''",
                params![id, c],
            )?;
        }
        // Progress: whichever side was read more recently wins.
        if let Some(at) = g["last_read_at"].as_i64() {
            tx.execute(
                "UPDATE galleries SET last_read_at=?2, last_page=MIN(?3, page_count - 1) WHERE id=?1 AND (last_read_at IS NULL OR last_read_at < ?2)",
                params![id, at, g["last_page"].as_i64().unwrap_or(0)],
            )?;
        }
        if g["title_edited"].as_bool().unwrap_or(false) {
            if let Some(title) = g["title"].as_str() {
                tx.execute(
                    "UPDATE galleries SET display_title=?2, title_source=1 WHERE id=?1",
                    params![id, title],
                )?;
            }
        }
        for s in g["sources"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            crate::db::add_source(
                &tx,
                id,
                s["url"].as_str().unwrap_or(""),
                s["site"].as_str().unwrap_or(""),
            )?;
        }
        if let Some(url) = g["source_url"].as_str() {
            crate::db::add_source(&tx, id, url, "")?;
        }
        for t in g["tags"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let source = if t["user"].as_bool().unwrap_or(true) {
                tags::SOURCE_USER
            } else {
                tags::SOURCE_IMPORTED
            };
            tags::add(
                &tx,
                id,
                t["namespace"].as_str().unwrap_or(""),
                t["name"].as_str().unwrap_or(""),
                source,
            )?;
        }
    }
    for c in doc["collections"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let Some(name) = c["name"].as_str() else {
            continue;
        };
        let cid = collections::create(&tx, name)?;
        let ids: Vec<i64> = c["items"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|fp| {
                tx.query_row(
                    "SELECT id FROM galleries WHERE fingerprint=?1 ORDER BY missing LIMIT 1",
                    [fp.as_str()?],
                    |r| r.get(0),
                )
                .ok()
            })
            .collect();
        collections::add(&tx, cid, &ids)?;
    }
    for g in doc["groups"].as_array().into_iter().flatten() {
        let fingerprints = g["items"].as_array().into_iter().flatten();
        let ids: Vec<i64> = fingerprints
            .filter_map(|fp| {
                tx.query_row(
                    "SELECT id FROM galleries WHERE fingerprint=?1 ORDER BY missing LIMIT 1",
                    [fp.as_str()?],
                    |r| r.get(0),
                )
                .ok()
            })
            .collect();
        crate::groups::import(&tx, &ids, g["own_order"] == true)?;
    }
    for s in doc["saved_searches"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        if let (Some(name), Some(query)) = (s["name"].as_str(), s["query"].as_str()) {
            tx.execute(
                "INSERT OR IGNORE INTO saved_searches(name, query) VALUES (?1, ?2)",
                params![name, query],
            )?;
        }
    }
    merge_highlights(&tx, doc)?;
    tx.commit()?;
    Ok((report, unmatched))
}

/// Galleries from a setup import not found yet, waiting for a scan to bring them in.
const WAITING_SETTING: &str = "import_waiting";

/// What setting up from a library export did.
#[derive(Debug, Default)]
pub struct SetupReport {
    pub galleries: ImportReport,
    pub folders_added: usize,
    /// Folders in the file that are not here (another drive letter, a share not reachable).
    pub folders_missing: Vec<String>,
    pub settings: usize,
}

/// Set this computer up from a library export: its library folders (those that exist here),
/// its settings, and its galleries' metadata. Galleries not found yet (no scan has run) wait,
/// and are brought in by the scans that find them (`apply_waiting`).
pub fn import_setup_from(conn: &mut Connection, path: &Path) -> Result<SetupReport> {
    let doc: Value =
        serde_json::from_slice(&std::fs::read(path)?).context("reading the export file")?;
    import_setup(conn, &doc)
}

pub fn import_setup(conn: &mut Connection, doc: &Value) -> Result<SetupReport> {
    anyhow::ensure!(is_export(doc), "not a PandEH library export");
    let mut out = SetupReport::default();
    let here: Vec<String> = crate::db::list_roots(conn)?
        .into_iter()
        .map(|r| r.path.to_lowercase())
        .collect();
    for f in doc["folders"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let (Some(name), Some(path)) = (f["name"].as_str(), f["path"].as_str()) else {
            continue;
        };
        if here.contains(&path.to_lowercase()) {
            continue;
        }
        if !Path::new(path).is_dir() {
            out.folders_missing.push(path.to_string());
            continue;
        }
        crate::db::add_root(
            conn,
            name,
            path,
            crate::db::RootRole::parse(f["role"].as_str().unwrap_or("")),
        )?;
        out.folders_added += 1;
    }
    for (key, value) in doc["settings"].as_object().into_iter().flatten() {
        if let (true, Some(value)) = (carried_setting(key), value.as_str()) {
            crate::db::set_setting(conn, key, value)?;
            out.settings += 1;
        }
    }
    let (report, unmatched) = merge(conn, doc)?;
    out.galleries = report;
    keep_waiting(conn, doc, unmatched)?;
    Ok(out)
}

/// Keep the galleries not found, with the collections they belong to.
fn keep_waiting(conn: &Connection, doc: &Value, unmatched: Vec<Value>) -> Result<()> {
    if unmatched.is_empty() {
        conn.execute("DELETE FROM settings WHERE key=?1", [WAITING_SETTING])?;
        return Ok(());
    }
    let fps: std::collections::HashSet<&str> = unmatched
        .iter()
        .filter_map(|g| g["fingerprint"].as_str())
        .collect();
    let cols: Vec<Value> = doc["collections"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let items: Vec<&Value> = c["items"]
                .as_array()?
                .iter()
                .filter(|fp| fp.as_str().is_some_and(|fp| fps.contains(fp)))
                .collect();
            (!items.is_empty()).then(|| json!({"name": c["name"], "items": items}))
        })
        .collect();
    let waiting =
        json!({"format": FORMAT, "version": 1, "galleries": unmatched, "collections": cols});
    crate::db::set_setting(conn, WAITING_SETTING, &waiting.to_string())
}

/// How many galleries from a setup import are still waiting to be found.
pub fn waiting_count(conn: &Connection) -> usize {
    crate::db::get_setting(conn, WAITING_SETTING)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|d| d["galleries"].as_array().map(Vec::len))
        .unwrap_or(0)
}

/// Stop waiting for them.
pub fn forget_waiting(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM settings WHERE key=?1", [WAITING_SETTING])?;
    Ok(())
}

/// After a scan: bring in the waiting galleries it found. Gives how many.
pub fn apply_waiting(conn: &mut Connection) -> Result<usize> {
    let Some(doc) = crate::db::get_setting(conn, WAITING_SETTING)
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    else {
        return Ok(0);
    };
    let (report, unmatched) = merge(conn, &doc)?;
    if report.matched > 0 {
        keep_waiting(conn, &doc, unmatched)?;
    }
    Ok(report.matched)
}

pub fn import_library_from(conn: &mut Connection, path: &Path) -> Result<ImportReport> {
    let doc: Value =
        serde_json::from_slice(&std::fs::read(path)?).context("reading the export file")?;
    import_library(conn, &doc)
}

/// The automatic backup, if one is due: in `chosen`, the user's folder, or in `standard`, the
/// data folder's own, when none is chosen or it can't be written (a share or drive that is
/// away), so that there is always one. Returns what to say, if anything, and whether the user
/// should know without asking.
pub fn back_up(
    conn: &Connection,
    chosen: Option<&Path>,
    standard: &Path,
    every_days: i64,
    keep: usize,
) -> (Option<String>, bool) {
    let saved = |p: PathBuf| format!("Backup saved: {}", p.display());
    let Some(dir) = chosen else {
        return match backup_if_due(conn, standard, every_days, keep) {
            Ok(done) => (done.map(saved), false),
            Err(e) => (Some(format!("The backup could not be saved: {e:#}")), true),
        };
    };
    let why = match backup_if_due(conn, dir, every_days, keep) {
        Ok(done) => return (done.map(saved), false),
        Err(e) => format!(
            "The backup could not be saved in {} ({e:#}).",
            dir.display()
        ),
    };
    match backup_if_due(conn, standard, every_days, keep) {
        Ok(Some(p)) => (Some(format!("{why} Saved instead: {}", p.display())), true),
        Ok(None) => (
            Some(format!(
                "{why} There is a recent one in {}.",
                standard.display()
            )),
            false,
        ),
        Err(e) => (Some(format!("{why} Nor in the data folder: {e:#}")), true),
    }
}

/// Days a backup's file name can hold (from 2024 on). The folder may be the user's own: a file of
/// theirs called library-2026.json is no backup, and never cleared away as an old one.
const FIRST_BACKUP_DAY: i64 = 19_723;

/// Scheduled backup: writes `library-<day>.json` into `dir` if the newest
/// backup is older than `every_days`, and keeps the latest `keep` files.
pub fn backup_if_due(
    conn: &Connection,
    dir: &Path,
    every_days: i64,
    keep: usize,
) -> Result<Option<PathBuf>> {
    let today = crate::query::today();
    let mut existing: Vec<(i64, PathBuf)> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let day = name
                        .strip_prefix("library-")?
                        .strip_suffix(".json")?
                        .parse()
                        .ok()
                        .filter(|d| (FIRST_BACKUP_DAY..=today).contains(d))?;
                    Some((day, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    existing.sort();
    if existing
        .last()
        .is_some_and(|(day, _)| today - day < every_days)
    {
        return Ok(None);
    }
    let path = dir.join(format!("library-{today}.json"));
    export_library_to(conn, &path)?;
    existing.push((today, path.clone()));
    while existing.len() > keep {
        let (_, old) = existing.remove(0);
        let _ = std::fs::remove_file(old);
    }
    Ok(Some(path))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `ComicInfo.xml` and `info.json` for one gallery, built from the database.
pub fn sidecars_for(conn: &Connection, gallery_id: i64) -> Result<(String, String)> {
    let (title, folder, pages, url, rating): (String, String, i64, Option<String>, f64) = conn.query_row(
        "SELECT display_title, folder_name, page_count, source_url, rating FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
    )?;
    let all = tags::for_gallery(conn, gallery_id)?;
    let of = |ns: &str| {
        all.iter()
            .filter(|t| t.namespace == ns)
            .map(|t| t.name.clone())
            .collect::<Vec<_>>()
    };
    let labels: Vec<String> = all.iter().map(|t| t.label()).collect();
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ComicInfo>\n");
    let mut field = |name: &str, value: String| {
        if !value.is_empty() {
            xml.push_str(&format!("  <{name}>{}</{name}>\n", xml_escape(&value)));
        }
    };
    field("Title", title.clone());
    field("Writer", of("artist").join(", "));
    field("Series", of("parody").join(", "));
    field("Characters", of("character").join(", "));
    field("Tags", labels.join(", "));
    field("PageCount", pages.to_string());
    field("Web", url.clone().unwrap_or_default());
    // The gallery number and token spelled out, for other programs.
    let ids = url.as_deref().and_then(crate::chain::gallery_ids);
    if let Some((gid, token)) = &ids {
        field("Notes", format!("gid {gid}, token {token}"));
    }
    xml.push_str("</ComicInfo>\n");
    let mut info = json!({"title": title, "folder_name": folder, "page_count": pages, "rating": rating, "url": url, "tags": labels});
    if let Some((gid, token)) = ids {
        info["gid"] = json!(gid);
        info["token"] = json!(token);
    }
    let versions = crate::chain::export_json(conn, gallery_id)?;
    if !versions.is_null() {
        info["versions"] = versions;
    }
    Ok((xml, serde_json::to_string_pretty(&info)?))
}

/// Copy a gallery to `dest` with its metadata, as a folder or a stored .cbz.
/// Returns what was written. The original is only read.
pub fn export_gallery(
    conn: &Connection,
    gallery_id: i64,
    root: &Path,
    dest: &Path,
    as_cbz: bool,
) -> Result<PathBuf> {
    let (rel, kind, folder): (String, i64, String) = conn.query_row(
        "SELECT path, kind, folder_name FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let name = crate::meta::default_title_stem(&folder);
    let pages = crate::query::pages(conn, gallery_id)?;
    let (xml, info) = sidecars_for(conn, gallery_id)?;
    std::fs::create_dir_all(dest)?;
    let read = |filename: &str| {
        crate::io::read_page(&crate::io::PageSource::new(root, &rel, kind, filename))
    };
    let base = |filename: &str| filename.rsplit('/').next().unwrap_or(filename).to_string();
    if as_cbz {
        let out = dest.join(format!("{name}.cbz"));
        anyhow::ensure!(!out.exists(), "{} already exists", out.display());
        let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&out)?));
        // Dated now (the pages may come from inside another archive, with no date of their own).
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(true)
            .last_modified_time(crate::pack::entry_time(None));
        for p in &pages {
            zip.start_file(base(&p.filename), opts)?;
            zip.write_all(&read(&p.filename)?)?;
        }
        zip.start_file("ComicInfo.xml", opts)?;
        zip.write_all(xml.as_bytes())?;
        zip.start_file("info.json", opts)?;
        zip.write_all(info.as_bytes())?;
        zip.finish()?.flush()?;
        Ok(out)
    } else {
        let out = dest.join(&name);
        anyhow::ensure!(!out.exists(), "{} already exists", out.display());
        std::fs::create_dir_all(&out)?;
        for p in &pages {
            std::fs::write(out.join(base(&p.filename)), read(&p.filename)?)?;
        }
        std::fs::write(out.join("ComicInfo.xml"), xml)?;
        std::fs::write(out.join("info.json"), info)?;
        Ok(out)
    }
}
