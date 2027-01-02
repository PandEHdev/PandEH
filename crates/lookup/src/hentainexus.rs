//! HentaiNexus (hentainexus.com): licensed English releases (Irodori Comics,
//! FAKKU magazines and the like), much the same galleries as Koakuma.
//! There is no API. Its search (see /page/search) takes `ns:value` filters,
//! `"quoted values"`, `-` to exclude and `pages:>=N`; plain words search the
//! title. A results page shows titles only, so a gallery's details are read from
//! its page (`/view/<id>`): one request each. Everything there is in English.
//!
//! Titles carry no brackets: the artist is a separate field, and general tags
//! have no namespace (`tag:ahegao`), so they arrive unnamespaced, like Koakuma's.

use crate::{
    Bracketed, Candidate, Failure, Metadata, Provider, Response, Settings, SignInField, Transport,
};

pub const SITE: &str = "hentainexus";
/// Published works, so filed as E-Hentai files them.
pub const PUBLISHED: &str = "Manga";
const BASE: &str = "https://hentainexus.com";

/// The site's one sign-in cookie, used only for downloads.
const SESSION: SignInField = SignInField {
    name: "session",
    label: "session",
    secret: true,
    required: true,
    check: |v| {
        (v.len() < 16 || v.contains(char::is_whitespace))
            .then_some("looks too short, or has spaces: copy the whole Value")
    },
};

pub struct HentaiNexus;
pub static HENTAINEXUS: HentaiNexus = HentaiNexus;

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => match b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                Some(v) => {
                    out.push(v);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// A word as plain title text: a leading `-` would exclude it, a `:` would make it
/// a filter and a quote would break the quoting.
fn clean_word(w: &str) -> String {
    w.chars()
        .filter(|c| !matches!(c, ':' | '"'))
        .collect::<String>()
        .trim_start_matches('-')
        .to_string()
}

/// The page range searched for a gallery of `pages` here: credits pages added or
/// left out make a few pages' difference common.
fn page_range(pages: i64) -> Option<(i64, i64)> {
    (pages > 0).then(|| {
        let slack = (pages / 10).max(3);
        ((pages - slack).max(1), pages + slack)
    })
}

/// The search for a local folder name. The first is the title words with the artist
/// (or circle) from the brackets and the page range; the second, the first few title
/// words and the page range only (artist names are romanized differently at times).
pub fn query(name: &str, pages: i64, first: bool) -> Option<String> {
    // The whole title first; the looser search's first few words (see search_words) next.
    let words: Vec<String> = if first {
        crate::normalize_title(name)
            .split(' ')
            .map(str::to_string)
            .collect()
    } else {
        crate::search_words(name, false)
    };
    let words: Vec<String> = words
        .iter()
        .map(|w| clean_word(w))
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return None;
    }
    // A single plain word is read as a tag: the title filter says what it is.
    let mut q = if words.len() == 1 {
        format!("title:{}", words[0])
    } else {
        words.join(" ")
    };
    if first {
        if let Some(m) = meta_maker(name) {
            q.push_str(&format!(" artist:\"{m}\""));
        }
    }
    if let Some((lo, hi)) = page_range(pages) {
        q.push_str(&format!(" pages:>={lo} pages:<={hi}"));
    }
    Some(q)
}

/// The artist from a folder name's brackets ("[Circle (Artist)]"), else the circle.
fn meta_maker(name: &str) -> Option<String> {
    let parsed = pandeh_core::meta::parse_folder_name(name);
    let pick = |ns: &str| {
        parsed
            .tags
            .iter()
            .find(|(n, _)| n == ns)
            .map(|(_, v)| v.chars().filter(|c| *c != '"').collect::<String>())
    };
    pick("artist")
        .or_else(|| pick("group"))
        .filter(|m| !m.trim().is_empty())
}

fn check(r: &Response) -> Result<(), Failure> {
    match r.status {
        200 => Ok(()),
        429 | 503 => Err(Failure::Throttled(r.status, r.retry_after)),
        other => Err(Failure::Other(format!("HTTP {other}"))),
    }
}

fn unexpected(body: &str) -> Failure {
    let text = crate::ehentai::page_text(body, 200);
    let saved = pandeh_core::log::save_page("unreadable-page", body)
        .map(|p| format!(" (saved as {})", p.display()))
        .unwrap_or_default();
    Failure::Unexpected(format!(
        "a HentaiNexus page PandEH does not recognize: \"{text}\"{saved}"
    ))
}

fn canonical(id: &str) -> String {
    format!("{BASE}/view/{id}")
}

fn candidate(id: &str, title: String) -> Candidate {
    Candidate {
        id: id.to_string(),
        token: String::new(),
        title,
        url: canonical(id),
        score: 0.0,
        listing: None,
        favorite: false,
        cover_match: false,
        favcat: String::new(),
    }
}

/// The value of `name="..."` in an element's opening tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
    let end = tag[start..].find('"')? + start;
    Some(html_unescape(&tag[start..end]))
}

/// Galleries on a results page: (id, title). Empty only on a results page that
/// shows none; any other page is not one PandEH understands.
pub fn parse_search(html: &str) -> Result<Vec<Candidate>, Failure> {
    let mut out: Vec<Candidate> = Vec::new();
    for seg in html.split("<a href=\"/view/").skip(1) {
        let id: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
        if id.is_empty() || !seg[id.len()..].starts_with('"') {
            continue;
        }
        // The card's header names the gallery; it comes before the next link.
        let card = seg.split("</a>").next().unwrap_or("");
        let Some(h) = card.find("class=\"card-header") else {
            continue;
        };
        let tag = &card[h..card[h..].find('>').map_or(card.len(), |e| h + e)];
        let Some(title) = attr(tag, "title") else {
            continue;
        };
        if !out.iter().any(|c| c.id == id) {
            out.push(candidate(&id, title.trim().to_string()));
        }
    }
    // A search with no match: its results heading, or the page saying "No results found".
    let no_results = html.contains("search-title")
        || inner(html, "<h1 class=\"title\"", "</h1>")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("No results found"));
    if out.is_empty() && !no_results {
        return Err(unexpected(html));
    }
    Ok(out)
}

/// The text of the first `<tag class="...cls...">` element's contents up to `</end>`.
fn inner<'a>(html: &'a str, open: &str, end: &str) -> Option<&'a str> {
    let s = html.find(open)?;
    let body = &html[s..];
    let b = body.find('>')? + 1;
    let e = body[b..].find(end)? + b;
    Some(&body[b..e])
}

/// A gallery's page: its title, cover, page count and the links in its details table
/// (`/?q=artist:Name`, `/?q=tag:%22big+dick%22`), which name each tag's kind.
pub fn parse_gallery(html: &str, id: &str) -> Result<Metadata, Failure> {
    let Some(details) = inner(html, "<table class=\"view-page-details\"", "</table>") else {
        return Err(unexpected(html));
    };
    let mut title = inner(html, "<h1 class=\"title\"", "</h1>")
        .map(|t| html_unescape(t.trim()))
        .unwrap_or_default();
    // The artist is a field of its own: written in front, "[Artist] Title", as E-Hentai
    // and Koakuma name galleries (the link's text, as shown: "Hanamori <span>(16)</span>").
    let artists: Vec<String> = details
        .split("href=\"/?q=artist:")
        .skip(1)
        .filter_map(|seg| {
            seg.split_once('>')
                .map(|(_, rest)| html_unescape(rest.split('<').next().unwrap_or("").trim()))
        })
        .filter(|a| !a.is_empty())
        .fold(Vec::new(), |mut v, a| {
            if !v.contains(&a) {
                v.push(a);
            }
            v
        });
    if !artists.is_empty() && !title.starts_with('[') {
        title = format!("[{}] {title}", artists.join(", "));
    }
    let mut tags: Vec<(String, String)> = Vec::new();
    for seg in details.split("href=\"/?q=").skip(1) {
        let Some(q) = seg.split('"').next() else {
            continue;
        };
        let q = url_decode(&html_unescape(q));
        let Some((ns, value)) = q.split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches('"').trim().to_lowercase();
        if value.is_empty() {
            continue;
        }
        let ns = crate::schale::namespace(&ns.to_lowercase()).to_string();
        if !tags.iter().any(|(n, v)| *n == ns && *v == value) {
            tags.push((ns, value));
        }
    }
    tags.push(("language".into(), "english".into()));
    // The Pages row: a label cell, then the number.
    let pages = details
        .split("<td class=\"viewcolumn\">")
        .find(|row| row.trim_start().starts_with("Pages<"))
        .and_then(|row| row.split("<td>").nth(1))
        .and_then(|cell| cell.split('<').next())
        .and_then(|n| n.trim().replace(',', "").parse().ok())
        .unwrap_or(0);
    let thumb = html
        .split("<figure class=\"image\">")
        .nth(1)
        .and_then(|f| f.find("<img ").map(|i| &f[i..]))
        .and_then(|img| attr(&img[..img.find('>').unwrap_or(img.len())], "src"))
        .unwrap_or_default();
    Ok(Metadata {
        posted: None,
        id: id.to_string(),
        title,
        title_jpn: String::new(),
        category: PUBLISHED.into(),
        pages,
        tags,
        thumb,
        versions: None,
        origin: None,
        rating: None,
        size: None,
        moved_from: None,
        chapters: None,
    })
}

impl Provider for HentaiNexus {
    fn site(&self) -> &'static str {
        SITE
    }

    fn name(&self) -> &'static str {
        "HentaiNexus"
    }

    /// Off until chosen: English releases only, searched after E-Hentai for what it lacks.
    fn default_enabled(&self) -> bool {
        false
    }

    /// Two requests for most galleries (search, then its page), gently spaced.
    fn default_pace(&self) -> Settings {
        Settings {
            search_interval_ms: 20_000,
            api_interval_ms: 20_000,
            daily_cap: 500,
            cap_on: true,
            accept_threshold: 0.85,
        }
    }

    fn min_interval_ms(&self) -> i64 {
        10_000
    }

    fn sign_in_fields(&self) -> &'static [SignInField] {
        &[SESSION]
    }

    fn sign_in_purpose(&self) -> Option<&'static str> {
        Some("used only to download archives (the lookup does not need it)")
    }

    fn sign_in_help(&self) -> Option<&'static str> {
        Some("1. Sign in to HentaiNexus in your browser.
2. Press F12 to open the developer tools.
3. Chrome or Edge: Application → Cookies. Firefox: Storage → Cookies. Pick https://hentainexus.com.
4. Copy the Value of the cookie named session.

Or, with the browser companion installed: signed in on hentainexus.com, click PandEH Script Settings in the site's top bar, then Send sign-in to PandEH.

Signing out in the browser ends that session: copy (or send) the new one after signing in again.")
    }

    fn only_language(&self) -> Option<&'static str> {
        Some("english")
    }

    fn gallery_from_url(&self, url: &str) -> Option<Candidate> {
        let rest = url.split("hentainexus.com/").nth(1)?;
        let rest = rest
            .strip_prefix("view/")
            .or_else(|| rest.strip_prefix("read/"))
            .or_else(|| rest.strip_prefix("zip/"))?;
        let id: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        (!id.is_empty()).then(|| Candidate {
            score: 1.0,
            ..candidate(&id, String::new())
        })
    }

    fn batch_size(&self) -> usize {
        1
    }

    fn search_name(
        &self,
        t: &dyn Transport,
        _cookie: Option<&str>,
        name: &str,
        pages: i64,
        first: bool,
    ) -> Option<Result<Vec<Candidate>, Failure>> {
        // An English-only site: a folder name naming another language is not here.
        if Bracketed::of(name)
            .language
            .as_deref()
            .is_some_and(|l| l != "english")
        {
            return Some(Ok(Vec::new()));
        }
        let q = query(name, pages, first)?;
        Some((|| {
            let r = t
                .get(&format!("{BASE}/?q={}", url_encode(&q)), None)
                .map_err(|e| Failure::Other(format!("{e:#}")))?;
            check(&r)?;
            parse_search(&r.body)
        })())
    }

    /// Plain words, for a search without a folder name to read (not used by the queue).
    fn search(
        &self,
        t: &dyn Transport,
        _cookie: Option<&str>,
        words: &[String],
        _exact: bool,
        _language: Option<&str>,
    ) -> Result<Vec<Candidate>, Failure> {
        let words: Vec<String> = words
            .iter()
            .map(|w| clean_word(w))
            .filter(|w| !w.is_empty())
            .collect();
        let r = t
            .get(&format!("{BASE}/?q={}", url_encode(&words.join(" "))), None)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        check(&r)?;
        parse_search(&r.body)
    }

    fn fetch(
        &self,
        t: &dyn Transport,
        _cookie: Option<&str>,
        items: &[Candidate],
    ) -> Result<Vec<Metadata>, Failure> {
        let Some(c) = items.first() else {
            return Ok(Vec::new());
        };
        let r = t
            .get(&canonical(&c.id), None)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        if r.status == 404 {
            return Ok(Vec::new());
        }
        check(&r)?;
        Ok(vec![parse_gallery(&r.body, &c.id)?])
    }
}

/// Downloads from the site at once, at most (its servers' limit is not published:
/// kept as low as the browser companion's other sites).
pub const DOWNLOADS_AT_ONCE: usize = 2;

/// A gallery's download link (`/zip/<id>`): it needs the user's sign-in, and
/// answers with a redirect to the file's own link on downloads.hentainexus.com.
pub fn is_download(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.strip_prefix("hentainexus.com/zip/")
        .is_some_and(|id| id.chars().next().is_some_and(|c| c.is_ascii_digit()))
}

/// The site's own hosts (where the sign-in cookie may go): hentainexus.com and its subdomains.
pub fn own_host(url: &str) -> bool {
    // Never over a connection others can read: the sign-in goes along.
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    host == "hentainexus.com" || host.ends_with(".hentainexus.com")
}
