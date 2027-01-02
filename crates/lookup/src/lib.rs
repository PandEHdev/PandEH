//! Online metadata lookup: opt-in, off until enabled, never run by a scan.
//!
//! A gallery is first identified on its source site by title (folder names
//! are altered or cut off, so titles are normalized and compared as
//! prefixes), then its tags and page count are fetched in batches. The page
//! count is the strongest check: only a confident title match with the same
//! page count is accepted automatically; everything else waits for review.
//!
//! All requests go through one persisted queue per site, with conservative
//! pacing, a daily cap, exponential back-off, and a full stop on a ban notice.

pub mod chaika;
pub mod companion;
pub mod compare;
pub mod download;
pub mod ehentai;
pub mod hentainexus;
pub mod llm;
pub mod net;
pub mod newer;
pub mod schale;
pub mod torrents;
pub mod update;

use anyhow::Result;
use pandeh_core::log as L;
use pandeh_core::lookup_stats as stats;
use pandeh_core::rusqlite::{params, Connection, OptionalExtension};
use pandeh_core::{meta, tags};
use serde_json::{json, Value};
use std::collections::HashMap;

pub struct Response {
    pub status: u16,
    pub body: String,
    /// `Retry-After`, in seconds, when the reply gave one (a 429 or 503 saying how long to wait).
    pub retry_after: Option<i64>,
}

/// HTTP access, abstracted so the queue can be tested without a network.
pub trait Transport {
    fn get(&self, url: &str, cookie: Option<&str>) -> Result<Response>;
    fn post_json(&self, url: &str, body: &str, cookie: Option<&str>) -> Result<Response>;
}

pub trait Clock {
    fn now_ms(&self) -> i64;
    fn sleep_ms(&self, ms: i64);
}

/// A gallery on the source site that might be ours.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub token: String,
    pub title: String,
    pub url: String,
    /// Title similarity to the local gallery, 0 to 1.
    pub score: f64,
    /// What the results page already shows about it (Extended layout), if anything.
    pub listing: Option<Metadata>,
    /// In the signed-in user's favorites on the site.
    pub favorite: bool,
    /// Found by the local cover's file fingerprint (the same image, or one the site finds alike).
    pub cover_match: bool,
    /// The favorite category's name, when the results page showed it as one ("" otherwise).
    pub favcat: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Metadata {
    pub id: String,
    pub title: String,
    /// The original-language title, when the site has one.
    pub title_jpn: String,
    pub category: String,
    pub pages: i64,
    /// (namespace, name)
    pub tags: Vec<(String, String)>,
    pub thumb: String,
    /// Where it sits in its version chain, when the site said (its metadata reply does).
    pub versions: Option<VersionLinks>,
    /// The gallery's original page on another site, when this site mirrors it
    /// (panda.chaika.moe keeps the E-Hentai link of what it archived).
    pub origin: Option<String>,
    /// The site's average rating (0-5), when it gave one.
    pub rating: Option<f64>,
    /// The gallery's size on the site in bytes (its original files), when it gave one.
    pub size: Option<i64>,
    /// When this version was posted (ms), when the site said (E-Hentai's metadata reply).
    pub posted: Option<i64>,
    /// The gallery number asked for, when the site answered with the gallery it was merged
    /// into (Koakuma leads a merged gallery's link to the one it joined): the gallery's link
    /// is moved to this one.
    pub moved_from: Option<String>,
    /// The gallery's chapters as the site marks them (Koakuma's chapter marks), when it was
    /// asked: Some(empty) when it marks none.
    pub chapters: Option<Vec<pandeh_core::chapters::Chapter>>,
}

/// A gallery's version chain on the site: the first version, and the newest one with its token.
#[derive(Clone, Debug, PartialEq)]
pub struct VersionLinks {
    /// 0 when the site doesn't say (Koakuma names only the version before and the newest):
    /// its numbers then stay out of `pandeh_core::chain`, which is E-Hentai's.
    pub first: i64,
    pub current: i64,
    pub current_key: String,
    /// The version just before this one: (gallery number, token).
    pub parent: Option<(i64, String)>,
}

#[derive(Debug)]
pub enum Failure {
    /// The site returned a ban or limit notice: stop everything.
    Banned(String),
    /// HTTP 429/503: back off and retry, after the seconds the site asked for when it said
    /// (`Retry-After`).
    Throttled(u16, Option<i64>),
    /// A reply that is neither a result nor a known notice (a blank page, a
    /// server error page, a changed layout). Never read as "not found": the
    /// queue backs off, and stops after a few in a row.
    Unexpected(String),
    /// A proper results page for this one search that shows nothing readable:
    /// this gallery fails (no retries), and the queue goes on.
    Unreadable(String),
    Other(String),
}

/// One source site. Adding a site means implementing this and listing it in
/// [`providers`]; the queue, pacing, fallback order and review list are shared.
pub trait Provider: Sync {
    /// Stable key, stored in the database and the credential store.
    fn site(&self) -> &'static str;
    /// Shown to the user.
    fn name(&self) -> &'static str;
    /// Sites run by the same operator share one pace, daily allowance and
    /// stop: a ban on one is a ban on all of them.
    fn pace_key(&self) -> &'static str {
        self.site()
    }
    /// Sites whose galleries this site also shows (ExHentai shows all of
    /// E-Hentai's, and those E-Hentai hides). When this site can run, searching
    /// those first only wastes a request on the ones they hide.
    fn covers(&self) -> &'static [&'static str] {
        &[]
    }
    /// Searches need the user's own signed-in session cookie.
    fn needs_sign_in(&self) -> bool {
        false
    }
    /// Switched on in the site list for someone who has not chosen yet.
    fn default_enabled(&self) -> bool {
        !self.needs_sign_in()
    }
    /// The pace a new user starts with (slow sites slower).
    fn default_pace(&self) -> Settings {
        Settings::default()
    }
    /// The shortest gap between requests the pace can be set to.
    fn min_interval_ms(&self) -> i64 {
        MIN_SEARCH_INTERVAL_MS
    }
    /// The cookies a sign-in is made of, asked for one by one. Sister sites
    /// (same pace key) share fields of the same name, so they are typed once.
    fn sign_in_fields(&self) -> &'static [SignInField] {
        &[]
    }
    /// What the sign-in is for, when not the lookup itself (shown with its boxes).
    fn sign_in_purpose(&self) -> Option<&'static str> {
        None
    }
    /// Where to find the cookies, when the site has its own steps.
    fn sign_in_help(&self) -> Option<&'static str> {
        None
    }
    /// The gallery a link points to, when it is one of this site's gallery links.
    fn gallery_from_url(&self, _url: &str) -> Option<Candidate> {
        None
    }
    /// Maximum galleries per metadata request.
    fn batch_size(&self) -> usize;
    /// `words` come from the local title, already normalized. `exact` asks for them as
    /// one phrase; otherwise any match of all the words will do. `language`, when
    /// given, limits the results to galleries tagged with it.
    fn search(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        words: &[String],
        exact: bool,
        language: Option<&str>,
    ) -> Result<Vec<Candidate>, Failure>;
    /// Search the signed-in user's own favorites instead of the whole site, where the
    /// site has them (None: it has not, or no one is signed in).
    fn search_favorites(
        &self,
        _t: &dyn Transport,
        _cookie: Option<&str>,
        _words: &[String],
    ) -> Option<Result<Vec<Candidate>, Failure>> {
        None
    }
    /// Search for a local gallery by its folder name and page count, for a site whose
    /// search is better asked its own way than with [`Provider::search`]'s words
    /// (None: the words will do). `first` is the first search; the second is looser.
    fn search_name(
        &self,
        _t: &dyn Transport,
        _cookie: Option<&str>,
        _name: &str,
        _pages: i64,
        _first: bool,
    ) -> Option<Result<Vec<Candidate>, Failure>> {
        None
    }
    /// Every gallery on the site is in this language, said or not.
    fn only_language(&self) -> Option<&'static str> {
        None
    }
    /// The site's metadata names each gallery's previous version ([`VersionLinks::parent`]),
    /// so an older copy can be matched to the version it is.
    fn has_versions(&self) -> bool {
        false
    }
    /// A search's results come with only some of each gallery's tags: a match is read in
    /// full before its tags are used.
    fn lists_some_tags(&self) -> bool {
        false
    }
    fn fetch(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        items: &[Candidate],
    ) -> Result<Vec<Metadata>, Failure>;
    /// The site shows the signed-in user's favorite note for a gallery ([`Provider::favorite_popup`]).
    fn reads_favorite_notes(&self) -> bool {
        false
    }
    /// What the site's favorites popup for this gallery says (its note), signed in. One page
    /// load: nothing is changed on the site. None: the site has no such page.
    fn favorite_popup(
        &self,
        _t: &dyn Transport,
        _cookie: Option<&str>,
        _url: &str,
    ) -> Option<Result<FavoritePopup, Failure>> {
        None
    }
    /// One page of the signed-in user's favorites list (`next`: the link to it, "" for the
    /// first): the notes on it as (gallery number, note), and the link to the next page,
    /// if there is one. None: the site has no such list.
    fn favorite_notes_page(
        &self,
        _t: &dyn Transport,
        _cookie: Option<&str>,
        _next: &str,
    ) -> Option<Result<(Vec<(i64, String)>, Option<String>), Failure>> {
        None
    }
    /// A search for just the maker's name (quoted, through [`Provider::search`]) lists
    /// that maker's galleries here: the last try for a gallery not found by its title.
    fn can_search_by_maker(&self) -> bool {
        false
    }
    /// The site can search by a cover's file fingerprint ([`Provider::search_by_cover`]).
    fn can_search_by_cover(&self) -> bool {
        false
    }
    /// Galleries whose cover is this image file (its SHA-1, lowercase hex), where the
    /// site can search by file (None: it cannot).
    fn search_by_cover(
        &self,
        _t: &dyn Transport,
        _cookie: Option<&str>,
        _sha1: &str,
    ) -> Option<Result<Vec<Candidate>, Failure>> {
        None
    }
    /// One page (`p`, from 0) of a gallery's page list, for comparing it page by page with
    /// a copy here (None: the site has no such list).
    fn gallery_pages(
        &self,
        _t: &dyn Transport,
        _cookie: Option<&str>,
        _url: &str,
        _p: usize,
    ) -> Option<Result<GalleryPages, Failure>> {
        None
    }
    /// Whether the first page of `gallery_pages` carries the uploader's comment, for the
    /// background comment pass (Settings: read uploader comments).
    fn reads_comments(&self) -> bool {
        false
    }
    /// The chapters the site marks in the gallery at `url` (None: it marks none anywhere,
    /// or this link cannot be asked).
    fn chapter_marks(
        &self,
        _t: &dyn Transport,
        _cookie: Option<&str>,
        _url: &str,
    ) -> Option<Result<Vec<pandeh_core::chapters::Chapter>, Failure>> {
        None
    }
}

/// The setting for the background chapter pass: on unless switched off.
pub const CHAPTERS_SETTING: &str = "lookup_chapters";
/// A gallery the site marked no chapters in is asked again after this long (chapters are
/// added to galleries over time).
const CHAPTERS_AGAIN_MS: i64 = 60 * 86_400_000;

/// The galleries the chapter pass has yet to ask the site about: linked to it, never asked,
/// or asked long ago and none marked then.
fn chapters_sql(provider: &dyn Provider, select: &str, now_ms: i64) -> Option<String> {
    let site = provider.site();
    // Only sites with chapters: asked with a link of the site's that it would answer.
    if !matches!(site, schale::SITE) {
        return None;
    }
    Some(format!(
        "SELECT {select} FROM galleries g JOIN gallery_sources s ON s.gallery_id=g.id
          WHERE s.site='{site}' AND g.missing=0 AND g.id NOT IN (SELECT gallery_id FROM delete_queue)
            AND (g.chapters_read_at=0 OR (g.chapters_read_at<{} AND NOT EXISTS (SELECT 1 FROM chapters c WHERE c.gallery_id=g.id)))",
        now_ms - CHAPTERS_AGAIN_MS
    ))
}

/// The next gallery the chapter pass asks about, and its link: only with the setting on,
/// and while today's requests are under half the daily cap (as comments).
fn next_chapters(
    conn: &Connection,
    provider: &dyn Provider,
    used_today: i64,
    daily_cap: i64,
    now_ms: i64,
) -> Result<Option<(i64, String)>> {
    if used_today >= daily_cap / 2
        || pandeh_core::db::get_setting(conn, CHAPTERS_SETTING).as_deref() == Some("0")
    {
        return Ok(None);
    }
    let Some(sql) = chapters_sql(provider, "g.id, s.url", now_ms) else {
        return Ok(None);
    };
    // Old links (Koakuma's old numbering) are never asked: their numbers are other galleries' now.
    let mut st = conn.prepare(&format!("{sql} ORDER BY g.id DESC"))?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let (id, url): (i64, String) = (r.get(0)?, r.get(1)?);
        if schale::old_numbering(&url) {
            continue;
        }
        return Ok(Some((id, url)));
    }
    Ok(None)
}

/// How many galleries the chapter pass has left on this site (for the status and the
/// setting), old links left out.
pub fn chapters_left(conn: &Connection, provider: &dyn Provider, now_ms: i64) -> Result<i64> {
    let Some(sql) = chapters_sql(provider, "s.url", now_ms) else {
        return Ok(0);
    };
    let mut st = conn.prepare(&sql)?;
    let urls = st.query_map([], |r| r.get::<_, String>(0))?;
    let mut n = 0;
    for url in urls {
        if !schale::old_numbering(&url?) {
            n += 1;
        }
    }
    Ok(n)
}

/// galleries.comment_read_at of one that E-Hentai says it doesn't have: ExHentai may, so its
/// uploader comment is still looked for there, when ExHentai is on.
const NOT_ON_EHENTAI: i64 = 1;

/// The highest galleries.comment_read_at that still leaves the comment to be read by this site.
fn comment_unread(provider: &dyn Provider) -> i64 {
    if provider.site() == ehentai::EX_SITE {
        NOT_ON_EHENTAI
    } else {
        0
    }
}

/// The setting for the background comment pass: off unless chosen.
pub const COMMENTS_SETTING: &str = "lookup_comments";

/// The next gallery whose uploader comment the background pass reads on this site's pace:
/// linked to the site (or a sister on the same pace), no description yet, never looked
/// for, not marked for deletion. Only with the setting on, and while today's requests are
/// under half the daily cap, so a lookup started later still has its allowance.
fn next_comment(
    conn: &Connection,
    provider: &dyn Provider,
    used_today: i64,
    daily_cap: i64,
) -> Result<Option<(i64, String)>> {
    if !provider.reads_comments()
        || used_today >= daily_cap / 2
        || pandeh_core::db::get_setting(conn, COMMENTS_SETTING).as_deref() != Some("1")
    {
        return Ok(None);
    }
    let sisters: Vec<String> = providers()
        .iter()
        .filter(|p| p.pace_key() == provider.pace_key())
        .map(|p| format!("'{}'", p.site()))
        .collect();
    let sql = format!(
        "SELECT g.id, s.url FROM galleries g JOIN gallery_sources s ON s.gallery_id=g.id
          WHERE g.missing=0 AND g.description='' AND g.comment_read_at<={} AND s.site IN ({})
            AND g.id NOT IN (SELECT gallery_id FROM delete_queue)
          ORDER BY g.id DESC LIMIT 1",
        comment_unread(provider),
        sisters.join(",")
    );
    Ok(conn
        .query_row(&sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

/// The setting for the background favorite note pass: off unless chosen.
pub const NOTES_SETTING: &str = "lookup_fav_notes";
/// Where the pass is in the favorites list (the next page's link; "" for the first), and
/// when it last reached the end (ms; 0 never).
const NOTES_NEXT: &str = "lookup_fav_notes_next";
const NOTES_DONE: &str = "lookup_fav_notes_done";
/// After reaching the end, the list is read again this long after, for notes added since.
const NOTES_AGAIN_MS: i64 = 7 * 86_400_000;

/// What a gallery's favorites popup says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FavoritePopup {
    /// The note, "" when none.
    pub note: String,
    /// In one of the favorite categories (its name).
    pub category: Option<String>,
    /// Notes the account has in all, when the popup says.
    pub notes_used: Option<i64>,
}

/// Whether the note pass has the list to read (again): never finished, or a week since.
fn notes_due(conn: &Connection, now_ms: i64) -> bool {
    let done = pandeh_core::db::get_setting(conn, NOTES_DONE)
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    done == 0 || now_ms - done >= NOTES_AGAIN_MS
}

/// The favorites list page the background pass reads next ("" for the first): only with
/// the setting on, signed in, due, and under half the daily cap (as comments).
fn next_note(
    conn: &Connection,
    provider: &dyn Provider,
    cookie: Option<&str>,
    used_today: i64,
    daily_cap: i64,
    now_ms: i64,
) -> Option<String> {
    let ready = provider.reads_favorite_notes()
        && cookie.is_some_and(|c| c.contains("ipb_member_id"))
        && used_today < daily_cap / 2
        // For the notes (the galleries on it are noted as favorites on the way, see note_favorites).
        && pandeh_core::db::get_setting(conn, NOTES_SETTING).as_deref() == Some("1")
        && notes_due(conn, now_ms);
    ready.then(|| pandeh_core::db::get_setting(conn, NOTES_NEXT).unwrap_or_default())
}

/// When the pass now going through the favorites list started (ms): galleries it has not
/// seen by its end were taken out of the favorites since.
const FAVORITES_PASS_START: &str = "lookup_fav_list_start";

/// Galleries seen in the signed-in user's favorites list (the note pass, or a favorites page
/// opened in the browser): favorites, whatever their results page shows. A help on top of
/// the results' own marks, which come only with the sign-in's settings key (see
/// net::add_settings_key).
pub fn note_favorites(conn: &Connection, gids: &[i64], now_ms: i64) -> Result<()> {
    let mut st = conn.prepare_cached("INSERT INTO site_favorites(gid, seen_at) VALUES (?1, ?2) ON CONFLICT(gid) DO UPDATE SET seen_at=?2")?;
    for g in gids {
        st.execute(params![g, now_ms])?;
    }
    Ok(())
}

/// The gallery numbers in the user's favorites, as last read.
pub fn favorite_gids(conn: &Connection) -> std::collections::HashSet<i64> {
    conn.prepare_cached("SELECT gid FROM site_favorites")
        .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
        .unwrap_or_default()
}

/// The tag namespace that mirrors a linked gallery's favorite category on E-Hentai and
/// ExHentai (`favcat:downloaded`, as the site calls them; `favorite:` is the library's own heart).
/// Not one of the site's namespaces: PandEH's, like `event:`.
pub const FAVORITE_NS: &str = "favcat";

/// A gallery's place in the user's favorites, as the site last showed it: in `category`
/// (a name, or "" when not known), or out of them (None: a removal seen in the browser).
/// The library galleries linked to it get the `favcat:` tag to match. Returns how many
/// galleries the tag changed on.
pub fn set_site_favorite(
    conn: &Connection,
    gid: i64,
    category: Option<&str>,
    now_ms: i64,
) -> Result<usize> {
    match category.map(str::trim) {
        None => {
            conn.execute("DELETE FROM site_favorites WHERE gid=?1", [gid])?;
        }
        Some(c) => {
            conn.execute(
                "INSERT INTO site_favorites(gid, seen_at, category) VALUES (?1, ?2, ?3)
                 ON CONFLICT(gid) DO UPDATE SET seen_at=?2, category=CASE WHEN ?3<>'' THEN ?3 ELSE category END",
                params![gid, now_ms, c],
            )?;
        }
    }
    sync_favorite_tags(conn, gid)
}

/// The `favcat:` tag of the library galleries linked to site gallery `gid` (on E-Hentai or
/// ExHentai), made to say what the favorites list holds for it. Returns how many changed.
pub fn sync_favorite_tags(conn: &Connection, gid: i64) -> Result<usize> {
    let category: Option<String> = conn
        .query_row(
            "SELECT category FROM site_favorites WHERE gid=?1",
            [gid],
            |r| r.get(0),
        )
        .ok()
        .filter(|c: &String| !c.trim().is_empty());
    let pattern = format!("%/g/{gid}/%");
    let ids: Vec<i64> = conn
        .prepare_cached("SELECT DISTINCT s.gallery_id FROM gallery_sources s JOIN galleries g ON g.id=s.gallery_id WHERE s.url LIKE ?1 AND g.missing=0")?
        .query_map([pattern], |r| r.get(0))?
        .collect::<pandeh_core::rusqlite::Result<_>>()?;
    let mut changed = 0;
    for id in ids {
        let had: Vec<String> = tags::for_gallery(conn, id)?
            .into_iter()
            .filter(|t| t.namespace == FAVORITE_NS)
            .map(|t| t.name)
            .collect();
        let want = category.as_ref().map(|c| c.to_lowercase());
        if had.len() == want.is_some() as usize
            && want.as_ref().is_none_or(|w| had.iter().any(|h| h == w))
        {
            continue;
        }
        conn.execute(
            "DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id IN (SELECT id FROM tags WHERE namespace=?2)",
            params![id, FAVORITE_NS],
        )?;
        if let Some(c) = &category {
            tags::add(conn, id, FAVORITE_NS, c, tags::SOURCE_IMPORTED)?;
        }
        changed += 1;
    }
    Ok(changed)
}

/// Candidates that are in the favorites list are marked as favorites.
fn mark_favorites(found: &mut [Candidate], favorites: &std::collections::HashSet<i64>) {
    for c in found {
        if c.id.parse::<i64>().is_ok_and(|g| favorites.contains(&g)) {
            c.favorite = true;
        }
    }
}

/// 1 while the note pass has the favorites list to read, 0 when it is done for now.
pub fn notes_left(conn: &Connection, provider: &dyn Provider, now_ms: i64) -> Result<i64> {
    Ok((provider.reads_favorite_notes() && notes_due(conn, now_ms)) as i64)
}

/// Favorite notes as a favorites page lists them (gallery number, note): each becomes the
/// comment of the galleries here linked to that gallery that have none (yours here are
/// never replaced); a note for a gallery not here yet waits for it (see db::keep_waiting_note).
/// Returns how many comments were filled.
pub fn apply_listed_notes(conn: &Connection, notes: &[(i64, String)]) -> Result<usize> {
    let mut filled = 0;
    for (gid, note) in notes {
        let note = note.trim();
        if note.is_empty() {
            continue;
        }
        let pattern = format!("%/g/{gid}/%");
        let here: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM gallery_sources s JOIN galleries g ON g.id=s.gallery_id WHERE s.url LIKE ?1 AND g.missing=0)",
            [&pattern],
            |r| r.get(0),
        )?;
        if !here {
            pandeh_core::db::keep_waiting_note(conn, *gid, note)?;
            continue;
        }
        filled += conn.execute(
            "UPDATE galleries SET user_comment=?2 WHERE user_comment='' AND missing=0
               AND id IN (SELECT gallery_id FROM gallery_sources WHERE url LIKE ?1)
               AND id NOT IN (SELECT gallery_id FROM delete_queue)",
            params![pattern, note],
        )?;
    }
    Ok(filled)
}

/// How many galleries the comment pass has left on this site's pace (for the status).
pub fn comments_left(conn: &Connection, provider: &dyn Provider) -> Result<i64> {
    if !provider.reads_comments() {
        return Ok(0);
    }
    let sisters: Vec<String> = providers()
        .iter()
        .filter(|p| p.pace_key() == provider.pace_key())
        .map(|p| format!("'{}'", p.site()))
        .collect();
    Ok(conn.query_row(
        &format!(
            "SELECT COUNT(DISTINCT g.id) FROM galleries g JOIN gallery_sources s ON s.gallery_id=g.id
              WHERE g.missing=0 AND g.description='' AND g.comment_read_at<={} AND s.site IN ({})
                AND g.id NOT IN (SELECT gallery_id FROM delete_queue)",
            comment_unread(provider),
            sisters.join(",")
        ),
        [],
        |r| r.get(0),
    )?)
}

/// One page of a gallery on the site, as its page list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct SitePage {
    /// 1-based.
    pub page: i64,
    /// The first 10 hex digits of the image file's SHA-1 (the site's image key).
    pub code: String,
    /// The file's original name.
    pub name: String,
}

/// A stretch of a gallery's page list, and how many pages it has in all.
#[derive(Clone, Debug, PartialEq)]
pub struct GalleryPages {
    pub pages: Vec<SitePage>,
    pub total: i64,
    /// The uploader's own comment on the gallery page (marked "Uploader Comment"), as text;
    /// "" when there is none.
    pub comment: String,
}

/// One cookie of a sign-in.
#[derive(Clone, Copy, Debug)]
pub struct SignInField {
    /// The cookie's name, as the site sets it.
    pub name: &'static str,
    pub label: &'static str,
    /// Hidden while typed, and never shown back.
    pub secret: bool,
    /// Left empty, the cookie goes without it (the site may hand it out itself).
    pub required: bool,
    /// What a valid value looks like; None when it is fine.
    pub check: fn(&str) -> Option<&'static str>,
}

/// "name=value; name=value" (as copied from a browser) into pairs.
pub fn parse_cookie(text: &str) -> Vec<(String, String)> {
    text.split(';')
        .filter_map(|part| part.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

/// A site's cookie from the typed values, or None while one of its fields is empty.
pub fn build_cookie(
    fields: &[SignInField],
    value: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let mut parts = Vec::new();
    for f in fields {
        match value(f.name).filter(|v| !v.trim().is_empty()) {
            Some(v) => parts.push(format!("{}={}", f.name, v.trim())),
            None if f.required => return None,
            None => {}
        }
    }
    Some(parts.join("; "))
}

/// Every site PandEH can look galleries up on, in the default order of trying.
pub fn providers() -> Vec<&'static dyn Provider> {
    vec![
        &ehentai::EHENTAI,
        &ehentai::EXHENTAI,
        &chaika::CHAIKA,
        &schale::SCHALE,
        &hentainexus::HENTAINEXUS,
    ]
}

/// Every name something is saved under in the credential store: the sites' sign-ins and the
/// AI check's key. Removing PandEH's data clears them all, so anything new kept there
/// belongs in this list.
pub fn credential_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = providers()
        .iter()
        .flat_map(|p| [p.site(), p.pace_key()])
        .chain([llm::KEY_SITE])
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// A site's place in the metadata order (lower comes first): sister sites share one;
/// sites PandEH does not know come last.
pub fn site_rank(site: &str) -> usize {
    let list = providers();
    let Some(p) = list.iter().find(|p| p.site() == site) else {
        return usize::MAX;
    };
    list.iter()
        .position(|q| q.pace_key() == p.pace_key())
        .unwrap_or(usize::MAX)
}

pub fn provider(site: &str) -> Option<&'static dyn Provider> {
    providers().into_iter().find(|p| p.site() == site)
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// Milliseconds between search (HTML) requests.
    pub search_interval_ms: i64,
    /// Milliseconds between API requests.
    pub api_interval_ms: i64,
    /// Requests per day, searches and API calls together, when `cap_on`.
    pub daily_cap: i64,
    /// Whether the daily limit applies. Off for E-Hentai: no daily quota has been seen there,
    /// only bans for the request rate (runs of 3500+ requests at a steady pace went unbanned).
    /// Kept as an option, to turn on (or force) should a daily quota be found.
    pub cap_on: bool,
    /// Confidence needed to accept a match without review.
    pub accept_threshold: f64,
}

/// The user cannot go below these.
pub const MIN_SEARCH_INTERVAL_MS: i64 = 5000;
pub const MIN_API_INTERVAL_MS: i64 = 1500;
pub const MAX_DAILY_CAP: i64 = 10_000;
const MAX_BACKOFF_MS: i64 = 3_600_000;
const FIRST_BACKOFF_MS: i64 = 30_000;
/// Added to a site's `Retry-After`, in case its clock and ours differ a little.
const RETRY_SLACK_MS: i64 = 1_000;
/// A rest after this many requests in a row: a steady stream for long is what gets an IP
/// banned for its request rate, even with every request spaced out.
pub const REST_EVERY: i64 = 40;
pub const REST_MS: i64 = 3 * 60_000;
/// After a temporary ban, the pace is halved for this long.
const SLOW_AFTER_BAN_MS: i64 = 24 * 3_600_000;

impl Default for Settings {
    fn default() -> Self {
        // 20 s between searches. From the log of 2026-11-13 to 12-02 (rests included): under
        // 170 requests an hour ran 63 h without a ban; about 225/h (12 s) was banned once in
        // 16 h, about 255/h (10 s) once in 12 h. 18 s is about 160/h; 20 s leaves a margin,
        // as the site's limit may change from day to day.
        Settings {
            search_interval_ms: 20_000,
            api_interval_ms: 2500,
            daily_cap: 3000,
            cap_on: false,
            accept_threshold: 0.85,
        }
    }
}

impl Settings {
    /// The requests allowed a day: the daily limit when it is on, else no limit.
    pub fn cap(&self) -> i64 {
        if self.cap_on {
            self.daily_cap
        } else {
            i64::MAX
        }
    }

    /// Enforce the floors.
    pub fn clamped(mut self) -> Self {
        self.search_interval_ms = self.search_interval_ms.max(MIN_SEARCH_INTERVAL_MS);
        self.api_interval_ms = self.api_interval_ms.max(MIN_API_INTERVAL_MS);
        self.daily_cap = self.daily_cap.clamp(1, MAX_DAILY_CAP);
        self.accept_threshold = self.accept_threshold.clamp(0.5, 1.0);
        self
    }
}

/// What a name's brackets (or a gallery's tags) say beyond the title: its
/// language, and who made it. Titles alone match across translations, so
/// these decide between them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bracketed {
    pub language: Option<String>,
    /// Circles and artists, lowercased.
    pub makers: Vec<String>,
    /// The editions named (see `editions_in`): a decensored, uncensored or colorized
    /// edition is another release than the original.
    pub editions: Vec<&'static str>,
}

// Which editions a name names: in pandeh_core, as the Dupe Checker goes by them too.
pub use pandeh_core::meta::editions_in;

/// A linked gallery whose folder name and linked gallery name different editions (one the
/// lookup may have linked before editions counted).
#[derive(Clone, Debug, PartialEq)]
pub struct OtherEdition {
    pub gallery_id: i64,
    pub folder_name: String,
    pub pages: i64,
    pub url: String,
    /// The link's site, as the queue knows it.
    pub site: String,
    pub site_title: String,
    pub site_pages: i64,
    pub yours: Vec<&'static str>,
    pub theirs: Vec<&'static str>,
    /// Linked by the lookup on its own (not by hand, in review or from the browser).
    pub auto: bool,
}

/// Every linked gallery whose folder name names other editions than the site's title and
/// tags do, except those checked already (`internal::EDITION_CHECKED`). Uncensored counts
/// from titles alone, as in the matching. A link whose site title isn't known is left out.
pub fn other_editions(conn: &Connection) -> Result<Vec<OtherEdition>> {
    let ns = pandeh_core::internal::NAMESPACE;
    let mut st = conn.prepare(&format!(
        "SELECT g.id, g.folder_name, g.page_count, g.source_url, COALESCE(g.site_title, ''), COALESCE(g.site_title_jpn, ''), COALESCE(g.site_pages, 0),
                COALESCE((SELECT s.site FROM gallery_sources s WHERE s.gallery_id=g.id AND s.url=g.source_url), ''),
                COALESCE((SELECT group_concat(t.name, ' | ') FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=g.id AND t.namespace<>'{ns}'), ''),
                EXISTS (SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=g.id AND t.namespace='{ns}' AND t.name=?1),
                EXISTS (SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=g.id AND t.namespace='{ns}' AND t.name=?2)
           FROM galleries g WHERE g.source_url IS NOT NULL AND g.missing=0 AND COALESCE(g.site_title, '')<>''
          ORDER BY g.folder_name COLLATE NOCASE"
    ))?;
    let rows = st.query_map(
        params![
            pandeh_core::internal::EDITION_CHECKED,
            pandeh_core::internal::AUTO_MATCHED
        ],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, bool>(9)?,
                r.get::<_, bool>(10)?,
            ))
        },
    )?;
    let mut out = Vec::new();
    for row in rows {
        let (
            gallery_id,
            folder_name,
            pages,
            url,
            site_title,
            site_title_jpn,
            site_pages,
            site,
            tags,
            checked,
            auto,
        ) = row?;
        if checked {
            continue;
        }
        let yours = editions_in(&folder_name);
        let theirs = union(
            editions_in(&format!("{site_title} {site_title_jpn}")),
            editions_in_tags(tags.split(" | ")),
        );
        if yours == theirs {
            continue;
        }
        let site = if site.is_empty() {
            recognize(&url)
                .map(|(p, _)| p.site().to_string())
                .unwrap_or_default()
        } else {
            site
        };
        out.push(OtherEdition {
            gallery_id,
            folder_name,
            pages,
            url,
            site,
            site_title,
            site_pages,
            yours,
            theirs,
            auto,
        });
    }
    Ok(out)
}

/// Another copy of a gallery's work in the library (see `other_copies`).
#[derive(Clone, Debug, PartialEq)]
pub struct WorkCopy {
    pub gallery_id: i64,
    pub folder_name: String,
    pub pages: i64,
    pub editions: Vec<&'static str>,
    pub url: Option<String>,
    /// Linked to the same gallery on the site as the one asked about.
    pub same_link: bool,
}

/// For each of `ids`, the other galleries in the library of the same work: the same title
/// and maker once brackets (language, edition, translator) are left aside, or linked to the
/// same gallery. Other editions, translations and copies kept twice alike.
pub fn other_copies(conn: &Connection, ids: &[i64]) -> Result<HashMap<i64, Vec<WorkCopy>>> {
    let mut st = conn
        .prepare("SELECT id, folder_name, page_count, source_url FROM galleries WHERE missing=0")?;
    let all: Vec<(i64, String, i64, Option<String>)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<pandeh_core::rusqlite::Result<_>>()?;
    // The work's key: its plain title, and its first maker when the name gives one.
    let key = |name: &str| -> Option<String> {
        let title = normalize_title(name);
        (!title.is_empty()).then(|| {
            let maker = Bracketed::of(name)
                .makers
                .first()
                .map(|m| normalize_words(m).replace(' ', ""))
                .unwrap_or_default();
            format!("{maker}|{title}")
        })
    };
    let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_url: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (_, name, _, url)) in all.iter().enumerate() {
        if let Some(k) = key(name) {
            by_key.entry(k).or_default().push(i);
        }
        if let Some(u) = url {
            by_url.entry(u.as_str()).or_default().push(i);
        }
    }
    let at: HashMap<i64, usize> = all.iter().enumerate().map(|(i, g)| (g.0, i)).collect();
    let mut out = HashMap::new();
    for id in ids {
        let Some(&i) = at.get(id) else { continue };
        let (_, name, _, url) = &all[i];
        let mut found: Vec<usize> = key(name)
            .and_then(|k| by_key.get(&k))
            .cloned()
            .unwrap_or_default();
        found.extend(
            url.as_deref()
                .and_then(|u| by_url.get(u))
                .into_iter()
                .flatten()
                .copied(),
        );
        found.sort_unstable();
        found.dedup();
        let copies: Vec<WorkCopy> = found
            .into_iter()
            .filter(|j| *j != i)
            .map(|j| {
                let (gallery_id, folder_name, pages, other_url) = all[j].clone();
                let same_link = url.is_some() && other_url == *url;
                WorkCopy {
                    gallery_id,
                    editions: editions_in(&folder_name),
                    folder_name,
                    pages,
                    url: other_url,
                    same_link,
                }
            })
            .collect();
        out.insert(*id, copies);
    }
    Ok(out)
}

/// The link is right as it is: not listed by `other_editions` again.
pub fn edition_checked(conn: &Connection, gallery_id: i64) -> Result<()> {
    pandeh_core::internal::set(
        conn,
        gallery_id,
        pandeh_core::internal::EDITION_CHECKED,
        true,
    )
}

/// Take a wrong link off and search for the gallery again on that site (the matching now
/// weighing editions). Other links it has stay. Returns whether it was queued (not when
/// another link is left, or the site isn't one the lookup searches).
pub fn unlink_and_search(conn: &Connection, o: &OtherEdition, now_ms: i64) -> Result<bool> {
    unlink(conn, o.gallery_id, &o.url, true, now_ms)?;
    let linked: bool = conn.query_row(
        "SELECT source_url IS NOT NULL FROM galleries WHERE id=?1",
        [o.gallery_id],
        |r| r.get(0),
    )?;
    if linked || o.site.is_empty() || provider(&o.site).is_none() {
        return Ok(false);
    }
    conn.execute(
        "INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, ?2, 'pending', ?3, ?3)
         ON CONFLICT(gallery_id, site) DO UPDATE SET state='pending', remote='', confidence=0, attempts=0, detail='', queued_at=?3, updated_at=?3",
        params![o.gallery_id, o.site, now_ms],
    )?;
    Ok(true)
}

/// The editions a site's tags name. Not uncensored: E-Hentai tags every gallery without
/// censoring so, originals included; an uncensored release says so in its title.
fn editions_in_tags<'a>(tags: impl Iterator<Item = &'a str>) -> Vec<&'static str> {
    let text: Vec<&str> = tags.collect();
    editions_in(&text.join(" | "))
        .into_iter()
        .filter(|e| *e != "uncensored")
        .collect()
}

fn union(mut a: Vec<&'static str>, b: Vec<&'static str>) -> Vec<&'static str> {
    for e in b {
        if !a.contains(&e) {
            a.push(e);
        }
    }
    a.sort_unstable();
    a
}

/// What a result of another edition than the local name's keeps of its score.
pub const EDITION_FACTOR: f64 = 0.5;

/// Languages offered for the accepted-languages list (the site's own names).
pub const LANGUAGES: &[&str] = &[
    "english",
    "japanese",
    "chinese",
    "korean",
    "spanish",
    "french",
    "german",
    "russian",
    "italian",
    "portuguese",
    "thai",
    "vietnamese",
    "indonesian",
    "polish",
];

/// The languages results are accepted in when the folder name names none (empty: any).
pub fn accepted_languages(conn: &Connection) -> Vec<String> {
    pandeh_core::db::get_setting(conn, "lookup_languages")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn set_accepted_languages(conn: &Connection, languages: &[String]) -> Result<()> {
    pandeh_core::db::set_setting(conn, "lookup_languages", &languages.join(","))?;
    Ok(())
}

/// Whether a result may be this gallery, by language. A folder name that names a
/// language decides alone; otherwise the accepted list does, if there is one. A
/// result naming no language counts as Japanese: that is what an untagged gallery is.
fn language_ok(local: &Bracketed, c: &Candidate, accepted: &[String]) -> bool {
    let theirs = Bracketed::of_candidate(c);
    if local.language.is_some() {
        return !local.other_language(&theirs);
    }
    accepted.is_empty()
        || accepted
            .iter()
            .any(|a| *a == theirs.language.as_deref().unwrap_or("japanese"))
}

/// Language tags that say how, not which.
const NOT_LANGUAGES: &[&str] = &["translated", "rewrite", "speechless", "text cleaned"];

impl Bracketed {
    fn from_tags<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let mut out = Bracketed::default();
        for (ns, name) in tags {
            let name = name.trim().to_lowercase();
            match ns {
                "language" if !NOT_LANGUAGES.contains(&name.as_str()) => {
                    out.language.get_or_insert(name);
                }
                "artist" | "group" if !name.is_empty() && !out.makers.contains(&name) => {
                    out.makers.push(name)
                }
                _ => {}
            }
        }
        out
    }

    /// From a folder name or a listed title: "(C99) [Circle (Artist)] Title [English]".
    pub fn of(name: &str) -> Self {
        let parsed = meta::parse_folder_name(name);
        let mut b = Self::from_tags(parsed.tags.iter().map(|(ns, n)| (ns.as_str(), n.as_str())));
        b.editions = union(Vec::new(), editions_in(name));
        b
    }

    /// From a site's metadata: its tags when it has them, its title otherwise.
    pub(crate) fn of_metadata(m: &Metadata) -> Self {
        let tagged = Self::from_tags(m.tags.iter().map(|(ns, n)| (ns.as_str(), n.as_str())));
        let titled = Self::of(&m.title);
        // Makers from both: the site's artist tag can be romanized differently from the
        // name in its own title (and the folder name), "kwsmi" for "[Kawasemi]".
        let mut makers = tagged.makers;
        for m in titled.makers {
            if !makers.contains(&m) {
                makers.push(m);
            }
        }
        let editions = union(
            titled.editions,
            editions_in_tags(m.tags.iter().map(|(_, n)| n.as_str())),
        );
        Bracketed {
            language: tagged.language.or(titled.language),
            makers,
            editions,
        }
    }

    fn of_candidate(c: &Candidate) -> Self {
        let mut b = match &c.listing {
            Some(l) => Self::of_metadata(l),
            None => Self::of(&c.title),
        };
        // A site with one language (HentaiNexus) leaves it out of its titles.
        if b.language.is_none() {
            b.language = recognize(&c.url)
                .and_then(|(p, _)| p.only_language())
                .map(str::to_string);
        }
        b
    }

    /// Both name a language, and they differ.
    pub fn other_language(&self, other: &Bracketed) -> bool {
        matches!((&self.language, &other.language), (Some(a), Some(b)) if a != b)
    }

    /// 1.0 when nothing contradicts the local name; less for another language
    /// (a Thai or Chinese translation of an [English] gallery), another edition (a
    /// decensored or colorized one of an original, or the other way round) or other makers.
    pub fn agreement(&self, other: &Bracketed) -> f64 {
        let mut f = 1.0;
        // Another release: never matched by itself, left for review (0.5 of a perfect title).
        if self.editions != other.editions {
            f *= EDITION_FACTOR;
        }
        match (&self.language, &other.language) {
            (Some(a), Some(b)) if a != b => f *= 0.4,
            // A translation was named but the result names no language: probably the Japanese original.
            (Some(a), None) if a != "japanese" => f *= 0.8,
            _ => {}
        }
        // Names in other scripts are not compared: the site romanizes them.
        let latin = |v: &[String]| !v.is_empty() && v.iter().all(|m| m.is_ascii());
        if latin(&self.makers) && latin(&other.makers) {
            // Spaces and punctuation aside: "Maxwell Quinn" is the site's "maxwellquinn".
            let key = |m: &String| normalize_words(&m.to_lowercase()).replace(' ', "");
            if !self
                .makers
                .iter()
                .any(|a| other.makers.iter().any(|b| key(a) == key(b)))
            {
                f *= 0.7;
            }
        }
        f
    }
}

pub(crate) fn normalize_words(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lowercase letters and digits only, single spaces: what titles are compared on.
pub fn normalize_title(s: &str) -> String {
    let title = meta::parse_folder_name(s).title.unwrap_or_default();
    plain(&title)
}

/// A candidate in the user's own favorites is very likely the copy they have: once
/// its title is close enough to be the same gallery (FAVORITE_MIN), it closes half
/// the gap to a certain match (title 0.75 → 0.875). Only with the same page count
/// (or one not known yet): a favorite with more pages on the site is a newer version
/// than the copy here, left for the version walk or review as before. A favorite
/// with a wrong title gains nothing.
pub fn favorite_boost(confidence: f64, title: f64, favorite: bool, same_pages: bool) -> f64 {
    if favorite && same_pages && title >= FAVORITE_MIN {
        confidence + (1.0 - confidence) * FAVORITE_PULL
    } else {
        confidence
    }
}
const FAVORITE_MIN: f64 = 0.6;
const FAVORITE_PULL: f64 = 0.5;

/// A candidate the site found by the local cover's file fingerprint shows the same
/// cover image (or one its similarity scan finds alike). Weight, not proof: covers
/// change between uploads and updates (image sets reordered, pages added in front),
/// so with the same page count and a title already mostly right (0.6 and up) it
/// closes 35% of the gap to a certain match (0.77 → 85%). Versions and translations
/// can share a cover, so a differing page count gains nothing.
pub fn cover_boost(confidence: f64, title: f64, cover_match: bool, same_pages: bool) -> f64 {
    if cover_match && same_pages && title >= COVER_MIN {
        confidence + (1.0 - confidence) * COVER_PULL
    } else {
        confidence
    }
}
const COVER_MIN: f64 = 0.6;
const COVER_PULL: f64 = 0.35;

/// How sure a candidate is: title likeness, page count (when the results page shows
/// it), and what vouches for it (the user's favorites, the same cover image).
pub fn candidate_confidence(c: &Candidate, local_pages: i64) -> f64 {
    let (base, same) = match &c.listing {
        Some(l) => (
            c.score * page_factor(l.pages, local_pages) * repost_factor(l),
            l.pages == local_pages,
        ),
        None => (c.score, true),
    };
    cover_boost(
        favorite_boost(base, c.score, c.favorite, same),
        c.score,
        c.cover_match,
        same,
    )
}

/// Whether the site tagged this gallery "already uploaded": it had the same one before.
pub fn is_repost(m: &Metadata) -> bool {
    m.tags
        .iter()
        .any(|(_, name)| name.replace('_', " ") == "already uploaded")
}

/// What a gallery tagged "already uploaded" keeps of its weight. Of two that fit alike the
/// other upload comes first, but a copy here can be of a repost: with the same title and page
/// count one alone still stands above the usual automatic-accept line.
fn repost_factor(m: &Metadata) -> f64 {
    if is_repost(m) {
        REPOST_KEEPS
    } else {
        1.0
    }
}
const REPOST_KEEPS: f64 = 0.9;

/// How much a page count difference costs a match. The same count: nothing. More
/// pages on the site: most likely a newer version of the gallery (an ongoing one,
/// updated since), 20%, which keeps even an exact title below the automatic-accept
/// line, for review. Fewer pages on the site: half.
pub fn page_factor(site_pages: i64, local_pages: i64) -> f64 {
    if site_pages == local_pages {
        1.0
    } else if site_pages > local_pages {
        0.8
    } else {
        0.5
    }
}

/// Below this title similarity a candidate is not worth anyone's time.
/// The matching's version, kept with every decision in the lookup statistics so a
/// change can be compared with what came before. Raise it whenever scoring changes
/// (title_score, page_factor, the makers' agreement, thresholds or search words), and
/// FINDS_MORE with it when it can find what was missed before.
///
/// 2: candidates in the user's favorites score higher (favorite_boost).
///
/// 3: a gallery the title search is unsure of, or finds nothing for, is searched by its
/// cover's file fingerprint, which adds weight (cover_boost).
///
/// 4: when the first two title searches find nothing, a last one by the longest title words
/// (of the English half, when the name has romaji and English halves).
///
/// 5: a result tagged "already uploaded" weighs less (repost_factor).
pub const MATCHER: i64 = 5;

/// The last matching that can find a gallery an older one gave up on: those are offered to
/// be searched again (`older_matching_count`), which costs the site a search each.
pub const FINDS_MORE: i64 = 4;

/// A statistics event made by this matching.
fn event<'a>(at: i64, gallery_id: i64, site: &'a str, kind: &'a str) -> stats::Event<'a> {
    stats::Event {
        at,
        gallery_id,
        site,
        kind,
        matcher: MATCHER,
        ..Default::default()
    }
}

/// The lookup decided on its own: counted in the statistics.
#[allow(clippy::too_many_arguments)]
fn outcome(
    conn: &Connection,
    at: i64,
    gallery: i64,
    site: &str,
    kind: &str,
    detail: &str,
    confidence: f64,
    remote: Option<(&str, i64)>,
) -> Result<()> {
    let (remote_title, remote_pages) = remote.unwrap_or(("", 0));
    stats::record(
        conn,
        &stats::Event {
            detail,
            confidence,
            remote_title,
            remote_pages,
            ..event(at, gallery, site, kind)
        },
    )
}

/// A verdict in review, counted against the review it settles (its confidence, and the
/// top pick unless `chosen` names another). Call before the review is changed.
fn verdict(
    conn: &Connection,
    at: i64,
    gallery: i64,
    site: &str,
    kind: &str,
    rank: Option<i64>,
    chosen: Option<(&str, i64)>,
) -> Result<()> {
    let row: Option<(f64, String)> = conn
        .query_row("SELECT confidence, remote FROM lookup_queue WHERE gallery_id=?1 AND site=?2 AND state='review'", params![gallery, site], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((confidence, remote)) = row else {
        return Ok(());
    };
    let v: Value = serde_json::from_str(&remote).unwrap_or(Value::Null);
    let top = v["candidates"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(candidate_from);
    let top_pages = top
        .as_ref()
        .and_then(|c| c.listing.as_ref().map(|l| l.pages))
        .or_else(|| v["metadata"]["pages"].as_i64())
        .unwrap_or(0);
    let top = top.map(|c| c.title).unwrap_or_default();
    let (remote_title, remote_pages) = chosen.unwrap_or((top.as_str(), top_pages));
    stats::record(
        conn,
        &stats::Event {
            confidence,
            rank,
            remote_title,
            remote_pages,
            ..event(at, gallery, site, kind)
        },
    )
}

const MIN_SCORE: f64 = 0.3;
/// Marks a pending gallery whose exact search had no hits.
const LOOSE: &str = "loose";
/// Marks a pending gallery whose looser search had no hits either: its longest title words next.
const LONGEST: &str = "longest words";
/// Marks a pending gallery whose favorites search found nothing good: the whole site is next.
const FAVORITES_SEARCHED: &str = "favorites searched";
/// A pending gallery's saved title results, waiting for the cover check.
const COVER_CHECK: &str = "cover_check";
/// A gallery taken out of review to be searched by the AI check's words: those left to
/// search, what they found so far, and its review as it was (see `queue_ai_searches`).
const AI_SEARCH: &str = "ai_search";
/// Such a row, in SQL: the key comes first in what is kept.
const IS_AI_SEARCH: &str = "remote LIKE '{\"ai_search\"%'";
/// Below this title similarity a favorites result is not taken; the whole site is searched instead.
const FAVORITES_MIN: f64 = 0.6;

/// Where the lookup searches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchIn {
    Site,
    /// The user's favorites, then the whole site for what is not there.
    FavoritesFirst,
    FavoritesOnly,
}

pub fn search_in(conn: &Connection) -> SearchIn {
    match pandeh_core::db::get_setting(conn, "lookup_search_in").as_deref() {
        Some("favorites first") => SearchIn::FavoritesFirst,
        Some("favorites only") => SearchIn::FavoritesOnly,
        _ => SearchIn::Site,
    }
}

/// Search each gallery by its cover's file fingerprint before its title (on unless turned off).
pub fn cover_search(conn: &Connection) -> bool {
    pandeh_core::db::get_setting(conn, "lookup_cover_search").as_deref() != Some("0")
}

pub fn set_cover_search(conn: &Connection, on: bool) -> Result<()> {
    pandeh_core::db::set_setting(conn, "lookup_cover_search", if on { "1" } else { "0" })?;
    Ok(())
}

/// Marks a pending gallery nothing was found for by its title (or cover): its maker's name is searched next.
const MAKER: &str = "maker search";
/// The detail lookup statistics keep for what the maker search decided.
pub const MAKER_DETAIL: &str = stats::MAKER;

/// A trial (off unless turned on): before a gallery is settled as not found, search for
/// its maker's name alone, where the site can, and judge that maker's galleries by title
/// and page count. Counted apart in the lookup statistics (detail "maker").
pub fn maker_search(conn: &Connection) -> bool {
    pandeh_core::db::get_setting(conn, "lookup_maker_search").as_deref() == Some("1")
}

pub fn set_maker_search(conn: &Connection, on: bool) -> Result<()> {
    pandeh_core::db::set_setting(conn, "lookup_maker_search", if on { "1" } else { "0" })?;
    Ok(())
}

/// The name searched for by the maker search: the artist the folder name gives, or the
/// circle when it gives none ("[Circle (Artist)]" searches "Artist"; "[Name]" searches "Name").
pub fn maker_name(local: &str) -> Option<String> {
    let tags = meta::parse_folder_name(local).tags;
    let of = |ns: &str| {
        tags.iter()
            .find(|(n, v)| n == ns && v.trim().chars().count() >= 2)
            .map(|(_, v)| v.trim().to_string())
    };
    of("artist").or_else(|| of("group"))
}

pub fn set_search_in(conn: &Connection, scope: SearchIn) -> Result<()> {
    let v = match scope {
        SearchIn::Site => "site",
        SearchIn::FavoritesFirst => "favorites first",
        SearchIn::FavoritesOnly => "favorites only",
    };
    pandeh_core::db::set_setting(conn, "lookup_search_in", v)?;
    Ok(())
}

/// Longest exact phrase searched for, in characters.
const PHRASE_MAX: usize = 80;
/// Words in the looser second search.
const LOOSE_WORDS: usize = 6;

/// Words to search for, searched unquoted so each can match a tag as well as
/// the title. The first search is the circle and artist from the brackets plus
/// the title ("[Circle (Artist)] Title" searches "circle artist title"); the
/// second, only if that finds nothing, the first few title words alone (artist
/// names are romanized differently at times). A name cut off by a length limit
/// usually ends in half a word, so with four or more title words the last is
/// left out; long titles are cut at a word boundary.
/// The last title search, when the first two found nothing: the three longest title words
/// (three letters or more), plus any numbers, in their order. A spelling that differs from
/// the site's (a particle romanized "ha" for "wa", a circle's other reading) is most often
/// in a short word; long words are the likeliest to be spelled as the site has them.
pub fn longest_words(local: &str) -> Vec<String> {
    let number = |w: &str| w.bytes().all(|b| b.is_ascii_digit());
    let words_of = |s: &str| -> Vec<String> {
        normalize_words(&plain(s))
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    // "Romaji | English" (in a file name "|" is often three spaces or " _ "): the English
    // half, as the site spells it more surely than a romanization.
    // Split on the name as it is: reading the title collapses the spaces.
    let title_of = |s: &str| meta::parse_folder_name(s).title.unwrap_or_default();
    let halves: Vec<&str> = local
        .split(['|', '｜'])
        .flat_map(|h| h.split("   "))
        .flat_map(|h| h.split(" _ "))
        .filter(|h| !h.trim().is_empty())
        .collect();
    let last = halves.last().map(|h| words_of(&title_of(h))).filter(|w| {
        halves.len() > 1
            && w.iter()
                .filter(|w| !number(w) && w.chars().count() >= 3)
                .count()
                >= 2
    });
    let words = last.unwrap_or_else(|| words_of(&title_of(local)));
    let mut long: Vec<usize> = (0..words.len())
        .filter(|&i| !number(&words[i]) && words[i].chars().count() >= 3)
        .collect();
    long.sort_by_key(|&i| (std::cmp::Reverse(words[i].chars().count()), i));
    long.truncate(3);
    let mut keep: Vec<usize> = long
        .into_iter()
        .chain((0..words.len()).filter(|&i| number(&words[i])))
        .collect();
    keep.sort_unstable();
    keep.dedup();
    keep.into_iter().map(|i| words[i].clone()).collect()
}

pub fn search_words(local: &str, first: bool) -> Vec<String> {
    let split = |s: &str| -> Vec<String> {
        normalize_words(&s.to_lowercase())
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let mut title = split(&normalize_title(local));
    if title.len() >= 4 {
        title.pop();
    }
    if !first {
        title.truncate(LOOSE_WORDS);
        return title;
    }
    let mut words: Vec<String> = Vec::new();
    for m in Bracketed::of(local).makers {
        for w in split(&m) {
            if !words.contains(&w) {
                words.push(w);
            }
        }
    }
    words.extend(title);
    let mut out = Vec::new();
    let mut len = 0;
    for w in words {
        let add = w.chars().count() + !out.is_empty() as usize;
        if !out.is_empty() && len + add > PHRASE_MAX {
            break;
        }
        len += add;
        out.push(w);
    }
    out
}

/// Chinese, Japanese and Korean titles cannot be compared with the site's romanized
/// title, only with its original-language one, which arrives with the metadata.
fn cjk(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_alphabetic() && !c.is_ascii() && (c as u32) >= 0x2E80)
}

/// The site's best title for this local name: (score, title), the
/// original-language title when it is the closer one.
fn best_title(local: &str, m: &Metadata) -> (f64, String) {
    let en = title_score(local, &m.title);
    let jp = if m.title_jpn.is_empty() {
        0.0
    } else {
        title_score(local, &m.title_jpn)
    };
    if jp > en {
        (jp, m.title_jpn.clone())
    } else {
        (en, m.title.clone())
    }
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push(
                (prev[j] + (ca != cb) as usize)
                    .min(prev[j + 1] + 1)
                    .min(cur[j] + 1),
            );
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Letters and digits only, lowercased, single spaces (a bare title, no brackets parsed).
fn plain(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                ' '
            }
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Two normalized titles compared as wholes: equal, one a prefix of the other
/// (a name cut off by the download), else by edit distance.
fn whole_score(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if long.starts_with(short) && short.chars().count() >= 10 {
        return 0.92;
    }
    let (ca, cb): (Vec<char>, Vec<char>) =
        (a.chars().take(160).collect(), b.chars().take(160).collect());
    1.0 - edit_distance(&ca, &cb) as f64 / ca.len().max(cb.len()) as f64
}

/// The share of the local title's words found in the remote title, in order: a
/// name with words cut out to fit a length limit (the romaji left out, say) still
/// has all of its words there. The last word may be cut off halfway. Only for
/// titles of three words or more, so short ones do not match everything.
fn words_in_order(local: &str, remote: &str) -> f64 {
    let a: Vec<&str> = local.split(' ').filter(|w| !w.is_empty()).collect();
    let b: Vec<&str> = remote.split(' ').filter(|w| !w.is_empty()).collect();
    if a.len() < 3 || local.chars().count() < 12 {
        return 0.0;
    }
    let mut found = 0;
    let mut j = 0;
    for (i, w) in a.iter().enumerate() {
        let last = i + 1 == a.len();
        match b[j..]
            .iter()
            .position(|r| r == w || (last && w.len() >= 2 && r.starts_with(w)))
        {
            Some(k) => {
                found += 1;
                j += k + 1;
            }
            // A number is a volume or chapter: another one is another gallery.
            None if w.bytes().any(|c| c.is_ascii_digit()) => return 0.0,
            None => {}
        }
    }
    found as f64 / a.len() as f64
}

/// Title similarity, 0 to 1.
/// - Equal titles 1; one a prefix of the other (cut off at the end) 0.92.
/// - "Romaji | English" on the site: either half alone counts as the whole title (a
///   little below an exact match), since names are often shortened to one half.
/// - Every word of the local title found in order in the site's (words cut out of
///   the middle): about 0.8. That ranks it high but leaves it for review, since a
///   longer title can contain a shorter one ("Title" in "Title 2").
/// - Otherwise by edit distance.
///
/// A number in the local title that the site's lacks (another volume or chapter) costs 30%.
pub fn title_score(local: &str, remote: &str) -> f64 {
    let (a, b) = (normalize_title(local), normalize_title(remote));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let mut score = whole_score(&a, &b);
    let remote_title = meta::parse_folder_name(remote).title.unwrap_or_default();
    let halves: Vec<String> = remote_title
        .split(['|', '｜'])
        .map(plain)
        .filter(|h| !h.is_empty())
        .collect();
    if halves.len() > 1 {
        for h in &halves {
            score = score.max(whole_score(&a, h) * 0.97);
        }
    }
    let covered = words_in_order(&a, &b);
    if covered >= 0.85 {
        score = score.max(0.6 + 0.2 * covered);
    }
    // A number of ours the site's title lacks (a volume, a chapter) is most likely another gallery.
    let numbers = |s: &str| -> Vec<String> {
        s.split(' ')
            .filter(|w| w.bytes().all(|c| c.is_ascii_digit()) && !w.is_empty())
            .map(|w| w.trim_start_matches('0').to_string())
            .collect()
    };
    let theirs = numbers(&b);
    if numbers(&a).iter().any(|n| !theirs.contains(n)) {
        score *= 0.7;
    }
    score
}

fn candidate_json(c: &Candidate) -> Value {
    let mut v = json!({"id": c.id, "token": c.token, "title": c.title, "url": c.url, "score": c.score, "favorite": c.favorite, "cover_match": c.cover_match, "favcat": c.favcat});
    if let Some(l) = &c.listing {
        v["listing"] = metadata_json(l);
    }
    v
}

fn candidate_from(v: &Value) -> Option<Candidate> {
    Some(Candidate {
        id: v["id"].as_str()?.to_string(),
        token: v["token"].as_str()?.to_string(),
        title: v["title"].as_str()?.to_string(),
        url: v["url"].as_str()?.to_string(),
        score: v["score"].as_f64().unwrap_or(0.0),
        listing: metadata_from(&v["listing"]),
        favorite: v["favorite"].as_bool().unwrap_or(false),
        cover_match: v["cover_match"].as_bool().unwrap_or(false),
        favcat: v["favcat"].as_str().unwrap_or("").to_string(),
    })
}

/// Queue galleries for lookup on the first of `sites`; each later site takes
/// over, in order, for galleries the one before it found nothing for. Ones
/// already queued, or already carrying a source URL, are skipped.
pub fn enqueue(conn: &Connection, sites: &[&str], galleries: &[i64], now_ms: i64) -> Result<usize> {
    let Some((first, rest)) = sites.split_first() else {
        return Ok(0);
    };
    let mut n = 0;
    let mut st = conn.prepare_cached(
        "INSERT OR IGNORE INTO lookup_queue(gallery_id, site, then_sites, queued_at, updated_at)
         SELECT id, ?2, ?3, ?4, ?4 FROM galleries WHERE id=?1 AND source_url IS NULL
           AND NOT EXISTS (SELECT 1 FROM lookup_queue WHERE gallery_id=?1 AND state IN ('pending', 'identified', 'review'))",
    )?;
    let then = rest.join(",");
    for g in galleries {
        n += st.execute(params![g, first, then, now_ms])?;
    }
    Ok(n)
}

/// Set once HDoujin's links have been taken off (see `leave_hdoujin`).
const HDOUJIN_LEFT: &str = "hdoujin_links_left";

/// What [`leave_hdoujin`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeftHdoujin {
    /// Galleries whose HDoujin link was taken off.
    pub unlinked: usize,
    /// Of those, the ones with no other link, now waiting to be searched.
    pub queued: usize,
}

/// The HDoujin links still to be taken off, by gallery: none once that is done.
pub fn hdoujin_links(conn: &Connection) -> Result<Vec<(i64, String)>> {
    if pandeh_core::db::get_setting(conn, HDOUJIN_LEFT).is_some() {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare(
        "SELECT gallery_id, url FROM gallery_sources
          WHERE url LIKE '%://hdoujin.org/%' OR url LIKE '%://www.hdoujin.org/%' ORDER BY gallery_id",
    )?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

/// HDoujin became part of Koakuma, and its links lead nowhere: they are taken off, and
/// galleries with no other link are searched for on `sites` (see `enqueue`). Their tags stay
/// until a match brings its own. Once only, as one entry in the History: undone, it stays
/// undone. With no site to search nothing is done yet, so that no link goes for nothing.
pub fn leave_hdoujin(conn: &Connection, sites: &[&str], now_ms: i64) -> Result<LeftHdoujin> {
    let mut out = LeftHdoujin::default();
    if sites.is_empty() {
        return Ok(out);
    }
    let links = hdoujin_links(conn)?;
    if links.is_empty() {
        return Ok(out);
    }
    let mut ids: Vec<i64> = links.iter().map(|(g, _)| *g).collect();
    ids.dedup();
    let summary = format!(
        "HDoujin links taken off, to be found on another site: {}",
        pandeh_core::history::what(conn, &ids)
    );
    let steps = pandeh_core::history::change_steps(
        conn,
        "lookup",
        &summary,
        &ids,
        &ids,
        |conn, gallery| {
            for (_, url) in links.iter().filter(|(g, _)| g == gallery) {
                pandeh_core::db::remove_source(conn, *gallery, url)?;
            }
            let linked: bool = conn.query_row(
                "SELECT source_url IS NOT NULL FROM galleries WHERE id=?1",
                [gallery],
                |r| r.get(0),
            )?;
            if !linked {
                // Searches settled before (by the link, or with nothing found) are made again.
                conn.execute(
                    "DELETE FROM lookup_queue WHERE gallery_id=?1 AND state IN ('done', 'none', 'failed')",
                    [gallery],
                )?;
                out.queued += enqueue(conn, sites, &[*gallery], now_ms)?;
            }
            out.unlinked += 1;
            Ok(())
        },
    )?;
    if steps.failed == 0 {
        pandeh_core::db::set_setting(conn, HDOUJIN_LEFT, "1")?;
    }
    Ok(out)
}

/// Why galleries offered to the queue were or were not queued (see `enqueue`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queued {
    pub queued: usize,
    /// Already linked to a source page.
    pub linked: usize,
    /// Already waiting in the lookup, or waiting for review.
    pub waiting: usize,
    /// Searched on the first site before (matched, not found or failed): not searched again.
    pub searched: usize,
}

impl Queued {
    /// "Queued 12 galleries (30 already linked, 8 searched before, 3 waiting or in review)."
    pub fn message(&self) -> String {
        let mut why: Vec<String> = Vec::new();
        if self.linked > 0 {
            why.push(format!("{} already linked", self.linked));
        }
        if self.searched > 0 {
            why.push(format!("{} searched before", self.searched));
        }
        if self.waiting > 0 {
            why.push(format!("{} waiting or in review", self.waiting));
        }
        let noun = if self.queued == 1 {
            "gallery"
        } else {
            "galleries"
        };
        if why.is_empty() {
            format!("Queued {} {noun}.", self.queued)
        } else {
            format!("Queued {} {noun} ({}).", self.queued, why.join(", "))
        }
    }
}

/// `enqueue`, saying for each gallery not queued why not.
pub fn enqueue_counted(
    conn: &Connection,
    sites: &[&str],
    galleries: &[i64],
    now_ms: i64,
) -> Result<Queued> {
    let Some(first) = sites.first() else {
        return Ok(Queued::default());
    };
    let mut out = Queued::default();
    pandeh_core::db::in_steps(conn, galleries, |conn, g| {
        let (linked, waiting, searched): (bool, bool, bool) = conn.query_row(
            "SELECT source_url IS NOT NULL,
                    EXISTS (SELECT 1 FROM lookup_queue WHERE gallery_id=?1 AND state IN ('pending', 'identified', 'review')),
                    EXISTS (SELECT 1 FROM lookup_queue WHERE gallery_id=?1 AND site=?2)
               FROM galleries WHERE id=?1",
            params![g, first],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if linked {
            out.linked += 1;
        } else if waiting {
            out.waiting += 1;
        } else if searched {
            out.searched += 1;
        } else {
            out.queued += enqueue(conn, sites, &[*g], now_ms)?;
        }
        Ok(())
    })?;
    Ok(out)
}

/// The sites to search, in order: the enabled sites as the user ordered them,
/// except that a site covered by another enabled site that can run (signed in)
/// is left out, and the covering site takes its place in line.
pub fn search_chain(
    enabled: &[&'static dyn Provider],
    can_run: impl Fn(&dyn Provider) -> bool,
) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for p in enabled {
        let cover = enabled
            .iter()
            .find(|c| c.site() != p.site() && c.covers().contains(&p.site()) && can_run(**c));
        let site = cover.map_or(p.site(), |c| c.site());
        if !out.contains(&site) {
            out.push(site);
        }
    }
    out
}

/// Give a waiting gallery's row another site and line. Only while it still waits: the lookup
/// may have got to it since the list was read.
const MOVE_WAITING: &str = "UPDATE lookup_queue SET site=?3, then_sites=?4 WHERE gallery_id=?1 AND site=?2 AND state='pending'";

/// Galleries still waiting on `from` move to `to` (a site that covers it), keeping
/// their place in line. Returns how many moved.
pub fn hand_over_waiting(conn: &Connection, from: &str, to: &str) -> Result<usize> {
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare(
            &format!("SELECT gallery_id, then_sites FROM lookup_queue q WHERE site=?1 AND state='pending' AND NOT {IS_AI_SEARCH}
               AND NOT EXISTS (SELECT 1 FROM lookup_queue o WHERE o.gallery_id=q.gallery_id AND o.site=?2)"),
        )?;
        let r = st.query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?)))?;
        r.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let mut moved = 0;
    pandeh_core::db::in_steps(conn, &rows, |conn, (g, then)| {
        let then: Vec<&str> = then
            .split(',')
            .filter(|s| !s.is_empty() && *s != to)
            .collect();
        moved +=
            conn.prepare_cached(MOVE_WAITING)?
                .execute(params![g, from, to, then.join(",")])?;
        Ok(())
    })?;
    Ok(moved)
}

/// Searches waiting on `off`, a site that can't search now (turned off, or not signed
/// in), move to the first site of `chain` (the sites that can, in order) not yet tried
/// for that gallery, keeping their place in line; the rest of the chain follows, and
/// `off` comes last, so a gallery none of them finds waits for it again. Returns how
/// many moved.
pub fn hand_over_from_off(conn: &Connection, off: &str, chain: &[&str]) -> Result<usize> {
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare(&format!("SELECT gallery_id, then_sites FROM lookup_queue WHERE site=?1 AND state='pending' AND NOT {IS_AI_SEARCH}"))?;
        let r = st.query_map([off], |r| Ok((r.get(0)?, r.get(1)?)))?;
        r.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let mut tried = conn.prepare_cached("SELECT site FROM lookup_queue WHERE gallery_id=?1")?;
    let mut moved = 0;
    pandeh_core::db::in_steps(conn, &rows, |conn, (g, then)| {
        let here: Vec<String> = tried
            .query_map([g], |r| r.get(0))?
            .collect::<pandeh_core::rusqlite::Result<_>>()?;
        let mut line: Vec<&str> = chain
            .iter()
            .copied()
            .filter(|s| *s != off && !here.iter().any(|h| h == s))
            .collect();
        if line.is_empty() {
            return Ok(());
        }
        let next = line.remove(0);
        for s in then
            .split(',')
            .filter(|s| !s.is_empty() && *s != next && *s != off)
        {
            if !line.contains(&s) {
                line.push(s);
            }
        }
        line.push(off);
        moved +=
            conn.prepare_cached(MOVE_WAITING)?
                .execute(params![g, off, next, line.join(",")])?;
        Ok(())
    })?;
    Ok(moved)
}

/// Waiting searches follow the sites' order now (`chain`, the sites that search): each
/// gallery's sites still to try (where it waits, and those after) are put in that order,
/// sites not in it (turned off) last as they were. Returns how many changed.
pub fn reorder_waiting(conn: &Connection, chain: &[&str]) -> Result<usize> {
    let rows: Vec<(i64, String, String)> = {
        let mut st = conn.prepare(&format!("SELECT gallery_id, site, then_sites FROM lookup_queue WHERE state='pending' AND NOT {IS_AI_SEARCH}"))?;
        let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        r.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let mut others =
        conn.prepare_cached("SELECT site FROM lookup_queue WHERE gallery_id=?1 AND site<>?2")?;
    let rank = |s: &str| chain.iter().position(|c| *c == s).unwrap_or(chain.len());
    let mut changed = 0;
    pandeh_core::db::in_steps(conn, &rows, |conn, (g, site, then)| {
        let taken: Vec<String> = others
            .query_map(params![g, site], |r| r.get(0))?
            .collect::<pandeh_core::rusqlite::Result<_>>()?;
        let mut line: Vec<&str> = std::iter::once(site.as_str())
            .chain(then.split(','))
            .filter(|s| !s.is_empty())
            .collect();
        line.dedup();
        // A site with a row of its own for this gallery (tried already) can't take its place.
        let mut order = line.clone();
        order.sort_by_key(|s| rank(s));
        if order == line || taken.iter().any(|t| t == order[0]) {
            return Ok(());
        }
        changed += conn.prepare_cached(MOVE_WAITING)?.execute(params![
            g,
            site,
            order[0],
            order[1..].join(",")
        ])?;
        Ok(())
    })?;
    Ok(changed)
}

/// Galleries `from` found nothing for, never tried on `to` and still unlinked.
pub fn not_found_elsewhere(conn: &Connection, from: &str, to: &str) -> Result<Vec<i64>> {
    let mut st = conn.prepare(
        "SELECT q.gallery_id FROM lookup_queue q JOIN galleries g ON g.id=q.gallery_id
          WHERE q.site=?1 AND q.state='none' AND g.source_url IS NULL
            AND NOT EXISTS (SELECT 1 FROM lookup_queue o WHERE o.gallery_id=q.gallery_id AND o.site=?2)",
    )?;
    let r = st.query_map(params![from, to], |r| r.get(0))?;
    Ok(r.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

/// Search `to` for galleries `from` found nothing for.
pub fn retry_not_found(conn: &Connection, from: &str, to: &str, now_ms: i64) -> Result<usize> {
    let ids = not_found_elsewhere(conn, from, to)?;
    let mut n = 0;
    pandeh_core::db::in_steps(conn, &ids, |conn, g| {
        n += conn
            .prepare_cached("INSERT OR IGNORE INTO lookup_queue(gallery_id, site, then_sites, queued_at, updated_at) VALUES (?1, ?2, '', ?3, ?3)")?
            .execute(params![g, to, now_ms])?;
        Ok(())
    })?;
    Ok(n)
}

/// This site found nothing: record that, and hand the gallery to the next site in line.
fn not_found(
    conn: &Connection,
    gallery: i64,
    site: &str,
    confidence: f64,
    now_ms: i64,
) -> Result<()> {
    not_found_as(conn, gallery, site, confidence, now_ms, "")
}

/// `not_found`, counted with a detail (the maker search's).
fn not_found_as(
    conn: &Connection,
    gallery: i64,
    site: &str,
    confidence: f64,
    now_ms: i64,
    detail: &str,
) -> Result<()> {
    outcome(
        conn,
        now_ms,
        gallery,
        site,
        stats::NONE,
        detail,
        confidence,
        None,
    )?;
    pass_on(conn, gallery, site, confidence, now_ms)
}

/// Not this site's: on to the next site in line (nothing counted).
fn pass_on(
    conn: &Connection,
    gallery: i64,
    site: &str,
    confidence: f64,
    now_ms: i64,
) -> Result<()> {
    conn.execute(
        "UPDATE lookup_queue SET state='none', confidence=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?2",
        params![gallery, site, confidence, now_ms],
    )?;
    let then: String = conn
        .query_row(
            "SELECT then_sites FROM lookup_queue WHERE gallery_id=?1 AND site=?2",
            params![gallery, site],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    if let Some((next, rest)) = then
        .split_once(',')
        .or(Some((then.as_str(), "")))
        .filter(|(next, _)| !next.is_empty())
    {
        conn.execute(
            "INSERT INTO lookup_queue(gallery_id, site, then_sites, queued_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(gallery_id, site) DO UPDATE SET state='pending', remote='', confidence=0, attempts=0, detail='', then_sites=?3, updated_at=?4
             WHERE state IN ('none', 'failed')",
            params![gallery, next, rest, now_ms],
        )?;
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueStatus {
    pub pending: i64,
    pub identified: i64,
    pub review: i64,
    pub done: i64,
    pub none: i64,
    pub failed: i64,
    pub halted: Option<String>,
    pub used_today: i64,
    /// When a temporary ban ends (ms; 0: none known).
    pub banned_until: i64,
    /// Running at half speed until then, after a ban (ms; 0: not).
    pub slow_until: i64,
}

/// Queue counts for one site, with the pace state it shares with its sister sites.
pub fn status(conn: &Connection, provider: &dyn Provider) -> Result<QueueStatus> {
    let site = provider.site();
    let mut s = QueueStatus::default();
    // A gallery marked for deletion is not counted (nor listed, nor searched: see NOT_MARKED).
    let mut st = conn.prepare_cached(
        "SELECT state, COUNT(*) FROM lookup_queue q WHERE site=?1
           AND NOT EXISTS (SELECT 1 FROM delete_queue d WHERE d.gallery_id=q.gallery_id) GROUP BY state",
    )?;
    let mut rows = st.query([site])?;
    while let Some(r) = rows.next()? {
        let n: i64 = r.get(1)?;
        match r.get::<_, String>(0)?.as_str() {
            "pending" => s.pending = n,
            "identified" => s.identified = n,
            "review" => s.review = n,
            "done" => s.done = n,
            "none" => s.none = n,
            _ => s.failed = n,
        }
    }
    if let Some((halted, used, banned_until, slow_until)) = conn
        .query_row(
            "SELECT halted, used_today, banned_until, slow_until FROM lookup_sites WHERE site=?1",
            [provider.pace_key()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
    {
        s.halted = halted;
        s.used_today = used;
        s.banned_until = banned_until;
        s.slow_until = slow_until;
    }
    Ok(s)
}

/// A site's pace as set under Settings → Lookup → Pace (its own defaults where unset).
/// E-Hentai's keys keep the names they had before there were other sites.
pub fn saved_pace(conn: &Connection, provider: &dyn Provider) -> Settings {
    let pace = provider.pace_key();
    let d = provider.default_pace();
    let num = |base: &str, default: i64| {
        let key = if pace == ehentai::SITE {
            base.to_string()
        } else {
            format!("{base}:{pace}")
        };
        pandeh_core::db::get_setting(conn, &key)
            .and_then(|s| s.parse().ok())
            .unwrap_or(default)
    };
    Settings {
        search_interval_ms: num("lookup_search_ms", d.search_interval_ms),
        api_interval_ms: num("lookup_api_ms", d.api_interval_ms),
        daily_cap: num("lookup_cap", d.daily_cap),
        cap_on: num("lookup_cap_on", d.cap_on as i64) != 0,
        accept_threshold: d.accept_threshold,
    }
    .clamped()
}

/// Nearly at the day's limit (four fifths of it or more), when the limit is on: time to
/// say so, before the lookup stops for the day.
pub fn near_cap(used_today: i64, settings: &Settings) -> bool {
    settings.cap_on && used_today * 5 >= settings.daily_cap * 4
}

/// Requests made to a site outside the lookup (the browser companion asking panda.chaika.moe's
/// API about a listing's archives) count toward its day too: the site sees one visitor.
/// Returns the day's count after them.
pub fn count_requests(conn: &Connection, pace: &str, n: i64, now_ms: i64) -> Result<i64> {
    let today = now_ms.div_euclid(86_400_000);
    conn.execute(
        "INSERT OR IGNORE INTO lookup_sites(site) VALUES (?1)",
        [pace],
    )?;
    conn.execute(
        "UPDATE lookup_sites SET day=?2, used_today=0 WHERE site=?1 AND day<>?2",
        params![pace, today],
    )?;
    conn.execute(
        "UPDATE lookup_sites SET used_today=used_today+?2 WHERE site=?1",
        params![pace, n.max(0)],
    )?;
    Ok(conn.query_row(
        "SELECT used_today FROM lookup_sites WHERE site=?1",
        [pace],
        |r| r.get(0),
    )?)
}

/// Rough time to finish the queue at the configured pace, in milliseconds.
pub fn eta_ms(status: &QueueStatus, settings: &Settings, batch: usize) -> i64 {
    let fetches = (status.pending + status.identified + batch as i64 - 1) / batch as i64;
    let active = status.pending * settings.search_interval_ms + fetches * settings.api_interval_ms;
    // With a rest every so many requests.
    let active = active + (status.pending + fetches) / REST_EVERY * REST_MS;
    // The daily cap stretches a long queue over days.
    let requests = status.pending + fetches;
    let days_waiting = (requests - 1).max(0) / settings.cap();
    active.max(days_waiting * 86_400_000)
}

/// The requests of the current run and since when: said with a ban, to see how much a pace
/// gets through. A run is requests without a long break: it starts again when the site is
/// resumed, or after RUN_GAP_MS without a request (the app closed, the daily cap, nothing
/// to do), while the short rests between are part of it. A setting,
/// "<since ms> <requests> <last request ms>", per pace group.
fn run_key(pace: &str) -> String {
    format!("lookup_run:{pace}")
}

/// A break this long ends a run.
const RUN_GAP_MS: i64 = 30 * 60_000;

fn run_so_far(conn: &Connection, pace: &str, now: i64) -> Option<(i64, i64)> {
    let v = pandeh_core::db::get_setting(conn, &run_key(pace))?;
    let mut parts = v.split(' ').map(|x| x.parse::<i64>().ok());
    let (since, n) = (parts.next()??, parts.next()??);
    // Older entries have no last request: counted as a break.
    let last = parts.next().flatten().unwrap_or(0);
    (now - last < RUN_GAP_MS).then_some((since, n))
}

/// One more request in this run.
fn count_run(conn: &Connection, pace: &str, now: i64) -> Result<(i64, i64)> {
    let (since, n) = run_so_far(conn, pace, now).unwrap_or((now, 0));
    pandeh_core::db::set_setting(conn, &run_key(pace), &format!("{since} {} {now}", n + 1))?;
    Ok((since, n + 1))
}

/// "1,234 requests in 5 h 20 min".
fn run_words(since: i64, n: i64, now: i64) -> String {
    let mins = (now - since).max(0) / 60_000;
    let time = if mins >= 60 {
        format!("{} h {} min", mins / 60, mins % 60)
    } else {
        format!("{mins} min")
    };
    format!("{n} request{} in {time}", if n == 1 { "" } else { "s" })
}

/// Clear a halt after the user has dealt with the cause (e.g. waited out a ban).
pub fn resume(conn: &Connection, provider: &dyn Provider) -> Result<()> {
    let now = pandeh_core::now_ms();
    let until: i64 = conn
        .query_row(
            "SELECT banned_until FROM lookup_sites WHERE site=?1",
            [provider.pace_key()],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    anyhow::ensure!(now >= until, "the ban has not ended yet");
    // After a ban: half speed for a day.
    conn.execute(
        "UPDATE lookup_sites SET halted=NULL, backoff_ms=0, next_at=0, streak=0,
                slow_until=CASE WHEN banned_until>0 THEN ?2 ELSE slow_until END, banned_until=0 WHERE site=?1",
        params![provider.pace_key(), now + SLOW_AFTER_BAN_MS],
    )?;
    // A new run: its requests are counted from here.
    conn.execute(
        "DELETE FROM settings WHERE key=?1",
        [run_key(provider.pace_key())],
    )?;
    Ok(())
}

/// How long a ban notice says it lasts, in seconds: "The ban expires in 2 hours, 5 minutes and 0 seconds".
pub fn ban_seconds(msg: &str) -> Option<i64> {
    let rest = &msg[msg.find("expires in")? + "expires in".len()..];
    let words: Vec<&str> = rest
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty() && *w != "and")
        .collect();
    let mut total = 0;
    let mut found = false;
    for pair in words.windows(2) {
        let Ok(n) = pair[0].parse::<i64>() else {
            continue;
        };
        let unit = pair[1].trim_end_matches(['.', 's']);
        let secs = match unit {
            "day" => 86_400,
            "hour" => 3_600,
            "minute" => 60,
            "second" => 1,
            _ => continue,
        };
        total += n * secs;
        found = true;
    }
    found.then_some(total)
}

/// Forget finished and unmatched entries on every site; pending work stays.
/// Take every gallery still waiting (not yet searched, or found but not yet read) off
/// the queue. Results already in (matched, to review, not found) stay. Returns how many.
/// Galleries taken out of review to be searched by the AI check's words go back to review.
pub fn cancel_waiting(conn: &Connection) -> Result<usize> {
    let back = ai_searches_back(conn)?;
    Ok(back
        + conn.execute(
            "DELETE FROM lookup_queue WHERE state IN ('pending', 'identified')",
            [],
        )?)
}

/// A gallery in the queue, as the lookup view lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub gallery_id: i64,
    pub site: String,
    pub state: String,
    /// The folder name.
    pub title: String,
    pub pages: i64,
    pub confidence: f64,
    /// Why it failed, or how it is being handled ("chosen", "refresh").
    pub detail: String,
    pub updated_at: i64,
    pub source_url: Option<String>,
    /// The gallery's title in the library, and whether it was edited by hand (for showing it
    /// as View → Title says; `title` is the folder name the matching uses).
    pub display_title: String,
    pub title_edited: bool,
    pub title_jpn: String,
}

/// Queue entries in these states, most recently changed first.
pub fn entries(conn: &Connection, states: &[&str], limit: usize) -> Result<Vec<Entry>> {
    let marks = vec!["?"; states.len()].join(",");
    let mut st = conn.prepare(&format!(
        "SELECT q.gallery_id, q.site, q.state, g.folder_name, g.page_count, q.confidence, q.detail, q.updated_at, g.source_url, g.display_title, g.title_source<>0, g.site_title_jpn
           FROM lookup_queue q JOIN galleries g ON g.id=q.gallery_id
          WHERE q.state IN ({marks}) AND q.{NOT_MARKED} ORDER BY q.updated_at DESC, q.gallery_id LIMIT {limit}"
    ))?;
    let rows = st.query_map(
        pandeh_core::rusqlite::params_from_iter(states.iter()),
        |r| {
            Ok(Entry {
                gallery_id: r.get(0)?,
                site: r.get(1)?,
                state: r.get(2)?,
                title: r.get(3)?,
                pages: r.get(4)?,
                confidence: r.get(5)?,
                detail: r.get(6)?,
                updated_at: r.get(7)?,
                source_url: r.get(8)?,
                display_title: r.get(9)?,
                title_edited: r.get(10)?,
                title_jpn: r.get(11)?,
            })
        },
    )?;
    Ok(rows.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

/// Search a gallery again on the same site, after nothing was found or it failed.
pub fn search_again(conn: &Connection, gallery_id: i64, site: &str, now_ms: i64) -> Result<()> {
    conn.execute(
        "UPDATE lookup_queue SET state='pending', remote='', confidence=0, attempts=0, detail='', updated_at=?3
          WHERE gallery_id=?1 AND site=?2 AND state IN ('none', 'failed', 'review')",
        params![gallery_id, site, now_ms],
    )?;
    Ok(())
}

/// Search an unlinked gallery again on every site that found nothing, gave up, or is
/// waiting for review: its pages changed (doubled pages removed), so the page counts
/// the matching weighed are out of date. Returns how many searches were queued.
pub fn search_again_changed(conn: &Connection, gallery_id: i64, now_ms: i64) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE lookup_queue SET state='pending', remote='', confidence=0, attempts=0, detail='', queued_at=?2, updated_at=?2
          WHERE gallery_id=?1 AND state IN ('none', 'failed', 'review')
            AND gallery_id IN (SELECT id FROM galleries WHERE source_url IS NULL)",
        params![gallery_id, now_ms],
    )?)
}

/// Search every not-found gallery again, on the site that found nothing. Returns how many.
pub fn search_again_not_found(conn: &Connection, now_ms: i64) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE lookup_queue SET state='pending', remote='', confidence=0, attempts=0, detail='', queued_at=?1, updated_at=?1
          WHERE state='none' AND gallery_id IN (SELECT id FROM galleries WHERE source_url IS NULL)",
        [now_ms],
    )?)
}

/// Not-found and failed galleries whose last search was made by a matching older than
/// FINDS_MORE (or before searches were counted), still without a link.
const OLDER_MATCHING: &str = "state IN ('none', 'failed') AND gallery_id IN (SELECT id FROM galleries WHERE source_url IS NULL)
     AND COALESCE((SELECT e.matcher FROM lookup_events e WHERE e.gallery_id=lookup_queue.gallery_id AND e.site=lookup_queue.site
                    ORDER BY e.at DESC, e.id DESC LIMIT 1), 0) < ?1";

/// How many galleries an older matching gave up on (see `search_again_older`).
pub fn older_matching_count(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        &format!("SELECT COUNT(*) FROM lookup_queue WHERE {OLDER_MATCHING}"),
        [FINDS_MORE],
        |r| r.get(0),
    )?)
}

/// Search again every not-found or failed gallery whose last search was made by an
/// older matching, so the current one gets its turn. Returns how many.
pub fn search_again_older(conn: &Connection, now_ms: i64) -> Result<usize> {
    Ok(conn.execute(
        &format!("UPDATE lookup_queue SET state='pending', remote='', confidence=0, attempts=0, detail='', queued_at=?2, updated_at=?2 WHERE {OLDER_MATCHING}"),
        params![FINDS_MORE, now_ms],
    )?)
}

/// Take one gallery off the queue (whatever its state there); its links and tags stay.
pub fn remove_entry(conn: &Connection, gallery_id: i64, site: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM lookup_queue WHERE gallery_id=?1 AND site=?2",
        params![gallery_id, site],
    )?;
    Ok(())
}

pub fn clear_finished(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM lookup_queue WHERE state IN ('done', 'none', 'failed')",
        [],
    )?;
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum Step {
    /// One request was made.
    Searched,
    Fetched(usize),
    /// Nothing may be sent for this many milliseconds.
    Wait(i64),
    BackedOff(i64),
    /// The queue is empty.
    Idle,
    Halted(String),
    CapReached,
}

/// A gallery link (`…/g/<id>[/<key>]`) for the gallery numbered `id` on the same site,
/// without a key: where a merged gallery's link now leads.
fn moved_link(url: &str, id: &str) -> Option<String> {
    let i = url.find("/g/")?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("{}/g/{id}", &url[..i]))
}

/// The namespace of a publisher tag (HentaiNexus's Publisher, chaika's Reason).
const PUBLISHER: &str = "publisher";

/// A lower site's tags added to a gallery whose metadata comes from a higher one: only
/// those it has under no name already (in any namespace, so `tag:big breasts` does not
/// join E-Hentai's `female:big breasts`), never a category or uploader (the higher
/// site's are the truth).
fn supplement(
    conn: &Connection,
    gallery_id: i64,
    site: &str,
    tags_in: &[(String, String)],
) -> Result<()> {
    for (ns, name) in tags_in {
        if ns == "category" || ns == "uploader" || name.trim().is_empty() {
            continue;
        }
        let have: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id
              WHERE gt.gallery_id=?1 AND lower(t.name)=lower(?2) AND t.namespace NOT IN ('internal', 'favcat'))",
            params![gallery_id, name.trim()],
            |r| r.get(0),
        )?;
        if !have {
            tags::add_from_site(conn, gallery_id, ns, name, site)?;
        }
    }
    Ok(())
}

pub(crate) fn apply(
    conn: &Connection,
    gallery_id: i64,
    site: &str,
    local: &str,
    url: &str,
    m: &Metadata,
) -> Result<()> {
    // A mirror's gallery that names its original (panda.chaika.moe keeps the E-Hentai link):
    // the original is linked too, and its own metadata read (one metadata request).
    if let Some((p, c)) = m
        .origin
        .as_deref()
        .and_then(recognize)
        .filter(|(p, _)| p.site() != site)
    {
        // Linked to that gallery already (at either address): nothing new to read.
        let number = pandeh_core::chain::gallery_ids(&c.url).map(|n| n.0);
        let known = number.is_some()
            && pandeh_core::db::sources(conn, gallery_id)?
                .iter()
                .any(|(u, _)| pandeh_core::chain::gallery_ids(u).map(|n| n.0) == number);
        if !known {
            pandeh_core::db::add_source(conn, gallery_id, &c.url, p.site())?;
            let remote = Value::Array(vec![candidate_json(&c)]).to_string();
            conn.execute(
                "INSERT INTO lookup_queue(gallery_id, site, state, remote, detail, queued_at, updated_at) VALUES (?1, ?2, 'identified', ?3, 'refresh', ?4, ?4)
                 ON CONFLICT(gallery_id, site) DO UPDATE SET state='identified', remote=?3, detail='refresh', attempts=0, then_sites='', updated_at=?4",
                params![gallery_id, p.site(), remote, pandeh_core::now_ms()],
            )?;
        }
    }
    // Read again because a wrong link was taken off (see `unlink`): these take the place of
    // that site's tags here, which were partly the wrong gallery's.
    if !m.tags.is_empty() {
        let relinked: Vec<String> = conn
            .prepare_cached("SELECT site FROM lookup_queue WHERE gallery_id=?1 AND state='identified' AND detail=?2")?
            .query_map(params![gallery_id, RELINKED], |r| r.get(0))?
            .collect::<pandeh_core::rusqlite::Result<_>>()?;
        if relinked.iter().any(|s| same_family(s, site)) {
            drop_site_tags(conn, gallery_id, site)?;
        }
    }
    // Its chapters, whichever site's metadata it keeps: only the site that marks them says.
    if let Some(chapters) = &m.chapters {
        pandeh_core::chapters::set(conn, gallery_id, site, chapters, pandeh_core::now_ms())?;
    }
    // One site's metadata at a time: the highest in site order that has given some.
    // A lower one only adds its link, so tags and titles never mix.
    let owner: String = conn.query_row(
        "SELECT meta_site FROM galleries WHERE id=?1",
        [gallery_id],
        |r| r.get(0),
    )?;
    if !owner.is_empty() && site_rank(&owner) < site_rank(site) {
        pandeh_core::db::add_source(conn, gallery_id, url, site)?;
        // Except its publisher (HentaiNexus, chaika's Reason): E-Hentai has no such tag, so
        // nothing mixes.
        for (_, name) in m.tags.iter().filter(|(ns, _)| ns == PUBLISHER) {
            tags::add_from_site(conn, gallery_id, PUBLISHER, name, site)?;
        }
        // Koakuma tags the E-Hentai way, often more than E-Hentai does: the tags
        // the gallery has under no name of its own are added. The higher site stays the truth
        // for what it has (its category and uploader too).
        if site == schale::SITE {
            supplement(conn, gallery_id, site, &m.tags)?;
        }
        return Ok(());
    }
    // Taking over from a lower site: its tags go, so the two never mix (its publisher stays).
    // Koakuma's stay where they add to the new site's (see `supplement`): only their category, uploader and those the new site has under any name go.
    if !owner.is_empty() && site_rank(&owner) != site_rank(site) {
        if owner == schale::SITE && site_rank(site) < site_rank(&owner) {
            let names: Vec<String> = m.tags.iter().map(|(_, n)| n.to_lowercase()).collect();
            let theirs: Vec<(i64, String, String)> = {
                let mut st = conn.prepare("SELECT t.id, t.namespace, t.name FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND gt.source=0 AND gt.site=?2")?;
                let rows = st.query_map(params![gallery_id, owner], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
                rows.collect::<pandeh_core::rusqlite::Result<_>>()?
            };
            for (tag_id, ns, name) in theirs {
                if ns == "category" || ns == "uploader" || names.contains(&name.to_lowercase()) {
                    conn.execute(
                        "DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id=?2 AND site=?3",
                        params![gallery_id, tag_id, owner],
                    )?;
                }
            }
        } else {
            conn.execute(
                "DELETE FROM gallery_tags WHERE gallery_id=?1 AND source=0 AND site=?2 AND tag_id NOT IN (SELECT id FROM tags WHERE namespace=?3)",
                params![gallery_id, owner, PUBLISHER],
            )?;
        }
    }
    conn.execute(
        "UPDATE galleries SET meta_site=?2 WHERE id=?1",
        params![gallery_id, site],
    )?;
    // The site's average rating, as of now: whenever metadata comes in anyway, never asked for on its own.
    if let Some(r) = m.rating.filter(|r| (0.0..=5.0).contains(r)) {
        conn.execute(
            "UPDATE galleries SET site_rating=?2, site_rating_at=?3 WHERE id=?1",
            params![gallery_id, r, pandeh_core::now_ms()],
        )?;
    }
    // Its size there (the original files), for comparing with the copy here.
    if let Some(b) = m.size.filter(|b| *b > 0) {
        conn.execute(
            "UPDATE galleries SET site_size=?2 WHERE id=?1",
            params![gallery_id, b],
        )?;
    }
    for (ns, name) in &m.tags {
        tags::add_from_site(conn, gallery_id, ns, name, site)?;
    }
    if !m.category.is_empty() {
        tags::add_from_site(conn, gallery_id, "category", &m.category, site)?;
    }
    // The folder name's guesses give way to the site's namespaced tags (see the function).
    meta::drop_folder_tags_after_match(conn, Some(gallery_id))?;
    // The site's title is the original; the folder name was altered or cut off.
    // Of its two titles, the one in the same script as the folder name is used.
    let (_, site_title) = best_title(local, m);
    let title = meta::parse_folder_name(&site_title)
        .title
        .unwrap_or(site_title);
    conn.execute(
        "UPDATE galleries SET display_title=?2 WHERE id=?1 AND title_source=0 AND ?2<>''",
        params![gallery_id, title],
    )?;
    // The site's own titles, both: shown in the details, and the Japanese one by the title setting.
    conn.execute(
        "UPDATE galleries SET site_title=?2, site_title_jpn=?3 WHERE id=?1",
        params![gallery_id, m.title, m.title_jpn],
    )?;
    // The event its title starts with, for a name that never said it.
    meta::add_site_event(conn, gallery_id, &m.title, &m.title_jpn)?;
    pandeh_core::db::add_source(conn, gallery_id, url, site)?;
    // Its favorite category, if the site gallery is in the favorites.
    if let Some((gid, _)) = pandeh_core::chain::gallery_ids(url) {
        sync_favorite_tags(conn, gid)?;
    }
    pandeh_core::internal::matched(conn, gallery_id, m.pages)?;
    // Its version chain, when the site said: exact "newer version" and "newer copy" marks (see pandeh_core::chain).
    if let (Some(v), Ok(gid)) = (&m.versions, m.id.parse::<i64>()) {
        let link = |n: i64, key: &str| {
            url.find("/g/")
                .map_or(String::new(), |i| version_url(&url[..i], n, key))
        };
        if v.first > 0 {
            pandeh_core::chain::record(
                conn,
                gallery_id,
                gid,
                v.first,
                v.current,
                &link(v.current, &v.current_key),
                pandeh_core::now_ms(),
            )?;
        } else {
            let parent = v
                .parent
                .as_ref()
                .map_or(String::new(), |(n, key)| link(*n, key));
            let newest = link(v.current, &v.current_key);
            let newer: Vec<&str> = if v.current != gid {
                vec![&newest]
            } else {
                Vec::new()
            };
            companion::record_versions(conn, url, &parent, &newer)?;
            // Linked to E-Hentai too: the marks are by its version history.
            let chained: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM gallery_chain WHERE gallery_id=?1)",
                [gallery_id],
                |r| r.get(0),
            )?;
            if chained {
                pandeh_core::chain::recompute(
                    conn,
                    conn.query_row(
                        "SELECT first_gid FROM gallery_chain WHERE gallery_id=?1",
                        [gallery_id],
                        |r| r.get(0),
                    )?,
                )?;
            } else if newer.is_empty() {
                pandeh_core::internal::set(
                    conn,
                    gallery_id,
                    pandeh_core::internal::NEWER_VERSION,
                    false,
                )?;
                pandeh_core::internal::set(
                    conn,
                    gallery_id,
                    pandeh_core::internal::NEWER_COPY,
                    false,
                )?;
                pandeh_core::chain::set_newest(conn, gallery_id, url, None)?;
            } else {
                companion::newer_versions(conn, gallery_id, &newer)?;
            }
        }
    } else if site == schale::SITE {
        pandeh_core::chain::newest_unsaid(conn, gallery_id, url)?;
    }
    Ok(())
}

fn metadata_json(m: &Metadata) -> Value {
    json!({"id": m.id, "title": m.title, "title_jpn": m.title_jpn, "category": m.category, "pages": m.pages, "thumb": m.thumb,
           "tags": m.tags.iter().map(|(ns, n)| json!([ns, n])).collect::<Vec<_>>(), "origin": m.origin, "rating": m.rating, "size": m.size,
           "chapters": m.chapters.as_ref().map(|cs| cs.iter().map(|c| json!([c.first, c.last, c.title])).collect::<Vec<_>>())})
}

fn metadata_from(v: &Value) -> Option<Metadata> {
    Some(Metadata {
        posted: None,
        id: v["id"].as_str()?.to_string(),
        title: v["title"].as_str()?.to_string(),
        title_jpn: v["title_jpn"].as_str().unwrap_or("").to_string(),
        category: v["category"].as_str().unwrap_or("").to_string(),
        pages: v["pages"].as_i64()?,
        thumb: v["thumb"].as_str().unwrap_or("").to_string(),
        tags: v["tags"]
            .as_array()?
            .iter()
            .filter_map(|t| Some((t[0].as_str()?.to_string(), t[1].as_str()?.to_string())))
            .collect(),
        versions: None,
        origin: v["origin"].as_str().map(str::to_string),
        rating: v["rating"].as_f64(),
        size: v["size"].as_i64(),
        moved_from: None,
        chapters: v["chapters"].as_array().map(|a| {
            a.iter()
                .filter_map(|c| {
                    Some(pandeh_core::chapters::Chapter {
                        first: c[0].as_i64()?,
                        last: c[1].as_i64()?,
                        title: c[2].as_str().unwrap_or("").to_string(),
                    })
                })
                .collect()
        }),
    })
}

/// Do at most one request's worth of work. Call in a loop, sleeping as told.
pub fn step(
    conn: &Connection,
    provider: &dyn Provider,
    transport: &dyn Transport,
    clock: &dyn Clock,
    settings: &Settings,
    cookie: Option<&str>,
) -> Result<Step> {
    step_in(
        conn, provider, transport, clock, settings, cookie, true, true,
    )
}

/// `step`, and with `search` false only the metadata reads and page comparisons: for a site
/// switched off for searching that still has galleries linked to it waiting to be read
/// (a link the user chose, Refresh linked, the update check). Its searches wait.
/// Without `background`, no uploader comments, favorite notes or chapters either.
#[allow(clippy::too_many_arguments)]
fn step_in(
    conn: &Connection,
    provider: &dyn Provider,
    transport: &dyn Transport,
    clock: &dyn Clock,
    settings: &Settings,
    cookie: Option<&str>,
    search: bool,
    background: bool,
) -> Result<Step> {
    let background = search && background;
    let settings = settings.clone().clamped();
    // A slow site's own floor.
    let mut settings = settings;
    settings.search_interval_ms = settings.search_interval_ms.max(provider.min_interval_ms());
    settings.api_interval_ms = settings.api_interval_ms.max(provider.min_interval_ms());
    let site = provider.site();
    let pace = provider.pace_key();
    let now = clock.now_ms();
    conn.execute(
        "INSERT OR IGNORE INTO lookup_sites(site) VALUES (?1)",
        [pace],
    )?;
    let (halted, day, mut used, next_at, backoff, streak, slow_until): (Option<String>, i64, i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT halted, day, used_today, next_at, backoff_ms, streak, slow_until FROM lookup_sites WHERE site=?1",
        [pace],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
    )?;
    // A long quiet spell counts as a rest.
    let streak = if now > next_at + REST_MS { 0 } else { streak };
    if let Some(msg) = halted {
        return Ok(Step::Halted(msg));
    }
    let today = now.div_euclid(86_400_000);
    if day != today {
        used = 0;
        conn.execute(
            "UPDATE lookup_sites SET day=?2, used_today=0 WHERE site=?1",
            params![pace, today],
        )?;
    }
    let count = |state: &str| -> Result<i64> {
        Ok(conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM lookup_queue WHERE site=?1 AND state=?2 AND {NOT_MARKED}"
            ),
            params![site, state],
            |r| r.get(0),
        )?)
    };
    let pending = if search { count("pending")? } else { 0 };
    let identified = count("identified")?;
    let comparing = compare::waiting(conn, site)?;
    // Last of all, with nothing else to do: an uploader comment (a site off for searching
    // reads none). The setting and half the daily cap decide; see next_comment.
    let comment = if background && pending == 0 && identified == 0 && comparing == 0 {
        next_comment(conn, provider, used, settings.cap())?
    } else {
        None
    };
    // Then, the same way, a favorite note (see next_note).
    let note =
        if background && pending == 0 && identified == 0 && comparing == 0 && comment.is_none() {
            next_note(conn, provider, cookie, used, settings.cap(), now)
        } else {
            None
        };
    // Then a gallery's chapters (see next_chapters).
    let chapters = if background
        && pending == 0
        && identified == 0
        && comparing == 0
        && comment.is_none()
        && note.is_none()
    {
        next_chapters(conn, provider, used, settings.cap(), now)?
    } else {
        None
    };
    if pending == 0
        && identified == 0
        && comparing == 0
        && comment.is_none()
        && note.is_none()
        && chapters.is_none()
    {
        return Ok(Step::Idle);
    }
    if used >= settings.cap() {
        return Ok(Step::CapReached);
    }
    if now < next_at {
        return Ok(Step::Wait(next_at - now));
    }

    let batch = provider.batch_size() as i64;
    let fetching = identified >= batch || (identified > 0 && pending == 0);
    let interval = if fetching {
        settings.api_interval_ms
    } else {
        settings.search_interval_ms
    };
    // Half speed for a day after a temporary ban.
    let interval = if now < slow_until {
        interval * 2
    } else {
        interval
    };
    // Every request counts toward the next rest.
    let spend = |next: i64, backoff: i64| {
        let rest = streak + 1 >= REST_EVERY;
        if rest {
            L::info(
                "lookup",
                format!(
                    "{}: {REST_EVERY} requests in a row; resting {} minutes",
                    provider.name(),
                    REST_MS / 60_000
                ),
            );
        }
        let next = if rest { next.max(now + REST_MS) } else { next };
        // Only for the ban message: a failure to count is not a reason to stop.
        let _ = count_run(conn, pace, now);
        conn.execute(
            "UPDATE lookup_sites SET used_today=used_today+1, next_at=?2, backoff_ms=?3, streak=?4 WHERE site=?1",
            params![pace, next, backoff, if rest { 0 } else { streak + 1 }],
        )
    };
    let minute = |ms: i64| L::stamp(ms)[..16].to_string();
    let fail = |f: Failure, gallery: Option<i64>| -> Result<Step> {
        match f {
            Failure::Banned(msg) => {
                // The notice says how long: kept, so it cannot be resumed early by mistake.
                let until = ban_seconds(&msg).map_or(0, |s| now + s * 1000 + 60_000);
                // When it happened, and when it ends: the notice's "expires in" is stale once read later.
                // How far this run got, counting the refused request.
                let (since, n) = count_run(conn, pace, now).unwrap_or((now, 1));
                let got = format!(
                    "after {}, {} s apart",
                    run_words(since, n, now),
                    (interval as f64 / 1000.0 * 10.0).round() / 10.0
                );
                let msg = match until {
                    0 => format!("{msg} (Stopped at {} {got}.)", minute(now)),
                    // A shortened notice's "; the ban expires in …" is replaced by when it ends.
                    _ => {
                        let msg = msg
                            .find("; the ban expires in")
                            .map_or(msg.clone(), |i| format!("{}.", &msg[..i]));
                        format!(
                            "{msg} (Stopped at {} {got}; the ban ends at {}.)",
                            minute(now),
                            minute(until)
                        )
                    }
                };
                conn.execute(
                    "UPDATE lookup_sites SET halted=?2, used_today=used_today+1, banned_until=?3, streak=0 WHERE site=?1",
                    params![pace, msg, until],
                )?;
                L::error("lookup", format!("{}: stopped: {msg}", provider.name()));
                Ok(Step::Halted(msg))
            }
            Failure::Throttled(status, asked) => {
                // The wait the site asked for (plus a little, for clocks that differ), at most
                // the longest back-off: asked again then, it says again. Otherwise doubling.
                let wait = match asked.filter(|s| *s > 0) {
                    Some(s) => (s * 1000 + RETRY_SLACK_MS).min(MAX_BACKOFF_MS),
                    None if backoff == 0 => FIRST_BACKOFF_MS,
                    None => (backoff * 2).min(MAX_BACKOFF_MS),
                };
                let why = if asked.is_some_and(|s| s > 0) {
                    "asked to wait"
                } else {
                    "waiting"
                };
                L::warn(
                    "lookup",
                    format!(
                        "{}: the site is busy (HTTP {status}); {why} {} s",
                        provider.name(),
                        wait / 1000
                    ),
                );
                spend(now + wait, wait)?;
                Ok(Step::BackedOff(wait))
            }
            Failure::Unexpected(what) => {
                // Two back-offs already, with no good reply since: stop and let the user look.
                if backoff >= 2 * FIRST_BACKOFF_MS {
                    let msg = format!("The site kept sending {what}. Nothing was marked as not found. (Stopped at {}.)", minute(now));
                    L::error("lookup", format!("{}: stopped: {msg}", provider.name()));
                    conn.execute(
                        "UPDATE lookup_sites SET halted=?2, used_today=used_today+1 WHERE site=?1",
                        params![pace, msg],
                    )?;
                    return Ok(Step::Halted(msg));
                }
                let wait = if backoff == 0 {
                    FIRST_BACKOFF_MS
                } else {
                    (backoff * 2).min(MAX_BACKOFF_MS)
                };
                L::warn(
                    "lookup",
                    format!("{}: got {what}; waiting {} s", provider.name(), wait / 1000),
                );
                spend(now + wait, wait)?;
                Ok(Step::BackedOff(wait))
            }
            Failure::Unreadable(msg) => {
                spend(now + interval, 0)?;
                L::warn("lookup", format!("{}: {msg}", provider.name()));
                if let Some(g) = gallery {
                    conn.execute(
                        "UPDATE lookup_queue SET state='failed', attempts=attempts+1, detail=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                        params![g, msg, now, site],
                    )?;
                    outcome(conn, now, g, site, stats::FAILED, "unreadable", 0.0, None)?;
                }
                Ok(Step::Searched)
            }
            Failure::Other(msg) => {
                spend(now + interval, 0)?;
                L::warn("lookup", format!("{}: {msg}", provider.name()));
                if let Some(g) = gallery {
                    // Three tries, then give up on this gallery.
                    conn.execute(
                        "UPDATE lookup_queue SET attempts=attempts+1, detail=?2, updated_at=?3,
                                state=CASE WHEN attempts>=2 THEN 'failed' ELSE state END WHERE gallery_id=?1 AND site=?4",
                        params![g, msg, now, site],
                    )?;
                    let failed: bool = conn.query_row(
                        "SELECT state='failed' FROM lookup_queue WHERE gallery_id=?1 AND site=?2",
                        params![g, site],
                        |r| r.get(0),
                    )?;
                    if failed {
                        outcome(conn, now, g, site, stats::FAILED, "", 0.0, None)?;
                    }
                }
                Ok(Step::Searched)
            }
        }
    };

    // The background comment pass: the gallery's page, for the uploader's comment only.
    // Looked for once per gallery, found or not.
    if let Some((gallery, url)) = comment {
        let _on = L::on_gallery(gallery);
        let mark_at = |at: i64| {
            conn.execute(
                "UPDATE galleries SET comment_read_at=?2 WHERE id=?1",
                params![gallery, at],
            )
        };
        let mark = || mark_at(now);
        match provider.gallery_pages(transport, cookie, &url, 0) {
            None => {
                mark()?;
            }
            Some(Ok(g)) => {
                spend(now + interval, 0)?;
                if !g.comment.is_empty() {
                    conn.execute(
                        "UPDATE galleries SET description=?2 WHERE id=?1 AND description=''",
                        params![gallery, g.comment],
                    )?;
                }
                mark()?;
            }
            // Gone from the site: nothing to put right, so not a warning.
            Some(Err(Failure::Other(msg))) if msg == "HTTP 404" || msg == "HTTP 410" => {
                spend(now + interval, 0)?;
                let title: String = conn.query_row(
                    "SELECT display_title FROM galleries WHERE id=?1",
                    [gallery],
                    |r| r.get(0),
                )?;
                let maybe_ex =
                    provider.site() == ehentai::SITE && ehentai::on_exhentai(&url).is_some();
                L::info(
                    "lookup",
                    format!(
                        "{}: {title} is not on the site ({msg}), so its uploader comment can't be read{}",
                        provider.name(),
                        if maybe_ex {
                            "; it is looked for on ExHentai when that is on"
                        } else {
                            ""
                        }
                    ),
                );
                mark_at(if maybe_ex { NOT_ON_EHENTAI } else { now })?;
            }
            // The connection, not the gallery: the same one again after a while.
            Some(Err(Failure::Other(msg))) if !msg.starts_with("HTTP ") => {
                let wait = if backoff == 0 {
                    FIRST_BACKOFF_MS
                } else {
                    (backoff * 2).min(MAX_BACKOFF_MS)
                };
                L::warn(
                    "lookup",
                    format!(
                        "{}: reading an uploader comment: {msg}; trying again in {} s",
                        provider.name(),
                        wait / 1000
                    ),
                );
                spend(now + wait, wait)?;
                return Ok(Step::BackedOff(wait));
            }
            Some(Err(Failure::Unreadable(msg) | Failure::Other(msg))) => {
                spend(now + interval, 0)?;
                L::warn(
                    "lookup",
                    format!("{}: reading an uploader comment: {msg}", provider.name()),
                );
                mark()?;
            }
            Some(Err(f)) => return fail(f, None),
        }
        return Ok(Step::Searched);
    }

    // The background chapter pass: one gallery's chapters, read once (and again later for
    // one with none, see CHAPTERS_AGAIN_MS).
    if let Some((gallery, url)) = chapters {
        let _on = L::on_gallery(gallery);
        match provider.chapter_marks(transport, cookie, &url) {
            None => {
                conn.execute(
                    "UPDATE galleries SET chapters_read_at=?2 WHERE id=?1",
                    params![gallery, now],
                )?;
            }
            Some(Ok(found)) => {
                spend(now + interval, 0)?;
                pandeh_core::chapters::set(conn, gallery, site, &found, now)?;
            }
            Some(Err(Failure::Unreadable(msg) | Failure::Other(msg))) => {
                spend(now + interval, 0)?;
                L::warn(
                    "lookup",
                    format!("{}: reading a gallery's chapters: {msg}", provider.name()),
                );
                conn.execute(
                    "UPDATE galleries SET chapters_read_at=?2 WHERE id=?1",
                    params![gallery, now],
                )?;
            }
            Some(Err(f)) => return fail(f, None),
        }
        return Ok(Step::Searched);
    }

    // The background note pass: the favorites list, a page at a time (50 or so galleries,
    // each with its note), for your notes only (into your comment, never the uploader's,
    // and never over one you have). To its end, then again a week later.
    if let Some(next) = note {
        let finish = || -> Result<()> {
            pandeh_core::db::set_setting(conn, NOTES_NEXT, "")?;
            pandeh_core::db::set_setting(conn, NOTES_DONE, &now.to_string())?;
            Ok(())
        };
        if next.is_empty() {
            pandeh_core::db::set_setting(conn, FAVORITES_PASS_START, &now.to_string())?;
        }
        match provider.favorite_notes_page(transport, cookie, &next) {
            None => finish()?,
            Some(Ok((notes, more))) => {
                spend(now + interval, 0)?;
                // Every gallery on the page is a favorite; the notes only with that setting on.
                note_favorites(conn, &notes.iter().map(|n| n.0).collect::<Vec<_>>(), now)?;
                if pandeh_core::db::get_setting(conn, NOTES_SETTING).as_deref() == Some("1") {
                    let filled = apply_listed_notes(conn, &notes)?;
                    if filled > 0 {
                        L::info(
                            "lookup",
                            format!(
                                "{}: {filled} favorite notes read into comments",
                                provider.name()
                            ),
                        );
                    }
                }
                match more {
                    Some(link) => pandeh_core::db::set_setting(conn, NOTES_NEXT, &link)?,
                    None => {
                        finish()?;
                        // Read to the end: galleries this pass did not see are no longer favorites.
                        let start = pandeh_core::db::get_setting(conn, FAVORITES_PASS_START)
                            .and_then(|v| v.parse::<i64>().ok())
                            .unwrap_or(0);
                        if start > 0 {
                            conn.execute("DELETE FROM site_favorites WHERE seen_at < ?1", [start])?;
                        }
                        let n: i64 =
                            conn.query_row("SELECT COUNT(*) FROM site_favorites", [], |r| {
                                r.get(0)
                            })?;
                        L::info("lookup", format!("{}: the favorites list has been read: {n} favorites (again in a week)", provider.name()));
                    }
                }
            }
            Some(Err(Failure::Unreadable(msg) | Failure::Other(msg))) => {
                spend(now + interval, 0)?;
                L::warn(
                    "lookup",
                    format!(
                        "{}: reading the favorites list for notes: {msg} (tried again in a week)",
                        provider.name()
                    ),
                );
                finish()?;
            }
            Some(Err(f)) => return fail(f, None),
        }
        return Ok(Step::Searched);
    }

    // A page comparison the user asked for comes first: one page of the gallery's page list.
    if comparing > 0 {
        let Some((gallery, url, list_page, pages)) = compare::next(conn, site)? else {
            return Ok(Step::Searched);
        };
        let interval = if now < slow_until {
            settings.search_interval_ms * 2
        } else {
            settings.search_interval_ms
        };
        match provider.gallery_pages(transport, cookie, &url, list_page as usize) {
            None => compare::fail(
                conn,
                gallery,
                &url,
                "this site has no page list to compare with",
                now,
            )?,
            Some(Ok(g)) => {
                spend(now + interval, 0)?;
                compare::add(conn, gallery, &url, list_page, pages, g.pages, g.total, now)?;
                // The gallery page carries the uploader's comment: kept as the description, from
                // the site whose tags the gallery has, or into an empty one.
                if list_page == 0 && !g.comment.is_empty() {
                    conn.execute(
                        "UPDATE galleries SET description=?2 WHERE id=?1 AND (description='' OR meta_site=?3)",
                        params![gallery, g.comment, provider.site()],
                    )?;
                }
            }
            Some(Err(Failure::Unreadable(msg) | Failure::Other(msg))) => {
                spend(now + interval, 0)?;
                L::warn(
                    "lookup",
                    format!("{}: comparing pages: {msg}", provider.name()),
                );
                compare::fail(conn, gallery, &url, &msg, now)?;
            }
            Some(Err(f)) => return fail(f, None),
        }
        return Ok(Step::Searched);
    }

    if fetching {
        let rows: Vec<(i64, String, i64, String, String)> = {
            let mut st = conn.prepare_cached(&format!(
                "SELECT q.gallery_id, q.remote, g.page_count, q.detail, g.folder_name FROM lookup_queue q JOIN galleries g ON g.id=q.gallery_id
                 WHERE q.site=?1 AND q.state='identified' AND q.{NOT_MARKED} ORDER BY q.queued_at, q.gallery_id LIMIT ?2"
            ))?;
            let rows = st.query_map(params![site, batch], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect::<pandeh_core::rusqlite::Result<_>>()?
        };
        // (gallery, candidates with the one to read first, local pages, chosen, folder name, version walk)
        let parsed: Vec<(i64, Vec<Candidate>, i64, Chosen, String, Option<Walk>)> = rows
            .into_iter()
            .map(|(g, remote, pages, detail, local)| {
                let v = serde_json::from_str::<Value>(&remote).unwrap_or(Value::Null);
                if detail == WALKING {
                    let walk = Walk::from_json(&v);
                    let list = walk
                        .as_ref()
                        .map(|w| vec![w.next.clone()])
                        .unwrap_or_default();
                    return (g, list, pages, Chosen::No, local, walk);
                }
                let list = v
                    .as_array()
                    .map(|a| a.iter().filter_map(candidate_from).collect())
                    .unwrap_or_default();
                // "chosen": picked by the user; "refresh": re-read for a gallery already linked;
                // RELINKED: the same, a wrong link beside it having been taken off;
                // CHOSEN_VERSIONS: picked, with more pages than this copy (its versions are read).
                let chosen = if detail == CHOSEN_VERSIONS {
                    Chosen::Versions
                } else if detail == "chosen" || detail == "refresh" || detail == RELINKED {
                    Chosen::Yes
                } else {
                    Chosen::No
                };
                (g, list, pages, chosen, local, None)
            })
            .collect();
        let tops: Vec<Candidate> = parsed.iter().filter_map(|p| p.1.first().cloned()).collect();
        let metas = match provider.fetch(transport, cookie, &tops) {
            Ok(m) => m,
            Err(f) => return fail(f, None),
        };
        spend(now + interval, 0)?;
        for (g, list, pages, chosen, local, walk) in &parsed {
            let _on = L::on_gallery(*g);
            let top = list.first();
            let found = top.and_then(|t| {
                metas
                    .iter()
                    .find(|m| m.id == t.id || m.moved_from.as_deref() == Some(t.id.as_str()))
                    .map(|m| (t, m))
            });
            let Some((top, m)) = found else {
                // An older version the site won't show: as far back as its versions go.
                if let Some(w) = walk {
                    let target = *pages + missing_here(conn, *g).len() as i64;
                    walk_end(conn, provider, site, *g, local, target, w, now)?;
                    continue;
                }
                conn.execute("UPDATE lookup_queue SET state='failed', detail='the site returned no metadata', updated_at=?2 WHERE gallery_id=?1 AND site=?3", params![g, now, site])?;
                outcome(conn, now, *g, site, stats::FAILED, "no metadata", 0.0, None)?;
                continue;
            };
            // The site merged it into another gallery: that one is linked in its place.
            let moved;
            let top = match m
                .moved_from
                .as_deref()
                .filter(|_| m.id != top.id)
                .and_then(|_| moved_link(&top.url, &m.id))
            {
                Some(url) => {
                    pandeh_core::db::replace_source(conn, *g, &top.url, &url, site)?;
                    moved = Candidate {
                        id: m.id.clone(),
                        token: String::new(),
                        url,
                        ..top.clone()
                    };
                    &moved
                }
                None => top,
            };
            // The copy's own page count: pages lost here (gaps in the numbering) counted in.
            let target = *pages + missing_here(conn, *g).len() as i64;
            // Walking back through a gallery's versions for the one this copy is.
            if let Some(w) = walk {
                walk_step(
                    conn,
                    provider,
                    site,
                    *g,
                    local,
                    target,
                    w.clone(),
                    top,
                    m,
                    now,
                )?;
                continue;
            }
            let parent = m
                .versions
                .as_ref()
                .and_then(|v| v.parent.clone())
                .filter(|_| m.pages > target);
            // Picked with more pages than this copy: the version that has its pages is linked.
            if let (Chosen::Versions, Some(parent)) = (chosen, parent.clone()) {
                let w = Walk {
                    candidates: vec![top.clone()],
                    newest: metadata_json(m),
                    seen: vec![m.pages],
                    score: top.score,
                    next: version_candidate(top, parent),
                    chosen: true,
                    newest_url: top.url.clone(),
                };
                L::info("lookup", format!("{}: {local}: the gallery picked has {} pages to this copy's {target}; reading its older versions", provider.name(), m.pages));
                conn.execute("UPDATE lookup_queue SET detail=?2, remote=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5", params![g, WALKING, w.to_json().to_string(), now, site])?;
                continue;
            }
            let chosen = &(*chosen != Chosen::No);
            // The metadata also has the original-language title: score against both.
            let agree = Bracketed::of(local).agreement(&Bracketed::of_metadata(m));
            let score = top.score.max(best_title(local, m).0 * agree);
            // Page count is the strongest check (see page_factor).
            let same = m.pages == *pages;
            let confidence = cover_boost(
                favorite_boost(
                    score * page_factor(m.pages, *pages) * repost_factor(m),
                    score,
                    top.favorite,
                    same,
                ),
                score,
                top.cover_match,
                same,
            );
            if *chosen || confidence >= settings.accept_threshold {
                apply(conn, *g, site, local, &top.url, m)?;
                if !*chosen {
                    pandeh_core::internal::auto_matched(conn, *g)?;
                    outcome(
                        conn,
                        now,
                        *g,
                        site,
                        stats::AUTO,
                        "",
                        confidence,
                        Some((&m.title, m.pages)),
                    )?;
                }
                conn.execute("UPDATE lookup_queue SET state='done', confidence=?2, detail='', updated_at=?3 WHERE gallery_id=?1 AND site=?4", params![g, confidence, now, site])?;
            } else if score < MIN_SCORE {
                // Kept only for a second look at the original-language title, which did not match either.
                not_found(conn, *g, site, confidence, now)?;
            } else if let Some(parent) = parent.filter(|_| score >= WALK_MIN) {
                // The title is right but the site has more pages: most likely a newer version of
                // this copy. Its older versions are read, one by one, for the one with this page count.
                let w = Walk {
                    candidates: list.clone(),
                    newest: metadata_json(m),
                    seen: vec![m.pages],
                    score,
                    next: version_candidate(top, parent),
                    chosen: false,
                    newest_url: top.url.clone(),
                };
                L::info("lookup", format!("{}: {local}: the site's gallery has {} pages to this copy's {target}; reading its older versions", provider.name(), m.pages));
                conn.execute(
                    "UPDATE lookup_queue SET detail=?2, remote=?3, confidence=?4, updated_at=?5 WHERE gallery_id=?1 AND site=?6",
                    params![g, WALKING, w.to_json().to_string(), confidence, now, site],
                )?;
            } else {
                outcome(
                    conn,
                    now,
                    *g,
                    site,
                    stats::REVIEW,
                    "",
                    confidence,
                    Some((&m.title, m.pages)),
                )?;
                let remote = json!({"candidates": list.iter().map(candidate_json).collect::<Vec<_>>(), "metadata": metadata_json(m)});
                conn.execute(
                    "UPDATE lookup_queue SET state='review', confidence=?2, remote=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
                    params![g, confidence, remote.to_string(), now, site],
                )?;
            }
        }
        L::info(
            "lookup",
            format!(
                "{}: metadata for {} galleries",
                provider.name(),
                parsed.len()
            ),
        );
        return Ok(Step::Fetched(parsed.len()));
    }

    let (gallery, title, remote, local_pages): (i64, String, String, i64) = conn.query_row(
        &format!(
            "SELECT q.gallery_id, g.folder_name, q.remote, g.page_count FROM lookup_queue q JOIN galleries g ON g.id=q.gallery_id
         WHERE q.site=?1 AND q.state='pending' AND q.{NOT_MARKED} ORDER BY q.queued_at, q.gallery_id LIMIT 1"
        ),
        [site],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let _on = L::on_gallery(gallery);
    // Words of the AI check's own, for a gallery none of whose results was it.
    if let Some(mut a) = AiSearch::parse(&remote) {
        let words = a.left.first().map(|q| ai_words(q)).unwrap_or_default();
        if !words.is_empty() {
            let local = Bracketed::of(&title);
            let accepted = accepted_languages(conn);
            let language = local.language.as_deref().filter(|l| *l != "japanese");
            match provider.search(transport, cookie, &words, false, language) {
                Ok(found) => {
                    spend(now + interval, 0)?;
                    L::info(
                        "lookup",
                        format!(
                            "{}: the AI check's search \"{}\" for {title}: {} results",
                            provider.name(),
                            words.join(" "),
                            found.len()
                        ),
                    );
                    a.take(found, &title, &local, &accepted, &favorite_gids(conn));
                }
                // The same search again, at most three times: then on without it.
                Err(f @ (Failure::Other(_) | Failure::Unreadable(_))) => {
                    a.tries += 1;
                    let ended = fail(f, None)?;
                    if a.tries < 3 {
                        conn.execute("UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4", params![gallery, a.to_json(), now, site])?;
                        return Ok(ended);
                    }
                }
                Err(f) => return fail(f, None),
            }
        }
        a.tries = 0;
        a.left = a.left.split_off(1.min(a.left.len()));
        // A result with the right title: no need of the other searches.
        if a.found.iter().any(|c| c.score >= WALK_MIN) {
            a.left.clear();
        }
        if a.left.is_empty() {
            a.back(conn, gallery, site, local_pages, now)?;
        } else {
            conn.execute(
                "UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                params![gallery, a.to_json(), now, site],
            )?;
        }
        return Ok(Step::Searched);
    }
    // A name the AI check's not-found step gave it (accepted by the user) in place of the
    // folder name: the searches, and the matching, go by that.
    let title = llm::search_name(conn, gallery).unwrap_or(title);
    // First circle, artist and title words; if the site has no hits at all, once
    // more with just the first few title words. Unquoted, so a word may match a tag.
    // Then, if that has none either, the longest title words alone (see `longest_words`).
    let longest = remote == LONGEST;
    let loose = remote == LOOSE || longest;
    // The maker search (a trial, see `maker_search`): the last try, after the title
    // searches and the cover check found nothing. Its decisions are counted apart.
    let by_maker = remote == MAKER;
    let detail = if by_maker { MAKER_DETAIL } else { "" };
    // Searching the favorites first: a fresh entry searches there, with just the title
    // words (a small collection needs few words to find the one).
    let scope = search_in(conn);
    // A cover check waiting (see below): what the title search found, to weigh against
    // what the site finds by the cover's file fingerprint.
    let saved = serde_json::from_str::<Value>(&remote).ok().and_then(|v| {
        v.get(COVER_CHECK)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(candidate_from).collect::<Vec<_>>())
    });
    let cover_done = saved.is_some();
    let mut in_favs = !cover_done && !by_maker && scope != SearchIn::Site && remote.is_empty();
    let mut words = if cover_done {
        Vec::new()
    } else if longest {
        longest_words(&title)
    } else if by_maker {
        maker_name(&title)
            .map(|n| vec![n.to_lowercase()])
            .unwrap_or_default()
    } else {
        search_words(&title, !loose && !in_favs)
    };
    if words.is_empty() && !cover_done {
        not_found_as(conn, gallery, site, 0.0, now, detail)?;
        return Ok(Step::Searched);
    }
    // The folder name's [English] and the like limit the search to that language.
    // Japanese originals usually carry no language tag on the site, so that one is not searched for.
    let local = Bracketed::of(&title);
    let accepted = accepted_languages(conn);
    // With no language in the name, a single accepted language (other than Japanese) limits the search too.
    let only = match accepted.as_slice() {
        [one] => Some(one.as_str()),
        _ => None,
    };
    let language = local
        .language
        .as_deref()
        .or(only)
        .filter(|l| *l != "japanese");
    let mut found = match saved {
        Some(mut found) => {
            // The cover check: one request. Galleries with this cover that the title search
            // found too are marked; others join in, to be judged by their titles like the rest.
            let sha1 = pandeh_core::filehash::cover_sha1(conn, gallery)?;
            if let Some(result) =
                sha1.and_then(|sha1| provider.search_by_cover(transport, cookie, &sha1))
            {
                let by_cover = match result {
                    Ok(c) => c,
                    Err(f) => return fail(f, Some(gallery)),
                };
                spend(now + interval, 0)?;
                for c in by_cover {
                    match found.iter_mut().find(|f| f.id == c.id) {
                        // A favorite on either results page is a favorite.
                        Some(f) => {
                            f.cover_match = true;
                            f.favorite |= c.favorite;
                        }
                        None => found.push(Candidate {
                            cover_match: true,
                            ..c
                        }),
                    }
                }
            }
            found
        }
        None => {
            let favorites = if in_favs {
                provider.search_favorites(transport, cookie, &words)
            } else {
                None
            };
            let result = match favorites {
                Some(r) => r,
                None => {
                    // No favorites here (or no sign-in): the whole site, as usual.
                    if in_favs {
                        in_favs = false;
                        words = search_words(&title, !loose);
                    }
                    // The maker's name is searched as one quoted phrase.
                    let named = if by_maker || longest {
                        None
                    } else {
                        provider.search_name(transport, cookie, &title, local_pages, !loose)
                    };
                    match named {
                        Some(r) => r,
                        None => provider.search(transport, cookie, &words, by_maker, language),
                    }
                }
            };
            let found = match result {
                Ok(c) => c,
                Err(f) => return fail(f, Some(gallery)),
            };
            spend(now + interval, 0)?;
            found
        }
    };
    if found.is_empty() && !cover_done && !loose && !by_maker && !in_favs && words.len() > 1 {
        L::info(
            "lookup",
            format!(
                "{}: no hits for \"{}\"; trying a looser search",
                provider.name(),
                words.join(" ")
            ),
        );
        conn.execute(
            "UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
            params![gallery, LOOSE, now, site],
        )?;
        return Ok(Step::Searched);
    }
    if found.is_empty() && remote == LOOSE && !cover_done && !by_maker && !in_favs {
        let last = longest_words(&title);
        if last.len() >= 2 && last != words {
            L::info(
                "lookup",
                format!(
                    "{}: no hits for \"{}\" either; trying its longest words \"{}\"",
                    provider.name(),
                    words.join(" "),
                    last.join(" ")
                ),
            );
            conn.execute(
                "UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                params![gallery, LONGEST, now, site],
            )?;
            return Ok(Step::Searched);
        }
    }
    // Results in another language than the folder name says are not it, however close the title.
    found.retain(|c| language_ok(&local, c, &accepted));
    // The favorites list says which are favorites (results pages fetched here do not).
    mark_favorites(&mut found, &favorite_gids(conn));
    // What the page says of favorites (their categories, with the settings key) is kept.
    for c in found.iter().filter(|c| c.favorite) {
        if let Ok(g) = c.id.parse::<i64>() {
            set_site_favorite(conn, g, Some(&c.favcat), now)?;
        }
    }
    for c in &mut found {
        c.score = title_score(&title, &c.title) * local.agreement(&Bracketed::of_candidate(c));
    }
    // The maker's galleries: those with a title somewhat like this one, or exactly as many
    // pages (a gallery renamed here past recognition), go to review; the rest are not it.
    let same_pages = |c: &Candidate| c.listing.as_ref().is_some_and(|l| l.pages == local_pages);
    if by_maker {
        found.retain(|c| c.score >= MIN_SCORE || same_pages(c));
    }
    // Page count is the strongest check (see page_factor). With the Extended layout
    // every result's count is known, so the right gallery can win over a similar title right here.
    let confidence = |c: &Candidate| candidate_confidence(c, local_pages);
    let best = found.iter().map(|c| c.score).fold(0.0, f64::max);
    let script_mismatch = best < MIN_SCORE && cjk(&title);
    if !script_mismatch {
        found.sort_by(|a, b| confidence(b).total_cmp(&confidence(a)));
    }
    // A name in Chinese, Japanese or Korean only gets a fair comparison against the
    // original-language title in the metadata: the site's top hit goes on to
    // be fetched and scored there.
    found.truncate(5);
    // Nothing good in the favorites: the whole site next (one request at a time), or, favorites only, not found.
    if in_favs && (found.is_empty() || best < FAVORITES_MIN) {
        if scope == SearchIn::FavoritesOnly {
            not_found(conn, gallery, site, 0.0, now)?;
            L::info(
                "lookup",
                format!("{}: not in your favorites: {title}", provider.name()),
            );
        } else {
            L::info(
                "lookup",
                format!(
                    "{}: not in your favorites; searching the whole site for {title}",
                    provider.name()
                ),
            );
            conn.execute(
                "UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                params![gallery, FAVORITES_SEARCHED, now, site],
            )?;
        }
        return Ok(Step::Searched);
    }
    // Not sure (a review) or nothing found: before settling for that, the site is asked
    // once by the cover's file fingerprint, as the next request. A cover changes too
    // often between uploads and updates to search by first, but it adds weight.
    let top_conf = found.first().map(confidence).unwrap_or(0.0);
    // Pages lost here (gaps in the numbering) count as there: the copy's own page count.
    let target = local_pages + missing_here(conn, gallery).len() as i64;
    // What the maker search kept is all worth a look, whatever its title says (see above).
    let missed = found.is_empty() || (best < MIN_SCORE && !script_mismatch && !by_maker);
    let unsure = !missed
        && !script_mismatch
        && top_conf < settings.accept_threshold
        && found[0]
            .listing
            .as_ref()
            .is_some_and(|l| !(l.pages > target && found[0].score >= WALK_MIN));
    if (missed || unsure)
        && !cover_done
        && !by_maker
        && cover_search(conn)
        && provider.can_search_by_cover()
        && pandeh_core::filehash::cover_sha1(conn, gallery)?.is_some()
    {
        let saved = json!({COVER_CHECK: found.iter().map(candidate_json).collect::<Vec<_>>()});
        conn.execute(
            "UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
            params![gallery, saved.to_string(), now, site],
        )?;
        return Ok(Step::Searched);
    }
    // Nothing by the title or the cover: the maker's name next, if that trial is on.
    if missed && !by_maker && maker_search(conn) && provider.can_search_by_maker() {
        if let Some(name) = maker_name(&title) {
            L::info(
                "lookup",
                format!(
                    "{}: no match for {title}; searching its maker \"{name}\"",
                    provider.name()
                ),
            );
            conn.execute(
                "UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                params![gallery, MAKER, now, site],
            )?;
            return Ok(Step::Searched);
        }
    }
    if missed {
        not_found_as(conn, gallery, site, 0.0, now, detail)?;
        L::info(
            "lookup",
            format!("{}: no match for {title}", provider.name()),
        );
        return Ok(Step::Searched);
    }
    match found[0]
        .listing
        .clone()
        .filter(|l| !l.tags.is_empty() && !script_mismatch)
    {
        // Everything needed is on the results page: no metadata request.
        Some(l) if top_conf >= settings.accept_threshold => {
            apply(conn, gallery, site, &title, &found[0].url, &l)?;
            pandeh_core::internal::auto_matched(conn, gallery)?;
            L::info(
                "lookup",
                format!(
                    "{}: matched {title} ({:.0}%)",
                    provider.name(),
                    top_conf * 100.0
                ),
            );
            outcome(
                conn,
                now,
                gallery,
                site,
                stats::AUTO,
                detail,
                top_conf,
                Some((&l.title, l.pages)),
            )?;
            conn.execute(
                "UPDATE lookup_queue SET state='done', confidence=?2, remote='', detail='', updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                params![gallery, top_conf, now, site],
            )?;
        }
        // More pages on the site, with the title right: probably a newer version of this copy.
        // The metadata step reads its versions for the one with this page count.
        Some(l) if l.pages > target && found[0].score >= WALK_MIN && !script_mismatch => {
            let remote = Value::Array(found.iter().map(candidate_json).collect());
            conn.execute(
                "UPDATE lookup_queue SET state='identified', remote=?2, confidence=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
                params![gallery, remote.to_string(), top_conf, now, site],
            )?;
        }
        Some(l) => {
            let remote = json!({"candidates": found.iter().map(candidate_json).collect::<Vec<_>>(), "metadata": metadata_json(&l)});
            L::info(
                "lookup",
                format!(
                    "{}: {title} needs a review ({:.0}%)",
                    provider.name(),
                    top_conf * 100.0
                ),
            );
            outcome(
                conn,
                now,
                gallery,
                site,
                stats::REVIEW,
                detail,
                top_conf,
                Some((&l.title, l.pages)),
            )?;
            conn.execute(
                "UPDATE lookup_queue SET state='review', confidence=?2, remote=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
                params![gallery, top_conf, remote.to_string(), now, site],
            )?;
        }
        None => {
            let remote = Value::Array(found.iter().map(candidate_json).collect());
            conn.execute(
                "UPDATE lookup_queue SET state='identified', remote=?2, confidence=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
                params![gallery, remote.to_string(), found[0].score, now, site],
            )?;
        }
    }
    Ok(Step::Searched)
}

/// The most searches of the AI check's for one gallery.
pub const AI_SEARCHES: usize = 3;
/// The most new results they add to a review, and the most results it then holds.
const AI_FOUND: usize = 5;
const AI_RESULTS: usize = 10;

/// A gallery out of review while the AI check's words are searched for it.
struct AiSearch {
    left: Vec<String>,
    tries: i64,
    found: Vec<Candidate>,
    /// The review as it was.
    review: Value,
    confidence: f64,
}

impl AiSearch {
    fn parse(remote: &str) -> Option<AiSearch> {
        let v = serde_json::from_str::<Value>(remote).ok()?;
        let a = v.get(AI_SEARCH)?;
        Some(AiSearch {
            left: a["left"]
                .as_array()?
                .iter()
                .filter_map(|q| q.as_str().map(str::to_string))
                .collect(),
            tries: a["tries"].as_i64().unwrap_or(0),
            found: a["found"]
                .as_array()
                .map(|l| l.iter().filter_map(candidate_from).collect())
                .unwrap_or_default(),
            review: a["review"].clone(),
            confidence: a["confidence"].as_f64().unwrap_or(0.0),
        })
    }

    fn to_json(&self) -> String {
        json!({AI_SEARCH: {"left": self.left, "tries": self.tries, "found": self.found.iter().map(candidate_json).collect::<Vec<_>>(), "review": self.review, "confidence": self.confidence}}).to_string()
    }

    /// Keep a search's results the review doesn't have yet. One with a title nothing like
    /// this one's is kept too: the words may be the original title's, in another script or
    /// language, and the model is who judges it.
    fn take(
        &mut self,
        found: Vec<Candidate>,
        title: &str,
        local: &Bracketed,
        accepted: &[String],
        favorites: &std::collections::HashSet<i64>,
    ) {
        let had: Vec<String> = self.review["candidates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["id"].as_str().map(str::to_string))
            .collect();
        let mut new: Vec<Candidate> = found
            .into_iter()
            .filter(|c| {
                language_ok(local, c, accepted)
                    && !had.contains(&c.id)
                    && !self.found.iter().any(|f| f.id == c.id)
            })
            .collect();
        mark_favorites(&mut new, favorites);
        for c in &mut new {
            let jpn = c.listing.as_ref().map_or(0.0, |l| {
                if l.title_jpn.is_empty() {
                    0.0
                } else {
                    title_score(title, &l.title_jpn)
                }
            });
            c.score = title_score(title, &c.title).max(jpn)
                * local.agreement(&Bracketed::of_candidate(c));
        }
        self.found.extend(new);
    }

    /// Back to review: what the searches found first, then what was there.
    fn back(
        mut self,
        conn: &Connection,
        gallery: i64,
        site: &str,
        local_pages: i64,
        now_ms: i64,
    ) -> Result<()> {
        let confidence = |c: &Candidate| candidate_confidence(c, local_pages);
        // As the site ordered them where nothing tells them apart.
        self.found
            .sort_by(|a, b| confidence(b).total_cmp(&confidence(a)));
        self.found.truncate(AI_FOUND);
        let mut top = self.confidence;
        if let Some(first) = self.found.first() {
            top = top.max(confidence(first));
            let old = self.review["candidates"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let all: Vec<Value> = self
                .found
                .iter()
                .map(candidate_json)
                .chain(old)
                .take(AI_RESULTS)
                .collect();
            self.review =
                json!({"candidates": all, "metadata": first.listing.as_ref().map(metadata_json)});
        }
        conn.execute(
            "UPDATE lookup_queue SET state='review', detail='', remote=?2, confidence=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
            params![gallery, self.review.to_string(), top, now_ms, site],
        )?;
        Ok(())
    }
}

/// The words of one of the AI check's searches: letters and digits only, so nothing in it is
/// taken for the site's search syntax, and not so many that nothing has them all.
pub fn ai_words(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in normalize_words(&query.to_lowercase()).split(' ') {
        // A lone Latin letter finds nothing.
        if (w.len() > 1 || w.bytes().all(|b| b.is_ascii_digit()))
            && !w.is_empty()
            && !out.iter().any(|x| x == w)
        {
            out.push(w.to_string());
        }
    }
    out.truncate(8);
    out
}

/// Take a gallery out of review to be searched by these words (the AI check's), one search
/// at a time at the site's pace; it comes back to review with what they find, and with what
/// it had in any case. False when it isn't waiting for review there any more, the words
/// come to nothing, or the site has no search by free words.
pub fn queue_ai_searches(
    conn: &Connection,
    gallery_id: i64,
    site: &str,
    searches: &[String],
    now_ms: i64,
) -> Result<bool> {
    let left: Vec<String> = searches
        .iter()
        .filter(|q| !ai_words(q).is_empty())
        .take(AI_SEARCHES)
        .cloned()
        .collect();
    if left.is_empty() || !provider(site).is_some_and(|p| p.can_search_by_maker()) {
        return Ok(false);
    }
    let row: Option<(String, f64)> = conn
        .query_row("SELECT remote, confidence FROM lookup_queue WHERE gallery_id=?1 AND site=?2 AND state='review'", params![gallery_id, site], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((remote, confidence)) = row else {
        return Ok(false);
    };
    let a = AiSearch {
        left,
        tries: 0,
        found: Vec::new(),
        review: serde_json::from_str(&remote).unwrap_or(Value::Null),
        confidence,
    };
    conn.execute(
        "UPDATE lookup_queue SET state='pending', attempts=0, detail='', remote=?3, queued_at=?4, updated_at=?4 WHERE gallery_id=?1 AND site=?2",
        params![gallery_id, site, a.to_json(), now_ms],
    )?;
    Ok(true)
}

/// How many galleries are out of review for the AI check's searches.
pub fn ai_searches_waiting(conn: &Connection) -> Result<usize> {
    Ok(conn.query_row(
        &format!("SELECT COUNT(*) FROM lookup_queue WHERE state='pending' AND {IS_AI_SEARCH}"),
        [],
        |r| r.get::<_, i64>(0),
    )? as usize)
}

/// Every gallery out of review for the AI check's searches goes back, with what they found so far.
fn ai_searches_back(conn: &Connection) -> Result<usize> {
    let rows: Vec<(i64, String, String, i64, i64)> = {
        let mut st = conn.prepare(&format!(
            "SELECT q.gallery_id, q.site, q.remote, g.page_count, q.updated_at FROM lookup_queue q JOIN galleries g ON g.id=q.gallery_id WHERE q.state='pending' AND q.{IS_AI_SEARCH}"
        ))?;
        let r = st.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        r.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    for (g, site, remote, pages, at) in &rows {
        if let Some(a) = AiSearch::parse(remote) {
            a.back(conn, *g, site, *pages, *at)?;
        }
    }
    Ok(rows.len())
}

/// Run until the queue is empty, halted, capped, or `cancel` is set. Returns the last step.
pub fn run(
    conn: &Connection,
    provider: &dyn Provider,
    transport: &dyn Transport,
    clock: &dyn Clock,
    settings: &Settings,
    cookie: Option<&str>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Step> {
    loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Step::Wait(0));
        }
        match step(conn, provider, transport, clock, settings, cookie)? {
            // Sleep in short slices so a cancel is noticed quickly.
            Step::Wait(ms) | Step::BackedOff(ms) => clock.sleep_ms(ms.min(1000)),
            Step::Searched | Step::Fetched(_) => {}
            end => return Ok(end),
        }
    }
}

/// How each site ended a [`run_sites`] pass.
pub type Ends = Vec<(&'static str, Step)>;

/// Work through several sites' queues together until every one is empty,
/// stopped, capped, or `cancel` is set. Each site keeps its own pace (sister
/// sites share one); while all of them are waiting, this sleeps.
pub fn run_sites(
    conn: &Connection,
    sites: &[&dyn Provider],
    transport: &dyn Transport,
    clock: &dyn Clock,
    settings: &dyn Fn(&str) -> Settings,
    cookie: &dyn Fn(&str) -> Option<String>,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Ends> {
    run_sites_reading(
        conn,
        sites,
        &[],
        transport,
        clock,
        settings,
        cookie,
        cancel,
        &|_, _| {},
    )
}

/// `run_sites`, with `readers` too: sites switched off for searching that only read the
/// metadata of galleries linked to them (see `step_in`). Without this, such galleries
/// waited forever, with nothing said.
/// `on_stop` is told each site that stops (a ban, a refusal) and why, when it does, once per run,
/// while the other sites carry on.
#[allow(clippy::too_many_arguments)]
pub fn run_sites_reading(
    conn: &Connection,
    sites: &[&dyn Provider],
    readers: &[&dyn Provider],
    transport: &dyn Transport,
    clock: &dyn Clock,
    settings: &dyn Fn(&str) -> Settings,
    cookie: &dyn Fn(&str) -> Option<String>,
    cancel: &std::sync::atomic::AtomicBool,
    on_stop: &dyn Fn(&str, &str),
) -> Result<Ends> {
    let all: Vec<(&dyn Provider, bool)> = sites
        .iter()
        .map(|p| (*p, true))
        .chain(readers.iter().map(|p| (*p, false)))
        .collect();
    let cookies: Vec<Option<String>> = all.iter().map(|(p, _)| cookie(p.site())).collect();
    let settings: Vec<Settings> = all.iter().map(|(p, _)| settings(p.pace_key())).collect();
    let mut told: Vec<&str> = Vec::new();
    // Sister sites take turns: they share one pace, so whichever comes first when its wait is
    // over has the request, and the same one always first would leave the others none.
    let mut order: Vec<usize> = (0..all.len()).collect();
    // What it is doing with nothing in the queue, counted again after each request.
    let mut doing: Option<Option<String>> = None;
    let mut background = false;
    loop {
        let mut ends: Ends = Vec::new();
        let mut wait: Option<i64> = None;
        let mut asked: Vec<usize> = Vec::new();
        for &i in &order {
            let (p, search) = &all[i];
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(all.iter().map(|(p, _)| (p.site(), Step::Wait(0))).collect());
            }
            // What is read in the background comes after what waits in a sister's queue too.
            let mut background = true;
            for (j, (sister, search)) in all.iter().enumerate() {
                if j != i && sister.pace_key() == p.pace_key() {
                    background &= !has_waiting(conn, sister.site(), *search)?;
                }
            }
            let step = step_in(
                conn,
                *p,
                transport,
                clock,
                &settings[i],
                cookies[i].as_deref(),
                *search,
                background,
            )?;
            // A site resumed while the others ran (a ban that ended) says its next stop again.
            if !matches!(step, Step::Halted(_)) {
                told.retain(|s| *s != p.site());
            }
            match step {
                Step::Searched | Step::Fetched(_) => asked.push(i),
                Step::Wait(ms) | Step::BackedOff(ms) => wait = Some(wait.map_or(ms, |w| w.min(ms))),
                end => {
                    if let (Step::Halted(why), false) = (&end, told.contains(&p.site())) {
                        told.push(p.site());
                        on_stop(p.site(), why);
                    }
                    ends.push((p.site(), end))
                }
            }
        }
        if !asked.is_empty() {
            doing = None;
        }
        let mut queued = false;
        let mut comparing = false;
        for (p, search) in &all {
            queued |= has_waiting(conn, p.site(), *search)?;
            comparing |= compare::waiting(conn, p.site())? > 0;
        }
        let what = if queued {
            let waiting: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM lookup_queue WHERE state IN ('pending', 'identified')",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            format!("{waiting} galleries waiting")
        } else if comparing {
            "comparing pages with the site's".to_string()
        } else {
            let next = doing.get_or_insert_with(|| {
                let sites: Vec<_> = all
                    .iter()
                    .zip(settings.iter().zip(&cookies))
                    .map(|((p, _), (s, c))| (*p, s.cap(), c.is_some()))
                    .collect();
                background_doing(conn, &sites, clock.now_ms())
            });
            // Nobody waits for this. (Kept so at its end, with nothing left to read.)
            background |= next.is_some();
            next.clone().unwrap_or_else(|| "finishing".into())
        };
        background &= !queued && !comparing;
        L::in_background(background);
        if !asked.is_empty() {
            order.sort_by_key(|i| asked.contains(i));
            L::progress(format!("Online lookup: {what}"));
            continue;
        }
        if let Some(ms) = wait.filter(|ms| *ms >= 2000) {
            L::progress(format!(
                "Online lookup: {what}, next request in {} s",
                ms / 1000
            ));
        }
        match wait {
            // Sleep in short slices so a cancel is noticed quickly.
            Some(ms) => clock.sleep_ms(ms.min(1000)),
            None => {
                // In the order the sites were given.
                ends.sort_by_key(|e| all.iter().position(|(p, _)| p.site() == e.0));
                return Ok(ends);
            }
        }
    }
}

/// Something read in the background while the queue is empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    Comments,
    Notes,
    Chapters,
}

impl Background {
    pub fn label(self) -> &'static str {
        match self {
            Background::Comments => "uploader comments",
            Background::Notes => "favorite notes",
            Background::Chapters => "Koakuma's chapters",
        }
    }
}

/// What a run would read in the background on this site next, by the settings, with this many
/// requests allowed a day (`i64::MAX`: whatever today's count is). In the order `step_in` goes by.
pub fn background_next(
    conn: &Connection,
    provider: &dyn Provider,
    cap: i64,
    signed_in: bool,
    now_ms: i64,
) -> Option<Background> {
    let used = conn
        .query_row(
            "SELECT used_today FROM lookup_sites WHERE site=?1 AND day=?2",
            params![provider.pace_key(), now_ms.div_euclid(86_400_000)],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let notes = || {
        signed_in
            && used < cap / 2
            && pandeh_core::db::get_setting(conn, NOTES_SETTING).as_deref() == Some("1")
            && notes_left(conn, provider, now_ms).is_ok_and(|n| n > 0)
    };
    if matches!(next_comment(conn, provider, used, cap), Ok(Some(_))) {
        Some(Background::Comments)
    } else if notes() {
        Some(Background::Notes)
    } else if matches!(
        next_chapters(conn, provider, used, cap, now_ms),
        Ok(Some(_))
    ) {
        Some(Background::Chapters)
    } else {
        None
    }
}

/// What a run on these sites (each with its requests allowed a day, and whether it is signed
/// in to) reads in the background, and how much of it is left. `None`: nothing.
pub fn background_doing(
    conn: &Connection,
    sites: &[(&dyn Provider, i64, bool)],
    now_ms: i64,
) -> Option<String> {
    let (what, p) = sites.iter().find_map(|(p, cap, signed_in)| {
        Some((background_next(conn, *p, *cap, *signed_in, now_ms)?, *p))
    })?;
    let left = match what {
        Background::Comments => comments_left(conn, p).unwrap_or(0),
        Background::Chapters => chapters_left(conn, p, now_ms).unwrap_or(0),
        // A list read by the page: how many there are isn't known.
        Background::Notes => 0,
    };
    let left = if left > 0 {
        format!(" ({left} left)")
    } else {
        String::new()
    };
    Some(format!("reading {}{left}", what.label()))
}

/// Whether galleries wait in a site's queue for something a run would do now.
fn has_waiting(conn: &Connection, site: &str, search: bool) -> Result<bool> {
    let states = if search {
        "'pending', 'identified'"
    } else {
        "'identified'"
    };
    let queued: bool = conn
        .prepare_cached(&format!(
            "SELECT EXISTS(SELECT 1 FROM lookup_queue WHERE site=?1 AND state IN ({states}) AND {NOT_MARKED})"
        ))?
        .query_row([site], |r| r.get(0))?;
    Ok(queued || compare::waiting(conn, site)? > 0)
}

/// A match waiting for the user's decision.
#[derive(Clone, Debug)]
pub struct Review {
    pub gallery_id: i64,
    pub site: String,
    pub local_title: String,
    pub local_pages: i64,
    pub confidence: f64,
    pub candidates: Vec<Candidate>,
    /// Metadata of the first candidate (title, pages, cover).
    pub metadata: Option<Metadata>,
    /// Page counts of the site's versions read back, newest first (none matched this copy).
    pub versions: Vec<i64>,
    /// Page numbers missing here: gaps in the copy's numbering (see `missing_numbers`).
    pub missing: Vec<i64>,
    /// Pages here that look like another page over again (see `repeated_here`).
    pub repeated: i64,
    /// When it was searched (ms).
    pub searched_at: i64,
    /// The gallery's title in the library and whether it was edited by hand, for showing
    /// (`local_title` is the folder name the matching uses).
    pub display_title: String,
    pub title_edited: bool,
    pub title_jpn: String,
    /// Found by the maker search (the artist or circle's name alone), not by the title.
    pub by_maker: bool,
}

/// Matches waiting for review, on every site. Candidates in another language than the folder
/// name says (or, when it names none, outside the accepted languages) are left out; an entry left with none counts as not found.
pub fn reviews(conn: &Connection) -> Result<Vec<Review>> {
    reviews_some(conn, "", 300)
}

/// Every match waiting for review (not only the first 300 `reviews` shows), or one
/// gallery's (`gallery`), for the model's check.
pub fn reviews_all(conn: &Connection, gallery: Option<i64>) -> Result<Vec<Review>> {
    match gallery {
        Some(g) => reviews_some(conn, &format!("AND q.gallery_id={g}"), 50),
        None => reviews_some(conn, "", 1_000_000),
    }
}

fn reviews_some(conn: &Connection, only: &str, limit: usize) -> Result<Vec<Review>> {
    let accepted = accepted_languages(conn);
    let favorites = favorite_gids(conn);
    let mut st = conn.prepare(&format!(
        "SELECT q.gallery_id, g.folder_name, g.page_count, q.confidence, q.remote, q.site, q.updated_at, g.display_title, g.title_source<>0, g.site_title_jpn,
                COALESCE((SELECT e.detail=?1 FROM lookup_events e WHERE e.gallery_id=q.gallery_id AND e.site=q.site AND e.kind='review' ORDER BY e.id DESC LIMIT 1), 0) FROM lookup_queue q
         JOIN galleries g ON g.id=q.gallery_id WHERE q.state='review'
           -- Marked for deletion: nothing to decide (it comes back if taken off the queue).
           AND NOT EXISTS (SELECT 1 FROM delete_queue d WHERE d.gallery_id=q.gallery_id) {only}
         ORDER BY q.confidence DESC LIMIT {limit}",
    ))?;
    let rows = st.query_map([MAKER_DETAIL], |r| {
        Ok((
            (
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get::<_, String>(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ),
            r.get::<_, bool>(10)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (
            (
                gallery_id,
                local_title,
                local_pages,
                confidence,
                remote,
                site,
                searched_at,
                display_title,
                title_edited,
                title_jpn,
            ),
            by_maker,
        ): (
            (
                i64,
                String,
                i64,
                f64,
                String,
                String,
                i64,
                String,
                bool,
                String,
            ),
            bool,
        ) = row?;
        let v: Value = serde_json::from_str(&remote).unwrap_or(Value::Null);
        let mut candidates: Vec<Candidate> = v["candidates"]
            .as_array()
            .map(|a| a.iter().filter_map(candidate_from).collect())
            .unwrap_or_default();
        let mut metadata = metadata_from(&v["metadata"]);
        // Entries queued before languages were compared: hide the ones in another language.
        let local = Bracketed::of(&local_title);
        let first = candidates.first().map(|c| c.id.clone());
        candidates.retain(|c| language_ok(&local, c, &accepted));
        mark_favorites(&mut candidates, &favorites);
        if candidates.first().map(|c| c.id.clone()) != first {
            metadata = None;
        }
        if candidates.is_empty() {
            not_found(conn, gallery_id, &site, 0.0, pandeh_core::now_ms())?;
            continue;
        }
        let versions = v["versions"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        let missing = missing_here(conn, gallery_id);
        let repeated = repeated_here(conn, gallery_id);
        out.push(Review {
            gallery_id,
            site,
            local_title,
            local_pages,
            confidence,
            candidates,
            metadata,
            versions,
            missing,
            repeated,
            searched_at,
            display_title,
            title_edited,
            title_jpn,
            by_maker,
        });
    }
    Ok(out)
}

/// Accept a reviewed match. When the candidate's tags are already known (the
/// first one's metadata, or any one shown by the Extended layout) they are
/// applied now; otherwise the choice goes back through the queue to be fetched.
pub fn accept(conn: &Connection, review: &Review, candidate: usize, now_ms: i64) -> Result<()> {
    let Some(c) = review.candidates.get(candidate) else {
        return Ok(());
    };
    let pages = c
        .listing
        .as_ref()
        .map(|l| l.pages)
        .or_else(|| {
            review
                .metadata
                .as_ref()
                .filter(|_| candidate == 0)
                .map(|m| m.pages)
        })
        .unwrap_or(0);
    verdict(
        conn,
        now_ms,
        review.gallery_id,
        &review.site,
        stats::ACCEPT,
        Some(candidate as i64),
        Some((&c.title, pages)),
    )?;
    pandeh_core::internal::reviewed(conn, review.gallery_id, false)?;
    // More pages than this copy (pages lost here counted in) on a site that keeps versions:
    // the version with this copy's pages is the one linked (the newer one then shows as
    // its newer version), read through the queue. Pages not known yet: read there too.
    let target = review.local_pages + review.missing.len() as i64;
    if (pages > target || pages == 0) && provider(&review.site).is_some_and(|p| p.has_versions()) {
        let remote = Value::Array(vec![candidate_json(c)]);
        conn.execute(
            "UPDATE lookup_queue SET state='identified', detail=?2, remote=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
            params![review.gallery_id, CHOSEN_VERSIONS, remote.to_string(), now_ms, review.site],
        )?;
        return Ok(());
    }
    // The results page may already have shown this candidate's tags.
    let known = match (&review.metadata, candidate) {
        (Some(m), 0) => Some(m),
        _ => c.listing.as_ref().filter(|l| {
            !l.tags.is_empty() && !provider(&review.site).is_some_and(|p| p.lists_some_tags())
        }),
    };
    match known {
        Some(m) => {
            apply(
                conn,
                review.gallery_id,
                &review.site,
                &review.local_title,
                &c.url,
                m,
            )?;
            conn.execute("UPDATE lookup_queue SET state='done', detail='', updated_at=?2 WHERE gallery_id=?1 AND site=?3", params![review.gallery_id, now_ms, review.site])?;
        }
        _ => {
            let remote = Value::Array(vec![candidate_json(c)]);
            conn.execute(
                "UPDATE lookup_queue SET state='identified', detail='chosen', remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                params![review.gallery_id, remote.to_string(), now_ms, review.site],
            )?;
        }
    }
    Ok(())
}

/// None of the candidates is this gallery.
/// Score the matches waiting for review again with the current matching, without
/// asking the site: what the search found is kept with them. Ones that now clear
/// `threshold`, with their tags known from the results page, are accepted as the
/// lookup would have; the rest keep waiting, re-ordered. Returns how many were accepted.
pub fn rescore_reviews(conn: &Connection, threshold: f64, now_ms: i64) -> Result<ReChecked> {
    let rows: Vec<(i64, String, String, i64, String)> = {
        let mut st = conn.prepare(
            "SELECT q.gallery_id, q.site, g.folder_name, g.page_count, q.remote FROM lookup_queue q JOIN galleries g ON g.id=q.gallery_id WHERE q.state='review'",
        )?;
        let rows = st.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let accepted_langs = accepted_languages(conn);
    let favorites = favorite_gids(conn);
    let mut out = ReChecked::default();
    for (gallery, site, title, local_pages, remote) in rows {
        let Ok(mut v) = serde_json::from_str::<Value>(&remote) else {
            continue;
        };
        let mut found: Vec<Candidate> = v["candidates"]
            .as_array()
            .map(|a| a.iter().filter_map(candidate_from).collect())
            .unwrap_or_default();
        let local = Bracketed::of(&title);
        found.retain(|c| language_ok(&local, c, &accepted_langs));
        mark_favorites(&mut found, &favorites);
        if found.is_empty() {
            continue;
        }
        for c in &mut found {
            c.score = title_score(&title, &c.title) * local.agreement(&Bracketed::of_candidate(c));
        }
        let confidence = |c: &Candidate| candidate_confidence(c, local_pages);
        found.sort_by(|a, b| confidence(b).total_cmp(&confidence(a)));
        let top = confidence(&found[0]);
        let target = local_pages + missing_here(conn, gallery).len() as i64;
        // Read back as far as the old limit, still with more pages: back to the queue to read further.
        let seen: Vec<i64> = v["versions"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        if seen.len() > OLD_WALK_MAX && seen.last().is_some_and(|&p| p > target) {
            let list = Value::Array(found.iter().map(candidate_json).collect());
            conn.execute(
                "UPDATE lookup_queue SET state='identified', detail='', remote=?2, confidence=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
                params![gallery, list.to_string(), top, now_ms, site],
            )?;
            out.to_versions += 1;
            continue;
        }
        let some_tags = provider(&site).is_some_and(|p| p.lists_some_tags());
        match found[0].listing.clone().filter(|l| !l.tags.is_empty()) {
            // Its tags aren't all known: back to the queue to be read, and matched there.
            Some(_) if top >= threshold && some_tags => {
                let list = Value::Array(found.iter().map(candidate_json).collect());
                conn.execute(
                    "UPDATE lookup_queue SET state='identified', detail='', remote=?2, confidence=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
                    params![gallery, list.to_string(), top, now_ms, site],
                )?;
                out.to_versions += 1;
            }
            Some(l) if top >= threshold => {
                outcome(
                    conn,
                    now_ms,
                    gallery,
                    &site,
                    stats::AUTO,
                    "recheck",
                    top,
                    Some((&l.title, l.pages)),
                )?;
                apply(conn, gallery, &site, &title, &found[0].url, &l)?;
                pandeh_core::internal::auto_matched(conn, gallery)?;
                conn.execute(
                    "UPDATE lookup_queue SET state='done', confidence=?2, remote='', detail='', updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                    params![gallery, top, now_ms, site],
                )?;
                L::info(
                    "lookup",
                    format!("Re-checked and matched {title} ({:.0}%)", top * 100.0),
                );
                out.accepted += 1;
            }
            // More pages on the site, title right, and its versions not read yet: back to the queue to read them.
            Some(l)
                if l.pages > target && found[0].score >= WALK_MIN && v["versions"].is_null() =>
            {
                let list = Value::Array(found.iter().map(candidate_json).collect());
                conn.execute(
                    "UPDATE lookup_queue SET state='identified', detail='', remote=?2, confidence=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
                    params![gallery, list.to_string(), top, now_ms, site],
                )?;
                out.to_versions += 1;
            }
            _ => {
                v["candidates"] = Value::Array(found.iter().map(candidate_json).collect());
                conn.execute("UPDATE lookup_queue SET confidence=?2, remote=?3 WHERE gallery_id=?1 AND site=?4", params![gallery, top, v.to_string(), site])?;
            }
        }
    }
    Ok(out)
}

/// What re-checking the reviews did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReChecked {
    /// Matched now.
    pub accepted: usize,
    /// Sent back to the queue to read their older versions (needs the lookup to run).
    pub to_versions: usize,
}

pub fn reject(conn: &Connection, gallery_id: i64, site: &str, now_ms: i64) -> Result<()> {
    verdict(conn, now_ms, gallery_id, site, stats::REJECT, None, None)?;
    pass_on(conn, gallery_id, site, 0.0, now_ms)?;
    Ok(())
}

/// "None of these", and no link entered for now: marked reviewed and skipped
/// (`internal:skipped`, to come back to), and handed to the next site in line.
pub fn skip(conn: &Connection, gallery_id: i64, site: &str, now_ms: i64) -> Result<()> {
    verdict(conn, now_ms, gallery_id, site, stats::SKIP, None, None)?;
    pass_on(conn, gallery_id, site, 0.0, now_ms)?;
    pandeh_core::internal::reviewed(conn, gallery_id, true)
}

/// "None of these", but the user knows where it is: the review is settled (not
/// passed on to other sites) and the link is used instead, as by `link_by_hand`.
pub fn link_instead(
    conn: &Connection,
    review: &Review,
    url: &str,
    fetch: bool,
    now_ms: i64,
) -> Result<Option<&'static dyn Provider>> {
    verdict(
        conn,
        now_ms,
        review.gallery_id,
        &review.site,
        stats::ELSEWHERE,
        None,
        Some((url, 0)),
    )?;
    conn.execute(
        "UPDATE lookup_queue SET state='none', then_sites='', updated_at=?3 WHERE gallery_id=?1 AND site=?2",
        params![review.gallery_id, review.site, now_ms],
    )?;
    pandeh_core::internal::reviewed(conn, review.gallery_id, false)?;
    link_by_hand(conn, review.gallery_id, url, fetch, now_ms)
}

/// A queue entry reading the link a gallery has left, after a wrong one was taken off: its
/// tags replace that site's rather than joining them.
const RELINKED: &str = "relinked";

/// Two sites whose metadata is one and the same (E-Hentai and ExHentai).
fn same_family(a: &str, b: &str) -> bool {
    a == b || (site_rank(a) != usize::MAX && site_rank(a) == site_rank(b))
}

/// Take off the tags a gallery has from `site` (or its sister site), with the event its title
/// there gave; the folder name's own event comes back. Tags the user added stay.
fn drop_site_tags(conn: &Connection, gallery_id: i64, site: &str) -> Result<()> {
    let sites: Vec<String> = conn
        .prepare_cached(
            "SELECT DISTINCT site FROM gallery_tags WHERE gallery_id=?1 AND source=0 AND site<>''",
        )?
        .query_map([gallery_id], |r| r.get(0))?
        .collect::<pandeh_core::rusqlite::Result<_>>()?;
    for s in sites.iter().filter(|s| same_family(s, site)) {
        conn.execute(
            "DELETE FROM gallery_tags WHERE gallery_id=?1 AND source=0 AND site=?2
               AND tag_id NOT IN (SELECT id FROM tags WHERE namespace='internal')",
            params![gallery_id, s],
        )?;
    }
    conn.execute(
        "DELETE FROM gallery_tags WHERE gallery_id=?1 AND source=0
           AND tag_id IN (SELECT id FROM tags WHERE namespace=?2)",
        params![gallery_id, meta::EVENT],
    )?;
    let folder: String = conn.query_row(
        "SELECT folder_name FROM galleries WHERE id=?1",
        [gallery_id],
        |r| r.get(0),
    )?;
    for (ns, name) in meta::parse_folder_name(&folder).tags {
        if ns == meta::EVENT {
            tags::add(conn, gallery_id, &ns, &name, tags::SOURCE_IMPORTED)?;
        }
    }
    Ok(())
}

/// Take a link off a gallery, and with it what came from there: `remove_source` alone leaves
/// the wrong gallery's tags behind. With another link left to that site, the two galleries'
/// tags can't be told apart, so (with `fetch`) that one is queued to be read again and its
/// tags take their place then; with none left there they go now. The same gallery still
/// linked at its other address (e-hentai.org, exhentai.org) keeps everything. Returns
/// whether a link was queued to be read.
pub fn unlink(
    conn: &Connection,
    gallery_id: i64,
    url: &str,
    fetch: bool,
    now_ms: i64,
) -> Result<bool> {
    let (mut gone, left): (Vec<_>, Vec<_>) = pandeh_core::db::sources(conn, gallery_id)?
        .into_iter()
        .partition(|(u, _)| u == url);
    let site = gone.pop().map(|s| s.1).unwrap_or_default();
    let (owner, main, folder, title_source): (String, bool, String, i64) = conn.query_row(
        "SELECT meta_site, source_url IS ?2, folder_name, title_source FROM galleries WHERE id=?1",
        params![gallery_id, url],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let there: Vec<&(String, String)> = left
        .iter()
        .filter(|(_, s)| !site.is_empty() && same_family(s, &site))
        .collect();
    let id = |u: &str| recognize(u).map(|(_, c)| c.id);
    let same_gallery = there
        .iter()
        .any(|(u, _)| u == url || (id(u).is_some() && id(u) == id(url)));
    if site.is_empty() || same_gallery {
        pandeh_core::db::remove_source(conn, gallery_id, url)?;
        return Ok(false);
    }
    // The uploader's comment came from the main link.
    if main && same_family(&owner, &site) {
        conn.execute(
            "UPDATE galleries SET description='', comment_read_at=0 WHERE id=?1",
            [gallery_id],
        )?;
    }
    if there.is_empty() {
        drop_site_tags(conn, gallery_id, &site)?;
        if same_family(&owner, &site) {
            conn.execute(
                "UPDATE galleries SET meta_site='', site_title='', site_title_jpn='', site_pages=0,
                        site_rating=0, site_rating_at=0, site_size=0 WHERE id=?1",
                [gallery_id],
            )?;
            if title_source == 0 {
                conn.execute(
                    "UPDATE galleries SET display_title=?2 WHERE id=?1",
                    params![
                        gallery_id,
                        meta::parse_folder_name(&folder).title.unwrap_or(folder)
                    ],
                )?;
            }
        }
    }
    pandeh_core::db::remove_source(conn, gallery_id, url)?;
    // Its favorite category there, and its place among that gallery's versions.
    if pandeh_core::chain::gallery_ids(url).is_some() {
        pandeh_core::chain::forget(conn, gallery_id)?;
        conn.execute(
            "DELETE FROM gallery_tags WHERE gallery_id=?1 AND source=0 AND tag_id IN (SELECT id FROM tags WHERE namespace=?2)",
            params![gallery_id, FAVORITE_NS],
        )?;
        for (gid, _) in left
            .iter()
            .filter_map(|(u, _)| pandeh_core::chain::gallery_ids(u))
        {
            sync_favorite_tags(conn, gid)?;
        }
    }
    // Chosen, and not read yet: reading it now would link it again.
    conn.execute(
        "DELETE FROM lookup_queue WHERE gallery_id=?1 AND site=?2 AND state='identified'",
        params![gallery_id, site],
    )?;
    let next = there
        .into_iter()
        .chain(left.iter())
        .find_map(|(u, _)| recognize(u));
    let Some((p, c)) = next.filter(|_| fetch) else {
        return Ok(false);
    };
    let remote = Value::Array(vec![candidate_json(&c)]).to_string();
    conn.execute(
        "INSERT INTO lookup_queue(gallery_id, site, state, remote, detail, queued_at, updated_at) VALUES (?1, ?2, 'identified', ?3, ?5, ?4, ?4)
         ON CONFLICT(gallery_id, site) DO UPDATE SET state='identified', remote=?3, detail=?5, attempts=0, then_sites='', updated_at=?4",
        params![gallery_id, p.site(), remote, now_ms, RELINKED],
    )?;
    Ok(true)
}

/// Which site a link belongs to and the gallery it points at, if any site knows it.
pub fn recognize(url: &str) -> Option<(&'static dyn Provider, Candidate)> {
    providers()
        .into_iter()
        .find_map(|p| p.gallery_from_url(url).map(|c| (p, c)))
}

/// The user says this gallery is the one at `url`: keep the link and queue a
/// metadata request for it (paced like every other request). Returns the
/// site, or None when no site recognizes the link (it is still kept).
pub fn link_by_hand(
    conn: &Connection,
    gallery_id: i64,
    url: &str,
    fetch: bool,
    now_ms: i64,
) -> Result<Option<&'static dyn Provider>> {
    pandeh_core::internal::linked_by_hand(conn, gallery_id)?;
    // Searches still open or given up on are settled: it is linked now, so it counts as matched.
    conn.execute(
        "UPDATE lookup_queue SET state='done', detail='linked by hand', updated_at=?2 WHERE gallery_id=?1 AND state IN ('none', 'failed', 'review', 'pending')",
        params![gallery_id, now_ms],
    )?;
    let Some((p, c)) = recognize(url) else {
        pandeh_core::db::add_source(conn, gallery_id, url, "")?;
        return Ok(None);
    };
    pandeh_core::db::add_source(conn, gallery_id, &c.url, p.site())?;
    if fetch {
        let remote = Value::Array(vec![candidate_json(&c)]).to_string();
        conn.execute(
            "INSERT INTO lookup_queue(gallery_id, site, state, remote, detail, queued_at, updated_at) VALUES (?1, ?2, 'identified', ?3, 'chosen', ?4, ?4)
             ON CONFLICT(gallery_id, site) DO UPDATE SET state='identified', remote=?3, detail='chosen', attempts=0, then_sites='', updated_at=?4",
            params![gallery_id, p.site(), remote, now_ms],
        )?;
    }
    Ok(Some(p))
}

/// How long a linked gallery's versions stay checked before the background check reads them again.
pub const UPDATE_CHECK_DAYS: i64 = 7;

/// The background update check: queue up to `limit` linked galleries whose versions
/// have not been read for a week (never-read ones first) to have their metadata read
/// again, one request per batch. Only when the lookup has nothing else waiting, so it
/// always comes after searches and chosen matches. Returns how many were queued.
pub fn queue_update_checks(conn: &Connection, now_ms: i64, limit: usize) -> Result<usize> {
    let busy: i64 = conn.query_row(
        "SELECT COUNT(*) FROM lookup_queue WHERE state IN ('pending', 'identified')",
        [],
        |r| r.get(0),
    )?;
    if busy > 0 {
        return Ok(0);
    }
    let mut n = 0;
    // Every one due is looked through: those on sites without versions must not use up the limit.
    for (gid, url) in pandeh_core::chain::due(
        conn,
        now_ms - UPDATE_CHECK_DAYS * 86_400_000,
        i64::MAX as usize,
    )? {
        if n >= limit {
            break;
        }
        // Only a site that says a gallery's versions, by a link that is still its number there.
        let Some((p, c)) = recognize(&url).filter(|(p, _)| {
            p.has_versions() && !(p.site() == schale::SITE && schale::old_numbering(&url))
        }) else {
            continue;
        };
        let remote = Value::Array(vec![candidate_json(&c)]).to_string();
        conn.execute(
            "INSERT INTO lookup_queue(gallery_id, site, state, remote, detail, queued_at, updated_at) VALUES (?1, ?2, 'identified', ?3, 'refresh', ?4, ?4)
             ON CONFLICT(gallery_id, site) DO UPDATE SET state='identified', remote=?3, detail='refresh', attempts=0, then_sites='', updated_at=?4",
            params![gid, p.site(), remote, now_ms],
        )?;
        n += 1;
    }
    if n > 0 {
        L::info(
            "lookup",
            format!("Checking {n} linked galleries for newer versions"),
        );
    }
    Ok(n)
}

/// Queue every gallery that has a link to a known site for its metadata to be
/// read again (one metadata request per batch, no searches): tags added on the
/// site since, and whether its page count still agrees (`internal:page mismatch`).
/// Galleries already busy in the lookup are left alone. Returns how many were queued.
pub fn refresh_linked(conn: &Connection, now_ms: i64) -> Result<usize> {
    refresh(conn, now_ms, None)
}

/// `refresh_linked` for these galleries alone (the Lookup view's right-click on Matched).
pub fn refresh_some(conn: &Connection, galleries: &[i64], now_ms: i64) -> Result<usize> {
    refresh(conn, now_ms, Some(galleries))
}

fn refresh(conn: &Connection, now_ms: i64, only: Option<&[i64]>) -> Result<usize> {
    // Every link of each linked gallery, the main one first: the first of a site the lookup
    // reads is used.
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare(
            "SELECT g.id, s.url FROM galleries g JOIN gallery_sources s ON s.gallery_id=g.id
              WHERE g.missing=0 AND g.source_url IS NOT NULL
                AND NOT EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=g.id AND q.state IN ('pending', 'identified', 'review'))
              ORDER BY g.id, s.url <> g.source_url, s.added_at",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let only: Option<std::collections::HashSet<i64>> = only.map(|o| o.iter().copied().collect());
    let mut done: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut found: Vec<(i64, &str, String)> = Vec::new();
    for (gid, url) in rows {
        if done.contains(&gid) || only.as_ref().is_some_and(|o| !o.contains(&gid)) {
            continue;
        }
        let Some((p, c)) = recognize(&url) else {
            continue;
        };
        done.insert(gid);
        let remote = Value::Array(vec![candidate_json(&c)]).to_string();
        found.push((gid, p.site(), remote));
    }
    let n = pandeh_core::db::in_steps(conn, &found, |conn, (gid, site, remote)| {
        conn.prepare_cached(
            "INSERT INTO lookup_queue(gallery_id, site, state, remote, detail, queued_at, updated_at) VALUES (?1, ?2, 'identified', ?3, 'refresh', ?4, ?4)
             ON CONFLICT(gallery_id, site) DO UPDATE SET state='identified', remote=?3, detail='refresh', attempts=0, then_sites='', updated_at=?4",
        )?
        .execute(params![gid, site, remote, now_ms])?;
        Ok(())
    })?
    .done;
    L::info(
        "lookup",
        format!("Queued {n} linked galleries to read their metadata again"),
    );
    Ok(n)
}

// ---- Finding which version of a gallery a copy is ----------------------------------
//
// Searches only list a gallery's newest version. A copy downloaded before an update
// has fewer pages than it, which alone would leave it for review. The metadata reply
// names each version's parent, so the lookup reads back through the versions (one
// metadata request per step, many galleries per request; never a search) until it
// finds the one with this copy's page count, and links that version.

/// A queue entry walking back through a gallery's versions.
const WALKING: &str = "versions";
/// Title likeness (with makers agreeing) at which more pages on the site is taken
/// to be a newer version worth walking back from.
const WALK_MIN: f64 = 0.85;
/// Versions read back at most (an artist's collection updated for years has dozens).
const WALK_MAX: usize = 100;
/// The limit before: reviews that stopped there are read back further (`rescore_reviews`).
const OLD_WALK_MAX: usize = 10;
/// A queue entry picked by hand (or the AI check) with more pages than the copy: its older
/// versions are read for the one with the copy's pages, and that one is linked.
const CHOSEN_VERSIONS: &str = "chosen versions";

/// How a gallery waiting for its metadata was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chosen {
    /// By the search.
    No,
    /// Picked by hand, or re-read for a gallery already linked.
    Yes,
    /// Picked, with more pages than the copy (see CHOSEN_VERSIONS).
    Versions,
}

/// Page numbers missing from a gallery's file names: gaps in the run (`05`, `06`, `08`),
/// a page lost or deleted since it was downloaded. Empty when the names aren't a plain
/// numbered run (unnumbered, numbers repeated, or far apart), and for pages missing
/// before the first or after the last, which the numbering can't show.
pub fn missing_numbers(names: &[String]) -> Vec<i64> {
    let mut nums = Vec::with_capacity(names.len());
    for n in names {
        let base = n.rsplit(['/', '\\']).next().unwrap_or(n);
        let stem = base.rsplit_once('.').map_or(base, |(s, _)| s);
        // The last run of digits: "003", "page_07", "Title 2 - 015".
        let end = stem.rfind(|c: char| c.is_ascii_digit());
        let Some(end) = end else { return Vec::new() };
        let start = stem[..=end]
            .rfind(|c: char| !c.is_ascii_digit())
            .map_or(0, |i| i + 1);
        let Ok(v) = stem[start..=end].parse::<i64>() else {
            return Vec::new();
        };
        nums.push(v);
    }
    nums.sort_unstable();
    let len = nums.len();
    nums.dedup();
    if len < 3 || nums.len() != len {
        return Vec::new();
    }
    let (lo, hi) = (nums[0], nums[len - 1]);
    let gaps = (hi - lo + 1) as usize - len;
    // Far apart (dates, sizes, another scheme): not a run of pages.
    if gaps == 0 || gaps > len / 4 + 1 {
        return Vec::new();
    }
    (lo..=hi)
        .filter(|v| nums.binary_search(v).is_err())
        .collect()
}

/// Page numbers missing from a gallery here (see `missing_numbers`).
pub fn missing_here(conn: &Connection, gallery: i64) -> Vec<i64> {
    let names: Vec<String> = pandeh_core::query::pages(conn, gallery)
        .map(|p| p.into_iter().map(|p| p.filename).collect())
        .unwrap_or_default();
    missing_numbers(&names)
}

/// Pages of a gallery whose file is exactly as large as another page's: two downloads of it
/// in one folder. None for a few of them (pages repeated on purpose, or by chance).
pub fn repeated_here(conn: &Connection, gallery: i64) -> i64 {
    let (all, sizes): (i64, i64) = conn
        .prepare_cached("SELECT COUNT(*), COUNT(DISTINCT size_bytes) FROM pages WHERE gallery_id=?1 AND size_bytes>0")
        .and_then(|mut st| st.query_row([gallery], |r| Ok((r.get(0)?, r.get(1)?))))
        .unwrap_or((0, 0));
    let n = all - sizes;
    if n >= 3 && n * 7 >= all {
        n
    } else {
        0
    }
}

#[derive(Clone, Debug)]
struct Walk {
    /// What the search found, for the review if no version matches.
    candidates: Vec<Candidate>,
    /// The newest version's metadata, for that review.
    newest: Value,
    /// Page counts of the versions read so far, newest first.
    seen: Vec<i64>,
    /// The title likeness found against the newest version.
    score: f64,
    /// The version to read next.
    next: Candidate,
    /// Picked by hand or by the AI check: with no version of this copy's pages, the one
    /// picked (the newest, at `newest_url`) is linked instead of going back to review.
    chosen: bool,
    newest_url: String,
}

impl Walk {
    fn to_json(&self) -> Value {
        json!({"candidates": self.candidates.iter().map(candidate_json).collect::<Vec<_>>(), "newest": self.newest,
               "seen": self.seen, "score": self.score, "next": candidate_json(&self.next),
               "chosen": self.chosen, "newest_url": self.newest_url})
    }

    fn from_json(v: &Value) -> Option<Walk> {
        Some(Walk {
            candidates: v["candidates"]
                .as_array()?
                .iter()
                .filter_map(candidate_from)
                .collect(),
            newest: v["newest"].clone(),
            seen: v["seen"]
                .as_array()?
                .iter()
                .filter_map(Value::as_i64)
                .collect(),
            score: v["score"].as_f64().unwrap_or(0.0),
            next: candidate_from(&v["next"])?,
            chosen: v["chosen"].as_bool().unwrap_or(false),
            newest_url: v["newest_url"].as_str().unwrap_or("").to_string(),
        })
    }
}

/// A version's link on its site (`at`: the address before /g/); Koakuma's have no key.
fn version_url(at: &str, gid: i64, key: &str) -> String {
    if key.is_empty() {
        format!("{at}/g/{gid}")
    } else {
        format!("{at}/g/{gid}/{key}/")
    }
}

/// The parent version of `of`, as a candidate (same site, same title for now).
fn version_candidate(of: &Candidate, (gid, key): (i64, String)) -> Candidate {
    let url = match of.url.find("/g/") {
        Some(i) => version_url(&of.url[..i], gid, &key),
        None => of.url.clone(),
    };
    Candidate {
        id: gid.to_string(),
        token: key,
        title: of.title.clone(),
        url,
        score: of.score,
        listing: None,
        favorite: of.favorite,
        cover_match: of.cover_match,
        favcat: String::new(),
    }
}

/// One version read: is it this copy? Linked if its page count matches (`pages`: the
/// copy's, pages lost here counted in); otherwise on to its parent, or, at the end (a
/// version with fewer pages, the first version, or far enough back), to review with what
/// was seen, or, when picked, the one picked is linked.
#[allow(clippy::too_many_arguments)]
fn walk_step(
    conn: &Connection,
    provider: &dyn Provider,
    site: &str,
    gallery: i64,
    local: &str,
    pages: i64,
    mut w: Walk,
    top: &Candidate,
    m: &Metadata,
    now: i64,
) -> Result<()> {
    w.seen.push(m.pages);
    if m.pages == pages {
        apply(conn, gallery, site, local, &top.url, m)?;
        // Picked by hand or the AI check: counted as theirs already (see `accept`).
        if !w.chosen {
            pandeh_core::internal::auto_matched(conn, gallery)?;
            outcome(
                conn,
                now,
                gallery,
                site,
                stats::AUTO,
                "version",
                w.score,
                Some((&m.title, m.pages)),
            )?;
        }
        L::info(
            "lookup",
            format!(
                "{}: matched {local} to an older version of the gallery ({} pages, like this copy)",
                provider.name(),
                m.pages
            ),
        );
        conn.execute(
            "UPDATE lookup_queue SET state='done', confidence=?2, remote='', detail='', updated_at=?3 WHERE gallery_id=?1 AND site=?4",
            params![gallery, w.score, now, site],
        )?;
        return Ok(());
    }
    // Answered with another gallery (merged into it): that would lead round in a circle.
    let parent = m
        .versions
        .as_ref()
        .and_then(|v| v.parent.clone())
        .filter(|_| m.moved_from.is_none());
    match parent.filter(|_| m.pages > pages && w.seen.len() <= WALK_MAX) {
        Some(p) => {
            w.next = version_candidate(top, p);
            conn.execute(
                "UPDATE lookup_queue SET remote=?2, updated_at=?3 WHERE gallery_id=?1 AND site=?4",
                params![gallery, w.to_json().to_string(), now, site],
            )?;
            Ok(())
        }
        None => walk_end(conn, provider, site, gallery, local, pages, &w, now),
    }
}

/// No version has this copy's pages: the one picked is linked, or it goes to review.
#[allow(clippy::too_many_arguments)]
fn walk_end(
    conn: &Connection,
    provider: &dyn Provider,
    site: &str,
    gallery: i64,
    local: &str,
    pages: i64,
    w: &Walk,
    now: i64,
) -> Result<()> {
    let newest = metadata_from(&w.newest);
    if w.chosen {
        if let (Some(newest), false) = (newest, w.newest_url.is_empty()) {
            apply(conn, gallery, site, local, &w.newest_url, &newest)?;
            L::info("lookup", format!("{}: no version has the {pages} pages of {local}; linked the one picked ({} pages)", provider.name(), newest.pages));
        }
        conn.execute("UPDATE lookup_queue SET state='done', remote='', detail='', updated_at=?2 WHERE gallery_id=?1 AND site=?3", params![gallery, now, site])?;
        return Ok(());
    }
    // An incomplete download, or another gallery after all.
    L::info(
        "lookup",
        format!(
            "{}: {local} needs a review: no version on the site has its {pages} pages",
            provider.name()
        ),
    );
    let confidence =
        w.score * page_factor(w.seen[0], pages) * newest.as_ref().map_or(1.0, repost_factor);
    let newest = newest.as_ref().map(|n| (n.title.as_str(), n.pages));
    outcome(
        conn,
        now,
        gallery,
        site,
        stats::REVIEW,
        "version",
        confidence,
        newest,
    )?;
    let remote = json!({"candidates": w.candidates.iter().map(candidate_json).collect::<Vec<_>>(), "metadata": w.newest, "versions": w.seen});
    conn.execute(
        "UPDATE lookup_queue SET state='review', detail='', confidence=?2, remote=?3, updated_at=?4 WHERE gallery_id=?1 AND site=?5",
        params![gallery, confidence, remote.to_string(), now, site],
    )?;
    Ok(())
}

/// Galleries marked for deletion are left alone: not searched for, not read, not
/// offered as matches (for a query over `lookup_queue` or one with a `gallery_id`).
const NOT_MARKED: &str = "gallery_id NOT IN (SELECT gallery_id FROM delete_queue)";
