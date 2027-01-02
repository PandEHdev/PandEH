//! Archive downloads, independent of the browser: a persistent queue, several
//! at once (up to 10, the archive servers' own limit), resumed where they
//! stopped (a `.part` file and an HTTP range request), retried on network
//! errors. Only links already obtained are downloaded: requesting an archive on
//! E-Hentai (which spends GP) stays in the browser, but for newer versions when the
//! user turned that on (see newer). HentaiNexus's download links need the user's
//! sign-in, sent only to its own hosts.

use anyhow::{Context, Result};
use pandeh_core::log as L;
use pandeh_core::rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The archive servers allow this many at once per user.
pub const MAX_AT_ONCE: usize = 10;
/// Tries that break off before a download is marked failed, counted across restarts.
/// Kept low on purpose: every try downloads from the archive server again, and
/// it allows only so many bytes per gallery ("You have clocked too many
/// downloaded bytes on this gallery"), after which even the browser is refused.
pub const MAX_FAILURES: i64 = 2;
/// Image by image: how often one picture is asked for again, before the download counts as
/// having failed once.
const PICTURE_RETRIES: usize = 2;

/// The archive server's notice that this gallery's download allowance is used up.
fn limit_reached(page: &str) -> Option<String> {
    page.contains("clocked too many downloaded bytes").then(|| {
        "The archive server says this gallery's download allowance is used up (\"You have clocked too many downloaded bytes on this gallery\"). PandEH will not try again; download it by hand in the browser later."
            .to_string()
    })
}

/// Why a download failed for good, with what to do instead.
fn give_up_message(why: &str, by_images: bool) -> String {
    if by_images {
        return format!("{why}. Stopped after {MAX_FAILURES} tries. The pages fetched so far are kept: Retry carries on from there.");
    }
    format!(
        "{why}. Stopped after {MAX_FAILURES} tries: each try downloads from the archive server again, and too many use up its allowance for this gallery (\"You have clocked too many downloaded bytes on this gallery\"). Download it by hand in the browser instead (Archive Download on the gallery page), or Retry once more."
    )
}

/// An open download: the HTTP status, the full size if known, and the body.
pub struct Body {
    pub status: u16,
    /// Size of the whole file (from Content-Range, else Content-Length plus the offset).
    pub total: Option<u64>,
    pub content_type: String,
    /// Where the server says the bytes start (Content-Range), on a partial reply.
    pub range_start: Option<u64>,
    /// The reply's range headers, for the log when a resume is refused.
    pub range_note: String,
    /// The file name the server gives it (Content-Disposition), without its extension.
    pub file_name: Option<String>,
    pub reader: Box<dyn Read + Send>,
}

/// Where downloads come from: the network, or a stand-in for tests.
pub trait Fetch: Send + Sync {
    /// Ask for `url` from byte `from` on.
    fn open(&self, url: &str, from: u64) -> Result<Body>;
    /// A file that needs the site's sign-in (an original image): `cookie` goes only to
    /// E-Hentai's and ExHentai's own hosts, never to the image server they send on to.
    fn open_signed(&self, url: &str, _cookie: Option<&str>) -> Result<Body> {
        self.open(url, 0)
    }
    /// A web page as text, with the site's sign-in (`cookie`, only ever sent to
    /// E-Hentai's and ExHentai's own hosts): for downloads image by image.
    fn page(&self, url: &str, _cookie: Option<&str>) -> Result<(u16, String)> {
        let body = self.open(url, 0)?;
        let mut text = String::new();
        body.reader.take(8 << 20).read_to_string(&mut text)?;
        Ok((body.status, text))
    }
    /// Send a form to E-Hentai or ExHentai with the sign-in: how an archive is asked for.
    /// It can cost GP, so only `newer` does it, and a stand-in that doesn't say how refuses.
    fn submit(&self, _url: &str, _form: &str, _cookie: Option<&str>) -> Result<(u16, String)> {
        anyhow::bail!("nothing can be sent from here")
    }
}

/// The real network.
pub struct HttpFetch {
    agent: ureq::Agent,
}

impl Default for HttpFetch {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(30)))
            // Archive servers are slow: a large archive can take many minutes, so there is
            // no limit on the whole file, only on a stall (no data at all for two minutes).
            // Each read restarts the clock. (timeout_recv_body is the whole body's budget.)
            .timeout_recv_response(Some(Duration::from_secs(120)))
            .timeout_per_read(Some(Duration::from_secs(120)))
            .user_agent("Mozilla/5.0 (compatible; gallery-archive-download)")
            .build()
            .into();
        HttpFetch { agent }
    }
}

/// The file name in a Content-Disposition header (`filename*=UTF-8''…` preferred,
/// else `filename="…"`), without its archive extension.
pub fn disposition_name(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for part in header.split(';').map(str::trim) {
        if let Some(v) = part.strip_prefix("filename*=") {
            // RFC 5987: charset'language'percent-encoded
            let v = v.splitn(3, '\'').nth(2).unwrap_or(v);
            let mut bytes = Vec::new();
            let b = v.as_bytes();
            let mut i = 0;
            while i < b.len() {
                if b[i] == b'%' {
                    if let Some(x) = b
                        .get(i + 1..i + 3)
                        .and_then(|h| std::str::from_utf8(h).ok())
                        .and_then(|h| u8::from_str_radix(h, 16).ok())
                    {
                        bytes.push(x);
                        i += 3;
                        continue;
                    }
                }
                bytes.push(b[i]);
                i += 1;
            }
            extended = Some(String::from_utf8_lossy(&bytes).into_owned());
        } else if let Some(v) = part.strip_prefix("filename=") {
            plain = Some(v.trim_matches('"').to_string());
        }
    }
    let name = extended.or(plain)?;
    let name = name.rsplit(['/', '\\']).next().unwrap_or(&name).trim();
    let lower = name.to_lowercase();
    let stem = [".zip", ".cbz", ".rar", ".7z"]
        .iter()
        .find(|e| lower.ends_with(*e))
        .map_or(name, |e| &name[..name.len() - e.len()]);
    let stem = stem.trim();
    (!stem.is_empty()).then(|| stem.to_string())
}

/// What a finished download is called: a name chosen by hand, or else the naming template
/// filled from HentaiNexus's own file name (the title with the magazine or event, as the
/// browser saves it) or the name it was queued with.
fn final_name(conn: &Connection, id: i64, url: &str, queued: &str, server: Option<&str>) -> String {
    // A name chosen by hand comes first.
    let chosen: String = conn
        .query_row("SELECT rename_to FROM downloads WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap_or_default();
    if !chosen.trim().is_empty() {
        return safe_name(&chosen);
    }
    // HentaiNexus's own name says more (the magazine or event); every other download is
    // named from the title it was queued with. Either goes through the naming template.
    // Without a listing badge an older companion read into the title ("Likely[Artist] …").
    let queued = &crate::companion::without_badge(queued);
    let source = server
        .filter(|_| crate::hentainexus::is_download(url))
        .unwrap_or(queued);
    let template = pandeh_core::db::get_setting(conn, "download_template")
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "{original}".into());
    // The site's tags (sent by the browser) fill in what the title leaves out: a title
    // without "[Circle (Artist)]" gets them from its group and artist tags.
    let data: String = conn
        .query_row("SELECT data FROM downloads WHERE id=?1", [id], |r| r.get(0))
        .unwrap_or_default();
    let tags: Vec<(String, String)> = serde_json::from_str::<serde_json::Value>(&data)
        .ok()
        .and_then(|v| v.get("tags").and_then(|t| t.as_array()).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|t| {
            t.as_str()?
                .split_once(':')
                .map(|(n, v)| (n.trim().to_lowercase(), v.trim().to_lowercase()))
        })
        .collect();
    let parts = pandeh_core::rename::parts_with_tags(source, source, &tags);
    let filled = safe_name(&pandeh_core::meta::fill_parts(&template, &parts, source));
    if filled.trim().is_empty() {
        queued.to_string()
    } else {
        filled
    }
}

/// A download that needs the user's sign-in on its site, which is missing or no
/// longer accepted: trying again will not help.
#[derive(Debug)]
pub struct SignInNeeded(pub String);

impl std::fmt::Display for SignInNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignInNeeded {}

/// The sign-in a download link needs (HentaiNexus's `/zip/<id>`), kept like the
/// lookup's in the credential store; and the file's own link it redirects to.
fn signed_in_link(agent: &ureq::Agent, url: &str) -> Result<(String, String)> {
    use crate::hentainexus as hn;
    let none = || {
        SignInNeeded("HentaiNexus downloads need your sign-in: add its cookies in Settings → Lookup → HentaiNexus account".into())
    };
    let expired = || {
        SignInNeeded("HentaiNexus did not accept the saved sign-in (expired, or signed out): copy its cookies from the browser again in Settings → Lookup".into())
    };
    let cookie = crate::net::session(hn::SITE).ok_or_else(none)?;
    // An old link without encryption: the sign-in only goes over https.
    let url = &url.replacen("http://", "https://", 1);
    // The redirect is read, not followed: it says where the file is, or that the sign-in is not accepted.
    let resp = agent
        .get(url)
        .header("Cookie", &cookie)
        .config()
        .max_redirects(0)
        .build()
        .call()?;
    let status = resp.status().as_u16();
    let location = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    match status {
        301 | 302 | 303 | 307 | 308 if !location.is_empty() => {
            let next = if location.starts_with('/') {
                format!("https://hentainexus.com{location}")
            } else {
                location
            };
            if next.contains("/login") || !hn::own_host(&next) {
                return Err(expired().into());
            }
            Ok((next, cookie))
        }
        // A page instead of a redirect: the sign-in page, most likely.
        200 => Err(expired().into()),
        401 | 403 => Err(expired().into()),
        s => anyhow::bail!("HentaiNexus answered HTTP {s}"),
    }
}

impl Fetch for HttpFetch {
    fn open(&self, url: &str, from: u64) -> Result<Body> {
        // A link that needs the sign-in is turned into the file's own link first (one
        // request each try, since that link may not last).
        let (url, cookie) = if crate::hentainexus::is_download(url) {
            let (next, cookie) = signed_in_link(&self.agent, url)?;
            (next, Some(cookie))
        } else {
            (url.to_string(), None)
        };
        let get = |url: &str, cookie: Option<&str>| {
            let mut req = self.agent.get(url);
            if from > 0 {
                req = req.header("Range", format!("bytes={from}-"));
            }
            match cookie {
                // With the sign-in, redirects are not followed blindly: the cookie must not go along to another host.
                Some(c) => req
                    .header("Cookie", c)
                    .config()
                    .max_redirects(0)
                    .build()
                    .call(),
                None => req.call(),
            }
        };
        // Only ever to the site's own hosts.
        let mut resp = get(
            &url,
            cookie
                .as_deref()
                .filter(|_| crate::hentainexus::own_host(&url)),
        )?;
        if cookie.is_some() && resp.status().is_redirection() {
            let next = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let next = if next.starts_with('/') {
                format!(
                    "https://{}{next}",
                    url.split('/').nth(2).unwrap_or("hentainexus.com")
                )
            } else {
                next
            };
            if next.contains("/login") {
                return Err(SignInNeeded("HentaiNexus did not accept the saved sign-in (expired, or signed out): copy its cookies from the browser again in Settings → Lookup".into()).into());
            }
            resp = get(
                &next,
                cookie
                    .as_deref()
                    .filter(|_| crate::hentainexus::own_host(&next)),
            )?;
        }
        let status = resp.status().as_u16();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        // "bytes 1000-1999/2000": the part after the slash is the whole size.
        let total = header("content-range")
            .and_then(|r| r.rsplit('/').next().and_then(|t| t.trim().parse().ok()))
            .or_else(|| {
                header("content-length")
                    .and_then(|l| l.trim().parse::<u64>().ok())
                    .map(|l| if status == 206 { l + from } else { l })
            });
        let content_type = header("content-type").unwrap_or_default();
        // "bytes 1000-1999/2000": where this part starts.
        let range_start = header("content-range").and_then(|r| {
            r.trim()
                .strip_prefix("bytes ")?
                .split('-')
                .next()?
                .trim()
                .parse()
                .ok()
        });
        let range_note = [
            "content-range",
            "accept-ranges",
            "content-length",
            "content-type",
        ]
        .iter()
        .map(|h| format!("{h}: {}", header(h).unwrap_or_else(|| "(none)".into())))
        .collect::<Vec<_>>()
        .join(", ");
        let file_name = header("content-disposition").and_then(|d| disposition_name(&d));
        let reader = Box::new(resp.into_body().into_reader());
        Ok(Body {
            status,
            total,
            content_type,
            range_start,
            range_note,
            file_name,
            reader,
        })
    }

    fn open_signed(&self, url: &str, cookie: Option<&str>) -> Result<Body> {
        let host = url.split('/').nth(2).unwrap_or("");
        let own = url.starts_with("https://") && (host == "e-hentai.org" || host == "exhentai.org");
        let Some(c) = cookie.filter(|_| own) else {
            return self.open(url, 0);
        };
        // Signed in at the site; where it sends the file is followed without the sign-in.
        let resp = self
            .agent
            .get(url)
            .header("Cookie", c)
            .config()
            .max_redirects(0)
            .build()
            .call()?;
        if resp.status().is_redirection() {
            let next = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let next = if next.starts_with('/') {
                format!("https://{host}{next}")
            } else {
                next
            };
            anyhow::ensure!(
                next.starts_with("http"),
                "the site sent the original nowhere"
            );
            return self.open(&next, 0);
        }
        let status = resp.status().as_u16();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let total = header("content-length").and_then(|l| l.trim().parse().ok());
        let content_type = header("content-type").unwrap_or_default();
        let reader = Box::new(resp.into_body().into_reader());
        Ok(Body {
            status,
            total,
            content_type,
            range_start: None,
            range_note: String::new(),
            file_name: None,
            reader,
        })
    }

    fn page(&self, url: &str, cookie: Option<&str>) -> Result<(u16, String)> {
        let host = url.split('/').nth(2).unwrap_or("");
        let own = url.starts_with("https://") && (host == "e-hentai.org" || host == "exhentai.org");
        let mut req = self.agent.get(url);
        if let Some(c) = cookie.filter(|_| own) {
            // Not followed elsewhere with the sign-in on it.
            req = req.header("Cookie", c);
        }
        let resp = req
            .config()
            .max_redirects(if own && cookie.is_some() { 0 } else { 5 })
            .build()
            .call()?;
        let status = resp.status().as_u16();
        let text = resp
            .into_body()
            .with_config()
            .limit(8 << 20)
            .read_to_string()?;
        Ok((status, text))
    }

    fn submit(&self, url: &str, form: &str, cookie: Option<&str>) -> Result<(u16, String)> {
        let host = url.split('/').nth(2).unwrap_or("");
        anyhow::ensure!(
            url.starts_with("https://") && (host == "e-hentai.org" || host == "exhentai.org"),
            "not a page of E-Hentai's or ExHentai's"
        );
        // Sent once: a second try could pay twice.
        let resp = self
            .agent
            .post(url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Cookie", cookie.unwrap_or(""))
            .config()
            .max_redirects(0)
            .build()
            .send(form)?;
        let status = resp.status().as_u16();
        let text = resp
            .into_body()
            .with_config()
            .limit(8 << 20)
            .read_to_string()?;
        Ok((status, text))
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// Where finished archives go (best inside a library folder, so a scan picks them up).
    pub dir: PathBuf,
    /// At most this many at once (1 to 10).
    pub at_once: usize,
    /// Save as .cbz instead of .zip.
    pub cbz: bool,
    /// Downloads image by image: seconds between page loads (IMAGE_GAP_MIN at least).
    pub image_gap_secs: u64,
    /// Downloads image by image stop at this share of the image limit, in percent
    /// (IMAGE_CEILING_MAX at most).
    pub image_ceiling_pct: u8,
    /// Downloads image by image take each page's original file (Download original)
    /// instead of the picture the viewer shows: about 10 hits of the image limit per MB.
    pub image_originals: bool,
}

/// The least time between page loads image by image: faster led to temporary bans.
pub const IMAGE_GAP_MIN: u64 = 3;
/// The most of the image limit downloads image by image may use, in percent: the rest is
/// left for browsing, and as a margin against a limit ban.
pub const IMAGE_CEILING_MAX: u8 = 70;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dir: PathBuf::new(),
            at_once: 3,
            cbz: false,
            image_gap_secs: IMAGE_GAP_MIN,
            image_ceiling_pct: IMAGE_CEILING_MAX,
            image_originals: false,
        }
    }
}

/// A download as listed.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: i64,
    pub url: String,
    pub gallery_url: String,
    pub name: String,
    pub state: String,
    pub done: u64,
    pub total: u64,
    pub error: String,
    pub dest: String,
    /// Linked to its gallery after being scanned.
    pub linked: bool,
    /// How it relates to the library ("Already in your library: ..."), if at all.
    pub note: String,
    /// The gallery page the browser sent with it (JSON), if any.
    pub data: String,
    pub added_at: i64,
    pub finished_at: Option<i64>,
    /// A name chosen by hand while it was not finished: it is saved under it.
    pub rename_to: String,
    /// Downloaded image by image from the gallery page (not an archive link).
    pub by_images: bool,
}

impl Row {
    /// Paused at the share of the image limit set in Settings: it goes on by itself.
    pub fn resting(&self) -> bool {
        self.state == "paused" && is_rest(&self.error)
    }

    /// The gallery page the browser sent with it: titles, category, pages, tags.
    pub fn sent(&self) -> Option<crate::companion::Sent> {
        serde_json::from_str::<serde_json::Value>(&self.data)
            .ok()
            .as_ref()
            .and_then(crate::companion::Sent::from_json)
    }
}

/// Progress of a running download.
#[derive(Clone, Copy, Debug, Default)]
pub struct Live {
    pub done: u64,
    pub total: u64,
    /// Bytes per second, recent.
    pub rate: f64,
}

/// Every download, in the order they were added (the order they download in).
/// Take finished downloads off the list (the files stay): those linked to their gallery,
/// or with no gallery page to link. With `finished_before` (ms), only those finished
/// before then. Returns how many went.
pub fn clear_finished(conn: &Connection, finished_before: Option<i64>) -> Result<usize> {
    crate::newer::keep_count(conn, pandeh_core::now_ms())?;
    Ok(conn.execute(
        "DELETE FROM downloads WHERE state='done' AND (linked=1 OR gallery_url='') AND (?1 IS NULL OR COALESCE(finished_at, added_at) < ?1)",
        [finished_before],
    )?)
}

pub fn list(conn: &Connection) -> Result<Vec<Row>> {
    let mut st = conn.prepare("SELECT id, url, gallery_url, name, state, bytes_done, bytes_total, error, dest, data, added_at, finished_at, linked, note, rename_to, mode FROM downloads ORDER BY id")?;
    let rows = st.query_map([], |r| {
        Ok(Row {
            id: r.get(0)?,
            url: r.get(1)?,
            gallery_url: r.get(2)?,
            name: r.get(3)?,
            state: r.get(4)?,
            done: r.get::<_, i64>(5)? as u64,
            total: r.get::<_, i64>(6)? as u64,
            error: r.get(7)?,
            dest: r.get(8)?,
            data: r.get(9)?,
            added_at: r.get(10)?,
            finished_at: r.get(11)?,
            linked: r.get::<_, i64>(12)? != 0,
            note: r.get(13)?,
            rename_to: r.get(14)?,
            by_images: r.get::<_, String>(15)? == BY_IMAGES,
        })
    })?;
    Ok(rows.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

/// Queue a download. `name` is the file name without extension.
pub fn add(conn: &Connection, url: &str, gallery_url: &str, name: &str) -> Result<i64> {
    add_with(conn, url, gallery_url, name, "")
}

/// Queue a download with the gallery page the browser sent (JSON), shown beside it.
pub fn add_with(
    conn: &Connection,
    url: &str,
    gallery_url: &str,
    name: &str,
    data: &str,
) -> Result<i64> {
    add_noted(conn, url, gallery_url, name, data, "", false)
}

/// Queue a download with a note on how it relates to the library; `hold` adds it
/// paused (a gallery already here: downloading it again is up to the user).
pub fn add_noted(
    conn: &Connection,
    url: &str,
    gallery_url: &str,
    name: &str,
    data: &str,
    note: &str,
    hold: bool,
) -> Result<i64> {
    anyhow::ensure!(
        url.starts_with("http://") || url.starts_with("https://"),
        "not a web address"
    );
    let url = &file_link(url.trim());
    // The same link twice is one download.
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM downloads WHERE url=?1 AND state<>'done'",
            [url],
            |r| r.get(0),
        )
        .optional()?
    {
        if !data.is_empty() {
            conn.execute(
                "UPDATE downloads SET data=?2 WHERE id=?1",
                params![id, data],
            )?;
        }
        if !note.is_empty() {
            conn.execute(
                "UPDATE downloads SET note=?2 WHERE id=?1",
                params![id, note],
            )?;
        }
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO downloads(url, gallery_url, name, added_at, data, note, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![url, gallery_url, safe_name(name), pandeh_core::now_ms(), data, note, if hold { "paused" } else { "queued" }],
    )?;
    let id = conn.last_insert_rowid();
    L::info(
        "download",
        if hold {
            format!("Held {name}: {note}")
        } else {
            format!("Queued {name}")
        },
    );
    Ok(id)
}

/// How a download is fetched (downloads.mode): an E-Hentai/ExHentai gallery image by
/// image, its url the gallery page, instead of an archive link.
pub const BY_IMAGES: &str = "images";

/// Queue a gallery to download image by image: an E-Hentai/ExHentai one (not the default
/// way: the user picks it on the gallery page), or a Koakuma one, whose download page
/// lists its pictures (`data`'s "listed": `[{n, url, size, ext}]`, as the browser sent
/// it). The same gallery twice is one download.
pub fn add_images(
    conn: &Connection,
    gallery_url: &str,
    name: &str,
    data: &str,
    note: &str,
    hold: bool,
) -> Result<i64> {
    let listed = serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .is_some_and(|v| v["listed"].as_array().is_some_and(|a| !a.is_empty()));
    let Some((_, c)) = crate::recognize(gallery_url).filter(|(p, _)| {
        p.site() == crate::ehentai::SITE
            || p.site() == crate::ehentai::EX_SITE
            || (p.site() == crate::schale::SITE && listed)
    }) else {
        anyhow::bail!(
            "only E-Hentai, ExHentai and Koakuma galleries can be downloaded image by image"
        )
    };

    let url = c.url;
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM downloads WHERE url=?1 AND state<>'done'",
            [&url],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO downloads(url, gallery_url, name, added_at, data, note, state, mode) VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![url, safe_name(name), pandeh_core::now_ms(), data, note, if hold { "paused" } else { "queued" }, BY_IMAGES],
    )?;
    L::info("download", format!("Queued {name} (image by image)"));
    Ok(conn.last_insert_rowid())
}

/// An archive server's link to its "ready" page (…/archive/<gid>/<key>/<n>/<0|1>)
/// becomes the link to the file itself, which is the same with `?start=1`.
pub fn file_link(url: &str) -> String {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let host = base
        .split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or("");
    let archive_server = host.ends_with(".hath.network") && base.contains("/archive/");
    if !archive_server || query.split('&').any(|p| p.starts_with("start=")) {
        return url.to_string();
    }
    if query.is_empty() {
        format!("{base}?start=1")
    } else {
        format!("{base}?{query}&start=1")
    }
}

/// The file link on an archive server's "ready" page ("Click Here To Start Downloading").
pub(crate) fn start_link(page: &str, at: &str) -> Option<String> {
    let server: String = at.split('/').take(3).collect::<Vec<_>>().join("/");
    page.split("href=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(|h| h.replace("&amp;", "&"))
        // Written without the server, it is the page's own.
        .map(|h| match h.starts_with('/') && !h.starts_with("//") {
            true => format!("{server}{h}"),
            false => h,
        })
        .find(|h| h.starts_with("http") && h.contains("/archive/") && h.contains("start=1"))
}

/// A name Windows accepts: reserved characters become their full-width look-alikes,
/// no trailing dots or spaces, and short enough for a path.
pub fn safe_name(name: &str) -> String {
    let s = pandeh_core::rename::safe_file_name(name);
    if s.is_empty() {
        "download".to_string()
    } else {
        s
    }
}

struct Inner {
    db_path: PathBuf,
    fetch: Arc<dyn Fetch>,
    settings: Mutex<Settings>,
    live: Mutex<HashMap<i64, Live>>,
    /// Set to stop (pause) a running download.
    stops: Mutex<HashMap<i64, Arc<AtomicBool>>>,
    wake: (Mutex<bool>, Condvar),
    quit: AtomicBool,
    /// Told when a download finishes or fails (for the UI).
    changed: Box<dyn Fn(Ended) + Send + Sync>,
}

/// A download that ended, for the UI.
pub struct Ended {
    /// What came of it, with its name.
    pub text: String,
    pub ok: bool,
    /// Where it was saved.
    pub saved: Option<PathBuf>,
    /// A newer version PandEH downloaded by itself, rather than one the user added.
    pub by_itself: bool,
}

/// How long removing a download waits for it to let go of its file.
const LET_GO: Duration = Duration::from_secs(10);

/// Runs the queue in the background for as long as it lives.
pub struct Manager {
    inner: Arc<Inner>,
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.inner.quit.store(true, Ordering::Relaxed);
        for stop in self
            .inner
            .stops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            stop.store(true, Ordering::Relaxed);
        }
        self.wake();
    }
}

impl Manager {
    /// Start the manager. Downloads unfinished when the program last closed carry
    /// on when `resume` is set; otherwise they wait, paused, until resumed by hand.
    pub fn start(
        db_path: PathBuf,
        fetch: Arc<dyn Fetch>,
        settings: Settings,
        resume: bool,
        changed: impl Fn(Ended) + Send + Sync + 'static,
    ) -> Result<Manager> {
        let unfinished = if resume {
            "UPDATE downloads SET state='queued' WHERE state='active'"
        } else {
            "UPDATE downloads SET state='paused' WHERE state IN ('active', 'queued')"
        };
        let conn = pandeh_core::db::open(&db_path)?;
        conn.execute(unfinished, [])?;
        if resume {
            // Until 1.3.0 a download stopped at PandEH's own ceiling was a failed one.
            let old = conn.execute(
                "UPDATE downloads SET state='paused', error=?1 || substr(error, length('stopped at ') + 1)
                  WHERE state='failed' AND mode=?2 AND error LIKE 'stopped at %of the image limit%'",
                params![REST, BY_IMAGES],
            )?;
            if old > 0 {
                pandeh_core::db::set_setting(
                    &conn,
                    REST_UNTIL,
                    &pandeh_core::now_ms().to_string(),
                )?;
            }
        } else {
            // Resumed by hand only, these too.
            conn.execute(
                "UPDATE downloads SET error='' WHERE state='paused' AND error LIKE ?1 || '%'",
                [REST],
            )?;
        }
        drop(conn);
        let inner = Arc::new(Inner {
            db_path,
            fetch,
            settings: Mutex::new(settings),
            live: Mutex::new(HashMap::new()),
            stops: Mutex::new(HashMap::new()),
            wake: (Mutex::new(false), Condvar::new()),
            quit: AtomicBool::new(false),
            changed: Box::new(changed),
        });
        let sched = inner.clone();
        std::thread::Builder::new()
            .name("downloads".into())
            .spawn(move || schedule(sched))?;
        Ok(Manager { inner })
    }

    /// Look at the queue now (after adding or resuming).
    pub fn wake(&self) {
        let (lock, cv) = &self.inner.wake;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
    }

    pub fn set_settings(&self, s: Settings) {
        *self
            .inner
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = s;
        self.wake();
    }

    pub fn live(&self) -> HashMap<i64, Live> {
        self.inner
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stop a running or queued download; its partial file is kept for resuming. One resting at
    /// the image limit no longer goes on by itself.
    pub fn pause(&self, conn: &Connection, id: i64) -> Result<()> {
        self.inner.pause(conn, id)
    }

    /// Queue a paused or failed download again (it resumes from its partial file).
    pub fn resume(&self, conn: &Connection, id: i64) -> Result<()> {
        // Retrying a failed one by hand allows it one more try, not a fresh set.
        conn.execute(
            "UPDATE downloads SET state='queued', error='', failures=MIN(failures, ?2) WHERE id=?1 AND state IN ('paused', 'failed')",
            params![id, MAX_FAILURES - 1],
        )?;
        self.wake();
        Ok(())
    }

    /// Queue every paused download again, except those held because the library
    /// already has the gallery (those wait for a decision). Returns how many.
    pub fn resume_all(&self, conn: &Connection) -> Result<usize> {
        let n = conn.execute("UPDATE downloads SET state='queued', error='' WHERE state='paused' AND NOT (bytes_done=0 AND note LIKE 'Already%')", [])?;
        self.wake();
        Ok(n)
    }

    /// Forget these downloads. What an unfinished one had fetched is deleted; a finished file is
    /// kept. The work is given back to run on another thread: it waits for the running ones to let
    /// go of their files, and those can be on a slow share. Returns how many were forgotten.
    pub fn remover(
        &self,
        ids: Vec<i64>,
    ) -> impl FnOnce(&Connection) -> Result<usize> + Send + 'static {
        let inner = self.inner.clone();
        move |conn| {
            // All of them first, so that none starts in the place of another.
            for id in &ids {
                inner.pause(conn, *id)?;
            }
            let end = Instant::now() + LET_GO;
            let busy = || {
                let stops = inner.stops.lock().unwrap_or_else(|e| e.into_inner());
                ids.iter().any(|id| stops.contains_key(id))
            };
            while busy() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(50));
            }
            let mut n = 0;
            for id in &ids {
                n += usize::from(inner.forget(conn, *id)?);
            }
            Ok(n)
        }
    }
}

impl Inner {
    fn pause(&self, conn: &Connection, id: i64) -> Result<()> {
        conn.execute(
            "UPDATE downloads SET state='paused' WHERE id=?1 AND state IN ('queued', 'active')",
            [id],
        )?;
        conn.execute(
            "UPDATE downloads SET error='' WHERE id=?1 AND state='paused' AND error LIKE ?2 || '%'",
            params![id, REST],
        )?;
        if let Some(stop) = self
            .stops
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
        {
            stop.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Take a stopped download off the list, with what it had fetched (unless it finished).
    fn forget(&self, conn: &Connection, id: i64) -> Result<bool> {
        let row: Option<(String, String)> = conn
            .query_row("SELECT name, state FROM downloads WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((name, state)) = row else {
            return Ok(false);
        };
        if state != "done" {
            let dir = self
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .dir
                .clone();
            // Both kinds: a number can be given out again once its download is forgotten.
            let _ = std::fs::remove_file(part_path(&dir, id, &name));
            let _ = std::fs::remove_dir_all(work_path(&dir, id, &name));
        }
        crate::newer::keep_count(conn, pandeh_core::now_ms())?;
        conn.execute("DELETE FROM downloads WHERE id=?1", [id])?;
        Ok(true)
    }
}

/// No download folder yet (no library folder, none chosen): stopped, not written into
/// PandEH's own folder. Resume once there is one.
fn no_folder(s: &Settings) -> Result<(), Stop> {
    if s.dir.as_os_str().is_empty() {
        return Err(Stop::Fail("no download folder yet: add a library folder (downloads go to it) or choose one in Settings → Downloads, then resume".into()));
    }
    Ok(())
}

/// Where a download's unfinished file is kept. Its number is in the name: two galleries
/// can have the same title, and must not write to one file.
fn part_path(dir: &Path, id: i64, name: &str) -> PathBuf {
    dir.join(format!("{name}.{id}.part"))
}

/// The folder an image by image download collects its pictures in (numbered likewise).
fn work_path(dir: &Path, id: i64, name: &str) -> PathBuf {
    dir.join(format!("{name}.{id}.images"))
}

/// Carry on from an unfinished file or folder named the way it was before it had the
/// download's number, unless another unfinished download has the same name (whose it is
/// cannot be told then: this one starts over).
fn adopt_unnumbered(conn: &Connection, id: i64, name: &str, old: &Path, new: &Path) {
    if new.exists() || !old.exists() {
        return;
    }
    let shared = conn
        .query_row(
            "SELECT COUNT(*) FROM downloads WHERE id<>?1 AND state<>'done' AND name=?2 COLLATE NOCASE",
            params![id, name],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(1);
    if shared == 0 {
        let _ = std::fs::rename(old, new);
    }
}

/// Rename a download by hand (`stem`: the name without extension). One that has not
/// finished is saved under it when it does (its partial file keeps its name until
/// then, so resuming is not disturbed). A finished one's file is renamed now; when
/// it is a gallery in the library, the library follows. Returns the name.
pub fn rename(conn: &Connection, id: i64, stem: &str) -> Result<String> {
    let stem = pandeh_core::rename::safe_file_name(stem);
    anyhow::ensure!(!stem.is_empty(), "the new name is empty");
    let (state, dest): (String, String) =
        conn.query_row("SELECT state, dest FROM downloads WHERE id=?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    if state != "done" {
        conn.execute(
            "UPDATE downloads SET rename_to=?2 WHERE id=?1",
            params![id, stem],
        )?;
        return Ok(stem);
    }
    let from = PathBuf::from(&dest);
    anyhow::ensure!(from.exists(), "{} is not there any more", from.display());
    // A gallery in the library: renamed through the library, so it keeps up.
    let file = from
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let candidates: Vec<(i64, String, String)> = {
        let mut st = conn.prepare(&format!("SELECT g.id, {}, g.path FROM galleries g JOIN roots r ON r.id=g.root_id WHERE g.folder_name=?1", pandeh_core::db::ROOT_PATH))?;
        let rows = st.query_map([&file], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    if let Some((gid, _, _)) = candidates
        .iter()
        .find(|(_, root, rel)| pandeh_core::scan::abs_path(Path::new(root), rel) == from)
    {
        let new_name = pandeh_core::rename::rename_gallery(conn, *gid, &stem)?;
        conn.execute(
            "UPDATE downloads SET name=?2 WHERE id=?1",
            params![id, stem],
        )?;
        return Ok(new_name);
    }
    let ext = from
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let to = from.with_file_name(format!("{stem}{ext}"));
    if to == from {
        return Ok(stem);
    }
    let case_only = to.to_string_lossy().to_lowercase() == from.to_string_lossy().to_lowercase();
    anyhow::ensure!(
        case_only || !to.exists(),
        "there is already a file called {stem}{ext} there"
    );
    pandeh_core::platform::rename_with_retry(&from, &to)
        .with_context(|| format!("renaming {}", from.display()))?;
    conn.execute(
        "UPDATE downloads SET name=?2, dest=?3 WHERE id=?1",
        params![id, stem, to.display().to_string()],
    )?;
    L::info(
        "download",
        format!("Renamed {} to {stem}{ext}", from.display()),
    );
    Ok(stem)
}

/// A limit of downloads at once below the overall one: a site's own (HentaiNexus, chaika), or
/// downloads image by image, which go one at a time across all galleries so that their
/// pace (Settings → Downloads) is the pace the site sees. Archive downloads are not held.
fn site_limit(url: &str, mode: &str) -> Option<(&'static str, usize)> {
    if mode == BY_IMAGES {
        return Some((BY_IMAGES, 1));
    }
    if crate::chaika::is_download(url) {
        return Some((crate::chaika::SITE, crate::chaika::DOWNLOADS_AT_ONCE));
    }
    crate::hentainexus::is_download(url).then_some((
        crate::hentainexus::SITE,
        crate::hentainexus::DOWNLOADS_AT_ONCE,
    ))
}

/// Up to `room` queued downloads to start, oldest first, skipping those whose site
/// already has as many running as it allows.
fn next_to_start(conn: &Connection, room: usize) -> Vec<i64> {
    let rows = |state: &str| -> Vec<(i64, String, String)> {
        conn.prepare("SELECT id, url, mode FROM downloads WHERE state=?1 ORDER BY id")
            .and_then(|mut st| {
                st.query_map([state], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut running: HashMap<&'static str, usize> = HashMap::new();
    for (_, url, mode) in rows("active") {
        if let Some((site, _)) = site_limit(&url, &mode) {
            *running.entry(site).or_default() += 1;
        }
    }
    let mut out = Vec::new();
    for (id, url, mode) in rows("queued") {
        if out.len() >= room {
            break;
        }
        if let Some((site, limit)) = site_limit(&url, &mode) {
            let n = running.entry(site).or_default();
            if *n >= limit {
                continue;
            }
            *n += 1;
        }
        out.push(id);
    }
    out
}

/// What the message of a download resting at PandEH's own ceiling starts with, in `error`: that
/// is what tells it from one paused by hand.
const REST: &str = "paused at ";
/// The setting with when those go on (ms), and how long they rest. My Home is read before
/// anything else is asked for then, so going on too early costs one page.
const REST_UNTIL: &str = "image_rest_until";
const REST_MS: i64 = 60 * 60_000;

pub(crate) fn is_rest(error: &str) -> bool {
    error.starts_with(REST)
}

/// When the downloads resting at the image limit go on, if any rest.
pub(crate) fn rest_until(conn: &Connection) -> Option<i64> {
    let until: i64 = pandeh_core::db::get_setting(conn, REST_UNTIL)?
        .parse()
        .ok()?;
    // Further off than a rest is long: the clock was changed.
    Some(until.min(pandeh_core::now_ms() + REST_MS))
}

/// Pause this one, and the E-Hentai ones waiting to go image by image: the limit is the
/// account's, so each would only start to stop.
fn rest(conn: &Connection, id: i64, why: &str) -> Result<()> {
    let until = pandeh_core::now_ms() + REST_MS;
    pandeh_core::db::set_setting(conn, REST_UNTIL, &until.to_string())?;
    // One paused by hand meanwhile stays so.
    conn.execute(
        "UPDATE downloads SET state='paused', error=?2
          WHERE (id=?1 AND state='active')
             OR (state='queued' AND mode=?3 AND url LIKE 'https://e%hentai.org/%')",
        params![id, why, BY_IMAGES],
    )?;
    Ok(())
}

/// Those that rested long enough wait their turn again.
fn end_rest(conn: &Connection) -> Result<()> {
    if rest_until(conn).is_some_and(|until| until <= pandeh_core::now_ms()) {
        conn.execute(
            "UPDATE downloads SET state='queued', error='' WHERE state='paused' AND error LIKE ?1 || '%'",
            [REST],
        )?;
        pandeh_core::db::set_setting(conn, REST_UNTIL, "")?;
    }
    Ok(())
}

/// Start queued downloads while there is room; wait to be woken (or a second).
fn schedule(inner: Arc<Inner>) {
    let conn = match pandeh_core::db::open(&inner.db_path) {
        Ok(c) => c,
        Err(e) => {
            L::error(
                "download",
                format!("Downloads could not open the library: {e:#}"),
            );
            return;
        }
    };
    while !inner.quit.load(Ordering::Relaxed) {
        let at_once = inner
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .at_once
            .clamp(1, MAX_AT_ONCE);
        let running = inner.stops.lock().unwrap_or_else(|e| e.into_inner()).len();
        if let Err(e) = end_rest(&conn) {
            L::warn(
                "download",
                format!("Downloads paused at the image limit could not go on: {e:#}"),
            );
        }
        if running < at_once {
            let ids = next_to_start(&conn, at_once - running);
            for id in ids {
                let _ = conn.execute(
                    "UPDATE downloads SET state='active', error='' WHERE id=?1",
                    [id],
                );
                let stop = Arc::new(AtomicBool::new(false));
                inner
                    .stops
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(id, stop.clone());
                let worker = inner.clone();
                let _ = std::thread::Builder::new()
                    .name("download".into())
                    .spawn(move || {
                        let outcome = run(&worker, id, &stop);
                        worker
                            .stops
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&id);
                        worker
                            .live
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&id);
                        if let Some(ended) = outcome {
                            (worker.changed)(ended);
                        }
                        let (lock, cv) = &worker.wake;
                        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                        cv.notify_all();
                    });
            }
        }
        let (lock, cv) = &inner.wake;
        let mut woken = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !*woken {
            woken = cv
                .wait_timeout(woken, Duration::from_secs(1))
                .map(|r| r.0)
                .unwrap_or_else(|e| e.into_inner().0);
        }
        *woken = false;
    }
}

/// Why a download did not finish this time.
#[derive(Debug)]
pub(crate) enum Stop {
    /// Paused by the user (or the program closing).
    Paused,
    /// PandEH's own share of the image limit is used: it goes on by itself later.
    Rest(String),
    /// Worth trying again (network trouble).
    Retry(String),
    /// Not worth trying again without the user (a dead link, not an archive).
    Fail(String),
    /// The server sent the archive's "ready" page: download from the link on it instead.
    Follow(String),
}

/// Run one download to its end. Returns a message for the UI when it finishes or fails.
fn run(inner: &Inner, id: i64, stop: &AtomicBool) -> Option<Ended> {
    let conn = pandeh_core::db::open(&inner.db_path).ok()?;
    let (mut url, name, mode): (String, String, String) = conn
        .query_row(
            "SELECT url, name, mode FROM downloads WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()?;
    let _running = L::begin("download", format!("Downloading {name}"));
    let by_itself = || {
        let page = conn.query_row("SELECT gallery_url FROM downloads WHERE id=?1", [id], |r| {
            r.get::<_, String>(0)
        });
        page.is_ok_and(|p| crate::newer::by_itself(&conn, &p))
    };
    L::in_background(by_itself());
    let ended = |saved: Option<PathBuf>, text: String| {
        Some(Ended {
            text,
            ok: saved.is_some(),
            saved,
            by_itself: by_itself(),
        })
    };
    let mut failures: i64 = conn
        .query_row("SELECT failures FROM downloads WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap_or(0);
    let mut followed = false;
    loop {
        let settings = inner
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let fetched = if let Some(dest) = landed(&conn, id, &url) {
            // The pictures it was packed from, if they were still to go.
            let _ = std::fs::remove_dir_all(work_path(&settings.dir, id, &name));
            Ok(dest)
        } else if mode == BY_IMAGES {
            fetch_images(inner, &conn, id, &url, &name, &settings, stop)
        } else {
            fetch_once(inner, &conn, id, &url, &name, &settings, stop)
        };
        match fetched {
            Ok(dest) => {
                if let Err(e) = mark_done(&conn, id, &dest) {
                    L::warn(
                        "download",
                        format!("{name}: could not be marked done: {e:#}"),
                    );
                }
                L::info("download", format!("Downloaded {}", dest.display()));
                return ended(Some(dest), format!("Downloaded {name}"));
            }
            Err(Stop::Paused) => {
                let _ = conn.execute("UPDATE downloads SET state=CASE WHEN state='active' THEN 'queued' ELSE state END WHERE id=?1", [id]);
                L::info("download", format!("Paused {name}"));
                return None;
            }
            Err(Stop::Rest(why)) => {
                if let Err(e) = rest(&conn, id, &why) {
                    L::warn("download", format!("{name}: could not be paused: {e:#}"));
                }
                L::info("download", format!("{name}: {why}"));
                return None;
            }
            Err(Stop::Retry(why)) if failures + 1 < MAX_FAILURES => {
                failures += 1;
                let _ = conn.execute(
                    "UPDATE downloads SET failures=?2 WHERE id=?1",
                    params![id, failures],
                );
                L::warn("download", format!("{name}: {why}; trying once more"));
                for _ in 0..5 {
                    if stop.load(Ordering::Relaxed) {
                        let _ = conn.execute("UPDATE downloads SET state=CASE WHEN state='active' THEN 'queued' ELSE state END WHERE id=?1", [id]);
                        return None;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            Err(Stop::Follow(next)) if !followed && next != url => {
                followed = true;
                L::info(
                    "download",
                    format!("{name}: following the download link on the archive's page"),
                );
                let _ = conn.execute("UPDATE downloads SET url=?2 WHERE id=?1", params![id, next]);
                url = next;
            }
            Err(Stop::Follow(_)) => {
                let why = "the archive server keeps sending its page instead of the file: get a new link from the archiver".to_string();
                let _ = conn.execute(
                    "UPDATE downloads SET state='failed', error=?2 WHERE id=?1",
                    params![id, why],
                );
                return ended(None, format!("Download failed: {name}: {why}"));
            }
            Err(Stop::Retry(why)) => {
                let why = give_up_message(&why, mode == BY_IMAGES);
                let _ = conn.execute(
                    "UPDATE downloads SET state='failed', failures=?3, error=?2 WHERE id=?1",
                    params![id, why, MAX_FAILURES],
                );
                L::warn("download", format!("{name} failed: {why}"));
                let then = if mode == BY_IMAGES {
                    "Retry carries on where it stopped"
                } else {
                    "download it by hand in the browser"
                };
                return ended(None, format!("Download failed: {name}: {then}"));
            }
            Err(Stop::Fail(why)) => {
                let _ = conn.execute(
                    "UPDATE downloads SET state='failed', error=?2 WHERE id=?1",
                    params![id, why],
                );
                L::warn("download", format!("{name} failed: {why}"));
                return ended(None, format!("Download failed: {name}: {why}"));
            }
        }
    }
}

fn fetch_once(
    inner: &Inner,
    conn: &Connection,
    id: i64,
    url: &str,
    name: &str,
    s: &Settings,
    stop: &AtomicBool,
) -> std::result::Result<PathBuf, Stop> {
    let io = |e: std::io::Error| Stop::Retry(e.to_string());
    no_folder(s)?;
    std::fs::create_dir_all(&s.dir).map_err(|e| {
        Stop::Fail(format!(
            "cannot use the download folder {}: {e}",
            s.dir.display()
        ))
    })?;
    let part = part_path(&s.dir, id, name);
    adopt_unnumbered(conn, id, name, &s.dir.join(format!("{name}.part")), &part);
    let have = sound_length(&part).map_err(io)?;
    let body = inner
        .fetch
        .open(url, have)
        .map_err(|e| match e.downcast_ref::<SignInNeeded>() {
            Some(s) => Stop::Fail(s.0.clone()),
            None => Stop::Retry(format!("{e:#}")),
        })?;
    let mut from = have;
    match body.status {
        // The rest, from where the server says it starts. Bytes before that are kept (a
        // start before the end of the file means some of it is sent again: those are
        // cut off the file, so nothing is written twice).
        206 => match body.range_start {
            Some(start) if start < have => {
                L::info(
                    "download",
                    format!("{name}: the server continues from byte {start} of the {have} here"),
                );
                OpenOptions::new()
                    .write(true)
                    .open(&part)
                    .and_then(|f| f.set_len(start))
                    .map_err(io)?;
                from = start;
            }
            Some(start) if start > have => {
                return Err(Stop::Retry(format!(
                    "the server sent the file from byte {start}, past the {have} here ({})",
                    body.range_note
                )));
            }
            _ => {}
        },
        // The whole file again (the server does not resume): start over.
        200 => {
            if have > 0 {
                L::warn("download", format!("{name}: the archive server sent the whole file again instead of the rest after byte {have}; starting over ({})", body.range_note));
            }
            from = 0;
        }
        403 | 404 | 410 => {
            let mut text = Vec::new();
            let _ = body.reader.take(16 * 1024).read_to_end(&mut text);
            if let Some(limit) = limit_reached(&String::from_utf8_lossy(&text)) {
                return Err(Stop::Fail(limit));
            }
            if crate::hentainexus::is_download(url) {
                return Err(Stop::Fail(format!("HentaiNexus refused the download (HTTP {}): check its sign-in in Settings → Lookup, or download it in the browser", body.status)));
            }
            return Err(Stop::Fail(format!(
                "the link no longer works (HTTP {}): get a new one from the archiver",
                body.status
            )));
        }
        416 if have > 0 => {}
        s if s == 429 || s >= 500 => {
            return Err(Stop::Retry(format!("the server is busy (HTTP {s})")))
        }
        s => return Err(Stop::Fail(format!("HTTP {s}"))),
    }
    let total = body.total.unwrap_or(0);
    // Named when done, not now: a name chosen by hand while it downloads is kept.
    let server_name = body.file_name.clone();
    let done_name = || final_name(conn, id, url, name, server_name.as_deref());
    // Already all here (a range past the end).
    if body.status == 416 {
        return finish((conn, id, url), &part, &s.dir, &done_name(), s.cbz).map_err(io);
    }
    let mut reader = body.reader;
    let mut buf = vec![0u8; 256 * 1024];
    // The first bytes of a fresh file must be an archive, not a web page saying why not.
    if from == 0 {
        let n = reader.read(&mut buf).map_err(io)?;
        let head = &buf[..n];
        let archive =
            head.starts_with(b"PK") || head.starts_with(b"Rar!") || head.starts_with(b"7z\xBC\xAF");
        if !archive {
            // The "ready" page (a link given without ?start=1, say): its link is the file.
            let mut page = head.to_vec();
            while page.len() < 64 * 1024 {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => page.extend_from_slice(&buf[..n]),
                }
            }
            let page = String::from_utf8_lossy(&page).to_string();
            if let Some(next) = start_link(&page, url) {
                return Err(Stop::Follow(next));
            }
            if let Some(limit) = limit_reached(&page) {
                return Err(Stop::Fail(limit));
            }
            let head = page.as_bytes();
            let text = crate::ehentai::page_text(&String::from_utf8_lossy(head), 160);
            return Err(Stop::Fail(format!(
                "the server sent {} instead of an archive: \"{text}\"",
                if body.content_type.is_empty() {
                    "something".into()
                } else {
                    body.content_type.clone()
                }
            )));
        }
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&part)
            .map_err(io)?;
        f.write_all(head).map_err(io)?;
        from = n as u64;
    }
    let mut f = OpenOptions::new().append(true).open(&part).map_err(io)?;
    let (mut done, mut last_save, mut window) = (from, from, (Instant::now(), from));
    let _ = conn.execute(
        "UPDATE downloads SET bytes_total=?2 WHERE id=?1",
        params![id, total as i64],
    );
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = conn.execute(
                "UPDATE downloads SET bytes_done=?2 WHERE id=?1",
                params![id, done as i64],
            );
            return Err(Stop::Paused);
        }
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                // What is on disk is what a resume continues from: shown as such.
                let _ = conn.execute(
                    "UPDATE downloads SET bytes_done=?2 WHERE id=?1",
                    params![id, done as i64],
                );
                return Err(io(e));
            }
        };
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n]).map_err(io)?;
        done += n as u64;
        let elapsed = window.0.elapsed().as_secs_f64();
        let rate = if elapsed > 0.5 {
            (done - window.1) as f64 / elapsed
        } else {
            inner
                .live
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .map_or(0.0, |l| l.rate)
        };
        if elapsed > 2.0 {
            window = (Instant::now(), done);
        }
        inner
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Live { done, total, rate });
        if total > 0 {
            L::progress(format!(
                "Downloading {name}: {:.0}% · {:.1} MB/s",
                done as f64 * 100.0 / total as f64,
                rate / 1e6
            ));
        }
        if done - last_save > 4 << 20 {
            let _ = conn.execute(
                "UPDATE downloads SET bytes_done=?2 WHERE id=?1",
                params![id, done as i64],
            );
            last_save = done;
        }
    }
    drop(f);
    let _ = conn.execute(
        "UPDATE downloads SET bytes_done=?2 WHERE id=?1",
        params![id, done as i64],
    );
    if total > 0 && done < total {
        return Err(Stop::Retry(format!(
            "the connection ended at {done} of {total} bytes"
        )));
    }
    finish((conn, id, url), &part, &s.dir, &done_name(), s.cbz).map_err(io)
}

/// Between two page loads of a download image by image (Settings → Downloads, at least
/// IMAGE_GAP_MIN seconds): scraping a gallery is meant to be slow (EHWiki), and a faster
/// pace led to temporary bans in practice. `PANDEH_IMAGE_GAP_MS` overrides it (tests).
fn page_gap(s: &Settings) -> Duration {
    match std::env::var("PANDEH_IMAGE_GAP_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        Some(ms) => Duration::from_millis(ms),
        None => Duration::from_secs(s.image_gap_secs.max(IMAGE_GAP_MIN)),
    }
}
/// The image limit regenerates gradually, "typically 3-5 per minute" (EHWiki, My Home,
/// 2026): counted at the low end, so PandEH never thinks it has more room than it has.
const REGEN_PER_MINUTE: f64 = 3.0;

/// How old My Home's figure may get while pictures are fetched before it is read again. What a
/// picture costs and how fast the count falls differ between accounts (what donators get, the
/// server's load), and browsing counts too, so PandEH's own count drifts from the real one.
const HOME_EVERY_MS: i64 = 30 * 60_000;
/// Before stopping at the ceiling it is read again, unless it was read this lately.
const HOME_AGAIN_MS: i64 = 5 * 60_000;
/// Asking for a picture from another server ("reload broken image"): 50 hits (EHWiki, My Home).
const RELOAD_COST: f64 = 50.0;

/// Where the account's image limit stands: what My Home said, and PandEH's own count from
/// there until it is read again, so that it isn't read on every picture. Kept in the settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quota {
    /// What My Home said, and when.
    pub home: f64,
    pub max: f64,
    pub home_at: i64,
    /// The count at `level_at`: every picture's cost added, what regenerated taken off.
    pub level: f64,
    pub level_at: i64,
    /// What PandEH's pictures cost since My Home was read.
    pub hits: f64,
}

impl Quota {
    fn read(used: i64, max: i64, now_ms: i64) -> Quota {
        Quota {
            home: used as f64,
            max: max as f64,
            home_at: now_ms,
            level: used as f64,
            level_at: now_ms,
            hits: 0.0,
        }
    }

    /// The count, if My Home was read in the last day.
    pub fn lately(conn: &Connection) -> Option<Quota> {
        Self::load(conn).filter(|q| pandeh_core::now_ms() - q.home_at < 86_400_000)
    }

    /// Five numbers are from before 1.3.0, whose count never went down: not used.
    fn load(conn: &Connection) -> Option<Quota> {
        let v = pandeh_core::db::get_setting(conn, "image_quota")?;
        let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (n.len() == 6).then(|| Quota {
            home: n[0],
            max: n[1],
            home_at: n[2] as i64,
            level: n[3],
            level_at: n[4] as i64,
            hits: n[5],
        })
    }

    fn save(&self, conn: &Connection) {
        let _ = pandeh_core::db::set_setting(
            conn,
            "image_quota",
            &format!(
                "{},{},{},{},{},{}",
                self.home, self.max, self.home_at, self.level, self.level_at, self.hits
            ),
        );
    }

    /// Where the limit stands now: the count, less what has regenerated since.
    pub fn now(&self, now_ms: i64) -> f64 {
        let minutes = (now_ms - self.level_at).max(0) as f64 / 60_000.0;
        (self.level - minutes * REGEN_PER_MINUTE).max(0.0)
    }

    /// A picture was fetched.
    pub fn add(&mut self, cost: f64, now_ms: i64) {
        self.level = self.now(now_ms) + cost;
        self.level_at = now_ms;
        self.hits += cost;
    }

    /// Whether My Home should be read again: its figure is old, or the ceiling seems reached.
    pub fn due(&self, now_ms: i64, pct: u8) -> bool {
        let age = now_ms - self.home_at;
        let full = self.left(now_ms, pct).is_some_and(|left| left < 1.0);
        // From the future: the clock was changed.
        !(0..HOME_EVERY_MS).contains(&age) || (full && age >= HOME_AGAIN_MS)
    }

    /// The most downloads may use: `pct` percent of the limit (IMAGE_CEILING_MAX at most),
    /// the rest left for browsing and as a margin against a limit ban.
    pub fn ceiling(&self, pct: u8) -> f64 {
        (self.max * pct.min(IMAGE_CEILING_MAX) as f64 / 100.0).floor()
    }

    /// Room left now under the ceiling, when the limit is known.
    pub fn left(&self, now_ms: i64, pct: u8) -> Option<f64> {
        (self.max > 0.0).then(|| self.ceiling(pct) - self.now(now_ms))
    }
}

/// What PandEH's own image downloads still count against the image limit, whether or
/// not My Home gives numbers: the limit has no daily reset but regenerates a few hits a
/// minute (EHWiki: 3 to 5; 3 is taken, the cautious end), so each picture adds its cost
/// (an original about 10 per MB) and the total drains at REGEN_PER_MINUTE. A stop by the
/// site then says how much was still counting, the figure that relates to the real limit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    /// The estimate at `at_ms`, in hits.
    pub level: f64,
    pub at_ms: i64,
    /// Pictures fetched since the estimate last drained to nothing.
    pub pictures: i64,
}

impl Tally {
    fn load(conn: &Connection) -> Tally {
        pandeh_core::db::get_setting(conn, "image_tally")
            .and_then(|v| {
                let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                (n.len() == 3).then(|| Tally {
                    level: n[0],
                    at_ms: n[1] as i64,
                    pictures: n[2] as i64,
                })
            })
            .unwrap_or_default()
    }

    /// The estimate now: what was counted, less what has regenerated since.
    pub fn now(conn: &Connection) -> Tally {
        let t = Self::load(conn);
        let now = pandeh_core::now_ms();
        let level =
            (t.level - (now - t.at_ms).max(0) as f64 / 60_000.0 * REGEN_PER_MINUTE).max(0.0);
        Tally {
            level,
            at_ms: now,
            pictures: if level > 0.0 { t.pictures } else { 0 },
        }
    }

    fn add(conn: &Connection, hits: f64) {
        let mut t = Self::now(conn);
        t.level += hits;
        t.pictures += 1;
        let _ = pandeh_core::db::set_setting(
            conn,
            "image_tally",
            &format!("{},{},{}", t.level, t.at_ms, t.pictures),
        );
    }
}

/// The last time the site stopped an image download (a temporary ban, or its limit
/// picture), with how much PandEH's downloads were still counting against the limit
/// then: over a few of these the real limit shows, where My Home gives no number.
#[derive(Clone, Debug, PartialEq)]
pub struct LimitHit {
    pub at_ms: i64,
    /// The estimate (Tally) at the stop, in hits, and the pictures behind it.
    pub level: f64,
    pub pictures: i64,
    /// "a temporary ban" or "the limit picture".
    pub how: String,
}

impl LimitHit {
    pub fn last(conn: &Connection) -> Option<LimitHit> {
        let v = pandeh_core::db::get_setting(conn, "image_limit_hit")?;
        let (nums, how) = v.split_once('|')?;
        let n: Vec<f64> = nums
            .split(',')
            .filter_map(|x| x.trim().parse().ok())
            .collect();
        (n.len() == 3).then(|| LimitHit {
            at_ms: n[0] as i64,
            level: n[1],
            pictures: n[2] as i64,
            how: how.to_string(),
        })
    }

    /// Keep this one, and say how far it got: "after 212 pictures in this download; about
    /// 640 hits of PandEH's still counting against the limit".
    fn record(conn: &Connection, how: &str, this_download: usize) -> String {
        let t = Tally::now(conn);
        let _ = pandeh_core::db::set_setting(
            conn,
            "image_limit_hit",
            &format!("{},{},{}|{how}", pandeh_core::now_ms(), t.level, t.pictures),
        );
        let pictures = if this_download == 1 {
            "1 picture".to_string()
        } else {
            format!("{this_download} pictures")
        };
        let hits = if t.level.round() == 1.0 {
            "1 hit".to_string()
        } else {
            format!("{:.0} hits", t.level)
        };
        format!("after {pictures} in this download; about {hits} of PandEH's still counting against the limit, regenerating about {REGEN_PER_MINUTE:.0} a minute")
    }
}

/// My Home's description of the image limit for today, when it gives no numbers ("IP-based
/// limits. No restrictions are currently in effect."): read once a GMT day, like the numbers.
pub fn limit_note_today(conn: &Connection) -> Option<String> {
    let v = pandeh_core::db::get_setting(conn, "image_limit_note")?;
    let (day, text) = v.split_once('|')?;
    (day.parse::<i64>().ok()? == gmt_day(pandeh_core::now_ms())).then(|| text.to_string())
}

/// The GMT day number of a time.
fn gmt_day(ms: i64) -> i64 {
    ms.div_euclid(86_400_000)
}

/// What an original file costs of the image limit: "(10 * filesize_in_MB) hits" (EHWiki,
/// My Home), at least one.
pub fn original_cost(bytes: u64) -> f64 {
    (10.0 * bytes as f64 / 1_048_576.0).ceil().max(1.0)
}

/// The site's ban or limit notice in a page, as a reason to stop: with when the ban ends as
/// a time of day (the notice's "expires in 59 minutes" is stale once read later), or when
/// it was refused if the notice doesn't say.
pub(crate) fn refused(page: &str, now_ms: i64) -> Option<String> {
    if !(page.contains("temporarily banned") || page.contains("excessive pageloads")) {
        return None;
    }
    let minute = |ms: i64| pandeh_core::log::stamp(ms)[..16].to_string();
    Some(match crate::ban_seconds(page) {
        Some(secs) => {
            let reason = if page.contains("pageloads") {
                "too many page loads"
            } else {
                "too many requests"
            };
            format!(
                "{BANNED} for {reason} until {} (for {} min from {}); resume it after that",
                minute(now_ms + secs * 1000),
                (secs + 59) / 60,
                minute(now_ms)
            )
        }
        None => format!(
            "{REFUSED} {}: \"{}\"",
            minute(now_ms),
            crate::ehentai::page_text(page, 160)
        ),
    })
}

const BANNED: &str = "the site banned this connection";
const REFUSED: &str = "the site refused at";

/// Downloads still going or waiting their turn (not paused, finished or failed).
pub fn unfinished(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT COUNT(*) FROM downloads WHERE state IN ('queued', 'active')",
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// The same, without the newer versions PandEH downloads by itself.
pub fn unfinished_by_hand(conn: &Connection) -> usize {
    let pages = || -> Result<Vec<String>> {
        let mut st =
            conn.prepare("SELECT gallery_url FROM downloads WHERE state IN ('queued', 'active')")?;
        let pages = st.query_map([], |r| r.get(0))?;
        Ok(pages.collect::<Result<_, _>>()?)
    };
    pages().map_or(0, |pages| {
        pages
            .iter()
            .filter(|p| !crate::newer::by_itself(conn, p))
            .count()
    })
}

/// Whether a download's end message is the site's ban or refusal (see `refused`).
pub fn is_refusal(msg: &str) -> bool {
    msg.contains(BANNED) || msg.contains(REFUSED)
}

/// Whether an image download's error is the site's image limit: it can go on later by itself.
pub(crate) fn is_image_limit(msg: &str) -> bool {
    msg.starts_with("the site's image limit is reached")
}

/// The sign-in for E-Hentai's or ExHentai's pages: the site's own, else the other's.
pub fn eh_session(site: &str) -> Option<String> {
    match std::env::var("PANDEH_TEST_SESSION") {
        // Tests: a stand-in sign-in ("" none), never the one saved on this computer.
        Ok(s) => (!s.is_empty()).then_some(s),
        Err(_) => crate::net::session(site)
            .or_else(|| crate::net::session(crate::ehentai::SITE))
            .or_else(|| crate::net::session(crate::ehentai::EX_SITE)),
    }
}

/// Download an E-Hentai/ExHentai gallery image by image: its page list, then each image
/// page and the picture it shows (the resized one, as the viewer shows it), into a
/// folder beside the downloads that is packed into an archive at the end. Pictures
/// already in that folder are kept, so a pause or a retry carries on where it stopped.
/// The image limit: signed in, My Home is read at the start, every half hour and before
/// stopping; in between PandEH counts (see Quota) and stops before the limit. Signed out
/// (the limit is the IP address's then), and in any case, it stops at the site's
/// "limit reached" picture.
fn fetch_images(
    inner: &Inner,
    conn: &Connection,
    id: i64,
    url: &str,
    name: &str,
    s: &Settings,
    stop: &AtomicBool,
) -> std::result::Result<PathBuf, Stop> {
    let io = |e: std::io::Error| Stop::Retry(e.to_string());
    let Some((prov, c)) = crate::recognize(url) else {
        return Err(Stop::Fail("not a gallery link".into()));
    };
    if prov.site() == crate::schale::SITE {
        return fetch_listed(inner, conn, id, url, name, s, stop);
    }
    let ex = prov.site() == crate::ehentai::EX_SITE;
    // ExHentai only with the sign-in; E-Hentai with it when there is one (for the image
    // limit), and past the content warning either way.
    let session = eh_session(prov.site());
    if ex && !session.as_deref().is_some_and(|c| c.contains("igneous")) {
        return Err(Stop::Fail("ExHentai needs its sign-in (Settings → Lookup → Sign-in), or download it from E-Hentai".into()));
    }
    let cookie = Some(match &session {
        Some(c) => format!("{c}; nw=1"),
        None => "nw=1".to_string(),
    });
    let signed_in = session
        .as_deref()
        .is_some_and(|c| c.contains("ipb_member_id"));
    // ExHentai's, for what E-Hentai no longer shows.
    let ex_cookie = if ex {
        cookie.clone()
    } else {
        eh_session(crate::ehentai::EX_SITE)
            .filter(|c| c.contains("igneous"))
            .map(|c| format!("{c}; nw=1"))
    };
    let cookie_for = |u: &str| {
        ex_cookie
            .as_deref()
            .filter(|_| u.starts_with("https://exhentai.org/"))
            .or(cookie.as_deref())
    };
    // Pictures fetched in this download so far, for what a ban notice is told.
    let fetched_here = std::cell::Cell::new(0usize);
    let get = |u: &str| -> std::result::Result<String, Stop> {
        let (status, text) = inner
            .fetch
            .page(u, cookie_for(u))
            .map_err(|e| Stop::Retry(format!("{e:#}")))?;
        if let Some(why) = refused(&text, pandeh_core::now_ms()) {
            let counts = LimitHit::record(conn, "a temporary ban", fetched_here.get());
            return Err(Stop::Fail(format!("{why} ({counts})")));
        }
        match status {
            200 => Ok(text),
            404 | 410 => Err(Stop::Fail(format!("{PAGE_GONE} (HTTP {status})"))),
            s => Err(Stop::Retry(format!("the site answered HTTP {s}"))),
        }
    };
    let wait = || -> std::result::Result<(), Stop> {
        let until = Instant::now() + page_gap(s);
        while Instant::now() < until {
            if stop.load(Ordering::Relaxed) {
                return Err(Stop::Paused);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    };
    // The image limit is the account's, shared by both sites; only E-Hentai shows it.
    let mut quota = Quota::load(conn).filter(|_| signed_in);
    // When this download last asked for it: one that can't be read isn't asked for on every picture.
    let asked = std::cell::Cell::new(0i64);
    let read_home = |quota: &mut Option<Quota>| -> std::result::Result<(), Stop> {
        asked.set(pandeh_core::now_ms());
        let page = get("https://e-hentai.org/home.php")?;
        let now = pandeh_core::now_ms();
        match crate::ehentai::image_limit(&page) {
            Some((used, max)) => {
                // Beside PandEH's own count: over a few of these its drift shows.
                let counted = quota.map_or(String::new(), |q| {
                    format!(
                        " (PandEH had counted about {:.0}, {:.0} of it since {})",
                        q.now(now),
                        q.hits,
                        &pandeh_core::log::stamp(q.home_at)[..16]
                    )
                });
                L::info("download", format!("Image limit on My Home: {used} of {max}{counted}"));
                let q = Quota::read(used, max, now);
                q.save(conn);
                *quota = Some(q);
            }
            None => match crate::ehentai::image_limit_note(&page) {
                Some(note) => {
                    L::info("download", format!("Image limit on My Home: {note} (no numbers; stopping only at the site's limit picture or a ban, and counting pictures)"));
                    let _ = pandeh_core::db::set_setting(conn, "image_limit_note", &format!("{}|{note}", gmt_day(now)));
                    let _ = pandeh_core::db::set_setting(conn, "image_quota", "");
                    *quota = None;
                }
                None => L::warn("download", "The image limit could not be read from My Home; going by PandEH's own count, if there is one, and the site's limit picture".to_string()),
            },
        }
        wait()
    };
    // Whether there is room for more, with My Home read again when it is time to.
    let room = |quota: &mut Option<Quota>| -> std::result::Result<(), Stop> {
        let pct = s.image_ceiling_pct;
        let now = pandeh_core::now_ms();
        if quota.is_some_and(|q| q.due(now, pct)) && now - asked.get() >= HOME_AGAIN_MS {
            match read_home(quota) {
                Err(Stop::Retry(why)) => L::warn(
                    "download",
                    format!("My Home could not be read ({why}); going by PandEH's own count of the image limit"),
                ),
                other => other?,
            }
        }
        let now = pandeh_core::now_ms();
        match quota.and_then(|q| q.left(now, pct).map(|left| (q, left))) {
            Some((q, left)) if left < 1.0 => Err(Stop::Rest(format!(
                "{REST}{}% of the image limit (about {:.0} of {:.0}, from My Home at {}; the rest is left for browsing). It goes on by itself at about {}, when there is room again, or with Resume",
                pct.min(IMAGE_CEILING_MAX),
                q.now(now),
                q.max,
                &pandeh_core::log::stamp(q.home_at)[11..16],
                &pandeh_core::log::stamp(now + REST_MS)[11..16]
            ))),
            _ => Ok(()),
        }
    };
    // My Home without numbers (IP-based limits) is read once a GMT day: its note is kept.
    if quota.is_none() && signed_in && limit_note_today(conn).is_none() {
        read_home(&mut quota)?;
    }
    room(&mut quota)?;

    no_folder(s)?;
    let work = work_path(&s.dir, id, name);
    adopt_unnumbered(conn, id, name, &s.dir.join(format!("{name}.images")), &work);
    std::fs::create_dir_all(&work).map_err(|e| {
        Stop::Fail(format!(
            "cannot use the download folder {}: {e}",
            s.dir.display()
        ))
    })?;
    // The page list, page by page of the gallery (20 to 200 thumbnails each, as the account shows them).
    let list_pages = |gallery: &str| page_list_either(gallery, ex_cookie.is_some(), &get, &wait);
    let (shown_at, (pages, _)) = list_pages(&c.url)?;
    // A newer version of a copy here: the pages that copy has aren't fetched again.
    reuse_pages(conn, id, url, &pages, &work, s, stop, &|old| {
        wait()?;
        list_pages(old).map(|(_, l)| l)
    })?;
    // One picture, from the page that shows it: (the file, its extension, whether it is the original).
    let picture = |page: &crate::SitePage,
                   viewer: &str,
                   img: &str|
     -> std::result::Result<(Vec<u8>, String, bool), Stop> {
        // The original file when that is chosen and the page offers one ("Download original":
        // only when what it shows is resized), signed in; else the picture shown.
        let original = if s.image_originals {
            crate::ehentai::original_url(viewer)
        } else {
            None
        };
        let body = match &original {
            Some(o) => inner.fetch.open_signed(o, cookie_for(o)),
            None => inner.fetch.open(img, 0),
        }
        .map_err(|e| Stop::Retry(format!("page {}: {e:#}", page.page)))?;
        if body.status != 200 {
            return Err(Stop::Retry(format!(
                "page {}: the image server answered HTTP {}",
                page.page, body.status
            )));
        }
        let mut data = Vec::new();
        body.reader
            .take(512 << 20)
            .read_to_end(&mut data)
            .map_err(|e| Stop::Retry(format!("page {}: {e}", page.page)))?;
        if data.is_empty() || pandeh_core::formats::sniff(&data).is_none() {
            // An original can be refused with a page instead (GP, a limit): said, not retried.
            if original.is_some() {
                let text = crate::ehentai::page_text(
                    &String::from_utf8_lossy(&data[..data.len().min(64 * 1024)]),
                    160,
                );
                return Err(Stop::Fail(format!(
                    "page {}: the site sent this instead of the original: \"{text}\"",
                    page.page
                )));
            }
            return Err(Stop::Retry(format!(
                "page {}: the image server sent something that is not a picture",
                page.page
            )));
        }
        // An original keeps its own name and format; a shown picture the format it came in.
        let ext_of = |name: &str| {
            name.rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .filter(|e| {
                    !e.is_empty() && e.len() <= 4 && e.bytes().all(|b| b.is_ascii_alphanumeric())
                })
        };
        let ext = match &original {
            Some(_) => ext_of(&page.name),
            None => img
                .split(['?', '#'])
                .next()
                .and_then(|u| u.rsplit('/').next())
                .and_then(ext_of),
        }
        .unwrap_or_else(|| "jpg".into());
        Ok((data, ext, original.is_some()))
    };
    // Saved as "<page>-<original name>" (the extension the picture came in): in order, and
    // recognizable on a retry.
    // Listed once, not for each page: a big folder on a network share takes a while each time.
    let (mut have, mut bytes) = pages_in(&work).map_err(io)?;
    let count = pages.len();
    let mut fetched = 0usize;
    let started = Instant::now();
    for page in &pages {
        if stop.load(Ordering::Relaxed) {
            return Err(Stop::Paused);
        }
        if have.contains(&page.page) {
            continue;
        }
        let done = pages.iter().filter(|p| have.contains(&p.page)).count();
        // Progress in bytes, the whole guessed from the pictures so far.
        let total_guess = if done > 0 {
            bytes * count as u64 / done as u64
        } else {
            0
        };
        let rate = if fetched > 0 {
            bytes as f64 / started.elapsed().as_secs_f64().max(0.1)
        } else {
            0.0
        };
        inner.live.lock().unwrap_or_else(|e| e.into_inner()).insert(
            id,
            Live {
                done: bytes,
                total: total_guess,
                rate,
            },
        );
        let _ = conn.execute(
            "UPDATE downloads SET bytes_done=?2, bytes_total=?3 WHERE id=?1",
            params![id, bytes as i64, total_guess as i64],
        );
        room(&mut quota)?;
        wait()?;
        let mut viewer_url = format!(
            "https://{}/s/{}/{}-{}",
            shown_at.split('/').nth(2).unwrap_or("e-hentai.org"),
            page.code,
            c.id,
            page.page
        );
        let mut tries = 0;
        let (data, ext, original) = loop {
            let viewer = get(&viewer_url)?;
            let Some(img) = crate::ehentai::image_url(&viewer) else {
                return Err(Stop::Fail(format!(
                    "page {} shows no picture: \"{}\"",
                    page.page,
                    crate::ehentai::page_text(&viewer, 160)
                )));
            };
            if crate::ehentai::is_limit_image(&img) {
                let counts = LimitHit::record(conn, "the limit picture", fetched);
                return Err(Stop::Fail(format!("the site's image limit is reached (it showed its limit picture at page {} of {count}, {counts}); Retry carries on from there later", page.page)));
            }
            match picture(page, &viewer, &img) {
                Ok(got) => break got,
                // As the page's own "reload broken image" does: the picture from another server.
                Err(Stop::Retry(why)) if tries < PICTURE_RETRIES => {
                    tries += 1;
                    L::warn(
                        "download",
                        format!("{name}: {why}; trying another image server"),
                    );
                    if let Some(from) = crate::ehentai::other_server(&viewer) {
                        let sep = if viewer_url.contains('?') { '&' } else { '?' };
                        viewer_url.push_str(&format!("{sep}nl={from}"));
                    }
                    for _ in 0..=tries {
                        wait()?;
                    }
                }
                Err(e) => return Err(e),
            }
        };
        let stem = page
            .name
            .rsplit_once('.')
            .map_or(page.name.as_str(), |(s, _)| s);
        let file = work.join(format!("{:04}-{}.{ext}", page.page, safe_name(stem)));
        let part = PathBuf::from(format!("{}.part", file.display()));
        std::fs::write(&part, &data).map_err(io)?;
        // A picture here is taken as finished on a retry: so it is, power cut or not.
        pandeh_core::platform::sync_file(&part).map_err(io)?;
        pandeh_core::platform::rename_with_retry(&part, &file).map_err(io)?;
        have.insert(page.page);
        bytes += data.len() as u64;
        fetched += 1;
        fetched_here.set(fetched);
        // What it cost (EHWiki): a shown picture 1 hit; an original about 10 per MB of it.
        let cost = if original {
            original_cost(data.len() as u64)
        } else {
            1.0
        } + RELOAD_COST * tries as f64;
        Tally::add(conn, cost);
        if let Some(q) = quota.as_mut() {
            q.add(cost, pandeh_core::now_ms());
            q.save(conn);
        }
        L::progress(format!(
            "Downloading {name} image by image: {} of {count}",
            done + 1
        ));
    }
    if let Some(q) = quota {
        L::info(
            "download",
            format!(
                "{name}: {fetched} pictures; image limit about {:.0} of {:.0} as PandEH counts it",
                q.now(pandeh_core::now_ms()),
                q.max
            ),
        );
    }
    let _ = conn.execute(
        "UPDATE downloads SET bytes_done=?2, bytes_total=?2 WHERE id=?1",
        params![id, bytes as i64],
    );
    // One taken away meanwhile would be missing from the archive.
    let (have, _) = pages_in(&work).map_err(io)?;
    if let Some(p) = pages.iter().find(|p| !have.contains(&p.page)) {
        return Err(Stop::Retry(format!(
            "page {} is no longer in the download's folder",
            p.page
        )));
    }
    let done_name = final_name(conn, id, url, name, None);
    pack_images((conn, id, url), &work, &s.dir, &done_name, s.cbz)
        .map_err(|e| Stop::Retry(format!("packing the pictures: {e:#}")))
}

/// The pages an image download's folder holds, and their size in bytes. Not one cut short
/// (`.part`): that is fetched again.
fn pages_in(work: &Path) -> std::io::Result<(std::collections::HashSet<i64>, u64)> {
    let (mut have, mut bytes) = (std::collections::HashSet::new(), 0);
    for e in std::fs::read_dir(work)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let page = name.split_once('-').and_then(|(n, _)| n.parse().ok());
        if let Some(n) = page.filter(|_| !name.ends_with(".part")) {
            have.insert(n);
            bytes += e.metadata().map_or(0, |m| m.len());
        }
    }
    Ok((have, bytes))
}

/// Koakuma: its download page lists each picture with its link and size (the site's
/// own download fetches them in the browser and packs them there, needing no sign-in for
/// the pictures). PandEH fetches the same pictures, checks each is the size listed
/// and a picture, and packs them as the site names them (001.webp, 002.webp …). Pictures
/// already in the work folder are kept, so a pause or a retry carries on, and those an older
/// version here has aren't fetched (`reuse_listed`).
fn fetch_listed(
    inner: &Inner,
    conn: &Connection,
    id: i64,
    url: &str,
    name: &str,
    s: &Settings,
    stop: &AtomicBool,
) -> std::result::Result<PathBuf, Stop> {
    let io = |e: std::io::Error| Stop::Retry(e.to_string());
    let data: String = conn
        .query_row("SELECT data FROM downloads WHERE id=?1", [id], |r| r.get(0))
        .map_err(|e| Stop::Fail(format!("{e:#}")))?;
    let v: serde_json::Value = serde_json::from_str(&data).unwrap_or_default();
    // (page number, link, size, extension), in page order.
    let mut pages: Vec<(i64, String, u64, String)> = v["listed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let link = p["url"]
                .as_str()
                .filter(|u| u.starts_with("https://"))?
                .to_string();
            let ext = p["ext"]
                .as_str()
                .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| {
                    !e.is_empty() && e.len() <= 5 && e.bytes().all(|b| b.is_ascii_alphanumeric())
                })
                .unwrap_or_else(|| "jpg".into());
            Some((p["n"].as_i64()?, link, p["size"].as_u64().unwrap_or(0), ext))
        })
        .collect();
    if pages.is_empty() {
        return Err(Stop::Fail(
            "the browser sent no list of the gallery's pictures: download it again from its page"
                .into(),
        ));
    }
    pages.sort_by_key(|p| p.0);
    pages.dedup_by_key(|p| p.0);
    no_folder(s)?;
    let work = work_path(&s.dir, id, name);
    adopt_unnumbered(conn, id, name, &s.dir.join(format!("{name}.images")), &work);
    std::fs::create_dir_all(&work).map_err(|e| {
        Stop::Fail(format!(
            "cannot use the download folder {}: {e}",
            s.dir.display()
        ))
    })?;
    let count = pages.len();
    // As the site numbers them: at least three digits.
    let width = 3.max(count.to_string().len());
    let file_of = |i: usize| work.join(format!("{:04}-{:0width$}.{}", i + 1, i + 1, pages[i].3));
    reuse_listed(conn, id, url, &pages, &work, &file_of, stop)?;
    let total: u64 = pages.iter().map(|p| p.2).sum();
    let mut bytes: u64 = 0;
    let started = Instant::now();
    let mut fetched = 0u64;
    for (i, (n, link, size, _)) in pages.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Err(Stop::Paused);
        }
        // "<order>-<the site's name>": in order here; the archive keeps the site's name.
        let file = file_of(i);
        if let Ok(m) = std::fs::metadata(&file) {
            bytes += m.len();
            continue;
        }
        let rate = if fetched > 0 {
            fetched as f64 / started.elapsed().as_secs_f64().max(0.1)
        } else {
            0.0
        };
        inner.live.lock().unwrap_or_else(|e| e.into_inner()).insert(
            id,
            Live {
                done: bytes,
                total,
                rate,
            },
        );
        let _ = conn.execute(
            "UPDATE downloads SET bytes_done=?2, bytes_total=?3 WHERE id=?1",
            params![id, bytes as i64, total as i64],
        );
        let body = inner
            .fetch
            .open(link, 0)
            .map_err(|e| Stop::Retry(format!("page {n}: {e:#}")))?;
        match body.status {
            200 => {}
            404 | 410 => return Err(Stop::Fail(format!("page {n}: the image server no longer has it (HTTP {}); the site may have updated the gallery: download it again from its page", body.status))),
            st => return Err(Stop::Retry(format!("page {n}: the image server answered HTTP {st}"))),
        }
        let mut data = Vec::new();
        body.reader
            .take(512 << 20)
            .read_to_end(&mut data)
            .map_err(io)?;
        if *size > 0 && data.len() as u64 != *size {
            return Err(Stop::Retry(format!(
                "page {n}: {} bytes came instead of {size}",
                data.len()
            )));
        }
        if pandeh_core::formats::sniff(&data).is_none() {
            return Err(Stop::Retry(format!(
                "page {n}: the image server sent something that is not a picture"
            )));
        }
        let part = PathBuf::from(format!("{}.part", file.display()));
        std::fs::write(&part, &data).map_err(io)?;
        // A picture here is taken as finished on a retry: so it is, power cut or not.
        pandeh_core::platform::sync_file(&part).map_err(io)?;
        pandeh_core::platform::rename_with_retry(&part, &file).map_err(io)?;
        bytes += data.len() as u64;
        fetched += data.len() as u64;
        L::progress(format!("Downloading {name}: picture {} of {count}", i + 1));
    }
    let _ = conn.execute(
        "UPDATE downloads SET bytes_done=?2, bytes_total=?2 WHERE id=?1",
        params![id, bytes as i64],
    );
    let done_name = final_name(conn, id, url, name, None);
    pack_images((conn, id, url), &work, &s.dir, &done_name, s.cbz)
        .map_err(|e| Stop::Retry(format!("packing the pictures: {e:#}")))
}

/// The SHA-256 of the picture a Koakuma link is to: its file name there starts with it. None
/// when it doesn't, so that the picture is fetched as usual.
fn sha256_in_link(link: &str) -> Option<String> {
    let name = link.split(['?', '#']).next()?.rsplit('/').next()?;
    let hex = name.split(['-', '.']).next()?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| hex.to_lowercase())
}

/// For a newer version of a gallery here, from Koakuma's list of its pictures: put those the
/// copy here already has into the work folder, so that only the rest are fetched. A page here
/// is the same one when it is that very file, whatever it is called. The copy is only read.
fn reuse_listed(
    conn: &Connection,
    id: i64,
    url: &str,
    pages: &[(i64, String, u64, String)],
    work: &Path,
    file_of: &dyn Fn(usize) -> PathBuf,
    stop: &AtomicBool,
) -> std::result::Result<(), Stop> {
    // Once: a retry has them in the folder already.
    let looked = work.join("looked");
    if looked.exists() {
        return Ok(());
    }
    // Where each file goes: a picture used twice is one file.
    let mut wanted: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        if let Some(sha) = sha256_in_link(&p.1) {
            wanted.entry(sha).or_default().push(i);
        }
    }
    let Some((copy, folder)) = older_here(conn, id, url).filter(|_| !wanted.is_empty()) else {
        return Ok(());
    };
    let mut taken = 0;
    for (i, p) in copy.pages.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Err(Stop::Paused);
        }
        L::progress(format!(
            "Looking for pages {folder} already has: {} of {}",
            i + 1,
            copy.pages.len()
        ));
        let Some(bytes) = copy.read(&p.filename)? else {
            continue;
        };
        for at in wanted
            .remove(&pandeh_core::filehash::sha256(&bytes))
            .unwrap_or_default()
        {
            taken += usize::from(keep_page(&file_of(at), &bytes)?);
        }
    }
    let _ = std::fs::write(&looked, b"");
    L::info(
        "download",
        format!(
            "{taken} of {} pages are in {folder} already; fetching the rest",
            pages.len()
        ),
    );
    Ok(())
}

/// Every page of a gallery as its site pages list them, and how many it says there are.
/// `get` reads a page, `wait` keeps the pace between two.
pub(crate) fn page_list(
    gallery: &str,
    get: &dyn Fn(&str) -> std::result::Result<String, Stop>,
    wait: &dyn Fn() -> std::result::Result<(), Stop>,
) -> std::result::Result<(Vec<crate::SitePage>, i64), Stop> {
    let mut pages: Vec<crate::SitePage> = Vec::new();
    let mut total = 0;
    let gid = crate::recognize(gallery).map(|(_, c)| c.id.to_string());
    for p in 0.. {
        let list_url = if p == 0 {
            gallery.to_string()
        } else {
            format!("{gallery}?p={p}")
        };
        let page = get(&list_url)?;
        let g = crate::ehentai::parse_gallery_pages(&page, gid.as_deref()).map_err(|_| {
            Stop::Fail(format!(
                "the gallery page could not be read: \"{}\"",
                crate::ehentai::page_text(&page, 160)
            ))
        })?;
        total = g.total.max(total);
        let before = pages.len();
        for n in g.pages {
            if !pages.iter().any(|h| h.page == n.page) {
                pages.push(n);
            }
        }
        if pages.len() as i64 >= total || pages.len() == before {
            break;
        }
        wait()?;
    }
    if pages.is_empty() {
        return Err(Stop::Fail("the gallery page lists no pages".into()));
    }
    pages.sort_by_key(|p| p.page);
    Ok((pages, total))
}

/// What the reason starts with when the site has no such gallery page.
pub(crate) const PAGE_GONE: &str = "the gallery page is gone";

/// `page_list`, on ExHentai when E-Hentai has no such page and there is a sign-in for it
/// (`signed_in`). With the address it was found at.
pub(crate) fn page_list_either(
    gallery: &str,
    signed_in: bool,
    get: &dyn Fn(&str) -> std::result::Result<String, Stop>,
    wait: &dyn Fn() -> std::result::Result<(), Stop>,
) -> std::result::Result<(String, (Vec<crate::SitePage>, i64)), Stop> {
    match (
        page_list(gallery, get, wait),
        crate::ehentai::on_exhentai(gallery),
    ) {
        (Err(Stop::Fail(why)), Some(there)) if signed_in && why.starts_with(PAGE_GONE) => {
            wait()?;
            let list = page_list(&there, get, wait)?;
            L::info(
                "download",
                format!("{gallery} is not on E-Hentai: read on ExHentai instead"),
            );
            Ok((there, list))
        }
        (list, _) => Ok((gallery.to_string(), list?)),
    }
}

/// A page of the site's list by what its file is called in an archive, for telling which
/// page of an earlier image download is which.
fn page_stem(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    safe_name(file.rsplit_once('.').map_or(file, |(s, _)| s)).to_lowercase()
}

/// A site gallery's page list, by its link (`page_list`).
type ListPages<'a> = &'a dyn Fn(&str) -> std::result::Result<(Vec<crate::SitePage>, i64), Stop>;

/// The copy here that a newer version is compared with. Only ever read.
struct CopyHere {
    root: PathBuf,
    rel: String,
    kind: i64,
    pages: Vec<pandeh_core::query::PageRow>,
    /// Which picture each page of an earlier image download is, by its name.
    resized: HashMap<String, String>,
}

impl CopyHere {
    /// The copy `gallery_id`, for comparing with `url`, a newer version of it. The site's page
    /// list says which picture each page is (its original file's SHA-1), so:
    /// - a page here that is that very file is the same one, whatever it is called;
    /// - a copy PandEH downloaded image by image holds the site's resized pictures, which no
    ///   list names. The older version's own list says which page each was (`list`). Not when
    ///   original files are asked for: a resized picture is then no page of it.
    fn open(
        conn: &Connection,
        gallery_id: i64,
        url: &str,
        originals: bool,
        list: ListPages,
    ) -> std::result::Result<Option<CopyHere>, Stop> {
        let Some(mut copy) = CopyHere::at(conn, gallery_id) else {
            return Ok(None);
        };
        let by_images =
            pandeh_core::internal::has(conn, gallery_id, pandeh_core::internal::IMAGE_DOWNLOAD)
                .unwrap_or(false);
        if !by_images || originals {
            return Ok(Some(copy));
        }
        let newest = pandeh_core::chain::gallery_ids(url).map_or(0, |g| g.0);
        let old = pandeh_core::db::sources(conn, gallery_id)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(u, _)| Some((pandeh_core::chain::gallery_ids(&u)?.0, u)))
            .filter(|(n, _)| *n < newest)
            .max();
        let read = match old {
            Some((_, u)) => match list(&u) {
                Ok(l) => Some(l),
                // The older version's page is gone, say: nothing is known of them then.
                Err(Stop::Retry(_)) => None,
                Err(Stop::Fail(why)) if !is_refusal(&why) => None,
                Err(e) => return Err(e),
            },
            None => None,
        };
        if let Some((old, total)) = read {
            // The whole of it, each page with a name of its own: else no telling which is
            // which. Numbered in front, when the names alone don't say the order (pack_images).
            if old.len() == copy.pages.len() && old.len() as i64 == total {
                let by = |name: &dyn Fn(&crate::SitePage) -> String| -> HashMap<String, String> {
                    old.iter().map(|p| (name(p), p.code.clone())).collect()
                };
                let width = old.len().to_string().len();
                let numbered = by(&|p| format!("{:0width$}_{}", p.page, page_stem(&p.name)));
                let plain = by(&|p| page_stem(&p.name));
                let here = |p: &pandeh_core::query::PageRow| page_stem(&p.filename);
                if copy.pages.iter().all(|p| numbered.contains_key(&here(p))) {
                    copy.resized = numbered;
                } else if plain.len() == old.len() {
                    copy.resized = plain;
                }
            }
        }
        Ok(Some(copy))
    }

    /// The copy `gallery_id` and its pages. None when it is gone.
    fn at(conn: &Connection, gallery_id: i64) -> Option<CopyHere> {
        use pandeh_core::rusqlite;
        let here: rusqlite::Result<(String, String, i64)> = conn.query_row(
            &format!(
                "SELECT {}, g.path, g.kind FROM galleries g JOIN roots r ON r.id=g.root_id WHERE g.id=?1",
                pandeh_core::db::ROOT_PATH
            ),
            [gallery_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        );
        let (Ok((root, rel, kind)), Ok(pages)) =
            (here, pandeh_core::query::pages(conn, gallery_id))
        else {
            return None;
        };
        Some(CopyHere {
            root: root.into(),
            rel,
            kind,
            pages,
            resized: HashMap::new(),
        })
    }

    /// A page's file. None when it can't be read or is no picture; an error when nothing here
    /// can be, as when a network drive is away: then its pages aren't missing.
    fn read(&self, name: &str) -> std::result::Result<Option<Vec<u8>>, Stop> {
        let src = pandeh_core::io::PageSource::new(&self.root, &self.rel, self.kind, name);
        match pandeh_core::io::read_page(&src) {
            Ok(b) => Ok(pandeh_core::formats::sniff(&b).is_some().then_some(b)),
            Err(_) if self.root.is_dir() => Ok(None),
            Err(_) => Err(Stop::Retry(format!(
                "the library folder {} can't be reached",
                self.root.display()
            ))),
        }
    }
}

/// The copy here, (id, folder), that download `id` of the gallery `url` is a newer version of.
fn older_id(conn: &Connection, id: i64, url: &str) -> Option<(i64, String)> {
    let parent = conn
        .query_row("SELECT data FROM downloads WHERE id=?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .ok()
        .and_then(|d| serde_json::from_str::<serde_json::Value>(&d).ok())
        .and_then(|v| v["parent"].as_str().map(str::to_string))
        .unwrap_or_default();
    match crate::companion::known(conn, url, &parent) {
        Ok(Some(crate::companion::Known::OlderVersion { gallery_id, folder })) => {
            Some((gallery_id, folder))
        }
        _ => None,
    }
}

/// That copy, to read, and its folder's name.
fn older_here(conn: &Connection, id: i64, url: &str) -> Option<(CopyHere, String)> {
    let (gallery_id, folder) = older_id(conn, id, url)?;
    Some((CopyHere::at(conn, gallery_id)?, folder))
}

/// Put a page into the work folder as `file`, whole or not at all. False: it is there already.
fn keep_page(file: &Path, bytes: &[u8]) -> std::result::Result<bool, Stop> {
    if file.exists() {
        return Ok(false);
    }
    let part = PathBuf::from(format!("{}.part", file.display()));
    let io = |e: std::io::Error| Stop::Retry(e.to_string());
    std::fs::write(&part, bytes).map_err(io)?;
    pandeh_core::platform::sync_file(&part).map_err(io)?;
    pandeh_core::platform::rename_with_retry(&part, file).map_err(io)?;
    Ok(true)
}

/// Image by image is for a newer version with at most this part of its pages new.
const FEW_NEW: f64 = 0.25;

/// Whether only a few pages of `url`, a newer version, are not in the copy `gallery_id` here.
/// Reads no more of the copy than it takes to tell, as long as `go_on`.
pub(crate) fn few_new(
    conn: &Connection,
    gallery_id: i64,
    url: &str,
    originals: bool,
    list: ListPages,
    go_on: &dyn Fn() -> bool,
) -> std::result::Result<bool, Stop> {
    let (pages, _) = list(url)?;
    let Some(copy) = CopyHere::open(conn, gallery_id, url, originals, list)? else {
        return Err(Stop::Fail("the copy here is gone".into()));
    };
    // How many of its pages each picture is.
    let mut wanted: HashMap<&str, usize> = HashMap::new();
    for p in &pages {
        *wanted.entry(p.code.as_str()).or_default() += 1;
    }
    let need = pages.len() - (pages.len() as f64 * FEW_NEW) as usize;
    // The most pages one file here can be: a picture used twice is one file, or two.
    let most = wanted.values().copied().max().unwrap_or(1);
    let mut found = 0;
    for (i, p) in copy.pages.iter().enumerate() {
        if found >= need || found + (copy.pages.len() - i) * most < need {
            break;
        }
        if !go_on() {
            return Err(Stop::Paused);
        }
        let known = copy.resized.get(&page_stem(&p.filename));
        found += match known.and_then(|c| wanted.remove(c.as_str())) {
            Some(n) => n,
            None => match copy.read(&p.filename)? {
                Some(b) => wanted
                    .remove(&pandeh_core::filehash::sha1_hex(&b)[..10])
                    .unwrap_or(0),
                None => 0,
            },
        };
    }
    Ok(found >= need)
}

/// For a newer version of a gallery here, put the pages the copy here already has into
/// `work` (see CopyHere), so that only the rest are fetched. Anything unclear is fetched as
/// usual.
#[allow(clippy::too_many_arguments)]
fn reuse_pages(
    conn: &Connection,
    id: i64,
    url: &str,
    pages: &[crate::SitePage],
    work: &Path,
    s: &Settings,
    stop: &AtomicBool,
    list: ListPages,
) -> std::result::Result<(), Stop> {
    // Once: a retry has them in the folder already.
    let looked = work.join("looked");
    if looked.exists() {
        return Ok(());
    }
    let Some((gallery_id, folder)) = older_id(conn, id, url) else {
        return Ok(());
    };
    let Some(copy) = CopyHere::open(conn, gallery_id, url, s.image_originals, list)? else {
        return Ok(());
    };
    let mut taken = 0;
    for p in &copy.pages {
        if stop.load(Ordering::Relaxed) {
            return Err(Stop::Paused);
        }
        let Some(bytes) = copy.read(&p.filename)? else {
            continue;
        };
        let sha = pandeh_core::filehash::sha1_hex(&bytes);
        let code = match pages.iter().any(|x| x.code == sha[..10]) {
            true => sha[..10].to_string(),
            false => match copy.resized.get(&page_stem(&p.filename)) {
                Some(c) => c.clone(),
                None => continue,
            },
        };
        let ext = p
            .filename
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .filter(|e| e.len() <= 4 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or_else(|| "jpg".into());
        for x in pages.iter().filter(|x| x.code == code) {
            let stem = x.name.rsplit_once('.').map_or(x.name.as_str(), |(s, _)| s);
            let file = work.join(format!("{:04}-{}.{ext}", x.page, safe_name(stem)));
            taken += usize::from(keep_page(&file, &bytes)?);
        }
    }
    let _ = std::fs::write(&looked, b"");
    L::info(
        "download",
        format!(
            "{taken} of {} pages are in {folder} already; fetching the rest",
            pages.len()
        ),
    );
    Ok(())
}

/// Pack a downloaded gallery's pictures into a stored archive under its own name (never
/// over an existing one; the folder goes once the archive is written).
fn pack_images(
    row: (&Connection, i64, &str),
    work: &Path,
    dir: &Path,
    name: &str,
    cbz: bool,
) -> Result<PathBuf> {
    // Each is "<page>-<name>" (see fetch_images).
    let mut files: Vec<(i64, String, PathBuf)> = std::fs::read_dir(work)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e != "part"))
        .map(|p| {
            let full = p.file_name().and_then(|n| n.to_str()).unwrap_or("page");
            let (n, name) = full.split_once('-').unwrap_or(("", full));
            (n.parse().unwrap_or(i64::MAX), name.to_string(), p)
        })
        .collect();
    files.sort();
    let names = pandeh_core::order::names(
        &files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                (
                    if f.0 == i64::MAX { i as i64 + 1 } else { f.0 },
                    f.1.clone(),
                )
            })
            .collect::<Vec<_>>(),
    );
    anyhow::ensure!(!files.is_empty(), "no pictures to pack");
    let tmp = PathBuf::from(format!("{}.tmp", work.display()));
    {
        let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&tmp)?));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .large_file(true);
        for ((_, _, f), shown) in files.iter().zip(&names) {
            // Dated when it was downloaded.
            zip.start_file(
                shown.as_str(),
                opts.last_modified_time(pandeh_core::pack::file_time(f)),
            )?;
            zip.write_all(&std::fs::read(f)?)?;
        }
        zip.finish()?.flush()?;
    }
    let dest = finish(row, &tmp, dir, name, cbz)?;
    // The archive is done whether or not the folder can go (a picture open elsewhere).
    if let Err(e) = std::fs::remove_dir_all(work) {
        L::warn(
            "download",
            format!("{name}: its folder of pictures is still there: {e}"),
        );
    }
    Ok(dest)
}

/// Where a download being finished goes: [its link, the file it was, its own name].
fn landing_key(id: i64) -> String {
    format!("download_landing:{id}")
}

/// The file of a download that got its own name, but was stopped before the list said so:
/// it is done, not to be fetched again and saved as "name (2)".
fn landed(conn: &Connection, id: i64, url: &str) -> Option<PathBuf> {
    let noted = pandeh_core::db::get_setting(conn, &landing_key(id))?;
    let [link, from, dest]: [String; 3] = serde_json::from_str(&noted).ok()?;
    let dest = PathBuf::from(dest);
    let there = std::fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() > 0);
    (link == url && there && !Path::new(&from).exists()).then_some(dest)
}

/// The download is in the list as done.
fn mark_done(conn: &Connection, id: i64, dest: &Path) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE downloads SET state='done', dest=?2, error='', finished_at=?3 WHERE id=?1",
        params![id, dest.display().to_string(), pandeh_core::now_ms()],
    )?;
    tx.execute("DELETE FROM settings WHERE key=?1", [landing_key(id)])?;
    Ok(tx.commit()?)
}

/// How much of a part file can be carried on from. A power cut can leave its end as zeros
/// that were never written: those are cut off, and fetched again.
fn sound_length(part: &Path) -> std::io::Result<u64> {
    use std::io::{Seek, SeekFrom};
    const BLOCK: u64 = 4096;
    let mut f = match OpenOptions::new().read(true).write(true).open(part) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let len = f.metadata()?.len();
    let mut keep = len;
    let mut buf = [0u8; BLOCK as usize];
    // Whole blocks of zeros only: an archive's own last bytes are often a few.
    while keep >= BLOCK {
        f.seek(SeekFrom::Start(keep - BLOCK))?;
        f.read_exact(&mut buf)?;
        if buf.iter().any(|b| *b != 0) {
            break;
        }
        keep -= BLOCK;
    }
    if keep < len {
        f.set_len(keep)?;
    }
    Ok(keep)
}

/// The finished file under its own name (never over an existing one), for a download
/// (`row`: the list, its number and link).
fn finish(
    (conn, id, url): (&Connection, i64, &str),
    part: &Path,
    dir: &Path,
    name: &str,
    cbz: bool,
) -> std::io::Result<PathBuf> {
    // On the disk before the list says done and the pictures it was made of go.
    pandeh_core::platform::sync_file(part)?;
    // One at a time: a rename replaces what is there, so two downloads finishing together
    // must not both find the same name free.
    static NAMING: Mutex<()> = Mutex::new(());
    let _naming = NAMING.lock().unwrap_or_else(|e| e.into_inner());
    let ext = if cbz { "cbz" } else { "zip" };
    let mut dest = dir.join(format!("{name}.{ext}"));
    let mut n = 2;
    while dest.exists() {
        dest = dir.join(format!("{name} ({n}).{ext}"));
        n += 1;
    }
    let noted = serde_json::json!([url, part.display().to_string(), dest.display().to_string()]);
    let _ = pandeh_core::db::set_setting(conn, &landing_key(id), &noted.to_string());
    pandeh_core::platform::rename_with_retry(part, &dest)?;
    Ok(dest)
}

/// Finished downloads not linked to their gallery yet: (download id, file, gallery link).
pub fn unlinked(conn: &Connection) -> Result<Vec<(i64, String, String)>> {
    let mut st = conn.prepare("SELECT id, dest, gallery_url FROM downloads WHERE state='done' AND linked=0 AND gallery_url<>''")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

/// A note is written when a download is queued ("A newer version of X, which is in your
/// library"). Done since: it says what became of that copy. How many were changed.
pub fn settle_notes(conn: &Connection) -> Result<usize> {
    // X was queued for deletion by this download.
    let replaced = conn.execute(
        "UPDATE downloads SET note='Replaced ' || g.folder_name || ', which went to the delete queue'
           FROM galleries g JOIN delete_queue q ON q.gallery_id=g.id AND q.reason=?1
          WHERE downloads.state='done' AND downloads.note IN
                ('A newer version of ' || g.folder_name || ', which is in your library',
                 'Already in your library: ' || g.folder_name)",
        [pandeh_core::trash::reason::NEWER_DOWNLOAD],
    )?;
    // X has been deleted since.
    let gone = conn.execute(
        "UPDATE downloads SET note=replace(note, ', which is in your library', ', which is no longer in your library')
          WHERE state='done' AND note LIKE 'A newer version of %, which is in your library'
            AND NOT EXISTS(SELECT 1 FROM galleries g WHERE g.missing=0
                           AND downloads.note='A newer version of ' || g.folder_name || ', which is in your library')",
        [],
    )?;
    Ok(replaced + gone)
}

pub fn mark_linked(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("UPDATE downloads SET linked=1 WHERE id=?1", [id])
        .context("marking a download linked")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_downloads_note_says_what_became_of_the_older_copy() {
        let conn = pandeh_core::db::open_in_memory().unwrap();
        pandeh_core::db::add_root(&conn, "l", "L", pandeh_core::db::RootRole::Library).unwrap();
        for (i, name) in ["Old.zip", "Kept.zip"].iter().enumerate() {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
                 VALUES (?1, (SELECT id FROM roots), ?2, 1, ?2, ?2, ?2, 1, 1, 1, 1)",
                params![i as i64 + 1, name],
            )
            .unwrap();
        }
        let known = |folder: &str| {
            crate::companion::Known::OlderVersion {
                gallery_id: 1,
                folder: folder.into(),
            }
            .describe()
        };
        let rows = [
            ("done", "Old.zip"),
            ("done", "Kept.zip"),
            ("done", "Gone.zip"),
            ("queued", "Old.zip"),
        ];
        for (state, folder) in rows {
            conn.execute(
                "INSERT INTO downloads(url, name, state, note, added_at) VALUES (?1, 'G', ?2, ?3, 0)",
                params![format!("https://a.example/{state}/{folder}"), state, known(folder)],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO delete_queue(gallery_id, added_at, reason) VALUES (1, 0, ?1)",
            [pandeh_core::trash::reason::NEWER_DOWNLOAD],
        )
        .unwrap();
        assert_eq!(settle_notes(&conn).unwrap(), 2);
        assert_eq!(settle_notes(&conn).unwrap(), 0);
        let notes: Vec<String> = conn
            .prepare("SELECT note FROM downloads ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(notes[0], "Replaced Old.zip, which went to the delete queue");
        assert_eq!(notes[1], known("Kept.zip"));
        assert_eq!(
            notes[2],
            "A newer version of Gone.zip, which is no longer in your library"
        );
        assert_eq!(notes[3], known("Old.zip"));
    }

    #[test]
    fn a_download_stopped_just_before_it_was_marked_done_is_not_fetched_again() {
        let conn = pandeh_core::db::open_in_memory().unwrap();
        let url = "https://abc.hath.network/archive/1/x/0/1";
        conn.execute("INSERT INTO downloads(url, gallery_url, name, added_at, data, note, state) VALUES (?1, '', 'G', 0, '', '', 'active')", [url]).unwrap();
        let id = conn.last_insert_rowid();
        let dir = tempfile::tempdir().unwrap();
        let (work, taken) = (dir.path().join("G.1.images"), dir.path().join("G.cbz"));
        std::fs::create_dir(&work).unwrap();
        std::fs::write(work.join("0001-a.jpg"), b"picture").unwrap();
        std::fs::write(&taken, b"another gallery").unwrap();
        assert_eq!(landed(&conn, id, url), None);
        let dest = pack_images((&conn, id, url), &work, dir.path(), "G", true).unwrap();
        assert_eq!(dest, dir.path().join("G (2).cbz"));
        assert!(!work.exists());
        // Stopped here: the next start finds the file, and only for the same link.
        assert_eq!(landed(&conn, id, url), Some(dest.clone()));
        assert_eq!(landed(&conn, id, "https://other.example/2"), None);
        // Stopped before the rename instead: a file of that name is not this download's.
        std::fs::write(dir.path().join("G.1.images.tmp"), b"PK").unwrap();
        assert_eq!(landed(&conn, id, url), None);
        std::fs::remove_file(dir.path().join("G.1.images.tmp")).unwrap();
        // Done: queued again on purpose, it is fetched again.
        mark_done(&conn, id, &dest).unwrap();
        assert_eq!(landed(&conn, id, url), None);
        let state: String = conn
            .query_row("SELECT state FROM downloads", [], |r| r.get(0))
            .unwrap();
        assert_eq!(state, "done");
    }

    #[test]
    fn a_part_file_ending_in_zeros_is_carried_on_from_before_them() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("G.1.part");
        assert_eq!(sound_length(&part).unwrap(), 0);
        // An archive's own end: two zeros.
        std::fs::write(&part, [vec![7u8; 9000], vec![0; 2]].concat()).unwrap();
        assert_eq!(sound_length(&part).unwrap(), 9002);
        std::fs::write(&part, [vec![7u8; 9000], vec![0; 50_000]].concat()).unwrap();
        let kept = sound_length(&part).unwrap();
        assert!((9000..9000 + 4096).contains(&kept), "{kept}");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), kept);
        std::fs::write(&part, vec![0; 8192]).unwrap();
        assert_eq!(sound_length(&part).unwrap(), 0);
    }

    #[test]
    fn a_site_with_its_own_limit_runs_no_more_than_that_at_once() {
        let conn = pandeh_core::db::open_in_memory().unwrap();
        let add = |url: &str, state: &str| {
            conn.execute("INSERT INTO downloads(url, gallery_url, name, added_at, data, note, state) VALUES (?1, '', ?1, 0, '', '', ?2)", params![url, state]).unwrap();
        };
        add("https://hentainexus.com/zip/1", "active");
        add("https://hentainexus.com/zip/2", "queued");
        add("https://hentainexus.com/zip/3", "queued");
        add("https://abc.hath.network/archive/1/x/0/1?start=1", "queued");
        add("https://hentainexus.com/zip/4", "queued");
        add("https://abc.hath.network/archive/2/y/0/1?start=1", "queued");
        // One HentaiNexus download running: one more of its may start; the others wait their turn behind the archive links.
        assert_eq!(next_to_start(&conn, 10), [2, 4, 6]);
        assert_eq!(next_to_start(&conn, 2), [2, 4]);
    }

    #[test]
    fn every_download_is_named_by_the_template_and_a_filled_name_stays_as_it_is() {
        let conn = pandeh_core::db::open_in_memory().unwrap();
        pandeh_core::db::set_setting(
            &conn,
            "download_template",
            "[{circle} ({artist})] {title} ({parody}) [{language}] {extras}",
        )
        .unwrap();
        conn.execute("INSERT INTO downloads(url, gallery_url, name, added_at, data, note, state) VALUES ('https://abc.hath.network/archive/1/x/0/1', '', 'q', 0, '', '', 'active')", []).unwrap();
        let id = conn.last_insert_rowid();
        let archive = "https://abc.hath.network/archive/1/x/0/1";
        // An E-Hentai archive, a link pasted by hand: the event goes, as the template says.
        for (queued, want) in [
            ("(C97) [Kumobako (Kumo)] Maruishi (Moon Saga Sun and Moon) [English]", "[Kumobako (Kumo)] Maruishi (Moon Saga Sun and Moon) [English]"),
            ("(C101) [Ginga Ressha (Hoshino Ao)] SKY：07 (Star Chronicle／Night Liner, Star Chronicle／Origins) [English] {Scanlate.net}", "[Ginga Ressha (Hoshino Ao)] SKY：07 (Star Chronicle／Night Liner, Star Chronicle／Origins) [English] {Scanlate.net}"),
            ("(Yukimatsuri Sokubaikai 17) [Mikan Juice (Sato)] Fuyugomori Winter [English]", "[Mikan Juice (Sato)] Fuyugomori Winter [English]"),
        ] {
            let named = final_name(&conn, id, archive, queued, None);
            assert_eq!(named, want);
            // Already filled when it was queued (the browser does): unchanged the second time.
            assert_eq!(final_name(&conn, id, archive, &named, None), named);
        }
        // HentaiNexus's own file name is still what fills it.
        assert_eq!(
            final_name(
                &conn,
                id,
                "https://hentainexus.com/zip/1",
                "Queued",
                Some("(C105) [Blue Circle (Akane)] Little Garden [English]")
            ),
            "[Blue Circle (Akane)] Little Garden [English]"
        );
        // A title without its circle and artist: the site's tags, as the browser sent them, fill them in.
        let data = r#"{"tags":["language:english","language:translated","parody:original","group:yamabiko koubou","artist:kitarou","female:big ass"],"title":"x"}"#;
        conn.execute(
            "UPDATE downloads SET data=?2 WHERE id=?1",
            pandeh_core::rusqlite::params![id, data],
        )
        .unwrap();
        let queued = "The 190cm Librarian Who Won't Let Me Leave 4 [English]";
        let named = final_name(&conn, id, archive, queued, None);
        assert_eq!(
            named,
            "[Yamabiko Koubou (Kitarou)] The 190cm Librarian Who Won't Let Me Leave 4 [English]"
        );
        assert_eq!(final_name(&conn, id, archive, &named, None), named);
        // A name alone in brackets that the tags call a group is the circle, and the artist tag joins it.
        let data = r#"{"tags":["group:pondweed","artist:a small pond frog sings alone","language:english"]}"#;
        conn.execute(
            "UPDATE downloads SET data=?2 WHERE id=?1",
            pandeh_core::rusqlite::params![id, data],
        )
        .unwrap();
        assert_eq!(
            final_name(&conn, id, archive, "[Pondweed] Part 1", None),
            "[Pondweed (A Small Pond Frog Sings Alone)] Part 1 [English]"
        );
        // One name both the group and the artist is written once; a language already in the name is not added again.
        let data =
            r#"{"tags":["group:shirakawa midori","artist:shirakawa midori","language:english"]}"#;
        conn.execute(
            "UPDATE downloads SET data=?2 WHERE id=?1",
            pandeh_core::rusqlite::params![id, data],
        )
        .unwrap();
        assert_eq!(
            final_name(
                &conn,
                id,
                archive,
                "[Shirakawa Midori] Compilation [English]",
                None
            ),
            "[Shirakawa Midori] Compilation [English]"
        );
        assert_eq!(
            final_name(
                &conn,
                id,
                archive,
                "[Shirakawa Midori] A Quiet Evening [English] + Extra chapter",
                None
            ),
            "[Shirakawa Midori] A Quiet Evening [English] + Extra chapter"
        );
    }

    #[test]
    fn a_download_renamed_by_hand_is_saved_under_that_name() {
        let conn = pandeh_core::db::open_in_memory().unwrap();
        conn.execute("INSERT INTO downloads(url, gallery_url, name, added_at, data, note, state) VALUES ('https://hentainexus.com/zip/1', '', 'Queued Name', 0, '', '', 'active')", []).unwrap();
        let id = conn.last_insert_rowid();
        // Not finished: it gets the name when done, over even the site's own.
        assert_eq!(rename(&conn, id, "My: Name").unwrap(), "My： Name");
        assert_eq!(
            final_name(
                &conn,
                id,
                "https://hentainexus.com/zip/1",
                "Queued Name",
                Some("Server Name")
            ),
            "My： Name"
        );

        // Finished, and not a gallery in the library: the file is renamed now.
        let dir = std::env::temp_dir().join(format!("peh-dl-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Old.zip");
        std::fs::write(&file, b"PK").unwrap();
        conn.execute(
            "UPDATE downloads SET state='done', dest=?2 WHERE id=?1",
            params![id, file.display().to_string()],
        )
        .unwrap();
        rename(&conn, id, "New").unwrap();
        assert!(dir.join("New.zip").exists() && !file.exists());
        let dest: String = conn
            .query_row("SELECT dest FROM downloads WHERE id=?1", [id], |r| r.get(0))
            .unwrap();
        assert_eq!(dest, dir.join("New.zip").display().to_string());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_servers_file_name_is_read_from_its_header() {
        assert_eq!(
            disposition_name("attachment; filename=\"Paper Lanterns (Comic Example 2026-07).zip\"")
                .as_deref(),
            Some("Paper Lanterns (Comic Example 2026-07)")
        );
        assert_eq!(
            disposition_name(
                "attachment; filename=\"x.zip\"; filename*=UTF-8''Harbor%E2%80%99s%20End.zip"
            )
            .as_deref(),
            Some("Harbor\u{2019}s End")
        );
        assert_eq!(disposition_name("attachment").as_deref(), None);
        assert_eq!(
            disposition_name("inline; filename=\".zip\"").as_deref(),
            None
        );
    }

    #[test]
    fn only_the_sites_own_links_need_its_sign_in() {
        use crate::hentainexus::{is_download, own_host};
        assert!(is_download("https://hentainexus.com/zip/90030"));
        assert!(!is_download("https://hentainexus.com/view/90030"));
        assert!(!is_download(
            "https://downloads.hentainexus.com/zip/eNqb7XNW"
        ));
        assert!(own_host("https://downloads.hentainexus.com/zip/eNqb7XNW"));
        assert!(own_host("https://hentainexus.com/zip/1"));
        assert!(!own_host("https://hentainexus.com.example.org/zip/1"));
        assert!(!own_host("https://cdn.example.org/hentainexus.com/zip/1"));
    }
}

#[cfg(test)]
mod refused_tests {
    #[test]
    fn a_ban_notice_says_until_when_as_a_time_of_day() {
        let now = 1_700_000_000_000;
        let page = "Your IP address has been temporarily banned for excessive pageloads which indicates that you are using automated mirroring/harvesting software. The ban expires in 59 minutes and 48 seconds";
        let why = super::refused(page, now).unwrap();
        let until = &pandeh_core::log::stamp(now + (59 * 60 + 48) * 1000)[..16];
        assert!(
            why.contains(&format!("until {until}")) && why.contains("for 60 min"),
            "{why}"
        );
        assert!(super::is_refusal(&format!(
            "Download failed: {why} (2 pictures)"
        )));
        // Without a length: when it was refused.
        let why = super::refused("You have been temporarily banned", now).unwrap();
        assert!(why.contains(&pandeh_core::log::stamp(now)[..16]), "{why}");
        assert!(
            super::is_refusal(&why) && !super::is_refusal("the gallery page is gone (HTTP 404)")
        );
        assert!(super::refused("an ordinary page", now).is_none());
    }
}
