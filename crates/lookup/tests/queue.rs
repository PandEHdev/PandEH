//! The lookup queue against a simulated site: pacing, restart, ban, back-off,
//! daily cap, matching and review. No network is used.

use pandeh_core::rusqlite::{params, Connection};
use pandeh_core::{db, tags};
use pandeh_lookup::ehentai::{EHENTAI, EXHENTAI, EX_SITE, SITE};
use pandeh_lookup::{Clock, Provider, Response, Settings, Step, Transport};
use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicBool;

/// Time that only moves when someone sleeps.
struct FakeClock(Cell<i64>);

impl Clock for FakeClock {
    fn now_ms(&self) -> i64 {
        self.0.get()
    }
    fn sleep_ms(&self, ms: i64) {
        self.0.set(self.0.get() + ms.max(1));
    }
}

/// A pretend site holding galleries `1..=n`: gallery `i` is titled
/// "[Circle i (Artist i)] Story number i of the long title (Parody) [English]"
/// and has `10 + i % 7` pages.
struct FakeSite<'a> {
    clock: &'a FakeClock,
    /// Gallery numbers in the user's favorites, and every search URL asked for.
    favorites: RefCell<Vec<i64>>,
    /// (gallery, its newest version): the metadata reply names the newest.
    newer: RefCell<Vec<(i64, i64)>>,
    /// (gallery, its page count, its parent): versions on the site, for the metadata reply.
    versions_of: RefCell<Vec<(i64, i64, Option<i64>)>>,
    urls: RefCell<Vec<String>>,
    /// (time, kind) of every request received.
    log: RefCell<Vec<(i64, &'static str)>>,
    /// Request numbers (1-based) that get these canned replies instead.
    ban_at: Cell<Option<usize>>,
    /// What the ban answer says.
    ban_body: RefCell<String>,
    throttle: RefCell<Vec<usize>>,
    /// The Retry-After sent with a throttled reply.
    retry_after: Cell<Option<i64>>,
    /// From this request on, every reply is this body (status 200).
    replace_from: RefCell<Option<(usize, String)>>,
    /// Gallery numbers the first (circle + artist + title) search misses (the artist romanized differently).
    exact_misses: RefCell<Vec<i64>>,
    /// Words the site's titles never have (spelled another way here): a search with one finds nothing.
    refuse: RefCell<Vec<String>>,
    /// Gallery numbers only ExHentai lists.
    ex_only: RefCell<Vec<i64>>,
    /// Serve the Extended layout (page counts and tags on the results page), with a
    /// same-titled decoy of a different length listed first.
    extended: Cell<bool>,
    /// The cookie sent with the last search.
    last_cookie: RefCell<Option<String>>,
    /// The last search address.
    last_url: RefCell<String>,
    /// Also list a Chinese translation with the same title and length, first.
    chinese_twin: Cell<bool>,
    /// A colorized edition of each gallery listed first, with the same title and pages.
    colorized_twin: Cell<bool>,
    /// Cover file fingerprints the file search knows: (SHA-1, gallery).
    covers: RefCell<Vec<(String, i64)>>,
    /// Gallery page lists: (gallery, its pages as (image key, file name)), two per list page.
    lists: RefCell<Vec<(i64, Vec<(String, String)>)>>,
    /// Favorite notes: (gallery, note), for the favorites popup.
    notes: RefCell<Vec<(i64, String)>>,
}

const JP_GID: i64 = 7777;
const JP_WORD: &str = "物語";
const JP_TITLE: &str = "[サークル] 物語の本 第七巻 [日本語]";

/// One result as the Extended layout shows it (structure as served by the site in 2026).
fn extended_row(host: &str, gid: i64, title: &str, pages: i64) -> String {
    format!(
        r#"<tr><td class="gl1e"><div><a href="https://{host}/g/{gid}/abc{gid:x}/"><img alt="t" src="https://ehgt.org/w/{gid}.webp" /></a></div></td>
        <td class="gl2e"><div><div class="gl3e"><div class="cn ct2" onclick="x">Doujinshi</div><div id="posted_{gid}">2026-11-08 15:23</div>
        <div><a href="https://{host}/uploader/u">u</a></div><div>{pages} pages</div></div>
        <a href="https://{host}/g/{gid}/abc{gid:x}/"><div class="gl4e glname"><div class="glink">{title}</div><div><table>
        <tr><td class="tc">artist:</td><td><div class="gt" title="artist:artist {gid}">artist {gid}</div></td></tr>
        <tr><td class="tc">female:</td><td><div class="gtl" title="female:big hat">big hat</div></td></tr>
        </table></div></div></a></div></td></tr>"#
    )
}

fn url_encoded(s: &str) -> String {
    s.bytes().map(|b| format!("%{b:02X}")).collect()
}

fn remote_title(i: i64) -> String {
    format!("[Circle {i} (Artist {i})] Story number {i} of the long title (Parody) [English]")
}

fn remote_pages(i: i64) -> i64 {
    10 + i % 7
}

impl<'a> FakeSite<'a> {
    fn new(clock: &'a FakeClock) -> Self {
        FakeSite {
            clock,
            favorites: RefCell::new(Vec::new()),
            newer: RefCell::new(Vec::new()),
            versions_of: RefCell::new(Vec::new()),
            urls: RefCell::new(Vec::new()),
            log: RefCell::new(Vec::new()),
            ban_at: Cell::new(None),
            ban_body: RefCell::new(
                "Your IP address has been temporarily banned for excessive pageloads.".into(),
            ),
            throttle: RefCell::new(Vec::new()),
            retry_after: Cell::new(None),
            replace_from: RefCell::new(None),
            exact_misses: RefCell::new(Vec::new()),
            refuse: RefCell::new(Vec::new()),
            ex_only: RefCell::new(Vec::new()),
            extended: Cell::new(false),
            last_cookie: RefCell::new(None),
            last_url: RefCell::new(String::new()),
            chinese_twin: Cell::new(false),
            colorized_twin: Cell::new(false),
            covers: RefCell::new(Vec::new()),
            lists: RefCell::new(Vec::new()),
            notes: RefCell::new(Vec::new()),
        }
    }

    fn canned(&self, kind: &'static str) -> Option<Response> {
        self.log.borrow_mut().push((self.clock.now_ms(), kind));
        let n = self.log.borrow().len();
        if self.ban_at.get() == Some(n) {
            return Some(Response {
                retry_after: None,
                status: 200,
                body: self.ban_body.borrow().clone(),
            });
        }
        if self.throttle.borrow().contains(&n) {
            return Some(Response {
                retry_after: self.retry_after.get(),
                status: 503,
                body: String::new(),
            });
        }
        if let Some((_, body)) = self.replace_from.borrow().as_ref().filter(|r| n >= r.0) {
            return Some(Response {
                retry_after: None,
                status: 200,
                body: body.clone(),
            });
        }
        None
    }
}

impl Transport for FakeSite<'_> {
    fn get(&self, url: &str, cookie: Option<&str>) -> anyhow::Result<Response> {
        *self.last_cookie.borrow_mut() = cookie.map(str::to_string);
        *self.last_url.borrow_mut() = url.to_string();
        if let Some(r) = self.canned("search") {
            return Ok(r);
        }
        self.urls.borrow_mut().push(url.to_string());
        // A gallery page: its page list, two to a page (?p=1 for the second).
        // The favorites popup: the note, and how many notes the account has.
        // The favorites list (not a search of it): the notes, the first on page 1, the rest
        // on page 2 (reached by its next link), with an empty hidden note on each as the site has.
        if url.contains("/favorites.php") && !url.contains("f_search") {
            let notes = self.notes.borrow();
            let second = url.contains("next=");
            let on_page: Vec<&(i64, String)> = if second {
                notes.iter().skip(1).collect()
            } else {
                notes.iter().take(1).collect()
            };
            let mut body =
                String::from("<form action=\"https://e-hentai.org/favorites.php\"></form>");
            for (gid, note) in on_page {
                body.push_str(&format!("<a href=\"https://e-hentai.org/g/{gid}/abc/\"><div class=\"glink\">x</div><div class=\"glfnote\" style=\"display:\" id=\"favnote_{gid}\">Note: {note}</div></a>"));
            }
            body.push_str(
                "<div class=\"glfnote\" style=\"display:none\" id=\"favnote_999\"></div>",
            );
            if !second {
                body.push_str("<a id=\"unext\" href=\"https://e-hentai.org/favorites.php?favcat=all&amp;next=2-1\">Next &gt;</a>");
            }
            return Ok(Response {
                retry_after: None,
                status: 200,
                body,
            });
        }
        if url.contains("/gallerypopups.php?") && url.contains("act=addfav") {
            let gid: i64 = url
                .split("gid=")
                .nth(1)
                .and_then(|r| r.split('&').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let notes = self.notes.borrow();
            let note = notes
                .iter()
                .find(|n| n.0 == gid)
                .map(|n| n.1.clone())
                .unwrap_or_default();
            return Ok(Response { retry_after: None, status: 200, body: format!(
                "<form id=\"galpop\"><input type=\"radio\" name=\"favcat\" value=\"0\" id=\"fav0\" checked=\"checked\"><div onclick=\"document.getElementById('fav0').click()\">Favorites 0</div>\
                 <input type=\"radio\" name=\"favcat\" value=\"favdel\" id=\"favdel\"><textarea name=\"favnote\" cols=\"50\">{note}</textarea>\
                 <div>{} / 10000 favorite note slots used.</div></form>",
                notes.len()
            ) });
        }
        if let Some(rest) = url
            .split("/g/")
            .nth(1)
            .filter(|_| !url.contains("f_search") && !url.contains("f_shash"))
        {
            let gid: i64 = rest.split('/').next().unwrap_or("").parse().unwrap_or(0);
            let p: usize = url
                .split("?p=")
                .nth(1)
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            let lists = self.lists.borrow();
            let Some((_, pages)) = lists.iter().find(|l| l.0 == gid) else {
                return Ok(Response {
                    retry_after: None,
                    status: 404,
                    body: String::new(),
                });
            };
            let mut html = format!(
                "<p class=\"gpc\">Showing {} - {} of {} images</p><div id=\"gdt\">",
                p * 2 + 1,
                (p * 2 + 2).min(pages.len()),
                pages.len()
            );
            for (i, (code, name)) in pages.iter().enumerate().skip(p * 2).take(2) {
                let n = i + 1;
                html.push_str(&format!("<a href=\"https://e-hentai.org/s/{code}/{gid}-{n}\"><div><div title=\"Page {n}: {name}\" style=\"x\"></div><div>Page {n}</div></div></a>"));
            }
            // Every page of the list carries the comments; the uploader's comes first.
            html.push_str("</div><div id=\"cdiv\" class=\"gm\"><div class=\"c1\"><div class=\"c2\"><div class=\"c4 nosel\">Uploader Comment</div></div><div class=\"c6\" id=\"comment_0\">Translated by someone<br />Enjoy</div></div></div>");
            return Ok(Response {
                retry_after: None,
                status: 200,
                body: html,
            });
        }
        // The file search: galleries whose cover is that file, in the Extended layout.
        if let Some(sha) = url
            .split("f_shash=")
            .nth(1)
            .map(|r| r.split('&').next().unwrap_or(""))
        {
            let hits: Vec<String> = self
                .covers
                .borrow()
                .iter()
                .filter(|c| c.0 == sha)
                .map(|c| extended_row("e-hentai.org", c.1, &remote_title(c.1), remote_pages(c.1)))
                .collect();
            let body = if hits.is_empty() {
                "<html><input name=\"f_search\"></form><p>No hits found</p></html>".to_string()
            } else {
                format!("<html><table>{}</table></html>", hits.concat())
            };
            return Ok(Response {
                retry_after: None,
                status: 200,
                body,
            });
        }
        // The favorites page: only what is in the favorites, found by its title words.
        if url.contains("/favorites.php?") {
            let q = url
                .split("f_search=")
                .nth(1)
                .unwrap_or("")
                .replace('+', " ");
            let number: Option<i64> = q
                .split(' ')
                .skip_while(|w| *w != "number")
                .nth(1)
                .and_then(|w| w.trim_matches(|c: char| !c.is_ascii_digit()).parse().ok());
            return Ok(Response { retry_after: None, status: 200, body: match number.filter(|i| self.favorites.borrow().contains(i)) {
                Some(i) => format!("<html><input name=\"f_search\"></form><a href=\"https://e-hentai.org/g/{i}/abc{i:x}/\"><div class=\"glink\">{}</div></a></html>", remote_title(i)),
                None => "<html><input name=\"f_search\"></form><p>No hits found</p></html>".to_string(),
            } });
        }
        // The query is the normalized local title: "story number 17 of the long ti…".
        // The first search carries the circle and artist ("circle 17 artist 17 story …"); the looser one only title words.
        let exact = url.contains("circle");
        let ex = url.starts_with("https://exhentai.org/");
        let host = if ex { "exhentai.org" } else { "e-hentai.org" };
        let q = url
            .split("f_search=")
            .nth(1)
            .unwrap_or("")
            .replace('+', " ")
            .replace("%22", "");
        let refused = q
            .split(' ')
            .any(|w| self.refuse.borrow().iter().any(|r| r == w));
        let number: Option<i64> = q
            .split(' ')
            .skip_while(|w| *w != "number")
            .nth(1)
            .and_then(|w| w.trim_matches(|c: char| !c.is_ascii_digit()).parse().ok())
            .filter(|_| !refused);
        let mut html = String::from("<html><table>");
        let mut hits = 0;
        // A Japanese title: the search page shows the romanized one.
        if q.contains(&url_encoded(JP_WORD)) {
            html.push_str(&format!("<a href=\"https://e-hentai.org/g/{JP_GID}/abc/\"><div class=\"glink\">[Saakuru] Monogatari no Hon Dai Nanakan [Japanese]</div></a>"));
            hits += 1;
        }
        if let Some(i) = number.filter(|i| {
            !(exact && self.exact_misses.borrow().contains(i))
                && (ex || !self.ex_only.borrow().contains(i))
        }) {
            if self.extended.get() {
                if self.colorized_twin.get() {
                    html.push_str(&extended_row(
                        host,
                        i + 500_000,
                        &format!("{} [Colorized]", remote_title(i)),
                        remote_pages(i),
                    ));
                    hits += 1;
                }
                if self.chinese_twin.get() {
                    let zh = remote_title(i).replace("[English]", "[Chinese]");
                    html.push_str(
                        &extended_row(host, i + 300_000, &zh, remote_pages(i)).replace(
                            "artist:artist",
                            "language:chinese\"></div><div class=\"gt\" title=\"artist:artist",
                        ),
                    );
                    hits += 1;
                }
                for (gid, pages) in [(i + 200_000, remote_pages(i) + 3), (i, remote_pages(i))] {
                    html.push_str(&extended_row(host, gid, &remote_title(i), pages));
                    hits += 1;
                }
            } else {
                // The right gallery plus a decoy with a similar title.
                for (gid, title) in [
                    (i, remote_title(i)),
                    (
                        i + 100_000,
                        format!("[Other] Story number {i} of another title [Chinese]"),
                    ),
                ] {
                    html.push_str(&format!("<a href=\"https://{host}/g/{gid}/abc{gid:x}/\"><div class=\"glink\">{title}</div></a>"));
                    hits += 1;
                }
            }
        }
        // The maker search: "artist i" alone lists that artist's galleries, the right one
        // and another of theirs with a different title and length.
        let maker = q
            .strip_prefix("artist ")
            .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|n| n.parse::<i64>().ok());
        if let Some(i) = maker.filter(|_| number.is_none() && self.extended.get()) {
            html.push_str(&extended_row(
                host,
                i + 400_000,
                &format!("[Circle {i} (Artist {i})] Something else entirely [English]"),
                remote_pages(i) + 5,
            ));
            html.push_str(&extended_row(host, i, &remote_title(i), remote_pages(i)));
            hits += 2;
        }
        if hits == 0 {
            html.push_str("<p>No hits found</p>");
        }
        Ok(Response {
            retry_after: None,
            status: 200,
            body: html,
        })
    }

    fn post_json(&self, _url: &str, body: &str, _cookie: Option<&str>) -> anyhow::Result<Response> {
        if let Some(r) = self.canned("api") {
            return Ok(r);
        }
        let req: serde_json::Value = serde_json::from_str(body)?;
        let list = req["gidlist"].as_array().unwrap();
        assert!(list.len() <= 25, "at most 25 galleries per API request");
        let entries: Vec<serde_json::Value> = list
            .iter()
            .map(|e| {
                let gid = e[0].as_i64().unwrap();
                let jpn = if gid == JP_GID { JP_TITLE } else { "" };
                let newest = self.newer.borrow().iter().find(|n| n.0 == gid).map(|n| n.1);
                let mut v =                 serde_json::json!({"gid": gid, "token": e[1], "title": remote_title(gid), "title_jpn": jpn, "category": "Doujinshi",
                    "thumb": "https://ehgt.org/t.jpg", "filecount": remote_pages(gid).to_string(), "rating": "4.53", "filesize": 52428800,
                    "tags": [format!("artist:artist {gid}"), "language:english", "female:big hat"]});
                if let Some(n) = newest {
                    v["first_gid"] = serde_json::json!(gid.to_string());
                    v["current_gid"] = serde_json::json!(n.to_string());
                    v["current_key"] = serde_json::json!("fff111");
                }
                if let Some(&(_, pages, parent)) = self.versions_of.borrow().iter().find(|x| x.0 == gid) {
                    v["filecount"] = serde_json::json!(pages.to_string());
                    if let Some(p) = parent {
                        v["parent_gid"] = serde_json::json!(p.to_string());
                        v["parent_key"] = serde_json::json!(format!("{p:x}"));
                    }
                }
                v
            })
            .collect();
        Ok(Response {
            retry_after: None,
            status: 200,
            body: serde_json::json!({"gmetadata": entries}).to_string(),
        })
    }
}

/// A library of `n` galleries whose folder names are altered and cut off like real ones.
fn library(conn: &Connection, n: i64) -> Vec<i64> {
    let root = db::add_root(conn, "library", "x", db::RootRole::Library).unwrap();
    (1..=n)
        .map(|i| {
            let full = remote_title(i).replace('(', "（").replace("（Parody", "(Parody").replace("（Artist", "(Artist");
            // Every third name is truncated mid-title, as downloads sometimes leave them.
            let folder = if i % 3 == 0 { full.chars().take(44).collect::<String>() } else { full };
            conn.execute(
                "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
                 VALUES (?1, ?2, ?2, ?2, ?3, ?4, 0, 0, ?5)",
                params![root, folder, format!("fp{i}"), remote_pages(i), i],
            )
            .unwrap();
            conn.last_insert_rowid()
        })
        .collect()
}

#[test]
fn a_thousand_galleries_run_unattended_and_survive_a_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("index.db");
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let settings = Settings {
        daily_cap: 10_000,
        ..Default::default()
    };
    let never = AtomicBool::new(false);

    let conn = db::open(&db_path).unwrap();
    let ids = library(&conn, 1000);
    assert_eq!(
        pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap(),
        1000
    );
    assert_eq!(
        pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap(),
        0
    );
    let eta = pandeh_lookup::eta_ms(
        &pandeh_lookup::status(&conn, &EHENTAI).unwrap(),
        &settings,
        25,
    );
    // 1000 searches every 20 s and 40 metadata requests, with a 3-minute rest every 40 requests.
    assert!(
        eta > 400 * 60_000 && eta < 425 * 60_000,
        "about 6 hours 50 at the default pace, got {} min",
        eta / 60_000
    );

    // Run part of the way, then "quit": the connection is dropped mid-queue.
    for _ in 0..700 {
        match pandeh_lookup::step(&conn, &EHENTAI, &site, &clock, &settings, None).unwrap() {
            Step::Wait(ms) => clock.sleep_ms(ms),
            Step::Searched | Step::Fetched(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    let before = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert!(before.done > 100 && before.pending > 100, "{before:?}");
    drop(conn);

    // Relaunch and let it finish on its own.
    let conn = db::open(&db_path).unwrap();
    assert_eq!(
        pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &settings, None, &never).unwrap(),
        Step::Idle
    );
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!(
        (s.pending, s.identified, s.review, s.done, s.none, s.failed),
        (0, 0, 0, 1000, 0, 0),
        "{s:?}"
    );

    // Every gallery was searched exactly once, and metadata came in batches of 25.
    let log = site.log.borrow();
    let searches = log.iter().filter(|r| r.1 == "search").count();
    let api = log.iter().filter(|r| r.1 == "api").count();
    assert_eq!((searches, api), (1000, 40));
    // Pacing: never two requests closer than the API floor, and searches at least 5 s apart.
    for pair in log.windows(2) {
        assert!(
            pair[1].0 - pair[0].0 >= 2500,
            "requests {} ms apart",
            pair[1].0 - pair[0].0
        );
    }
    let search_times: Vec<i64> = log
        .iter()
        .filter(|r| r.1 == "search")
        .map(|r| r.0)
        .collect();
    assert!(search_times.windows(2).all(|w| w[1] - w[0] >= 5000));

    // The metadata landed: tags, the site's title, and the source URL (so it is never looked up twice).
    let (title, url): (String, String) = conn
        .query_row(
            "SELECT display_title, source_url FROM galleries WHERE id=?1",
            [ids[2]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (title.as_str(), url.as_str()),
        (
            "Story number 3 of the long title",
            "https://e-hentai.org/g/3/abc3/"
        )
    );
    let labels: Vec<String> = tags::for_gallery(&conn, ids[2])
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect();
    assert!(
        labels.contains(&"artist:artist 3".to_string())
            && labels.contains(&"female:big hat".to_string())
            && labels.contains(&"category:doujinshi".to_string())
    );
    assert_eq!(
        pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap(),
        0
    );
}

#[test]
fn a_ban_notice_stops_the_queue_until_the_user_resumes() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.ban_at.set(Some(8));
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 50);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    let settings = Settings::default();

    let end = pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &settings, None, &never).unwrap();
    // The notice in a few words (the whole of it is in the log).
    assert!(
        matches!(&end, Step::Halted(msg) if msg.starts_with("The site banned this IP address for too many page loads. (Stopped at")),
        "{end:?}"
    );
    // It says when it stopped, as the notice is read later.
    let at = &pandeh_core::log::stamp(clock.now_ms())[..16];
    // And how far it got: the 8 requests of this run, the refused one with them.
    assert!(
        matches!(&end, Step::Halted(msg) if msg.contains(&format!("(Stopped at {at} after 8 requests in ")) && msg.ends_with(" s apart.)")),
        "{end:?}"
    );
    assert_eq!(site.log.borrow().len(), 8);
    // Halted means halted: no request goes out, however long we wait or however often we ask.
    clock.sleep_ms(86_400_000);
    for _ in 0..20 {
        assert!(matches!(
            pandeh_lookup::step(&conn, &EHENTAI, &site, &clock, &settings, None).unwrap(),
            Step::Halted(_)
        ));
    }
    assert_eq!(site.log.borrow().len(), 8);
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert!(s.halted.is_some() && s.pending == 43, "{s:?}");

    // Only an explicit resume lets it continue; the interrupted gallery is retried, none are lost.
    site.ban_at.set(None);
    pandeh_lookup::resume(&conn, &EHENTAI).unwrap();
    // A resume starts a new count.
    assert_eq!(
        pandeh_core::db::get_setting(&conn, &format!("lookup_run:{}", EHENTAI.pace_key())),
        None
    );
    assert_eq!(
        pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &settings, None, &never).unwrap(),
        Step::Idle
    );
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().done, 50);
}

#[test]
fn a_busy_site_is_waited_for_as_long_as_it_asks() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    *site.throttle.borrow_mut() = vec![2, 3];
    site.retry_after.set(Some(5));
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 10);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let settings = Settings {
        search_interval_ms: 1,
        api_interval_ms: 1,
        daily_cap: 100,
        cap_on: false,
        accept_threshold: 0.85,
    };
    // Steps until `n` back-offs, or the queue ends.
    let backoffs = |n: usize| {
        let mut waits = Vec::new();
        for _ in 0..100 {
            match pandeh_lookup::step(&conn, &EHENTAI, &site, &clock, &settings, None).unwrap() {
                Step::BackedOff(ms) => {
                    waits.push(ms);
                    if waits.len() == n {
                        break;
                    }
                }
                Step::Wait(ms) => clock.sleep_ms(ms),
                Step::Searched | Step::Fetched(_) => {}
                _ => break,
            }
        }
        waits
    };
    // 5 s asked, plus a second for clocks that differ; each time, not doubled.
    assert_eq!(backoffs(2), [6_000, 6_000]);
    // A wait longer than the longest back-off is cut to it: asked then, the site says again.
    site.retry_after.set(Some(86_400));
    let next = site.log.borrow().len() + 1;
    *site.throttle.borrow_mut() = vec![next];
    assert_eq!(backoffs(1), [3_600_000]);
}

#[test]
fn throttling_backs_off_exponentially_and_the_daily_cap_holds() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    *site.throttle.borrow_mut() = vec![2, 3, 4];
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 30);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    // The user asks for an absurd pace; the floors apply.
    let settings = Settings {
        search_interval_ms: 1,
        api_interval_ms: 1,
        daily_cap: 12,
        cap_on: true,
        accept_threshold: 0.85,
    };

    let mut waits = Vec::new();
    let mut end = Step::Idle;
    for _ in 0..200 {
        match pandeh_lookup::step(&conn, &EHENTAI, &site, &clock, &settings, None).unwrap() {
            Step::BackedOff(ms) => waits.push(ms),
            Step::Wait(ms) => clock.sleep_ms(ms),
            Step::Searched | Step::Fetched(_) => {}
            other => {
                end = other;
                break;
            }
        }
    }
    assert_eq!(waits, [30_000, 60_000, 120_000]);
    assert_eq!(end, Step::CapReached);
    assert_eq!(site.log.borrow().len(), 12);
    let times: Vec<i64> = site.log.borrow().iter().map(|r| r.0).collect();
    assert!(times.windows(2).all(|w| w[1] - w[0]
        >= pandeh_lookup::MIN_SEARCH_INTERVAL_MS.min(pandeh_lookup::MIN_API_INTERVAL_MS)));

    // A new day brings a new allowance, and the rest goes through.
    clock.sleep_ms(86_400_000);
    let never = AtomicBool::new(false);
    let rest = Settings {
        daily_cap: 1000,
        ..settings
    };
    assert_eq!(
        pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &rest, None, &never).unwrap(),
        Step::Idle
    );
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().done, 30);
}

#[test]
fn with_the_daily_limit_off_a_day_runs_past_it() {
    // E-Hentai's starting pace: 20 s between searches, no daily limit.
    let d = pandeh_lookup::Settings::default();
    assert_eq!((d.search_interval_ms, d.cap_on), (20_000, false));
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 30);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    // A limit of 12 that is off: all 30 go through the same day.
    let settings = Settings {
        search_interval_ms: 1,
        api_interval_ms: 1,
        daily_cap: 12,
        cap_on: false,
        accept_threshold: 0.85,
    };
    assert_eq!(
        pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &settings, None, &never).unwrap(),
        Step::Idle
    );
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().done, 30);
    assert!(site.log.borrow().len() > 12);
}

#[test]
fn doubtful_matches_wait_for_review() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    // Gallery 1 has the wrong page count locally (an incomplete download): not auto-accepted.
    conn.execute("UPDATE galleries SET page_count=5 WHERE id=?1", [ids[0]])
        .unwrap();
    // Gallery 2's name matches nothing on the site.
    conn.execute(
        "UPDATE galleries SET folder_name='Completely unrelated name' WHERE id=?1",
        [ids[1]],
    )
    .unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!((s.done, s.review, s.none), (1, 1, 1), "{s:?}");

    let reviews = pandeh_lookup::reviews(&conn).unwrap();
    assert_eq!(reviews.len(), 1);
    let r = &reviews[0];
    // The [Chinese] decoy is ruled out by the folder name's [English]; only the real one is offered.
    assert_eq!(
        (r.gallery_id, r.local_pages, r.candidates.len()),
        (ids[0], 5, 1)
    );
    assert_eq!(r.metadata.as_ref().unwrap().pages, 11);
    // More pages on the site (a newer version, or an incomplete download): high, but below automatic acceptance.
    assert!(
        r.confidence < Settings::default().accept_threshold && r.confidence > 0.6,
        "{}",
        r.confidence
    );
    assert!(
        tags::for_gallery(&conn, ids[0]).unwrap().is_empty(),
        "nothing is applied before the user decides"
    );

    // More pages than this copy: picked, its versions are read first (one metadata request;
    // this one has none older), then it is linked.
    pandeh_lookup::accept(&conn, r, 0, clock.now_ms()).unwrap();
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(tags::for_gallery(&conn, ids[0])
        .unwrap()
        .iter()
        .any(|t| t.label() == "artist:artist 1"));
    // Its versions read: the site's is the only one, so this copy is incomplete (its page
    // count differs), not an older version with a newer one on the site.
    assert!(
        pandeh_core::internal::has(&conn, ids[0], pandeh_core::internal::PAGE_MISMATCH).unwrap()
    );
    assert!(
        !pandeh_core::internal::has(&conn, ids[0], pandeh_core::internal::NEWER_VERSION).unwrap()
    );
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().done, 2);

    assert!(
        pandeh_lookup::title_score(
            "[A] Some long title here",
            "[A (B)] Some long title here and more (X) [English]"
        ) > 0.9
    );
    assert!(pandeh_lookup::title_score("[A] Short", "[B] Totally different words") < 0.4);
    assert_eq!(
        pandeh_lookup::normalize_title(
            "[Circle (Artist)] Tom & Jerry: The Movie! (Parody) [English]"
        ),
        "tom jerry the movie"
    );
}

#[test]
fn the_too_fast_warning_stops_the_queue_like_a_ban() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    *site.replace_from.borrow_mut() = Some((
        4,
        "You are opening pages too fast, thus placing a heavy load on the server.".into(),
    ));
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 20);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    let end = pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(
        matches!(&end, Step::Halted(msg) if msg.contains("opening pages too fast")),
        "{end:?}"
    );
    assert_eq!(
        site.log.borrow().len(),
        4,
        "not one request after the warning"
    );
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!((s.none, s.failed), (0, 0), "{s:?}");
}

#[test]
fn blank_pages_are_never_read_as_not_found() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    // What ExHentai sends without a valid sign-in.
    *site.replace_from.borrow_mut() = Some((3, String::new()));
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 20);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let settings = Settings::default();
    let mut waits = Vec::new();
    let end = loop {
        match pandeh_lookup::step(&conn, &EHENTAI, &site, &clock, &settings, None).unwrap() {
            Step::BackedOff(ms) => waits.push(ms),
            Step::Wait(ms) => clock.sleep_ms(ms),
            Step::Searched | Step::Fetched(_) => {}
            other => break other,
        }
    };
    // Two back-offs, then a stop on the third blank page in a row.
    assert_eq!(waits, [30_000, 60_000]);
    assert!(
        matches!(&end, Step::Halted(msg) if msg.contains("blank page")),
        "{end:?}"
    );
    assert_eq!(site.log.borrow().len(), 5);
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!(
        (s.pending, s.identified, s.none, s.failed),
        (18, 2, 0, 0),
        "{s:?}"
    );

    // Once the site answers properly again, everything goes through.
    *site.replace_from.borrow_mut() = None;
    pandeh_lookup::resume(&conn, &EHENTAI).unwrap();
    let never = AtomicBool::new(false);
    assert_eq!(
        pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &settings, None, &never).unwrap(),
        Step::Idle
    );
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().done, 20);
}

#[test]
fn search_words_survive_cut_off_names() {
    // A name cut mid-word: the half word is left out. The circle and artist come first, unquoted, so they can match tags.
    assert_eq!(
        pandeh_lookup::search_words("[Circle] The Long Story of the Begi", true),
        ["circle", "the", "long", "story", "of", "the"]
    );
    assert_eq!(
        pandeh_lookup::search_words(
            "(C99) [Blue Circle (Akane, Sora)] Little Garden [English]",
            true
        ),
        ["blue", "circle", "akane", "sora", "little", "garden"]
    );
    // The looser second search: title words only.
    assert_eq!(
        pandeh_lookup::search_words("[Blue Circle (Akane)] The Long Story of the Begi", false),
        ["the", "long", "story", "of", "the"]
    );
    // Short titles are kept whole.
    assert_eq!(
        pandeh_lookup::search_words("[Circle] Short Title", true),
        ["circle", "short", "title"]
    );
    // Long ones stop at a word boundary within 80 characters; the loose search uses the first six words.
    let long = format!("[A] {}", "abcdefghi ".repeat(20));
    let first = pandeh_lookup::search_words(&long, true);
    assert!(
        first.join(" ").len() <= 80
            && first[0] == "a"
            && first[1..].iter().all(|w| w == "abcdefghi"),
        "{first:?}"
    );
    assert_eq!(pandeh_lookup::search_words(&long, false).len(), 6);
}

#[test]
fn an_exact_miss_gets_one_looser_search_and_japanese_titles_are_compared_with_the_original() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.exact_misses.borrow_mut().push(2);
    let conn = db::open_in_memory().unwrap();
    let mut ids = library(&conn, 3);
    // Gallery 3's name matches nothing even loosely.
    conn.execute(
        "UPDATE galleries SET folder_name='Completely unrelated name here' WHERE id=?1",
        [ids[2]],
    )
    .unwrap();
    // A Japanese folder name, as the site's original-language title has it.
    let root: i64 = conn
        .query_row("SELECT root_id FROM galleries LIMIT 1", [], |r| r.get(0))
        .unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         VALUES (?1, 'jp', '[サークル] 物語の本 第七巻', 'jp', 'fpjp', 10, 0, 0, 0)",
        [root],
    )
    .unwrap();
    ids.push(conn.last_insert_rowid());
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    assert_eq!(
        pandeh_lookup::run(
            &conn,
            &EHENTAI,
            &site,
            &clock,
            &Settings::default(),
            None,
            &never
        )
        .unwrap(),
        Step::Idle
    );
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!((s.done, s.review, s.none, s.failed), (3, 0, 1, 0), "{s:?}");

    // Gallery 2 was found by the second, looser search; gallery 3 had both searches; the rest one each.
    let searches = site.log.borrow().iter().filter(|r| r.1 == "search").count();
    assert_eq!(searches, 6);
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[1]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url.as_deref(), Some("https://e-hentai.org/g/2/abc2/"));
    // The site's average rating came with the metadata, dated.
    let (avg, at): (f64, i64) = conn
        .query_row(
            "SELECT site_rating, site_rating_at FROM galleries WHERE id=?1",
            [ids[1]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(avg, 4.53);
    assert!(at > 0);
    // And its size there (50 MiB here), as a number of bytes.
    let size: i64 = conn
        .query_row(
            "SELECT site_size FROM galleries WHERE id=?1",
            [ids[1]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(size, 52_428_800);

    // The Japanese gallery matched on the original-language title, and keeps it as its title.
    let (title, url): (String, Option<String>) = conn
        .query_row(
            "SELECT display_title, source_url FROM galleries WHERE id=?1",
            [ids[3]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (title.as_str(), url.as_deref()),
        ("物語の本 第七巻", Some("https://e-hentai.org/g/7777/abc/"))
    );
}

#[test]
fn favorite_notes_are_read_from_the_favorites_list_into_empty_comments() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    for (i, id) in ids.iter().enumerate() {
        let n = i + 1;
        db::add_source(
            &conn,
            *id,
            &format!("https://e-hentai.org/g/{n}/abc{n:x}/"),
            SITE,
        )
        .unwrap();
    }
    // Notes on gallery 3, on gallery 4 (which has a comment of yours), and on gallery 77,
    // not downloaded yet; page 1 of the list has the first, page 2 the others.
    site.notes.borrow_mut().extend([
        (3, "Reread the ending".to_string()),
        (4, "Theirs &amp; more".to_string()),
        (77, "Get this one".to_string()),
    ]);
    pandeh_core::query::set_comment(&conn, ids[3], "mine").unwrap();
    let never = AtomicBool::new(false);
    let lists = || {
        site.urls
            .borrow()
            .iter()
            .filter(|u| u.contains("/favorites.php") && !u.contains("f_search"))
            .count()
    };
    let comment = |id: i64| -> String {
        conn.query_row(
            "SELECT user_comment FROM galleries WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    };

    // Off (the default), or on but signed out: nothing is read.
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    db::set_setting(&conn, pandeh_lookup::NOTES_SETTING, "1").unwrap();
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert_eq!(lists(), 0);

    // On and signed in: the list, page by page to its end; empty comments filled, yours kept,
    // the one not here waiting for it.
    let cookie = Some("ipb_member_id=1; ipb_pass_hash=x");
    assert_eq!(
        pandeh_lookup::notes_left(&conn, &EHENTAI, clock.now_ms()).unwrap(),
        1
    );
    assert_eq!(
        pandeh_lookup::run(
            &conn,
            &EHENTAI,
            &site,
            &clock,
            &Settings::default(),
            cookie,
            &never
        )
        .unwrap(),
        Step::Idle
    );
    assert_eq!(lists(), 2, "{:?}", site.urls.borrow());
    assert_eq!(comment(ids[2]), "Reread the ending");
    assert_eq!(comment(ids[3]), "mine");
    assert_eq!(comment(ids[0]), "");
    let waiting: String = conn
        .query_row("SELECT note FROM waiting_notes WHERE gid=77", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(waiting, "Get this one");
    assert_eq!(
        pandeh_lookup::notes_left(&conn, &EHENTAI, clock.now_ms()).unwrap(),
        0
    );
    // A week later it reads the list again.
    clock.0.set(clock.0.get() + 7 * 86_400_000);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        cookie,
        &never,
    )
    .unwrap();
    assert_eq!(lists(), 4);
}

#[test]
fn the_maker_search_finds_a_renamed_gallery_for_review_and_is_counted_apart() {
    for on in [false, true] {
        let clock = FakeClock(Cell::new(1_700_000_000_000));
        let site = FakeSite::new(&clock);
        site.extended.set(true);
        let conn = db::open_in_memory().unwrap();
        let ids = library(&conn, 3);
        // Gallery 2 renamed here past recognition, its artist kept; gallery 3 with no maker at all.
        conn.execute("UPDATE galleries SET folder_name='[Circle 2 (Artist 2)] My own name for it [English]' WHERE id=?1", [ids[1]]).unwrap();
        conn.execute(
            "UPDATE galleries SET folder_name='Completely unrelated name here' WHERE id=?1",
            [ids[2]],
        )
        .unwrap();
        assert_eq!(
            pandeh_lookup::maker_name("[Circle 2 (Artist 2)] My own name").as_deref(),
            Some("Artist 2")
        );
        assert_eq!(
            pandeh_lookup::maker_name("[Circle Only] Title").as_deref(),
            Some("Circle Only")
        );
        pandeh_lookup::set_maker_search(&conn, on).unwrap();
        pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
        let never = AtomicBool::new(false);
        pandeh_lookup::run(
            &conn,
            &EHENTAI,
            &site,
            &clock,
            &Settings::default(),
            None,
            &never,
        )
        .unwrap();
        let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
        let searches = site.log.borrow().iter().filter(|r| r.1 == "search").count();
        let stats = pandeh_core::lookup_stats::stats(&conn, &Default::default()).unwrap();
        if !on {
            // Off: the title searches only (gallery 1 one, gallery 3 two, gallery 2 three: its
            // longest words differ from its looser search's).
            assert_eq!((s.done, s.review, s.none), (1, 0, 2), "{s:?}");
            assert_eq!(searches, 6);
            assert_eq!(stats.maker.tried, 0);
            continue;
        }
        // On: gallery 2 is found among its artist's galleries by its page count and sent to
        // review, the right one on top; gallery 3 has no maker to search for.
        assert_eq!((s.done, s.review, s.none), (1, 1, 1), "{s:?}");
        assert_eq!(searches, 7);
        assert!(
            site.urls
                .borrow()
                .iter()
                .any(|u| u.contains("f_search=%22artist%202%22")
                    || u.contains("f_search=%22artist+2%22")),
            "{:?}",
            site.urls.borrow()
        );
        let review = pandeh_lookup::reviews(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.gallery_id == ids[1])
            .unwrap();
        assert_eq!(review.candidates[0].id, "2");
        // The review pane says how it was found.
        assert!(review.by_maker);
        // Marked for deletion: out of the review list and its count; back once taken off.
        pandeh_core::trash::queue(&conn, ids[1]).unwrap();
        assert!(pandeh_lookup::reviews(&conn)
            .unwrap()
            .iter()
            .all(|r| r.gallery_id != ids[1]));
        assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().review, 0);
        pandeh_core::trash::unqueue(&conn, ids[1]).unwrap();
        assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().review, 1);
        assert!(pandeh_lookup::reviews(&conn)
            .unwrap()
            .iter()
            .filter(|r| r.gallery_id != ids[1])
            .all(|r| !r.by_maker));
        assert_eq!(
            (
                stats.maker.tried,
                stats.maker.auto,
                stats.maker.review,
                stats.maker.none
            ),
            (1, 0, 1, 0)
        );
        // The verdict on its review is counted with it.
        pandeh_lookup::accept(&conn, &review, 0, clock.now_ms()).unwrap();
        let stats = pandeh_core::lookup_stats::stats(&conn, &Default::default()).unwrap();
        assert_eq!((stats.maker.top_right, stats.maker.wrong), (1, 0));
    }
}

#[test]
fn galleries_not_found_on_one_site_are_tried_on_the_next_with_one_shared_pace() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    // Galleries 2 and 3 were removed from E-Hentai but are still on ExHentai.
    *site.ex_only.borrow_mut() = vec![2, 3];
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    conn.execute(
        "UPDATE galleries SET folder_name='Completely unrelated name here' WHERE id=?1",
        [ids[3]],
    )
    .unwrap();
    assert_eq!(
        pandeh_lookup::enqueue(&conn, &[SITE, EX_SITE], &ids, clock.now_ms()).unwrap(),
        4
    );
    let never = AtomicBool::new(false);
    let sites: Vec<&dyn pandeh_lookup::Provider> = vec![&EHENTAI, &EXHENTAI];
    let cookie =
        |s: &str| (s == EX_SITE).then(|| "ipb_member_id=1; ipb_pass_hash=x; igneous=y".to_string());
    let ends = pandeh_lookup::run_sites(
        &conn,
        &sites,
        &site,
        &clock,
        &|_| Settings::default(),
        &cookie,
        &never,
    )
    .unwrap();
    assert_eq!(ends, [(SITE, Step::Idle), (EX_SITE, Step::Idle)]);

    let eh = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    let ex = pandeh_lookup::status(&conn, &EXHENTAI).unwrap();
    assert_eq!((eh.done, eh.none), (1, 3), "{eh:?}");
    assert_eq!((ex.done, ex.none), (2, 1), "{ex:?}");
    // Both sites count against one allowance, and no two requests were closer than the pace allows.
    assert_eq!(eh.used_today, ex.used_today);
    let times: Vec<i64> = site.log.borrow().iter().map(|r| r.0).collect();
    assert!(times.windows(2).all(|w| w[1] - w[0] >= 2500));

    let url: String = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[1]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url, "https://exhentai.org/g/2/abc2/");
    assert_eq!(
        db::sources(&conn, ids[1]).unwrap(),
        [(url, EX_SITE.to_string())]
    );
    // Nothing found anywhere: no link, and not queued again on its own.
    let none: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[3]],
            |r| r.get(0),
        )
        .unwrap();
    assert!(none.is_none());
    assert_eq!(
        pandeh_lookup::enqueue(&conn, &[SITE, EX_SITE], &ids, clock.now_ms()).unwrap(),
        0
    );
}

#[test]
fn uploader_comments_are_read_last_only_when_chosen_and_within_half_the_cap() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    for (i, g) in ids.iter().enumerate() {
        let gid = i as i64 + 1;
        db::add_source(
            &conn,
            *g,
            &format!("https://e-hentai.org/g/{gid}/abc{gid}/"),
            SITE,
        )
        .unwrap();
        site.lists
            .borrow_mut()
            .push((gid, vec![("0123456789".to_string(), "01.jpg".to_string())]));
    }
    let never = AtomicBool::new(false);
    let sites: Vec<&dyn pandeh_lookup::Provider> = vec![&EHENTAI];
    let pace = |_: &str| Settings {
        daily_cap: 4,
        cap_on: true,
        ..Settings::default()
    };
    // Off unless chosen: nothing is asked.
    pandeh_lookup::run_sites(&conn, &sites, &site, &clock, &pace, &|_| None, &never).unwrap();
    assert!(site.log.borrow().is_empty());

    db::set_setting(&conn, pandeh_lookup::COMMENTS_SETTING, "1").unwrap();
    assert_eq!(pandeh_lookup::comments_left(&conn, &EHENTAI).unwrap(), 3);
    pandeh_lookup::run_sites(&conn, &sites, &site, &clock, &pace, &|_| None, &never).unwrap();
    // Half of the daily cap of 4: two galleries read, the third left for another day.
    assert_eq!(site.log.borrow().len(), 2);
    let read: Vec<String> = ids
        .iter()
        .map(|g| {
            conn.query_row("SELECT description FROM galleries WHERE id=?1", [g], |r| {
                r.get(0)
            })
            .unwrap()
        })
        .collect();
    assert_eq!(
        read.iter()
            .filter(|d| d.as_str() == "Translated by someone\nEnjoy")
            .count(),
        2,
        "{read:?}"
    );
    assert_eq!(pandeh_lookup::comments_left(&conn, &EHENTAI).unwrap(), 1);
}

/// The made-up site with a connection that fails at first, and an e-hentai.org without the
/// galleries that only ExHentai still shows.
struct OnlyOnExHentai<'a> {
    site: FakeSite<'a>,
    offline: Cell<u32>,
    asked: RefCell<Vec<String>>,
}

impl Transport for OnlyOnExHentai<'_> {
    fn get(&self, url: &str, cookie: Option<&str>) -> anyhow::Result<Response> {
        self.asked.borrow_mut().push(url.to_string());
        if self.offline.get() > 0 {
            self.offline.set(self.offline.get() - 1);
            anyhow::bail!("io: No such host is known. (os error 11001)");
        }
        if url.starts_with("https://e-hentai.org/g/") {
            return Ok(Response {
                retry_after: None,
                status: 404,
                body: String::new(),
            });
        }
        self.site.get(url, cookie)
    }

    fn post_json(&self, url: &str, body: &str, cookie: Option<&str>) -> anyhow::Result<Response> {
        self.site.post_json(url, body, cookie)
    }
}

#[test]
fn an_uploader_comment_is_read_on_exhentai_and_again_after_the_connection_dropped() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    // The second is gone from both sites.
    for (g, gid) in ids.iter().zip([1, 2]) {
        let url = format!("https://e-hentai.org/g/{gid}/abc{gid}/");
        db::add_source(&conn, *g, &url, SITE).unwrap();
    }
    db::set_setting(&conn, pandeh_lookup::COMMENTS_SETTING, "1").unwrap();
    let site = OnlyOnExHentai {
        site: FakeSite::new(&clock),
        offline: Cell::new(2),
        asked: RefCell::default(),
    };
    site.site
        .lists
        .borrow_mut()
        .push((1, vec![("0123456789".into(), "01.jpg".into())]));
    let run = |site: &OnlyOnExHentai| {
        pandeh_lookup::run_sites(
            &conn,
            &[&EXHENTAI],
            site,
            &clock,
            &|_| Settings::default(),
            &|_| Some("made up".into()),
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    run(&site);
    let comment = |id: i64| -> String {
        conn.query_row("SELECT description FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!(comment(ids[0]), "Translated by someone\nEnjoy");
    assert_eq!(comment(ids[1]), "");
    assert_eq!(pandeh_lookup::comments_left(&conn, &EXHENTAI).unwrap(), 0);
    // The last added first: twice in vain, then for good, then the other.
    let (one, two) = (
        "https://exhentai.org/g/1/abc1/",
        "https://exhentai.org/g/2/abc2/",
    );
    assert_eq!(*site.asked.borrow(), [two, two, two, one]);

    // Read as E-Hentai, one it doesn't have is left for ExHentai.
    conn.execute("UPDATE galleries SET description='', comment_read_at=0", [])
        .unwrap();
    pandeh_lookup::run_sites(
        &conn,
        &[&EHENTAI],
        &site,
        &clock,
        &|_| Settings::default(),
        &|_| None,
        &AtomicBool::new(false),
    )
    .unwrap();
    let left = |p| pandeh_lookup::comments_left(&conn, p).unwrap();
    assert_eq!((left(&EHENTAI), left(&EXHENTAI)), (0, 2));
    run(&site);
    assert_eq!(comment(ids[0]), "Translated by someone\nEnjoy");
    assert_eq!(left(&EXHENTAI), 0);

    // One noted as having none by a version before 1.3.0 is looked for once more, only once.
    let forget = || {
        conn.execute("UPDATE galleries SET description=''", [])
            .unwrap()
    };
    forget();
    db::set_setting(&conn, "comments_on_exhentai_v1", "1").unwrap();
    drop(db::open(&path).unwrap());
    assert_eq!(pandeh_lookup::comments_left(&conn, &EXHENTAI).unwrap(), 0);
    conn.execute(
        "DELETE FROM settings WHERE key='comments_on_exhentai_v1'",
        [],
    )
    .unwrap();
    drop(db::open(&path).unwrap());
    assert_eq!(pandeh_lookup::comments_left(&conn, &EXHENTAI).unwrap(), 2);
}

#[test]
fn a_newer_version_downloaded_marks_the_copy_it_replaces_for_deletion() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 4);
    let folder = |id: i64| -> String {
        conn.query_row("SELECT folder_name FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let queued = || -> Vec<i64> {
        let mut st = conn
            .prepare("SELECT gallery_id FROM delete_queue ORDER BY gallery_id")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    // By the page's Parent: the old version is linked here (ExHentai link, same gallery number).
    db::add_source(&conn, ids[0], "https://exhentai.org/g/1/abc1/", EX_SITE).unwrap();
    // What you gave the old copy; the new one already has a comment of its own.
    tags::set_rating(&conn, ids[0], 4.5).unwrap();
    tags::set_favorite(&conn, ids[0], true).unwrap();
    tags::add(&conn, ids[0], "", "reread", tags::SOURCE_USER).unwrap();
    pandeh_core::query::set_comment(&conn, ids[0], "old note").unwrap();
    pandeh_core::query::set_comment(&conn, ids[1], "new note").unwrap();
    let marked =
        pandeh_lookup::companion::mark_replaced(&conn, ids[1], "https://e-hentai.org/g/1/abc1/", 5)
            .unwrap();
    assert_eq!(marked, [folder(ids[0])]);
    assert_eq!(queued(), [ids[0]]);
    // Carried over to the new copy first, nothing it had replaced; the old copy keeps its own.
    let state = |id: i64| -> (f64, i64, String) {
        conn.query_row(
            "SELECT rating, favorite, user_comment FROM galleries WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    let has_tag = |id: i64| {
        tags::for_gallery(&conn, id)
            .unwrap()
            .iter()
            .any(|t| t.name == "reread")
    };
    assert_eq!(state(ids[1]), (4.5, 1, "new note".to_string()));
    assert!(has_tag(ids[1]));
    assert_eq!(state(ids[0]), (4.5, 1, "old note".to_string()));
    // One Undo entry takes it all back, and the old copy off the queue.
    let last = pandeh_core::history::list(&conn, 1).unwrap().remove(0);
    assert_eq!(last.kind, "carried over");
    pandeh_core::history::undo(&mut db::open(&path).unwrap(), last.id).unwrap();
    assert_eq!(state(ids[1]), (0.0, 0, "new note".to_string()));
    assert!(!has_tag(ids[1]));
    assert!(queued().is_empty());
    // Downloaded again (the same newer version): carried and marked once more.
    let marked =
        pandeh_lookup::companion::mark_replaced(&conn, ids[1], "https://e-hentai.org/g/1/abc1/", 5)
            .unwrap();
    assert_eq!(marked, [folder(ids[0])]);
    assert_eq!(queued(), [ids[0]]);
    // Asked again: already marked, nothing more.
    assert!(pandeh_lookup::companion::mark_replaced(
        &conn,
        ids[1],
        "https://e-hentai.org/g/1/abc1/",
        6
    )
    .unwrap()
    .is_empty());
    // By the version chain: 2 and 3 are versions 10 and 20 of one gallery.
    for (g, gid) in [(ids[2], 10), (ids[3], 20)] {
        conn.execute("INSERT INTO gallery_chain(gallery_id, gid, first_gid, current_gid, current_url, checked_at) VALUES (?1, ?2, 10, 20, '', 0)", params![g, gid]).unwrap();
    }
    assert_eq!(
        pandeh_lookup::companion::mark_replaced(&conn, ids[3], "", 7).unwrap(),
        [folder(ids[2])]
    );
    // One with updates off stays, and what is yours on it stays too.
    conn.execute("DELETE FROM delete_queue WHERE gallery_id=?1", [ids[2]])
        .unwrap();
    pandeh_core::chain::set_updates(&conn, ids[2], false).unwrap();
    assert!(
        pandeh_lookup::companion::mark_replaced(&conn, ids[3], "", 7)
            .unwrap()
            .is_empty()
    );
    assert_eq!(queued(), [ids[0]]);
    pandeh_core::chain::set_updates(&conn, ids[2], true).unwrap();
    assert_eq!(
        pandeh_lookup::companion::mark_replaced(&conn, ids[3], "", 7).unwrap(),
        [folder(ids[2])]
    );
    // The newest is never marked for an older one.
    assert!(
        pandeh_lookup::companion::mark_replaced(&conn, ids[2], "", 8)
            .unwrap()
            .is_empty()
    );
    assert_eq!(queued(), [ids[0], ids[2]]);
}

#[test]
fn queueing_says_why_galleries_were_left_out() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 5);
    // 0: linked; 1: waiting; 2: searched before (not found); 3 and 4: new.
    conn.execute(
        "UPDATE galleries SET source_url='https://e-hentai.org/g/1/abc1/' WHERE id=?1",
        [ids[0]],
    )
    .unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids[1..2], clock.now_ms()).unwrap();
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, ?2, 'none', 1, 1)", params![ids[2], SITE]).unwrap();
    let q = pandeh_lookup::enqueue_counted(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    assert_eq!(
        q,
        pandeh_lookup::Queued {
            queued: 2,
            linked: 1,
            waiting: 1,
            searched: 1
        }
    );
    assert_eq!(
        q.message(),
        "Queued 2 galleries (1 already linked, 1 searched before, 1 waiting or in review)."
    );
}

#[test]
fn a_site_off_for_searching_still_reads_galleries_linked_to_it() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    // Two waiting to be searched, and one linked by hand, waiting to have its metadata read.
    pandeh_lookup::enqueue(&conn, &[SITE], &ids[..2], clock.now_ms()).unwrap();
    pandeh_lookup::link_by_hand(
        &conn,
        ids[2],
        "https://e-hentai.org/g/3/abc3/",
        true,
        clock.now_ms(),
    )
    .unwrap();
    let never = AtomicBool::new(false);
    let readers: Vec<&dyn pandeh_lookup::Provider> = vec![&EHENTAI];
    let ends = pandeh_lookup::run_sites_reading(
        &conn,
        &[],
        &readers,
        &site,
        &clock,
        &|_| Settings::default(),
        &|_| None,
        &never,
        &|_, _| {},
    )
    .unwrap();
    assert_eq!(ends, [(SITE, Step::Idle)]);
    // The linked one was read; nothing was searched, and the searches still wait.
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[2]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url.as_deref(), Some("https://e-hentai.org/g/3/abc3/"));
    assert!(
        !site.log.borrow().iter().any(|r| r.1 == "search"),
        "{:?}",
        site.log.borrow()
    );
    let st = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!((st.pending, st.identified, st.done), (2, 0, 1), "{st:?}");
}

#[test]
fn background_reading_does_not_keep_a_sister_sites_queue_waiting() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    db::set_setting(&conn, pandeh_lookup::COMMENTS_SETTING, "1").unwrap();
    // Three whose uploader comments could be read, and one on E-Hentai (off for searching)
    // waiting to have its metadata read.
    for (n, id) in ids[..3].iter().enumerate() {
        let url = format!("https://exhentai.org/g/{0}/abc{0}/", n + 11);
        db::add_source(&conn, *id, &url, EX_SITE).unwrap();
    }
    pandeh_lookup::link_by_hand(
        &conn,
        ids[3],
        "https://e-hentai.org/g/3/abc3/",
        true,
        clock.now_ms(),
    )
    .unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run_sites_reading(
        &conn,
        &[&EXHENTAI],
        &[&EHENTAI],
        &site,
        &clock,
        &|_| Settings::default(),
        &|_| Some("made up".into()),
        &never,
        &|_, _| {},
    )
    .unwrap();
    let log = site.log.borrow();
    let kinds: Vec<&str> = log.iter().map(|r| r.1).collect();
    assert!(kinds.len() > 1, "{kinds:?}");
    assert_eq!(kinds[0], "api", "the queue first: {kinds:?}");
    assert_eq!(
        pandeh_lookup::status(&conn, &EHENTAI).unwrap().identified,
        0
    );
}

#[test]
fn with_an_empty_queue_it_says_what_it_reads_in_the_background() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    for (n, id) in ids.iter().enumerate() {
        let url = format!("https://exhentai.org/g/{0}/abc{0}/", n + 11);
        db::add_source(&conn, *id, &url, EX_SITE).unwrap();
    }
    let sites: [(&dyn pandeh_lookup::Provider, i64, bool); 1] = [(&EXHENTAI, i64::MAX, false)];
    let doing = || pandeh_lookup::background_doing(&conn, &sites, 1_700_000_000_000);
    // Off unless chosen.
    assert_eq!(doing(), None);
    db::set_setting(&conn, pandeh_lookup::COMMENTS_SETTING, "1").unwrap();
    assert_eq!(
        doing().as_deref(),
        Some("reading uploader comments (3 left)")
    );
    conn.execute(
        "UPDATE galleries SET comment_read_at=1600000000000 WHERE id=?1",
        [ids[0]],
    )
    .unwrap();
    assert!(doing().unwrap().ends_with("(2 left)"));
    // Half the day's requests used up: nothing now, though some are left.
    conn.execute(
        "INSERT OR REPLACE INTO lookup_sites(site, day, used_today) VALUES (?1, ?2, 50)",
        pandeh_core::rusqlite::params![
            pandeh_lookup::Provider::pace_key(&EXHENTAI),
            1_700_000_000_000i64 / 86_400_000
        ],
    )
    .unwrap();
    let next =
        |cap| pandeh_lookup::background_next(&conn, &EXHENTAI, cap, false, 1_700_000_000_000);
    assert_eq!(next(100), None);
    assert_eq!(next(i64::MAX), Some(pandeh_lookup::Background::Comments));
}

#[test]
fn a_queue_is_asked_for_and_what_is_read_after_it_is_not() {
    for comments in [false, true] {
        let clock = FakeClock(Cell::new(1_700_000_000_000));
        let site = FakeSite::new(&clock);
        let conn = db::open_in_memory().unwrap();
        let ids = library(&conn, 2);
        db::add_source(&conn, ids[0], "https://exhentai.org/g/11/abc11/", EX_SITE).unwrap();
        if comments {
            db::set_setting(&conn, pandeh_lookup::COMMENTS_SETTING, "1").unwrap();
        }
        pandeh_lookup::enqueue(&conn, &[EX_SITE], &ids[1..], clock.now_ms()).unwrap();
        let running = pandeh_core::log::begin("lookup", "Online lookup");
        pandeh_lookup::run_sites_reading(
            &conn,
            &[&EXHENTAI],
            &[],
            &site,
            &clock,
            &|_| Settings::default(),
            &|_| Some("made up".into()),
            &AtomicBool::new(false),
            &|_, _| {},
        )
        .unwrap();
        // The end of a queue is news; that of reading in the background isn't.
        assert_eq!(running.is_background(), comments);
    }
}

#[test]
fn a_ban_on_one_site_stops_its_sister_site_too() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.ban_at.set(Some(3));
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 10);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids[..5], clock.now_ms()).unwrap();
    pandeh_lookup::enqueue(&conn, &[EX_SITE], &ids[5..], clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    let sites: Vec<&dyn pandeh_lookup::Provider> = vec![&EHENTAI, &EXHENTAI];
    // Told once for each site, though each reports its stop on every pass.
    let told = std::cell::RefCell::new(Vec::new());
    let on_stop = |s: &str, why: &str| {
        told.borrow_mut()
            .push((s.to_string(), why.contains("banned")))
    };
    let ends = pandeh_lookup::run_sites_reading(
        &conn,
        &sites,
        &[],
        &site,
        &clock,
        &|_| Settings::default(),
        &|_| None,
        &never,
        &on_stop,
    )
    .unwrap();
    assert!(
        ends.iter().all(|(_, e)| matches!(e, Step::Halted(_))),
        "{ends:?}"
    );
    assert_eq!(
        *told.borrow(),
        [(SITE.to_string(), true), (EX_SITE.to_string(), true)]
    );
    assert_eq!(site.log.borrow().len(), 3);
    assert!(pandeh_lookup::status(&conn, &EXHENTAI)
        .unwrap()
        .halted
        .is_some());
    // One resume clears both.
    site.ban_at.set(None);
    pandeh_lookup::resume(&conn, &EXHENTAI).unwrap();
    let ends = pandeh_lookup::run_sites(
        &conn,
        &sites,
        &site,
        &clock,
        &|_| Settings::default(),
        &|_| None,
        &never,
    )
    .unwrap();
    assert_eq!(ends, [(SITE, Step::Idle), (EX_SITE, Step::Idle)]);
}

#[test]
fn the_extended_layout_needs_no_metadata_requests_and_page_counts_pick_the_right_one() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.extended.set(true);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 60);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    assert_eq!(
        pandeh_lookup::run(
            &conn,
            &EHENTAI,
            &site,
            &clock,
            &Settings::default(),
            Some("ipb_member_id=1"),
            &never
        )
        .unwrap(),
        Step::Idle
    );
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!((s.done, s.review, s.none), (60, 0, 0), "{s:?}");
    // One request per gallery: the searches. Not a single API call.
    let log = site.log.borrow();
    assert_eq!(
        (
            log.iter().filter(|r| r.1 == "search").count(),
            log.iter().filter(|r| r.1 == "api").count()
        ),
        (60, 0)
    );
    // The user's cookie still goes along, with the layout request added.
    assert_eq!(
        site.last_cookie.borrow().as_deref(),
        Some("ipb_member_id=1; sl=dm_2")
    );

    // The same-titled decoy was listed first; the page count picked the real one, and its tags came off the page.
    let url: String = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[4]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url, "https://e-hentai.org/g/5/abc5/");
    let labels: Vec<String> = tags::for_gallery(&conn, ids[4])
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect();
    assert!(
        labels.contains(&"artist:artist 5".to_string())
            && labels.contains(&"female:big hat".to_string())
            && labels.contains(&"category:doujinshi".to_string()),
        "{labels:?}"
    );
}

#[test]
fn a_doubtful_extended_match_goes_to_review_with_every_candidates_tags() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.extended.set(true);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 1);
    // An incomplete download: neither result has our page count.
    conn.execute("UPDATE galleries SET page_count=4 WHERE id=?1", [ids[0]])
        .unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let reviews = pandeh_lookup::reviews(&conn).unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].candidates.len(), 2);
    assert!(reviews[0]
        .candidates
        .iter()
        .all(|c| c.listing.as_ref().is_some_and(|l| !l.tags.is_empty())));
    // The site has more pages: one metadata request looked for an older version with ours (there is none).
    assert_eq!(site.log.borrow().iter().filter(|r| r.1 == "api").count(), 1);
    // Picking the second candidate (more pages than ours): one metadata request reads which
    // version ours is (it has none older), then its tags are applied.
    let pick = reviews[0]
        .candidates
        .iter()
        .position(|c| c.id == "1")
        .unwrap();
    pandeh_lookup::accept(&conn, &reviews[0], pick, clock.now_ms()).unwrap();
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(tags::for_gallery(&conn, ids[0])
        .unwrap()
        .iter()
        .any(|t| t.label() == "artist:artist 1"));
    assert_eq!(site.log.borrow().iter().filter(|r| r.1 == "api").count(), 2);
}

#[test]
fn the_folder_names_language_limits_the_search_and_rules_out_translations() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.extended.set(true);
    site.chinese_twin.set(true);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(
        site.last_url.borrow().contains("+language%3Aenglish%24"),
        "{}",
        site.last_url.borrow()
    );
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!((s.done, s.review), (2, 0), "{s:?}");
    let url: String = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[1]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        url, "https://e-hentai.org/g/2/abc2/",
        "the English one, not the Chinese twin listed first"
    );
}

#[test]
fn brackets_agree_or_not() {
    use pandeh_lookup::Bracketed;
    let en = Bracketed::of("[Circle (Akane)] A Title [English] [Digital]");
    assert_eq!(en.language.as_deref(), Some("english"));
    assert_eq!(
        en.agreement(&Bracketed::of("[Circle (Akane)] A Title [English]")),
        1.0
    );
    assert!(en.other_language(&Bracketed::of("[Circle (Akane)] A Title [Thai]")));
    // Probably the untranslated original: a little less sure.
    assert_eq!(
        en.agreement(&Bracketed::of("[Circle (Akane)] A Title")),
        0.8
    );
    // Someone else's work with the same title.
    assert_eq!(
        en.agreement(&Bracketed::of("[Other (Person)] A Title [English]")),
        0.7
    );
    // Names in Japanese script are not compared with romanized ones.
    assert_eq!(
        Bracketed::of("[サークル (茜)] A Title")
            .agreement(&Bracketed::of("[Circle (Akane)] A Title")),
        1.0
    );
    // Another edition is another release, either way round.
    for other in [
        "[Circle (Akane)] A Title [English] [Decensored]",
        "[Circle (Akane)] A Title [English] [Colorized]",
        "[Circle (Akane)] A Title [English] [Uncensored]",
    ] {
        assert_eq!(
            en.agreement(&Bracketed::of(other)),
            pandeh_lookup::EDITION_FACTOR,
            "{other}"
        );
        assert_eq!(
            Bracketed::of(other).agreement(&en),
            pandeh_lookup::EDITION_FACTOR,
            "{other}"
        );
    }
    let colorized = Bracketed::of("[Circle (Akane)] A Title [English] [Colorized]");
    assert_eq!(
        colorized.agreement(&Bracketed::of(
            "[Circle (Akane)] A Title (Colorized) [English]"
        )),
        1.0
    );
    assert_eq!(
        colorized.agreement(&Bracketed::of(
            "[Circle (Akane)] A Title [English] [Colorized] [Decensored]"
        )),
        pandeh_lookup::EDITION_FACTOR
    );
    // Full color is no edition, and whole words only.
    assert_eq!(
        en.agreement(&Bracketed::of(
            "[Circle (Akane)] A Title [English] [Full Color]"
        )),
        1.0
    );
    assert!(pandeh_lookup::editions_in("Recolored Dreams").is_empty());
    assert_eq!(
        pandeh_lookup::editions_in("[サークル] タイトル [無修正]"),
        vec!["uncensored"]
    );
    // The English and Japanese titles of one decensored gallery, read together.
    assert_eq!(
        pandeh_lookup::editions_in(
            "[Circle] Title [English] [Decensored] [サークル] タイトル [英訳] [無修正]"
        ),
        vec!["decensored"]
    );
    assert_eq!(
        pandeh_lookup::editions_in("[Circle] Title [Decensored] [Uncensored]"),
        vec!["decensored", "uncensored"]
    );
}

#[test]
fn a_decensored_uncensored_or_colorized_edition_is_never_taken_for_the_original() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.extended.set(true);
    site.colorized_twin.set(true);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    // The second one here is the colorized edition.
    conn.execute(
        "UPDATE galleries SET folder_name=folder_name || ' [Colorized]' WHERE id=?1",
        [ids[1]],
    )
    .unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let url = |g: i64| -> Option<String> {
        conn.query_row("SELECT source_url FROM galleries WHERE id=?1", [g], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!(
        url(ids[0]).as_deref(),
        Some("https://e-hentai.org/g/1/abc1/"),
        "the original, not the colorized edition listed first"
    );
    assert_eq!(
        url(ids[1]).as_deref(),
        Some("https://e-hentai.org/g/500002/abc7a122/"),
        "the colorized edition"
    );
}

#[test]
fn a_link_entered_by_hand_is_kept_and_its_tags_fetched() {
    let (p, cand) = pandeh_lookup::recognize("e-hentai.org/g/123/abcdef0123").unwrap();
    assert_eq!(
        (p.site(), cand.url.as_str()),
        (SITE, "https://e-hentai.org/g/123/abcdef0123/")
    );
    assert_eq!(
        pandeh_lookup::recognize("https://exhentai.org/g/9/ff/?p=2")
            .unwrap()
            .0
            .site(),
        EX_SITE
    );
    assert!(pandeh_lookup::recognize("https://example.org/g/1/a/").is_none());
    assert!(pandeh_lookup::recognize("https://e-hentai.org/tag/artist:x").is_none());

    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    // The name matches nothing, but the user knows where it is.
    conn.execute(
        "UPDATE galleries SET folder_name='Renamed beyond recognition' WHERE id=?1",
        [ids[0]],
    )
    .unwrap();
    let p = pandeh_lookup::link_by_hand(
        &conn,
        ids[0],
        "https://e-hentai.org/g/1/abc1/",
        true,
        clock.now_ms(),
    )
    .unwrap();
    assert_eq!(p.map(|p| p.site()), Some(SITE));
    // Unknown sites: kept as a plain link.
    assert!(pandeh_lookup::link_by_hand(
        &conn,
        ids[1],
        "https://example.org/x",
        true,
        clock.now_ms()
    )
    .unwrap()
    .is_none());
    assert_eq!(
        db::sources(&conn, ids[1]).unwrap(),
        [("https://example.org/x".to_string(), String::new())]
    );

    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    // One metadata request, no search; the tags are on the gallery.
    let log = site.log.borrow();
    assert_eq!(
        (
            log.iter().filter(|r| r.1 == "search").count(),
            log.iter().filter(|r| r.1 == "api").count()
        ),
        (0, 1)
    );
    assert!(tags::for_gallery(&conn, ids[0])
        .unwrap()
        .iter()
        .any(|t| t.label() == "artist:artist 1"));

    // Forgetting the main link hands that role to the next one.
    db::add_source(&conn, ids[0], "https://exhentai.org/g/1/abc1/", EX_SITE).unwrap();
    db::remove_source(&conn, ids[0], "https://e-hentai.org/g/1/abc1/").unwrap();
    let main: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(main.as_deref(), Some("https://exhentai.org/g/1/abc1/"));
}

#[test]
fn a_wrong_link_taken_off_takes_its_tags_with_it() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    let g = ids[0];
    let url = |n: i64| format!("https://e-hentai.org/g/{n}/abc{n:x}/");
    let labels = || -> Vec<String> {
        tags::for_gallery(&conn, g)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect()
    };
    let has = |l: &str| labels().iter().any(|t| t == l);
    let never = AtomicBool::new(false);
    let read = || {
        pandeh_lookup::run(
            &conn,
            &EHENTAI,
            &site,
            &clock,
            &Settings::default(),
            None,
            &never,
        )
        .unwrap()
    };
    // Matched to the wrong one, with a tag of the user's own beside its tags.
    pandeh_lookup::link_by_hand(&conn, g, &url(2), true, clock.now_ms()).unwrap();
    read();
    tags::add(&conn, g, "", "mine", tags::SOURCE_USER).unwrap();
    assert!(has("artist:artist 2"));
    // The right one added first, then the wrong one taken off: read again, tags replaced.
    pandeh_lookup::link_by_hand(&conn, g, &url(1), true, clock.now_ms()).unwrap();
    read();
    assert!(has("artist:artist 1") && has("artist:artist 2"));
    assert!(pandeh_lookup::unlink(&conn, g, &url(2), true, clock.now_ms()).unwrap());
    assert!(
        has("artist:artist 2"),
        "nothing goes before the new ones are here"
    );
    read();
    assert!(has("artist:artist 1") && !has("artist:artist 2") && has("mine"));
    // The same gallery at its other address: nothing to read, nothing goes.
    let ex = "https://exhentai.org/g/1/abc1/";
    db::add_source(&conn, g, ex, EX_SITE).unwrap();
    assert!(!pandeh_lookup::unlink(&conn, g, ex, true, clock.now_ms()).unwrap());
    let from_site = || labels().iter().any(|l| l.starts_with("category:"));
    assert!(from_site());
    // The last one taken off: its tags and title go at once, the user's stay.
    assert!(!pandeh_lookup::unlink(&conn, g, &url(1), true, clock.now_ms()).unwrap());
    // (The folder name's own come back, as before it was linked.)
    assert!(!from_site() && has("artist:artist 1") && has("mine"));
    let (title, meta): (String, String) = conn
        .query_row(
            "SELECT site_title, meta_site FROM galleries WHERE id=?1",
            [g],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((title.as_str(), meta.as_str()), ("", ""));
}

#[test]
fn sign_in_values_make_cookies_and_pasted_lines_split_up() {
    let pairs = pandeh_lookup::parse_cookie(" ipb_member_id=123; ipb_pass_hash=0123456789abcdef0123456789abcdef ;igneous=\"ab12\"; nw=1");
    assert_eq!(pairs[0], ("ipb_member_id".to_string(), "123".to_string()));
    assert_eq!(pairs[2], ("igneous".to_string(), "ab12".to_string()));
    let value = |n: &str| pairs.iter().find(|p| p.0 == n).map(|p| p.1.clone());
    assert_eq!(
        pandeh_lookup::build_cookie(EHENTAI.sign_in_fields(), value).as_deref(),
        Some("ipb_member_id=123; ipb_pass_hash=0123456789abcdef0123456789abcdef")
    );
    // ExHentai: igneous is optional (fetched from the site when missing).
    let without = |n: &str| (n != "igneous").then(|| value(n)).flatten();
    assert_eq!(
        pandeh_lookup::build_cookie(EXHENTAI.sign_in_fields(), without).as_deref(),
        Some("ipb_member_id=123; ipb_pass_hash=0123456789abcdef0123456789abcdef")
    );
    assert!(
        pandeh_lookup::build_cookie(EHENTAI.sign_in_fields(), |n| (n == "ipb_member_id")
            .then(|| "1".to_string()))
        .is_none()
    );
    let check = |name: &str, v: &str| {
        EXHENTAI
            .sign_in_fields()
            .iter()
            .find(|f| f.name == name)
            .and_then(|f| (f.check)(v))
    };
    assert!(check("ipb_member_id", "12a").is_some() && check("ipb_member_id", "12").is_none());
    assert!(
        check("ipb_pass_hash", "abc").is_some()
            && check("ipb_pass_hash", "0123456789abcdef0123456789abcdef").is_none()
    );
    assert!(check("igneous", "mystery").is_some());
}

#[test]
fn internal_tags_follow_what_happens_and_searches_find_them() {
    use pandeh_core::{internal, query};
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    // Gallery 1: an incomplete download (5 of 11 pages), so it lands in review.
    conn.execute("UPDATE galleries SET page_count=5 WHERE id=?1", [ids[0]])
        .unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let find = |q: &str| {
        query::list_ids(
            &conn,
            &query::ListSpec {
                query: q.into(),
                ..Default::default()
            },
        )
        .unwrap()
    };
    assert_eq!(find("lookup:review"), [ids[0]]);
    assert_eq!(find("lookup:matched has:link"), [ids[1]]);
    assert_eq!(find("-has:link"), [ids[0]]);

    // Skipped in review: reviewed and skipped, and findable to come back to.
    let r = pandeh_lookup::reviews(&conn).unwrap().remove(0);
    pandeh_lookup::skip(&conn, r.gallery_id, &r.site, clock.now_ms()).unwrap();
    assert!(
        internal::has(&conn, ids[0], internal::SKIPPED).unwrap()
            && internal::has(&conn, ids[0], internal::REVIEWED).unwrap()
    );
    assert_eq!(find("internal:skipped -has:link"), [ids[0]]);
    assert_eq!(find("internal:reviewed lookup:nomatch"), [ids[0]]);

    // Later the user enters the link by hand: no longer skipped, linked by hand, and once
    // its metadata is in, the page counts are compared (11 there, 5 here).
    pandeh_lookup::link_by_hand(
        &conn,
        ids[0],
        "https://e-hentai.org/g/1/abc1/",
        true,
        clock.now_ms(),
    )
    .unwrap();
    assert!(!internal::has(&conn, ids[0], internal::SKIPPED).unwrap());
    assert!(internal::has(&conn, ids[0], internal::LINKED_BY_HAND).unwrap());
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert_eq!(find("internal:page_mismatch"), [ids[0]]);
    assert!(find("internal:skipped").is_empty());

    // The link removed again: no longer linked by hand.
    db::remove_source(&conn, ids[0], "https://e-hentai.org/g/1/abc1/").unwrap();
    assert!(!internal::has(&conn, ids[0], internal::LINKED_BY_HAND).unwrap());
    assert!(find("internal:page_mismatch").is_empty());
}

#[test]
fn automatic_matches_say_so_and_linked_galleries_can_be_read_again() {
    use pandeh_core::internal;
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    for id in &ids {
        assert!(internal::has(&conn, *id, internal::AUTO_MATCHED).unwrap());
        assert!(!internal::has(&conn, *id, internal::PAGE_MISMATCH).unwrap());
    }
    // A hand-entered link replaces the automatic match's say-so.
    pandeh_lookup::link_by_hand(
        &conn,
        ids[2],
        "https://e-hentai.org/g/3/abc3/",
        false,
        clock.now_ms(),
    )
    .unwrap();
    assert!(!internal::has(&conn, ids[2], internal::AUTO_MATCHED).unwrap());

    // Gallery 1 has lost pages locally since; reading the linked galleries again
    // finds it out, with metadata requests only.
    conn.execute("UPDATE galleries SET page_count=4 WHERE id=?1", [ids[0]])
        .unwrap();
    let before = site.log.borrow().len();
    assert_eq!(
        pandeh_lookup::refresh_linked(&conn, clock.now_ms()).unwrap(),
        3
    );
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let new: Vec<&str> = site.log.borrow()[before..].iter().map(|r| r.1).collect();
    assert_eq!(new, ["api"]);
    assert!(internal::has(&conn, ids[0], internal::PAGE_MISMATCH).unwrap());
    assert!(!internal::has(&conn, ids[1], internal::PAGE_MISMATCH).unwrap());
    // Reading again is not a new automatic match.
    assert!(!internal::has(&conn, ids[2], internal::AUTO_MATCHED).unwrap());
}

/// One HTTP request to the companion listener, as the userscript makes it.
fn http(port: u16, method: &str, path: &str, key: &str, body: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-PandEH-Key: {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let status = out.split_whitespace().nth(1).unwrap().parse().unwrap();
    (
        status,
        out.split_once("\r\n\r\n")
            .map(|x| x.1.to_string())
            .unwrap_or_default(),
    )
}

#[test]
fn the_browser_companion_links_galleries_here_and_downloads_when_they_arrive() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    let port = free_port();
    let key = companion::new_key();
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let m2 = messages.clone();
    let _server = companion::serve(
        path.clone(),
        port,
        key.clone(),
        move |msg| m2.lock().unwrap().push(msg),
        |_, _| {},
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));

    // Only with the key; the script itself only with the key in its address.
    assert_eq!(http(port, "GET", "/api/ping", "wrong", "").0, 403);
    assert_eq!(http(port, "GET", "/api/ping", &key, "").0, 200);
    // Every answer names the script version that comes with this PandEH.
    assert!(http(port, "GET", "/api/ping", &key, "")
        .1
        .contains(&format!(
            "\"script_version\":\"{}\"",
            companion::script_version()
        )));
    assert_eq!(http(port, "GET", "/pandeh.user.js", "", "").0, 403);
    let (status, script) = http(port, "GET", &format!("/pandeh.user.js?key={key}"), "", "");
    assert_eq!(status, 200);
    assert!(
        script.contains(&format!("INSTALLED_PORT = '{port}'"))
            && script.contains(&key)
            && script.contains("==UserScript==")
            && script.contains("// @icon         data:image/png;base64,iVBORw0KGgo")
            && !script.contains("__PANDEH_")
    );

    // A page for a gallery that is here (title and page count agree): linked and tagged, no request to the site.
    let page = |gid: i64, pages: i64| {
        serde_json::json!({"gallery": {"url": format!("https://exhentai.org/g/{gid}/abc{gid:x}/"), "title": remote_title(gid), "title_jpn": "",
            "category": "Doujinshi", "pages": pages, "tags": ["artist:artist 7", "female:big hat"]}})
        .to_string()
    };
    let (status, body) = http(
        port,
        "POST",
        "/api/gallery",
        &key,
        &page(1, remote_pages(1)),
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"linked\""), "{body}");
    let url: String = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url, "https://exhentai.org/g/1/abc1/");
    assert!(
        pandeh_core::internal::has(&conn, ids[0], pandeh_core::internal::FROM_BROWSER).unwrap()
    );
    assert!(tags::for_gallery(&conn, ids[0])
        .unwrap()
        .iter()
        .any(|t| t.label() == "female:big hat"));
    // Sent again: already linked, brought up to date.
    assert!(http(
        port,
        "POST",
        "/api/gallery",
        &key,
        &page(1, remote_pages(1))
    )
    .1
    .contains("\"refreshed\""));
    // With the page's ratings: the average is kept as the site's; your rating there fills an
    // empty one here, and never replaces one you gave here.
    let rated = |avg: f64, mine: f64| {
        let mut v: serde_json::Value = serde_json::from_str(&page(1, remote_pages(1))).unwrap();
        v["gallery"]["rating"] = serde_json::json!(avg);
        v["gallery"]["user_rating"] = serde_json::json!(mine);
        http(port, "POST", "/api/gallery", &key, &v.to_string())
    };
    let ratings = || -> (f64, f64) {
        conn.query_row(
            "SELECT rating, site_rating FROM galleries WHERE id=?1",
            [ids[0]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(rated(4.21, 3.5).0, 200);
    assert_eq!(ratings(), (3.5, 4.21));
    rated(4.3, 5.0);
    assert_eq!(ratings(), (3.5, 4.3));

    // A gallery not downloaded yet: it waits, and a scan that brings it in links it.
    // Favorited (with a note) before Archive Download: the note waits for it too.
    let (status, body) = http(port, "POST", "/api/favnote", &key, &serde_json::json!({"url": "https://exhentai.org/g/5/abc5/", "note": "From the summer event"}).to_string());
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"waiting\""), "{body}");
    assert!(http(
        port,
        "POST",
        "/api/gallery",
        &key,
        &page(5, remote_pages(5))
    )
    .1
    .contains("\"waiting\""));
    assert_eq!(companion::waiting(&conn).unwrap().len(), 1);
    let root: i64 = conn
        .query_row("SELECT root_id FROM galleries LIMIT 1", [], |r| r.get(0))
        .unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 'new', ?2, 'x', 'fpnew', ?3, 0, 0, ?4)",
        params![root, remote_title(5), remote_pages(5), pandeh_core::now_ms()],
    )
    .unwrap();
    let new = conn.last_insert_rowid();
    assert_eq!(
        companion::match_pending(&conn, pandeh_core::now_ms()).unwrap(),
        1
    );
    let url: String = conn
        .query_row("SELECT source_url FROM galleries WHERE id=?1", [new], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(url, "https://exhentai.org/g/5/abc5/");
    assert!(companion::waiting(&conn).unwrap().is_empty());
    let c: String = conn
        .query_row(
            "SELECT user_comment FROM galleries WHERE id=?1",
            [new],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(c, "From the summer event");
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM waiting_notes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);

    // "Send to PandEH" for a renamed gallery: the closest ones are offered, and the pick is linked.
    conn.execute(
        "UPDATE galleries SET folder_name='[Circle 2] Story number 2 of the long' WHERE id=?1",
        [ids[1]],
    )
    .unwrap();
    let (_, found) = http(port, "POST", "/api/find", &key, &page(2, remote_pages(2)));
    assert!(found.contains(&format!("\"id\":{}", ids[1])), "{found}");
    let pick = serde_json::json!({"gallery": serde_json::from_str::<serde_json::Value>(&page(2, remote_pages(2))).unwrap()["gallery"], "gallery_id": ids[1]}).to_string();
    assert!(http(port, "POST", "/api/link", &key, &pick)
        .1
        .contains("\"linked\""));
    assert!(
        pandeh_core::internal::has(&conn, ids[1], pandeh_core::internal::LINKED_BY_HAND).unwrap()
    );

    // Apply Changes in the favorites popup: its note becomes the comment on the gallery
    // linked to it (E-Hentai's popup for a gallery linked on ExHentai counts too).
    let comment = || -> String {
        conn.query_row(
            "SELECT user_comment FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap()
    };
    let note = |url: &str, text: &str| {
        http(
            port,
            "POST",
            "/api/favnote",
            &key,
            &serde_json::json!({"url": url, "note": text}).to_string(),
        )
    };
    let (status, body) = note(
        "https://e-hentai.org/g/1/abc1/",
        "  Reread the second half  ",
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(comment(), "Reread the second half");
    // An empty note leaves the comment alone; a gallery not here is said to be not here.
    assert_eq!(note("https://e-hentai.org/g/1/abc1/", "").0, 200);
    assert_eq!(comment(), "Reread the second half");
    assert_eq!(note("https://e-hentai.org/s/99/abc99/", "x").0, 400);
    // The uploader's comment is a different thing, never touched.
    let desc: String = conn
        .query_row(
            "SELECT description FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(desc, "");
    // Kept for Undo.
    let last = pandeh_core::history::list(&conn, 1).unwrap().remove(0);
    assert_eq!(last.kind, "comment");
    pandeh_core::history::undo(&mut db::open(&path).unwrap(), last.id).unwrap();
    assert_eq!(comment(), "");
    assert!(!messages.lock().unwrap().is_empty());
}

/// A port offset unlikely to collide between test runs.
/// A port nothing listens on now (the system's pick), for a test's companion server.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn the_browser_can_hand_over_an_archive_download() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    pandeh_core::db::set_setting(
        &conn,
        "download_template",
        "[{artist}] {title} [{language}]",
    )
    .unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let body = serde_json::json!({
        "archive_url": "https://abcd.hath.network/archive/123/xyz/file.zip?start=1",
        "gallery": {"url": "https://e-hentai.org/g/123/abcdef/", "title": "(C105) [Blue Circle (Akane)] Little Garden [English] [Digital]",
                    "pages": 20, "tags": ["artist:akane"]}
    })
    .to_string();
    // No library folder and no download folder chosen: refused, nothing queued.
    let (status, reply) = http(port, "POST", "/api/download", &key, &body);
    assert_eq!(status, 409, "{reply}");
    assert!(reply.contains("no download folder"), "{reply}");
    let images = serde_json::json!({"images": true, "gallery": {"url": "https://e-hentai.org/g/123/abcdef/", "title": "Garden Walk", "pages": 3}}).to_string();
    assert_eq!(http(port, "POST", "/api/download", &key, &images).0, 409);
    assert!(pandeh_lookup::download::list(&conn).unwrap().is_empty());
    // A library folder: downloads go to it by default, so they're taken.
    db::add_root(
        &conn,
        "library",
        &tmp.path().join("library").to_string_lossy(),
        db::RootRole::Library,
    )
    .unwrap();
    let (status, reply) = http(port, "POST", "/api/download", &key, &body);
    assert_eq!(status, 200, "{reply}");
    assert!(reply.contains("[Akane] Little Garden [English]"), "{reply}");
    let rows = pandeh_lookup::download::list(&conn).unwrap();
    assert_eq!(
        (
            rows.len(),
            rows[0].gallery_url.as_str(),
            rows[0].state.as_str()
        ),
        (1, "https://e-hentai.org/g/123/abcdef/", "queued")
    );
    // The page's data is kept, to link the gallery once the download is scanned.
    assert!(
        companion::remembered(&conn, "https://e-hentai.org/g/123/abcdef/")
            .unwrap()
            .is_some()
    );
    // And kept with the download itself, for the Downloads view (even after linking).
    let sent = rows[0]
        .sent()
        .expect("the gallery page is kept with the download");
    assert_eq!(
        (sent.pages, sent.tags.clone()),
        (20, vec!["artist:akane".to_string()])
    );
    // Not in the "sent from the browser" list: that is for downloads made in the browser;
    // this one is in the Downloads list. Clearing that list leaves its page alone.
    assert!(companion::waiting(&conn).unwrap().is_empty());
    assert_eq!(companion::forget_waiting(&conn, None).unwrap(), 0);
    assert!(
        companion::remembered(&conn, "https://e-hentai.org/g/123/abcdef/")
            .unwrap()
            .is_some()
    );
    assert_eq!(pandeh_lookup::download::list(&conn).unwrap().len(), 1);
}

#[test]
fn a_signed_in_exhentai_is_searched_instead_of_ehentai() {
    // Order as the user set it, but a signed-in ExHentai stands in for E-Hentai.
    let both: Vec<&'static dyn Provider> = vec![&EHENTAI, &EXHENTAI];
    assert_eq!(pandeh_lookup::search_chain(&both, |_| true), [EX_SITE]);
    assert_eq!(
        pandeh_lookup::search_chain(&both, |p| p.site() != EX_SITE),
        [SITE, EX_SITE]
    );
    let eh_only: Vec<&'static dyn Provider> = vec![&EHENTAI];
    assert_eq!(pandeh_lookup::search_chain(&eh_only, |_| true), [SITE]);

    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    // Queued before the sign-in: E-Hentai first, ExHentai after.
    pandeh_lookup::enqueue(&conn, &[SITE, EX_SITE], &ids[..2], 1).unwrap();
    // One E-Hentai already found nothing for, with no ExHentai to fall back on then.
    pandeh_lookup::enqueue(&conn, &[SITE], &ids[2..3], 1).unwrap();
    conn.execute(
        "UPDATE lookup_queue SET state='none' WHERE gallery_id=?1",
        [ids[2]],
    )
    .unwrap();

    // Signed in: the waiting ones move over, with nothing left to fall back on.
    assert_eq!(
        pandeh_lookup::hand_over_waiting(&conn, SITE, EX_SITE).unwrap(),
        2
    );
    let moved: Vec<(String, String)> = {
        let mut st = conn
            .prepare("SELECT site, then_sites FROM lookup_queue WHERE gallery_id IN (?1, ?2)")
            .unwrap();
        st.query_map(params![ids[0], ids[1]], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(
        moved,
        [
            (EX_SITE.to_string(), String::new()),
            (EX_SITE.to_string(), String::new())
        ]
    );
    // The one E-Hentai did not find can be searched on ExHentai.
    assert_eq!(
        pandeh_lookup::not_found_elsewhere(&conn, SITE, EX_SITE).unwrap(),
        [ids[2]]
    );
    assert_eq!(
        pandeh_lookup::retry_not_found(&conn, SITE, EX_SITE, 2).unwrap(),
        1
    );
    assert!(pandeh_lookup::not_found_elsewhere(&conn, SITE, EX_SITE)
        .unwrap()
        .is_empty());

    // Canceling takes the waiting ones off; the not-found result stays.
    assert_eq!(pandeh_lookup::cancel_waiting(&conn).unwrap(), 3);
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM lookup_queue", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 1);
}

#[test]
fn searches_waiting_on_a_site_turned_off_move_to_the_sites_that_search() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    pandeh_lookup::enqueue(&conn, &[EX_SITE], &ids, 1).unwrap();
    // One was searched on chaika already (nothing found); one is a read of a linked gallery.
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, then_sites, queued_at, updated_at) VALUES (?1, 'pandachaika', 'none', '', 1, 1)", [ids[1]]).unwrap();
    conn.execute(
        "UPDATE lookup_queue SET state='identified' WHERE gallery_id=?1 AND site=?2",
        params![ids[2], EX_SITE],
    )
    .unwrap();

    let chain = ["pandachaika", "hentainexus", "schale"];
    assert_eq!(
        pandeh_lookup::hand_over_from_off(&conn, EX_SITE, &chain).unwrap(),
        2
    );
    let row = |g: i64| -> Vec<(String, String, String)> {
        let mut st = conn.prepare("SELECT site, state, then_sites FROM lookup_queue WHERE gallery_id=?1 ORDER BY site").unwrap();
        st.query_map([g], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    let s = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    // In order, and back to ExHentai if none of them finds it.
    assert_eq!(
        row(ids[0]),
        [s(
            "pandachaika",
            "pending",
            &format!("hentainexus,schale,{EX_SITE}")
        )]
    );
    // Chaika had its turn.
    assert_eq!(
        row(ids[1]),
        [
            s("hentainexus", "pending", &format!("schale,{EX_SITE}")),
            s("pandachaika", "none", "")
        ]
    );
    // A read stays with its site.
    assert_eq!(row(ids[2]), [s(EX_SITE, "identified", "")]);

    // Back on ExHentai after every other site: it waits there, and isn't moved again.
    conn.execute(
        "UPDATE lookup_queue SET state='none' WHERE gallery_id=?1",
        [ids[0]],
    )
    .unwrap();
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, then_sites, queued_at, updated_at) VALUES (?1, ?2, 'pending', '', 1, 1)", params![ids[0], EX_SITE]).unwrap();
    for site in ["hentainexus", "schale"] {
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, then_sites, queued_at, updated_at) VALUES (?1, ?2, 'none', '', 1, 1)", params![ids[0], site]).unwrap();
    }
    assert_eq!(
        pandeh_lookup::hand_over_from_off(&conn, EX_SITE, &chain).unwrap(),
        0
    );
}

#[test]
fn waiting_searches_follow_a_new_site_order() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    pandeh_lookup::enqueue(
        &conn,
        &["pandachaika", "hentainexus", "schale", EX_SITE],
        &ids,
        1,
    )
    .unwrap();
    // One has been tried on Koakuma already: it can't go back there first.
    conn.execute(
        "UPDATE lookup_queue SET site='hentainexus', then_sites=?2 WHERE gallery_id=?1",
        params![ids[1], format!("schale,{EX_SITE}")],
    )
    .unwrap();
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, then_sites, queued_at, updated_at) VALUES (?1, 'schale', 'none', '', 1, 1)", [ids[2]]).unwrap();
    conn.execute("UPDATE lookup_queue SET site='hentainexus', then_sites=?2 WHERE gallery_id=?1 AND site='pandachaika'", params![ids[2], format!("schale,{EX_SITE}")]).unwrap();

    // Koakuma first now, then HentaiNexus, chaika; ExHentai is off.
    let chain = ["schale", "hentainexus", "pandachaika"];
    assert_eq!(pandeh_lookup::reorder_waiting(&conn, &chain).unwrap(), 2);
    let waiting = |g: i64| -> (String, String) {
        conn.query_row(
            "SELECT site, then_sites FROM lookup_queue WHERE gallery_id=?1 AND state='pending'",
            [g],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(
        waiting(ids[0]),
        (
            "schale".to_string(),
            format!("hentainexus,pandachaika,{EX_SITE}")
        )
    );
    assert_eq!(
        waiting(ids[1]),
        ("schale".to_string(), format!("hentainexus,{EX_SITE}"))
    );
    assert_eq!(
        waiting(ids[2]),
        ("hentainexus".to_string(), format!("schale,{EX_SITE}"))
    );
    // Already in order: nothing to do.
    assert_eq!(pandeh_lookup::reorder_waiting(&conn, &chain).unwrap(), 0);
}

#[test]
fn the_lookup_view_lists_shelves_and_can_search_again_or_forget() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    pandeh_lookup::enqueue(&conn, &[EX_SITE], &ids, 1).unwrap();
    conn.execute(
        "UPDATE lookup_queue SET state='none', updated_at=5 WHERE gallery_id=?1",
        [ids[0]],
    )
    .unwrap();
    conn.execute("UPDATE lookup_queue SET state='failed', detail='the site returned no metadata', updated_at=6 WHERE gallery_id=?1", [ids[1]]).unwrap();

    let waiting = pandeh_lookup::entries(&conn, &["pending", "identified"], 100).unwrap();
    assert_eq!(
        waiting.iter().map(|e| e.gallery_id).collect::<Vec<_>>(),
        [ids[2]]
    );
    // Most recently changed first, with the gallery's own name and page count.
    let finished = pandeh_lookup::entries(&conn, &["none", "failed"], 100).unwrap();
    assert_eq!(
        finished.iter().map(|e| e.gallery_id).collect::<Vec<_>>(),
        [ids[1], ids[0]]
    );
    assert_eq!(finished[0].detail, "the site returned no metadata");
    assert!(!finished[0].title.is_empty() && finished[0].pages > 0);

    pandeh_lookup::search_again(&conn, ids[0], EX_SITE, 10).unwrap();
    pandeh_lookup::remove_entry(&conn, ids[1], EX_SITE).unwrap();
    let waiting = pandeh_lookup::entries(&conn, &["pending"], 100).unwrap();
    assert_eq!(
        waiting.iter().map(|e| e.gallery_id).collect::<Vec<_>>(),
        [ids[0], ids[2]]
    );
    assert!(pandeh_lookup::entries(&conn, &["failed"], 100)
        .unwrap()
        .is_empty());
    // Every not-found one at once.
    conn.execute("UPDATE lookup_queue SET state='none'", [])
        .unwrap();
    assert_eq!(pandeh_lookup::search_again_not_found(&conn, 20).unwrap(), 2);
    assert_eq!(
        pandeh_lookup::entries(&conn, &["pending"], 100)
            .unwrap()
            .len(),
        2
    );
    // Not found, then linked by hand: it counts as matched.
    conn.execute("UPDATE lookup_queue SET state='none'", [])
        .unwrap();
    pandeh_lookup::link_by_hand(&conn, ids[0], "https://example.org/gallery/1", false, 30).unwrap();
    let done = pandeh_lookup::entries(&conn, &["done"], 100).unwrap();
    assert_eq!(
        done.iter()
            .map(|e| (e.gallery_id, e.detail.as_str()))
            .collect::<Vec<_>>(),
        [(ids[0], "linked by hand")]
    );
}

#[test]
fn accepted_languages_limit_results_for_names_without_a_language() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    // One folder name with no language in it, one that says [English].
    conn.execute(
        "UPDATE galleries SET folder_name='[Artist] Some Title' WHERE id=?1",
        [ids[0]],
    )
    .unwrap();
    conn.execute(
        "UPDATE galleries SET folder_name='[Artist] Some Title [English]' WHERE id=?1",
        [ids[1]],
    )
    .unwrap();
    let cand = |id: &str, lang: Option<&str>| {
        let tags: Vec<serde_json::Value> = lang
            .map(|l| serde_json::json!(["language", l]))
            .into_iter()
            .collect();
        serde_json::json!({"id": id, "token": "ab", "title": "[Artist] Some Title", "url": format!("https://exhentai.org/g/{id}/ab/"), "score": 0.8,
                           "listing": {"id": id, "title": "[Artist] Some Title", "pages": 10, "tags": tags}})
    };
    let remote = serde_json::json!({"candidates": [cand("1", Some("english")), cand("2", Some("chinese")), cand("3", None)]}).to_string();
    for g in &ids {
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, remote, confidence, queued_at, updated_at) VALUES (?1, ?2, 'review', ?3, 0.6, 1, 1)", params![g, EX_SITE, remote]).unwrap();
    }
    let shown = |conn: &Connection, g: i64| -> Vec<String> {
        pandeh_lookup::reviews(conn)
            .unwrap()
            .into_iter()
            .find(|r| r.gallery_id == g)
            .map(|r| r.candidates.into_iter().map(|c| c.id).collect())
            .unwrap_or_default()
    };
    // Nothing ticked: any language for the unnamed one; the [English] one only ever English.
    assert_eq!(shown(&conn, ids[0]), ["1", "2", "3"]);
    assert_eq!(shown(&conn, ids[1]), ["1", "3"]);
    // English and Japanese accepted: the untagged result counts as Japanese.
    pandeh_lookup::set_accepted_languages(&conn, &["english".into(), "japanese".into()]).unwrap();
    assert_eq!(shown(&conn, ids[0]), ["1", "3"]);
    pandeh_lookup::set_accepted_languages(&conn, &["english".into()]).unwrap();
    assert_eq!(shown(&conn, ids[0]), ["1"]);
    assert_eq!(pandeh_lookup::accepted_languages(&conn), ["english"]);
}

#[test]
fn shortened_names_still_rank_their_gallery_high() {
    let site = "[Ogawa Shun] Yasashii Niwa no Tsukurikata Part 3 | How to Grow a Gentle Garden Part 3 (Comic Sora BEAST 2024-08) [English] [Digital]";
    // The romaji cut out to fit the name: the English half alone counts as the title.
    let english = pandeh_lookup::title_score(
        "[Ogawa Shun] How to Grow a Gentle Garden Part 3 [English]",
        site,
    );
    assert!(english >= 0.95, "{english}");
    // Or the English half cut instead.
    let romaji =
        pandeh_lookup::title_score("[Ogawa Shun] Yasashii Niwa no Tsukurikata Part 3", site);
    assert!(romaji >= 0.95, "{romaji}");
    // Another chapter is not it.
    let other = pandeh_lookup::title_score(
        "[Ogawa Shun] How to Grow a Gentle Garden Part 2 [English]",
        site,
    );
    assert!(other < english - 0.05, "{other} vs {english}");

    // No "|": words cut from the middle still find every remaining word in order. High, but left for review.
    let long = "[Studio Kaede (Kaede Momiji)] Tonari no Onee-san ga Itsumo Yasashi Sugite Komatte Imasu tte Hontou desu ka 2 Is it true that the lady next door is always far too kind 2 [English]";
    let cut = pandeh_lookup::title_score("[Studio Kaede (Kaede Momiji)] Tonari no Onee-san Is it true that the lady next door is always far too kind 2 [English]", long);
    assert!((0.75..0.85).contains(&cut), "{cut}");
    // ...and the last word may be cut off halfway.
    let half = pandeh_lookup::title_score(
        "[Studio Kaede] Tonari no Onee-san ga Itsumo Yasashi Sugite Koma",
        long,
    );
    assert!(half >= 0.75, "{half}");
    // A short title does not match everything that contains it.
    assert!(pandeh_lookup::title_score("[A] Love", "[B] Love and Peace Forever") < 0.75);
}

#[test]
fn the_browser_hears_what_the_library_has_and_duplicate_downloads_wait() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 1);
    // In the library, linked on E-Hentai.
    db::add_source(&conn, ids[0], "https://e-hentai.org/g/500/abcdef/", SITE).unwrap();
    pandeh_core::db::set_setting(
        &conn,
        "download_dir",
        &tmp.path().join("downloads").to_string_lossy(),
    )
    .unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let post = |p: &str, body: serde_json::Value| {
        let (status, reply) = http(port, "POST", p, &key, &body.to_string());
        assert_eq!(status, 200, "{reply}");
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()
    };

    // The same gallery number on ExHentai is the same gallery.
    let v = post(
        "/api/status",
        serde_json::json!({"url": "https://exhentai.org/g/500/abcdef/", "parent": ""}),
    );
    assert_eq!(v["known"], "have");
    // With the gallery to open in PandEH when the status line is clicked.
    assert_eq!(v["id"], ids[0]);
    // A newer version: its parent is the one here.
    let v = post(
        "/api/status",
        serde_json::json!({"url": "https://e-hentai.org/g/600/123abc/", "parent": "https://e-hentai.org/g/500/abcdef/"}),
    );
    assert_eq!(v["known"], "older");
    assert_eq!(v["id"], ids[0]);
    assert!(v["text"].as_str().unwrap().contains("newer version"));
    let v = post(
        "/api/status",
        serde_json::json!({"url": "https://e-hentai.org/g/700/aaa/", "parent": ""}),
    );
    assert!(v["known"].is_null());

    // Downloading the one already here waits for the user; the newer version goes ahead, noted.
    let gallery = |gid: u32, parent: &str| serde_json::json!({"url": format!("https://e-hentai.org/g/{gid}/abcdef/"), "title": "[A] Title", "pages": 10, "tags": [], "parent": parent});
    let v = post(
        "/api/download",
        serde_json::json!({"archive_url": "https://x.hath.network/archive/500/k/a/0?start=1", "gallery": gallery(500, "")}),
    );
    assert_eq!(v["status"], "held");
    let v = post(
        "/api/download",
        serde_json::json!({"archive_url": "https://x.hath.network/archive/600/k/a/0?start=1", "gallery": gallery(600, "https://e-hentai.org/g/500/abcdef/")}),
    );
    assert_eq!(v["status"], "queued");
    // Without the gallery page, the archive link's gallery number still tells.
    let v = post(
        "/api/download",
        serde_json::json!({"archive_url": "https://x.hath.network/archive/500/k/b/0?start=1", "name": "Title"}),
    );
    assert_eq!(v["status"], "held");
    let rows = pandeh_lookup::download::list(&conn).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.state.as_str()).collect::<Vec<_>>(),
        ["paused", "queued", "paused"]
    );
    assert!(rows[0].note.starts_with("Already in your library"));
    assert!(rows[1].note.contains("newer version"));
}

#[test]
fn an_idle_connection_does_not_hold_up_the_install_page() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    db::open(&path).unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    // Chromium opens connections ahead of time that send nothing.
    let _idle = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let _idle2 = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let start = std::time::Instant::now();
    let (status, body) = http(port, "GET", &format!("/pandeh.user.js?key={key}"), "", "");
    assert_eq!(status, 200);
    assert!(body.contains("==UserScript=="));
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "took {:?}",
        start.elapsed()
    );
}

#[test]
fn the_favorites_can_be_searched_first_or_only() {
    use pandeh_lookup::SearchIn;
    let cookie = "ipb_member_id=1; ipb_pass_hash=x";
    let never = AtomicBool::new(false);
    for scope in [SearchIn::FavoritesFirst, SearchIn::FavoritesOnly] {
        let clock = FakeClock(Cell::new(1_700_000_000_000));
        let site = FakeSite::new(&clock);
        *site.favorites.borrow_mut() = vec![1];
        let conn = db::open_in_memory().unwrap();
        pandeh_lookup::set_search_in(&conn, scope).unwrap();
        let ids = library(&conn, 2);
        pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
        pandeh_lookup::run(
            &conn,
            &EHENTAI,
            &site,
            &clock,
            &Settings::default(),
            Some(cookie),
            &never,
        )
        .unwrap();
        let urls = site.urls.borrow().clone();
        // Searches of the favorites (not the list itself: that is read only for notes).
        let favs = urls
            .iter()
            .filter(|u| u.contains("/favorites.php?") && u.contains("f_search"))
            .count();
        let lists = urls
            .iter()
            .filter(|u| u.contains("/favorites.php?") && !u.contains("f_search"))
            .count();
        assert_eq!(
            lists, 0,
            "the favorites list itself is only read for notes: {urls:#?}"
        );
        let whole = urls.len() - favs - lists;
        let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
        if scope == SearchIn::FavoritesFirst {
            // Gallery 1 from the favorites in one search; gallery 2 not there, so the whole site next.
            assert_eq!((favs, whole), (2, 1), "{urls:#?}");
            assert_eq!(s.done + s.review, 2, "{s:?}");
        } else {
            // Favorites only: gallery 2 is not found, and the whole site is never searched.
            assert_eq!((favs, whole), (2, 0), "{urls:#?}");
            assert_eq!(s.none, 1, "{s:?}");
        }
        let linked: Option<String> = conn
            .query_row(
                "SELECT source_url FROM galleries WHERE id=?1",
                [ids[0]],
                |r| r.get(0),
            )
            .unwrap();
        assert!(linked.is_some_and(|u| u.contains("/g/1/")) || s.review > 0);
    }
    // Without a sign-in there are no favorites: the whole site straight away.
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    pandeh_lookup::set_search_in(&conn, SearchIn::FavoritesOnly).unwrap();
    let ids = library(&conn, 1);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(site
        .urls
        .borrow()
        .iter()
        .all(|u| !u.contains("/favorites.php?")));
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().done, 1);
}

#[test]
fn the_update_check_finds_the_newest_version_and_its_link() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    *site.newer.borrow_mut() = vec![(5, 9)];
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    db::add_source(&conn, ids[0], "https://e-hentai.org/g/5/abc5/", SITE).unwrap();
    db::add_source(&conn, ids[1], "https://e-hentai.org/g/6/abc6/", SITE).unwrap();
    // Something waiting in the lookup: the check stays out of its way.
    conn.execute(
        "INSERT INTO lookup_queue(gallery_id, site, queued_at, updated_at) VALUES (?1, ?2, 1, 1)",
        params![ids[1], SITE],
    )
    .unwrap();
    assert_eq!(
        pandeh_lookup::queue_update_checks(&conn, clock.now_ms(), 25).unwrap(),
        0
    );
    pandeh_lookup::cancel_waiting(&conn).unwrap();

    assert_eq!(
        pandeh_lookup::queue_update_checks(&conn, clock.now_ms(), 25).unwrap(),
        2
    );
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    // One metadata request for both; no searches.
    assert_eq!(site.log.borrow().iter().filter(|l| l.1 == "api").count(), 1);
    assert_eq!(
        site.log.borrow().iter().filter(|l| l.1 == "search").count(),
        0
    );
    // Gallery 5 has a newer version (9), with the link to it; gallery 6 is the newest.
    assert!(
        pandeh_core::internal::has(&conn, ids[0], pandeh_core::internal::NEWER_VERSION).unwrap()
    );
    assert!(
        !pandeh_core::internal::has(&conn, ids[1], pandeh_core::internal::NEWER_VERSION).unwrap()
    );
    let place = pandeh_core::chain::place(&conn, ids[0]).unwrap().unwrap();
    assert_eq!(
        place.newest_on_site.as_deref(),
        Some("https://e-hentai.org/g/9/fff111/")
    );
    // Checked now: not again for a week.
    assert_eq!(
        pandeh_lookup::queue_update_checks(&conn, clock.now_ms() + 1000, 25).unwrap(),
        0
    );
}

#[test]
fn an_artist_tag_spelled_differently_does_not_hold_a_perfect_match_back() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    let rows = [
        // The site's tag romanizes the artist differently from its own title (and the folder name).
        (ids[0], "[Kawasemi] Natsukaze no Kyoukai   The Summer Wind Border [English] {Quillfern} [Digital]", "[Kawasemi] Natsukaze no Kyoukai | The Summer Wind Border [English] {Quillfern} [Digital]", "kwsmi"),
        // The same name without its space.
        (ids[1], "[Maxwell Quinn] Lyra Vance (Star Chronicle)", "[Maxwell Quinn] Lyra Vance (Star Chronicle)", "maxwellquinn"),
    ];
    for (g, folder, title, artist) in rows {
        conn.execute(
            "UPDATE galleries SET folder_name=?2, page_count=24 WHERE id=?1",
            params![g, folder],
        )
        .unwrap();
        let remote = serde_json::json!({"candidates": [{"id": "1", "token": "ab", "title": title, "url": format!("https://exhentai.org/g/{g}/ab/"), "score": 0.7,
            "listing": {"id": "1", "title": title, "pages": 24, "tags": [["artist", artist], ["language", "english"]]}}]});
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, remote, confidence, queued_at, updated_at) VALUES (?1, ?2, 'review', ?3, 0.7, 1, 1)", params![g, EX_SITE, remote.to_string()]).unwrap();
    }
    // Re-checked with the current matching: both clear the line and are matched.
    assert_eq!(
        pandeh_lookup::rescore_reviews(&conn, Settings::default().accept_threshold, 5)
            .unwrap()
            .accepted,
        2
    );
    assert_eq!(pandeh_lookup::status(&conn, &EXHENTAI).unwrap().done, 2);
    // A really different artist still costs: it stays for review.
    assert!(
        pandeh_lookup::Bracketed::of("[Someone] T")
            .agreement(&pandeh_lookup::Bracketed::of("[Other Person] T"))
            < 0.8
    );
}

#[test]
fn a_request_rate_ban_is_said_in_a_few_words_with_when_it_ends() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.ban_at.set(Some(3));
    // ExHentai's notice of 2026-11-26, word for word.
    *site.ban_body.borrow_mut() = "This IP address has been temporarily banned due to an excessive request rate. This probably means you are using automated mirroring/harvesting software or share the IP address with someone who does. The ban expires in 4 minutes and 46 seconds".into();
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 10);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    let end = pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let now = clock.now_ms();
    // Ends a minute after the notice says, to the minute.
    let (at, ends) = (
        &pandeh_core::log::stamp(now)[..16],
        &pandeh_core::log::stamp(now + 286_000 + 60_000)[..16],
    );
    let want = format!("The site banned this IP address for too many requests. (Stopped at {at} after 3 requests in 0 min, 20 s apart; the ban ends at {ends}.)");
    assert!(matches!(&end, Step::Halted(msg) if *msg == want), "{end:?}");
    // A notice PandEH does not know is passed on as the site wrote it.
    assert_eq!(
        pandeh_lookup::ehentai::known_ban("You have exceeded your image viewing limits."),
        None
    );
}

#[test]
fn a_ban_counts_only_the_run_since_the_last_long_break() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.ban_at.set(Some(3));
    let conn = db::open_in_memory().unwrap();
    let key = format!("lookup_run:{}", EHENTAI.pace_key());
    // Three days ago, 5,000 requests that ended an hour ago (the app closed, the daily
    // cap): a break, so none of them count.
    let now = clock.now_ms();
    db::set_setting(
        &conn,
        &key,
        &format!("{} 5000 {}", now - 3 * 86_400_000, now - 3_600_000),
    )
    .unwrap();
    let ids = library(&conn, 10);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, now).unwrap();
    let never = AtomicBool::new(false);
    let end = pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(
        matches!(&end, Step::Halted(msg) if msg.contains(" after 3 requests in 0 min, ")),
        "{end:?}"
    );

    // An entry from before the last request was kept counts as a break too; a short one
    // (a rest between requests) does not.
    let conn = db::open_in_memory().unwrap();
    let now = clock.now_ms();
    db::set_setting(
        &conn,
        &key,
        &format!("{} 400 {}", now - 2 * 3_600_000, now - 5 * 60_000),
    )
    .unwrap();
    let ids = library(&conn, 10);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, now).unwrap();
    let site = FakeSite::new(&clock);
    site.ban_at.set(Some(3));
    let end = pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(
        matches!(&end, Step::Halted(msg) if msg.contains(" after 403 requests in 2 h ")),
        "{end:?}"
    );
}

#[test]
fn long_runs_rest_and_a_ban_notice_says_when_it_ends() {
    // The ban notice's own length.
    let msg = "This IP address has been temporarily banned due to an excessive request rate. The ban expires in 5 minutes and 0 seconds";
    assert_eq!(pandeh_lookup::ban_seconds(msg), Some(300));
    assert_eq!(
        pandeh_lookup::ban_seconds("The ban expires in 1 day, 2 hours, 3 minutes and 4 seconds"),
        Some(86_400 + 7_200 + 180 + 4)
    );
    assert_eq!(
        pandeh_lookup::ban_seconds("Your IP address has been temporarily banned"),
        None
    );

    // A rest after every REST_EVERY requests in a row.
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 100);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let settings = Settings::default();
    let (mut requests, mut rests) = (0, 0);
    for _ in 0..400 {
        match pandeh_lookup::step(&conn, &EHENTAI, &site, &clock, &settings, None).unwrap() {
            Step::Wait(ms) => {
                if ms > settings.search_interval_ms * 2 {
                    rests += 1;
                    assert!(
                        ms >= pandeh_lookup::REST_MS - settings.search_interval_ms,
                        "{ms}"
                    );
                }
                clock.sleep_ms(ms);
            }
            Step::Searched | Step::Fetched(_) => requests += 1,
            Step::Idle => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(
        rests,
        requests / pandeh_lookup::REST_EVERY as usize,
        "{requests} requests"
    );
    // No two requests closer than the pace.
    let times: Vec<i64> = site.log.borrow().iter().map(|r| r.0).collect();
    assert!(times
        .windows(2)
        .all(|w| w[1] - w[0] >= settings.api_interval_ms));
}

#[test]
fn an_older_copy_is_matched_to_its_own_version_by_reading_back_the_versions() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    // Gallery 1's copy here has 11 pages; the site's search shows its newest version (23 pages),
    // whose parent has 17, whose parent has 11: that one is this copy.
    let p = remote_pages(1);
    *site.versions_of.borrow_mut() = vec![
        (1, p + 12, Some(900_001)),
        (900_001, p + 6, Some(900_002)),
        (900_002, p, None),
        // Gallery 2: the site's versions have 30 and 25 pages; none has this copy's.
        (2, 30, Some(900_011)),
        (900_011, 25, None),
    ];
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();

    // Linked to the version it is, not the newest; and marked: the site has newer.
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url.as_deref(), Some("https://e-hentai.org/g/900002/dbba2/"));
    assert!(
        pandeh_core::internal::has(&conn, ids[0], pandeh_core::internal::AUTO_MATCHED).unwrap()
    );
    // No searches for the versions: metadata requests only.
    assert_eq!(
        site.log.borrow().iter().filter(|l| l.1 == "search").count(),
        2
    );
    // Gallery 2 waits for review, saying which versions there are.
    let reviews = pandeh_lookup::reviews(&conn).unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(
        (reviews[0].gallery_id, reviews[0].versions.clone()),
        (ids[1], vec![30, 25])
    );
}

#[test]
fn a_long_chain_of_versions_is_read_back_past_ten() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 1);
    // An artist's collection updated 15 times, a page or two each: this copy is the first version.
    let p = remote_pages(1);
    let mut chain = vec![(1, p + 15, Some(950_001))];
    for i in 1..15 {
        chain.push((950_000 + i, p + 15 - i, Some(950_001 + i)));
    }
    chain.push((950_015, p, None));
    *site.versions_of.borrow_mut() = chain;
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        url.as_deref(),
        Some(format!("https://e-hentai.org/g/950015/{:x}/", 950_015).as_str())
    );
}

#[test]
fn a_pick_with_more_pages_is_linked_as_the_version_this_copy_is() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    // Both titles too unlike the site's for the lookup to read versions on its own.
    for (i, g) in ids.iter().enumerate() {
        conn.execute(
            "UPDATE galleries SET folder_name=?2, page_count=9 WHERE id=?1",
            params![g, format!("Story {} different words", i + 1)],
        )
        .unwrap();
    }
    // Gallery 1: the newest has 15 pages, its parent 9 (this copy). Gallery 2: no version has 9.
    *site.versions_of.borrow_mut() = vec![
        (1, 15, Some(960_001)),
        (960_001, 9, None),
        (2, 15, Some(960_011)),
        (960_011, 12, None),
    ];
    let never = AtomicBool::new(false);
    for (g, gid) in ids.iter().zip([1, 2]) {
        conn.execute(
            "INSERT INTO lookup_queue(gallery_id, site, state, remote, confidence, attempts, detail, queued_at, updated_at) VALUES (?1, ?2, 'review', ?3, 0.5, 0, '', 0, 0)",
            params![g, SITE, serde_json::json!({"candidates": [{"id": gid.to_string(), "token": "abc", "title": remote_title(gid), "url": format!("https://e-hentai.org/g/{gid}/abc{gid}/"), "score": 0.5}]}).to_string()],
        )
        .unwrap();
    }
    for r in pandeh_lookup::reviews(&conn).unwrap() {
        pandeh_lookup::accept(&conn, &r, 0, clock.now_ms()).unwrap();
    }
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let url = |g: i64| {
        conn.query_row("SELECT source_url FROM galleries WHERE id=?1", [g], |r| {
            r.get::<_, Option<String>>(0)
        })
        .unwrap()
    };
    // The older version it is, so the newer one shows as its newer version.
    assert_eq!(
        url(ids[0]).as_deref(),
        Some(format!("https://e-hentai.org/g/960001/{:x}/", 960_001).as_str())
    );
    // No version has its pages: the one picked.
    assert_eq!(
        url(ids[1]).as_deref(),
        Some("https://e-hentai.org/g/2/abc2/")
    );
    // Picked, not matched by the lookup.
    assert!(
        !pandeh_core::internal::has(&conn, ids[0], pandeh_core::internal::AUTO_MATCHED).unwrap()
    );
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().review, 0);
}

#[test]
fn pages_lost_here_count_in_and_are_not_taken_for_an_older_version() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 1);
    // The site's gallery (11 pages) has a 10-page parent; this copy lost page 4 of 11.
    let p = remote_pages(1);
    *site.versions_of.borrow_mut() = vec![(1, p, Some(970_001)), (970_001, p - 1, None)];
    conn.execute(
        "UPDATE galleries SET page_count=?2 WHERE id=?1",
        params![ids[0], p - 1],
    )
    .unwrap();
    for n in (1..=p).filter(|n| *n != 4) {
        conn.execute("INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, ?2, ?3, 1, 0)", params![ids[0], n - 1, format!("{n:03}.jpg")]).unwrap();
    }
    assert_eq!(pandeh_lookup::missing_here(&conn, ids[0]), vec![4]);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    // Not linked to the 10-page parent: it waits for review, saying which page is missing.
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        url.as_deref() != Some(format!("https://e-hentai.org/g/970001/{:x}/", 970_001).as_str()),
        "{url:?}"
    );
    let reviews = pandeh_lookup::reviews(&conn).unwrap();
    assert_eq!(
        reviews.len(),
        1,
        "{:?}",
        pandeh_lookup::status(&conn, &EHENTAI).unwrap()
    );
    assert_eq!(
        (reviews[0].missing.clone(), reviews[0].versions.clone()),
        (vec![4], vec![])
    );
}

#[test]
fn reviews_that_stopped_at_the_old_limit_are_read_back_further() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    let seen = |last: i64| serde_json::json!((0..11).map(|i| last + 10 - i).collect::<Vec<i64>>());
    // Gallery 1 stopped 11 versions back, still above its pages; gallery 2's last version had fewer.
    for (g, last) in ids.iter().zip([remote_pages(1) + 3, 1]) {
        let remote = serde_json::json!({"candidates": [{"id": "1", "token": "abc1", "title": remote_title(1), "url": "https://e-hentai.org/g/1/abc1/", "score": 0.95}], "versions": seen(last)});
        conn.execute(
            "INSERT INTO lookup_queue(gallery_id, site, state, remote, confidence, attempts, detail, queued_at, updated_at) VALUES (?1, ?2, 'review', ?3, 0.5, 0, '', 0, 0)",
            params![g, SITE, remote.to_string()],
        )
        .unwrap();
    }
    let r = pandeh_lookup::rescore_reviews(&conn, 0.99, clock.now_ms()).unwrap();
    assert_eq!(r.to_versions, 1);
    let state = |g: i64| {
        conn.query_row(
            "SELECT state FROM lookup_queue WHERE gallery_id=?1",
            [g],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
    };
    assert_eq!(
        (state(ids[0]).as_str(), state(ids[1]).as_str()),
        ("identified", "review")
    );
}

#[test]
fn page_numbers_missing_from_a_run() {
    let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        pandeh_lookup::missing_numbers(&names(&["01.jpg", "02.jpg", "04.png", "05.jpg"])),
        vec![3]
    );
    assert_eq!(
        pandeh_lookup::missing_numbers(&names(&[
            "sub/page_007.jpg",
            "sub/page_008.jpg",
            "sub/page_010.jpg",
            "sub/page_011.jpg"
        ])),
        vec![9]
    );
    // Complete, unnumbered, repeated or scattered numbers say nothing.
    assert!(pandeh_lookup::missing_numbers(&names(&["1.jpg", "2.jpg", "3.jpg"])).is_empty());
    assert!(pandeh_lookup::missing_numbers(&names(&["a.jpg", "2.jpg", "3.jpg"])).is_empty());
    assert!(pandeh_lookup::missing_numbers(&names(&["1.jpg", "1.png", "3.jpg"])).is_empty());
    assert!(pandeh_lookup::missing_numbers(&names(&[
        "20240101.jpg",
        "20240315.jpg",
        "20240701.jpg"
    ]))
    .is_empty());
}

#[test]
fn statistics_count_what_the_lookup_decided_and_what_review_made_of_it() {
    use pandeh_core::lookup_stats::{self as stats, Cases, Filter};
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    // 1 and 2: incomplete downloads, so reviewed; 3: matches nothing; 4: matched on its own.
    conn.execute(
        "UPDATE galleries SET page_count=5 WHERE id IN (?1, ?2)",
        [ids[0], ids[1]],
    )
    .unwrap();
    conn.execute(
        "UPDATE galleries SET folder_name='Completely unrelated name' WHERE id=?1",
        [ids[2]],
    )
    .unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let all = Filter::default();
    let s = stats::stats(&conn, &all).unwrap();
    assert_eq!(
        (s.searched, s.auto, s.review, s.none, s.failed),
        (4, 1, 2, 1, 0),
        "{s:?}"
    );
    assert_eq!(s.auto_rate(), Some(0.25));

    // Review: the top pick was right for one; the other is "none of these".
    let reviews = pandeh_lookup::reviews(&conn).unwrap();
    let first = reviews.iter().find(|r| r.gallery_id == ids[0]).unwrap();
    let confidence = first.confidence;
    pandeh_lookup::accept(&conn, first, 0, clock.now_ms()).unwrap();
    let second = reviews.iter().find(|r| r.gallery_id == ids[1]).unwrap();
    pandeh_lookup::reject(&conn, second.gallery_id, &second.site, clock.now_ms()).unwrap();
    let s = stats::stats(&conn, &all).unwrap();
    assert_eq!(
        (s.reviewed, s.top_right, s.none_of_these),
        (2, 1, 1),
        "{s:?}"
    );
    assert_eq!(s.top_rate(), Some(0.5));
    // The lookup's own outcome for a reviewed gallery stays "review", not the user's "none of these".
    assert_eq!((s.review, s.none), (2, 1));
    // Thresholds: at the right one's confidence, one right; above it, nothing.
    let at = |t: f64| {
        s.thresholds
            .iter()
            .find(|a| (a.threshold - t).abs() < 1e-9)
            .copied()
            .unwrap()
    };
    assert!(confidence >= 0.5);
    assert_eq!(at(0.5).right, 1);
    assert_eq!(at(0.95).right, 0);
    // The case worth looking at: right, but not sure enough.
    let missed = stats::cases(&conn, &all, Cases::Missed, 10).unwrap();
    assert_eq!(missed.len(), 1);
    assert_eq!(
        (
            missed[0].gallery_id,
            missed[0].local_pages,
            missed[0].remote_pages
        ),
        (ids[0], 5, 11)
    );
    assert!(
        missed[0].remote_title.contains("Story number 1 "),
        "{}",
        missed[0].remote_title
    );

    // The automatic match taken back counts against it.
    let url: String = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[3]],
            |r| r.get(0),
        )
        .unwrap();
    db::remove_source(&conn, ids[3], &url).unwrap();
    let s = stats::stats(&conn, &all).unwrap();
    assert_eq!((s.undone, s.undone_rate()), (1, Some(1.0)));
    assert_eq!(
        stats::cases(&conn, &all, Cases::Wrong, 10).unwrap()[0].gallery_id,
        ids[3]
    );
    // Filters: this matcher, and a later one with nothing yet.
    assert_eq!(
        stats::stats(
            &conn,
            &Filter {
                matcher: Some(pandeh_lookup::MATCHER),
                ..all.clone()
            }
        )
        .unwrap()
        .searched,
        4
    );
    assert_eq!(
        stats::stats(
            &conn,
            &Filter {
                matcher: Some(pandeh_lookup::MATCHER + 1),
                ..all.clone()
            }
        )
        .unwrap()
        .searched,
        0
    );
    assert_eq!(stats::matchers(&conn).unwrap()[0].0, pandeh_lookup::MATCHER);
    let csv = std::env::temp_dir().join(format!("peh-stats-{}.csv", std::process::id()));
    assert!(stats::export_csv(&conn, &csv).unwrap() >= 7);
    assert!(std::fs::read_to_string(&csv)
        .unwrap()
        .starts_with("at,gallery_id,site,kind"));
    let _ = std::fs::remove_file(csv);
}

#[test]
fn favorites_are_read_from_the_results_and_lift_a_close_title() {
    use pandeh_lookup::{ehentai, favorite_boost};
    // The site draws a favorite's date in its category's color; others plainly.
    let plain = extended_row("e-hentai.org", 11, &remote_title(11), 12);
    let fav = extended_row("e-hentai.org", 12, &remote_title(12), 12)
        .replace(r#"<div id="posted_12">"#, r#"<div style="border-color:#000;background-color:rgba(0,0,0,.1)" onclick="popUp('https://exhentai.org/gallerypopups.php?gid=12&amp;t=abc&amp;act=addfav',675,415)" id="posted_12" title="Downloaded">"#);
    let page = format!("<table>{plain}{fav}</table>");
    let found = ehentai::parse_search(&page, "https://e-hentai.org/").unwrap();
    assert_eq!(
        found
            .iter()
            .map(|c| (c.id.as_str(), c.favorite))
            .collect::<Vec<_>>(),
        [("11", false), ("12", true)]
    );

    // A close title in the favorites, same pages: lifted past the 85% line.
    assert!((favorite_boost(0.75, 0.75, true, true) - 0.875).abs() < 1e-9);
    // Not a favorite, a title too far off, or more pages on the site (a newer version): unchanged.
    assert_eq!(favorite_boost(0.75, 0.75, false, true), 0.75);
    assert_eq!(favorite_boost(0.5, 0.5, true, true), 0.5);
    assert_eq!(favorite_boost(0.76, 0.95, true, false), 0.76);
}

#[test]
fn an_unsure_gallery_gets_a_cover_check_that_adds_weight_but_is_no_proof() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.extended.set(true);
    let conn = db::open_in_memory().unwrap();
    let dir = std::env::temp_dir().join(format!("peh-cover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = db::add_root(
        &conn,
        "library",
        dir.to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    // 1: a title just short of sure, and the site's cover: tipped over.
    // 2: the site's exact title: sure without asking about the cover.
    // 3: a title only half alike, though the cover matches: still for review.
    let names = [
        "[Circle 1] Story number 1 of the title".to_string(),
        remote_title(2),
        "[Circle 3] Story number 3 a different subtitle entirely".to_string(),
    ];
    let mut ids = Vec::new();
    for (n, folder) in names.iter().enumerate() {
        let i = n as i64 + 1;
        let rel = format!("g{i}");
        std::fs::create_dir_all(dir.join(&rel)).unwrap();
        std::fs::write(dir.join(&rel).join("001.jpg"), format!("cover {i}")).unwrap();
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?3, ?3, ?2, ?4, 0, 0, ?5)",
            params![root, rel, folder, remote_pages(i), i],
        )
        .unwrap();
        let g = conn.last_insert_rowid();
        conn.execute("INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, 0, '001.jpg', 7, 0)", [g]).unwrap();
        ids.push(g);
        site.covers.borrow_mut().push((
            pandeh_core::filehash::sha1_hex(format!("cover {i}").as_bytes()),
            i,
        ));
    }
    // Gallery 3 is a favorite, as the favorites list said (results pages fetched here do not mark them).
    pandeh_lookup::note_favorites(&conn, &[3], 1).unwrap();
    let sha1 = pandeh_core::filehash::sha1_hex(b"cover 1");
    assert_eq!(
        pandeh_core::filehash::cover_sha1(&conn, ids[0])
            .unwrap()
            .as_deref(),
        Some(sha1.as_str())
    );

    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let state = |g: i64| {
        conn.query_row(
            "SELECT state, confidence FROM lookup_queue WHERE gallery_id=?1",
            [g],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(state(ids[0]).0, "done", "{:?}", state(ids[0]));
    assert_eq!(state(ids[1]).0, "done");
    assert_eq!(state(ids[2]).0, "review", "{:?}", state(ids[2]));
    // Titles first; the cover asked about only for the two the titles left unsure.
    let urls = site.urls.borrow();
    let covers: Vec<&String> = urls.iter().filter(|u| u.contains("f_shash=")).collect();
    assert_eq!(covers.len(), 2, "{urls:?}");
    assert!(
        covers[0].contains(&format!("f_shash={sha1}&fs_similar=on&fs_covers=on")),
        "{}",
        covers[0]
    );
    assert!(
        urls[0].contains("f_search="),
        "the title search comes first: {}",
        urls[0]
    );
    assert_eq!(urls.iter().filter(|u| u.contains("f_search=")).count(), 3);
    drop(urls);
    // The review shows which candidate the cover search vouched for.
    let r = pandeh_lookup::reviews(&conn).unwrap().remove(0);
    assert!(r.candidates[0].cover_match);
    assert!(
        r.candidates[0].favorite,
        "a gallery in the favorites list is marked as one"
    );

    // Weight, not proof.
    assert!((pandeh_lookup::cover_boost(0.8, 0.8, true, true) - 0.87).abs() < 1e-9);
    assert_eq!(pandeh_lookup::cover_boost(0.5, 0.5, true, true), 0.5);
    assert_eq!(pandeh_lookup::cover_boost(0.72, 0.9, true, false), 0.72);
    // Turned off: titles only.
    pandeh_lookup::set_cover_search(&conn, false).unwrap();
    assert!(!pandeh_lookup::cover_search(&conn));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn favorites_are_read_from_saved_site_pages() {
    // The user's own saved pages, kept out of the repository: checked when present.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../References");
    let Ok(search) = std::fs::read_to_string(dir.join("exh outerHTML search menu.html")) else {
        return;
    };
    let found = pandeh_lookup::ehentai::parse_search(&search, "https://exhentai.org/").unwrap();
    // Your own saved pages: checked by their shape, so none of your favorites are written here.
    assert!(found.iter().any(|c| c.favorite), "favorites marked");
    assert!(found.iter().any(|c| !c.favorite), "and the rest not");
    assert!(
        found.iter().all(|c| c.listing.is_some()),
        "page counts and tags read from every result"
    );
    // The favorites page: every gallery on it is one.
    if let Ok(favs) = std::fs::read_to_string(dir.join("exh outerhtml favorite screen.html")) {
        let found = pandeh_lookup::ehentai::parse_search(&favs, "https://exhentai.org/").unwrap();
        assert!(
            !found.is_empty() && found.iter().all(|c| c.favorite),
            "{}",
            found.len()
        );
    }
}

#[test]
fn a_saved_gallery_page_lists_its_pages_with_image_keys_and_file_names() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../References");
    let Ok(html) = std::fs::read_to_string(dir.join("exh outerhtml gallery.html")) else {
        return;
    };
    let g = pandeh_lookup::ehentai::parse_gallery_pages(&html, None).unwrap();
    // Checked by its shape: what the gallery holds isn't written here.
    assert!(!g.pages.is_empty() && g.total >= g.pages.len() as i64);
    for (i, p) in g.pages.iter().enumerate() {
        assert_eq!(p.page, g.pages[0].page + i as i64);
        assert!(
            p.code.len() == 10 && p.code.bytes().all(|b| b.is_ascii_hexdigit()),
            "{}",
            p.code
        );
        assert!(p.name.contains('.'), "{}", p.name);
    }
}

#[test]
fn a_gallery_is_compared_page_by_page_through_the_queue() {
    use pandeh_lookup::compare::{self, Status};
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let dir = std::env::temp_dir().join(format!("peh-compare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("g")).unwrap();
    let root = db::add_root(
        &conn,
        "library",
        dir.to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 'g', 'Some gallery', 'Some gallery', 'fp', 3, 0, 0, 0)",
        [root],
    )
    .unwrap();
    let g = conn.last_insert_rowid();
    // Here: two of the site's files as they are, one of them re-saved (same name), and a credits page.
    let files = [
        ("01.jpg", "page one"),
        ("02.jpg", "page two, re-saved"),
        ("zz_credits.png", "credits"),
    ];
    for (i, (name, body)) in files.iter().enumerate() {
        std::fs::write(dir.join("g").join(name), body).unwrap();
        conn.execute("INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, ?2, ?3, 1, 0)", params![g, i as i64, name]).unwrap();
    }
    let key = |b: &str| pandeh_core::filehash::sha1_hex(b.as_bytes())[..10].to_string();
    // There: page one as is, page two in its original form, and a page added since.
    site.lists.borrow_mut().push((
        5,
        vec![
            (key("page one"), "01.jpg".into()),
            (key("page two"), "02.jpg".into()),
            (key("page three"), "03.jpg".into()),
        ],
    ));

    let url = "https://e-hentai.org/g/5/abc5/";
    assert!(compare::queue(&conn, g, url, clock.now_ms()).unwrap());
    assert_eq!(
        compare::status(&conn, g, url).unwrap(),
        Some(Status::Reading { read: 0, total: 0 })
    );
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    // Two pages of the list, read one request at a time at the lookup's pace.
    let lists: Vec<String> = site
        .urls
        .borrow()
        .iter()
        .filter(|u| u.contains("/g/5/"))
        .cloned()
        .collect();
    assert_eq!(
        lists,
        [
            "https://e-hentai.org/g/5/abc5/",
            "https://e-hentai.org/g/5/abc5/?p=1"
        ]
    );
    let Some(Status::Done(o)) = compare::status(&conn, g, url).unwrap() else {
        panic!("{:?}", compare::status(&conn, g, url))
    };
    assert_eq!(
        (o.site_total, o.local_total, o.identical, o.same_name),
        (3, 3, 1, 1)
    );
    assert_eq!(o.only_here, [(3, "zz_credits.png".to_string())]);
    assert_eq!(o.only_there, [(3, "03.jpg".to_string())]);
    assert!(!o.partial);
    // The uploader's comment came with the first page of the list: the description.
    assert_eq!(
        pandeh_core::query::site_info(&conn, g).unwrap().description,
        "Translated by someone
Enjoy"
    );
    // Links no site has a page list for are turned down.
    assert!(!compare::queue(&conn, g, "https://example.com/g/1/x/", clock.now_ms()).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_improved_matching_searches_again_only_what_an_older_one_gave_up_on() {
    use pandeh_core::lookup_stats::{record, Event};
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    pandeh_lookup::enqueue(&conn, &[EX_SITE], &ids, 1).unwrap();
    conn.execute("UPDATE lookup_queue SET state='none'", [])
        .unwrap();
    conn.execute(
        "UPDATE lookup_queue SET state='failed' WHERE gallery_id=?1",
        [ids[3]],
    )
    .unwrap();
    let event = |g: i64, at: i64, matcher: i64| {
        record(
            &conn,
            &Event {
                at,
                gallery_id: g,
                site: EX_SITE,
                kind: "none",
                matcher,
                ..Default::default()
            },
        )
        .unwrap()
    };
    // 0: searched by an older matching. 1: older, then again by the current one.
    // 2: never counted (before statistics). 3: failed under an older one.
    let old = pandeh_lookup::FINDS_MORE - 1;
    event(ids[0], 10, old);
    event(ids[1], 10, old);
    event(ids[1], 20, pandeh_lookup::FINDS_MORE);
    event(ids[3], 10, old);
    assert_eq!(pandeh_lookup::older_matching_count(&conn).unwrap(), 3);
    assert_eq!(pandeh_lookup::search_again_older(&conn, 50).unwrap(), 3);
    let waiting: Vec<i64> = pandeh_lookup::entries(&conn, &["pending"], 100)
        .unwrap()
        .iter()
        .map(|e| e.gallery_id)
        .collect();
    assert!(
        waiting.contains(&ids[0])
            && waiting.contains(&ids[2])
            && waiting.contains(&ids[3])
            && !waiting.contains(&ids[1])
    );
    assert_eq!(pandeh_lookup::older_matching_count(&conn).unwrap(), 0);
}

#[test]
fn a_reupload_weighs_less_but_can_still_be_the_match() {
    let candidate = |id: &str, score: f64, tags: &[(&str, &str)]| {
        let tags = tags.iter().map(|t| (t.0.to_string(), t.1.to_string()));
        pandeh_lookup::Candidate {
            id: id.into(),
            token: "ab".into(),
            title: "[Artist] Some Title".into(),
            url: String::new(),
            score,
            listing: Some(pandeh_lookup::Metadata {
                tags: tags.collect(),
                ..metadata_of(20)
            }),
            favorite: false,
            cover_match: false,
            favcat: String::new(),
        }
    };
    let sure = |c: &pandeh_lookup::Candidate| pandeh_lookup::candidate_confidence(c, 20);
    let first = candidate("1", 1.0, &[("artist", "someone")]);
    let again = candidate("2", 1.0, &[("other", "already uploaded")]);
    assert_eq!(sure(&first), 1.0);
    // Below the first upload, and alone still enough to be accepted by itself (85%).
    assert!((sure(&again) - 0.9).abs() < 1e-9);
    // Clearly the better title: the reupload stays the first choice.
    assert!(sure(&again) > sure(&candidate("3", 0.8, &[])));
    // Among your favorites it is most likely the copy you have.
    let favorite = pandeh_lookup::Candidate {
        favorite: true,
        ..again
    };
    assert!((sure(&favorite) - 0.95).abs() < 1e-9);
}

/// What a results page says of a gallery with this many pages, and nothing else.
fn metadata_of(pages: i64) -> pandeh_lookup::Metadata {
    pandeh_lookup::Metadata {
        id: "1".into(),
        title: "[Artist] Some Title".into(),
        title_jpn: String::new(),
        category: String::new(),
        pages,
        tags: Vec::new(),
        thumb: String::new(),
        versions: None,
        origin: None,
        rating: None,
        size: None,
        posted: None,
        moved_from: None,
        chapters: None,
    }
}

#[test]
fn a_gallery_whose_pages_changed_is_searched_again_unless_linked_or_matched() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    pandeh_lookup::enqueue(&conn, &[EX_SITE], &ids, 1).unwrap();
    for (g, state) in ids.iter().zip(["none", "review", "done", "failed"]) {
        conn.execute(
            "UPDATE lookup_queue SET state=?2 WHERE gallery_id=?1",
            pandeh_core::rusqlite::params![g, state],
        )
        .unwrap();
    }
    pandeh_core::db::add_source(&conn, ids[3], "https://exhentai.org/g/1/abc/", "exhentai")
        .unwrap();
    let queued: usize = ids
        .iter()
        .map(|g| pandeh_lookup::search_again_changed(&conn, *g, 50).unwrap())
        .sum();
    assert_eq!(queued, 2);
    let waiting: Vec<i64> = pandeh_lookup::entries(&conn, &["pending"], 100)
        .unwrap()
        .iter()
        .map(|e| e.gallery_id)
        .collect();
    assert!(
        waiting.contains(&ids[0])
            && waiting.contains(&ids[1])
            && !waiting.contains(&ids[2])
            && !waiting.contains(&ids[3])
    );
}

#[test]
fn the_browser_companion_opens_a_candidate_to_compare() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    let port = free_port();
    let key = companion::new_key();
    let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let o2 = opened.clone();
    let _server = companion::serve(
        path.clone(),
        port,
        key.clone(),
        |_| {},
        move |id, focus| o2.lock().unwrap().push((id, focus)),
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));

    assert_eq!(
        http(
            port,
            "POST",
            "/api/open",
            "wrong",
            &format!("{{\"gallery_id\":{}}}", ids[0])
        )
        .0,
        403
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/open",
            &key,
            &format!("{{\"gallery_id\":{}}}", ids[0])
        )
        .0,
        200
    );
    assert_eq!(
        http(
            port,
            "POST",
            "/api/open",
            &key,
            &format!("{{\"gallery_id\":{},\"focus\":false}}", ids[1])
        )
        .0,
        200
    );
    assert_eq!(
        http(port, "POST", "/api/open", &key, "{\"gallery_id\":999999}").0,
        404
    );
    assert_eq!(http(port, "POST", "/api/open", &key, "{}").0, 400);
    assert_eq!(*opened.lock().unwrap(), [(ids[0], true), (ids[1], false)]);
}

#[test]
fn galleries_marked_for_deletion_are_not_looked_up_nor_offered() {
    let conn = db::open_in_memory().unwrap();
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let settings = Settings {
        daily_cap: 10_000,
        ..Default::default()
    };
    let never = AtomicBool::new(false);
    let ids = library(&conn, 3);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    // Marked: left waiting, untouched, while the others run.
    pandeh_core::trash::queue(&conn, ids[1]).unwrap();
    assert_eq!(
        pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &settings, None, &never).unwrap(),
        Step::Idle
    );
    let state = |g: i64| -> String {
        conn.query_row(
            "SELECT state FROM lookup_queue WHERE gallery_id=?1",
            [g],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        (
            state(ids[0]).as_str(),
            state(ids[1]).as_str(),
            state(ids[2]).as_str()
        ),
        ("done", "pending", "done")
    );
    // Not offered by the browser companion either.
    use pandeh_lookup::companion;
    let sent = companion::Sent::from_json(&serde_json::json!({"url": "https://exhentai.org/g/2/abc2/", "title": remote_title(2), "pages": remote_pages(2)})).unwrap();
    assert!(!companion::find_local(&conn, &sent, 8)
        .unwrap()
        .iter()
        .any(|l| l.id == ids[1]));
    // Unmarked, it is looked up after all.
    pandeh_core::trash::unqueue(&conn, ids[1]).unwrap();
    assert_eq!(
        pandeh_lookup::run(&conn, &EHENTAI, &site, &clock, &settings, None, &never).unwrap(),
        Step::Idle
    );
    assert_eq!(state(ids[1]), "done");
}

#[test]
fn schale_versions_from_the_page_say_what_the_library_has() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    // The old version is here; the newer one not yet.
    db::add_source(
        &conn,
        ids[0],
        "https://niyaniya.moe/g/90050/decaf0000001",
        "schale",
    )
    .unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let post = |p: &str, body: serde_json::Value| {
        let (status, reply) = http(port, "POST", p, &key, &body.to_string());
        assert_eq!(status, 200, "{reply}");
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()
    };
    let has = |gid: i64, tag: &str| -> bool {
        conn.query_row("SELECT EXISTS(SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND t.namespace='internal' AND t.name=?2)", (gid, tag), |r| r.get(0)).unwrap()
    };
    let newer = "https://schale.network/g/90051/decaf0000002";
    // The old page lists the newer version: not here, so the copy here is marked.
    let v = post(
        "/api/status",
        serde_json::json!({"url": "https://schale.network/g/90050/decaf0000001", "parent": "", "newer": [newer]}),
    );
    assert_eq!(v["known"], "have");
    assert!(
        v["text"]
            .as_str()
            .unwrap()
            .contains("newer version, not in your library"),
        "{v}"
    );
    assert!(has(ids[0], "newer version") && !has(ids[0], "newer copy"));
    // The newer page names the old one as its parent.
    let v = post(
        "/api/status",
        serde_json::json!({"url": newer, "parent": "https://schale.network/g/90050/decaf0000001"}),
    );
    assert_eq!(v["known"], "older");
    // Once the newer one is here too, the old copy says so.
    db::add_source(
        &conn,
        ids[1],
        "https://niyaniya.moe/g/90051/decaf0000002",
        "schale",
    )
    .unwrap();
    let v = post(
        "/api/status",
        serde_json::json!({"url": "https://schale.network/g/90050/decaf0000001", "parent": "", "newer": [newer]}),
    );
    assert!(
        v["text"]
            .as_str()
            .unwrap()
            .contains("You have the newer version too"),
        "{v}"
    );
    assert!(has(ids[0], "newer copy") && !has(ids[0], "newer version"));
}

#[test]
fn an_archive_replaces_a_smaller_copy_of_the_same_gallery() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    let mib = 1_048_576i64;
    // Gallery 1, here as a folder of scraped pictures well under the site's size, rated.
    db::add_source(&conn, ids[0], "https://e-hentai.org/g/1/abc1/", SITE).unwrap();
    conn.execute(
        "UPDATE galleries SET size_bytes=?2, site_size=?3 WHERE id=?1",
        params![ids[0], 12 * mib, 40 * mib],
    )
    .unwrap();
    tags::set_rating(&conn, ids[0], 4.0).unwrap();
    // Archive Download of it: not held (the copy here is the smaller one), and said so.
    assert!(matches!(
        pandeh_lookup::companion::known(&conn, "https://e-hentai.org/g/1/abc1/", "").unwrap(),
        Some(pandeh_lookup::companion::Known::Have { .. })
    ));
    assert_eq!(
        pandeh_lookup::companion::smaller_copies(&conn, ids[1])
            .unwrap()
            .len(),
        0
    );
    // The archive arrives (gallery 2 here) and is linked to the same gallery: the smaller copy
    // gives it your rating and goes to the delete queue.
    db::add_source(&conn, ids[1], "https://exhentai.org/g/1/abc1/", EX_SITE).unwrap();
    conn.execute(
        "UPDATE galleries SET size_bytes=?2 WHERE id=?1",
        params![ids[1], 41 * mib],
    )
    .unwrap();
    let marked = pandeh_lookup::companion::mark_replaced(&conn, ids[1], "", 5).unwrap();
    assert_eq!(marked.len(), 1);
    let rating: f64 = conn
        .query_row("SELECT rating FROM galleries WHERE id=?1", [ids[1]], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(rating, 4.0);
    let queued: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM delete_queue WHERE gallery_id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 1);
    // With sizes ignored, a copy of the same gallery is left alone.
    conn.execute("DELETE FROM delete_queue", []).unwrap();
    db::set_setting(&conn, pandeh_core::status::IGNORE_SIZES, "1").unwrap();
    assert!(
        pandeh_lookup::companion::mark_replaced(&conn, ids[1], "", 6)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn the_gallery_page_says_when_the_copy_here_was_downloaded_image_by_image() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 1);
    db::add_source(&conn, ids[0], "https://e-hentai.org/g/1/abc1/", SITE).unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let status = || {
        http(
            port,
            "POST",
            "/api/status",
            &key,
            r#"{"url": "https://e-hentai.org/g/1/abc1/", "parent": ""}"#,
        )
        .1
    };
    assert!(!status().contains("image by image"));
    pandeh_core::internal::set(&conn, ids[0], pandeh_core::internal::IMAGE_DOWNLOAD, true).unwrap();
    assert!(
        status().contains("(downloaded image by image)"),
        "{}",
        status()
    );
    // The smaller one: Archive Download would replace it.
    conn.execute(
        "UPDATE galleries SET size_bytes=10, site_size=1000000 WHERE id=?1",
        [ids[0]],
    )
    .unwrap();
    assert!(
        status().contains("Archive Download replaces it"),
        "{}",
        status()
    );
}

#[test]
fn the_gallery_page_names_the_copy_kept_not_the_one_queued_for_deletion() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    let url = "https://e-hentai.org/g/1/abc1/";
    for id in &ids {
        db::add_source(&conn, *id, url, SITE).unwrap();
    }
    // The first (older) copy is the one replaced, waiting in the delete queue.
    conn.execute(
        "INSERT INTO delete_queue(gallery_id, added_at) VALUES (?1, 0)",
        [ids[0]],
    )
    .unwrap();
    pandeh_core::internal::set(&conn, ids[0], pandeh_core::internal::IMAGE_DOWNLOAD, true).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT folder_name FROM galleries WHERE id=?1",
            [ids[1]],
            |r| r.get(0),
        )
        .unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let status = http(
        port,
        "POST",
        "/api/status",
        &key,
        &format!(r#"{{"url": "{url}", "parent": ""}}"#),
    )
    .1;
    assert!(
        status.contains(&kept) && !status.contains("image by image"),
        "{status}"
    );
}

#[test]
fn a_new_key_listens_again_on_the_same_port_at_once() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    db::open(&path).unwrap();
    let port = free_port();
    let first =
        companion::serve(path.clone(), port, companion::new_key(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(first);
    let key = companion::new_key();
    let _second = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {})
        .expect("the port is free again");
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(http(port, "GET", "/api/ping", &key, "")
        .1
        .contains("PandEH"));
}

#[test]
fn send_to_pandeh_updates_the_copy_kept_not_the_one_queued_for_deletion() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let ids = library(&conn, 2);
    let url = "https://exhentai.org/g/1/abc1/";
    for id in &ids {
        db::add_source(&conn, *id, url, SITE).unwrap();
    }
    conn.execute(
        "INSERT INTO delete_queue(gallery_id, added_at) VALUES (?1, 0)",
        [ids[0]],
    )
    .unwrap();
    let sent = companion::Sent::from_json(
        &serde_json::json!({"url": url, "title": "x", "pages": 3, "tags": [], "user_rating": 4.5}),
    )
    .unwrap();
    companion::receive(&conn, &sent, 0).unwrap();
    let rating = |id: i64| {
        conn.query_row("SELECT rating FROM galleries WHERE id=?1", [id], |r| {
            r.get::<_, f64>(0)
        })
        .unwrap()
    };
    assert_eq!((rating(ids[0]), rating(ids[1])), (0.0, 4.5));
}

#[test]
fn the_script_managers_update_check_is_answered_and_not_taken_for_a_wrong_key() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    db::open(&path).unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (status, body) = http(port, "GET", "/pandeh.meta.js", "", "");
    assert!(
        status == 200
            && body.contains("@version")
            && !body.contains(&key)
            && !body.contains("const KEY"),
        "{status} {body}"
    );
}

#[test]
fn stars_clicked_on_the_gallery_page_rate_the_copy_kept() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    let url = "https://e-hentai.org/g/1/abc1/";
    for id in &ids {
        db::add_source(&conn, *id, url, SITE).unwrap();
    }
    conn.execute(
        "INSERT INTO delete_queue(gallery_id, added_at) VALUES (?1, 0)",
        [ids[0]],
    )
    .unwrap();
    conn.execute("UPDATE galleries SET rating=2 WHERE id=?1", [ids[1]])
        .unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (status, body) = http(
        port,
        "POST",
        "/api/rating",
        &key,
        r#"{"url": "https://exhentai.org/g/1/abc1/", "rating": 3.5}"#,
    );
    assert!(status == 200 && body.contains("saved"), "{body}");
    let rating = |id: i64| {
        conn.query_row("SELECT rating FROM galleries WHERE id=?1", [id], |r| {
            r.get::<_, f64>(0)
        })
        .unwrap()
    };
    assert_eq!(
        (rating(ids[0]), rating(ids[1])),
        (0.0, 3.5),
        "your click replaces the rating here, on the copy kept"
    );
    // Not in the library: nothing happens.
    let (_, body) = http(
        port,
        "POST",
        "/api/rating",
        &key,
        r#"{"url": "https://e-hentai.org/g/99/zz/", "rating": 4}"#,
    );
    assert!(body.contains("not here"), "{body}");
}

#[test]
fn a_chaika_page_finds_the_copy_linked_to_its_e_hentai_original() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 1);
    let origin = "https://e-hentai.org/g/3000123/c0ffee0004/";
    db::add_source(&conn, ids[0], origin, SITE).unwrap();
    let chaika = "https://panda.chaika.moe/gallery/90001/";
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (_, status) = http(
        port,
        "POST",
        "/api/status",
        &key,
        &format!(r#"{{"url": "{chaika}", "parent": "", "origin": "{origin}"}}"#),
    );
    assert!(status.contains("\"have\""), "{status}");
    // Send to PandEH from the chaika page: the same copy, now linked to chaika too.
    let sent = companion::Sent::from_json(&serde_json::json!({"url": chaika, "title": "LANTERN HARBOR", "pages": 8, "tags": ["artist:ito example"], "rating": 4.25, "size": 12345678, "origin": origin})).unwrap();
    companion::receive(&conn, &sent, 0).unwrap();
    let links: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM gallery_sources WHERE gallery_id=?1 AND url=?2",
            pandeh_core::rusqlite::params![ids[0], chaika],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(links, 1);
}

#[test]
fn a_publisher_from_chaika_joins_a_gallery_with_e_hentai_tags_and_stays() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let ids = library(&conn, 2);
    let has = |id: i64, ns: &str, name: &str| -> bool {
        conn.query_row("SELECT EXISTS(SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND t.namespace=?2 AND t.name=?3)", pandeh_core::rusqlite::params![id, ns, name], |r| r.get(0)).unwrap()
    };
    let eh = |n: i64| format!("https://e-hentai.org/g/{n}/c0ffee0004/");
    let send = |url: &str, tags: &[&str], origin: &str| {
        let sent = companion::Sent::from_json(&serde_json::json!({"url": url, "title": "LANTERN HARBOR", "pages": 8, "tags": tags, "origin": origin})).unwrap();
        companion::receive(&conn, &sent, 0).unwrap();
    };
    // E-Hentai's tags first, then the chaika page: only its publisher joins them.
    db::add_source(&conn, ids[0], &eh(1), SITE).unwrap();
    send(&eh(1), &["artist:ito example"], "");
    send(
        "https://panda.chaika.moe/gallery/1/",
        &["artist:somebody else", "publisher:irodori"],
        &eh(1),
    );
    assert!(
        has(ids[0], "publisher", "irodori comics")
            && has(ids[0], "artist", "ito example")
            && !has(ids[0], "artist", "somebody else")
    );
    // Chaika's tags first, then E-Hentai's take over: the publisher stays.
    db::add_source(
        &conn,
        ids[1],
        "https://panda.chaika.moe/gallery/2/",
        "pandachaika",
    )
    .unwrap();
    send(
        "https://panda.chaika.moe/gallery/2/",
        &["artist:somebody else", "publisher:irodori"],
        "",
    );
    db::add_source(&conn, ids[1], &eh(2), SITE).unwrap();
    send(&eh(2), &["artist:ito example"], "");
    assert!(
        has(ids[1], "publisher", "irodori comics")
            && has(ids[1], "artist", "ito example")
            && !has(ids[1], "artist", "somebody else")
    );
}

#[test]
fn notes_on_a_favorites_page_in_the_browser_fill_empty_comments() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    db::add_source(&conn, ids[0], "https://exhentai.org/g/11/abc/", "exhentai").unwrap();
    db::add_source(&conn, ids[1], "https://e-hentai.org/g/12/abc/", SITE).unwrap();
    pandeh_core::query::set_comment(&conn, ids[1], "mine").unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let (_, body) = http(
        port,
        "POST",
        "/api/favnotes",
        &key,
        r#"{"notes": [[11, "Reread"], [12, "Not over yours"], [13, "Later"]]}"#,
    );
    assert!(body.contains("\"filled\":1"), "{body}");
    let comment = |id: i64| -> String {
        conn.query_row(
            "SELECT user_comment FROM galleries WHERE id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        (comment(ids[0]).as_str(), comment(ids[1]).as_str()),
        ("Reread", "mine")
    );
    let waiting: String = conn
        .query_row("SELECT note FROM waiting_notes WHERE gid=13", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(waiting, "Later");
}

#[test]
fn a_word_spelled_otherwise_gets_a_last_search_by_the_longest_words() {
    // The longest title words, any numbers kept, in order; short words left out.
    // Romaji and English halves ("|", or three spaces in a file name): the English half.
    assert_eq!(pandeh_lookup::longest_words("[Mitsuboshi (Rin)] Idol ha Mou nante sinai   Spotlight Pose Idols (STAR CHRONICLE) [English]"), ["spotlight", "pose", "idols"]);
    assert_eq!(
        pandeh_lookup::longest_words(
            "[Hanabi! (Kaki Kukeko)] Yumemi Seishidou _ Peaceful Autumn Counseling [English]"
        ),
        ["peaceful", "autumn", "counseling"]
    );
    assert_eq!(
        pandeh_lookup::longest_words("[ko] Moon-Light Academy Chapter 4"),
        ["light", "academy", "chapter", "4"]
    );
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    // "ha" is "wa" on the site: any search with it finds nothing.
    site.refuse.borrow_mut().push("ha".into());
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    conn.execute("UPDATE galleries SET folder_name='[Circle 1 (Artist 1)] Story ha number 1 of the long title (Parody) [English]' WHERE id=?1", [ids[0]]).unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    assert_eq!(
        pandeh_lookup::run(
            &conn,
            &EHENTAI,
            &site,
            &clock,
            &Settings::default(),
            None,
            &never
        )
        .unwrap(),
        Step::Idle
    );
    let s = pandeh_lookup::status(&conn, &EHENTAI).unwrap();
    assert_eq!((s.done, s.none), (2, 0), "{s:?}");
    // Gallery 1: the first search, the looser one, then "story number 1 title"; gallery 2 one search.
    let searches: Vec<String> = site
        .urls
        .borrow()
        .iter()
        .filter(|u| u.contains("f_search"))
        .cloned()
        .collect();
    assert_eq!(searches.len(), 4, "{searches:?}");
    assert!(
        searches[2].contains("story+number+1+title")
            || searches[2].contains("story%20number%201%20title"),
        "{searches:?}"
    );
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[0]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url.as_deref(), Some("https://e-hentai.org/g/1/abc1/"));
}

#[test]
fn a_waiting_gallery_marked_for_deletion_leaves_the_shelf_and_is_not_searched() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    pandeh_core::trash::queue(&conn, ids[0]).unwrap();
    // Not listed on Waiting, not counted.
    let waiting: Vec<i64> = pandeh_lookup::entries(&conn, &["pending", "identified"], 100)
        .unwrap()
        .into_iter()
        .map(|e| e.gallery_id)
        .collect();
    assert_eq!(waiting, [ids[1]]);
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().pending, 1);
    // Not searched: only the other one is.
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert_eq!(
        site.log.borrow().iter().filter(|r| r.1 == "search").count(),
        1
    );
    // Taken off the delete queue: waiting again.
    pandeh_core::trash::unqueue(&conn, ids[0]).unwrap();
    assert_eq!(pandeh_lookup::status(&conn, &EHENTAI).unwrap().pending, 1);
    assert!(pandeh_lookup::entries(&conn, &["pending"], 100)
        .unwrap()
        .iter()
        .any(|e| e.gallery_id == ids[0]));
}

#[test]
fn a_review_can_be_searched_again() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 1);
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, remote, confidence, queued_at, updated_at) VALUES (?1, ?2, 'review', '{}', 0.7, 1, 1)", params![ids[0], EX_SITE]).unwrap();
    pandeh_lookup::search_again(&conn, ids[0], EX_SITE, 10).unwrap();
    let (state, remote): (String, String) = conn
        .query_row(
            "SELECT state, remote FROM lookup_queue WHERE gallery_id=?1",
            [ids[0]],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((state.as_str(), remote.as_str()), ("pending", ""));
}

#[test]
fn the_note_pass_notes_every_gallery_on_the_favorites_list_as_a_favorite() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    db::add_source(&conn, ids[2], "https://e-hentai.org/g/3/abc3/", SITE).unwrap();
    site.notes
        .borrow_mut()
        .extend([(3, "A note".to_string()), (4, "x".to_string())]);
    // The note pass reads the list: every gallery on it is a favorite, noted or not.

    db::set_setting(&conn, pandeh_lookup::NOTES_SETTING, "1").unwrap();
    let cookie = Some("ipb_member_id=1; ipb_pass_hash=x");
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        cookie,
        &never,
    )
    .unwrap();
    let mut favs: Vec<i64> = pandeh_lookup::favorite_gids(&conn).into_iter().collect();
    favs.sort();
    assert_eq!(favs, [3, 4, 999]);
    let comment: String = conn
        .query_row(
            "SELECT user_comment FROM galleries WHERE id=?1",
            [ids[2]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(comment, "A note");
    // A week later, read again: one taken out of the favorites since is forgotten.
    site.notes.borrow_mut().retain(|n| n.0 != 4);
    clock.0.set(clock.0.get() + 7 * 86_400_000);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        cookie,
        &never,
    )
    .unwrap();
    let mut favs: Vec<i64> = pandeh_lookup::favorite_gids(&conn).into_iter().collect();
    favs.sort();
    assert_eq!(favs, [3, 999]);
}

#[test]
fn a_linked_gallery_carries_its_favorite_category_as_a_tag() {
    use pandeh_lookup::{set_site_favorite, sync_favorite_tags};
    // As a results page shows it (with the settings key): the category is the date's title.
    let page = r#"<div style="border-color:#000;background-color:rgba(0,0,0,.1)" onclick="x" id="posted_47531" title="Downloaded">2008-06-08 17:11</div><div onclick="y" id="posted_688715">2014-03-31</div>"#;
    assert_eq!(
        pandeh_lookup::ehentai::favorite_category(page, "47531").as_deref(),
        Some("Downloaded")
    );
    assert_eq!(
        pandeh_lookup::ehentai::favorite_category(page, "688715"),
        None
    );

    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    db::add_source(
        &conn,
        ids[0],
        "https://exhentai.org/g/47531/c0ffee0002/",
        EX_SITE,
    )
    .unwrap();
    let favs = |id: i64| -> Vec<String> {
        tags::for_gallery(&conn, id)
            .unwrap()
            .into_iter()
            .filter(|t| t.namespace == "favcat")
            .map(|t| t.name)
            .collect()
    };
    // Seen in a category: the linked gallery is tagged; moved to another: the tag follows.
    assert_eq!(
        set_site_favorite(&conn, 47531, Some("Downloaded"), 1).unwrap(),
        1
    );
    assert_eq!(favs(ids[0]), ["downloaded"]);
    set_site_favorite(&conn, 47531, Some("Read later"), 2).unwrap();
    assert_eq!(favs(ids[0]), ["read later"]);
    // Seen as a favorite with no category known (a page without names): the category stays.
    assert_eq!(set_site_favorite(&conn, 47531, Some(""), 3).unwrap(), 0);
    assert_eq!(favs(ids[0]), ["read later"]);
    // A site match's tags taking over, or the name read again, keep it.
    pandeh_core::meta::drop_folder_tags_after_match(&conn, Some(ids[0])).unwrap();
    pandeh_core::meta::apply_import(&conn, ids[0], "[Circle 1 (Artist 1)] Renamed", &[], true)
        .unwrap();
    assert_eq!(favs(ids[0]), ["read later"]);
    // Removed from the favorites (in the browser): the tag goes.
    set_site_favorite(&conn, 47531, None, 4).unwrap();
    assert!(favs(ids[0]).is_empty());
    // A favorite seen before its gallery was downloaded: tagged once it is linked.
    set_site_favorite(&conn, 777, Some("Downloaded"), 5).unwrap();
    db::add_source(&conn, ids[1], "https://e-hentai.org/g/777/abc/", SITE).unwrap();
    sync_favorite_tags(&conn, 777).unwrap();
    assert_eq!(favs(ids[1]), ["downloaded"]);
    // And searchable as a namespace.
    let found = pandeh_core::query::list_ids(
        &conn,
        &pandeh_core::query::ListSpec {
            query: "favcat:downloaded".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(found, [ids[1]]);
}

#[test]
fn the_browser_reports_a_gallerys_favorite_category_and_its_removal() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 1);
    db::add_source(
        &conn,
        ids[0],
        "https://exhentai.org/g/47531/c0ffee0002/",
        EX_SITE,
    )
    .unwrap();
    let port = free_port();
    let key = companion::new_key();
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let favs = || -> Vec<String> {
        tags::for_gallery(&conn, ids[0])
            .unwrap()
            .into_iter()
            .filter(|t| t.namespace == "favcat")
            .map(|t| t.name)
            .collect()
    };
    // The popup's Apply Changes (or the gallery page): its category; then Remove from Favorites.
    let (status, _) = http(
        port,
        "POST",
        "/api/favorite",
        &key,
        r#"{"url": "https://exhentai.org/g/47531/c0ffee0002/", "category": "Downloaded"}"#,
    );
    assert_eq!(status, 200);
    assert_eq!(favs(), ["downloaded"]);
    http(
        port,
        "POST",
        "/api/favorite",
        &key,
        r#"{"url": "https://e-hentai.org/g/47531/c0ffee0002/", "category": null}"#,
    );
    assert!(favs().is_empty());
    // A favorites page: each gallery with its category.
    http(
        port,
        "POST",
        "/api/favnotes",
        &key,
        r#"{"notes": [[47531, "", "Read later"]]}"#,
    );
    assert_eq!(favs(), ["read later"]);
}

#[test]
fn a_name_from_the_ai_checks_not_found_step_is_searched_by_once_accepted() {
    use pandeh_lookup::llm;
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 2);
    // Gallery 2's folder name is a mess the site can't find.
    conn.execute(
        "UPDATE galleries SET folder_name='zz_rip_00412 misc stuff (1)' WHERE id=?1",
        [ids[1]],
    )
    .unwrap();
    pandeh_lookup::enqueue(&conn, &[SITE], &ids, clock.now_ms()).unwrap();
    let never = AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let lost = llm::not_found(&conn).unwrap();
    assert_eq!(
        lost.iter().map(|n| n.gallery_id).collect::<Vec<_>>(),
        [ids[1]]
    );
    assert_eq!(lost[0].sites, [SITE]);

    // The model's name, saved and not yet accepted: nothing changes.
    let s = llm::not_found_answer(
        &lost[0],
        &serde_json::json!({"name": remote_title(2), "confidence": 0.8, "reason": "x"}),
        "m",
        1,
    );
    llm::save(&conn, llm::TASK_NOT_FOUND, &s).unwrap();
    assert_eq!(llm::search_name(&conn, ids[1]), None);
    // Accepted: searched again by that name, and found.
    assert_eq!(
        llm::accept_search(&conn, ids[1], &remote_title(2), clock.now_ms()).unwrap(),
        1
    );
    assert_eq!(
        llm::search_name(&conn, ids[1]).as_deref(),
        Some(remote_title(2).as_str())
    );
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM galleries WHERE id=?1",
            [ids[1]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(url.as_deref(), Some("https://e-hentai.org/g/2/abc2/"));
    assert_eq!(llm::search_outcomes(&conn).unwrap(), (0, 0, 1, 0));
    // The same name back is no suggestion.
    assert!(llm::not_found_answer(
        &lost[0],
        &serde_json::json!({"name": "zz_rip_00412  misc stuff (1)"}),
        "m",
        1
    )
    .choice
    .is_none());
}

#[test]
fn linked_galleries_of_another_edition_are_listed_and_can_be_searched_again() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 4);
    let link = |g: i64, n: i64, site_title: &str| {
        let url = format!("https://e-hentai.org/g/{n}/abc{n:x}/");
        conn.execute("INSERT INTO gallery_sources(gallery_id, url, site, added_at) VALUES (?1, ?2, 'e-hentai', 0)", params![g, url]).unwrap();
        conn.execute(
            "UPDATE galleries SET source_url=?2, site_title=?3, site_pages=page_count WHERE id=?1",
            params![g, url, site_title],
        )
        .unwrap();
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, 'e-hentai', 'done', 0, 0)", [g]).unwrap();
    };
    // 1: the original linked to a decensored edition (matched by itself); 2: right; 3: the
    // colorized copy (by its site tag) linked to the original; 4: the same, checked already.
    link(ids[0], 1, &format!("{} [Decensored]", remote_title(1)));
    pandeh_core::internal::auto_matched(&conn, ids[0]).unwrap();
    link(ids[1], 2, &remote_title(2));
    link(ids[2], 3, &remote_title(3));
    conn.execute(
        "UPDATE galleries SET folder_name=folder_name || ' [Colorized]' WHERE id IN (?1, ?2)",
        [ids[2], ids[3]],
    )
    .unwrap();
    link(ids[3], 4, &remote_title(4));
    pandeh_lookup::edition_checked(&conn, ids[3]).unwrap();
    // A site's uncensored tag alone is no edition.
    pandeh_core::tags::add(
        &conn,
        ids[1],
        "other",
        "uncensored",
        pandeh_core::tags::SOURCE_IMPORTED,
    )
    .unwrap();
    let found = pandeh_lookup::other_editions(&conn).unwrap();
    let summary: Vec<(i64, Vec<&str>, Vec<&str>, bool)> = found
        .iter()
        .map(|o| (o.gallery_id, o.yours.clone(), o.theirs.clone(), o.auto))
        .collect();
    assert_eq!(
        summary,
        vec![
            (ids[0], vec![], vec!["decensored"], true),
            (ids[2], vec!["colorized"], vec![], false)
        ]
    );
    // Searched again: unlinked and back in the queue on that site.
    assert!(pandeh_lookup::unlink_and_search(&conn, &found[0], 5).unwrap());
    let (url, state): (Option<String>, String) =
        conn.query_row("SELECT g.source_url, q.state FROM galleries g JOIN lookup_queue q ON q.gallery_id=g.id WHERE g.id=?1", [ids[0]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((url, state.as_str()), (None, "pending"));
    // Right as it is: not listed again.
    pandeh_lookup::edition_checked(&conn, ids[2]).unwrap();
    assert!(pandeh_lookup::other_editions(&conn).unwrap().is_empty());
}

#[test]
fn other_copies_of_a_work_are_found_by_title_and_maker_or_by_link() {
    let conn = db::open_in_memory().unwrap();
    let ids = library(&conn, 3);
    let name = |g: i64| -> String {
        conn.query_row("SELECT folder_name FROM galleries WHERE id=?1", [g], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let base = name(ids[0]);
    let add = |folder: String, url: Option<&str>| -> i64 {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at, source_url)
             SELECT root_id, ?1, ?1, ?1, ?1, page_count, 0, 0, 0, ?2 FROM galleries WHERE id=?3",
            params![folder, url, ids[0]],
        )
        .unwrap();
        conn.last_insert_rowid()
    };
    let decensored = add(format!("{base} [Decensored]"), None);
    let chinese = add(
        base.replace("[English]", "[Chinese] [Some Translators]"),
        None,
    );
    // Another maker's work of the same title is another work.
    let other_maker = add(base.replace("Circle 1 (Artist 1)", "Someone Else"), None);
    // Renamed past recognition, but linked to the same gallery.
    conn.execute(
        "UPDATE galleries SET source_url='https://e-hentai.org/g/1/abc1/' WHERE id=?1",
        [ids[0]],
    )
    .unwrap();
    let renamed = add(
        "unsorted 0042".into(),
        Some("https://e-hentai.org/g/1/abc1/"),
    );
    let found = pandeh_lookup::other_copies(&conn, &[ids[0], ids[1]]).unwrap();
    let mut got: Vec<(i64, Vec<&str>, bool)> = found[&ids[0]]
        .iter()
        .map(|c| (c.gallery_id, c.editions.clone(), c.same_link))
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            (decensored, vec!["decensored"], false),
            (chinese, vec![], false),
            (renamed, vec![], true)
        ]
    );
    assert!(!found[&ids[0]].iter().any(|c| c.gallery_id == other_maker));
    assert!(found[&ids[1]].is_empty());
}

/// A gallery in review whose one result is another work, for the AI check's own searches.
fn in_review_with_a_wrong_result(conn: &Connection, now: i64) -> i64 {
    let g = library(conn, 1)[0];
    let remote = serde_json::json!({"candidates": [{"id": "900", "token": "abc", "title": "[Another (Maker)] Different work [English]", "url": "https://e-hentai.org/g/900/abc/", "score": 0.35}], "metadata": null});
    pandeh_lookup::enqueue(conn, &[SITE], &[g], now).unwrap();
    conn.execute(
        "UPDATE lookup_queue SET state='review', confidence=0.35, remote=?1",
        [remote.to_string()],
    )
    .unwrap();
    g
}

#[test]
fn the_ai_checks_searches_run_at_the_usual_pace_and_come_back_to_review() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    site.extended.set(true);
    let conn = db::open_in_memory().unwrap();
    let g = in_review_with_a_wrong_result(&conn, clock.now_ms());
    // The first finds nothing, the second the gallery: the third isn't needed.
    let words = [
        "\"nothing\" ~here -at:all$",
        "Story number 1",
        "story number 2",
    ]
    .map(String::from);
    assert!(pandeh_lookup::queue_ai_searches(&conn, g, SITE, &words, clock.now_ms()).unwrap());
    assert!(
        !pandeh_lookup::queue_ai_searches(&conn, g, SITE, &words, clock.now_ms()).unwrap(),
        "it isn't in review now"
    );
    assert_eq!(pandeh_lookup::ai_searches_waiting(&conn).unwrap(), 1);
    // It stays with the site its results are from.
    assert_eq!(
        pandeh_lookup::hand_over_waiting(&conn, SITE, "exhentai").unwrap(),
        0
    );
    assert_eq!(
        pandeh_lookup::hand_over_from_off(&conn, SITE, &["exhentai"]).unwrap(),
        0
    );

    let settings = Settings::default();
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &settings,
        None,
        &AtomicBool::new(false),
    )
    .unwrap();
    let urls = site.urls.borrow();
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert!(
        urls[0].contains("nothing")
            && urls[0].ends_with("f_search=nothing+here+at+all+language%3Aenglish%24"),
        "no search syntax from the model: {}",
        urls[0]
    );
    let log = site.log.borrow();
    assert!(
        log[1].0 - log[0].0 >= settings.search_interval_ms,
        "{log:?}"
    );
    assert_eq!(pandeh_lookup::ai_searches_waiting(&conn).unwrap(), 0);
    let r = pandeh_lookup::reviews_all(&conn, Some(g))
        .unwrap()
        .remove(0);
    assert_eq!(
        r.candidates[0].id, "1",
        "what was found comes first, the same pages foremost: {:?}",
        r.candidates
    );
    assert_eq!(
        r.candidates.last().unwrap().id,
        "900",
        "what was there stays"
    );
    assert!(r.confidence > 0.9 && r.metadata.is_some_and(|m| m.pages == remote_pages(1)));
}

#[test]
fn the_ai_checks_searches_lose_no_review() {
    let clock = FakeClock(Cell::new(1_700_000_000_000));
    let site = FakeSite::new(&clock);
    let conn = db::open_in_memory().unwrap();
    let g = in_review_with_a_wrong_result(&conn, clock.now_ms());
    let review = || {
        conn.query_row(
            "SELECT state, remote, confidence FROM lookup_queue WHERE gallery_id=?1",
            [g],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            },
        )
        .unwrap()
    };
    let was = review();
    // Nothing found: as it was.
    assert!(pandeh_lookup::queue_ai_searches(
        &conn,
        g,
        SITE,
        &["nothing here".into()],
        clock.now_ms()
    )
    .unwrap());
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(review(), was);
    // The waiting galleries taken off the queue: back to review, not gone.
    assert!(pandeh_lookup::queue_ai_searches(
        &conn,
        g,
        SITE,
        &["nothing here".into()],
        clock.now_ms()
    )
    .unwrap());
    assert_eq!(pandeh_lookup::cancel_waiting(&conn).unwrap(), 1);
    assert_eq!(review(), was);
    // A site that doesn't answer: given up on after three tries, and back.
    assert!(pandeh_lookup::queue_ai_searches(
        &conn,
        g,
        SITE,
        &["story number 1".into()],
        clock.now_ms()
    )
    .unwrap());
    *site.replace_from.borrow_mut() = Some((
        site.log.borrow().len() + 1,
        "<html><input name=\"f_search\"></form><p>Odd page</p></html>".into(),
    ));
    pandeh_lookup::run(
        &conn,
        &EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &AtomicBool::new(false),
    )
    .unwrap();
    let now = review();
    assert!(
        now == was || now.0 == "pending",
        "in review, or still waiting while the site is stopped: {now:?}"
    );
    // Words that come to nothing queue nothing.
    pandeh_lookup::cancel_waiting(&conn).unwrap();
    assert_eq!(review(), was);
    assert!(!pandeh_lookup::queue_ai_searches(
        &conn,
        g,
        SITE,
        &["\"!\"".into(), String::new()],
        clock.now_ms()
    )
    .unwrap());
    assert_eq!(review(), was);
}

#[test]
fn a_second_download_in_the_same_folder_is_counted() {
    let conn = db::open_in_memory().unwrap();
    let g = library(&conn, 1)[0];
    let add = |i: i64, size: i64| {
        conn.execute("INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, ?2, ?3, ?4, 0)", params![g, i, format!("{i:03}.jpg"), size]).unwrap()
    };
    for i in 0..10 {
        add(i, 1000 + i);
    }
    assert_eq!(pandeh_lookup::repeated_here(&conn, g), 0);
    add(10, 1000);
    assert_eq!(
        pandeh_lookup::repeated_here(&conn, g),
        0,
        "one page twice is nothing"
    );
    for i in 1..10 {
        add(10 + i, 1000 + i);
    }
    assert_eq!(pandeh_lookup::repeated_here(&conn, g), 10);
}

#[test]
fn the_newest_version_asked_for_replaces_the_copy_it_was_asked_from() {
    use pandeh_core::query::{list_ids, ListSpec};
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 3);
    // Version 1 is here; the site is at 5, whose Parent (4) is not.
    db::add_source(&conn, ids[0], "https://exhentai.org/g/1/abc1/", EX_SITE).unwrap();
    let (port, key) = (free_port(), companion::new_key());
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let post = |p: &str, body: serde_json::Value| -> (u16, serde_json::Value) {
        let (status, reply) = http(port, "POST", p, &key, &body.to_string());
        (status, serde_json::from_str(&reply).unwrap())
    };
    let status = |gid: i64| {
        post("/api/status", serde_json::json!({"url": format!("https://exhentai.org/g/{gid}/abc{gid}/"), "parent": "https://exhentai.org/g/4/abc4/"})).1
    };
    // Just browsing there: nothing starts, nothing is known of it.
    assert!(status(5)["known"].is_null() && status(5)["download"].is_null());

    companion::want_newer(
        &conn,
        ids[0],
        "https://exhentai.org/g/5/abc5/",
        pandeh_core::now_ms(),
    )
    .unwrap();
    let v = status(5);
    assert_eq!(
        (
            v["known"].as_str(),
            v["id"].as_i64(),
            v["download"].as_bool()
        ),
        (Some("older"), Some(ids[0]), Some(true))
    );
    // Once only: opening the page again is browsing.
    assert_eq!(status(5)["download"], false);
    // Uploaded since: the newest one is wanted instead. Not for a gallery never asked for.
    let move_to = |from: i64, to: i64| {
        post("/api/newest", serde_json::json!({"url": format!("https://exhentai.org/g/{from}/abc{from}/"), "newest": format!("https://exhentai.org/g/{to}/abc{to}/")})).0
    };
    assert_eq!(move_to(8, 9), 409);
    assert_eq!(move_to(5, 6), 200);
    assert!(status(5)["known"].is_null());
    assert_eq!(status(6)["download"], true);
    // A click long ago starts nothing.
    companion::want_newer(
        &conn,
        ids[0],
        "https://exhentai.org/g/6/abc6/",
        pandeh_core::now_ms() - 3_600_000,
    )
    .unwrap();
    assert_eq!(status(6)["download"], false);

    // Before it arrives everything is new; after, the copy that came is a newer version, and
    // stays one when the old copy is deleted.
    let shown = |updated: Option<bool>| {
        let mut v = list_ids(
            &conn,
            &ListSpec {
                updated,
                ..Default::default()
            },
        )
        .unwrap();
        v.sort();
        v
    };
    assert_eq!((shown(None).len(), shown(Some(false)).len()), (3, 3));
    db::add_source(&conn, ids[1], "https://exhentai.org/g/6/abc6/", EX_SITE).unwrap();
    assert_eq!(
        companion::mark_replaced(&conn, ids[1], "https://exhentai.org/g/4/abc4/", 5)
            .unwrap()
            .len(),
        1
    );
    let queued: Vec<i64> = pandeh_core::trash::queued(&conn)
        .unwrap()
        .iter()
        .map(|q| q.gallery_id)
        .collect();
    assert_eq!(queued, [ids[0]]);
    assert_eq!(
        (shown(Some(true)), shown(Some(false))),
        (vec![ids[1]], vec![ids[0], ids[2]])
    );
    conn.execute("DELETE FROM galleries WHERE id=?1", [ids[0]])
        .unwrap();
    assert_eq!(
        (shown(Some(true)), shown(Some(false))),
        (vec![ids[1]], vec![ids[2]])
    );
    let typed = ListSpec {
        query: "internal:updated_copy".into(),
        ..Default::default()
    };
    assert_eq!(list_ids(&conn, &typed).unwrap(), [ids[1]]);
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM settings WHERE key LIKE 'newer_for:%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn koakumas_newest_version_is_kept_and_replaces_the_copy_it_was_asked_from() {
    use pandeh_core::{chain, internal};
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 4);
    let url = |n: i64| format!("https://koakuma.moe/g/{n}");
    db::add_source(&conn, ids[0], &url(10), "schale").unwrap();
    // One on E-Hentai whose number is lower than any here: never taken for an older version.
    db::add_source(&conn, ids[2], "https://e-hentai.org/g/5/abc5/", SITE).unwrap();
    let (port, key) = (free_port(), companion::new_key());
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let post = |p: &str, body: serde_json::Value| -> (u16, serde_json::Value) {
        let (status, reply) = http(port, "POST", p, &key, &body.to_string());
        (status, serde_json::from_str(&reply).unwrap())
    };
    let status = |n: i64| post("/api/status", serde_json::json!({"url": url(n)})).1;
    let newest = |id: i64| chain::newest_on_site(&conn, id).unwrap();

    // Its page lists newer ones: the newest is kept, for the button.
    assert_eq!(newest(ids[0]), None);
    post(
        "/api/status",
        serde_json::json!({"url": url(10), "newer": [url(30), url(20)]}),
    );
    assert_eq!(newest(ids[0]), Some(url(30)));
    assert_eq!(
        chain::newer_than_all(&conn, ids[0], &[ids[2]]).unwrap(),
        Some(url(30))
    );
    // Updates off and on again: its marker comes back, though the page count says nothing.
    chain::set_updates(&conn, ids[0], false).unwrap();
    chain::set_updates(&conn, ids[0], true).unwrap();
    assert!(internal::has(&conn, ids[0], internal::NEWER_VERSION).unwrap());

    let now = pandeh_core::now_ms();
    companion::want_newer(&conn, ids[0], &url(30), now).unwrap();
    // The same number on E-Hentai is another gallery.
    let eh = serde_json::json!({"url": "https://e-hentai.org/g/30/abc30/"});
    assert_eq!(
        post("/api/status", eh).1["download"],
        serde_json::Value::Null
    );
    let v = status(30);
    assert_eq!(
        (
            v["known"].as_str(),
            v["id"].as_i64(),
            v["download"].as_bool()
        ),
        (Some("older"), Some(ids[0]), Some(true))
    );
    assert_eq!(status(30)["download"], false, "once only");
    // A newer one still. Never an older one, nor another site's.
    let to = |to: String| {
        post(
            "/api/newest",
            serde_json::json!({"url": url(30), "newest": to}),
        )
        .0
    };
    assert_eq!(to(url(20)), 409);
    assert_eq!(to("https://e-hentai.org/g/40/abc40/".into()), 409);
    assert_eq!(to(url(40)), 200);
    assert_eq!(status(40)["download"], true);

    // Once it is here, the old copy goes to the delete queue, and nothing newer is left.
    db::add_source(&conn, ids[1], &url(40), "schale").unwrap();
    let marked = companion::mark_replaced(&conn, ids[1], "", 5).unwrap();
    let queued: Vec<i64> = pandeh_core::trash::queued(&conn)
        .unwrap()
        .iter()
        .map(|q| q.gallery_id)
        .collect();
    assert_eq!((marked.len(), queued), (1, vec![ids[0]]));
    assert_eq!(newest(ids[1]), None);
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM settings WHERE key LIKE 'newer_for:%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);

    // The page's previous version, downloaded without the button: replaced too.
    db::add_source(&conn, ids[3], &url(41), "schale").unwrap();
    assert_eq!(
        companion::mark_replaced(&conn, ids[3], &url(40), 6)
            .unwrap()
            .len(),
        1
    );
    // Linked to another gallery since: what was said of the first counts no more.
    chain::set_newest(&conn, ids[2], &url(50), Some(&url(51))).unwrap();
    assert_eq!(newest(ids[2]), None);
    db::add_source(&conn, ids[2], &url(50), "schale").unwrap();
    assert_eq!(newest(ids[2]), Some(url(51)));
}

#[test]
fn the_newest_version_asked_for_from_several_copies_replaces_them_all() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 6);
    let url = |n: i64| format!("https://exhentai.org/g/{n}/abc{n}/");
    let chained = |id: i64, gid: i64, first: i64, newest: i64| {
        db::add_source(&conn, id, &url(gid), EX_SITE).unwrap();
        pandeh_core::chain::record(&conn, id, gid, first, newest, &url(newest), 1).unwrap();
    };
    // Compared: version 3, the newest here; one linked to another gallery altogether; one
    // linked to nothing, whose updates are off; one gone from disk. Another is not among them.
    chained(ids[0], 3, 1, 5);
    chained(ids[1], 200, 200, 300);
    pandeh_core::chain::set_updates(&conn, ids[2], false).unwrap();
    conn.execute("UPDATE galleries SET missing=1 WHERE id=?1", [ids[3]])
        .unwrap();
    for (i, stars) in [(1, 2.0), (2, 4.0), (3, 3.0)] {
        tags::set_rating(&conn, ids[i], stars).unwrap();
    }
    tags::add(&conn, ids[3], "", "reread", tags::SOURCE_USER).unwrap();
    let newer =
        |newest, older: &[i64]| pandeh_core::chain::newer_than_all(&conn, newest, older).unwrap();
    assert_eq!(newer(ids[0], &ids[1..4]), Some(url(5)));
    // Not another gallery's newest, unless the newest copy is linked to none.
    chained(ids[4], 50, 50, 50);
    assert_eq!(newer(ids[4], &[ids[1]]), None);
    assert_eq!(newer(ids[2], &[ids[1]]), Some(url(300)));

    let now = pandeh_core::now_ms();
    companion::want_newer_for(&conn, &ids[..4], &url(5), now).unwrap();
    let (port, key) = (free_port(), companion::new_key());
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let post = |p: &str, body: serde_json::Value| -> serde_json::Value {
        serde_json::from_str(&http(port, "POST", p, &key, &body.to_string()).1).unwrap()
    };
    // Its page is opened, and a newer one still was uploaded: all of them are for that one.
    assert_eq!(
        post("/api/status", serde_json::json!({"url": url(5)}))["download"],
        true
    );
    post(
        "/api/newest",
        serde_json::json!({"url": url(5), "newest": url(6)}),
    );
    assert_eq!(
        post("/api/status", serde_json::json!({"url": url(6)}))["download"],
        true
    );
    // Asked for from one of them after that: it is still for all.
    companion::want_newer(&conn, ids[0], &url(6), now).unwrap();
    db::add_source(&conn, ids[5], &url(6), EX_SITE).unwrap();
    assert_eq!(
        companion::mark_replaced(&conn, ids[5], "", 5)
            .unwrap()
            .len(),
        3
    );
    let mut queued: Vec<i64> = pandeh_core::trash::queued(&conn)
        .unwrap()
        .iter()
        .map(|q| q.gallery_id)
        .collect();
    queued.sort_unstable();
    assert_eq!(queued, ids[..3]);
    // The nearest's rating of those that have one; the one gone from disk is forgotten, what
    // was yours on it kept.
    let count = |sql: &str, id: i64| -> f64 { conn.query_row(sql, [id], |r| r.get(0)).unwrap() };
    assert_eq!(
        count("SELECT rating FROM galleries WHERE id=?1", ids[5]),
        2.0
    );
    assert!(tags::for_gallery(&conn, ids[5])
        .unwrap()
        .iter()
        .any(|t| t.name == "reread"));
    assert_eq!(
        count(
            "SELECT CAST(COUNT(*) AS REAL) FROM galleries WHERE id=?1",
            ids[3]
        ),
        0.0
    );
}

#[test]
fn my_tags_exported_from_the_browser_wait_for_the_window() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let _conn = db::open(&path).unwrap();
    let (port, key) = (free_port(), companion::new_key());
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let page = r##"<script>var tagset_name = "Mine";</script><div id="usertags_outer"><div id="tagpreview_7" title="female:glasses">x</div><input id="tagweight_7" value="30"><input id="tagcolor_7" value="#FF0000"></div>"##;
    let post = |pages: serde_json::Value| {
        http(
            port,
            "POST",
            "/api/mytags",
            &key,
            &serde_json::json!({ "pages": pages }).to_string(),
        )
    };
    assert_eq!(post(serde_json::json!([])).0, 400);
    assert_eq!(
        post(serde_json::json!([
            page,
            "<p>This page requires you to log on.</p>"
        ]))
        .0,
        400
    );
    assert!(
        companion::take_mytags().is_none(),
        "nothing half read is offered"
    );
    let (status, reply) = post(serde_json::json!([page]));
    assert_eq!(status, 200, "{reply}");
    let sets = companion::take_mytags().unwrap();
    assert_eq!(
        (
            sets.len(),
            sets[0].name.as_str(),
            sets[0].tags[0].tag.as_str(),
            sets[0].tags[0].weight
        ),
        (1, "Mine", "female:glasses", 30)
    );
    assert!(companion::take_mytags().is_none());
}

#[test]
fn a_gallery_page_says_what_is_likely_here_by_its_title() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let ids = library(&conn, 2);
    let name = |id: i64, folder: &str, pages: i64| {
        conn.execute(
            "UPDATE galleries SET folder_name=?2, page_count=?3 WHERE id=?1",
            params![id, folder, pages],
        )
        .unwrap();
    };
    name(ids[0], "[Akane] Little Garden Stories [English]", 24);
    name(ids[1], "[Mizuho] Lantern Festival Nights [English]", 30);
    db::add_source(&conn, ids[1], "https://e-hentai.org/g/500/abcdef/", SITE).unwrap();
    let (port, key) = (free_port(), companion::new_key());
    let _server = companion::serve(path.clone(), port, key.clone(), |_| {}, |_, _| {}).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let status = |title: &str, jpn: &str, pages: i64| -> serde_json::Value {
        let body = serde_json::json!({"url": "https://e-hentai.org/g/900/aaaaaaaaaa/", "parent": "", "title": title, "title_jpn": jpn, "pages": pages});
        let (code, reply) = http(port, "POST", "/api/status", &key, &body.to_string());
        assert_eq!(code, 200, "{reply}");
        serde_json::from_str(&reply).unwrap()
    };
    let v = status("(C99) [Akane] Little Garden Stories [English]", "", 24);
    assert_eq!((&v["known"], &v["id"]), (&"likely".into(), &ids[0].into()));
    assert!(v["text"].as_str().unwrap().contains("Little Garden"), "{v}");
    // By the page's other title.
    let v = status(
        "Chiisana Niwa",
        "[Akane] Little Garden Stories [English]",
        24,
    );
    assert_eq!(v["known"], "likely");
    // A later gallery on the site with more pages.
    let v = status("[Mizuho] Lantern Festival Nights [English]", "", 52);
    assert_eq!((&v["known"], &v["id"]), (&"newer".into(), &ids[1].into()));
    assert!(
        v["text"].as_str().unwrap().contains("Likely a newer"),
        "{v}"
    );
    // Nothing like it; no title (a script before 1.65); and one marked for deletion.
    assert!(status("[Akane] Quiet Orchard [English]", "", 24)["known"].is_null());
    assert!(status("", "", 0)["known"].is_null());
    pandeh_core::trash::queue(&conn, ids[0]).unwrap();
    assert!(status("[Akane] Little Garden Stories [English]", "", 24)["known"].is_null());
}

#[test]
fn a_download_of_one_marked_for_deletion_is_linked_to_the_new_file() {
    use pandeh_lookup::companion;
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let ids = library(&conn, 1);
    let url = "https://exhentai.org/g/1/abc1/";
    db::add_source(&conn, ids[0], url, SITE).unwrap();
    pandeh_core::trash::queue(&conn, ids[0]).unwrap();
    let sent = companion::Sent::from_json(
        &serde_json::json!({"url": url, "title": "[Akane] Quiet Orchard", "pages": 9, "tags": []}),
    )
    .unwrap();
    assert_eq!(
        companion::receive(&conn, &sent, 0).unwrap(),
        companion::Outcome::Waiting
    );
    // A scan before it arrives does not give the page to the copy going away.
    companion::match_pending(&conn, 1).unwrap();
    assert_eq!(companion::waiting(&conn).unwrap().len(), 1);
}
