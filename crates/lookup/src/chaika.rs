//! panda.chaika.moe (Panda Backup): an archive of galleries, many of them kept
//! from E-Hentai (including ones since removed there), others from FAKKU and
//! elsewhere. It has a public JSON API (docs/api in the pandachaika project):
//! keyword search with full records (title, tags, page count, the original
//! site's link) in one request, so nothing needs a second request unless a
//! gallery is chosen by hand. The site is slow and limits quickly: it is paced
//! far more gently than E-Hentai.

use crate::{Candidate, Failure, Metadata, Provider, Response, Settings, Transport};
use serde_json::Value;

pub const SITE: &str = "pandachaika";
const BASE: &str = "https://panda.chaika.moe/";

pub struct Chaika;
pub static CHAIKA: Chaika = Chaika;

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A reply that is not the API's JSON: a limit notice, an error page.
fn check(r: &Response) -> Result<Value, Failure> {
    let (status, body) = (r.status, r.body.as_str());
    match status {
        200 => serde_json::from_str(body).map_err(|_| {
            Failure::Unexpected(format!(
                "a reply that is not the API's: \"{}\"",
                crate::ehentai::page_text(body, 160)
            ))
        }),
        429 | 503 => Err(Failure::Throttled(status, r.retry_after)),
        404 => Ok(Value::Null),
        s => Err(Failure::Other(format!("HTTP {s}"))),
    }
}

/// One gallery record as the API gives it.
pub fn metadata(x: &Value) -> Option<Metadata> {
    let id = match &x["id"] {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    let s = |k: &str| x[k].as_str().unwrap_or("").trim().to_string();
    // "female:big_breasts": spaces are written as underscores.
    let tags = x["tags"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|t| {
                    let t = t.replace('_', " ");
                    match t.split_once(':') {
                        Some((ns, n)) => (ns.to_string(), n.to_string()),
                        None => (String::new(), t),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    // The original's page, when it came from another site (E-Hentai, FAKKU, ...).
    let link = s("link");
    let origin = (!link.is_empty() && !link.contains("chaika.moe")).then_some(link);
    Some(Metadata {
        posted: None,
        id,
        title: s("title"),
        title_jpn: s("title_jpn"),
        category: s("category"),
        pages: x["filecount"]
            .as_i64()
            .or_else(|| x["filecount"].as_str()?.parse().ok())
            .unwrap_or(0),
        tags,
        thumb: [s("thumbnail_url"), s("thumbnail")]
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_default(),
        versions: None,
        origin,
        rating: x["rating"]
            .as_f64()
            .or_else(|| x["rating"].as_str()?.parse().ok())
            .filter(|r| *r > 0.0),
        // "filesize": the pictures' total in bytes, as E-Hentai's File Size counts them.
        size: x["filesize"].as_i64().filter(|s| *s > 0),
        moved_from: None,
        chapters: None,
    })
}

fn candidate(m: Metadata) -> Candidate {
    Candidate {
        id: m.id.clone(),
        token: String::new(),
        title: m.title.clone(),
        url: format!("{BASE}gallery/{}/", m.id),
        score: 0.0,
        listing: Some(m),
        favorite: false,
        cover_match: false,
        favcat: String::new(),
    }
}

impl Provider for Chaika {
    fn site(&self) -> &'static str {
        SITE
    }

    fn name(&self) -> &'static str {
        "panda.chaika.moe"
    }

    /// Off until chosen: a slow site, searched after E-Hentai for what it lacks.
    fn default_enabled(&self) -> bool {
        false
    }

    /// One request every 30 s and a low daily allowance: the site limits quickly.
    fn default_pace(&self) -> Settings {
        Settings {
            search_interval_ms: 30_000,
            api_interval_ms: 30_000,
            daily_cap: 500,
            cap_on: true,
            accept_threshold: 0.85,
        }
    }

    fn min_interval_ms(&self) -> i64 {
        15_000
    }

    fn gallery_from_url(&self, url: &str) -> Option<Candidate> {
        let rest = url.split("chaika.moe/gallery/").nth(1)?;
        let id = rest.split(['/', '?', '#']).next()?;
        (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| Candidate {
            id: id.to_string(),
            token: String::new(),
            title: String::new(),
            url: format!("{BASE}gallery/{id}/"),
            score: 1.0,
            listing: None,
            favorite: false,
            cover_match: false,
            favcat: String::new(),
        })
    }

    /// One gallery per request (by its id here).
    fn batch_size(&self) -> usize {
        1
    }

    fn search(
        &self,
        t: &dyn Transport,
        _cookie: Option<&str>,
        words: &[String],
        _exact: bool,
        language: Option<&str>,
    ) -> Result<Vec<Candidate>, Failure> {
        // Keywords match anywhere in the title or the Japanese one, in any order.
        let mut url = format!(
            "{BASE}api/?gsp=&title={}&count=24",
            url_encode(&words.join(" "))
        );
        if let Some(lang) = language {
            url.push_str(&format!("&tags=language:{}", url_encode(lang)));
        }
        let r = t
            .get(&url, None)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        let v = check(&r)?;
        Ok(v["galleries"]
            .as_array()
            .map(|a| a.iter().filter_map(metadata).map(candidate).collect())
            .unwrap_or_default())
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
            .get(&format!("{BASE}api/?gd={}", url_encode(&c.id)), None)
            .map_err(|e| Failure::Other(format!("{e:#}")))?;
        let v = check(&r)?;
        Ok(metadata(&v).into_iter().collect())
    }
}

/// Downloads from the site at once: it allows two.
pub const DOWNLOADS_AT_ONCE: usize = 2;

/// An archive's download link here (`/archive/<n>/download/`, needing no sign-in).
pub fn is_download(url: &str) -> bool {
    url.split("://")
        .nth(1)
        .is_some_and(|r| r.starts_with("panda.chaika.moe/archive/") && r.contains("/download"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_record_gives_rating_size_and_the_original_link() {
        let v: serde_json::Value = serde_json::from_str(r#"{"archives": [{"download": "/archive/90002/download/", "id": 90002}], "category": "Doujinshi", "filecount": 8, "filesize": 12345678, "gid": "3000123", "id": 90001, "link": "https://e-hentai.org/g/3000123/c0ffee0004/", "rating": 4.25, "tags": ["artist:ito_example", "female:big_breasts"], "title": "(C99) [Example Circle (Ito Example)] LANTERN HARBOR [English]", "title_jpn": "x"}"#).unwrap();
        let m = super::metadata(&v).unwrap();
        assert_eq!((m.pages, m.rating, m.size), (8, Some(4.25), Some(12345678)));
        assert_eq!(
            m.origin.as_deref(),
            Some("https://e-hentai.org/g/3000123/c0ffee0004/")
        );
        assert!(m.tags.contains(&("female".into(), "big breasts".into())));
        assert!(super::is_download(
            "https://panda.chaika.moe/archive/90002/download/"
        ));
        assert!(!super::is_download(
            "https://panda.chaika.moe/archive/90002/"
        ));
    }
}
