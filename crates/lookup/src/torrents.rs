//! Torrents sent from the browser (the companion's "Send to PandEH" beside a torrent
//! on E-Hentai, ExHentai or Koakuma), handed to the user's own torrent client, and linked to
//! their gallery page once the client has downloaded them into a library folder.
//!
//! PandEH never downloads a torrent itself, and keeps no tracker address or torrent
//! link: a personalized torrent's carry the user's tracker key. It keeps what the torrent
//! says it holds (info hash, name, files and sizes) and where it was sent from. The file
//! itself goes to the client one of two ways, or both:
//!
//! - a **watched folder**: written there, for a client that adds what appears in it;
//! - an **RSS feed** on the browser companion's port (127.0.0.1 only, with the companion's
//!   key in its address): a client subscribed to it fetches each torrent from PandEH.
//!   For that the file is kept in PandEH's data folder until its download is linked
//!   (or 30 days have passed).
//!
//! A download is linked when a scan finds it complete: a gallery here whose folder (or
//! archive) is the torrent's, with every file at its full size and every piece matching
//! the torrent's SHA-1 for it. Sizes alone are not enough: a client may make each file its
//! full size at the start and fill it in as pieces come. One still being written is left
//! until it is done (a client that adds an extension such as .!qB to unfinished files
//! keeps them from matching at all until then).

use crate::companion::{self, Sent};
use anyhow::{bail, Result};
use pandeh_core::log as L;
use pandeh_core::rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The watched folder ('' none).
pub const WATCH_SETTING: &str = "torrent_watch_dir";
/// The RSS feed: "1" on.
pub const FEED_SETTING: &str = "torrent_feed";
/// Torrents not downloaded after this long are no longer waited for (or offered on the feed).
pub const KEEP_DAYS: i64 = 30;

/// Where the feed's torrent files are kept until linked.
pub fn feed_dir() -> PathBuf {
    pandeh_core::paths::data_dir().join("torrents")
}

fn feed_file(dir: &Path, hash: &str) -> PathBuf {
    dir.join(format!("{hash}.torrent"))
}

/// A name safe to save on Windows: the torrent's, cut short, unusable characters replaced.
fn file_name(name: &str, hash: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let short: String = clean
        .trim()
        .trim_end_matches('.')
        .chars()
        .take(150)
        .collect();
    format!("{short} [{}].torrent", &hash[..8])
}

/// What became of a torrent sent from the browser.
#[derive(Debug, PartialEq)]
pub struct Received {
    pub name: String,
    pub files: usize,
    pub size: i64,
    /// Where it went: "the watched folder", "the RSS feed", or both.
    pub handed: Vec<&'static str>,
    /// Linked already (this torrent's download is here): the gallery's folder name.
    pub have: Option<String>,
}

/// Take a torrent sent from the browser: keep what it holds, hand the file to the client
/// (the watched folder in `watch`, the feed's folder in `feed`), and link its download if it
/// is here already. `gallery_url` is the gallery page it belongs to; `sent` the page's data
/// when the companion read it (Koakuma's gallery tabs), for its tags.
pub fn receive(
    conn: &Connection,
    bytes: &[u8],
    gallery_url: &str,
    sent: Option<&Sent>,
    outdated: bool,
    watch: Option<&Path>,
    feed: Option<&Path>,
    now_ms: i64,
) -> Result<Received> {
    if watch.is_none() && feed.is_none() {
        bail!("no way to hand torrents to a torrent client is chosen: Settings → Downloads → Torrents");
    }
    let info = pandeh_core::torrent::parse(bytes)?;
    let files: Vec<Value> = info
        .files
        .iter()
        .map(|f| json!([f.path, f.length]))
        .collect();
    let sent_json = sent.map(|s| s.to_json().to_string()).unwrap_or_default();
    let pads = Value::Array(info.pads.iter().map(|(at, n)| json!([at, n])).collect()).to_string();
    conn.execute(
        "INSERT INTO torrents(info_hash, name, files, single, size, gallery_url, sent, outdated, added_at, piece_length, pieces, pads)
              VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(info_hash) DO UPDATE SET gallery_url=?6, sent=CASE WHEN ?7<>'' THEN ?7 ELSE sent END, outdated=?8, added_at=?9,
              piece_length=?10, pieces=?11, pads=?12",
        params![info.hash, info.name, Value::Array(files).to_string(), info.single, info.size(), gallery_url, sent_json, outdated, now_ms, info.piece_length, info.pieces, pads],
    )?;
    let linked: Option<String> = conn
        .query_row("SELECT g.folder_name FROM torrents t JOIN galleries g ON g.id=t.gallery_id WHERE t.info_hash=?1", [&info.hash], |r| r.get(0))
        .optional()?;
    let mut handed = Vec::new();
    if linked.is_none() {
        if let Some(dir) = watch {
            std::fs::create_dir_all(dir).ok();
            std::fs::write(dir.join(file_name(&info.name, &info.hash)), bytes).map_err(|e| {
                anyhow::anyhow!(
                    "could not write to the watched folder ({}): {e}",
                    dir.display()
                )
            })?;
            handed.push("the watched folder");
        }
        if let Some(dir) = feed {
            std::fs::create_dir_all(dir)?;
            std::fs::write(feed_file(dir, &info.hash), bytes)?;
            conn.execute(
                "UPDATE torrents SET fetched_at=0 WHERE info_hash=?1",
                [&info.hash],
            )?;
            handed.push("the RSS feed");
        }
    }
    L::info(
        "browser",
        format!(
            "Torrent sent from the browser: {} ({} files) for {gallery_url}",
            info.name,
            info.files.len()
        ),
    );
    let mut have = linked;
    if have.is_none() && match_downloads(conn, feed, now_ms)? > 0 {
        have = conn
            .query_row("SELECT g.folder_name FROM torrents t JOIN galleries g ON g.id=t.gallery_id WHERE t.info_hash=?1", [&info.hash], |r| r.get(0))
            .optional()?;
    }
    Ok(Received {
        name: info.name.clone(),
        files: info.files.len(),
        size: info.size(),
        handed,
        have,
    })
}

/// A torrent waiting for its download.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    pub hash: String,
    pub name: String,
    pub gallery_url: String,
    pub size: i64,
    pub outdated: bool,
    pub added_at: i64,
    /// When the feed last gave it to the client (0 never, or not on the feed).
    pub fetched_at: i64,
}

/// Torrents handed over and not downloaded yet, newest first.
pub fn waiting(conn: &Connection, now_ms: i64) -> Result<Vec<Waiting>> {
    let mut st = conn.prepare(
        "SELECT info_hash, name, gallery_url, size, outdated, added_at, fetched_at FROM torrents
          WHERE gallery_id IS NULL AND added_at>=?1 ORDER BY added_at DESC",
    )?;
    let rows = st.query_map([now_ms - KEEP_DAYS * 86_400_000], |r| {
        Ok(Waiting {
            hash: r.get(0)?,
            name: r.get(1)?,
            gallery_url: r.get(2)?,
            size: r.get(3)?,
            outdated: r.get(4)?,
            added_at: r.get(5)?,
            fetched_at: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

/// Stop waiting for a torrent's download (every one, with None): off the feed too. Returns how many.
pub fn forget(conn: &Connection, hash: Option<&str>, feed: &Path) -> Result<usize> {
    let hashes: Vec<String> = waiting(conn, 0)?
        .into_iter()
        .map(|w| w.hash)
        .filter(|h| hash.is_none_or(|x| x == h))
        .collect();
    for h in &hashes {
        let _ = std::fs::remove_file(feed_file(feed, h));
        conn.execute(
            "DELETE FROM torrents WHERE info_hash=?1 AND gallery_id IS NULL",
            [h],
        )?;
    }
    Ok(hashes.len())
}

/// The RSS feed: each torrent waiting, its file fetched from `base` (the companion's
/// address, with its key).
pub fn feed(conn: &Connection, dir: &Path, base: &str, key: &str, now_ms: i64) -> Result<String> {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let mut items = String::new();
    for w in waiting(conn, now_ms)? {
        if !feed_file(dir, &w.hash).exists() {
            continue;
        }
        let link = format!("{base}/torrents/{}.torrent?key={key}", w.hash);
        items.push_str(&format!(
            "<item><title>{}</title><guid isPermaLink=\"false\">{}</guid><pubDate>{}</pubDate><link>{}</link><enclosure url=\"{}\" length=\"{}\" type=\"application/x-bittorrent\"/></item>\n",
            esc(&w.name),
            w.hash,
            rfc2822(w.added_at),
            esc(&link),
            esc(&link),
            std::fs::metadata(feed_file(dir, &w.hash)).map(|m| m.len()).unwrap_or(0)
        ));
    }
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\"><channel><title>PandEH torrents</title><link>{}</link><description>Torrents sent to PandEH from the browser</description>\n{items}</channel></rss>\n",
        esc(base)
    ))
}

/// A torrent's file for the feed, if it is waiting: noted as fetched.
pub fn feed_torrent(conn: &Connection, dir: &Path, hash: &str, now_ms: i64) -> Option<Vec<u8>> {
    if hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = std::fs::read(feed_file(dir, hash)).ok()?;
    let _ = conn.execute(
        "UPDATE torrents SET fetched_at=?2 WHERE info_hash=?1",
        params![hash, now_ms],
    );
    Some(bytes)
}

/// `ms` (UTC) as RSS wants dates: "Tue, 15 Dec 2026 09:50:00 GMT".
fn rfc2822(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 to a date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let mon = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(m - 1) as usize];
    format!(
        "{wd}, {d:02} {mon} {y} {:02}:{:02}:{:02} GMT",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The folder (or file) a torrent's download is in, for a gallery found at `rel` (its path
/// in its library folder): the gallery itself, or the folder of the torrent's name above it.
fn torrent_root(root: &Path, rel: &str, name: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    let at = parts.iter().rposition(|p| *p == name)?;
    Some(pandeh_core::scan::abs_path(root, &parts[..=at].join("/")))
}

/// Every file of the torrent is at `top`, at its full size (single file: `top` is it).
fn complete(top: &Path, single: bool, files: &[(String, i64)]) -> bool {
    files.iter().all(|(path, length)| {
        let p = if single {
            top.to_path_buf()
        } else {
            pandeh_core::scan::abs_path(top, path)
        };
        std::fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() as i64 == *length)
    })
}

/// Torrents kept before their pieces were: how long a download's files must have been left
/// alone before it counts as done by its sizes alone.
const SETTLED_MS: i64 = 10 * 60_000;

/// No file of the download changed in the last SETTLED_MS.
fn settled(top: &Path, single: bool, files: &[(String, i64)], now_ms: i64) -> bool {
    files.iter().all(|(path, _)| {
        let p = if single {
            top.to_path_buf()
        } else {
            pandeh_core::scan::abs_path(top, path)
        };
        let changed = std::fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(i64::MAX, |d| d.as_millis() as i64);
        now_ms.saturating_sub(changed) >= SETTLED_MS
    })
}

/// After a scan: link each waiting torrent's download that is here and complete, to the
/// gallery page it was sent from, and take it off the feed (`feed`, its folder). Torrents
/// waited for longer than KEEP_DAYS are dropped. Returns how many were linked.
pub fn match_downloads(conn: &Connection, feed: Option<&Path>, now_ms: i64) -> Result<usize> {
    let old: Vec<String> = {
        let mut st = conn
            .prepare("SELECT info_hash FROM torrents WHERE gallery_id IS NULL AND added_at<?1")?;
        let rows = st.query_map([now_ms - KEEP_DAYS * 86_400_000], |r| r.get(0))?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    for h in old {
        if let Some(dir) = feed {
            let _ = std::fs::remove_file(feed_file(dir, &h));
        }
        conn.execute("DELETE FROM torrents WHERE info_hash=?1", [&h])?;
    }
    type Row = (
        String,
        String,
        String,
        bool,
        String,
        String,
        i64,
        Vec<u8>,
        String,
    );
    let pending: Vec<Row> = {
        let mut st = conn.prepare("SELECT info_hash, name, files, single, gallery_url, sent, piece_length, pieces, pads FROM torrents WHERE gallery_id IS NULL")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
            ))
        })?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let lookup_on = pandeh_core::db::get_setting(conn, "lookup_enabled").as_deref() == Some("1");
    let mut n = 0;
    for (hash, name, files, single, gallery_url, sent, piece_length, pieces, pads) in pending {
        let files: Vec<(String, i64)> = serde_json::from_str::<Value>(&files)
            .ok()
            .and_then(|v| {
                v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|f| Some((f[0].as_str()?.to_string(), f[1].as_i64()?)))
                        .collect()
                })
            })
            .unwrap_or_default();
        let pads: Vec<(usize, i64)> = serde_json::from_str::<Value>(&pads)
            .ok()
            .and_then(|v| {
                v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|p| Some((p[0].as_u64()? as usize, p[1].as_i64()?)))
                        .collect()
                })
            })
            .unwrap_or_default();
        // Galleries whose path has the torrent's name as one of its parts.
        let like = format!(
            "%{}%",
            name.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let found: Vec<(i64, String, String)> = {
            let mut st = conn.prepare(&format!("SELECT g.id, {}, g.path FROM galleries g JOIN roots r ON r.id=g.root_id WHERE g.missing=0 AND g.path LIKE ?1 ESCAPE '\\'", pandeh_core::db::ROOT_PATH))?;
            let rows = st.query_map([like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<pandeh_core::rusqlite::Result<_>>()?
        };
        let mut here: Vec<i64> = Vec::new();
        for (id, root, rel) in found {
            let Some(top) = torrent_root(Path::new(&root), &rel, &name) else {
                continue;
            };
            if !complete(&top, single, &files) {
                continue;
            }
            let done = if pieces.is_empty() {
                settled(&top, single, &files, now_ms)
            } else {
                pandeh_core::torrent::verify(&top, single, &files, piece_length, &pieces, &pads)
                    .unwrap_or(false)
            };
            if done {
                here.push(id);
            } else {
                L::info(
                    "browser",
                    format!("The torrent download {name} is here, not complete yet"),
                );
            }
        }
        // One gallery from it (a torrent holding several is left alone).
        let [gid] = here.as_slice() else { continue };
        let sent = serde_json::from_str::<Value>(&sent)
            .ok()
            .as_ref()
            .and_then(Sent::from_json)
            .filter(|s| s.pages > 0);
        match &sent {
            Some(s) => companion::link(conn, *gid, s)?,
            None => {
                crate::link_by_hand(conn, *gid, &gallery_url, lookup_on, now_ms)?;
            }
        }
        conn.execute(
            "UPDATE torrents SET gallery_id=?2, linked_at=?3 WHERE info_hash=?1",
            params![hash, gid, now_ms],
        )?;
        if let Some(dir) = feed {
            let _ = std::fs::remove_file(feed_file(dir, &hash));
        }
        L::info(
            "browser",
            format!("Linked the torrent download {name} to {gallery_url}"),
        );
        n += 1;
    }
    Ok(n)
}

/// Decode standard base64 (the companion sends the torrent's bytes so).
pub fn base64(text: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' => continue,
            _ => bail!("not base64"),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_base64() {
        assert_eq!(rfc2822(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(rfc2822(1_800_000_000_000), "Fri, 15 Jan 2027 08:00:00 GMT");
        assert_eq!(base64("aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
        assert!(base64("not*base64").is_err());
        assert_eq!(
            file_name("A: \"quoted\" / name.", "0123456789abcdef"),
            "A_ _quoted_ _ name [01234567].torrent"
        );
    }
}
