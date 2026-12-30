//! E-Hentai and ExHentai: title search on the HTML gallery list, metadata from
//! the JSON API (`gdata`, at most 25 galleries per request — per the EHWiki
//! API page, which also advises a pause of about 5 seconds after 4-5
//! sequential requests; the queue's pacing stays well inside that).
//!
//! ExHentai is the same site behind a sign-in, with galleries E-Hentai no
//! longer lists. It shares E-Hentai's pace and stops, and the same API.

use crate::{
    Candidate, Failure, GalleryPages, Metadata, Provider, Response, SignInField, SitePage,
    Transport, VersionLinks,
};
use serde_json::{json, Value};

pub const SITE: &str = "e-hentai";
pub const EX_SITE: &str = "exhentai";
const API: &str = "https://api.e-hentai.org/api.php";

const MEMBER_ID: SignInField = SignInField {
    name: "ipb_member_id",
    label: "Member ID",
    secret: false,
    required: true,
    check: |v| (!v.bytes().all(|b| b.is_ascii_digit())).then_some("should be a number"),
};
const PASS_HASH: SignInField = SignInField {
    name: "ipb_pass_hash",
    label: "Pass hash",
    secret: true,
    required: true,
    check: |v| {
        (v.len() != 32 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some("should be 32 letters and digits (0-9, a-f)")
    },
};
const IGNEOUS: SignInField = SignInField {
    name: "igneous",
    label: "igneous (optional)",
    secret: true,
    // Fetched from ExHentai with the two above when left empty.
    required: false,
    // The site hands out "mystery" to accounts it does not let in.
    check: |v| (v == "mystery").then_some("is \"mystery\": ExHentai does not let this account in"),
};

/// Which of the account's settings profiles the site applies (layout, tag highlights, the
/// favorite marks on results): without it, pages come with the site's defaults.
const SETTINGS_KEY: SignInField = SignInField {
    name: "sk",
    label: "Settings key, sk (optional)",
    secret: true,
    required: false,
    check: |v| {
        (!v.bytes().all(|b| b.is_ascii_alphanumeric()))
            .then_some("should be letters and digits only")
    },
};

pub struct EHentai {
    site: &'static str,
    name: &'static str,
    /// The site root, with a trailing slash; gallery links are `{base}g/{id}/{token}/`.
    base: &'static str,
    sign_in: bool,
}

pub static EHENTAI: EHentai = EHentai {
    site: SITE,
    name: "E-Hentai",
    base: "https://e-hentai.org/",
    sign_in: false,
};
pub static EXHENTAI: EHentai = EHentai {
    site: EX_SITE,
    name: "ExHentai",
    base: "https://exhentai.org/",
    sign_in: true,
};

/// The same gallery's page on ExHentai, for an E-Hentai link: it has every gallery E-Hentai has,
/// under the same number and token, and those E-Hentai answers with "not found" since it no
/// longer shows them there.
pub fn on_exhentai(url: &str) -> Option<String> {
    let rest = url.strip_prefix(EHENTAI.base)?;
    rest.starts_with("g/")
        .then(|| format!("{}{rest}", EXHENTAI.base))
}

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

fn html_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Notices that mean the site is refusing us (from the EHWiki "Technical
/// Issues" page). The "too fast" warning comes before an automatic ban, so it
/// stops the queue too.
const REFUSALS: &[&str] = &[
    "temporarily banned",
    "ip address has been",
    "exceeded your",
    "opening pages too fast",
    "connection to the server was canceled",
    "blocked for opening a huge amount of connections",
    "bandwidth exceeded",
];

/// The readable text of a page, tags stripped, for messages: at most `max` characters.
pub fn page_text(body: &str, max: usize) -> String {
    let starts = |pos: usize, p: &str| {
        body.get(pos..pos + p.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(p))
    };
    let mut out = String::new();
    let (mut in_tag, mut skip) = (false, false);
    for (pos, c) in body.char_indices() {
        if c == '<' {
            in_tag = true;
            // Script and style contents are not text.
            if starts(pos, "<script") || starts(pos, "<style") {
                skip = true;
            } else if starts(pos, "</script") || starts(pos, "</style") {
                skip = false;
            }
        } else if c == '>' && in_tag {
            in_tag = false;
            out.push(' ');
        } else if !in_tag && !skip {
            out.push(c);
        }
    }
    let text = html_unescape(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.chars().count() > max {
        format!("{}…", text.chars().take(max).collect::<String>())
    } else {
        text
    }
}

/// E-Hentai's temporary IP ban in a few words, its "expires in …" kept (for when it ends);
/// the notice itself is long and goes to the log. Other notices are shown as they are.
pub fn known_ban(text: &str) -> Option<String> {
    // ASCII only, so its byte positions are the same as in text.
    let lower = text.to_ascii_lowercase();
    if !lower.contains("temporarily banned") {
        return None;
    }
    let reason = if lower.contains("pageloads") {
        "too many page loads"
    } else {
        "too many requests"
    };
    let expires = lower.find("expires in").map(|i| {
        let rest = &text[i..];
        rest[..rest.find('.').unwrap_or(rest.len())]
            .trim()
            .to_string()
    });
    Some(match expires {
        Some(e) => format!("The site banned this IP address for {reason}; the ban {e}."),
        None => format!("The site banned this IP address for {reason}."),
    })
}

/// What to call a reply that is neither results nor a known notice.
fn unexpected(body: &str) -> Failure {
    let text = page_text(body, 200);
    Failure::Unexpected(if text.is_empty() {
        "a blank page (on ExHentai this usually means the sign-in cookies are missing or have expired)".into()
    } else {
        let saved = pandeh_core::log::save_page("unreadable-page", body)
            .map(|p| format!(" (saved as {})", p.display()))
            .unwrap_or_default();
        format!("a page PandEH does not recognise: \"{text}\"{saved}")
    })
}

/// Turn an HTTP response into a failure when the site is refusing us.
fn check(r: &Response) -> Result<(), Failure> {
    let lower = r
        .body
        .get(..r.body.len().min(4000))
        .unwrap_or("")
        .to_lowercase();
    if REFUSALS.iter().any(|p| lower.contains(p)) || r.status == 509 {
        let text = page_text(&r.body, 300);
        return Err(Failure::Banned(match known_ban(&text) {
            Some(short) => {
                pandeh_core::log::info(
                    "lookup",
                    format!("The site's notice (HTTP {}): {text}", r.status),
                );
                short
            }
            None => format!(
                "The site returned a ban or limit notice (HTTP {}): {text}",
                r.status
            ),
        }));
    }
    match r.status {
        200 if lower.contains("page load has been aborted due to a fatal error") => {
            Err(unexpected(&r.body))
        }
        200 => Ok(()),
        429 | 503 => Err(Failure::Throttled(r.status, r.retry_after)),
        other => Err(Failure::Other(format!("HTTP {other}"))),
    }
}

/// Gallery links and titles from a search result page. An empty list only
/// when the page says there are no hits: anything else without results is
/// not a search page we understand, and must not count as "not found".
pub fn parse_search(html: &str, base: &str) -> Result<Vec<Candidate>, Failure> {
    let link = format!("{base}g/");
    let link = link.as_str();
    let mut out: Vec<Candidate> = Vec::new();
    // Where each result's first link appears: its stretch of the page runs to the next result's.
    let mut starts: Vec<usize> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some(i) = html[pos..].find(link) {
        let at = pos + i;
        let start = at + link.len();
        pos = start;
        let rest = &html[start..];
        let Some((id, after)) = rest.split_once('/') else {
            break;
        };
        let Some((token, tail)) = after.split_once('/') else {
            break;
        };
        if id.is_empty()
            || !id.bytes().all(|b| b.is_ascii_digit())
            || token.is_empty()
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            continue;
        }
        if seen.iter().any(|s| s == id) {
            continue;
        }
        seen.push(id.to_string());
        // The title follows the link, in the element with class "glink".
        let title = tail
            .get(..tail.len().min(3000))
            .and_then(|near| near.split_once("glink\">"))
            .and_then(|(_, t)| t.split_once('<'))
            .map(|(t, _)| html_unescape(t.trim()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        starts.push(at);
        out.push(Candidate {
            id: id.to_string(),
            token: token.to_string(),
            title,
            url: format!("{link}{id}/{token}/"),
            score: 0.0,
            listing: None,
            favorite: false,
            cover_match: false,
            favcat: String::new(),
        });
    }
    // "No unfiltered results": there were hits, but the account's own filters
    // (excluded languages, tags, uploaders) hide them all; nothing to see here either.
    if out.is_empty() && !html.contains("No hits found") && !html.contains("No unfiltered results")
    {
        // A real search page (it has the search box) that shows nothing we can read:
        // this one search is the problem, not the site, so only this gallery fails.
        if html.contains("name=\"f_search\"") {
            let after_form = html
                .find("name=\"f_search\"")
                .and_then(|i| html[i..].find("</form>").map(|j| i + j + 7))
                .unwrap_or(0);
            let text = page_text(&html[after_form..], 200);
            let saved = pandeh_core::log::save_page("unreadable-search", html)
                .map(|p| format!(" (page saved as {})", p.display()))
                .unwrap_or_default();
            return Err(Failure::Unreadable(format!(
                "a results page PandEH cannot read: \"{text}\"{saved}"
            )));
        }
        return Err(unexpected(html));
    }
    for i in 0..out.len() {
        let end = starts.get(i + 1).copied().unwrap_or(html.len());
        let listing = parse_listing(&html[starts[i]..end], &out[i]);
        out[i].listing = listing;
        let category = favorite_category(html, &out[i].id);
        out[i].favorite = category.is_some();
        out[i].favcat = category.unwrap_or_default();
    }
    Ok(out)
}

/// Whether a result is in the signed-in user's favorites: the site draws its date
/// in the favorite category's colour, with the category's name as its title, as in
/// `<div style="border-color:#000;…" onclick="…" id="posted_<gid>" title="Downloaded">`
/// (attributes in that order, as served in 2026). In every results layout.
pub fn favorited(html: &str, gid: &str) -> bool {
    favorite_category(html, gid).is_some()
}

/// A result in the favorites: its category's name, which the site gives the date as its
/// title ("" when only the border shows). None when it is not a favorite (or the page was
/// served without the settings key, which leaves the marks out).
pub fn favorite_category(html: &str, gid: &str) -> Option<String> {
    let mark = format!("id=\"posted_{gid}\"");
    let at = html.find(mark.as_str())?;
    // The whole element: from its '<' to its '>'.
    let start = html[..at].rfind('<').unwrap_or(at);
    let end = html[at..].find('>').map_or(html.len(), |i| at + i);
    let tag = &html[start..end];
    if !tag.contains("border-color") && !tag.contains(" title=\"") {
        return None;
    }
    Some(
        tag.split_once(" title=\"")
            .and_then(|(_, r)| r.split_once('"'))
            .map(|(t, _)| html_unescape(t).trim().to_string())
            .unwrap_or_default(),
    )
}

/// What the Extended layout shows for one result: page count, category,
/// cover and the full tag list. Present only when the page count is there.
/// The average rating a results row draws as stars, to the half star: `<div class="ir"
/// style="background-position:-16px -21px">`. The star strip moves left 16 px per star
/// missing from five, and down to the half-star row (-21 px) when the last one is half.
fn listed_rating(seg: &str) -> Option<f64> {
    // Only plain "ir": a gallery you rated draws your rating instead, coloured ("ir irb"),
    // which is not the site's average.
    let (_, rest) = seg.split_once("class=\"ir\"")?;
    let style = rest.split_once('>')?.0;
    let pos = style.split_once("background-position:")?.1;
    let mut nums = pos
        .split("px")
        .map(|n| n.trim().trim_start_matches(';').trim());
    let x: f64 = nums.next()?.parse().ok()?;
    let y: f64 = nums.next()?.parse().ok()?;
    let r = 5.0 + x / 16.0 - if y <= -21.0 { 0.5 } else { 0.0 };
    (0.0..=5.0).contains(&r).then_some(r)
}

fn parse_listing(seg: &str, c: &Candidate) -> Option<Metadata> {
    let pages = seg.split(" page").find_map(|before| {
        let digits: String = before
            .chars()
            .rev()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        // Only "N pages" as the whole text of an element.
        (before.len() > digits.len() && before[..before.len() - digits.len()].ends_with('>'))
            .then(|| digits.parse::<i64>().ok())
            .flatten()
    })?;
    let category = seg
        .split_once("class=\"cn ")
        .and_then(|(_, r)| r.split_once('>'))
        .and_then(|(_, r)| r.split_once('<'))
        .map(|(t, _)| html_unescape(t.trim()))
        .unwrap_or_default();
    let thumb = seg
        .split_once("<img")
        .and_then(|(_, r)| r.split_once('>'))
        .and_then(|(attrs, _)| attrs.split_once(" src=\""))
        .and_then(|(_, r)| r.split_once('"'))
        .map(|(u, _)| u.to_string())
        .unwrap_or_default();
    // Tags: <div class="gt" title="namespace:name">, "gtl" for weakly voted ones. Only the
    // Extended layout (cells gl1e…gl4e) lists them all. A signed-in account's own layout
    // wins over the one asked for, and Compact (gl1c…) shows only the first few: taken as
    // the gallery's tags, half of them went missing. Elsewhere none are kept, so they are
    // read from the API; the page count still helps choose.
    let full_tags = seg.contains("class=\"gl2e\"") || seg.contains("class=\"gl3e\"");
    let mut tags = Vec::new();
    let mut rest = if full_tags { seg } else { "" };
    while let Some(i) = rest.find("class=\"gt") {
        rest = &rest[i + 9..];
        let Some((class_tail, after)) = rest.split_once('"') else {
            break;
        };
        if !class_tail.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        let Some(value) = after
            .strip_prefix(" title=\"")
            .and_then(|r| r.split_once('"'))
            .map(|(v, _)| html_unescape(v))
        else {
            continue;
        };
        let tag = match value.split_once(':') {
            Some((ns, name)) => (ns.to_string(), name.to_string()),
            None => (String::new(), value),
        };
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    Some(Metadata {
        posted: None,
        id: c.id.clone(),
        title: c.title.clone(),
        title_jpn: String::new(),
        category,
        pages,
        tags,
        thumb,
        versions: None,
        origin: None,
        rating: listed_rating(seg),
        size: None,
        moved_from: None,
        chapters: None,
    })
}

/// Entries of a `gdata` response; error entries are skipped.
/// A gallery page's list of pages: each thumbnail links to
/// `/s/<image key>/<gid>-<page>`, the key being the first 10 hex digits of the image
/// file's SHA-1, and is titled "Page N: <file name>". "Showing 1 - 200 of 501 images"
/// gives the total. As served in 2026.
/// An image page (`/s/<key>/<gid>-<n>`): the picture as the viewer shows it,
/// `<img id="img" src="…">` (the resized one unless the account shows originals).
pub fn image_url(html: &str) -> Option<String> {
    let (_, rest) = html.split_once("id=\"img\"")?;
    let tag = rest.split_once('>')?.0;
    let src = tag.split_once("src=\"")?.1.split_once('"')?.0;
    let src = html_unescape(src);
    src.starts_with("http").then_some(src)
}

/// An image page's "Download original" link (`…/fullimg/<gid>/<page>/<key>/<name>`, or the
/// older `fullimg.php?…`): only there when the picture shown is a resized one.
pub fn original_url(html: &str) -> Option<String> {
    html.split("href=\"")
        .skip(1)
        .filter_map(|r| r.split_once('"').map(|(u, _)| html_unescape(u)))
        .find(|u| u.starts_with("http") && u.contains("/fullimg"))
}

/// The served picture is the site's notice that the image limit is used up (509.gif)
/// rather than the page.
pub fn is_limit_image(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .is_some_and(|u| u.ends_with("/509.gif"))
}

/// My Home's Image Limits box: "You are currently at <strong>0</strong> towards your
/// account limit of <strong>50,000</strong>." as (used, limit). As served in 2026.
pub fn image_limit(html: &str) -> Option<(i64, i64)> {
    let (_, rest) = html.split_once("You are currently at")?;
    let number = |s: &str| -> Option<(i64, usize)> {
        let start = s.find("<strong>")? + 8;
        let end = start + s[start..].find("</strong>")?;
        Some((s[start..end].replace([',', ' '], "").parse().ok()?, end))
    };
    let (used, end) = number(rest)?;
    let rest = &rest[end..];
    let rest = &rest[rest.find("limit of")?..];
    Some((used, number(rest)?.0))
}

/// My Home's Image Limits box when it gives no numbers (as shown to accounts without a
/// Bronze Star or the More Pages hathperk, 2026): "You are currently using IP-based
/// limits. No restrictions are currently in effect." Returns what follows "You are
/// currently using", up to the box's next suggestion ("IP-based limits. No restrictions
/// are currently in effect.").
pub fn image_limit_note(html: &str) -> Option<String> {
    let (_, rest) = html.split_once("You are currently using")?;
    let text = page_text(first_bytes(rest, 2000), 400);
    let end = ["You can get", "Alternatively", "Unlock Quota"]
        .iter()
        .filter_map(|m| text.find(m))
        .min()
        .unwrap_or(text.len());
    // Tags end with a space in the text ("<strong>IP-based limits</strong>." as "limits ."); tidied.
    let note = text[..end].trim().replace(" .", ".").replace(" ,", ",");
    (!note.is_empty()).then_some(note)
}

/// A page of the favorites list (favorites.php, any display mode, as served in 2026): each
/// gallery has `<div class="glfnote" style="display:none" id="favnote_4326555">`, shown
/// with "Note: …" when it has a note (the whole note: the site allows 200 characters).
/// Returns every gallery on the page as (gallery number, note), the note "" when it has none
/// (each one there is a favorite), and the next page's link
/// (`<a id="unext" href="…favorites.php?favcat=2&amp;next=4338074-1795188237">`), if any.
pub fn parse_favorite_notes(html: &str) -> Result<(Vec<(i64, String)>, Option<String>), Failure> {
    if !html.contains("favorites.php") {
        return Err(Failure::Unreadable(
            "not the favorites list (signed out?)".into(),
        ));
    }
    let mut notes = Vec::new();
    for part in html.split("id=\"favnote_").skip(1) {
        let Some((number, rest)) = part.split_once('"') else {
            continue;
        };
        let Ok(gid) = number.parse::<i64>() else {
            continue;
        };
        let Some((_, rest)) = rest.split_once('>') else {
            continue;
        };
        let Some((text, _)) = rest.split_once("</div>") else {
            continue;
        };
        let note = html_unescape(text)
            .trim()
            .trim_start_matches("Note:")
            .trim()
            .to_string();
        notes.push((gid, note));
    }
    let next = html
        .split_once("id=\"unext\"")
        .and_then(|(_, r)| r.split('>').next())
        .and_then(|tag| tag.split_once("href=\""))
        .and_then(|(_, r)| r.split_once('"'))
        .map(|(h, _)| h.replace("&amp;", "&"))
        .filter(|h| h.starts_with("http") && h.contains("favorites.php"));
    Ok((notes, next))
}

/// The favorites popup (gallerypopups.php?act=addfav, structure as served in 2026): the
/// note in its Favorite Note box, the category picked when the gallery is a favorite
/// (only a favorite offers "Remove from Favorites"), and "N / 10000 favorite note slots used".
pub fn parse_favorite_popup(html: &str) -> Result<crate::FavoritePopup, Failure> {
    if !html.contains("id=\"galpop\"") {
        return Err(Failure::Unreadable(
            "no favorites popup (signed out?)".into(),
        ));
    }
    let note = html
        .split_once("name=\"favnote\"")
        .and_then(|(_, r)| r.split_once('>'))
        .and_then(|(_, r)| r.split_once("</textarea>"))
        .map(|(t, _)| html_unescape(t).trim().to_string())
        .unwrap_or_default();
    let favorite = html.contains("value=\"favdel\"");
    // The checked category: its radio's id, then the name beside it.
    let category = favorite
        .then(|| {
            html.split("<input").find(|tag| {
                tag.contains("name=\"favcat\"")
                    && tag.split('>').next().is_some_and(|t| t.contains("checked"))
            })
        })
        .flatten()
        .and_then(|tag| {
            tag.split_once("id=\"")
                .and_then(|(_, r)| r.split_once('"'))
                .map(|(id, _)| id.to_string())
        })
        .filter(|id| id != "favdel")
        .and_then(|id| {
            let click = format!("getElementById('{id}').click()\">");
            html.split(&click)
                .skip(1)
                .filter_map(|r| {
                    r.split_once("</div>")
                        .map(|(t, _)| html_unescape(t).trim().to_string())
                })
                .find(|t| !t.is_empty())
        });
    let notes_used = html
        .split_once(" favorite note slots used")
        .and_then(|(before, _)| {
            let before = before.trim_end();
            let before = before.rsplit_once('/').map(|(n, _)| n.trim_end())?;
            before
                .rsplit(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        });
    Ok(crate::FavoritePopup {
        note,
        category,
        notes_used,
    })
}

/// The start of `s`, at most `max` bytes, never cut inside a character.
fn first_bytes(s: &str, max: usize) -> &str {
    let cut = (0..=s.len().min(max))
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0);
    &s[..cut]
}

/// What an archive costs, as its page says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Price {
    Free,
    Gp(i64),
}

/// The original archive as archiver.php offers it.
#[derive(Clone, Debug, PartialEq)]
pub struct ArchiveOffer {
    pub price: Price,
    /// The GP there is, where the page says.
    pub funds: Option<i64>,
    /// Where asking for it goes, and what is sent.
    pub action: String,
    pub form: String,
}

/// "1,234 GP" or "Free!". Nothing else is a price: not Credits, not "N/A".
fn price(text: &str) -> Option<Price> {
    let t = text.trim();
    if t.eq_ignore_ascii_case("free!") || t.eq_ignore_ascii_case("free") {
        return Some(Price::Free);
    }
    number(t.strip_suffix("GP")?).map(Price::Gp)
}

/// Digits with commas between them.
fn number(t: &str) -> Option<i64> {
    let t = t.trim();
    (t.starts_with(|c: char| c.is_ascii_digit())
        && t.bytes().all(|b| b.is_ascii_digit() || b == b','))
    .then(|| t.replace(',', "").parse().ok())?
}

/// A link to this gallery's archive page on this site, and nowhere else.
fn own_archiver(url: &str, host: &str, gid: i64) -> Option<String> {
    let url = html_unescape(url);
    let own = format!("https://{host}/archiver.php?");
    let url = match url.strip_prefix('/') {
        Some(rest) => format!("https://{host}/{rest}"),
        None => url,
    };
    let query = url.strip_prefix(&own)?;
    query
        .split('&')
        .any(|p| p == format!("gid={gid}"))
        .then_some(url)
}

/// Archive Download's page, from the link on the gallery's page.
pub fn archiver_url(html: &str, host: &str, gid: i64) -> Option<String> {
    let at = html.find("/archiver.php?")?;
    let start = html[..at].rfind(['\'', '"', '(', ' '])? + 1;
    let end = at + html[at..].find(['\'', '"', ')', ' '])?;
    own_archiver(&html[start..end], host, gid)
}

/// What the archive page asks for the original archive. The price is the last thing in bold
/// before that archive's own button; when that isn't a price, there is no offer.
pub fn archive_offer(html: &str, page: &str) -> Option<ArchiveOffer> {
    let host = page.split('/').nth(2)?;
    let gid = page
        .split(['?', '&'])
        .find_map(|p| p.strip_prefix("gid=")?.parse().ok())?;
    let mut from = 0;
    while let Some(i) = html[from..].find("<form") {
        let start = from + i;
        let end = start + html[start..].find("</form>")?;
        let form = &html[start..end];
        let input = |name: &str| {
            form.split("<input").skip(1).find_map(|i| {
                let i = i.split('>').next()?;
                (attr(i, "name").as_deref() == Some(name)).then(|| attr(i, "value"))?
            })
        };
        if input("dltype").as_deref() != Some("org") {
            from = end;
            continue;
        }
        let before = &html[from..start];
        let bold = &before[before.rfind("<strong>")? + 8..];
        let price = price(&html_unescape(bold.split("</strong>").next()?))?;
        let action = match attr(form.split('>').next()?, "action") {
            Some(a) if !a.is_empty() => own_archiver(&a, host, gid)?,
            _ => page.to_string(),
        };
        // "Current Funds: 12,345 GP", before both archives. ExHentai's page doesn't say, and
        // its price must not be taken for it.
        let shown = page_text(&html[..start], usize::MAX);
        let funds = shown.split_once("Current Funds").and_then(|(_, t)| {
            let t = t.split("GP").next()?.trim_end();
            let digits = t.trim_end_matches(|c: char| c.is_ascii_digit() || c == ',');
            number(&t[digits.len()..])
        });
        let check = input("dlcheck").unwrap_or_else(|| "Download Original Archive".into());
        return Some(ArchiveOffer {
            price,
            funds,
            action,
            form: format!("dltype=org&dlcheck={}", url_encode(&check)),
        });
    }
    None
}

/// The archive server's link in the page that follows: a link, or where its script goes.
pub fn archive_link(html: &str) -> Option<String> {
    html.split(['"', '\'']).map(html_unescape).find(|u| {
        u.strip_prefix("https://")
            .or_else(|| u.strip_prefix("http://"))
            .and_then(|r| r.split_once('/'))
            .is_some_and(|(host, path)| {
                host.split(':')
                    .next()
                    .is_some_and(|h| h.ends_with(".hath.network"))
                    && path.starts_with("archive/")
            })
    })
}

/// What an image page's "Reload broken image" asks for: the picture from another server.
pub fn other_server(html: &str) -> Option<String> {
    let (_, rest) = html.split_once("nl('")?;
    let token = rest.split_once('\'')?.0;
    let sound = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    (!token.is_empty() && token.len() <= 40 && token.bytes().all(sound)).then(|| token.to_string())
}

/// The pages a gallery's page lists. Only its own (`gid`, when known): a comment can link to
/// a picture of another gallery.
pub fn parse_gallery_pages(html: &str, gid: Option<&str>) -> Result<GalleryPages, Failure> {
    let mut pages = Vec::new();
    // The thumbnails, between the gallery's data and the comments.
    let mut rest = html.split_once("id=\"gdt\"").map_or(html, |(_, r)| r);
    rest = rest.split_once("id=\"cdiv\"").map_or(rest, |(r, _)| r);
    while let Some(i) = rest.find("/s/") {
        rest = &rest[i + 3..];
        let Some((code, tail)) = rest.split_once('/') else {
            break;
        };
        if code.len() != 10 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let Some(page) = tail
            .split_once('"')
            .and_then(|(id, _)| id.rsplit_once('-'))
            .filter(|(of, _)| gid.is_none_or(|g| g == *of))
            .and_then(|(_, n)| n.parse::<i64>().ok())
        else {
            continue;
        };
        if pages.iter().any(|p: &SitePage| p.page == page) {
            continue;
        }
        // The file name, in the thumbnail's title just after the link.
        let near = first_bytes(tail, 600);
        let name = near
            .split_once(&format!("title=\"Page {page}: "))
            .and_then(|(_, t)| t.split_once('"'))
            .map(|(n, _)| html_unescape(n))
            .unwrap_or_default();
        pages.push(SitePage {
            page,
            code: code.to_ascii_lowercase(),
            name,
        });
    }
    let total = html
        .split_once("class=\"gpc\">")
        .and_then(|(_, t)| t.split_once('<'))
        .and_then(|(t, _)| t.split(" of ").nth(1))
        .and_then(|t| t.split_whitespace().next())
        .and_then(|n| n.replace(',', "").parse::<i64>().ok())
        .unwrap_or(pages.len() as i64);
    if pages.is_empty() {
        if html.contains("Content Warning") || html.contains("Offensive For Everyone") {
            return Err(Failure::Unreadable("the gallery shows a content warning first; open it once in the browser and choose to always view such galleries".into()));
        }
        return Err(unexpected(html));
    }
    Ok(GalleryPages {
        pages,
        total,
        comment: uploader_comment(html).unwrap_or_default(),
    })
}

pub fn parse_gdata(body: &str) -> Result<Vec<Metadata>, Failure> {
    let v: Value = serde_json::from_str(body).map_err(|_| {
        Failure::Unexpected(format!(
            "an API reply that is not JSON: \"{}\"",
            page_text(body, 160)
        ))
    })?;
    let list = v["gmetadata"].as_array().ok_or_else(|| {
        Failure::Unexpected(format!(
            "an API reply without gallery data: \"{}\"",
            page_text(body, 160)
        ))
    })?;
    Ok(list
        .iter()
        .filter(|m| m.get("error").is_none())
        .filter_map(|m| {
            // Numbers arrive as numbers or as strings ("filecount": "329").
            let int = |v: &Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
            let gid = int(&m["gid"])?;
            // The version chain: the first version, and the newest with its token (the gallery itself when it is the newest).
            let token = m["token"].as_str().unwrap_or("").to_string();
            let (current, current_key) = match (int(&m["current_gid"]), m["current_key"].as_str()) {
                (Some(c), Some(k)) if c > 0 && !k.is_empty() => (c, k.to_string()),
                _ => (gid, token),
            };
            let parent = match (int(&m["parent_gid"]), m["parent_key"].as_str()) {
                (Some(p), Some(k)) if p > 0 && !k.is_empty() => Some((p, k.to_string())),
                _ => None,
            };
            let versions = Some(VersionLinks {
                first: int(&m["first_gid"]).filter(|f| *f > 0).unwrap_or(gid),
                current,
                current_key,
                parent,
            });
            Some(Metadata {
                posted: int(&m["posted"]).filter(|t| *t > 0).map(|t| t * 1000),
                id: gid.to_string(),
                versions,
                origin: None,
                // The average rating, a string ("4.53").
                rating: m["rating"]
                    .as_str()
                    .and_then(|r| r.parse::<f64>().ok())
                    .or_else(|| m["rating"].as_f64())
                    .filter(|r| (0.0..=5.0).contains(r)),
                // The total of the original files, in bytes.
                size: int(&m["filesize"]).filter(|b| *b > 0),
                moved_from: None,
                chapters: None,
                title: html_unescape(m["title"].as_str()?),
                title_jpn: html_unescape(m["title_jpn"].as_str().unwrap_or("")),
                category: m["category"].as_str().unwrap_or("").to_string(),
                pages: int(&m["filecount"])?,
                thumb: m["thumb"].as_str().unwrap_or("").to_string(),
                tags: {
                    let mut tags: Vec<(String, String)> = m["tags"]
                        .as_array()
                        .map(|tags| {
                            tags.iter()
                                .filter_map(|t| t.as_str())
                                .map(|t| match t.split_once(':') {
                                    Some((ns, name)) => (ns.to_string(), name.to_string()),
                                    None => (String::new(), t.to_string()),
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    // Who uploaded it: kept as an uploader: tag (the first uploader keeps a gallery current).
                    if let Some(u) = m["uploader"]
                        .as_str()
                        .map(html_unescape)
                        .filter(|u| !u.trim().is_empty() && u != "(Disowned)")
                    {
                        tags.push(("uploader".to_string(), u.trim().to_string()));
                    }
                    tags
                },
            })
        })
        .collect())
}

impl Provider for EHentai {
    fn site(&self) -> &'static str {
        self.site
    }

    fn name(&self) -> &'static str {
        self.name
    }

    fn pace_key(&self) -> &'static str {
        SITE
    }

    fn needs_sign_in(&self) -> bool {
        self.sign_in
    }

    fn covers(&self) -> &'static [&'static str] {
        if self.sign_in {
            &[SITE]
        } else {
            &[]
        }
    }

    fn sign_in_fields(&self) -> &'static [SignInField] {
        if self.sign_in {
            &[MEMBER_ID, PASS_HASH, IGNEOUS, SETTINGS_KEY]
        } else {
            &[MEMBER_ID, PASS_HASH, SETTINGS_KEY]
        }
    }

    fn has_versions(&self) -> bool {
        true
    }

    fn batch_size(&self) -> usize {
        25
    }

    fn gallery_from_url(&self, url: &str) -> Option<Candidate> {
        // https://e-hentai.org/g/{id}/{token}/, also without https or the trailing slash.
        let host = self.base.trim_start_matches("https://");
        let rest = url
            .trim()
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_start_matches("www.");
        let path = rest.strip_prefix(host)?.strip_prefix("g/")?;
        let mut parts = path.split('/');
        let (id, token) = (parts.next()?, parts.next()?);
        if id.is_empty()
            || !id.bytes().all(|b| b.is_ascii_digit())
            || token.is_empty()
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Candidate {
            id: id.into(),
            token: token.into(),
            title: String::new(),
            url: format!("{}g/{id}/{token}/", self.base),
            score: 1.0,
            listing: None,
            favorite: false,
            cover_match: false,
            favcat: String::new(),
        })
    }

    fn search(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        words: &[String],
        exact: bool,
        language: Option<&str>,
    ) -> Result<Vec<Candidate>, Failure> {
        let joined = words.join(" ");
        let mut query = if exact {
            format!("\"{joined}\"")
        } else {
            joined
        };
        // "  makes it an exact tag match (language:english, not a prefix).
        if let Some(lang) = language.filter(|l| l.bytes().all(|b| b.is_ascii_lowercase())) {
            query.push_str(&format!(" language:{lang}$"));
        }
        // "sl=dm_2" asks for the Extended layout (what "inline_set=dm_e" would set):
        // page counts and full tag lists right on the results page, so most
        // galleries need no metadata request at all. It changes nothing in the account.
        let cookie = match cookie {
            Some(c) => format!("{c}; sl=dm_2"),
            None => "sl=dm_2".to_string(),
        };
        let url = format!("{}?f_search={}", self.base, url_encode(&query));
        let r = t
            .get(&url, Some(&cookie))
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        check(&r)?;
        parse_search(&r.body, self.base)
    }

    // "name" matches the name in an artist or group tag as well as in a title, so a
    // circle the folder name calls an artist (or the other way round) is still found.
    fn can_search_by_maker(&self) -> bool {
        true
    }

    fn can_search_by_cover(&self) -> bool {
        true
    }

    fn reads_comments(&self) -> bool {
        true
    }

    fn reads_favorite_notes(&self) -> bool {
        true
    }

    fn favorite_popup(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        url: &str,
    ) -> Option<Result<crate::FavoritePopup, Failure>> {
        let (_, c) =
            crate::recognise(url).filter(|(prov, _)| prov.pace_key() == self.pace_key())?;
        // The popup "Add to Favorites" opens: reading it changes nothing (the form posts).
        let popup = format!(
            "{}gallerypopups.php?gid={}&t={}&act=addfav",
            self.base, c.id, c.token
        );
        let r = match t.get(&popup, cookie) {
            Ok(r) => r,
            Err(e) => return Some(Err(Failure::Other(format!("{e:#}")))),
        };
        if let Err(f) = check(&r) {
            return Some(Err(f));
        }
        Some(parse_favorite_popup(&r.body))
    }

    fn favorite_notes_page(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        next: &str,
    ) -> Option<Result<(Vec<(i64, String)>, Option<String>), Failure>> {
        // Only a link to this site's own favorites list is followed.
        let url = if next.starts_with(&format!("{}favorites.php", self.base)) {
            next.to_string()
        } else {
            format!("{}favorites.php?favcat=all", self.base)
        };
        let r = match t.get(&url, cookie) {
            Ok(r) => r,
            Err(e) => return Some(Err(Failure::Other(format!("{e:#}")))),
        };
        if let Err(f) = check(&r) {
            return Some(Err(f));
        }
        Some(parse_favorite_notes(&r.body))
    }

    fn gallery_pages(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        url: &str,
        p: usize,
    ) -> Option<Result<GalleryPages, Failure>> {
        let (_, c) =
            crate::recognise(url).filter(|(prov, _)| prov.pace_key() == self.pace_key())?;
        let page = on_exhentai(&c.url)
            .filter(|_| self.site == EX_SITE)
            .unwrap_or_else(|| c.url.clone());
        let page_url = if p == 0 {
            page
        } else {
            format!("{page}?p={p}")
        };
        let r = match t.get(&page_url, cookie) {
            Ok(r) => r,
            Err(e) => return Some(Err(Failure::Other(format!("{e:#}")))),
        };
        if let Err(f) = check(&r) {
            return Some(Err(f));
        }
        Some(parse_gallery_pages(&r.body, Some(&c.id.to_string())))
    }

    /// The site's file search, by the cover's SHA-1: galleries whose cover is that file,
    /// or one its similarity scan finds alike (a re-save, a light edit). As LANraragi does.
    fn search_by_cover(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        sha1: &str,
    ) -> Option<Result<Vec<Candidate>, Failure>> {
        if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let cookie = match cookie {
            Some(c) => format!("{c}; sl=dm_2"),
            None => "sl=dm_2".to_string(),
        };
        let url = format!("{}?f_shash={sha1}&fs_similar=on&fs_covers=on", self.base);
        let r = match t.get(&url, Some(&cookie)) {
            Ok(r) => r,
            Err(e) => return Some(Err(Failure::Other(format!("{e:#}")))),
        };
        if let Err(f) = check(&r) {
            return Some(Err(f));
        }
        // The last cover search page as the site sent it, kept in the logs folder (one file, replaced
        // each time): what decided a review can be looked at afterwards.
        let _ = pandeh_core::log::save_page("last-cover-search", &r.body);
        Some(parse_search(&r.body, self.base))
    }

    fn search_favorites(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        words: &[String],
    ) -> Option<Result<Vec<Candidate>, Failure>> {
        // Favorites belong to an account: only with a sign-in.
        let cookie = cookie.filter(|c| c.contains("ipb_member_id"))?;
        let cookie = format!("{cookie}; sl=dm_2");
        let url = format!(
            "{}favorites.php?favcat=all&f_search={}",
            self.base,
            url_encode(&words.join(" "))
        );
        let r = match t.get(&url, Some(&cookie)) {
            Ok(r) => r,
            Err(e) => return Some(Err(Failure::Other(format!("{e:#}")))),
        };
        if let Err(f) = check(&r) {
            return Some(Err(f));
        }
        Some(match parse_search(&r.body, self.base) {
            // A favorites page with nothing on it that reads as results: nothing in the favorites.
            Err(Failure::Unreadable(_)) => Ok(Vec::new()),
            Ok(mut found) => {
                found.iter_mut().for_each(|c| c.favorite = true);
                Ok(found)
            }
            other => other,
        })
    }

    fn fetch(
        &self,
        t: &dyn Transport,
        cookie: Option<&str>,
        items: &[Candidate],
    ) -> Result<Vec<Metadata>, Failure> {
        let list: Vec<Value> = items
            .iter()
            .take(self.batch_size())
            .map(|c| json!([c.id.parse::<i64>().unwrap_or(0), c.token]))
            .collect();
        let body = json!({"method": "gdata", "gidlist": list, "namespace": 1}).to_string();
        let r = t
            .post_json(API, &body, cookie)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        check(&r)?;
        parse_gdata(&r.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_results_and_api_metadata() {
        let html = r#"<table><tr><td class="gl3c glname"><a href="https://e-hentai.org/g/3341987/c0ffee0001/"><div class="glink">[Circle (Artist)] Tom &amp; Jerry (Parody) [English]</div></a></td></tr>
            <tr><td><a href="https://e-hentai.org/g/3341987/c0ffee0001/">again</a><a href="https://e-hentai.org/g/729406/c0ffee0005/"><div class="glink">Second</div></a></td></tr>
            <a href="https://e-hentai.org/g/notanumber/zz/">x</a></table>"#;
        let c = parse_search(html, "https://e-hentai.org/").unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].id.as_str(), c[0].token.as_str(), c[0].title.as_str()),
            (
                "3341987",
                "c0ffee0001",
                "[Circle (Artist)] Tom & Jerry (Parody) [English]"
            )
        );
        assert_eq!(c[1].url, "https://e-hentai.org/g/729406/c0ffee0005/");

        let body = r#"{"gmetadata":[{"gid":3341987,"token":"c0ffee0001","title":"Title","title_jpn":"","category":"Doujinshi","thumb":"https://ehgt.org/x.jpg","uploader":"Some Uploader","filecount":"329","tags":["parody:original","female:stockings","plain"]},{"gid":5,"error":"Key missing, or incorrect key provided."}]}"#;
        let m = parse_gdata(body).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(
            (m[0].id.as_str(), m[0].pages, m[0].category.as_str()),
            ("3341987", 329, "Doujinshi")
        );
        assert_eq!(
            m[0].tags,
            [
                ("parody".to_string(), "original".to_string()),
                ("female".to_string(), "stockings".to_string()),
                (String::new(), "plain".to_string()),
                ("uploader".to_string(), "Some Uploader".to_string())
            ]
        );

        assert!(matches!(
            check(&Response {
                retry_after: None,
                status: 200,
                body: "Your IP address has been temporarily banned for excessive pageloads".into()
            }),
            Err(Failure::Banned(_))
        ));
        assert!(matches!(
            check(&Response {
                retry_after: None,
                status: 503,
                body: String::new()
            }),
            Err(Failure::Throttled(503, None))
        ));
        assert!(check(&Response {
            retry_after: None,
            status: 200,
            body: "<html>fine</html>".into()
        })
        .is_ok());
        assert_eq!(url_encode("\"a b&c\""), "%22a+b%26c%22");
    }

    #[test]
    fn compact_results_keep_no_tags_extended_ones_keep_all() {
        // Compact (an account's own layout can win over the Extended one asked for): a few
        // of the tags only, so none are taken from it; the page count still is.
        let compact = r#"<table class="itg gltc"><tr><td class="gl1c glcat"><div class="cn ct2">Doujinshi</div></td>
            <td class="gl2c"><div id="posted_11">2026-11-08 15:23</div></td>
            <td class="gl3c glname"><a href="https://e-hentai.org/g/11/abc11/"><div class="glink">Title</div><div><div class="gt" title="artist:someone">someone</div><div class="gt" title="female:glasses">glasses</div></div></a></td>
            <td class="gl4c glhide"><div><a href="https://e-hentai.org/uploader/u">u</a></div><div>12 pages</div></td></tr></table>"#;
        let c = parse_search(compact, "https://e-hentai.org/").unwrap();
        let l = c[0].listing.as_ref().expect("page count read");
        assert_eq!(l.pages, 12);
        assert!(l.tags.is_empty(), "compact tags kept: {:?}", l.tags);

        let extended = r#"<table class="itg glte"><tr><td class="gl1e"><div><a href="https://e-hentai.org/g/12/abc12/"><img src="https://ehgt.org/x.webp" /></a></div></td>
            <td class="gl2e"><div><div class="gl3e"><div class="cn ct2">Doujinshi</div><div id="posted_12">2026-11-08</div><div>30 pages</div></div>
            <a href="https://e-hentai.org/g/12/abc12/"><div class="gl4e glname"><div class="glink">Other</div><div><table>
            <tr><td class="tc">artist:</td><td><div class="gt" title="artist:someone">someone</div></td></tr>
            <tr><td class="tc">female:</td><td><div class="gtl" title="female:glasses">glasses</div></td></tr></table></div></div></a></div></td></tr></table>"#;
        let c = parse_search(extended, "https://e-hentai.org/").unwrap();
        let l = c[0].listing.as_ref().unwrap();
        assert_eq!((l.pages, l.tags.len()), (30, 2));
    }

    #[test]
    fn a_picture_linked_in_a_comment_is_no_page_of_the_gallery() {
        let link = |of: &str| format!(r#"<a href="https://e-hentai.org/s/0123456789/{of}">"#);
        let own = format!(r#"{}<div title="Page 1: a.jpg"></div></a>"#, link("77-1"));
        let html = format!(
            r#"{}<div id="gdt">{own}</div><div id="cdiv">{}{}</div>"#,
            link("5-3"),
            link("5-729"),
            link("77-2")
        );
        let pages = |html: &str| -> Vec<i64> {
            let g = parse_gallery_pages(html, Some("77")).unwrap();
            g.pages.iter().map(|p| p.page).collect()
        };
        assert_eq!(pages(&html), [1]);
        // By the gallery's number too, should the page be laid out another way.
        assert_eq!(pages(&format!("{own}{}", link("5-729"))), [1]);
    }

    #[test]
    fn the_reload_link_names_another_server() {
        let html = r##"<a href="#" onclick="return nl('40000-123456')">Reload broken image</a>"##;
        assert_eq!(other_server(html).as_deref(), Some("40000-123456"));
        assert_eq!(other_server("nl('a&b=c')"), None);
    }

    #[test]
    fn a_page_list_is_never_cut_inside_a_character() {
        // The 600 bytes after a link end inside a character at two of these three lengths.
        for pad in 0..3 {
            let html = format!(
                r#"<a href="https://e-hentai.org/s/0123456789/77-1"><div title="Page 1: {}一.jpg"></div></a><p>{}</p>"#,
                "a".repeat(pad),
                "ゆ".repeat(400)
            );
            let g = parse_gallery_pages(&html, None).unwrap();
            assert_eq!(
                (g.pages.len(), g.pages[0].name.as_str()),
                (1, format!("{}一.jpg", "a".repeat(pad)).as_str())
            );
        }
        assert_eq!(
            (
                first_bytes("aゆ", 3),
                first_bytes("aゆ", 4),
                first_bytes("", 5)
            ),
            ("a", "aゆ", "")
        );
    }

    #[test]
    fn reads_my_tags() {
        // The structure of the site's My Tags page, with made-up tags.
        let row = |id: u32, tag: &str, color: &str, weight: i32, hide: bool, watch: bool| {
            let c = |on: bool| if on { r#" checked="checked""# } else { "" };
            format!(
                r##"<div id="usertag_{id}"><div><div id="tagpreview_{id}" class="gt" style="color:#090909" title="{tag}">x</div></div>
                <div><input type="checkbox" id="tagwatch_{id}" onchange="a()"{}></div><div><input type="checkbox" id="taghide_{id}" onchange="b()"{}></div>
                <div><input type="text" id="tagcolor_{id}" class="tagcolor" value="{color}" placeholder="#default"></div>
                <div><input type="text" id="tagweight_{id}" value="{weight}" placeholder="10"></div></div>"##,
                c(watch),
                c(hide)
            )
        };
        let html = format!(
            r##"<script>var tagset_color = "ABCDEF";
var tagset_name = "Mine \"two\"";</script>
            <select onchange="change_tagset(this.value)"><option value="1">Tagset #1 (63)</option><option value="4" selected="selected">Mine "two" (3)</option></select>
            <input type="checkbox" name="tagset_enable" id="tagset_enable" onchange="c()">
            <div id="usertags_outer"><div id="usertag_0"><input id="tagwatch_0"><input id="tagweight_0" value="10"></div>{}{}{}</div>"##,
            row(11, "female:glasses", "#FF0000", 50, false, true),
            row(12, "male:beard", "", -20, false, false),
            row(13, "other:ai generated", "", 10, true, false),
        );
        let p = parse_mytags(&html).unwrap();
        assert_eq!(
            (p.tagsets, p.selected),
            (
                vec![
                    (1, "Tagset #1".to_string()),
                    (4, "Mine \"two\"".to_string())
                ],
                4
            )
        );
        assert_eq!(
            (p.set.name.as_str(), p.set.enabled, p.set.color.as_str()),
            ("Mine \"two\"", false, "#ABCDEF")
        );
        let t = |i: usize| {
            (
                p.set.tags[i].tag.as_str(),
                p.set.tags[i].color.as_str(),
                p.set.tags[i].weight,
                p.set.tags[i].hidden,
                p.set.tags[i].watched,
            )
        };
        assert_eq!(p.set.tags.len(), 3);
        assert_eq!(t(0), ("female:glasses", "#FF0000", 50, false, true));
        assert_eq!(t(1), ("male:beard", "", -20, false, false));
        assert_eq!(t(2), ("other:ai generated", "", 10, true, false));
        assert!(parse_mytags("<p>This page requires you to log on.</p>").is_err());
    }

    #[test]
    fn only_a_page_that_says_so_counts_as_no_hits() {
        assert_eq!(
            parse_search("<html><p>No hits found</p></html>", "https://e-hentai.org/").unwrap(),
            []
        );
        // A blank page (ExHentai without a valid sign-in) or an unknown layout is not "not found".
        assert!(
            matches!(parse_search("", "https://e-hentai.org/"), Err(Failure::Unexpected(m)) if m.contains("blank page"))
        );
        assert!(
            matches!(parse_search("<html><body><script>x()</script><h1>Something new</h1></body></html>", "https://e-hentai.org/"), Err(Failure::Unexpected(m)) if m.contains("\"Something new\""))
        );
        // Everything hidden by the account's own filters: no hits, like "No hits found".
        assert_eq!(
            parse_search(
                "<html><p>No unfiltered results found.</p></html>",
                "https://exhentai.org/"
            )
            .unwrap(),
            []
        );
        // A real search page with nothing readable on it: only this search fails, quoting what follows the search box.
        let odd = "<html><div id=\"nb\">Front Page Watched</div><form><input name=\"f_search\" value=\"x\"></form><p>Something about this search</p></html>";
        assert!(
            matches!(parse_search(odd, "https://exhentai.org/"), Err(Failure::Unreadable(m)) if m.contains("\"Something about this search\"") && !m.contains("Front Page"))
        );
        let refusals = [
            "You are opening pages too fast, thus placing a heavy load on the server. Back down, or your IP address will be automatically banned.",
            "The connection to the server was canceled during the page load.",
            "Your IP was automatically blocked for opening a huge amount of connections.",
            "<h1>Error 509 - Bandwidth Exceeded</h1>",
        ];
        for body in refusals {
            assert!(
                matches!(
                    check(&Response {
                        retry_after: None,
                        status: 200,
                        body: body.into()
                    }),
                    Err(Failure::Banned(_))
                ),
                "{body}"
            );
        }
        assert!(matches!(check(&Response { retry_after: None, status: 200, body: "Page load has been aborted due to a fatal error. A report has been dispatched to site staff.".into() }), Err(Failure::Unexpected(_))));
        assert!(matches!(
            parse_gdata("<html>oops</html>"),
            Err(Failure::Unexpected(_))
        ));
        assert_eq!(
            page_text("<p>a &amp;\n <b>b</b></p><style>.x{}</style>c", 100),
            "a & b c"
        );
    }
}

/// One My Tags page: the account's tagsets (number, name) and the shown one's tags.
#[derive(Debug, PartialEq)]
pub struct MyTagsPage {
    pub tagsets: Vec<(i64, String)>,
    pub selected: i64,
    pub set: pandeh_core::styles::ImportedSet,
}

/// The HTML element carrying `id="<id>"`, from `<` to `>`.
fn element_with_id<'a>(html: &'a str, id: &str) -> Option<&'a str> {
    let at = html.find(&format!("id=\"{id}\""))?;
    let start = html[..at].rfind('<')?;
    let end = at + html[at..].find('>')?;
    Some(&html[start..=end])
}

fn attr(element: &str, name: &str) -> Option<String> {
    let at = element.find(&format!(" {name}=\""))? + name.len() + 3;
    let len = element[at..].find('"')?;
    Some(html_unescape(&element[at..at + len]))
}

/// A checkbox is ticked: `checked`, with or without a value.
fn checked(element: &str) -> bool {
    element
        .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .any(|w| w == "checked" || w.starts_with("checked="))
}

/// `var name = "value";` from the page's script.
fn js_string(html: &str, name: &str) -> Option<String> {
    let at = html.find(&format!("var {name} = \""))? + name.len() + 8;
    let mut out = String::new();
    let mut chars = html[at..].chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '"' => return Some(out),
            c => out.push(c),
        }
    }
    None
}

/// Read a saved or fetched `https://e-hentai.org/mytags` page.
pub fn parse_mytags(html: &str) -> Result<MyTagsPage, String> {
    if html.contains("This page requires you to log on") {
        return Err("E-Hentai asks to sign in: save your sign-in in the lookup tab first".into());
    }
    if !html.contains("id=\"usertags_outer\"") {
        return Err("this is not a My Tags page".into());
    }
    // The tagset menu: <option value="2" selected="selected">Test (7)</option>.
    let mut tagsets = Vec::new();
    let mut selected = 1;
    let menu = html.find("change_tagset(").map_or("", |i| &html[i..]);
    let menu = &menu[..menu.find("</select>").unwrap_or(menu.len())];
    for part in menu.split("<option").skip(1) {
        let Some((head, rest)) = part.split_once('>') else {
            continue;
        };
        let Some(id) = attr(&format!(" {head}"), "value").and_then(|v| v.parse::<i64>().ok())
        else {
            continue;
        };
        let label = html_unescape(rest.split('<').next().unwrap_or("").trim());
        // "Test (7)": the count is not part of the name.
        let name = match label.rsplit_once(" (") {
            Some((n, count))
                if count
                    .trim_end_matches(')')
                    .bytes()
                    .all(|b| b.is_ascii_digit()) =>
            {
                n.to_string()
            }
            _ => label,
        };
        if head.contains("selected") {
            selected = id;
        }
        tagsets.push((id, name));
    }
    let name = js_string(html, "tagset_name")
        .or_else(|| {
            tagsets
                .iter()
                .find(|t| t.0 == selected)
                .map(|t| t.1.clone())
        })
        .unwrap_or_else(|| format!("Tagset #{selected}"));
    let color = js_string(html, "tagset_color").unwrap_or_default();
    let enabled = element_with_id(html, "tagset_enable").is_none_or(checked);

    let mut set = pandeh_core::styles::ImportedSet {
        name,
        enabled,
        color: if color.is_empty() {
            String::new()
        } else {
            format!("#{}", color.trim_start_matches('#'))
        },
        tags: Vec::new(),
    };
    let mut rest = html;
    while let Some(at) = rest.find("id=\"tagpreview_") {
        rest = &rest[at + 15..];
        let id: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if id.is_empty() || id == "0" {
            continue;
        }
        let Some(tag) =
            element_with_id(html, &format!("tagpreview_{id}")).and_then(|e| attr(e, "title"))
        else {
            continue;
        };
        let input = |what: &str| element_with_id(html, &format!("{what}_{id}"));
        set.tags.push(pandeh_core::styles::ImportedTag {
            tag,
            color: input("tagcolor")
                .and_then(|e| attr(e, "value"))
                .unwrap_or_default(),
            weight: input("tagweight")
                .and_then(|e| attr(e, "value"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(pandeh_core::styles::DEFAULT_WEIGHT),
            hidden: input("taghide").is_some_and(checked),
            watched: input("tagwatch").is_some_and(checked),
        });
    }
    Ok(MyTagsPage {
        tagsets,
        selected,
        set,
    })
}

/// Every tagset on the account, read from My Tags with the user's sign-in: the
/// first page, then one more request per further tagset, spaced like searches.
pub fn fetch_mytags(
    t: &dyn Transport,
    clock: &dyn crate::Clock,
    cookie: &str,
) -> Result<Vec<pandeh_core::styles::ImportedSet>, String> {
    let get = |n: i64| -> Result<MyTagsPage, String> {
        let url = if n <= 1 {
            "https://e-hentai.org/mytags".to_string()
        } else {
            format!("https://e-hentai.org/mytags?tagset={n}")
        };
        let r = t.get(&url, Some(cookie)).map_err(|e| format!("{e:#}"))?;
        match check(&r) {
            Ok(()) => {}
            Err(Failure::Banned(m))
            | Err(Failure::Unexpected(m))
            | Err(Failure::Unreadable(m))
            | Err(Failure::Other(m)) => return Err(m),
            Err(Failure::Throttled(s, _)) => {
                return Err(format!("the site is busy (HTTP {s}); try again later"))
            }
        }
        parse_mytags(&r.body)
    };
    let first = get(1)?;
    let mut out = vec![first.set];
    for (n, _) in first.tagsets.iter().filter(|(n, _)| *n != first.selected) {
        clock.sleep_ms(crate::MIN_SEARCH_INTERVAL_MS);
        out.push(get(*n)?.set);
    }
    Ok(out)
}

/// The uploader's comment on a gallery page: the first comment, when it is marked
/// "Uploader Comment" (where the others have their score and votes), as plain text with
/// its line breaks. None when the uploader left no comment.
pub fn uploader_comment(html: &str) -> Option<String> {
    let comments = &html[html.find("id=\"cdiv\"")?..];
    let start = comments.find("class=\"c1\"")?;
    let first = &comments[start + 10..];
    // Just this comment: up to the next one.
    let first = &first[..first.find("class=\"c1\"").unwrap_or(first.len())];
    if !first.contains("Uploader Comment") {
        return None;
    }
    let body = &first[first.find("class=\"c6\"")?..];
    let body = &body[body.find('>')? + 1..];
    let body = &body[..body.find("</div>").unwrap_or(body.len())];
    // <br> to line breaks, other tags away, entities read.
    let mut text = String::new();
    let mut rest = body;
    while let Some(i) = rest.find('<') {
        text.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('>') else { break };
        let tag = rest[i + 1..i + j].trim().to_ascii_lowercase();
        if tag.starts_with("br") {
            text.push('\n');
        }
        rest = &rest[i + j + 1..];
    }
    text.push_str(rest);
    let text = html_unescape(&text);
    let text = text
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod comment_tests {
    use super::{
        image_limit, image_url, is_limit_image, listed_rating, parse_favorite_popup,
        uploader_comment,
    };
    use crate::Failure;

    #[test]
    fn the_uploader_comment_is_read_and_others_are_not() {
        let page = r#"<div id="cdiv" class="gm"><div class="c1"><div class="c2"><div class="c3">Posted on 14 November 2026, 17:36 by: &nbsp; <a href="https://e-hentai.org/uploader/SomeUploader">SomeUploader</a>&nbsp; &nbsp;</div><div class="c4 nosel">Uploader Comment</div><div class="c"></div></div><div class="c6" id="comment_0">https://shop.example/detail.php?product_id=12345<br />https://social.example/some_artist &amp; more</div></div><div class="c1"><div class="c2"><div class="c3">Posted on 15 November 2026 by: <a>Someone</a></div><div class="c4 nosel"><span>Score +16</span> [<a>Vote+</a>]</div></div><div class="c6" id="comment_1">This is amazing</div></div></div>"#;
        assert_eq!(uploader_comment(page).as_deref(), Some("https://shop.example/detail.php?product_id=12345\nhttps://social.example/some_artist & more"));
        // No uploader comment: the first is someone else's.
        let others = r#"<div id="cdiv" class="gm"><div class="c1"><div class="c2"><div class="c4 nosel"><span>Score +6</span></div></div><div class="c6" id="comment_1">Torrent please</div></div></div>"#;
        assert_eq!(uploader_comment(others), None);
        assert_eq!(uploader_comment("<html>no comments</html>"), None);
    }

    #[test]
    fn reads_the_favorites_popup() {
        // Shaped like the popup as served in 2026 (title and categories made up).
        let radio = |n: u32, name: &str, checked: bool| {
            format!(
                r#"<div style="height:25px; cursor:pointer"><div style="float:left"><input type="radio" name="favcat" value="{n}" id="fav{n}" style="position:relative; top:-1px"{} onclick="clicked_fav(this)"></div>
                <div style="float:left; padding:1px 1px 0 4px; height:15px; width:15px; background-image:url(https://exhentai.org/img/fav.png)" onclick="document.getElementById('fav{n}').click()"></div>
                <div style="float:left; padding-top:1px" onclick="document.getElementById('fav{n}').click()">{name}</div><div class="c"></div></div>"#,
                if checked { r#" checked="checked""# } else { "" }
            )
        };
        let page = |radios: String, remove: bool, note: &str| {
            format!(
                r#"<html><body><div class="stuffbox"><div>[Circle (Artist)] A Made-up Title [English]</div><form id="galpop" action="" method="post">
                <div class="nosel">{radios}{}</div><div><p>Favorite Note (Max 200 Characters)</p>
                <textarea name="favnote" cols="50" rows="4" style="width:325px">{note}</textarea><br>
                <div>2 / 10000 favorite note slots used. [<a href="https://ehwiki.org/wiki/Favorite">?</a>]<br><input type="submit" name="apply" value="Apply Changes"></div></div></form></div></body></html>"#,
                if remove {
                    r#"<div><input type="radio" name="favcat" value="favdel" id="favdel"><div onclick="document.getElementById('favdel').click()">Remove from Favorites</div></div>"#
                } else {
                    ""
                }
            )
        };
        let p = parse_favorite_popup(&page(
            radio(0, "Read later", false) + &radio(1, "Keepers", true),
            true,
            "Ends on a cliffhanger &amp; more",
        ))
        .unwrap();
        assert_eq!(p.note, "Ends on a cliffhanger & more");
        assert_eq!(p.category.as_deref(), Some("Keepers"));
        assert_eq!(p.notes_used, Some(2));
        // Not a favorite: no category, no note.
        let p = parse_favorite_popup(&page(
            radio(0, "Read later", true) + &radio(1, "Keepers", false),
            false,
            "",
        ))
        .unwrap();
        assert_eq!((p.note.as_str(), p.category), ("", None));
        // Signed out: no popup at all.
        assert!(matches!(
            parse_favorite_popup("<html>Please log in</html>"),
            Err(Failure::Unreadable(_))
        ));
    }

    /// A popup saved from the browser: `PANDEH_FAV_POPUP=<file> cargo test -p pandeh-lookup --lib saved_popup -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reads_a_saved_popup() {
        let Some(path) = std::env::var_os("PANDEH_FAV_POPUP") else {
            return;
        };
        let p = parse_favorite_popup(&std::fs::read_to_string(path).unwrap()).unwrap();
        println!(
            "note {:?}, category {:?}, notes used {:?}",
            p.note, p.category, p.notes_used
        );
    }

    #[test]
    fn reads_the_notes_and_next_link_of_a_favorites_page() {
        let note = |gid: i64, text: &str, shown: bool| {
            format!(
                r#"<div class="glink">t</div><div class="glfnote" style="display:{}" id="favnote_{gid}">{text}</div>"#,
                if shown { "" } else { "none" }
            )
        };
        let page = format!(
            r#"<form action="https://exhentai.org/favorites.php"></form>{}{}{}<a id="unext" href="https://exhentai.org/favorites.php?favcat=2&amp;next=4338074-1795188237">Next &gt;</a>"#,
            note(4326555, "Note: Reread the ending &amp; the afterword", true),
            note(4326809, "", false),
            note(4326811, "Note: x", true)
        );
        let (notes, next) = super::parse_favorite_notes(&page).unwrap();
        let noted: Vec<(i64, String)> = notes.iter().filter(|n| !n.1.is_empty()).cloned().collect();
        assert_eq!(
            noted,
            [
                (4326555, "Reread the ending & the afterword".to_string()),
                (4326811, "x".to_string())
            ]
        );
        assert!(
            notes.len() > noted.len(),
            "galleries with no note are listed too"
        );
        assert_eq!(
            next.as_deref(),
            Some("https://exhentai.org/favorites.php?favcat=2&next=4338074-1795188237")
        );
        // The last page: no next link (or one without an address).
        let last = page.replace(r#"<a id="unext" href="https://exhentai.org/favorites.php?favcat=2&amp;next=4338074-1795188237">"#, r#"<span id="unext">"#);
        assert_eq!(super::parse_favorite_notes(&last).unwrap().1, None);
        assert!(super::parse_favorite_notes("<html>Please log in</html>").is_err());
    }

    /// A favorites page saved from the browser: `PANDEH_FAV_PAGE=<file> cargo test -p pandeh-lookup --lib saved_favorites -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn reads_a_saved_favorites_page() {
        let Some(path) = std::env::var_os("PANDEH_FAV_PAGE") else {
            return;
        };
        let (notes, next) =
            super::parse_favorite_notes(&std::fs::read_to_string(path).unwrap()).unwrap();
        println!(
            "{} notes, lengths {:?}, next page {}",
            notes.len(),
            notes
                .iter()
                .map(|n| n.1.chars().count())
                .collect::<Vec<_>>(),
            next.is_some()
        );
    }

    #[test]
    fn reads_the_stars_of_a_results_row() {
        let row = |pos: &str| {
            format!(
                r#"<div class="gl3e"><div class="cn ct2">Doujinshi</div><div class="ir" style="background-position:{pos};opacity:1"></div></div>"#
            )
        };
        assert_eq!(listed_rating(&row("0px -1px")), Some(5.0));
        assert_eq!(listed_rating(&row("-16px -1px")), Some(4.0));
        assert_eq!(listed_rating(&row("-16px -21px")), Some(3.5));
        assert_eq!(listed_rating(&row("-64px -21px")), Some(0.5));
        assert_eq!(listed_rating("<div>no stars</div>"), None);
        // As the gallery page writes it (a space after the colon), average 4.67 drawn as 4.5.
        assert_eq!(
            listed_rating(
                r#"<div id="rating_image" class="ir" style="background-position: 0px -21px;"><img></div>"#
            ),
            Some(4.5)
        );
        // A gallery you rated shows your rating, coloured: not the site's average.
        assert_eq!(
            listed_rating(
                r#"<div id="rating_image" class="ir irb" style="background-position: 0px -1px;"><img></div>"#
            ),
            None
        );
        // In any colour (yours: red "irr" 0.5-2, green "irg" 2.5-4, blue "irb" 4.5-5); plain is the average.
        assert_eq!(
            listed_rating(
                r#"<div id="rating_image" class="ir irg" style="background-position: -32px -21px;"><img></div>"#
            ),
            None
        );
        assert_eq!(
            listed_rating(
                r#"<div id="rating_image" class="ir irr" style="background-position: -48px -21px;"><img></div>"#
            ),
            None
        );
        assert_eq!(
            listed_rating(r#"<div class="ir" style="background-position: -32px -21px;"></div>"#),
            Some(2.5)
        );
        assert_eq!(
            listed_rating(r#"<div class="ir" style="background-position: -48px -21px;"></div>"#),
            Some(1.5)
        );
    }

    #[test]
    fn reads_image_pages_and_the_image_limit() {
        let viewer = r#"<div id="i3"><a onclick="return load_image(2, 'abc')" href="https://e-hentai.org/s/abc/1-2"><img id="img" src="https://abcd.hath.network/h/x/keystamp=1;fileindex=2;xres=1280/002.jpg" style="height:1600px;width:1131px" onerror="this.onerror=null"></a></div>"#;
        assert_eq!(
            image_url(viewer).as_deref(),
            Some("https://abcd.hath.network/h/x/keystamp=1;fileindex=2;xres=1280/002.jpg")
        );
        assert_eq!(image_url("<div>nothing</div>"), None);
        assert!(is_limit_image("https://ehgt.org/g/509.gif"));
        assert!(!is_limit_image("https://abcd.hath.network/h/x/509.gif.jpg"));
        // My Home, as served in 2026 (thousands separated by commas).
        let home = r#"<h2>Image Limits</h2><div class="homebox"><p>Due to widespread usage of bulk downloaders, high-resolution images can be limited.</p><p>You are currently at <strong>1,234</strong> towards your account limit of <strong>50,000</strong>.</p><p>You can reset your image quota by spending <strong>0</strong> GP.</p></div>"#;
        assert_eq!(image_limit(home), Some((1234, 50_000)));
        assert_eq!(image_limit("<p>Image limits are not shown here</p>"), None);
    }
}
