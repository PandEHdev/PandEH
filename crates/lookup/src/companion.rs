//! The browser companion: a userscript on E-Hentai/ExHentai (and Koakuma, chaika, HentaiNexus) gallery pages
//! sends what the page shows (link, titles, page count, tags) to PandEH
//! over a local connection. A gallery that is already here is linked at once;
//! one being downloaded is linked when a scan finds it. No request is made to
//! the site for any of it.
//!
//! The connection only listens on this computer (127.0.0.1) and every request
//! must carry the key from Settings. Nothing from the browser but the page's
//! gallery data is sent: no cookies.

use crate::{apply, recognise, title_score, Metadata, Provider};
use anyhow::Result;
use pandeh_core::log as L;
use pandeh_core::rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 47781;
/// The userscript, served with the port and key filled in.
const USERSCRIPT: &str = include_str!("../../../companion/pandeh.user.js");
/// Its icon in the userscript manager's list: in the script itself, so that it shows with PandEH
/// closed and nothing is fetched for it. 64 x 64, from the program's icon.ico.
const SCRIPT_ICON: &[u8] = include_bytes!("../../../companion/icon.png");
/// A gallery seen in the browser waits this long for its download to show up.
const PENDING_DAYS: i64 = 14;
/// Title agreement needed to link without asking.
const SURE: f64 = 0.92;

/// What the userscript read from a gallery page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sent {
    pub url: String,
    pub title: String,
    pub title_jpn: String,
    pub category: String,
    pub pages: i64,
    /// "namespace:name".
    pub tags: Vec<String>,
    pub thumb: String,
    /// The gallery this one is a newer version of (the page's "Parent:"), if any.
    pub parent: String,
    /// What the page says about the work: the uploader's first comment (E-Hentai), the
    /// site's description (HentaiNexus). Shown in the details panel.
    pub description: String,
    /// The page's average rating (E-Hentai's "Average: 4.53"), when it shows one.
    pub rating: Option<f64>,
    /// Your own rating on the site, in half stars, when you gave one.
    pub user_rating: Option<f64>,
    /// The page's "File Size" in bytes (from E-Hentai's "45.67 MiB", so to about a hundredth
    /// of a MiB), when it shows one.
    pub size: Option<i64>,
    /// The original gallery's page, when this site mirrors it (panda.chaika.moe keeps the
    /// E-Hentai link): linked too, and its copy here found by it.
    pub origin: String,
}

/// A title without a listing badge's word stuck to its front ("Likely[Artist] Title"):
/// companion scripts before 1.43 could read their own badge as part of a gallery page's
/// title. Only right before a bracket, which no title's first word is glued to.
pub fn without_badge(title: &str) -> String {
    for badge in ["In library", "Likely", "Newer version"] {
        if let Some(rest) = title
            .strip_prefix(badge)
            .filter(|r| r.starts_with(['[', '(']))
        {
            return rest.to_string();
        }
    }
    title.to_string()
}

impl Sent {
    pub fn from_json(v: &Value) -> Option<Sent> {
        let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
        let sent = Sent {
            url: s("url"),
            title: without_badge(&s("title")),
            title_jpn: without_badge(&s("title_jpn")),
            category: s("category"),
            pages: v["pages"]
                .as_i64()
                .or_else(|| v["pages"].as_str()?.trim().parse().ok())
                .unwrap_or(0),
            tags: v["tags"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|t| t.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            thumb: s("thumb"),
            parent: s("parent"),
            description: s("description"),
            rating: v["rating"]
                .as_f64()
                .filter(|r| (0.0..=5.0).contains(r) && *r > 0.0),
            user_rating: v["user_rating"]
                .as_f64()
                .filter(|r| (0.5..=5.0).contains(r)),
            size: v["size"].as_i64().filter(|b| *b > 0),
            origin: s("origin"),
        };
        (recognise(&sent.url).is_some() && !sent.title.is_empty()).then_some(sent)
    }

    pub fn to_json(&self) -> Value {
        json!({"url": self.url, "title": self.title, "title_jpn": self.title_jpn, "category": self.category,
               "pages": self.pages, "tags": self.tags, "thumb": self.thumb, "parent": self.parent,
               "description": self.description, "rating": self.rating, "user_rating": self.user_rating, "size": self.size, "origin": self.origin})
    }

    fn metadata(&self) -> Metadata {
        let site = recognise(&self.url);
        let published = site.as_ref().is_some_and(|(p, _)| {
            p.site() == crate::schale::SITE || p.site() == crate::hentainexus::SITE
        });
        let id = site.map(|(_, c)| c.id).unwrap_or_default();
        Metadata {
            posted: None,
            id,
            title: self.title.clone(),
            title_jpn: self.title_jpn.clone(),
            // Koakuma and HentaiNexus carry published works: filed as Manga, as E-Hentai does.
            category: if self.category.is_empty() && published {
                crate::hentainexus::PUBLISHED.to_string()
            } else {
                self.category.clone()
            },
            pages: self.pages,
            tags: self
                .tags
                .iter()
                .map(|t| match t.split_once(':') {
                    // Koakuma and HentaiNexus write some namespaces their own way ("tag:", "circle:").
                    Some((ns, n)) if published => {
                        (crate::schale::namespace(ns).to_string(), n.to_string())
                    }
                    Some((ns, n)) => (ns.to_string(), n.to_string()),
                    None => (String::new(), t.clone()),
                })
                .collect(),
            thumb: self.thumb.clone(),
            versions: None,
            origin: (!self.origin.is_empty()).then(|| self.origin.clone()),
            rating: self.rating,
            size: self.size,
            moved_from: None,
            chapters: None,
        }
    }
}

/// A gallery here that a sent page might be.
#[derive(Clone, Debug, PartialEq)]
pub struct Local {
    pub id: i64,
    pub folder: String,
    pub pages: i64,
    pub linked: bool,
    pub score: f64,
}

/// Galleries here that look like the sent one, best first: title (either
/// language) and page count. Linked ones are included, marked.
pub fn find_local(conn: &Connection, sent: &Sent, limit: usize) -> Result<Vec<Local>> {
    let words: Vec<String> = crate::search_words(&sent.title, false);
    // A cheap first cut by title words, then scored properly. Not one marked for deletion:
    // it is on its way out.
    let mut st = conn.prepare_cached(
        "SELECT id, folder_name, page_count, source_url IS NOT NULL FROM galleries WHERE missing=0 AND id NOT IN (SELECT gallery_id FROM delete_queue)
           AND (page_count=?1 OR folder_name LIKE ?2 ESCAPE '\\')",
    )?;
    let like = format!(
        "%{}%",
        words
            .first()
            .map(|w| w.replace('%', "\\%").replace('_', "\\_"))
            .unwrap_or_default()
    );
    let rows = st.query_map(params![sent.pages, like], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, bool>(3)?,
        ))
    })?;
    let mut out: Vec<Local> = Vec::new();
    for row in rows {
        let (id, folder, pages, linked) = row?;
        let mut score = title_score(&folder, &sent.title);
        if !sent.title_jpn.is_empty() {
            score = score.max(title_score(&folder, &sent.title_jpn));
        }
        if pages != sent.pages {
            score *= 0.5;
        }
        if score >= 0.4 {
            out.push(Local {
                id,
                folder,
                pages,
                linked,
                score,
            });
        }
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(limit);
    Ok(out)
}

/// Link a gallery here to the sent page and apply its tags (no request to the site).
pub fn link(conn: &Connection, gallery_id: i64, sent: &Sent) -> Result<()> {
    let Some((p, c)) = recognise(&sent.url) else {
        anyhow::bail!("not a gallery link PandEH knows")
    };
    let folder: String = conn.query_row(
        "SELECT folder_name FROM galleries WHERE id=?1",
        [gallery_id],
        |r| r.get(0),
    )?;
    apply(
        conn,
        gallery_id,
        p.site(),
        &folder,
        &c.url,
        &sent.metadata(),
    )?;
    if !sent.description.is_empty() {
        // From the site whose tags it has, or into an empty one.
        conn.execute(
            "UPDATE galleries SET description=?2 WHERE id=?1 AND (description='' OR meta_site=?3)",
            params![gallery_id, sent.description, p.site()],
        )?;
    }
    pandeh_core::internal::set(conn, gallery_id, pandeh_core::internal::FROM_BROWSER, true)?;
    // Your rating on the site, into a gallery you have not rated here (yours here wins).
    if let Some(r) = sent.user_rating {
        let rated: f64 = conn.query_row(
            "SELECT rating FROM galleries WHERE id=?1",
            [gallery_id],
            |r| r.get(0),
        )?;
        if rated == 0.0 {
            pandeh_core::tags::set_rating(conn, gallery_id, r)?;
        }
    }
    // The lookup need not look for it any more, and one it found nothing for counts as matched.
    // Except the original another site's page names (chaika's Source, Koakuma's links row),
    // just queued to have its metadata read (see `apply`): that read still happens.
    conn.execute(
        "UPDATE lookup_queue SET state='done', detail='', updated_at=?2 WHERE gallery_id=?1 AND state IN ('pending', 'identified', 'review', 'none', 'failed')
           AND NOT (state='identified' AND detail IN ('refresh', 'relinked') AND site<>?3)",
        params![gallery_id, pandeh_core::now_ms(), p.site()],
    )?;
    conn.execute("DELETE FROM pending_links WHERE url=?1", [&c.url])?;
    L::info("browser", format!("Linked {folder} to {}", c.url));
    Ok(())
}

/// What became of a sent page.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Linked to this gallery here (its folder name).
    Linked(String),
    /// Already linked to this gallery; its tags were brought up to date.
    Refreshed(String),
    /// Not here yet: linked when a scan finds it (downloaded within two weeks).
    Waiting,
}

/// A page sent from the browser: refresh the gallery already linked to it,
/// link the one gallery here that is clearly it, or wait for the download.
pub fn receive(conn: &Connection, sent: &Sent, now_ms: i64) -> Result<Outcome> {
    let Some((_, c)) = recognise(&sent.url) else {
        anyhow::bail!("not a gallery link PandEH knows")
    };
    // The copy the gallery page names: the one kept, not one waiting in the delete queue.
    let here = match kept_here(conn, &sent.url)? {
        Some(h) => Some(h),
        None if !sent.origin.is_empty() => kept_here(conn, &sent.origin)?,
        None => None,
    };
    if let Some((id, folder)) = here {
        link(conn, id, sent)?;
        return Ok(Outcome::Refreshed(folder));
    }
    let found = find_local(conn, sent, 3)?;
    let sure: Vec<&Local> = found
        .iter()
        .filter(|l| !l.linked && l.score >= SURE && l.pages == sent.pages)
        .collect();
    if let [one] = sure.as_slice() {
        link(conn, one.id, sent)?;
        return Ok(Outcome::Linked(one.folder.clone()));
    }
    conn.execute(
        "INSERT INTO pending_links(url, data, added_at) VALUES (?1, ?2, ?3) ON CONFLICT(url) DO UPDATE SET data=?2, added_at=?3",
        params![c.url, sent.to_json().to_string(), now_ms],
    )?;
    L::info(
        "browser",
        format!("Waiting for {} to be downloaded", sent.title),
    );
    Ok(Outcome::Waiting)
}

/// Keep a sent page until its download is scanned.
pub fn remember(conn: &Connection, sent: &Sent, now_ms: i64) -> Result<()> {
    let Some((_, c)) = recognise(&sent.url) else {
        return Ok(());
    };
    conn.execute(
        "INSERT INTO pending_links(url, data, added_at) VALUES (?1, ?2, ?3) ON CONFLICT(url) DO UPDATE SET data=?2, added_at=?3",
        params![c.url, sent.to_json().to_string(), now_ms],
    )?;
    Ok(())
}

/// The page sent for this gallery link, if it is still kept.
pub fn remembered(conn: &Connection, gallery_url: &str) -> Result<Option<Sent>> {
    let data: Option<String> = conn
        .query_row(
            "SELECT data FROM pending_links WHERE url=?1",
            [gallery_url],
            |r| r.get(0),
        )
        .optional()?;
    Ok(data
        .and_then(|d| serde_json::from_str::<Value>(&d).ok())
        .as_ref()
        .and_then(Sent::from_json))
}

/// After a scan: link galleries that arrived since their page was sent.
/// Returns how many were linked. Old waiting entries are dropped.
pub fn match_pending(conn: &Connection, now_ms: i64) -> Result<usize> {
    conn.execute(
        "DELETE FROM pending_links WHERE added_at < ?1",
        [now_ms - PENDING_DAYS * 86_400_000],
    )?;
    let waiting: Vec<(String, String, i64)> = {
        let mut st = conn.prepare("SELECT url, data, added_at FROM pending_links")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (_, data, at) in waiting {
        let Some(sent) = serde_json::from_str::<Value>(&data)
            .ok()
            .as_ref()
            .and_then(Sent::from_json)
        else {
            continue;
        };
        // A download that came with its own link (a metadata file in the archive naming
        // this gallery): it is the one, linked already, so the page's tags go to it.
        if let Some((id, _)) = kept_here(conn, &sent.url)? {
            link(conn, id, &sent)?;
            mark_replaced(conn, id, &sent.parent, now_ms)?;
            n += 1;
            continue;
        }
        let found = find_local(conn, &sent, 5)?;
        // Only galleries that appeared after the page was sent (give or take a few minutes).
        let mut fresh = Vec::new();
        for l in found
            .iter()
            .filter(|l| !l.linked && l.score >= SURE && l.pages == sent.pages)
        {
            let added: i64 =
                conn.query_row("SELECT added_at FROM galleries WHERE id=?1", [l.id], |r| {
                    r.get(0)
                })?;
            if added >= at - 10 * 60_000 {
                fresh.push(l.id);
            }
        }
        if let [one] = fresh.as_slice() {
            link(conn, *one, &sent)?;
            // A newer version downloaded in the browser: its older copy is marked for deletion.
            mark_replaced(conn, *one, &sent.parent, now_ms)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Pages sent from the browser and not linked yet: (url, title, when). Galleries PandEH
/// downloads itself keep their page here too (to link them once scanned), but they are in
/// the Downloads list, so they are left out: this is for downloads made in the browser.
pub fn waiting(conn: &Connection) -> Result<Vec<(String, String, i64)>> {
    let mut st = conn.prepare(
        "SELECT url, data, added_at FROM pending_links
          WHERE url NOT IN (SELECT gallery_url FROM downloads WHERE gallery_url<>'') ORDER BY added_at DESC",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (url, data, at) = r?;
        let title = serde_json::from_str::<Value>(&data)
            .ok()
            .and_then(|v| v["title"].as_str().map(str::to_string))
            .unwrap_or_default();
        out.push((url, title, at));
    }
    Ok(out)
}

/// Stop waiting for these galleries' downloads (all of them, with `None`). Returns how many.
/// Downloads already queued are not touched; a waiting gallery that turns up later is simply not linked by itself.
pub fn forget_waiting(conn: &Connection, url: Option<&str>) -> Result<usize> {
    Ok(match url {
        Some(u) => conn.execute("DELETE FROM pending_links WHERE url=?1", [u])?,
        // What the list shows: not the pages kept for PandEH's own downloads.
        None => conn.execute("DELETE FROM pending_links WHERE url NOT IN (SELECT gallery_url FROM downloads WHERE gallery_url<>'')", [])?,
    })
}

/// A new random key for the connection: from the system's own source of randomness, as
/// nothing that can be worked out from when PandEH was started may give it away.
pub fn new_key() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// When the userscript last reached PandEH with the right key (ms, 0 = not since
/// starting), and when a request last came with the wrong one: for the status bar.
static HEARD_AT: AtomicI64 = AtomicI64::new(0);
static WRONG_KEY_AT: AtomicI64 = AtomicI64::new(0);

/// When the userscript was last heard from with the right key, and with a wrong one
/// (ms since 1970; 0 = not since PandEH started).
pub fn last_heard() -> (i64, i64) {
    (
        HEARD_AT.load(Ordering::Relaxed),
        WRONG_KEY_AT.load(Ordering::Relaxed),
    )
}

/// The version the userscript last said it was: None when not heard from since starting,
/// "" from a script before 1.33 (which did not say).
static SCRIPT_SEEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn script_seen() -> Option<String> {
    SCRIPT_SEEN.lock().ok().and_then(|s| s.clone())
}

/// The version of the userscript that comes with this PandEH (its @version).
/// The script's header as the update check reads it: this port in its addresses, and no
/// line with the key in it (the manager keeps the @downloadURL it was installed with), nor the
/// icon, which comes with the script.
pub fn update_header(port: u16) -> String {
    let header = USERSCRIPT.split("// ==/UserScript==").next().unwrap_or("");
    let lines: Vec<String> = header
        .lines()
        .filter(|l| !l.contains("__PANDEH_KEY__") && !l.contains("__PANDEH_ICON__"))
        .map(|l| l.replace("__PANDEH_PORT__", &port.to_string()))
        .collect();
    format!("{}\n// ==/UserScript==\n", lines.join("\n"))
}

pub fn script_version() -> &'static str {
    USERSCRIPT
        .lines()
        .find_map(|l| l.strip_prefix("// @version"))
        .map(str::trim)
        .unwrap_or("")
}

/// Whether an installed script of version `seen` is older than the one served here.
/// A script that gave no version is from before 1.33, so older.
pub fn script_outdated(seen: &str) -> bool {
    let parts = |v: &str| {
        v.split('.')
            .map(|n| n.trim().parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    seen.trim().is_empty() || {
        let (a, b) = (parts(seen), parts(script_version()));
        (0..a.len().max(b.len()))
            .map(|i| {
                (
                    a.get(i).copied().unwrap_or(0),
                    b.get(i).copied().unwrap_or(0),
                )
            })
            .find(|(x, y)| x != y)
            .is_some_and(|(x, y)| x < y)
    }
}

/// The listening side, running until `stop` is set.
pub struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Server {
    /// Stops listening, and waits until it has (a tenth of a second when idle): the port is
    /// free again at once, so a restart (New key, another port) can listen on it.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Listen on 127.0.0.1:`port`. `changed` is told what happened (for the UI); `open` is
/// asked to show a gallery (its id, and whether to bring the window to the front).
pub fn serve(
    db_path: PathBuf,
    port: u16,
    key: String,
    changed: impl Fn(String) + Send + 'static,
    open: impl Fn(i64, bool) + Send + 'static,
) -> Result<Server> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    // Koakuma's listing checks (see `koakuma_check`), on their own thread and connection: a
    // slow answer never holds up the browser's requests.
    let checks_stop = stop.clone();
    let checks_db = db_path.clone();
    std::thread::Builder::new()
        .name("koakuma-checks".into())
        .spawn(move || {
            let Ok(conn) = pandeh_core::db::open(&checks_db) else {
                return;
            };
            let http = crate::net::Http::default();
            let cookie = || crate::net::session(crate::schale::SITE);
            while !checks_stop.load(Ordering::Relaxed) {
                if let Err(e) = koakuma_check(&conn, &http, &cookie, pandeh_core::now_ms()) {
                    L::warn("browser", format!("Koakuma's listing check failed: {e:#}"));
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        })?;
    let thread = std::thread::Builder::new()
        .name("companion".into())
        .spawn(move || {
            L::info(
                "browser",
                format!("Listening for the browser companion on 127.0.0.1:{port}"),
            );
            let conn = match pandeh_core::db::open(&db_path) {
                Ok(c) => c,
                Err(e) => {
                    L::error(
                        "browser",
                        format!("The browser companion could not open the library: {e:#}"),
                    );
                    return;
                }
            };
            // Each connection is read on its own thread: browsers open connections ahead of
            // time that send nothing (Chromium's pre-connects), and waiting on one of those
            // here held up the real request until it timed out. Requests read in full come
            // back here, to be answered one at a time with the library open.
            let (tx, rx) = std::sync::mpsc::channel::<(TcpStream, Request)>();
            let reading = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            while !stopped.load(Ordering::Relaxed) {
                while let Ok((stream, req)) = rx.try_recv() {
                    if let Err(e) = handle(&conn, stream, req, port, &key, &changed, &open) {
                        L::warn("browser", format!("A browser request failed: {e:#}"));
                    }
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        // One that never reads its answer must not hold up the others.
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        // A handful at once is plenty for one browser.
                        if reading.load(Ordering::Relaxed) >= 32 {
                            continue;
                        }
                        reading.fetch_add(1, Ordering::Relaxed);
                        let (tx, reading) = (tx.clone(), reading.clone());
                        std::thread::spawn(move || {
                            if let Ok(req) = read_request(&stream) {
                                let _ = tx.send((stream, req));
                            }
                            reading.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        // Nothing new: wait for a request being read, or a little while.
                        if let Ok((stream, req)) = rx.recv_timeout(Duration::from_millis(100)) {
                            if let Err(e) = handle(&conn, stream, req, port, &key, &changed, &open)
                            {
                                L::warn("browser", format!("A browser request failed: {e:#}"));
                            }
                        }
                    }
                    Err(e) => {
                        L::warn("browser", format!("Browser companion: {e}"));
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            }
            L::info("browser", "The browser companion stopped listening");
        })?;
    Ok(Server {
        stop,
        thread: Some(thread),
    })
}

struct Request {
    method: String,
    path: String,
    query: String,
    key: String,
    /// The userscript's version, as it says ("" from scripts before 1.33).
    script: String,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> Result<Request> {
    // The request line and headers: 64 KB is far more than any browser sends. The body has
    // its own limit below.
    let mut reader = BufReader::new(stream).take(64 << 10);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (
        parts.next().unwrap_or("").to_string(),
        parts.next().unwrap_or("").to_string(),
    );
    let (path, query) = target
        .split_once('?')
        .map_or((target.clone(), String::new()), |(p, q)| {
            (p.to_string(), q.to_string())
        });
    let (mut length, mut key, mut script) = (0usize, String::new(), String::new());
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = h.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().unwrap_or(0),
                "x-pandeh-key" => key = value.trim().to_string(),
                "x-pandeh-script" => script = value.trim().chars().take(20).collect(),
                _ => {}
            }
        }
    }
    // A torrent sent from the browser (base64, up to the sites' 10 MB) is the largest.
    anyhow::ensure!(length <= 16 << 20, "request too large");
    reader.set_limit(length as u64);
    let mut body = Vec::new();
    reader.read_to_end(&mut body)?;
    anyhow::ensure!(body.len() == length, "the request was cut short");
    Ok(Request {
        method,
        path,
        query,
        key,
        script,
        body,
    })
}

fn respond(mut stream: &TcpStream, status: &str, kind: &str, body: &str) -> Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn respond_bytes(mut stream: &TcpStream, kind: &str, name: &str, body: &[u8]) -> Result<()> {
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    Ok(())
}

/// The ways torrents are handed to the client, as set: the watched folder, the feed's folder.
fn torrent_handoff(conn: &Connection) -> (Option<PathBuf>, Option<PathBuf>) {
    let watch = pandeh_core::db::get_setting(conn, crate::torrents::WATCH_SETTING)
        .filter(|d| !d.trim().is_empty())
        .map(|d| PathBuf::from(d.trim()));
    let feed = (pandeh_core::db::get_setting(conn, crate::torrents::FEED_SETTING).as_deref()
        == Some("1"))
    .then(crate::torrents::feed_dir);
    (watch, feed)
}

/// Said to the browser when a download is asked for before a download folder is chosen.
pub const NO_DOWNLOAD_FOLDER: &str = "PandEH has no download folder yet: add a library folder in PandEH (downloads go to it) or choose a download folder in Settings → Downloads, then try again";

/// Whether downloads have somewhere to go: a download folder chosen, or a library folder
/// (the first inbox, else the first library folder, is the default).
pub fn download_folder_known(conn: &Connection) -> bool {
    pandeh_core::db::get_setting(conn, "download_dir").is_some_and(|d| !d.trim().is_empty())
        || conn
            .query_row("SELECT EXISTS(SELECT 1 FROM roots)", [], |r| {
                r.get::<_, bool>(0)
            })
            .unwrap_or(false)
}

/// HentaiNexus's sign-in from the browser: its session cookie, checked as the box checks it.
fn save_nexus_sign_in(given: &dyn Fn(&str) -> Option<String>) -> Result<String> {
    use crate::Provider;
    let nexus = &crate::hentainexus::HENTAINEXUS;
    for f in nexus.sign_in_fields().iter().filter(|f| f.required) {
        let Some(v) = given(f.name) else {
            anyhow::bail!(
                "no {} cookie on this page: sign in to HentaiNexus there first",
                f.label
            )
        };
        if let Some(problem) = (f.check)(&v) {
            anyhow::bail!("the {} cookie {problem}", f.label);
        }
    }
    let cookie = crate::build_cookie(nexus.sign_in_fields(), given)
        .ok_or_else(|| anyhow::anyhow!("the sign-in is incomplete"))?;
    crate::net::set_session(nexus.site(), &cookie)?;
    Ok("Signed in to HentaiNexus from the browser.".into())
}

/// E-Hentai's sign-in from the browser: saved for E-Hentai, and for ExHentai with its own
/// cookie (the one sent, or asked of exhentai.org as Save does). A value the Sign-in boxes
/// would refuse is left out (igneous "mystery", a malformed settings key); a member ID or
/// pass hash it would refuse stops it.
fn save_sign_in(given: &dyn Fn(&str) -> Option<String>) -> Result<String> {
    use crate::Provider;
    let (eh, ex) = (&crate::ehentai::EHENTAI, &crate::ehentai::EXHENTAI);
    let ok = |name: &str| {
        let v = given(name)?;
        let field = ex.sign_in_fields().iter().find(|f| f.name == name)?;
        (field.check)(&v).is_none().then_some(v)
    };
    for f in ex.sign_in_fields().iter().filter(|f| f.required) {
        match given(f.name) {
            None => anyhow::bail!(
                "no {} on this page: sign in to E-Hentai there first",
                f.label
            ),
            Some(v) => {
                if let Some(problem) = (f.check)(&v) {
                    anyhow::bail!("the {} {problem}", f.label);
                }
            }
        }
    }
    let eh_cookie = crate::build_cookie(eh.sign_in_fields(), ok)
        .ok_or_else(|| anyhow::anyhow!("the sign-in is incomplete"))?;
    crate::net::set_session(eh.site(), &eh_cookie)?;
    let ex_cookie = crate::build_cookie(ex.sign_in_fields(), ok)
        .ok_or_else(|| anyhow::anyhow!("the sign-in is incomplete"))?;
    let member = given("ipb_member_id").unwrap_or_default();
    Ok(
        match crate::net::add_exhentai_igneous(&ex_cookie)
            .and_then(|full| crate::net::set_session(ex.site(), &full))
        {
            Ok(()) => {
                format!("Signed in to E-Hentai and ExHentai from the browser (member {member}).")
            }
            Err(e) => format!(
                "Signed in to E-Hentai from the browser (member {member}); not to ExHentai: {e:#}"
            ),
        },
    )
}

fn handle(
    conn: &Connection,
    stream: TcpStream,
    req: Request,
    port: u16,
    key: &str,
    changed: &dyn Fn(String),
    open: &dyn Fn(i64, bool),
) -> Result<()> {
    // Every answer says which script version comes with this PandEH, for the page to tell an old one.
    let json = |status: &str, mut v: Value| {
        if let Value::Object(m) = &mut v {
            m.insert("script_version".into(), json!(script_version()));
        }
        respond(&stream, status, "application/json", &v.to_string())
    };
    // The userscript itself, with this port and key in it: opening this address
    // in the browser offers to install it. The key has to be in the address.
    if req.method == "GET" && req.path == "/pandeh.user.js" {
        let given = req
            .query
            .split('&')
            .find_map(|p| p.strip_prefix("key="))
            .unwrap_or("");
        if given != key {
            return respond(
                &stream,
                "403 Forbidden",
                "text/plain",
                "Use the install link from PandEH's settings.",
            );
        }
        let script = USERSCRIPT
            .replace("__PANDEH_PORT__", &port.to_string())
            .replace("__PANDEH_KEY__", key)
            .replace(
                "__PANDEH_ICON__",
                &format!("data:image/png;base64,{}", crate::llm::base64(SCRIPT_ICON)),
            );
        return respond(&stream, "200 OK", "text/javascript", &script);
    }
    // The userscript manager checking for a newer version (the script's @updateURL): the
    // script's header, without its key. Not the script itself, so never taken for one with
    // the wrong key; a newer @version there has the manager fetch the script from its
    // @downloadURL, which has the key.
    if req.method == "GET" && req.path == "/pandeh.meta.js" {
        return respond(&stream, "200 OK", "text/javascript", &update_header(port));
    }
    // The torrent feed, for a torrent client (which sends no headers of its own): the key
    // is in the address, as the install link's is.
    if req.method == "GET"
        && (req.path == "/torrents.rss"
            || (req.path.starts_with("/torrents/") && req.path.ends_with(".torrent")))
    {
        let given = req
            .query
            .split('&')
            .find_map(|p| p.strip_prefix("key="))
            .unwrap_or("");
        if given != key {
            return respond(
                &stream,
                "403 Forbidden",
                "text/plain",
                "Use the feed address from PandEH's settings.",
            );
        }
        let dir = crate::torrents::feed_dir();
        let now = pandeh_core::now_ms();
        if req.path == "/torrents.rss" {
            let rss =
                crate::torrents::feed(conn, &dir, &format!("http://127.0.0.1:{port}"), key, now)?;
            return respond(&stream, "200 OK", "application/rss+xml", &rss);
        }
        let hash = req
            .path
            .trim_start_matches("/torrents/")
            .trim_end_matches(".torrent");
        return match crate::torrents::feed_torrent(conn, &dir, hash, now) {
            Some(bytes) => respond_bytes(
                &stream,
                "application/x-bittorrent",
                &format!("{hash}.torrent"),
                &bytes,
            ),
            None => respond(
                &stream,
                "404 Not Found",
                "text/plain",
                "No such torrent waiting.",
            ),
        };
    }
    if req.key != key {
        WRONG_KEY_AT.store(pandeh_core::now_ms(), Ordering::Relaxed);
        L::warn("browser", format!("A request from the browser ({}) came with the wrong key: reinstall the userscript from Settings → Browser companion", req.path));
        return json(
            "403 Forbidden",
            json!({"error": "wrong key: reinstall the userscript from PandEH's settings"}),
        );
    }
    HEARD_AT.store(pandeh_core::now_ms(), Ordering::Relaxed);
    if let Ok(mut seen) = SCRIPT_SEEN.lock() {
        *seen = Some(req.script.clone());
    }
    let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/ping") => json(
            "200 OK",
            json!({"app": "PandEH", "version": env!("CARGO_PKG_VERSION")}),
        ),
        // A gallery page: link it if it is clearly here, else wait for the download.
        ("POST", "/api/gallery") => {
            let Some(sent) = Sent::from_json(&body["gallery"]) else {
                return json("400 Bad Request", json!({"error": "no gallery data"}));
            };
            let outcome = receive(conn, &sent, pandeh_core::now_ms())?;
            record_versions(conn, &sent.url, &sent.parent, &[])?;
            let (status, folder) = match &outcome {
                Outcome::Linked(f) => ("linked", f.as_str()),
                Outcome::Refreshed(f) => ("refreshed", f.as_str()),
                Outcome::Waiting => ("waiting", ""),
            };
            changed(match &outcome {
                Outcome::Linked(f) => format!("Linked from the browser: {f}"),
                Outcome::Refreshed(f) => format!("Tags brought up to date from the browser: {f}"),
                Outcome::Waiting => format!(
                    "From the browser: {}; it will be linked when it is downloaded",
                    sent.title
                ),
            });
            json("200 OK", json!({"status": status, "folder": folder}))
        }
        // "Send to PandEH": the galleries here it might be.
        // A torrent sent from the browser: handed to the torrent client, linked once downloaded.
        ("POST", "/api/torrent") => {
            let Ok(bytes) = crate::torrents::base64(body["data"].as_str().unwrap_or("")) else {
                return json("400 Bad Request", json!({"error": "no torrent file"}));
            };
            let gallery_url = body["gallery_url"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_string();
            let Some((_, c)) = recognise(&gallery_url) else {
                return json(
                    "400 Bad Request",
                    json!({"error": "not a gallery link PandEH knows"}),
                );
            };
            let sent = Sent::from_json(&body["gallery"]);
            let (watch, feed) = torrent_handoff(conn);
            match crate::torrents::receive(
                conn,
                &bytes,
                &c.url,
                sent.as_ref(),
                body["outdated"].as_bool().unwrap_or(false),
                watch.as_deref(),
                feed.as_deref(),
                pandeh_core::now_ms(),
            ) {
                Ok(r) => {
                    changed(match &r.have {
                        Some(folder) => format!(
                            "Torrent sent from the browser is downloaded already: linked {folder}"
                        ),
                        None => format!(
                            "Torrent handed to your torrent client ({}): {}",
                            r.handed.join(" and "),
                            r.name
                        ),
                    });
                    json(
                        "200 OK",
                        json!({"name": r.name, "files": r.files, "size": r.size, "handed": r.handed, "have": r.have}),
                    )
                }
                Err(e) => json("200 OK", json!({"error": format!("{e:#}")})),
            }
        }
        ("POST", "/api/find") => {
            let Some(sent) = Sent::from_json(&body["gallery"]) else {
                return json("400 Bad Request", json!({"error": "no gallery data"}));
            };
            let found = find_local(conn, &sent, 8)?;
            let list: Vec<Value> = found.iter().map(|l| json!({"id": l.id, "folder": l.folder, "pages": l.pages, "linked": l.linked, "score": l.score})).collect();
            json("200 OK", json!({"galleries": list}))
        }
        // The user picked which gallery here it is.
        ("POST", "/api/link") => {
            let Some(sent) = Sent::from_json(&body["gallery"]) else {
                return json("400 Bad Request", json!({"error": "no gallery data"}));
            };
            let Some(id) = body["gallery_id"].as_i64() else {
                return json("400 Bad Request", json!({"error": "no gallery_id"}));
            };
            pandeh_core::internal::linked_by_hand(conn, id)?;
            link(conn, id, &sent)?;
            let folder: String =
                conn.query_row("SELECT folder_name FROM galleries WHERE id=?1", [id], |r| {
                    r.get(0)
                })?;
            changed(format!("Linked from the browser: {folder}"));
            json("200 OK", json!({"status": "linked", "folder": folder}))
        }
        // An archive link the user got from the archiver: download it here, and link
        // the gallery once the download is scanned.
        // "Download images with PandEH" (not the default way): the gallery image by image.
        // Nowhere to put it (no library folder, no download folder chosen): nothing is
        // downloaded, rather than into PandEH's own folders where no one would look.
        ("POST", "/api/download") if !download_folder_known(conn) => {
            L::warn(
                "browser",
                "A download from the browser was refused: no library folder or download folder yet"
                    .to_string(),
            );
            json("409 Conflict", json!({"error": NO_DOWNLOAD_FOLDER}))
        }
        ("POST", "/api/download") if body["images"].as_bool() == Some(true) => {
            let Some(sent) = Sent::from_json(&body["gallery"]) else {
                L::warn(
                    "browser",
                    "Download images: the gallery page sent no gallery data it could use"
                        .to_string(),
                );
                return json("400 Bad Request", json!({"error": "no gallery data"}));
            };
            L::info(
                "browser",
                format!("Download images asked for: {}", sent.url),
            );
            let template = pandeh_core::db::get_setting(conn, "download_template")
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "{original}".into());
            let name = pandeh_core::meta::fill_name(&template, &sent.title);
            remember(conn, &sent, pandeh_core::now_ms())?;
            let known = known_or_origin(conn, &sent.url, &sent.parent, &sent.origin)?;
            let hold = matches!(known, Some(Known::Have { .. }));
            let note = known.as_ref().map(Known::describe).unwrap_or_default();
            // Koakuma's download page lists every picture (link, size): kept with the gallery's data.
            let mut data = body["gallery"].clone();
            if body["pages"].as_array().is_some_and(|p| !p.is_empty()) {
                data["listed"] = body["pages"].clone();
            }
            match crate::download::add_images(
                conn,
                &sent.url,
                &name,
                &data.to_string(),
                &note,
                hold,
            ) {
                Ok(_) => {
                    changed(if hold {
                        format!("Download held: {name}. {note}")
                    } else {
                        format!("Download queued, image by image: {name}")
                    });
                    json(
                        "200 OK",
                        json!({"status": if hold { "held" } else { "queued" }, "name": name, "note": note}),
                    )
                }
                Err(e) => {
                    L::warn(
                        "browser",
                        format!("Download images could not be queued: {e:#}"),
                    );
                    json("400 Bad Request", json!({"error": format!("{e:#}")}))
                }
            }
        }
        ("POST", "/api/download") => {
            let Some(archive) = body["archive_url"]
                .as_str()
                .filter(|u| u.starts_with("http"))
            else {
                return json("400 Bad Request", json!({"error": "no archive_url"}));
            };
            // A link that needs a sign-in PandEH does not have: the browser downloads it instead.
            if crate::hentainexus::is_download(archive)
                && crate::net::session(crate::hentainexus::SITE).is_none()
            {
                return json(
                    "409 Conflict",
                    json!({"error": "PandEH has no HentaiNexus sign-in yet (Settings → Lookup → HentaiNexus account)"}),
                );
            }
            let sent = Sent::from_json(&body["gallery"]);
            let original = sent
                .as_ref()
                .map(|s| s.title.clone())
                .or_else(|| body["name"].as_str().map(str::to_string))
                .unwrap_or_else(|| "download".into());
            let template = pandeh_core::db::get_setting(conn, "download_template")
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "{original}".into());
            let name = pandeh_core::meta::fill_name(&template, &original);
            let gallery_url = match &sent {
                Some(s) => {
                    remember(conn, s, pandeh_core::now_ms())?;
                    recognise(&s.url).map(|(_, c)| c.url).unwrap_or_default()
                }
                None => String::new(),
            };
            let data = if body["gallery"].is_object() {
                body["gallery"].to_string()
            } else {
                String::new()
            };
            // Already here? Then it waits for the user. A newer version of one here goes ahead, noted.
            // Without the gallery page's data, the archive link still carries the gallery number.
            let page = match &sent {
                Some(s) => s.url.clone(),
                None => archive_gid(archive)
                    .map(|g| format!("https://e-hentai.org/g/{g}/0/"))
                    .unwrap_or_default(),
            };
            let parent = sent.as_ref().map(|s| s.parent.clone()).unwrap_or_default();
            let origin = sent.as_ref().map(|s| s.origin.clone()).unwrap_or_default();
            let known = known_or_origin(conn, &page, &parent, &origin)?;
            // Already here: held, unless the copy here is noticeably smaller than on the site
            // (images scraped, pages missing), which the archive then replaces.
            let replaces = match &known {
                Some(Known::Have { gallery_id, .. }) => is_smaller(conn, *gallery_id)?,
                _ => false,
            };
            let hold = matches!(known, Some(Known::Have { .. })) && !replaces;
            let note = match &known {
                Some(Known::Have { folder, .. }) if replaces => {
                    format!("Replaces your smaller copy: {folder}")
                }
                k => k.as_ref().map(Known::describe).unwrap_or_default(),
            };
            crate::download::add_noted(conn, archive, &gallery_url, &name, &data, &note, hold)?;
            if hold {
                changed(format!("Download held: {name}. {note}"));
                json(
                    "200 OK",
                    json!({"status": "held", "name": name, "note": note}),
                )
            } else {
                changed(format!("Download queued: {name}"));
                json(
                    "200 OK",
                    json!({"status": "queued", "name": name, "note": note}),
                )
            }
        }
        // "Which one is it?": show a candidate in PandEH, its pages as thumbnails, to compare.
        // "Send sign-in to PandEH" (the userscript manager's menu on E-Hentai,
        // ExHentai or HentaiNexus, the user's click only): the site's sign-in cookies, saved
        // as if pasted under Sign-in. Never logged.
        ("POST", "/api/signin") => {
            let given = |name: &str| {
                body["cookies"][name]
                    .as_str()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
            };
            let saved = match body["site"].as_str() {
                Some("hentainexus") => save_nexus_sign_in(&given),
                _ => save_sign_in(&given),
            };
            match saved {
                Ok(msg) => {
                    L::info("lookup", msg.clone());
                    changed(msg.clone());
                    json("200 OK", json!({"status": "saved", "message": msg}))
                }
                Err(e) => json("400 Bad Request", json!({"error": format!("{e:#}")})),
            }
        }
        ("POST", "/api/open") => {
            let Some(id) = body["gallery_id"].as_i64() else {
                return json("400 Bad Request", json!({"error": "no gallery_id"}));
            };
            let here: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM galleries WHERE id=?1 AND missing=0)",
                [id],
                |r| r.get(0),
            )?;
            if !here {
                return json(
                    "404 Not Found",
                    json!({"error": "that gallery is not in the library any more"}),
                );
            }
            open(id, body["focus"].as_bool().unwrap_or(true));
            json("200 OK", json!({"status": "opened"}))
        }
        // Apply Changes in the site's favorites popup: its note becomes your comment on the
        // gallery here linked to it.
        // Stars clicked on the gallery page: the same rating on the copy kept here (an Undo
        // entry). Your click, so it replaces a rating given here before.
        ("POST", "/api/rating") => {
            let url = body["url"].as_str().unwrap_or("");
            let Some(rating) = body["rating"]
                .as_f64()
                .map(pandeh_core::tags::half_star)
                .filter(|r| *r > 0.0)
            else {
                return json("400 Bad Request", json!({"error": "no rating"}));
            };
            let Some((gid, folder)) = linked_to(conn, url)? else {
                return json("200 OK", json!({"status": "not here"}));
            };
            let shown = pandeh_core::tags::rating_text(rating);
            let summary = format!(
                "Rated {shown} on the site: {}",
                pandeh_core::history::what(conn, &[gid])
            );
            pandeh_core::history::change(conn, "rating", &summary, &[gid], |c| {
                pandeh_core::tags::set_rating(c, gid, rating)
            })?;
            L::info("browser", format!("Rated {shown} on the site: {folder}"));
            changed(format!("Rated {shown} on the site: {folder}"));
            json(
                "200 OK",
                json!({"status": "saved", "rating": shown, "folder": folder}),
            )
        }
        // A favorites page open in the browser: the notes on it (gallery number, note), into
        // galleries here with no comment yet, or waiting for those not here (as the note pass).
        ("POST", "/api/favnotes") => {
            let notes: Vec<(i64, String)> = body["notes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|n| Some((n[0].as_i64()?, n[1].as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or_default();
            // Every gallery on a favorites page is a favorite (script 1.34 sends them all, with "" for
            // no note; 1.35 adds each one's category, as the page shows it).
            let now = pandeh_core::now_ms();
            let mut tagged = 0;
            for n in body["notes"].as_array().into_iter().flatten() {
                if let Some(gid) = n[0].as_i64() {
                    tagged += crate::set_site_favorite(
                        conn,
                        gid,
                        Some(n[2].as_str().unwrap_or("")),
                        now,
                    )?;
                }
            }
            if tagged > 0 {
                changed(format!(
                    "{tagged} galleries' favorite categories from the browser"
                ));
            }
            let filled = crate::apply_listed_notes(conn, &notes)?;
            if filled > 0 {
                L::info(
                    "browser",
                    format!("Favorites page: {filled} notes read into comments"),
                );
                changed(format!(
                    "{filled} favorite notes from the browser became comments"
                ));
            }
            json(
                "200 OK",
                json!({"status": "read", "notes": notes.len(), "filled": filled}),
            )
        }
        // A gallery's favorite category as the browser shows it (its page, or the favorites
        // popup's Apply Changes): a name, or null when it is not (or no longer) a favorite.
        ("POST", "/api/favorite") => {
            let Some((gid, _)) =
                pandeh_core::chain::gallery_ids(body["url"].as_str().unwrap_or(""))
            else {
                return json(
                    "400 Bad Request",
                    json!({"error": "not an E-Hentai or ExHentai gallery link"}),
                );
            };
            let category = body["category"].as_str();
            let tagged = crate::set_site_favorite(conn, gid, category, pandeh_core::now_ms())?;
            if tagged > 0 {
                L::info(
                    "browser",
                    match category {
                        Some(c) => format!("Gallery {gid}: favorite category {c}"),
                        None => format!("Gallery {gid}: no longer a favorite"),
                    },
                );
                changed(format!("favorite category of gallery {gid}"));
            }
            json("200 OK", json!({"status": "noted", "changed": tagged}))
        }
        ("POST", "/api/favnote") => {
            let url = body["url"].as_str().unwrap_or("");
            let note = body["note"].as_str().unwrap_or("");
            match favorite_note(conn, url, note)? {
                Note::Saved(folder) => {
                    changed(format!("Favorite note from the browser: {folder}"));
                    json("200 OK", json!({"status": "saved", "folder": folder}))
                }
                Note::Waiting => {
                    changed(
                        "Favorite note from the browser kept until the gallery is in the library"
                            .into(),
                    );
                    json("200 OK", json!({"status": "waiting"}))
                }
                Note::NotAGallery => json(
                    "400 Bad Request",
                    json!({"error": "not an E-Hentai or ExHentai gallery link"}),
                ),
            }
        }
        // On opening a gallery page: is it here already, or the gallery it replaces?
        ("POST", "/api/status") => {
            let url = body["url"].as_str().unwrap_or("");
            let parent = body["parent"].as_str().unwrap_or("");
            // Newer versions the page lists (Koakuma's "There are newer versions of this gallery").
            let newer: Vec<&str> = body["newer"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            let origin = body["origin"].as_str().unwrap_or("");
            record_versions(conn, url, parent, &newer)?;
            // Opened by Download the newest version: the script goes on to the archive choices.
            let download = opens_wanted(conn, url, pandeh_core::now_ms())?;
            match known_or_origin(conn, url, parent, origin)? {
                Some(k @ Known::Have { .. }) if !newer.is_empty() => {
                    let Known::Have { gallery_id, .. } = k else {
                        unreachable!()
                    };
                    let text = newer_versions(conn, gallery_id, &newer)?;
                    json(
                        "200 OK",
                        json!({"known": "have", "id": gallery_id, "text": format!("{}{}. {text}", k.describe(), scraped_note(conn, gallery_id)?)}),
                    )
                }
                Some(k @ Known::Have { gallery_id, .. }) => {
                    let note = scraped_note(conn, gallery_id)?;
                    json(
                        "200 OK",
                        json!({"known": "have", "id": gallery_id, "text": format!("{}{note}", k.describe())}),
                    )
                }
                Some(k @ Known::OlderVersion { gallery_id, .. }) => json(
                    "200 OK",
                    json!({"known": "older", "id": gallery_id, "text": k.describe(), "download": download}),
                ),
                // Not linked, but it may be here all the same, as a listing would mark it.
                None => json(
                    "200 OK",
                    match likely_here(conn, &body)? {
                        Some((known, id, text)) => json!({"known": known, "id": id, "text": text}),
                        None => json!({"known": null}),
                    },
                ),
            }
        }
        // The page opened by Download the newest version lists newer ones still (uploaded since
        // PandEH last looked): the newest of those is the one wanted.
        ("POST", "/api/newest") => {
            let to = body["newest"].as_str().unwrap_or("");
            let from = body["url"].as_str().unwrap_or("");
            let (Some(from), true) = (Numbered::of(from), Numbered::of(to).is_some()) else {
                return json("400 Bad Request", json!({"error": "not a gallery link"}));
            };
            let newer =
                Numbered::of(to).is_some_and(|n| n.after(body["url"].as_str().unwrap_or("")));
            let asked = wanted_for(conn, from)?.filter(|_| newer);
            let Some(w) = asked.and_then(|_| Wanted::read(conn, from)) else {
                return json(
                    "409 Conflict",
                    json!({"error": "that gallery was not asked for"}),
                );
            };
            want_newer_for(
                conn,
                &w.copies,
                body["newest"].as_str().unwrap_or(""),
                pandeh_core::now_ms(),
            )?;
            conn.execute("DELETE FROM settings WHERE key=?1", [from.key()])?;
            json("200 OK", json!({"status": "noted"}))
        }
        // Export to PandEH on My Tags: its pages, one for each tagset, as the site sent them.
        ("POST", "/api/mytags") => {
            let pages: Vec<&str> = body["pages"]
                .as_array()
                .map(|a| a.iter().filter_map(|p| p.as_str()).collect())
                .unwrap_or_default();
            let sets: Result<Vec<_>, String> = pages
                .iter()
                .map(|p| crate::ehentai::parse_mytags(p).map(|p| p.set))
                .collect();
            match sets {
                Ok(sets) if !sets.is_empty() => {
                    let (n, tags) = (sets.len(), sets.iter().map(|s| s.tags.len()).sum::<usize>());
                    L::info(
                        "tags",
                        format!("My Tags from the browser: {n} tagsets, {tags} tags"),
                    );
                    if let Ok(mut waiting) = MYTAGS.lock() {
                        *waiting = Some(sets);
                    }
                    changed(format!(
                        "My Tags from the browser: {tags} tags, ready to import in Tag highlights"
                    ));
                    json("200 OK", json!({"tagsets": n, "tags": tags}))
                }
                Ok(_) => json(
                    "400 Bad Request",
                    json!({"error": "no My Tags page was sent"}),
                ),
                Err(e) => json("400 Bad Request", json!({"error": e})),
            }
        }
        // A listing page's galleries: which are here (linked), or most likely here (by title).
        ("POST", "/api/marks") => {
            // What the script asked panda.chaika.moe's API meanwhile: part of chaika's day.
            let asked = body["chaika_requests"].as_i64().unwrap_or(0);
            if asked > 0 {
                let used = crate::count_requests(
                    conn,
                    crate::chaika::CHAIKA.pace_key(),
                    asked,
                    pandeh_core::now_ms(),
                )?;
                L::info("browser", format!("Listing marks: {asked} request(s) to panda.chaika.moe's API ({used} today)"));
            }
            if let Some(status) = body["chaika_throttled"].as_i64() {
                L::warn("browser", format!("panda.chaika.moe's API answered the browser companion with HTTP {status}: listings there are marked by title only for an hour"));
            }
            if pandeh_core::db::get_setting(conn, MARKS_SETTING).is_some_and(|s| s == "0") {
                return json("200 OK", json!({"marks": null}));
            }
            let listed: Vec<Listed> = body["galleries"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .take(500)
                        .map(|g| {
                            let s = |k: &str| g[k].as_str().unwrap_or("").to_string();
                            Listed {
                                url: s("url"),
                                title: s("title"),
                                pages: g["pages"].as_i64().unwrap_or(0),
                                origin: s("origin"),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let (found, checking, linked) =
                listing_marks_by_gallery(conn, &listed, pandeh_core::now_ms())?;
            for folder in linked {
                changed(format!(
                    "Linked to Koakuma's copy (kept from its E-Hentai gallery): {folder}"
                ));
            }
            let list: Vec<Value> = found
                .into_iter()
                .zip(checking)
                .map(|((m, id), checking)| match m {
                    Mark::Have(f) => json!({"mark": "have", "folder": f, "id": id}),
                    Mark::Likely(f) => {
                        json!({"mark": "likely", "folder": f, "checking": checking, "id": id})
                    }
                    Mark::Newer(f) => json!({"mark": "newer", "folder": f, "id": id}),
                    Mark::None => json!({"mark": null}),
                })
                .collect();
            json(
                "200 OK",
                json!({"marks": list, "chaika_api": chaika_api_free(conn)?}),
            )
        }
        _ => json("404 Not Found", json!({"error": "unknown request"})),
    }
}

/// How a gallery on the site relates to the library.
#[derive(Clone, Debug, PartialEq)]
pub enum Known {
    /// A gallery here is linked to it.
    Have { gallery_id: i64, folder: String },
    /// A gallery here is linked to the gallery it is a newer version of.
    OlderVersion { gallery_id: i64, folder: String },
}

impl Known {
    pub fn describe(&self) -> String {
        match self {
            Known::Have { folder, .. } => format!("Already in your library: {folder}"),
            Known::OlderVersion { folder, .. } => {
                format!("A newer version of {folder}, which is in your library")
            }
        }
    }
}

/// What became of a favorite note from the browser.
#[derive(Debug, PartialEq)]
pub enum Note {
    /// It is the comment of this gallery (folder name) now.
    Saved(String),
    /// No gallery here is linked to it yet (favorited before downloading): kept until one is.
    Waiting,
    NotAGallery,
}

/// A favorite note from the site becomes your comment (`user_comment`, never the uploader's
/// comment) on the gallery linked to `url`, kept for Undo. An empty note leaves a comment
/// alone: one written here is not wiped by a favorite that never had a note. With nothing
/// linked yet, it waits for the gallery to be linked (see `db::apply_waiting_note`).
pub fn favorite_note(conn: &Connection, url: &str, note: &str) -> Result<Note> {
    let Some((number, _)) = pandeh_core::chain::gallery_ids(url) else {
        return Ok(Note::NotAGallery);
    };
    let note = note.trim();
    let Some((gid, folder)) = linked_to(conn, url)? else {
        pandeh_core::db::keep_waiting_note(conn, number, note)?;
        L::info(
            "browser",
            format!("Favorite note for gallery {number} kept until it is in the library"),
        );
        return Ok(Note::Waiting);
    };
    pandeh_core::db::keep_waiting_note(conn, number, "")?;
    let now: String = conn.query_row(
        "SELECT user_comment FROM galleries WHERE id=?1",
        [gid],
        |r| r.get(0),
    )?;
    if note.is_empty() {
        L::info(
            "browser",
            format!("Favorite note for {folder}: empty, its comment left as it is"),
        );
    } else if note == now {
        L::info(
            "browser",
            format!("Favorite note for {folder}: the same as its comment"),
        );
    } else {
        let summary = format!(
            "Comment from the favorite note: {}",
            pandeh_core::history::what(conn, &[gid])
        );
        pandeh_core::history::change(conn, "comment", &summary, &[gid], |c| {
            pandeh_core::query::set_comment(c, gid, note)
        })?;
        L::info(
            "browser",
            format!("Favorite note for {folder}: saved as its comment"),
        );
    }
    Ok(Note::Saved(folder))
}

/// The library gallery linked to this gallery link. E-Hentai and ExHentai share
/// gallery numbers, so a link on either site counts; so does a Koakuma gallery's link on
/// any of its addresses (old links saved before the move too), with its key or without.
fn linked_to(conn: &Connection, url: &str) -> Result<Option<(i64, String)>> {
    linked(conn, url, false)
}

/// As `linked_to`, but never one marked for deletion: to the browser, that one is gone
/// already (nothing says you have it, and downloading it again is not held back).
fn kept_here(conn: &Connection, url: &str) -> Result<Option<(i64, String)>> {
    linked(conn, url, true)
}

fn linked(conn: &Connection, url: &str, kept: bool) -> Result<Option<(i64, String)>> {
    let Some((p, c)) = recognise(url) else {
        return Ok(None);
    };
    let sisters = crate::providers()
        .into_iter()
        .filter(|s| s.pace_key() == p.pace_key())
        .count()
        > 1;
    let patterns: Vec<String> = if sisters {
        vec![format!("%/g/{}/%", c.id)]
    } else if p.site() == crate::schale::SITE && crate::schale::old_numbering(url) {
        // A link from before Koakuma's new numbering: the same old link, on any address.
        crate::schale::HOSTS
            .iter()
            .map(|h| format!("https://{h}/g/{}/{}", c.id, c.token))
            .collect()
    } else if p.site() == crate::schale::SITE {
        // Koakuma's own numbers: only its links without a key (an old link's number is
        // another gallery's now).
        ["koakuma.moe", "koakuma.si"]
            .iter()
            .map(|h| format!("https://{h}/g/{}", c.id))
            .collect()
    } else {
        vec![c.url.clone()]
    };
    for pattern in patterns {
        if let Some(found) = linked_like(conn, &pattern, kept)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

fn linked_like(conn: &Connection, pattern: &str, kept: bool) -> Result<Option<(i64, String)>> {
    Ok(conn
        .query_row(
            "SELECT g.id, g.folder_name FROM gallery_sources s JOIN galleries g ON g.id=s.gallery_id
              WHERE s.url LIKE ?1 AND g.missing=0
                AND NOT (?2 AND EXISTS(SELECT 1 FROM delete_queue q WHERE q.gallery_id=g.id))
              ORDER BY EXISTS(SELECT 1 FROM delete_queue q WHERE q.gallery_id=g.id), g.id DESC LIMIT 1",
            params![pattern, kept],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Whether the script may ask panda.chaika.moe's API about a listing's archives: not
/// while the lookup is stopped or banned there, nor once its daily limit is reached.
fn chaika_api_free(conn: &Connection) -> Result<bool> {
    let p = &crate::chaika::CHAIKA;
    let used = crate::count_requests(conn, p.pace_key(), 0, pandeh_core::now_ms())?;
    let (halted, banned_until): (Option<String>, i64) = conn.query_row(
        "SELECT halted, banned_until FROM lookup_sites WHERE site=?1",
        [p.pace_key()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(halted.is_none()
        && banned_until <= pandeh_core::now_ms()
        && used < crate::saved_pace(conn, p).cap())
}

/// A gallery on a listing page (search results, the front page, a tag's page).
#[derive(Debug, Clone, Default)]
pub struct Listed {
    pub url: String,
    pub title: String,
    /// 0 when the listing does not show it.
    pub pages: i64,
    /// The original gallery's page, when the site mirrors it and says which (panda.chaika.moe
    /// keeps the E-Hentai link, even of galleries since expunged there); empty otherwise.
    pub origin: String,
}

/// How a listed gallery relates to the library, for its badge.
#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    /// Linked to a gallery here (E-Hentai and ExHentai count as one, as do Koakuma's
    /// addresses).
    Have(String),
    /// A gallery here has the same title, near enough (and the same page count, when the
    /// listing shows one): most likely the same work from another site.
    Likely(String),
    /// A newer version of a gallery here: the site's newest in its version chain, or (like
    /// Likely) the same title with more pages than a copy here the site has more pages of.
    Newer(String),
    None,
}

/// "0" turns the listing marks off (Settings → Browser companion).
pub const MARKS_SETTING: &str = "companion_marks";

/// A title close enough to call a gallery "likely in your library".
const LIKELY: f64 = 0.9;
/// With the same page count, a little less will do.
const LIKELY_SAME_PAGES: f64 = 0.8;

/// The library as listing marks need it, built once and kept while the library is
/// unchanged (see `stamp`).
struct MarkIndex {
    /// The database it was read from, and its `stamp` then.
    db: String,
    stamp: (i64, i64, i64, i64, i64, i64),
    /// (site pacing family, gallery number on that site) of every link → the gallery's folder and id.
    links: std::collections::HashMap<(&'static str, String), (String, i64)>,
    /// The same for the site's newest version of a gallery here that is older.
    newest: std::collections::HashMap<(&'static str, String), (String, i64)>,
    /// Folder, page count, its folder name and site titles (for scoring), whether the site
    /// has a newer version of it, its E-Hentai gallery number (0 for none), and its id.
    galleries: Vec<(String, i64, Vec<String>, bool, i64, i64)>,
    /// A title word (in `search_words`' form) → the galleries with it.
    words: std::collections::HashMap<String, Vec<u32>>,
}

/// Cheap to read, and changes when a gallery or link is added, removed or renamed.
fn stamp(conn: &Connection) -> Result<(i64, i64, i64, i64, i64, i64)> {
    Ok(conn.query_row(
        "SELECT (SELECT count(*) FROM galleries WHERE missing=0), (SELECT COALESCE(max(id), 0) FROM galleries),
                (SELECT COALESCE(sum(length(folder_name) + length(COALESCE(site_title, ''))), 0) FROM galleries WHERE missing=0),
                (SELECT count(*) * 100000 + COALESCE(sum(length(url)), 0) FROM gallery_sources), (SELECT count(*) * 1000000007 + COALESCE(sum(gallery_id), 0) FROM delete_queue),
                (SELECT count(*) * 100000 + COALESCE(sum(current_gid % 100000), 0) FROM gallery_chain)
                  + COALESCE((SELECT count FROM tags WHERE namespace='internal' AND name=?1), 0) * 1000000007",
        [pandeh_core::internal::NEWER_VERSION],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?)
}

/// A link's key: galleries on sites that pace as one (E-Hentai and ExHentai, Koakuma's
/// addresses) are the same gallery under the same number; Koakuma's old numbering apart.
fn link_key(url: &str) -> Option<(&'static str, String)> {
    // Koakuma's old numbering is a site of its own here: its numbers are other galleries' now.
    if crate::schale::old_numbering(url) {
        return recognise(url).map(|(_, c)| ("schale-old", format!("{}/{}", c.id, c.token)));
    }
    recognise(url).map(|(p, c)| (p.pace_key(), c.id))
}

/// An E-Hentai (or ExHentai) gallery's number, from its link key.
fn eh_number(key: &(&'static str, String)) -> Option<i64> {
    (key.0 == crate::ehentai::SITE)
        .then(|| key.1.parse().ok())
        .flatten()
}

fn mark_index(conn: &Connection) -> Result<Arc<MarkIndex>> {
    static INDEX: std::sync::Mutex<Option<Arc<MarkIndex>>> = std::sync::Mutex::new(None);
    let now = stamp(conn)?;
    let db = conn.path().unwrap_or("").to_string();
    if let Some(ix) = INDEX
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|ix| ix.stamp == now && ix.db == db)
    {
        return Ok(ix.clone());
    }
    let mut links = std::collections::HashMap::new();
    // Later rows win: the newest gallery keeps the link, as in `linked_like`. Those marked for
    // deletion are left out here and below, as if gone already.
    let mut st = conn.prepare(
        "SELECT s.url, g.folder_name, g.id FROM gallery_sources s JOIN galleries g ON g.id=s.gallery_id WHERE g.missing=0
            AND g.id NOT IN (SELECT gallery_id FROM delete_queue) ORDER BY g.id",
    )?;
    // Each gallery's E-Hentai number (its newest, if linked to several).
    let mut eh_gid: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    for row in st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (url, folder, id) = row?;
        if let Some(key) = link_key(&url) {
            if let Some(n) = eh_number(&key) {
                let e = eh_gid.entry(id).or_default();
                *e = (*e).max(n);
            }
            links.insert(key, (folder, id));
        }
    }
    // The site's newest version of a gallery here, when newer than every copy here.
    let mut newest = std::collections::HashMap::new();
    let mut st = conn.prepare(
        "SELECT c.current_url, g.folder_name, g.id FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id
          WHERE g.missing=0 AND g.id NOT IN (SELECT gallery_id FROM delete_queue)
            AND c.current_gid > c.gid AND c.current_url != '' ORDER BY c.gid",
    )?;
    for row in st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (url, folder, id) = row?;
        if let Some(key) = link_key(&url) {
            newest.insert(key, (folder, id));
        }
    }
    let mut galleries = Vec::new();
    let mut words: std::collections::HashMap<String, Vec<u32>> = std::collections::HashMap::new();
    let mut st = conn.prepare(
        "SELECT gallery_id FROM gallery_tags WHERE tag_id=(SELECT id FROM tags WHERE namespace='internal' AND name=?1)",
    )?;
    let site_has_newer: std::collections::HashSet<i64> = st
        .query_map([pandeh_core::internal::NEWER_VERSION], |r| r.get(0))?
        .collect::<pandeh_core::rusqlite::Result<_>>()?;
    let mut st = conn.prepare(
        "SELECT folder_name, page_count, COALESCE(site_title, ''), COALESCE(site_title_jpn, ''), id
           FROM galleries WHERE missing=0 AND id NOT IN (SELECT gallery_id FROM delete_queue)",
    )?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;
    for row in rows {
        let (folder, pages, title, jpn, id) = row?;
        let site_newer = site_has_newer.contains(&id);
        // A gallery linked to a site is known by the site's titles, which other sites copy, and
        // by its folder's name unless that says otherwise (a first part's name for the sequel
        // it holds: "Title" for "Title continued").
        let site_names: Vec<String> = [title, jpn].into_iter().filter(|n| !n.is_empty()).collect();
        let folder_too = site_names.is_empty() || site_names.iter().any(|t| same_work(&folder, t));
        let names: Vec<String> = if folder_too {
            std::iter::once(folder.clone()).chain(site_names).collect()
        } else {
            site_names
        };
        let n = galleries.len() as u32;
        let mut mine: Vec<String> = names
            .iter()
            .flat_map(|name| {
                crate::normalize_words(&crate::normalize_title(name).to_lowercase())
                    .split(' ')
                    .filter(|w| !w.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .collect();
        mine.sort();
        mine.dedup();
        for w in mine {
            words.entry(w).or_default().push(n);
        }
        galleries.push((
            folder,
            pages,
            names,
            site_newer,
            eh_gid.get(&id).copied().unwrap_or(0),
            id,
        ));
    }
    let ix = Arc::new(MarkIndex {
        db,
        stamp: now,
        links,
        newest,
        galleries,
        words,
    });
    *INDEX.lock().unwrap_or_else(|e| e.into_inner()) = Some(ix.clone());
    Ok(ix)
}

/// The leading bracket's words ("[Circle (Artist)]" after an optional "(Event)"): who
/// made it, lowercased; empty when the name has none.
fn maker_words(name: &str) -> Vec<String> {
    let mut rest = name.trim_start();
    if rest.starts_with('(') {
        rest = rest.split_once(')').map_or("", |(_, r)| r).trim_start();
    }
    let Some(inner) = rest
        .strip_prefix('[')
        .and_then(|r| r.split_once(']'))
        .map(|(m, _)| m)
    else {
        return Vec::new();
    };
    inner
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect()
}

/// Checks a listing's title must pass against a gallery here before its score counts,
/// beyond the lookup's (which reviews its matches; a mark has no review):
/// - Both name who made it, with no word in common: another gallery.
/// - One title (without its brackets) only the start of the other is a sequel ("…
///   continued") or just a common start ("Summer Story"), unless it is long enough to
///   have been cut off (a file name's limit).
fn same_work(name: &str, listed: &str) -> bool {
    let (ours, theirs) = (maker_words(name), maker_words(listed));
    if !ours.is_empty() && !theirs.is_empty() && !ours.iter().any(|w| theirs.contains(w)) {
        return false;
    }
    // The titles without their brackets, whole and each half of "Romaji | English".
    let titles = |t: &str| -> Vec<String> {
        let core = pandeh_core::meta::parse_folder_name(t)
            .title
            .unwrap_or_else(|| t.to_string());
        std::iter::once(core.as_str())
            .chain(core.split(['|', '｜']))
            .map(crate::normalize_title)
            .filter(|h| !h.is_empty())
            .collect()
    };
    let (ours, theirs) = (titles(name), titles(listed));
    if ours.iter().any(|a| theirs.contains(a)) {
        return true;
    }
    // Only the start of the other: a sequel ("… continued", "… 2"), unless so long it was cut off.
    let cut_short = ours.iter().any(|a| {
        theirs.iter().any(|b| {
            let (s, l) = if a.len() <= b.len() { (a, b) } else { (b, a) };
            l.starts_with(s.as_str()) && s.chars().count() < 80
        })
    });
    !cut_short
}

/// The marks for a listing page's galleries, in order. The library is read into an
/// index once and kept while it is unchanged, so a page of 200 takes a few milliseconds.
pub fn marks(conn: &Connection, listed: &[Listed]) -> Result<Vec<Mark>> {
    Ok(marks_by_gallery(conn, listed)?
        .into_iter()
        .map(|(m, _)| m)
        .collect())
}

/// A listing's marks as the browser is answered: `marks`, then Koakuma's galleries known
/// by what Koakuma keeps from E-Hentai galleries here (see `koakuma_marks`). With each
/// mark, whether Koakuma is being asked about it; and the folders linked meanwhile.
pub fn listing_marks(
    conn: &Connection,
    listed: &[Listed],
    now: i64,
) -> Result<(Vec<Mark>, Vec<bool>, Vec<String>)> {
    let (found, checking, linked) = listing_marks_by_gallery(conn, listed, now)?;
    Ok((
        found.into_iter().map(|(m, _)| m).collect(),
        checking,
        linked,
    ))
}

/// `listing_marks`, each mark with the gallery here it is about (for opening it).
fn listing_marks_by_gallery(
    conn: &Connection,
    listed: &[Listed],
    now: i64,
) -> Result<(Vec<(Mark, Option<i64>)>, Vec<bool>, Vec<String>)> {
    let mut found = marks_by_gallery(conn, listed)?;
    let (checking, linked) = koakuma_marks(conn, listed, &mut found, now)?;
    Ok((found, checking, linked))
}

/// The marks, each with the gallery here it is (or, Likely, most likely is; Newer, a
/// newer version of).
fn marks_by_gallery(conn: &Connection, listed: &[Listed]) -> Result<Vec<(Mark, Option<i64>)>> {
    let ix = mark_index(conn)?;
    let mut out = Vec::with_capacity(listed.len());
    for item in listed {
        // Linked here: by its own page, or by the original it mirrors.
        if let Some((folder, id)) = [&item.url, &item.origin]
            .into_iter()
            .filter_map(|u| link_key(u))
            .find_map(|k| ix.links.get(&k))
        {
            out.push((Mark::Have(folder.clone()), Some(*id)));
            continue;
        }
        // The site's newest version of one here.
        if let Some((folder, id)) = [&item.url, &item.origin]
            .into_iter()
            .filter_map(|u| link_key(u))
            .find_map(|k| ix.newest.get(&k))
        {
            out.push((Mark::Newer(folder.clone()), Some(*id)));
            continue;
        }
        // The galleries with every one of the title's words (the rarest first), then scored.
        let mut postings: Vec<&Vec<u32>> = Vec::new();
        let mut missing = false;
        for w in crate::search_words(&item.title, false) {
            match ix.words.get(&w) {
                Some(p) => postings.push(p),
                None => missing = true,
            }
        }
        if missing || postings.is_empty() {
            out.push((Mark::None, None));
            continue;
        }
        postings.sort_by_key(|p| p.len());
        let candidates = postings[0]
            .iter()
            .filter(|n| postings[1..].iter().all(|p| p.binary_search(n).is_ok()));
        // Listed on E-Hentai: its number, later for every newer version.
        let listed_eh = link_key(&item.url)
            .as_ref()
            .and_then(eh_number)
            .unwrap_or(0);
        let mut best: Option<(f64, &str, bool, i64)> = None;
        for &n in candidates {
            let (folder, pages, names, site_newer, eh, id) = &ix.galleries[n as usize];
            // A later E-Hentai gallery of the same title than the one this is linked to, with more
            // pages (or none shown): an update the version chain read here doesn't know of yet.
            let later_on_eh =
                *eh > 0 && listed_eh > *eh && (item.pages == 0 || item.pages > *pages);
            let same_pages = item.pages > 0 && *pages == item.pages;
            // A page count the listing shows that differs a lot is another gallery, unless it
            // is more than a copy here the site has a newer version of (an ongoing one, updated).
            let grown = (*site_newer || later_on_eh) && item.pages > *pages;
            if item.pages > 0
                && *pages > 0
                && !grown
                && (pages - item.pages).abs() > (item.pages / 10).max(2)
            {
                continue;
            }
            let score = names
                .iter()
                .filter(|name| same_work(name, &item.title))
                .map(|name| title_score(name, &item.title))
                .fold(0.0, f64::max);
            let enough = if same_pages {
                LIKELY_SAME_PAGES
            } else {
                LIKELY
            };
            if score >= enough && best.is_none_or(|(b, _, _, _)| score > b) {
                // More pages than a copy the site has a newer version of: most likely that version.
                best = Some((
                    score,
                    folder.as_str(),
                    later_on_eh || (*site_newer && item.pages > *pages && *pages > 0),
                    *id,
                ));
            }
        }
        out.push(match best {
            Some((_, f, true, id)) => (Mark::Newer(f.to_string()), Some(id)),
            Some((_, f, false, id)) => (Mark::Likely(f.to_string()), Some(id)),
            None => (Mark::None, None),
        });
    }
    Ok(out)
}

/// How long Koakuma's "nothing kept from this E-Hentai gallery" holds before it is asked
/// again (it may have been added since). What it does keep is kept for good.
const KOAKUMA_NONE_FOR_MS: i64 = 30 * 86_400_000;

/// E-Hentai galleries (number, link) waiting to be looked up on Koakuma by `source:`, for
/// a listing's Likely marks: at most a few pages' worth, one at a time (see `koakuma_check`).
static KOAKUMA_CHECKS: std::sync::Mutex<std::collections::VecDeque<(i64, String)>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

/// Koakuma's galleries on a listing, known by what Koakuma keeps from E-Hentai galleries
/// (its search by `source:`, kept in `koakuma_kept`):
/// - One kept from an E-Hentai gallery here is that gallery: linked to it, and marked
///   In library (from then on by its link).
/// - A Likely one whose gallery here is linked to E-Hentai, with Koakuma not yet asked (or
///   asked over a month ago, with nothing then): Koakuma is asked (queued, one search at a
///   time); its `checking` is true, and the browser asks again.
///
/// Returns each listed gallery's `checking`, and the folders linked.
fn koakuma_marks(
    conn: &Connection,
    listed: &[Listed],
    marks: &mut [(Mark, Option<i64>)],
    now: i64,
) -> Result<(Vec<bool>, Vec<String>)> {
    let mut checking = vec![false; listed.len()];
    let mut linked = Vec::new();
    let on_koakuma = |url: &str| {
        recognise(url)
            .filter(|(p, c)| {
                p.site() == crate::schale::SITE
                    && !crate::schale::old_numbering(url)
                    && !c.id.is_empty()
            })
            .map(|(_, c)| c)
    };
    if !listed.iter().any(|l| on_koakuma(&l.url).is_some()) {
        return Ok((checking, linked));
    }
    // Every answer kept: Koakuma's number → the E-Hentai gallery it was kept from, and each
    // E-Hentai gallery's answer (Koakuma's numbers, when asked).
    let mut kept_from: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let mut answers: std::collections::HashMap<i64, (bool, i64)> = std::collections::HashMap::new();
    let mut st = conn.prepare("SELECT eh_gid, kept, checked_at FROM koakuma_kept")?;
    for row in st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (gid, kept, at) = row?;
        for id in kept.split(',').filter(|s| !s.is_empty()) {
            kept_from.insert(id.to_string(), gid);
        }
        answers.insert(gid, (!kept.is_empty(), at));
    }
    for (i, item) in listed.iter().enumerate() {
        if matches!(marks[i].0, Mark::Have(_)) {
            continue;
        }
        let Some(card) = on_koakuma(&item.url) else {
            continue;
        };
        if let Some(&gid) = kept_from.get(&card.id) {
            if let Some((gallery, folder)) = linked_to_eh(conn, gid)? {
                pandeh_core::db::add_source(conn, gallery, &card.url, crate::schale::SITE)?;
                L::info(
                    "browser",
                    format!(
                        "Koakuma's {} is kept from E-Hentai gallery {gid}: linked to {folder}",
                        card.url
                    ),
                );
                marks[i] = (Mark::Have(folder.clone()), Some(gallery));
                linked.push(folder);
                continue;
            }
        }
        let (Mark::Likely(_), Some(gallery)) = &marks[i] else {
            continue;
        };
        let Some((gid, eh_url)) = eh_link(conn, *gallery)? else {
            continue;
        };
        let fresh = answers
            .get(&gid)
            .is_some_and(|(some, at)| *some || now - at < KOAKUMA_NONE_FOR_MS);
        if fresh {
            continue;
        }
        let mut q = KOAKUMA_CHECKS.lock().unwrap_or_else(|e| e.into_inner());
        if !q.iter().any(|(g, _)| *g == gid) && q.len() < 200 {
            q.push_back((gid, eh_url));
        }
        checking[i] = q.iter().any(|(g, _)| *g == gid);
    }
    Ok((checking, linked))
}

/// A gallery's E-Hentai (or ExHentai) link: (gallery number, link), E-Hentai's first.
fn eh_link(conn: &Connection, gallery: i64) -> Result<Option<(i64, String)>> {
    let url: Option<String> = conn
        .query_row(
            "SELECT url FROM gallery_sources WHERE gallery_id=?1 AND (url LIKE '%://e-hentai.org/g/%' OR url LIKE '%://exhentai.org/g/%')
              ORDER BY url LIKE '%://e-hentai.org/%' DESC, added_at DESC LIMIT 1",
            [gallery],
            |r| r.get(0),
        )
        .optional()?;
    Ok(url.and_then(|u| pandeh_core::chain::gallery_ids(&u).map(|(gid, _)| (gid, u))))
}

/// The gallery here (id, folder), not marked for deletion, linked to this E-Hentai (or ExHentai) gallery number.
fn linked_to_eh(conn: &Connection, gid: i64) -> Result<Option<(i64, String)>> {
    let pattern = |host: &str| format!("%://{host}/g/{gid}/%");
    Ok(conn
        .query_row(
            "SELECT g.id, g.folder_name FROM gallery_sources s JOIN galleries g ON g.id=s.gallery_id
              WHERE g.missing=0 AND g.id NOT IN (SELECT gallery_id FROM delete_queue)
                AND (s.url LIKE ?1 OR s.url LIKE ?2) ORDER BY g.id DESC LIMIT 1",
            params![pattern("e-hentai.org"), pattern("exhentai.org")],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Whether a Koakuma check is waiting (see `koakuma_check`).
pub fn koakuma_checks_waiting() -> bool {
    !KOAKUMA_CHECKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

/// Ask Koakuma about the next E-Hentai gallery waiting (see `koakuma_marks`), when its
/// lookup's pace allows a search now (shared with the online lookup: the same
/// `lookup_sites` row, so the two never search closer together than a search's interval),
/// and keep the answer. `cookie` gives Koakuma's sign-in (its API key), read only when a
/// search is due: without one, nothing is asked and the waiting checks are dropped.
/// Returns whether Koakuma was asked.
pub fn koakuma_check(
    conn: &Connection,
    t: &dyn crate::Transport,
    cookie: &dyn Fn() -> Option<String>,
    now: i64,
) -> Result<bool> {
    if !koakuma_checks_waiting() {
        return Ok(false);
    }
    let pace = crate::schale::SCHALE.pace_key();
    conn.execute(
        "INSERT OR IGNORE INTO lookup_sites(site) VALUES (?1)",
        [pace],
    )?;
    let (halted, banned_until, next_at): (Option<String>, i64, i64) = conn.query_row(
        "SELECT halted, banned_until, next_at FROM lookup_sites WHERE site=?1",
        [pace],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if halted.is_some() || now < banned_until || now < next_at {
        return Ok(false);
    }
    let Some(cookie) = cookie() else {
        KOAKUMA_CHECKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        return Ok(false);
    };
    let cookie = cookie.as_str();
    let Some((gid, eh_url)) = KOAKUMA_CHECKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop_front()
    else {
        return Ok(false);
    };
    let interval = crate::MIN_SEARCH_INTERVAL_MS;
    let next = |at: i64| {
        conn.execute("UPDATE lookup_sites SET next_at=MAX(next_at, ?2), used_today=used_today+1 WHERE site=?1", params![pace, at])
    };
    match crate::schale::search_source(t, Some(cookie), &eh_url) {
        Ok(found) => {
            next(now + interval)?;
            let kept: Vec<String> = found.into_iter().map(|c| c.id).collect();
            conn.execute(
                "INSERT OR REPLACE INTO koakuma_kept(eh_gid, kept, checked_at) VALUES (?1, ?2, ?3)",
                params![gid, kept.join(","), now],
            )?;
            L::info(
                "browser",
                match kept.len() {
                    0 => format!("Koakuma keeps nothing from E-Hentai gallery {gid}"),
                    _ => format!(
                        "Koakuma keeps {} from E-Hentai gallery {gid}",
                        kept.join(", ")
                    ),
                },
            );
        }
        Err(crate::Failure::Throttled(status, asked)) => {
            // Busy: this one waits its turn again, after the wait asked for.
            let wait = asked.filter(|s| *s > 0).map_or(60_000, |s| s * 1000 + 1000);
            next(now + wait)?;
            KOAKUMA_CHECKS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push_front((gid, eh_url));
            L::warn(
                "browser",
                format!(
                    "Koakuma is busy (HTTP {status}); its listing checks wait {} s",
                    wait / 1000
                ),
            );
        }
        Err(e) => {
            // Anything else (the key refused, the site down): the rest are dropped, asked
            // again when a listing shows them.
            next(now + interval)?;
            KOAKUMA_CHECKS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
            L::warn(
                "browser",
                format!("Koakuma could not be asked about listed galleries: {e:?}"),
            );
        }
    }
    Ok(true)
}

/// The gallery here that a gallery page's own gallery most likely is, or is a newer version
/// of, when none is linked to it: what a listing would mark it as, by the page's title
/// (`title`, or `title_jpn`) and page count. As (what to call it, its id, what to say).
fn likely_here(conn: &Connection, page: &Value) -> Result<Option<(&'static str, i64, String)>> {
    let s = |k: &str| page[k].as_str().unwrap_or("").trim().to_string();
    let listed: Vec<Listed> = [s("title"), s("title_jpn")]
        .into_iter()
        .filter(|t| !t.is_empty())
        .map(|title| Listed {
            url: s("url"),
            title,
            pages: page["pages"].as_i64().unwrap_or(0),
            origin: s("origin"),
        })
        .collect();
    // The version chain says so, not just the title.
    let sure = |ix: &MarkIndex| {
        [s("url"), s("origin")]
            .iter()
            .filter_map(|u| link_key(u))
            .any(|k| ix.newest.contains_key(&k))
    };
    for (mark, id) in marks_by_gallery(conn, &listed)? {
        let Some(gallery_id) = id else { continue };
        return Ok(match mark {
            Mark::Have(folder) => {
                let text = Known::Have { gallery_id, folder }.describe();
                Some(("have", gallery_id, text))
            }
            Mark::Newer(folder) if sure(&*mark_index(conn)?) => {
                let text = Known::OlderVersion { gallery_id, folder }.describe();
                Some(("newer", gallery_id, text))
            }
            Mark::Newer(folder) => Some((
                "newer",
                gallery_id,
                format!("Likely a newer version of {folder}, which is in your library"),
            )),
            Mark::Likely(folder) => Some((
                "likely",
                gallery_id,
                format!("Likely in your library already (the same title): {folder}"),
            )),
            Mark::None => None,
        });
    }
    Ok(None)
}

/// Whether the library has this gallery, or the one it replaces (one marked for deletion
/// doesn't count).
pub fn known(conn: &Connection, url: &str, parent: &str) -> Result<Option<Known>> {
    if let Some((gallery_id, folder)) = kept_here(conn, url)? {
        return Ok(Some(Known::Have { gallery_id, folder }));
    }
    if !parent.is_empty() {
        if let Some((gallery_id, folder)) = kept_here(conn, parent)? {
            return Ok(Some(Known::OlderVersion { gallery_id, folder }));
        }
    }
    // Asked for from an older copy here, several versions back.
    Ok(match Numbered::of(url) {
        Some(n) => wanted_for(conn, n)?
            .map(|(gallery_id, folder)| Known::OlderVersion { gallery_id, folder }),
        None => None,
    })
}

/// A gallery on a site that says its versions, by its number there. Koakuma has numbers of
/// its own, which mean nothing on E-Hentai: the two are never compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Numbered {
    koakuma: bool,
    number: i64,
}

impl Numbered {
    fn of(url: &str) -> Option<Numbered> {
        if let Some((number, _)) = pandeh_core::chain::gallery_ids(url) {
            return Some(Numbered {
                koakuma: false,
                number,
            });
        }
        let (p, c) = recognise(url)?;
        (p.site() == crate::schale::SITE && !crate::schale::old_numbering(url)).then_some(())?;
        Some(Numbered {
            koakuma: true,
            number: c.id.parse().ok()?,
        })
    }

    /// The setting it is noted under when asked for (WANTED).
    fn key(self) -> String {
        let site = if self.koakuma { "koakuma:" } else { "" };
        format!("{WANTED}{site}{}", self.number)
    }

    /// Whether the gallery `url` links to was uploaded to the same site before this one.
    fn after(self, url: &str) -> bool {
        Numbered::of(url).is_some_and(|o| o.koakuma == self.koakuma && o.number < self.number)
    }

    /// Whether this, asked for as a newer version, can be one of the gallery `url` links to. On
    /// Koakuma any other gallery: galleries merged there needn't be numbered by age.
    fn replaces(self, url: &str) -> bool {
        self.after(url) || self.koakuma && Numbered::of(url).is_some_and(|o| o.koakuma && o != self)
    }
}

/// Settings "newer_for:<site number>" ("newer_for:koakuma:<number>"): "<gallery id> <when, ms> <1 until its page opened>",
/// for each newest version asked for from the copy here it replaces, and after that the ids
/// of the other copies it is to replace too.
const WANTED: &str = "newer_for:";
/// The page opens right after the click: later, opening it is just browsing.
const WANTED_OPENS_MS: i64 = 5 * 60_000;

/// "Download the newest version" on a copy here: `url` (E-Hentai, ExHentai or Koakuma) is to
/// replace `gallery_id`. Its page, opened in the browser now, goes on to its archive choices
/// (Koakuma's: sends PandEH its pictures' list), and once downloaded it takes over from that copy, however many versions lie between.
pub fn want_newer(conn: &Connection, gallery_id: i64, url: &str, now_ms: i64) -> Result<()> {
    wanted(conn, &[gallery_id], url, now_ms, true)
}

/// The same for several copies compared (Dupe Checker → Newer versions), the nearest to it
/// first: it replaces all of them, also those linked to nothing or with updates turned off.
pub fn want_newer_for(conn: &Connection, copies: &[i64], url: &str, now_ms: i64) -> Result<()> {
    wanted(conn, copies, url, now_ms, true)
}

/// The same for one PandEH downloads itself: opening its page in the browser is just browsing.
pub(crate) fn replaces(conn: &Connection, gallery_id: i64, url: &str, now_ms: i64) -> Result<()> {
    wanted(conn, &[gallery_id], url, now_ms, false)
}

fn wanted(conn: &Connection, copies: &[i64], url: &str, now_ms: i64, opens: bool) -> Result<()> {
    let Some(n) = Numbered::of(url) else {
        anyhow::bail!("not an E-Hentai, ExHentai or Koakuma gallery link")
    };
    // Those never downloaded are forgotten as sent pages are.
    let old: Vec<String> = {
        let mut st =
            conn.prepare("SELECT key, value FROM settings WHERE key LIKE 'newer_for:%'")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let rows: Vec<_> = rows.collect::<pandeh_core::rusqlite::Result<_>>()?;
        rows.into_iter()
            .filter(|(_, v)| {
                Wanted::parse(v).is_none_or(|w| w.at < now_ms - PENDING_DAYS * 86_400_000)
            })
            .map(|(k, _)| k)
            .collect()
    };
    for key in old {
        conn.execute("DELETE FROM settings WHERE key=?1", [key])?;
    }
    // Asked for from several copies before, and now from one: it still replaces them all.
    let mut copies = copies.to_vec();
    if let Some(w) = Wanted::read(conn, n) {
        if w.copies.len() > 1 {
            copies.extend(
                w.copies
                    .iter()
                    .filter(|id| !copies.contains(id))
                    .copied()
                    .collect::<Vec<_>>(),
            );
        }
    }
    Wanted {
        copies,
        at: now_ms,
        opens,
    }
    .save(conn, n)
}

/// A newest version asked for (WANTED).
struct Wanted {
    /// The copies here it is to replace. More than one: the user picked them out.
    copies: Vec<i64>,
    at: i64,
    /// Its page wasn't opened yet.
    opens: bool,
}

impl Wanted {
    fn parse(v: &str) -> Option<Wanted> {
        let mut p = v.split(' ');
        let id = p.next()?.parse().ok()?;
        let (at, opens) = (p.next()?.parse().ok()?, p.next()? == "1");
        let copies = std::iter::once(id).chain(p.filter_map(|n| n.parse().ok()));
        Some(Wanted {
            copies: copies.collect(),
            at,
            opens,
        })
    }

    fn read(conn: &Connection, of: Numbered) -> Option<Wanted> {
        Wanted::parse(&pandeh_core::db::get_setting(conn, &of.key())?)
    }

    fn save(&self, conn: &Connection, of: Numbered) -> Result<()> {
        let Some((first, more)) = self.copies.split_first() else {
            anyhow::bail!("no copy to replace")
        };
        let mut v = format!("{first} {} {}", self.at, self.opens as u8);
        for id in more {
            v += &format!(" {id}");
        }
        pandeh_core::db::set_setting(conn, &of.key(), &v)
    }
}

/// The copy here that site gallery `of` was asked for to replace: (id, folder name). Only
/// while it is still here and linked to an older version (a lower number); of several, the
/// first that is.
fn wanted_for(conn: &Connection, of: Numbered) -> Result<Option<(i64, String)>> {
    let Some(w) = Wanted::read(conn, of) else {
        return Ok(None);
    };
    for id in w.copies {
        let older = pandeh_core::db::sources(conn, id)?
            .iter()
            .any(|(u, _)| of.replaces(u));
        if !older {
            continue;
        }
        let found = conn
            .query_row(
                "SELECT id, folder_name FROM galleries WHERE id=?1 AND missing=0
                    AND id NOT IN (SELECT gallery_id FROM delete_queue)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

/// Whether the gallery page just opened is one asked for a moment ago, to go on to its
/// archive choices: once only, and never for a page opened any other way.
fn opens_wanted(conn: &Connection, url: &str, now_ms: i64) -> Result<bool> {
    let Some(n) = Numbered::of(url) else {
        return Ok(false);
    };
    let Some(mut w) = Wanted::read(conn, n).filter(|w| w.opens) else {
        return Ok(false);
    };
    w.opens = false;
    w.save(conn, n)?;
    Ok(now_ms - w.at < WANTED_OPENS_MS)
}

/// Tagsets exported from My Tags in the browser, until PandEH's window takes them.
static MYTAGS: Mutex<Option<Vec<pandeh_core::styles::ImportedSet>>> = Mutex::new(None);

pub fn take_mytags() -> Option<Vec<pandeh_core::styles::ImportedSet>> {
    MYTAGS.lock().ok()?.take()
}

/// As `known`, and failing that by the original gallery's link (a mirror's page: a gallery
/// here linked to the E-Hentai original is found from its panda.chaika.moe page).
pub fn known_or_origin(
    conn: &Connection,
    url: &str,
    parent: &str,
    origin: &str,
) -> Result<Option<Known>> {
    match known(conn, url, parent)? {
        None if !origin.is_empty() => known(conn, origin, ""),
        k => Ok(k),
    }
}

/// What a gallery page says of its versions, kept for copies here (`version_links`): the
/// copy linked to `parent` (the version this page's gallery replaces) is older than the one
/// linked to `url`, which is older than those linked to `newer`. Only for sites whose
/// version history isn't read from the site itself (E-Hentai's is, see pandeh_core::chain).
pub fn record_versions(conn: &Connection, url: &str, parent: &str, newer: &[&str]) -> Result<()> {
    let Some((p, _)) = recognise(url) else {
        return Ok(());
    };
    if p.site() == crate::ehentai::SITE || p.pace_key() == crate::ehentai::SITE {
        return Ok(());
    }
    let now = pandeh_core::now_ms();
    let here = linked_to(conn, url)?.map(|h| h.0);
    let older = if parent.is_empty() {
        None
    } else {
        linked_to(conn, parent)?.map(|h| h.0)
    };
    if let (Some(o), Some(h)) = (older, here) {
        pandeh_core::chain::record_link(conn, o, h, p.site(), now)?;
    }
    for n in newer {
        if let (Some(h), Some((n, _))) = (here, linked_to(conn, n)?) {
            pandeh_core::chain::record_link(conn, h, n, p.site(), now)?;
        }
    }
    Ok(())
}

/// The site lists newer versions of a gallery here (`newer`, their links): marks it
/// `internal:newer copy` when one of them is in the library too, else `internal:newer version`, and
/// says which.
pub fn newer_versions(conn: &Connection, gallery_id: i64, newer: &[&str]) -> Result<String> {
    // Which is the newest, for Download the newest version.
    let last = newer
        .iter()
        .filter_map(|u| {
            Some((
                Numbered::of(u).filter(|n| n.koakuma)?.number,
                recognise(u)?.1.url,
            ))
        })
        .max();
    let own = pandeh_core::db::sources(conn, gallery_id)?
        .into_iter()
        .map(|(u, _)| u)
        .find(|u| Numbered::of(u).is_some_and(|n| n.koakuma));
    if let (Some((_, newest)), Some(own)) = (last, own) {
        pandeh_core::chain::set_newest(conn, gallery_id, &own, Some(&newest))?;
    }
    let mut here = None;
    for url in newer {
        if let Some((id, folder)) = kept_here(conn, url)?.filter(|(id, _)| *id != gallery_id) {
            here = Some((id, folder));
        }
    }
    pandeh_core::internal::set(
        conn,
        gallery_id,
        pandeh_core::internal::NEWER_COPY,
        here.is_some(),
    )?;
    pandeh_core::internal::set(
        conn,
        gallery_id,
        pandeh_core::internal::NEWER_VERSION,
        here.is_none(),
    )?;
    Ok(match here {
        Some((_, folder)) => format!("You have the newer version too: {folder}"),
        None => "The site has a newer version, not in your library".to_string(),
    })
}

/// A newer version of a gallery was downloaded and linked to `gallery_id`: what you gave
/// each older copy is carried over to it first (as Use the newer one does: rating,
/// favorite, tags you added, collections, links, comment, reading place; nothing the newer
/// copy has already is replaced), then the older copy is marked for deletion, to be looked
/// over in Tools → Delete queue (nothing is removed here). Each is one Undo entry, which
/// takes the carry-over back and the older copy off the queue. Older means the page's
/// "Parent:" (`parent`, the version it replaces), and older versions in its chain when
/// that is known already. One with updates turned off is left as it is, unless it is one of
/// several copies the user asked this version for. Returns their folder names.
pub fn mark_replaced(
    conn: &Connection,
    gallery_id: i64,
    parent: &str,
    now_ms: i64,
) -> Result<Vec<String>> {
    let mut old: Vec<(i64, String)> = Vec::new();
    if !parent.is_empty() {
        if let Some(found) = linked_to(conn, parent)?.filter(|(id, _)| *id != gallery_id) {
            old.push(found);
        }
    }
    let mut st = conn.prepare(
        "SELECT c.gallery_id, g.folder_name FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id
          JOIN gallery_chain me ON me.gallery_id=?1
          WHERE c.first_gid=me.first_gid AND c.gid<me.gid AND c.gallery_id<>?1 AND g.missing=0",
    )?;
    for row in st.query_map([gallery_id], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })? {
        let row = row?;
        if !old.iter().any(|o| o.0 == row.0) {
            old.push(row);
        }
    }
    // Asked for from a copy here (Download the newest version): that one, and the other
    // versions of it here that are older than this.
    let numbers: Vec<Numbered> = pandeh_core::db::sources(conn, gallery_id)?
        .iter()
        .filter_map(|(u, _)| Numbered::of(u))
        .collect();
    let mut picked: Vec<i64> = Vec::new();
    for n in &numbers {
        // Asked for from several copies compared: all of them, whatever they are linked to.
        if wanted_for(conn, *n)?.is_some() {
            let copies = Wanted::read(conn, *n).map_or(Vec::new(), |w| w.copies);
            if copies.len() > 1 {
                picked.extend(copies.into_iter().filter(|id| *id != gallery_id));
            }
        }
        let Some(asked) = wanted_for(conn, *n)?.filter(|(id, _)| *id != gallery_id) else {
            continue;
        };
        let mut st = conn.prepare(
            "SELECT c.gallery_id, g.folder_name FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id
              JOIN gallery_chain old ON old.gallery_id=?1
              WHERE c.first_gid=old.first_gid AND c.gid<?2 AND c.gallery_id<>?3 AND g.missing=0",
        )?;
        // The chain is E-Hentai's: its numbers say nothing of a Koakuma gallery.
        let others: Vec<(i64, String)> = if n.koakuma {
            Vec::new()
        } else {
            st.query_map(params![asked.0, n.number, gallery_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<pandeh_core::rusqlite::Result<_>>()?
        };
        for row in std::iter::once(asked).chain(others) {
            if !old.iter().any(|o| o.0 == row.0) {
                old.push(row);
            }
        }
    }
    // The same gallery, here already in a copy noticeably smaller than on the site (images
    // scraped or missing pages): the full one just downloaded replaces it.
    for row in smaller_copies(conn, gallery_id)? {
        if !old.iter().any(|o| o.0 == row.0) {
            old.push(row);
        }
    }
    // In the order given: where two have something of yours that only one can pass on (a
    // rating, an edited title), the first one's is kept.
    for id in picked.iter().rev() {
        let row = conn
            .query_row(
                "SELECT id, folder_name FROM galleries WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some(row) = row {
            old.retain(|o| o.0 != *id);
            old.insert(0, row);
        }
    }
    let mut marked = Vec::new();
    for (id, folder) in old {
        // Gone from disk already: what is yours on it moves, and it is forgotten.
        let missing: bool =
            conn.query_row("SELECT missing<>0 FROM galleries WHERE id=?1", [id], |r| {
                r.get(0)
            })?;
        if missing && picked.contains(&id) {
            pandeh_core::versions::use_instead(
                conn,
                id,
                gallery_id,
                pandeh_core::trash::reason::NEWER_DOWNLOAD,
                pandeh_core::history::CARRIED_BY_DOWNLOAD,
            )?;
            continue;
        }
        let queued_already: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1)",
            [id],
            |r| r.get(0),
        )?;
        if queued_already
            || !picked.contains(&id)
                && pandeh_core::internal::has(conn, id, pandeh_core::internal::UPDATES_OFF)?
        {
            continue;
        }
        let done = pandeh_core::versions::carry_over(conn, id, gallery_id)?;
        conn.execute(
            "INSERT OR IGNORE INTO delete_queue(gallery_id, added_at, reason) VALUES (?1, ?2, ?3)",
            params![id, now_ms, pandeh_core::trash::reason::NEWER_DOWNLOAD],
        )?;
        let names = pandeh_core::history::what(conn, &[id, gallery_id]);
        pandeh_core::history::record_carry(
            conn,
            id,
            gallery_id,
            &done,
            true,
            &format!("{}: {names}", pandeh_core::history::CARRIED_BY_DOWNLOAD),
        )?;
        L::info(
            "download",
            format!("{folder}: a newer version was downloaded; your rating, tags, collections and reading place moved to it, and this copy is marked for deletion (Tools → Delete queue)"),
        );
        marked.push(folder);
    }
    for n in numbers {
        conn.execute("DELETE FROM settings WHERE key=?1", [n.key()])?;
    }
    Ok(marked)
}

/// For the page's status: " (downloaded image by image)" when the copy here came that way
/// (internal:image download), with what Archive Download would do about it when it is the
/// smaller one; "" otherwise.
fn scraped_note(conn: &Connection, gallery_id: i64) -> Result<String> {
    if !pandeh_core::internal::has(conn, gallery_id, pandeh_core::internal::IMAGE_DOWNLOAD)? {
        return Ok(String::new());
    }
    Ok(if is_smaller(conn, gallery_id)? {
        " (downloaded image by image; Archive Download replaces it)".into()
    } else {
        " (downloaded image by image)".into()
    })
}

/// The gallery is marked smaller than on the site (internal:smaller than on site).
fn is_smaller(conn: &Connection, gallery_id: i64) -> Result<bool> {
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM galleries g WHERE g.id=?1 AND {})",
        pandeh_core::status::Marker::SmallerThanSite.sql()
    );
    Ok(conn.query_row(&sql, [gallery_id], |r| r.get(0))?)
}

/// Other copies here of the gallery `gallery_id` is linked to (the same gallery number on
/// E-Hentai or ExHentai) that are marked smaller than on the site: (id, folder name).
pub fn smaller_copies(conn: &Connection, gallery_id: i64) -> Result<Vec<(i64, String)>> {
    let urls: Vec<String> = {
        let mut st = conn.prepare("SELECT url FROM gallery_sources WHERE gallery_id=?1")?;
        let rows = st.query_map([gallery_id], |r| r.get(0))?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let smaller = pandeh_core::status::Marker::SmallerThanSite.sql();
    let mut out: Vec<(i64, String)> = Vec::new();
    for url in urls {
        let Some((number, _)) = pandeh_core::chain::gallery_ids(&url) else {
            continue;
        };
        let mut st = conn.prepare(&format!(
            "SELECT DISTINCT g.id, g.folder_name FROM galleries g JOIN gallery_sources s ON s.gallery_id=g.id
              WHERE s.url LIKE ?1 AND g.id<>?2 AND g.missing=0 AND {smaller}"
        ))?;
        for row in st.query_map(params![format!("%/g/{number}/%"), gallery_id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })? {
            let row = row?;
            if !out.iter().any(|o: &(i64, String)| o.0 == row.0) {
                out.push(row);
            }
        }
    }
    Ok(out)
}

/// The gallery number in an archive server link (…/archive/<gid>/…).
fn archive_gid(url: &str) -> Option<String> {
    let rest = url.split("/archive/").nth(1)?;
    let gid = rest.split('/').next()?;
    (!gid.is_empty() && gid.bytes().all(|b| b.is_ascii_digit())).then(|| gid.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_script_is_told_apart() {
        let now = script_version();
        assert!(!now.is_empty() && now.contains('.'));
        assert!(!script_outdated(now));
        assert!(script_outdated(""), "scripts before 1.33 say nothing");
        assert!(script_outdated("1.32"));
        assert!(script_outdated("0.99"));
        assert!(!script_outdated("99.0"));
        assert!(!script_outdated(&format!("{now}.1")));
    }

    // Only what is refused before anything is saved: a real save would replace the
    // sign-in kept in this computer's credential store.
    #[test]
    fn a_sign_in_from_the_browser_is_checked_as_the_boxes_check_it() {
        let from = |pairs: &'static [(&'static str, &'static str)]| {
            move |n: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, v)| v.to_string())
            }
        };
        let err = |r: Result<String>| format!("{:#}", r.unwrap_err());
        assert!(err(save_sign_in(&from(&[]))).contains("no Member ID"));
        assert!(err(save_sign_in(&from(&[("ipb_member_id", "123")]))).contains("no Pass hash"));
        assert!(err(save_sign_in(&from(&[
            ("ipb_member_id", "12a"),
            ("ipb_pass_hash", "0123456789abcdef0123456789abcdef")
        ])))
        .contains("should be a number"));
        assert!(err(save_sign_in(&from(&[
            ("ipb_member_id", "123"),
            ("ipb_pass_hash", "short")
        ])))
        .contains("32 letters"));
        assert!(err(save_nexus_sign_in(&from(&[]))).contains("no session cookie"));
        assert!(err(save_nexus_sign_in(&from(&[("session", "abc")]))).contains("too short"));
    }
}
