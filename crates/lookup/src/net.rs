//! The real network, clock and credential store.

use crate::{Clock, Response, Transport};
use anyhow::Result;
use std::time::Duration;

/// HTTP over `ureq`. Statuses are returned, not turned into errors, so the
/// queue can tell throttling from a ban.
pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // An API key (Koakuma's) goes along on a redirect within the same site: Koakuma
            // leads a merged gallery's link to the one it joined, which a request without
            // the key is refused (its age gate). Never to another site.
            .redirect_auth_headers(ureq::config::RedirectAuthHeaders::SameHost)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("Mozilla/5.0 (compatible; gallery-metadata-lookup)")
            .build();
        Http {
            agent: config.into(),
        }
    }
}

impl Http {
    /// For a new version of PandEH: HTTPS only, wherever a redirect leads (GitHub keeps its
    /// files on another host).
    pub fn https_only() -> Http {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .https_only(crate::update::stand_in().is_none())
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("Mozilla/5.0 (compatible; PandEH)")
            .build();
        Http {
            agent: config.into(),
        }
    }

    /// Download a file (a cover image for the review list).
    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let mut resp = self
            .agent
            .get(url)
            .config()
            .timeout_global(Some(Duration::from_secs(30 * 60)))
            .build()
            .call()?;
        anyhow::ensure!(
            resp.status().as_u16() == 200,
            "HTTP {}",
            resp.status().as_u16()
        );
        // Release archives run to tens of megabytes; the default body limit is far smaller.
        Ok(resp
            .body_mut()
            .with_config()
            .limit(400 << 20)
            .read_to_vec()?)
    }
}

/// A sign-in that is an API key (`api_key=…`, Koakuma's) instead of cookies.
fn api_key(cookie: &str) -> Option<&str> {
    cookie
        .trim()
        .strip_prefix("api_key=")
        .filter(|k| !k.is_empty() && !k.contains(';'))
}

/// A reply's `Retry-After` in seconds (the date form is not read: no site here sends it).
fn retry_after<B>(resp: &ureq::http::Response<B>) -> Option<i64> {
    resp.headers()
        .get("retry-after")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

impl Transport for Http {
    fn get(&self, url: &str, cookie: Option<&str>) -> Result<Response> {
        let mut req = self.agent.get(url);
        match cookie {
            // Sent as the API asks for it, never as a cookie.
            Some(c) if api_key(c).is_some() => {
                req = req
                    .header(
                        "Authorization",
                        format!("Bearer {}", api_key(c).unwrap_or_default()),
                    )
                    .header("Accept", "application/vnd.api+json");
            }
            Some(c) => req = req.header("Cookie", c),
            None => {}
        }
        let mut resp = req.call()?;
        let retry_after = retry_after(&resp);
        Ok(Response {
            status: resp.status().as_u16(),
            body: resp.body_mut().read_to_string()?,
            retry_after,
        })
    }

    fn post_json(&self, url: &str, body: &str, cookie: Option<&str>) -> Result<Response> {
        let mut req = self
            .agent
            .post(url)
            .header("Content-Type", "application/json");
        if let Some(c) = cookie {
            req = req.header("Cookie", c);
        }
        let mut resp = req.send(body)?;
        let retry_after = retry_after(&resp);
        Ok(Response {
            status: resp.status().as_u16(),
            body: resp.body_mut().read_to_string()?,
            retry_after,
        })
    }
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        pandeh_core::now_ms()
    }
    fn sleep_ms(&self, ms: i64) {
        std::thread::sleep(Duration::from_millis(ms.max(0) as u64));
    }
}

const SERVICE: &str = "PandEH";

/// The user's own session cookie for a site, kept in the operating system's
/// credential store (Windows Credential Manager, macOS Keychain, …) — never
/// in the database, exports or logs.
pub fn session(site: &str) -> Option<String> {
    keyring::Entry::new(SERVICE, site)
        .ok()?
        .get_password()
        .ok()
        .filter(|s| !s.is_empty())
}

pub fn set_session(site: &str, cookie: &str) -> Result<()> {
    let entry = keyring::Entry::new(SERVICE, site)?;
    if cookie.trim().is_empty() {
        // Removing something that is not there is fine.
        let _ = entry.delete_credential();
    } else {
        entry.set_password(cookie.trim())?;
    }
    Ok(())
}

/// ExHentai's own cookie, `igneous`, is handed out by exhentai.org to a
/// signed-in E-Hentai account that may use it. Asks once (as a browser does
/// on its first visit) and returns the cookie with it added.
/// The settings key (`sk`) of an E-Hentai or ExHentai sign-in: which of the account's
/// settings profiles the site applies. Without it, pages come with the site's defaults: no
/// favorite marks on results (so PandEH could not tell a candidate is a favorite) and no
/// tag highlights. Handed out by the settings page (`base`uconfig.php); opening it changes
/// nothing in the account. The cookie as it was when it already has one.
pub fn add_settings_key(cookie: &str, base: &str) -> Result<String> {
    if crate::parse_cookie(cookie).iter().any(|(k, _)| k == "sk") {
        return Ok(cookie.to_string());
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("Mozilla/5.0 (compatible; gallery-metadata-lookup)")
        .build()
        .into();
    let resp = agent
        .get(&format!("{base}uconfig.php"))
        .header("Cookie", cookie)
        .call()?;
    let sk = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|h| h.to_str().ok())
        .filter_map(|h| {
            h.split(';')
                .next()?
                .trim()
                .strip_prefix("sk=")
                .map(str::to_string)
        })
        .find(|v| !v.is_empty() && v != "deleted");
    match sk {
        Some(v) => Ok(format!("{cookie}; sk={v}")),
        None => anyhow::bail!("the site's settings page did not hand out a settings key (sk); paste sk from the browser into the sign-in"),
    }
}

/// Before a lookup: the stored E-Hentai and ExHentai sign-ins without a settings key get
/// one from the site (once per run of the program each, whatever the outcome).
pub fn ensure_settings_keys() {
    static TRIED: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
    for (site, base, name) in [
        (crate::ehentai::SITE, "https://e-hentai.org/", "E-Hentai"),
        (crate::ehentai::EX_SITE, "https://exhentai.org/", "ExHentai"),
    ] {
        let Some(cookie) = session(site) else {
            continue;
        };
        if crate::parse_cookie(&cookie).iter().any(|(k, _)| k == "sk") {
            continue;
        }
        {
            let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
            if tried.contains(&site) {
                continue;
            }
            tried.push(site);
        }
        match add_settings_key(&cookie, base).and_then(|full| set_session(site, &full)) {
            Ok(()) => pandeh_core::log::info("lookup", format!("{name}: your settings key is kept with the sign-in, so results show your favorites")),
            Err(e) => pandeh_core::log::warn("lookup", format!("{name}: {e:#}. Without it, candidates found outside your favorites search are not known as favorites")),
        }
    }
}

/// Where a link sends you, without going there: the status and `Location` of the first
/// answer (Koakuma's old links, see `schale::update_old_links`).
pub fn redirect(url: &str) -> Result<(u16, Option<String>)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("Mozilla/5.0 (compatible; gallery-metadata-lookup)")
        .build()
        .into();
    let resp = agent.head(url).call()?;
    let location = resp
        .headers()
        .get("location")
        .and_then(|h| h.to_str().ok())
        .map(str::to_string);
    Ok((resp.status().as_u16(), location))
}

pub fn add_exhentai_igneous(cookie: &str) -> Result<String> {
    if crate::parse_cookie(cookie)
        .iter()
        .any(|(k, _)| k == "igneous")
    {
        return Ok(cookie.to_string());
    }
    // The cookie comes with the first reply, which may be a redirect: do not follow it.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("Mozilla/5.0 (compatible; gallery-metadata-lookup)")
        .build()
        .into();
    let resp = agent
        .get("https://exhentai.org/")
        .header("Cookie", cookie)
        .call()?;
    let igneous = resp
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|h| h.to_str().ok())
        .filter_map(|h| {
            h.split(';')
                .next()?
                .trim()
                .strip_prefix("igneous=")
                .map(str::to_string)
        })
        .find(|v| !v.is_empty() && v != "deleted");
    match igneous.as_deref() {
        Some("mystery") => anyhow::bail!("ExHentai does not let this account in yet (it answered \"mystery\")"),
        Some(v) => Ok(format!("{cookie}; igneous={v}")),
        None => anyhow::bail!("ExHentai did not hand out its cookie; check the Member ID and Pass hash, or paste igneous from the browser"),
    }
}

#[cfg(test)]
mod live {
    /// Reads about 120 MB from GitHub, keeping and running nothing:
    /// `cargo test -p pandeh-lookup --release upscaler_downloads -- --ignored`
    #[test]
    #[ignore = "goes to GitHub"]
    fn upscaler_downloads_are_the_files_expected() {
        std::thread::scope(|s| {
            for u in pandeh_core::upscale::Upscaler::ALL {
                let Some(d) = u.download() else { continue };
                s.spawn(move || {
                    let bytes = super::Http::default().get_bytes(d.url).unwrap();
                    d.check(&bytes).unwrap();
                });
            }
        });
    }
}
