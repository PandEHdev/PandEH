//! Koakuma (koakuma.moe, mirror koakuma.si). Its pages sit behind a browser check, but it has a public API
//! (`/api/v1`, JSON:API), which the lookup searches and reads with the user's API key:
//! without one the API answers every gallery request with its age gate, and only a
//! key's member is shown a gallery's tags. The browser companion still sends what a
//! gallery page shows when Download or "Send to PandEH" is clicked.
//!
//! It numbered its galleries anew when it took over from its predecessor (whose site id,
//! `schale`, it keeps in the database): an old link (`/g/<id>/<key>`) is answered with a
//! redirect to the gallery's new one (`/g/<new id>`, no key), and the old numbers now
//! belong to other galleries. So an old link (with a key, or on an old address, as in
//! metadata files saved back then) is never taken for a new one with the same number, and
//! [`update_old_links`] replaces the library's old links with the new ones.

use crate::{
    Candidate, Failure, Metadata, Provider, Response, Settings, SignInField, Transport,
    VersionLinks,
};
use pandeh_core::chapters::Chapter;
use serde_json::Value;

pub const SITE: &str = "schale";
/// The site's addresses, the main one first; the last two are gone, known only so that old
/// links become Koakuma's.
pub const HOSTS: &[&str] = &["koakuma.moe", "koakuma.si", OLD_HOSTS[0], OLD_HOSTS[1]];
const OLD_HOSTS: [&str; 2] = ["niyaniya.moe", "schale.network"];
const SITE_URL: &str = "https://koakuma.moe";
/// The API, on the main address.
const API: &str = "https://koakuma.moe/api/v1/";

pub struct Schale;
pub static SCHALE: Schale = Schale;

/// The API key, sent as `Authorization: Bearer` (see [`crate::net`]), never as a cookie.
pub const API_KEY: SignInField = SignInField {
    name: "api_key",
    label: "API key",
    secret: true,
    required: true,
    check: check_key,
};

fn check_key(v: &str) -> Option<&'static str> {
    if v.chars().any(char::is_whitespace) {
        Some("has spaces in it: copy just the key")
    } else if v.len() < 16 {
        Some("looks too short for a key")
    } else {
        None
    }
}

/// A link from before Koakuma numbered its galleries anew: with a gallery key, or on one
/// of the old addresses. Its number is not Koakuma's.
pub fn old_numbering(url: &str) -> bool {
    match SCHALE.gallery_from_url(url) {
        Some(c) => !c.token.is_empty() || OLD_HOSTS.iter().any(|h| url.contains(&format!("{h}/"))),
        None => false,
    }
}

/// The library's links in the old numbering: (gallery, link).
pub fn old_links(conn: &pandeh_core::rusqlite::Connection) -> anyhow::Result<Vec<(i64, String)>> {
    let mut st = conn.prepare("SELECT gallery_id, url FROM gallery_sources WHERE url LIKE '%/g/%' AND (url LIKE '%koakuma.%' OR url LIKE '%niyaniya.moe/%' OR url LIKE '%schale.network/%')")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    Ok(rows.flatten().filter(|(_, u)| old_numbering(u)).collect())
}

/// The new link from Koakuma's answer to an old one: its redirect's `Location`
/// (`https://koakuma.moe/g/90060`, or the path alone).
pub fn new_link(location: &str) -> Option<String> {
    let path = location.strip_prefix(SITE_URL).unwrap_or(location);
    let id = path.strip_prefix("/g/")?.trim_end_matches('/');
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| format!("{SITE_URL}/g/{id}"))
}

/// How an old link was answered: the redirect's status and `Location`.
pub type Resolve<'a> = &'a dyn Fn(&str) -> anyhow::Result<(u16, Option<String>)>;

/// What [`update_old_links`] did.
#[derive(Debug, Default, PartialEq)]
pub struct Updated {
    pub updated: usize,
    /// Koakuma has no new link for them (gone, or not moved): left as they were.
    pub left: usize,
    /// Stopped early (the site asked to slow down, or could not be reached): the rest wait.
    pub stopped: Option<String>,
}

/// Replace the library's old Koakuma links with the new ones: each old link is
/// asked for once, its redirect read (not followed: no page is loaded), with `wait`
/// between requests. Stops at the first sign of trouble; what's left waits for next time.
pub fn update_old_links(
    conn: &pandeh_core::rusqlite::Connection,
    resolve: Resolve,
    wait: &dyn Fn(),
    stop: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<Updated> {
    let mut out = Updated::default();
    for (n, (gallery, old)) in old_links(conn)?.into_iter().enumerate() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            out.stopped = Some("PandEH is closing".into());
            break;
        }
        if n > 0 {
            wait();
        }
        // Always asked at koakuma.moe: the old addresses only send it on there.
        let Some(c) = SCHALE.gallery_from_url(&old) else {
            continue;
        };
        let ask = if c.token.is_empty() {
            format!("{SITE_URL}/g/{}", c.id)
        } else {
            format!("{SITE_URL}/g/{}/{}", c.id, c.token)
        };
        let (status, location) = match resolve(&ask) {
            Ok(r) => r,
            Err(e) => {
                out.stopped = Some(format!("{e:#}"));
                break;
            }
        };
        match (status, location.as_deref().and_then(new_link)) {
            (301 | 302 | 307 | 308, Some(new)) => {
                pandeh_core::db::replace_source(conn, gallery, &old, &new, SITE)?;
                pandeh_core::log::info("lookup", format!("Koakuma: {old} is now {new}"));
                out.updated += 1;
            }
            (429 | 503, _) => {
                out.stopped = Some(format!("Koakuma asked to slow down (HTTP {status})"));
                break;
            }
            _ => out.left += 1,
        }
    }
    // An old link kept in another form as the main one goes with it.
    mend_main_links(conn)?;
    Ok(out)
}

/// The site's tag namespaces, in PandEH's (E-Hentai's) terms. Its plain
/// "tag:" is a tag with no namespace.
pub fn namespace(ns: &str) -> &str {
    match ns {
        "tag" | "tags" => "",
        "circle" => "group",
        other => pandeh_core::tags::expand_namespace(other),
    }
}

/// The API's language codes (`filter[lang]`) for the languages galleries are tagged with.
fn language_code(language: &str) -> Option<&'static str> {
    Some(match language.trim().to_lowercase().as_str() {
        "english" => "en",
        "japanese" => "ja",
        "chinese" => "zh",
        "korean" => "ko",
        "spanish" => "es",
        "french" => "fr",
        "german" => "de",
        "russian" => "ru",
        "portuguese" => "pt",
        "italian" => "it",
        "thai" => "th",
        "vietnamese" => "vi",
        "indonesian" => "id",
        "polish" => "pl",
        _ => return None,
    })
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// An API reply: the document, or what went wrong. A 404 is "no such gallery".
fn check(r: &Response) -> Result<Value, Failure> {
    let (status, body) = (r.status, r.body.as_str());
    let detail = || {
        serde_json::from_str::<Value>(body).ok().and_then(|v| {
            let e = &v["errors"][0];
            Some((
                e["code"].as_str().unwrap_or("").to_string(),
                e["detail"].as_str()?.to_string(),
            ))
        })
    };
    match status {
        200 => serde_json::from_str(body).map_err(|_| Failure::Unexpected(format!("a reply that is not Koakuma's API: \"{}\"", crate::ehentai::page_text(body, 160)))),
        404 => Ok(Value::Null),
        // The wait is in `Retry-After`, and in the error's `meta.retry` too.
        429 | 503 => Err(Failure::Throttled(
            status,
            r.retry_after.or_else(|| serde_json::from_str::<Value>(body).ok().and_then(|v| v["errors"][0]["meta"]["retry"].as_i64())),
        )),
        401 => Err(Failure::Other("Koakuma did not accept the API key (keys expire, and can be revoked): make a new one in its Settings › API keys".into())),
        403 => Err(Failure::Other(match detail() {
            Some((code, _)) if code == "age-gate" => "Koakuma treats PandEH as a signed-out visitor: add an API key with the Read scope under the lookup's sign-in (a key without Read counts as signed out)".to_string(),
            Some((_, d)) => format!("Koakuma refused: {d}"),
            None => "Koakuma refused (HTTP 403)".to_string(),
        })),
        s => Err(Failure::Other(match detail() {
            Some((_, d)) => format!("Koakuma answered HTTP {s}: {d}"),
            None => format!("Koakuma answered HTTP {s}"),
        })),
    }
}

/// A gallery resource (`data`, or one of a list's), with its tags from `included`.
pub fn metadata(g: &Value, included: &[Value]) -> Option<Metadata> {
    if g["type"].as_str() != Some("galleries") {
        return None;
    }
    let id = g["id"].as_str()?.to_string();
    let a = &g["attributes"];
    let mut tags: Vec<(String, String)> = Vec::new();
    let mut push = |ns: &str, name: &str| {
        let t = (ns.to_string(), name.trim().to_lowercase());
        if !t.1.is_empty() && !tags.contains(&t) {
            tags.push(t);
        }
    };
    for link in g["relationships"]["tags"]["data"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(tag) = included
            .iter()
            .find(|t| t["type"] == "tags" && t["id"] == link["id"])
        else {
            continue;
        };
        let (ns, name) = (
            tag["attributes"]["namespace"].as_str().unwrap_or(""),
            tag["attributes"]["name"].as_str().unwrap_or(""),
        );
        push(namespace(&ns.to_lowercase()), name);
    }
    if let Some(lang) = a["language"]["name"].as_str() {
        push("language", lang);
    }
    let cover = a["cover"]["url"].as_str().unwrap_or("");
    // Its versions: said for a gallery asked for by number, not in a search's results.
    let number = |rel: &str| {
        g["relationships"][rel]["data"]["id"]
            .as_str()
            .and_then(|n| n.parse::<i64>().ok())
    };
    let versions = id
        .parse::<i64>()
        .ok()
        .filter(|_| !g["relationships"]["newer_version"].is_null())
        .map(|own| VersionLinks {
            first: 0,
            current: number("newer_version").unwrap_or(own),
            current_key: String::new(),
            parent: number("previous_version")
                .filter(|p| *p != own)
                .map(|p| (p, String::new())),
        });
    Some(Metadata {
        posted: None,
        id,
        title: a["title"].as_str().unwrap_or("").trim().to_string(),
        title_jpn: a["subtitle"].as_str().unwrap_or("").trim().to_string(),
        category: a["category"]["name"].as_str().unwrap_or("").to_string(),
        pages: a["pages"].as_i64().unwrap_or(0),
        tags,
        thumb: if cover.starts_with('/') {
            format!("{SITE_URL}{cover}")
        } else {
            cover.to_string()
        },
        versions,
        // The gallery it was imported from: only E-Hentai's, whose numbers say which it is.
        origin: a["source"]["url"]
            .as_str()
            .filter(|u| pandeh_core::chain::gallery_ids(u).is_some())
            .map(str::to_string),
        rating: None,
        size: a["size"].as_i64().filter(|b| *b > 0),
        moved_from: None,
        chapters: None,
    })
}

impl Schale {
    /// The gallery at `/g/<id>[/<key>]`, its link in the kept form.
    fn candidate(&self, id: &str, key: &str) -> Candidate {
        let url = if key.is_empty() {
            format!("{SITE_URL}/g/{id}")
        } else {
            format!("{SITE_URL}/g/{id}/{key}")
        };
        Candidate {
            id: id.to_string(),
            token: key.to_string(),
            title: String::new(),
            url,
            score: 1.0,
            listing: None,
            favorite: false,
            cover_match: false,
            favcat: String::new(),
        }
    }

    /// A search result: its link from the gallery's own path where the API gave one.
    fn result(&self, m: Metadata, path: &str) -> Candidate {
        let mut c = self
            .gallery_from_url(&format!("{SITE_URL}{path}"))
            .filter(|c| c.id == m.id)
            .unwrap_or_else(|| self.candidate(&m.id, ""));
        c.title = m.title.clone();
        c.score = 0.0;
        c.listing = Some(m);
        c
    }
}

impl Provider for Schale {
    fn site(&self) -> &'static str {
        SITE
    }

    fn name(&self) -> &'static str {
        "Koakuma"
    }

    fn has_versions(&self) -> bool {
        true
    }

    /// Without a key the API shows no gallery (its age gate) and no tags.
    fn needs_sign_in(&self) -> bool {
        true
    }

    fn default_enabled(&self) -> bool {
        false
    }

    /// Searches are allowed one every 3 s, and a key 240 requests a minute: the shortest gaps will do.
    fn default_pace(&self) -> Settings {
        Settings {
            search_interval_ms: crate::MIN_SEARCH_INTERVAL_MS,
            api_interval_ms: crate::MIN_API_INTERVAL_MS,
            daily_cap: 3000,
            cap_on: false,
            accept_threshold: 0.85,
        }
    }

    fn sign_in_fields(&self) -> &'static [SignInField] {
        &[API_KEY]
    }

    fn sign_in_purpose(&self) -> Option<&'static str> {
        Some("an API key, needed for Koakuma (without one it shows no galleries or tags)")
    }

    fn sign_in_help(&self) -> Option<&'static str> {
        Some(
            "1. Sign in to Koakuma (koakuma.moe) in your browser.
2. Open Settings › API keys. Under New key, give it a name (PandEH).
3. Tick Read. A key without it is treated like a signed-out visitor, whom Koakuma shows no galleries. PandEH never changes anything on the site, so it needs no other scope.
4. Choose when it expires (or not at all), then Create key, and paste the key here.
5. In Settings › Display, set Gallery cards › Tags to Up to 8: search results come with only the tags that setting shows, which helps tell them apart. A matched gallery gets all its tags whatever it is.

The key is sent only to koakuma.moe. If it expires or is revoked, the lookup says so: make a new one and paste it here.",
        )
    }

    /// `/g/<id>/<key>`, or `/g/<id>`, on any of the site's addresses.
    fn gallery_from_url(&self, url: &str) -> Option<Candidate> {
        let rest = url.split("://").nth(1)?;
        let (host, path) = rest.split_once('/')?;
        let host = host.strip_prefix("www.").unwrap_or(host);
        if !HOSTS.contains(&host) {
            return None;
        }
        let mut parts = path.strip_prefix("g/")?.split(['/', '?', '#']);
        let id = parts.next()?;
        let key = parts.next().unwrap_or("");
        let ok = !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && key.bytes().all(|b| b.is_ascii_hexdigit());
        ok.then(|| self.candidate(id, key))
    }

    /// `filter[id]` takes up to 48.
    fn batch_size(&self) -> usize {
        48
    }

    /// A search shows at most the 8 tags the account's Tags setting allows.
    fn lists_some_tags(&self) -> bool {
        true
    }

    fn search(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        words: &[String],
        exact: bool,
        language: Option<&str>,
    ) -> Result<Vec<Candidate>, Failure> {
        // The site's search syntax: words match titles and tags; quotes keep a phrase together.
        let q = if exact {
            format!("\"{}\"", words.join(" "))
        } else {
            words.join(" ")
        };
        search_q(t, cookie, &q, language)
    }

    fn fetch(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        items: &[Candidate],
    ) -> Result<Vec<Metadata>, Failure> {
        if items.len() < 2 {
            return items
                .first()
                .map_or(Ok(Vec::new()), |c| fetch_one(t, cookie, c, true));
        }
        // Many at once. One left out was merged into another, or isn't shown: asked for alone,
        // which says which. Their chapters are left to the background pass (one request each).
        let ids: Vec<String> = items.iter().map(|c| url_encode(&c.id)).collect();
        let r = t
            .get(
                &format!("{API}galleries?filter%5Bid%5D={}", ids.join("%2C")),
                cookie,
            )
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        let v = check(&r)?;
        let included = v["included"].as_array().cloned().unwrap_or_default();
        let mut out: Vec<Metadata> = v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| metadata(g, &included))
            .collect();
        for c in items {
            if !out
                .iter()
                .any(|m| m.id == c.id || m.moved_from.as_deref() == Some(c.id.as_str()))
            {
                out.extend(fetch_one(t, cookie, c, false)?);
            }
        }
        Ok(out)
    }

    fn chapter_marks(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        url: &str,
    ) -> Option<Result<Vec<Chapter>, Failure>> {
        if old_numbering(url) {
            return None;
        }
        let c = self.gallery_from_url(url)?;
        Some(chapter_marks(t, cookie, &c.id))
    }
}

/// A gallery's chapters (`/galleries/<id>/chapter-marks`): its page ranges with their
/// titles, in order; none when it has none (or is gone). One request.
pub fn chapter_marks(
    t: &dyn Transport,
    cookie: Option<&str>,
    id: &str,
) -> Result<Vec<Chapter>, Failure> {
    let r = t
        .get(
            &format!("{API}galleries/{}/chapter-marks", url_encode(id)),
            cookie,
        )
        .map_err(|e| Failure::Other(format!("{e:#}")))?;
    let v = check(&r)?;
    Ok(v["data"]["attributes"]["marks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(Chapter {
                first: m["from"].as_i64()?,
                last: m["to"].as_i64()?,
                title: m["title"].as_str().unwrap_or("").trim().to_string(),
            })
        })
        .collect())
}

/// Koakuma's galleries kept from an E-Hentai or ExHentai gallery (its link): its search
/// takes `source:e-hentai.org/g/<id>/<key>/` (or exhentai.org's). One search, paced as
/// searches are (one every 3 s).
pub fn search_source(
    t: &dyn Transport,
    cookie: Option<&str>,
    eh_url: &str,
) -> Result<Vec<Candidate>, Failure> {
    let link = eh_url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.");
    search_q(t, cookie, &format!("source:{link}"), None)
}

/// A search (`filter[q]`), limited to a language when given.
fn search_q(
    t: &dyn Transport,
    cookie: Option<&str>,
    q: &str,
    language: Option<&str>,
) -> Result<Vec<Candidate>, Failure> {
    let mut url = format!(
        "{API}galleries?filter%5Bq%5D={}&page%5Bsize%5D=24",
        url_encode(q)
    );
    if let Some(code) = language.and_then(language_code) {
        url.push_str(&format!("&filter%5Blang%5D={code}"));
    }
    let r = t
        .get(&url, cookie)
        .map_err(|e| Failure::Other(format!("{e:#}")))?;
    let v = check(&r)?;
    let included = v["included"].as_array().cloned().unwrap_or_default();
    Ok(v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            Some(SCHALE.result(
                metadata(g, &included)?,
                g["attributes"]["url"].as_str().unwrap_or(""),
            ))
        })
        .collect())
}

/// What Koakuma says of the API key it is sent (never the key itself).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyInfo {
    /// When it expires; None: never.
    pub expires_ms: Option<i64>,
    /// It has the Read scope, without which it counts as signed out.
    pub reads: bool,
}

/// Asks about the key (`/me`): one request.
pub fn key_info(t: &dyn Transport, cookie: &str) -> Result<KeyInfo, Failure> {
    let r = t
        .get(&format!("{API}me"), Some(cookie))
        .map_err(|e| Failure::Other(format!("{e:#}")))?;
    let v = check(&r)?;
    let key = &v["meta"]["key"];
    let Some(scopes) = key["scopes"].as_array() else {
        return Err(Failure::Other("Koakuma said nothing of the API key".into()));
    };
    Ok(KeyInfo {
        expires_ms: key["expires_at"].as_str().and_then(time_ms),
        reads: scopes.iter().any(|s| s == "read"),
    })
}

/// "2027-03-01T12:00:00Z" (RFC 3339, in UTC as the API gives them).
fn time_ms(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d, h, min, sec) = (
        n(0..4)?,
        n(5..7)?,
        n(8..10)?,
        n(11..13)?,
        n(14..16)?,
        n(17..19)?,
    );
    if !(1..=12).contains(&m) {
        return None;
    }
    // Days since 1970, counting years from March.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 719_468;
    Some((days * 86_400 + h * 3600 + min * 60 + sec) * 1000)
}

/// Galleries whose old links were replaced in their list of links, but not as their main
/// one: given the new one. Returns how many.
pub fn mend_main_links(conn: &pandeh_core::rusqlite::Connection) -> anyhow::Result<usize> {
    let rows: Vec<(i64, String, String)> = {
        let mut st = conn.prepare(
            "SELECT g.id, g.source_url, s.url FROM galleries g JOIN gallery_sources s ON s.gallery_id=g.id AND s.site=?1
              WHERE g.source_url LIKE '%/g/%' AND NOT EXISTS (SELECT 1 FROM gallery_sources m WHERE m.gallery_id=g.id AND m.url=g.source_url)",
        )?;
        let rows = st.query_map([SITE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<pandeh_core::rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (id, main, new) in rows {
        if old_numbering(&main) && !old_numbering(&new) {
            n += conn.execute(
                "UPDATE galleries SET source_url=?2 WHERE id=?1 AND source_url=?3",
                pandeh_core::rusqlite::params![id, new, main],
            )?;
        }
    }
    Ok(n)
}

/// One gallery read from the API, with its chapters (a second request) when asked.
fn fetch_one(
    t: &dyn Transport,
    cookie: Option<&str>,
    c: &Candidate,
    chapters: bool,
) -> Result<Vec<Metadata>, Failure> {
    let r = t
        .get(&format!("{API}galleries/{}", url_encode(&c.id)), cookie)
        .map_err(|e| Failure::Other(format!("{e:#}")))?;
    let v = check(&r)?;
    let included = v["included"].as_array().cloned().unwrap_or_default();
    // A merged gallery's link leads to the one it joined (followed, with the key): that
    // one is answered, under its own number.
    let mut m = metadata(&v["data"], &included);
    if let Some(m) = m.as_mut().filter(|m| m.id != c.id) {
        pandeh_core::log::info(
            "lookup",
            format!("Koakuma: gallery {} was merged into {}", c.id, m.id),
        );
        m.moved_from = Some(c.id.clone());
    }
    // Its chapters too (a second request). Not had now (busy, say), the background pass
    // asks again later: the metadata is kept either way.
    if let Some(m) = m.as_mut().filter(|_| chapters) {
        match chapter_marks(t, cookie, &m.id) {
            Ok(chapters) => m.chapters = Some(chapters),
            Err(e) => pandeh_core::log::warn(
                "lookup",
                format!("Koakuma: gallery {}'s chapters were not read: {e:?}", m.id),
            ),
        }
    }
    Ok(m.into_iter().collect())
}
