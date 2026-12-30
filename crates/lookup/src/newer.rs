//! Newer versions downloaded without a click each (Settings → Downloads, off by default):
//! galleries here that the site has a newer version of, one after another, as archives
//! (which cost GP) or image by image, one way for all or whichever suits each.
//!
//! What keeps it from spending more than it was allowed:
//! - The price is read off the site's own page first. A price that can't be read, is in
//!   Credits, or doesn't fit the gallery's size is never agreed to.
//! - It is written down before it is asked for, and stays written down when no answer comes.
//! - The site can be set to skip its price page, and then opening it is already buying. So
//!   until the price page has been seen in the last week, only a gallery whose highest
//!   possible price is within the limits is opened.
//! - A paid archive that fails to download stops it, as does anything unexpected.

use crate::companion::{self, Known, Sent};
use crate::download::{self, Fetch, Stop};
use crate::ehentai::{self, Price};
use crate::{recognise, Candidate, Failure, Metadata, Transport};
use anyhow::{Context, Result};
use pandeh_core::chain::{self, Waiting};
use pandeh_core::db::{get_setting, set_setting};
use pandeh_core::internal;
use pandeh_core::log as L;
use pandeh_core::rusqlite::{params, Connection, OptionalExtension};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

/// The setting that turns it on ("1"): read again right before anything is bought.
pub const ON: &str = "newer_download";
/// Why it stopped until the user says to carry on.
const STOPPED: &str = "newer_stopped";
/// What was spent: [[when (ms), gallery number, GP]].
const SPENT: &str = "newer_gp";
/// When the site was last seen to show its price before charging (ms), and for how long
/// that is taken to hold.
const PRICE_SEEN: &str = "newer_price_seen";
const PRICE_SEEN_MS: i64 = 7 * DAY_MS;
/// "newer_auto:<gallery number>": what became of it, so it is not tried over and over.
const TRIED: &str = "newer_auto:";
/// "newer_pages:<gallery number>": whether few or many of its pages are new here, so that the
/// copy isn't read again: "few|many <the copy's id> <1: as original files>".
const COMPARED: &str = "newer_pages:";

pub const DAY_MS: i64 = 86_400_000;
/// An image download the site's image limit stopped is carried on after this long.
const LIMIT_REST_MS: i64 = DAY_MS / 2;
/// Only free ones: after this many in a row that weren't, the free amount is taken to be
/// used up, and it rests. One that wasn't free is looked at again a day later.
const NOT_FREE_IN_A_ROW: usize = 3;
const NOT_FREE_REST_MS: i64 = DAY_MS / 4;
/// The free archives donators get are counted over the last seven days (EHWiki, Archives),
/// and cover galleries posted in the last year.
const WEEK_MS: i64 = 7 * DAY_MS;
const YEAR_MS: i64 = 365 * DAY_MS;
/// The smaller of the two things the site can mean by it.
pub const GB: i64 = 1_000_000_000;
/// Archives of the last week that may have left the downloads list:
/// [[when (ms), gallery number, bytes]].
const ARCHIVES: &str = "newer_archives";
/// EHWiki (Archives, 2026): 20 GP per MiB, three times that for an old gallery nobody
/// downloaded lately.
const MOST_GP_PER_MIB: f64 = 60.0;
/// The lowest there is is 15 (donators). A price far under it was misread.
const LEAST_GP_PER_MIB: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Way {
    /// The original archive, for GP.
    #[default]
    Archive,
    /// Only the pages the copy here doesn't have, against the image limit.
    Images,
    /// Images where only a few pages are new (download::few_new), else Archive.
    Each,
}

/// How each gallery's newer version is to be got: as the user set for that gallery, else as
/// the rules say.
struct Ways {
    rules: Way,
    archive: HashSet<i64>,
    images: HashSet<i64>,
    /// By the newest version's number: the copy compared, and what suits it. Way::Each only.
    compared: HashMap<i64, (i64, Way)>,
}

impl Ways {
    fn read(conn: &Connection, rules: &Rules) -> Result<Ways> {
        let mut compared = HashMap::new();
        if rules.way == Way::Each {
            let now = originals(conn);
            let mut st =
                conn.prepare("SELECT key, value FROM settings WHERE key LIKE 'newer_pages:%'")?;
            let rows =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (k, v) = row?;
                let mut p = v.split(' ');
                let (how, copy, orig) = (p.next(), p.next(), p.next());
                let (Ok(gid), Some(Ok(copy))) =
                    (k[COMPARED.len()..].parse(), copy.map(str::parse::<i64>))
                else {
                    continue;
                };
                if orig != Some(if now { "1" } else { "0" }) {
                    continue;
                }
                let way = if how == Some("few") {
                    Way::Images
                } else {
                    Way::Archive
                };
                compared.insert(gid, (copy, way));
            }
        }
        Ok(Ways {
            rules: rules.way,
            archive: internal::marked(conn, internal::UPDATE_BY_ARCHIVE)?,
            images: internal::marked(conn, internal::UPDATE_BY_IMAGES)?,
            compared,
        })
    }

    /// Way::Each when the two versions have to be compared first.
    fn of(&self, w: &Waiting) -> Way {
        if self.archive.contains(&w.gallery_id) {
            return Way::Archive;
        }
        if self.images.contains(&w.gallery_id) {
            return Way::Images;
        }
        match (self.rules, self.compared.get(&w.newest)) {
            (Way::Each, Some((copy, way))) if *copy == w.gallery_id => *way,
            (way, _) => way,
        }
    }
}

/// Image by image, original files are fetched (Settings → Downloads).
fn originals(conn: &Connection) -> bool {
    get_setting(conn, "download_image_originals").is_some_and(|v| v == "1")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    pub way: Way,
    /// Archives only while they cost nothing (the free amount donators get, say).
    pub free_only: bool,
    /// With `free_only`, how many GB in any seven days are free. 0: not known, and only the
    /// site's price tells.
    pub free_gb: i64,
    /// The most GP one gallery may cost.
    pub gallery_gp: i64,
    /// The most GP in any 24 hours.
    pub day_gp: i64,
    /// The most bytes of archives in any 24 hours, of those this gets.
    pub day_bytes: i64,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            way: Way::Archive,
            free_only: false,
            free_gb: 0,
            gallery_gp: 2_000,
            day_gp: 10_000,
            day_bytes: 2 * GB,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// One is in Downloads now.
    Queued(String),
    /// One was passed over; the next can be looked at soon.
    Skipped(String),
    /// Nothing to do until this time (ms).
    Wait(i64, String),
    /// Nothing until the user says to carry on.
    Stopped(String),
    /// Every newer version known of is here or was tried.
    Idle,
}

/// GP spent in the last 24 hours. An error, never zero, when the record can't be read.
pub fn spent(conn: &Connection, now_ms: i64) -> Result<i64> {
    Ok(ledger(conn, now_ms)?.iter().map(|e| e.2).sum())
}

fn ledger(conn: &Connection, now_ms: i64) -> Result<Vec<(i64, i64, i64)>> {
    let Some(v) = get_setting(conn, SPENT) else {
        return Ok(Vec::new());
    };
    let all: Vec<(i64, i64, i64)> =
        serde_json::from_str(&v).context("the record of GP spent can't be read")?;
    Ok(all.into_iter().filter(|e| e.0 > now_ms - DAY_MS).collect())
}

fn write_ledger(conn: &Connection, entries: &[(i64, i64, i64)]) -> Result<()> {
    set_setting(conn, SPENT, &serde_json::to_string(entries)?)
}

pub fn stopped(conn: &Connection) -> Option<String> {
    get_setting(conn, STOPPED).filter(|s| !s.is_empty())
}

/// The user says to carry on.
pub fn carry_on(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM settings WHERE key=?1", [STOPPED])?;
    Ok(())
}

fn stop(conn: &Connection, why: String) -> Result<Step> {
    L::warn("download", format!("Newer versions: stopped. {why}"));
    set_setting(conn, STOPPED, &why)?;
    Ok(Step::Stopped(why))
}

/// What became of one that was tried.
#[derive(Clone, Debug, PartialEq)]
struct Tried {
    /// "queued" (in Downloads), "dear" (`gp` was over the limit for one), "paid" (it wasn't
    /// free, when only free ones are wanted), "asked" (paid for,
    /// maybe, and nothing came), "big" (`bytes` was over the limit for a day) or "gone".
    how: String,
    at: i64,
    gp: i64,
    /// The archive's size, for those asked for.
    bytes: i64,
}

fn mark(conn: &Connection, gid: i64, how: &str, at: i64, gp: i64) -> Result<()> {
    mark_sized(conn, gid, how, at, gp, 0)
}

fn mark_sized(conn: &Connection, gid: i64, how: &str, at: i64, gp: i64, bytes: i64) -> Result<()> {
    let v = format!("{how} {at} {gp} {bytes}");
    set_setting(conn, &format!("{TRIED}{gid}"), &v)
}

/// Whether the download from this gallery page was queued here, rather than by the user.
pub fn by_itself(conn: &Connection, gallery_url: &str) -> bool {
    // Koakuma's pages have a number there too, of its own.
    let Some((_, rest)) = gallery_url.split_once("hentai.org/g/") else {
        return false;
    };
    let gid = rest.split('/').next().unwrap_or("");
    get_setting(conn, &format!("{TRIED}{gid}")).is_some_and(|v| v.starts_with("queued "))
}

fn tried(conn: &Connection) -> Result<HashMap<i64, Tried>> {
    let mut st = conn.prepare("SELECT key, value FROM settings WHERE key LIKE 'newer_auto:%'")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = HashMap::new();
    for row in rows {
        let (k, v) = row?;
        let Ok(gid) = k[TRIED.len()..].parse() else {
            continue;
        };
        let mut p = v.split(' ');
        out.insert(
            gid,
            Tried {
                how: p.next().unwrap_or("").to_string(),
                at: p.next().and_then(|n| n.parse().ok()).unwrap_or(0),
                gp: p.next().and_then(|n| n.parse().ok()).unwrap_or(0),
                bytes: p.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            },
        );
    }
    Ok(out)
}

/// The newer versions still to get under these rules, newest upload first (the oldest cost
/// three times as much).
pub fn waiting(conn: &Connection, rules: &Rules, now_ms: i64) -> Result<Vec<Waiting>> {
    let tried = tried(conn)?;
    let listed: std::collections::HashSet<i64> = {
        let mut st = conn.prepare("SELECT gallery_url FROM downloads")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.filter_map(|u| chain::gallery_ids(&u.ok()?).map(|g| g.0))
            .collect()
    };
    let ways = Ways::read(conn, rules)?;
    let mut out = chain::waiting(conn)?;
    out.retain(|w| {
        // What stood in the way of its archive is none to the other way.
        let free = ways.of(w) != Way::Archive;
        !listed.contains(&w.newest)
            && match tried.get(&w.newest) {
                None => true,
                Some(t) if t.how == "paid" => free || !rules.free_only || now_ms - t.at >= DAY_MS,
                Some(t) if t.how == "big" => free || t.bytes <= rules.day_bytes,
                Some(t) => t.how == "dear" && (free || rules.free_only || t.gp <= rules.gallery_gp),
            }
    });
    Ok(out)
}

/// How many are over a limit: they cost more than one gallery may, or are larger than a day's
/// archives together.
pub fn over_limit(conn: &Connection, rules: &Rules) -> Result<usize> {
    let ways = Ways::read(conn, rules)?;
    let tried = tried(conn)?;
    let over = |t: &Tried| match t.how.as_str() {
        "dear" => !rules.free_only && t.gp > rules.gallery_gp,
        "big" => t.bytes > rules.day_bytes,
        _ => false,
    };
    Ok(chain::waiting(conn)?
        .iter()
        .filter(|w| ways.of(w) == Way::Archive && tried.get(&w.newest).is_some_and(over))
        .count())
}

/// E-Hentai's archives asked for in the last seven days, oldest first: (when, bytes).
/// Everything in Downloads counts, whoever started it and whatever became of it, as the
/// site counts them when they are asked for. One gallery is counted once: the site gives
/// the same archive again for a week.
fn archives(conn: &Connection, now_ms: i64) -> Result<Vec<(i64, i64)>> {
    let mut all: Vec<_> = archives_by_gallery(conn, now_ms)?.into_values().collect();
    all.sort_unstable();
    Ok(all)
}

fn archives_by_gallery(conn: &Connection, now_ms: i64) -> Result<HashMap<i64, (i64, i64)>> {
    let mut found: Vec<(i64, i64, i64)> = match get_setting(conn, ARCHIVES) {
        Some(v) => serde_json::from_str(&v).context("the count of archives can't be read")?,
        None => Vec::new(),
    };
    let mut st = conn.prepare(
        "SELECT url, added_at, MAX(bytes_total, bytes_done), data FROM downloads
          WHERE added_at > ?1 AND mode <> ?2 AND url LIKE '%.hath.network%/archive/%'",
    )?;
    let rows = st.query_map(params![now_ms - WEEK_MS, download::BY_IMAGES], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (url, at, bytes, data) = row?;
        let Some(gid) = url
            .split_once("/archive/")
            .and_then(|(_, r)| r.split('/').next()?.parse().ok())
        else {
            continue;
        };
        // Not started yet: what the gallery's page said.
        let bytes = if bytes > 0 {
            bytes
        } else {
            serde_json::from_str::<serde_json::Value>(&data)
                .ok()
                .and_then(|v| v["size"].as_i64())
                .unwrap_or(0)
        };
        found.push((at, gid, bytes));
    }
    let mut out: HashMap<i64, (i64, i64)> = HashMap::new();
    for (at, gid, bytes) in found {
        if at > now_ms - WEEK_MS {
            let e = out.entry(gid).or_insert((at, bytes));
            *e = (e.0.max(at), e.1.max(bytes));
        }
    }
    Ok(out)
}

/// Bytes of E-Hentai's archives asked for in the last seven days.
pub fn archives_week(conn: &Connection, now_ms: i64) -> Result<i64> {
    Ok(archives(conn, now_ms)?.iter().map(|a| a.1).sum())
}

/// Before downloads leave the list: the last week's archives still count.
pub(crate) fn keep_count(conn: &Connection, now_ms: i64) -> Result<()> {
    let all: Vec<(i64, i64, i64)> = archives_by_gallery(conn, now_ms)?
        .into_iter()
        .map(|(gid, (at, bytes))| (at, gid, bytes))
        .collect();
    set_setting(conn, ARCHIVES, &serde_json::to_string(&all)?)
}

/// When `need` more bytes fit in `limit` again, as archives get older than `span`.
fn room_again(archives: &[(i64, i64)], span: i64, limit: i64, need: i64, now_ms: i64) -> i64 {
    let mut sum: i64 = archives.iter().map(|a| a.1).sum();
    for (at, bytes) in archives {
        sum -= bytes;
        if sum + need <= limit {
            return at + span;
        }
    }
    now_ms + DAY_MS
}

/// Whether the site is known to show a price before it charges.
pub fn price_shown(conn: &Connection, now_ms: i64) -> bool {
    get_setting(conn, PRICE_SEEN)
        .and_then(|t| t.parse::<i64>().ok())
        .is_some_and(|t| (0..PRICE_SEEN_MS).contains(&(now_ms - t)))
}

/// The user says Archiver Settings are on Manual Select.
pub fn price_is_shown(conn: &Connection, now_ms: i64) -> Result<()> {
    set_setting(conn, PRICE_SEEN, &now_ms.to_string())
}

/// The highest price an archive of this size can have.
fn worst_price(bytes: i64) -> i64 {
    (bytes.max(1) as f64 / 1_048_576.0 * MOST_GP_PER_MIB).ceil() as i64 + 1
}

/// What the downloads this started are doing, when that says not to start another. `images`
/// becomes until when no other is started image by image: the image limit was reached.
fn busy(
    conn: &Connection,
    now_ms: i64,
    images: &mut Option<(i64, String)>,
) -> Result<Option<Step>> {
    for (gid, t) in tried(conn)? {
        if t.how != "queued" {
            continue;
        }
        let row: Option<(i64, String, String, String, String)> = conn
            .query_row(
                "SELECT id, state, error, mode, name FROM downloads
                  WHERE gallery_url LIKE ?1 AND state<>'done' ORDER BY id DESC LIMIT 1",
                [format!("%/g/{gid}/%")],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((id, state, error, mode, name)) = row else {
            continue;
        };
        let wait = |why: String| Ok(Some(Step::Wait(now_ms + 30_000, why)));
        match state.as_str() {
            "failed" if download::is_refusal(&error) => {
                return wait(format!("{error}. Retry or remove {name} in Downloads"));
            }
            "failed" if mode == download::BY_IMAGES => {
                if !download::is_image_limit(&error) {
                    continue;
                }
                if now_ms - t.at < LIMIT_REST_MS {
                    *images = Some((
                        t.at + LIMIT_REST_MS,
                        "Resting: the image limit was reached".into(),
                    ));
                    continue;
                }
                mark(conn, gid, "queued", now_ms, 0)?;
                conn.execute(
                    "UPDATE downloads SET state='queued', error='' WHERE id=?1 AND state='failed'",
                    [id],
                )?;
                return Ok(Some(Step::Queued(format!("Carrying on with {name}"))));
            }
            // Paid for: no more is spent until it is looked at.
            "failed" => {
                return wait(format!(
                    "An archive that was paid for didn't download: retry or remove {name} in Downloads"
                ));
            }
            // At the share of the image limit set in Downloads: that goes on by itself.
            "paused" if download::is_rest(&error) => {
                let until = download::rest_until(conn).unwrap_or(now_ms);
                *images = Some((
                    until.max(now_ms + 30_000),
                    "Resting: the share of the image limit set in Downloads is used".into(),
                ));
            }
            "paused" => return wait(format!("{name} is paused in Downloads")),
            _ => return wait(format!("Downloading {name}")),
        }
    }
    Ok(None)
}

/// Do the next thing: queue one newer version, or say why not. `site` reads the site's
/// pages with `session`; `pause` waits between two of its requests.
pub fn step(
    conn: &Connection,
    api: &dyn Transport,
    site: &dyn Fetch,
    session: Option<&str>,
    rules: &Rules,
    now_ms: i64,
    pause: &dyn Fn(),
) -> Result<Step> {
    if let Some(why) = stopped(conn) {
        return Ok(Step::Stopped(why));
    }
    let mut images = None;
    if let Some(s) = busy(conn, now_ms, &mut images)? {
        return Ok(s);
    }
    // A ban the lookup ran into holds here too: it is this connection's.
    let banned: i64 = conn
        .query_row(
            "SELECT banned_until FROM lookup_sites WHERE site=?1",
            [ehentai::SITE],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    if banned > now_ms {
        return Ok(Step::Wait(
            banned,
            "Waiting for the site's ban to end".into(),
        ));
    }
    let ways = Ways::read(conn, rules)?;
    let mut groups: Vec<(Way, Vec<Waiting>)> = Vec::new();
    for w in waiting(conn, rules, now_ms)? {
        let way = ways.of(&w);
        // In the order of their newest upload, as the galleries are.
        match groups.iter_mut().find(|g| g.0 == way) {
            Some(g) => g.1.push(w),
            None => groups.push((way, vec![w])),
        }
    }
    let ask = Ask {
        conn,
        api,
        site,
        session,
        rules,
        now_ms,
        pause,
        down: Cell::new(false),
    };
    // One way at its limit doesn't hold up the others: the first to go on says when.
    let mut later: Option<(i64, String)> = images.clone();
    let mut asked = false;
    for (way, list) in groups {
        if way == Way::Images && images.is_some() {
            continue;
        }
        if std::mem::replace(&mut asked, true) {
            pause();
        }
        let step = match way {
            Way::Each => ask.compare(&list[0])?,
            _ => ask.get(way == Way::Archive, list)?,
        };
        match step {
            Step::Wait(until, why) if !ask.down.get() => {
                if later.as_ref().is_none_or(|l| until < l.0) {
                    later = Some((until, why));
                }
            }
            Step::Idle => {}
            s => return Ok(s),
        }
    }
    Ok(later.map_or(Step::Idle, |(until, why)| Step::Wait(until, why)))
}

/// What a step goes by.
struct Ask<'a> {
    conn: &'a Connection,
    api: &'a dyn Transport,
    site: &'a dyn Fetch,
    session: Option<&'a str>,
    rules: &'a Rules,
    now_ms: i64,
    pause: &'a dyn Fn(),
    /// The site (or the library) can't be reached: nothing else is asked for now.
    down: Cell<bool>,
}

impl Ask<'_> {
    /// Find out whether few or many of its pages are new, once.
    fn compare(&self, w: &Waiting) -> Result<Step> {
        let (conn, now_ms) = (self.conn, self.now_ms);
        let has = |name: &str| self.session.is_some_and(|s| s.contains(name));
        if w.url.contains("//exhentai.org/") && !has("igneous") {
            return Ok(Step::Wait(
                now_ms + DAY_MS / 24,
                "ExHentai needs its sign-in (Settings → Lookup)".into(),
            ));
        }
        let name: String = conn.query_row(
            "SELECT display_title FROM galleries WHERE id=?1",
            [w.gallery_id],
            |r| r.get(0),
        )?;
        let cookie = match self.session {
            Some(s) => format!("{s}; nw=1"),
            None => "nw=1".into(),
        };
        let gone = Cell::new(false);
        let get = |u: &str| -> std::result::Result<String, Stop> {
            let (status, page) = self
                .site
                .page(u, Some(&cookie))
                .map_err(|e| Stop::Retry(format!("{e:#}")))?;
            if let Some(why) = download::refused(&page, now_ms) {
                return Err(Stop::Fail(why));
            }
            gone.set(status == 404 || status == 410);
            match status {
                200 => Ok(page),
                404 | 410 => Err(Stop::Fail(download::PAGE_GONE.into())),
                s => Err(Stop::Retry(format!("the site answered HTTP {s}"))),
            }
        };
        let list = |u: &str| {
            (self.pause)();
            download::page_list_either(u, has("igneous"), &get, &|| {
                (self.pause)();
                Ok(())
            })
            .map(|(_, l)| l)
        };
        let originals = originals(conn);
        let on = || get_setting(conn, ON).is_some_and(|v| v == "1");
        match download::few_new(conn, w.gallery_id, &w.url, originals, &list, &on) {
            Ok(few) => {
                let how = if few { "few" } else { "many" };
                let v = format!("{how} {} {}", w.gallery_id, originals as u8);
                set_setting(conn, &format!("{COMPARED}{}", w.newest), &v)?;
                Ok(Step::Skipped(if few {
                    format!("{name}: only a few pages are new, so image by image")
                } else {
                    format!("{name}: many pages are new, so its archive")
                }))
            }
            Err(Stop::Paused) => Ok(Step::Idle),
            Err(Stop::Retry(why)) => {
                self.down.set(true);
                Ok(Step::Wait(
                    now_ms + 600_000,
                    format!("Could not compare {name} with its newest version: {why}"),
                ))
            }
            Err(Stop::Fail(why)) if download::is_refusal(&why) => stop(conn, why),
            Err(Stop::Fail(_)) if gone.get() => {
                mark(conn, w.newest, "gone", now_ms, 0)?;
                Ok(Step::Skipped(format!("{name} is no longer on the site")))
            }
            Err(Stop::Fail(why) | Stop::Follow(why) | Stop::Rest(why)) => {
                mark(conn, w.newest, "gone", now_ms, 0)?;
                stop(conn, format!("{name}: {why}"))
            }
        }
    }

    /// Queue the next one of `list`, all to be got the same way.
    fn get(&self, archive: bool, mut list: Vec<Waiting>) -> Result<Step> {
        let Ask {
            conn,
            api,
            site,
            session,
            rules,
            now_ms,
            pause,
            ..
        } = *self;
        // What this asked for in the last 24 hours: (when, bytes). Image by image, the image limit
        // is what is held to.
        let mut day: Vec<(i64, i64)> = tried(conn)?
            .values()
            .filter(|t| (t.how == "queued" || t.how == "asked") && t.at > now_ms - DAY_MS)
            .map(|t| (t.at, t.bytes))
            .collect();
        day.sort_unstable();
        let day_left = rules.day_bytes - day.iter().map(|d| d.1).sum::<i64>();
        if archive && day_left <= 0 {
            return Ok(Step::Wait(
                room_again(&day, DAY_MS, rules.day_bytes, 1, now_ms),
                format!("The {} GB for a day are reached", in_gb(rules.day_bytes)),
            ));
        }
        let spent_now = ledger(conn, now_ms)?;
        let room = rules.day_gp - spent_now.iter().map(|e| e.2).sum::<i64>();
        let day_full = || {
            Step::Wait(
                spent_now
                    .iter()
                    .filter(|e| e.2 > 0)
                    .map(|e| e.0)
                    .min()
                    .unwrap_or(now_ms)
                    + DAY_MS,
                "The GP limit for a day is reached".into(),
            )
        };
        if archive && !rules.free_only && room <= 0 && spent_now.iter().any(|e| e.2 > 0) {
            return Ok(day_full());
        }
        if archive && rules.free_only {
            let tried = tried(conn)?;
            let last = tried.values().filter(|t| t.how == "queued").map(|t| t.at);
            let since = last.max().unwrap_or(0).max(now_ms - NOT_FREE_REST_MS);
            let mut paid: Vec<i64> = tried
                .values()
                .filter(|t| t.how == "paid" && t.at > since)
                .map(|t| t.at)
                .collect();
            paid.sort_unstable();
            if paid.len() >= NOT_FREE_IN_A_ROW {
                return Ok(Step::Wait(
                    paid[paid.len() - NOT_FREE_IN_A_ROW] + NOT_FREE_REST_MS,
                    format!(
                        "The last {} weren't free: waiting for more of the free amount",
                        paid.len()
                    ),
                ));
            }
        }
        // The free amount, counted here: what is left of it, None when it isn't known.
        let free_limit = rules.free_gb.max(0) * GB;
        let got = if archive && rules.free_only && free_limit > 0 {
            Some(archives(conn, now_ms)?)
        } else {
            None
        };
        let left = got
            .as_ref()
            .map(|g| free_limit - g.iter().map(|a| a.1).sum::<i64>());
        if let (Some(g), Some(..=0)) = (&got, left) {
            return Ok(Step::Wait(
                room_again(g, WEEK_MS, free_limit, 1, now_ms),
                format!(
                    "The {} GB of free archives for a week are used",
                    rules.free_gb
                ),
            ));
        }
        let has = |name: &str| session.is_some_and(|s| s.contains(name));
        if archive && !has("ipb_member_id") {
            return Ok(Step::Wait(
                now_ms + DAY_MS / 24,
                "Archives need your E-Hentai sign-in (Settings → Lookup)".into(),
            ));
        }
        let sure = !archive || price_shown(conn, now_ms);
        // Nothing may be paid, so not even the smallest is opened to find out.
        if !sure && rules.free_only {
            return Ok(Step::Wait(
            now_ms + DAY_MS / 24,
            "Set Archiver Settings to Manual Select in your E-Hentai settings, then say so here"
                .into(),
        ));
        }
        if !sure {
            // The small ones first: one of them can't cost more than is allowed.
            list.sort_by_key(|w| w.size);
        }
        let cands: Vec<(Waiting, Candidate)> = list
            .into_iter()
            .filter_map(|w| recognise(&w.url).map(|(_, c)| (w, c)))
            .take(25)
            .collect();
        let Some((first, _)) = cands.first() else {
            return Ok(Step::Idle);
        };
        let Some((prov, _)) = recognise(&first.url) else {
            return Ok(Step::Idle);
        };
        // Err: what to do instead.
        let read = |items: &[Candidate]| -> Result<std::result::Result<Vec<Metadata>, Step>> {
            let (rest, why) = match prov.fetch(api, None, items) {
                Ok(m) => return Ok(Ok(m)),
                Err(Failure::Banned(why)) => return Ok(Err(stop(conn, why)?)),
                Err(Failure::Throttled(status, _)) => (1_800_000, format!("HTTP {status}")),
                Err(Failure::Unexpected(w) | Failure::Unreadable(w) | Failure::Other(w)) => {
                    (600_000, w)
                }
            };
            self.down.set(true);
            Ok(Err(Step::Wait(
                now_ms + rest,
                format!("The site's gallery data could not be read: {why}"),
            )))
        };
        let items: Vec<Candidate> = cands.iter().map(|c| c.1.clone()).collect();
        let metas = match read(&items)? {
            Ok(m) => m,
            Err(s) => return Ok(s),
        };
        let most = rules.gallery_gp.min(room);
        // Not looked at on the site: one posted too long ago to be free, or larger than what is
        // left for the day or of the free amount.
        let fits_in = left.map_or(day_left, |l| l.min(day_left));
        let recent = |m: &Metadata| left.is_none() || m.posted.is_none_or(|t| t > now_ms - YEAR_MS);
        if archive && !metas.is_empty() {
            // Larger than a whole day's: passed over until the limit is raised, so that they
            // don't stand in the way of the rest.
            let mut big = 0;
            for m in &metas {
                let size = m.size.unwrap_or(0);
                if let (true, Ok(gid)) = (size > rules.day_bytes, m.id.parse()) {
                    mark_sized(conn, gid, "big", now_ms, 0, size)?;
                    big += 1;
                }
            }
            if big > 0 {
                return Ok(Step::Skipped(format!(
                    "{big} larger than the {} GB for a day",
                    in_gb(rules.day_bytes)
                )));
            }
            let known: Vec<&Metadata> = metas.iter().filter(|m| recent(m)).collect();
            if !known.iter().any(|m| m.size.is_none_or(|b| b <= fits_in)) {
                let Some(need) = known.iter().filter_map(|m| m.size).min() else {
                    return Ok(Step::Wait(
                    now_ms + DAY_MS,
                    "Those left were posted over a year ago, which the free archives don't cover"
                        .into(),
                ));
                };
                let today = if need > day_left {
                    room_again(&day, DAY_MS, rules.day_bytes, need, now_ms)
                } else {
                    0
                };
                let week = match &got {
                    Some(g) if left.is_some_and(|l| need > l) => {
                        room_again(g, WEEK_MS, free_limit, need, now_ms)
                    }
                    _ => 0,
                };
                return Ok(Step::Wait(
                    today.max(week),
                    if week > today {
                        format!("The next one is larger than what is left of the {} GB of free archives for a week", rules.free_gb)
                    } else {
                        format!(
                            "The next one is larger than what is left of the {} GB for a day",
                            in_gb(rules.day_bytes)
                        )
                    },
                ));
            }
        }
        let picked = cands.into_iter().find_map(|(w, c)| {
            let m = metas.iter().find(|m| m.id == c.id).cloned();
            let fits = sure
                || m.as_ref()
                    .is_none_or(|m| m.size.is_some_and(|b| worst_price(b) <= most));
            let room = !archive
                || m.as_ref()
                    .is_none_or(|m| recent(m) && m.size.is_none_or(|b| b <= fits_in));
            (fits && room).then_some((w, c, m))
        });
        let Some((w, mut c, meta)) = picked else {
            return Ok(Step::Wait(
            now_ms + DAY_MS / 4,
            format!("None of the waiting galleries is small enough to be sure of its price: up to {MOST_GP_PER_MIB:.0} GP per MiB has to fit within {most} GP. Raise a limit to go on"),
        ));
        };
        let Some(mut meta) = meta else {
            mark(conn, w.newest, "gone", now_ms, 0)?;
            return Ok(Step::Skipped("One is no longer on the site".into()));
        };
        let host = c
            .url
            .split('/')
            .nth(2)
            .unwrap_or("e-hentai.org")
            .to_string();
        if host == "exhentai.org" && !has("igneous") {
            return Ok(Step::Wait(
                now_ms + DAY_MS / 24,
                "ExHentai needs its sign-in (Settings → Lookup)".into(),
            ));
        }
        // Newer still since its versions were read: that one instead.
        if let Some(v) = meta.versions.clone().filter(|v| v.current > w.newest) {
            mark(conn, w.newest, "gone", now_ms, 0)?;
            let url = format!("https://{host}/g/{}/{}/", v.current, v.current_key);
            let Some((_, newest)) = recognise(&url) else {
                return Ok(Step::Skipped("One has a newer version still".into()));
            };
            pause();
            match read(std::slice::from_ref(&newest))? {
                Ok(m) if !m.is_empty() => meta = m[0].clone(),
                Ok(_) => return Ok(Step::Skipped("One is no longer on the site".into())),
                Err(s) => return Ok(s),
            }
            if !sure && meta.size.is_none_or(|b| worst_price(b) > most)
                || archive && meta.size.is_some_and(|b| b > fits_in)
            {
                return Ok(Step::Skipped("One has grown since".into()));
            }
            c = newest;
        }
        let Ok(gid) = c.id.parse::<i64>() else {
            return Ok(Step::Idle);
        };
        let sent = sent(&host, &c.url, &meta);
        let job = Job {
            down: &self.down,
            conn,
            site,
            cookie: session.map(|s| format!("{s}; nw=1")),
            now_ms,
            pause,
            w: &w,
            gid,
            name: named(conn, &sent.title),
            sent,
        };
        if !archive {
            job.note()?;
            let known = companion::known(conn, &job.sent.url, &job.sent.parent)?;
            if matches!(known, Some(Known::Have { .. })) {
                mark(conn, gid, "gone", now_ms, 0)?;
                return Ok(Step::Skipped(format!("{} is here already", job.name)));
            }
            let note = known.as_ref().map(Known::describe).unwrap_or_default();
            download::add_images(
                conn,
                &job.sent.url,
                &job.name,
                &job.sent.to_json().to_string(),
                &note,
                false,
            )?;
            mark(conn, gid, "queued", now_ms, 0)?;
            return Ok(Step::Queued(format!(
                "Getting the new pages of {}",
                job.name
            )));
        }
        job.archive(rules, room, day_full(), meta.size.unwrap_or(0))
    }
}

/// The gallery's data as the companion sends it, so that it is linked and named the same.
fn sent(host: &str, url: &str, m: &Metadata) -> Sent {
    Sent {
        url: url.to_string(),
        title: m.title.clone(),
        title_jpn: m.title_jpn.clone(),
        category: m.category.clone(),
        pages: m.pages,
        tags: m
            .tags
            .iter()
            .map(|(ns, n)| {
                if ns.is_empty() {
                    n.clone()
                } else {
                    format!("{ns}:{n}")
                }
            })
            .collect(),
        thumb: m.thumb.clone(),
        parent: m
            .versions
            .as_ref()
            .and_then(|v| v.parent.as_ref())
            .map(|(n, k)| format!("https://{host}/g/{n}/{k}/"))
            .unwrap_or_default(),
        description: String::new(),
        rating: m.rating,
        user_rating: None,
        size: m.size,
        origin: String::new(),
    }
}

fn named(conn: &Connection, title: &str) -> String {
    let template = get_setting(conn, "download_template")
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "{original}".into());
    pandeh_core::meta::fill_name(&template, title)
}

/// One gallery being got.
struct Job<'a> {
    down: &'a Cell<bool>,
    conn: &'a Connection,
    site: &'a dyn Fetch,
    cookie: Option<String>,
    now_ms: i64,
    pause: &'a dyn Fn(),
    w: &'a Waiting,
    gid: i64,
    name: String,
    sent: Sent,
}

impl Job<'_> {
    /// Which copy it replaces once it is here, and its data for linking it.
    fn note(&self) -> Result<()> {
        companion::replaces(self.conn, self.w.gallery_id, &self.sent.url, self.now_ms)?;
        companion::remember(self.conn, &self.sent, self.now_ms)
    }

    fn queue(&self, link: &str) -> Result<()> {
        // The server prepares the file when its page is opened, as a browser does. Not ready
        // after a few looks, the download itself says so.
        for _ in 0..3 {
            (self.pause)();
            let page = self.site.page(link, None).map(|p| p.1).unwrap_or_default();
            if download::start_link(&page, link).is_some() {
                break;
            }
        }
        self.note()?;
        let note = companion::known(self.conn, &self.sent.url, &self.sent.parent)?
            .as_ref()
            .map(Known::describe)
            .unwrap_or_default();
        download::add_noted(
            self.conn,
            link,
            &self.sent.url,
            &self.name,
            &self.sent.to_json().to_string(),
            &note,
            false,
        )?;
        Ok(())
    }

    /// Written down before anything is asked for: a crash or a lost answer can't hide it.
    fn charge(&self, gp: i64) -> Result<()> {
        let mut l = ledger(self.conn, self.now_ms)?;
        l.push((self.now_ms, self.gid, gp));
        write_ledger(self.conn, &l)?;
        self.asked("asked", gp)
    }

    /// Asked for, with its size: it counts towards the day's.
    fn asked(&self, how: &str, gp: i64) -> Result<()> {
        let bytes = self.sent.size.unwrap_or(0);
        mark_sized(self.conn, self.gid, how, self.now_ms, gp, bytes)
    }

    fn uncharge(&self) -> Result<()> {
        let mut l = ledger(self.conn, self.now_ms)?;
        l.retain(|e| e.1 != self.gid);
        write_ledger(self.conn, &l)?;
        self.conn.execute(
            "DELETE FROM settings WHERE key=?1",
            [format!("{TRIED}{}", self.gid)],
        )?;
        Ok(())
    }

    fn archive(&self, rules: &Rules, room: i64, day_full: Step, size: i64) -> Result<Step> {
        let (conn, name) = (self.conn, &self.name);
        let cookie = self.cookie.as_deref();
        let offline = |e: anyhow::Error| {
            self.down.set(true);
            Step::Wait(
                self.now_ms + 600_000,
                format!("Could not reach the site: {e:#}"),
            )
        };
        let mut url = self.sent.url.clone();
        let (status, page) = loop {
            (self.pause)();
            let (status, page) = match self.site.page(&url, cookie) {
                Ok(p) => p,
                Err(e) => return Ok(offline(e)),
            };
            if let Some(why) = download::refused(&page, self.now_ms) {
                return stop(conn, why);
            }
            // Not on E-Hentai (any more): ExHentai may still have it.
            let there = ehentai::on_exhentai(&url)
                .filter(|_| cookie.is_some_and(|c| c.contains("igneous")));
            match there {
                Some(there) if status == 404 || status == 410 => url = there,
                _ => break (status, page),
            }
        };
        if status == 404 || status == 410 {
            mark(conn, self.gid, "gone", self.now_ms, 0)?;
            return Ok(Step::Skipped(format!("{name} is no longer on the site")));
        }
        let odd = |what: &str, page: &str| {
            mark(conn, self.gid, "gone", self.now_ms, 0)?;
            stop(
                conn,
                format!("{name}: {what}: \"{}\"", ehentai::page_text(page, 160)),
            )
        };
        let host = url.split('/').nth(2).unwrap_or("");
        let Some(archiver) = ehentai::archiver_url(&page, host, self.gid) else {
            return odd("its page has no Archive Download", &page);
        };
        // Through E-Hentai where it can be: its page shows what GP there is, ExHentai's doesn't.
        // A gallery only ExHentai has gets nothing there, and is asked for on its own. Never
        // when opening the page may have bought it.
        let on_ex = archiver;
        let mut archiver = on_ex.replacen("https://exhentai.org/", "https://e-hentai.org/", 1);
        let page = loop {
            (self.pause)();
            let (_, page) = match self.site.page(&archiver, cookie) {
                Ok(p) => p,
                Err(e) => return Ok(offline(e)),
            };
            if let Some(why) = download::refused(&page, self.now_ms) {
                return stop(conn, why);
            }
            let nothing = !["dltype", "hath.network", "id=\"continue\""]
                .iter()
                .any(|s| page.contains(s));
            if !nothing || archiver == on_ex {
                break page;
            }
            archiver = on_ex.clone();
        };
        let Some(offer) = ehentai::archive_offer(&page, &archiver) else {
            // Straight to the archive: bought by opening the page. Counted at the most it can
            // have cost, which was checked to be within the limits.
            if let Some(link) = ehentai::archive_link(&page) {
                self.charge(worst_price(size))?;
                self.queue(&link)?;
                self.asked("queued", worst_price(size))?;
                return stop(conn, "Your E-Hentai settings skip the page with the price, so PandEH can't hold to a limit. Set Archiver Settings to Manual Select there, then carry on".into());
            }
            return odd("the price of its archive could not be read", &page);
        };
        set_setting(conn, PRICE_SEEN, &self.now_ms.to_string())?;
        let gp = match offer.price {
            Price::Free => 0,
            Price::Gp(gp) => gp,
        };
        let mib = size as f64 / 1_048_576.0;
        if gp > 0 && size > 0 && (gp as f64) < mib * LEAST_GP_PER_MIB {
            return odd(&format!("a price of {gp} GP doesn't fit its size"), "");
        }
        if gp > 0 && rules.free_only {
            mark(conn, self.gid, "paid", self.now_ms, gp)?;
            return Ok(Step::Skipped(format!("{name} isn't free ({gp} GP)")));
        }
        if gp > rules.gallery_gp {
            mark(conn, self.gid, "dear", self.now_ms, gp)?;
            return Ok(Step::Skipped(format!(
                "{name} costs {gp} GP, over the limit for one gallery"
            )));
        }
        if gp > 0 && gp > room {
            // Nothing spent, and still no room: the limit for a day is under this price.
            if room >= rules.day_gp {
                mark(conn, self.gid, "dear", self.now_ms, gp)?;
                return Ok(Step::Skipped(format!(
                    "{name} costs {gp} GP, over the limit for a day"
                )));
            }
            return Ok(day_full);
        }
        // Never into Credits, which the site takes when there is too little GP. A free one is
        // taken whether or not the page shows what GP there is.
        if gp > 0 && offer.funds.is_none() {
            mark(conn, self.gid, "gone", self.now_ms, gp)?;
            return Ok(Step::Skipped(format!(
                "{name} costs {gp} GP, and only ExHentai has it, which doesn't show how much GP you have: not paid"
            )));
        }
        if gp > 0 && offer.funds.is_none_or(|f| f < gp) {
            return Ok(Step::Wait(
                self.now_ms + DAY_MS / 4,
                format!("Not enough GP: {name} costs {gp}"),
            ));
        }
        // Turned off while the pages were read.
        if get_setting(conn, ON).is_none_or(|v| v != "1") {
            return Ok(Step::Idle);
        }
        (self.pause)();
        self.charge(gp)?;
        L::info(
            "download",
            format!("Newer versions: asking for the archive of {name}, {gp} GP"),
        );
        let page = match self.site.submit(&offer.action, &offer.form, cookie) {
            Ok((_, p)) => p,
            Err(e) => {
                return stop(conn, format!("{name}: its archive was asked for ({gp} GP) and no answer came: {e:#}. Look at it in the browser: a paid archive can be downloaded there for a week"));
            }
        };
        if page.contains("do not have enough funds") {
            self.uncharge()?;
            return Ok(Step::Wait(
                self.now_ms + DAY_MS / 4,
                format!("Not enough GP: {name} costs {gp}"),
            ));
        }
        let Some(link) = ehentai::archive_link(&page) else {
            return stop(conn, format!("{name}: its archive was asked for ({gp} GP) and the site gave no link: \"{}\". Look at it in the browser: a paid archive can be downloaded there for a week", ehentai::page_text(&page, 160)));
        };
        self.queue(&link)?;
        self.asked("queued", gp)?;
        Ok(Step::Queued(if gp == 0 {
            format!("Downloading the newest version of {name} (free)")
        } else {
            format!("Downloading the newest version of {name} ({gp} GP)")
        }))
    }
}

/// Newer versions this got in the last 24 hours: how many, and the bytes of their archives.
pub fn got_today(conn: &Connection, now_ms: i64) -> Result<(usize, i64)> {
    Ok(tried(conn)?
        .values()
        .filter(|t| (t.how == "queued" || t.how == "asked") && t.at > now_ms - DAY_MS)
        .fold((0, 0), |(n, b), t| (n + 1, b + t.bytes)))
}

/// "2.5", for so many bytes in GB.
pub fn in_gb(bytes: i64) -> String {
    let text = format!("{:.1}", bytes as f64 / GB as f64);
    text.strip_suffix(".0").unwrap_or(&text).to_string()
}

/// Forget what was tried without success, so it is tried again. Not those that were paid for.
pub fn try_again(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        "DELETE FROM settings WHERE key LIKE 'newer_auto:%' AND (value LIKE 'gone %' OR value LIKE 'dear %' OR value LIKE 'paid %' OR value LIKE 'big %')",
        params![],
    )?)
}
