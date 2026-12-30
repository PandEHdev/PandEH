//! Newer versions downloaded by themselves, against a made-up site: what they may cost is
//! never exceeded, and only the pages a copy here lacks are fetched image by image.

use pandeh_core::rusqlite::{params, Connection};
use pandeh_core::{chain, db, filehash};
use pandeh_lookup::download::{self, Body, Fetch, Manager, Settings};
use pandeh_lookup::ehentai::{archive_link, archive_offer, archiver_url, Price};
use pandeh_lookup::newer::{self, Rules, Step, Way};
use pandeh_lookup::{Response, Transport};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = newer::DAY_MS;
const MIB: i64 = 1 << 20;
const SIGNED_IN: &str = "ipb_member_id=1; ipb_pass_hash=x; igneous=y";

/// Pages and pictures by address; galleries by number (size in bytes, newest version).
#[derive(Default)]
struct Site {
    pages: Mutex<HashMap<String, Vec<u8>>>,
    sizes: Mutex<HashMap<i64, (i64, i64)>>,
    /// When a gallery was posted (seconds), if it matters.
    posted: Mutex<HashMap<i64, i64>>,
    /// The answer to asking for an archive: None, the connection breaks.
    answer: Mutex<Option<String>>,
    asked: Mutex<Vec<(String, String)>>,
    read: Mutex<Vec<String>>,
}

impl Site {
    fn put(&self, url: &str, body: impl Into<Vec<u8>>) {
        self.pages.lock().unwrap().insert(url.into(), body.into());
    }
    /// A gallery with a newer version `gid`, its archive at `price` as the page writes it.
    fn gallery(&self, gid: i64, mib: i64, price: &str) {
        self.sizes.lock().unwrap().insert(gid, (mib * MIB, gid));
        self.put(&link(gid), format!("<a href=\"#\" onclick=\"return popUp('https://exhentai.org/archiver.php?gid={gid}&amp;token=abc{gid}',480,320)\">Archive Download</a>"));
        self.put(&archiver(gid), offer(gid, price, "5,000"));
    }
    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
    fn read(&self, part: &str) -> usize {
        let read = self.read.lock().unwrap();
        read.iter().filter(|u| u.contains(part)).count()
    }
}

fn link(gid: i64) -> String {
    format!("https://exhentai.org/g/{gid}/abc{gid}/")
}

fn archiver(gid: i64) -> String {
    format!("https://e-hentai.org/archiver.php?gid={gid}&token=abc{gid}")
}

fn offer(gid: i64, price: &str, funds: &str) -> String {
    let one = |kind: &str, label: &str, price: &str| {
        format!("<div style=\"float:left\"><div>Download Cost: &nbsp; <strong>{price}</strong></div><form action=\"{}\" method=\"post\"><div><input type=\"hidden\" name=\"dltype\" value=\"{kind}\" /><input type=\"submit\" name=\"dlcheck\" value=\"{label}\" /></div></form><p>Estimated Size: &nbsp; <strong>20.00 MiB</strong></p></div>", archiver(gid).replace('&', "&amp;"))
    };
    format!("<div id=\"db\"><h1>A Made-up Gallery</h1><p>Current Funds:</p><p>{funds} GP &nbsp; 77 Credits</p><div>{}{}</div></div>",
        one("org", "Download Original Archive", price), one("res", "Download Resample Archive", "1 GP"))
}

const READY: &str = "<p id=\"continue\"><a href=\"https://a.hath.network/archive/9/key/0/0\">Click here to continue</a></p><script>document.location = \"https://a.hath.network/archive/9/key/0/0\";</script>";

impl Transport for Site {
    fn get(&self, _: &str, _: Option<&str>) -> anyhow::Result<Response> {
        anyhow::bail!("not used")
    }
    fn post_json(&self, _: &str, body: &str, _: Option<&str>) -> anyhow::Result<Response> {
        let v: serde_json::Value = serde_json::from_str(body)?;
        let sizes = self.sizes.lock().unwrap();
        let list: Vec<_> = v["gidlist"].as_array().unwrap().iter().filter_map(|g| {
            let gid = g[0].as_i64()?;
            let (size, newest) = sizes.get(&gid)?;
            Some(serde_json::json!({"gid": gid, "token": format!("abc{gid}"), "title": format!("[Circle] Harbor Lights {gid}"), "title_jpn": "", "category": "Manga",
                "filecount": "3", "filesize": size, "posted": self.posted.lock().unwrap().get(&gid).map(|t| t.to_string()), "thumb": "", "tags": ["artist:nobody"], "rating": "4.5",
                "first_gid": 1, "current_gid": newest, "current_key": format!("abc{newest}")}))
        }).collect();
        Ok(Response {
            status: 200,
            body: serde_json::json!({ "gmetadata": list }).to_string(),
            retry_after: None,
        })
    }
}

impl Fetch for Site {
    fn open(&self, url: &str, _: u64) -> anyhow::Result<Body> {
        self.read.lock().unwrap().push(url.into());
        let data = self.pages.lock().unwrap().get(url).cloned();
        Ok(Body {
            status: if data.is_some() { 200 } else { 404 },
            total: None,
            content_type: String::new(),
            range_start: None,
            range_note: String::new(),
            file_name: None,
            reader: Box::new(Cursor::new(data.unwrap_or_default())),
        })
    }
    fn submit(&self, url: &str, form: &str, cookie: Option<&str>) -> anyhow::Result<(u16, String)> {
        assert!(cookie.is_some_and(|c| c.contains("ipb_member_id")));
        self.asked.lock().unwrap().push((url.into(), form.into()));
        match self.answer.lock().unwrap().clone() {
            Some(a) => Ok((200, a)),
            None => anyhow::bail!("the connection broke"),
        }
    }
}

/// A library with one gallery per number, linked to it, whose newest version is number + 100.
fn library(numbers: &[i64]) -> (tempfile::TempDir, Connection) {
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let dir = tmp.path().join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let root = db::add_root(
        &conn,
        "library",
        dir.to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    for n in numbers {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
             VALUES (?1, ?2, ?2, ?2, ?2, 2, ?3, 0, 0)",
            params![root, format!("Harbor Lights {n}"), n * MIB],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        db::add_source(&conn, id, &link(*n), "exhentai").unwrap();
        conn.execute("DELETE FROM gallery_chain WHERE gallery_id=?1", [id])
            .unwrap();
        conn.execute(
            "INSERT INTO gallery_chain(gallery_id, gid, first_gid, current_gid, current_url, checked_at) VALUES (?1, ?2, ?2, ?3, ?4, 1)",
            params![id, n, n + 100, link(n + 100)],
        )
        .unwrap();
    }
    db::set_setting(&conn, newer::ON, "1").unwrap();
    (tmp, conn)
}

fn site() -> Site {
    let s = Site::default();
    s.put("https://a.hath.network/archive/9/key/0/0", "<p>The file was successfully prepared, and is ready for download.</p><a href=\"/archive/9/key/0/0?start=1\">Click Here To Start Downloading</a>");
    *s.answer.lock().unwrap() = Some(READY.into());
    s
}

fn step(conn: &Connection, s: &Site, rules: &Rules, now: i64) -> Step {
    newer::step(conn, s, s, Some(SIGNED_IN), rules, now, &|| {}).unwrap()
}

fn finish_all(conn: &Connection) {
    conn.execute("UPDATE downloads SET state='done'", [])
        .unwrap();
}

#[test]
fn the_archive_page_is_read_strictly() {
    let page = archiver(9);
    let o = archive_offer(&offer(9, "1,234 GP", "98,765"), &page).unwrap();
    assert_eq!((o.price, o.funds), (Price::Gp(1234), Some(98_765)));
    assert_eq!(o.action, page);
    assert_eq!(o.form, "dltype=org&dlcheck=Download+Original+Archive");
    assert_eq!(
        archive_offer(&offer(9, "Free!", "0"), &page).unwrap().price,
        Price::Free
    );
    // Not a price in GP: no offer, never a guess (the resample's "1 GP" is not the original's).
    for odd in [
        "N/A",
        "12 Credits",
        "GP",
        "",
        "1.5 GP",
        "-3 GP",
        "about 5 GP",
    ] {
        assert_eq!(archive_offer(&offer(9, odd, "5,000"), &page), None, "{odd}");
    }
    // A form that leads elsewhere, or to another gallery.
    let html = offer(9, "5 GP", "5,000");
    assert_eq!(
        archive_offer(
            &html.replace("https://e-hentai.org/", "https://example.com/"),
            &page
        ),
        None
    );
    assert_eq!(archive_offer(&html.replace("gid=9", "gid=8"), &page), None);
    let own = |h: &str| archiver_url(h, "exhentai.org", 9);
    assert_eq!(
        own("onclick=\"return popUp('https://exhentai.org/archiver.php?gid=9&amp;token=ab',1,2)\"")
            .as_deref(),
        Some("https://exhentai.org/archiver.php?gid=9&token=ab")
    );
    assert_eq!(
        own("'https://example.com/archiver.php?gid=9&token=ab'"),
        None
    );
    assert_eq!(
        own("'https://exhentai.org/archiver.php?gid=8&token=ab'"),
        None
    );
    assert_eq!(
        archive_link(READY).as_deref(),
        Some("https://a.hath.network/archive/9/key/0/0")
    );
    assert_eq!(
        archive_link("<a href=\"https://hath.network.example.com/archive/9/key/0/0\">"),
        None
    );
}

#[test]
fn archives_are_bought_one_at_a_time_within_the_limits() {
    let (_tmp, conn) = library(&[1, 2, 3, 4]);
    let s = site();
    s.gallery(101, 10, "200 GP");
    s.gallery(102, 40, "2,400 GP");
    s.gallery(103, 30, "600 GP");
    s.gallery(104, 30, "700 GP");
    let rules = Rules {
        gallery_gp: 1000,
        day_gp: 1000,
        ..Rules::default()
    };
    // The first can't cost over the limit whatever its page does: the 10 MiB one.
    let Step::Queued(what) = step(&conn, &s, &rules, NOW) else {
        panic!()
    };
    assert!(
        what.contains("Harbor Lights 101") && what.contains("200 GP"),
        "{what}"
    );
    assert_eq!(newer::spent(&conn, NOW).unwrap(), 200);
    let rows = download::list(&conn).unwrap();
    assert_eq!(
        rows[0].url,
        "https://a.hath.network/archive/9/key/0/0?start=1"
    );
    assert_eq!(
        rows[0].note,
        "A newer version of Harbor Lights 1, which is in your library"
    );
    assert_eq!(rows[0].state, "queued");
    // Its page was opened once first, which has the server prepare the file.
    assert_eq!(s.read("hath.network"), 1);
    // One at a time.
    assert!(matches!(step(&conn, &s, &rules, NOW + 1), Step::Wait(..)));
    assert_eq!(s.asked(), 1);
    // Failed after it was paid for: nothing more is bought.
    conn.execute("UPDATE downloads SET state='failed', error='x'", [])
        .unwrap();
    assert!(matches!(step(&conn, &s, &rules, NOW + 2), Step::Wait(..)));
    finish_all(&conn);
    // Then the newest upload first: 104.
    assert!(matches!(step(&conn, &s, &rules, NOW + 3), Step::Queued(_)));
    finish_all(&conn);
    assert_eq!(newer::spent(&conn, NOW + 3).unwrap(), 900);
    // 103 doesn't fit in what is left of the day: until the first 200 are a day old.
    assert!(matches!(step(&conn, &s, &rules, NOW + 4), Step::Wait(until, _) if until == NOW + DAY));
    assert_eq!(s.asked(), 2);
    // A day on they are not counted, and 102 is over the limit for one.
    assert!(matches!(
        step(&conn, &s, &rules, NOW + DAY + 5),
        Step::Queued(_)
    ));
    finish_all(&conn);
    assert!(matches!(
        step(&conn, &s, &rules, NOW + DAY + 6),
        Step::Skipped(_)
    ));
    assert_eq!(step(&conn, &s, &rules, NOW + DAY + 7), Step::Idle);
    assert_eq!(newer::over_limit(&conn, &rules).unwrap(), 1);
    assert_eq!(s.asked(), 3);
    // Until the limit is raised over its price.
    let more = Rules {
        gallery_gp: 3000,
        day_gp: 5000,
        ..rules
    };
    assert!(matches!(
        step(&conn, &s, &more, NOW + DAY + 8),
        Step::Queued(_)
    ));
}

#[test]
fn the_size_for_a_day_is_held_to() {
    let (_tmp, conn) = library(&[1, 2, 3, 4]);
    let s = site();
    for (gid, mib) in [(104, 900), (103, 40), (102, 70), (101, 50)] {
        s.gallery(gid, mib, "Free!");
    }
    newer::price_is_shown(&conn, NOW).unwrap();
    let rules = Rules {
        day_bytes: 100 * MIB,
        ..Rules::default()
    };
    let queued = |now: i64, rules: &Rules, gid: &str| {
        let got = step(&conn, &s, rules, now);
        assert!(
            matches!(&got, Step::Queued(w) if w.contains(gid)),
            "{got:?}"
        );
        finish_all(&conn);
    };
    // Larger than a whole day's: passed over once, without opening it, and not in the way.
    assert!(matches!(step(&conn, &s, &rules, NOW), Step::Skipped(_)));
    assert_eq!(newer::over_limit(&conn, &rules).unwrap(), 1);
    queued(NOW + 1, &rules, "103");
    // 60 MiB left: not the 70 MiB one, but the next.
    queued(NOW + 2, &rules, "101");
    assert_eq!(newer::got_today(&conn, NOW + 2).unwrap(), (2, 90 * MIB));
    let got = step(&conn, &s, &rules, NOW + 3);
    assert!(
        matches!(got, Step::Wait(until, _) if until == NOW + 2 + DAY),
        "{got:?}"
    );
    assert_eq!(s.read("gid=102") + s.read("gid=104"), 0);
    // Off the downloads list, they count the same.
    conn.execute("DELETE FROM downloads", []).unwrap();
    assert!(matches!(step(&conn, &s, &rules, NOW + 4), Step::Wait(..)));
    queued(NOW + 2 + DAY, &rules, "102");
    // The large one is taken once the limit is raised over it.
    assert_eq!(step(&conn, &s, &rules, NOW + 3 + DAY), Step::Idle);
    let more = Rules {
        day_bytes: 1000 * MIB,
        ..rules
    };
    queued(NOW + 4 + DAY, &more, "104");
}

#[test]
fn nothing_unclear_is_ever_paid() {
    let rules = Rules::default();
    let run = |price: &str, funds: &str, mib: i64| {
        let (_tmp, conn) = library(&[1]);
        let s = site();
        s.gallery(101, mib, price);
        s.put(&archiver(101), offer(101, price, funds));
        let got = step(&conn, &s, &rules, NOW);
        assert_eq!(
            (s.asked(), newer::spent(&conn, NOW).unwrap()),
            (0, 0),
            "{price}"
        );
        got
    };
    assert!(matches!(run("300 Credits", "5,000", 10), Step::Stopped(_)));
    assert!(matches!(run("N/A", "5,000", 10), Step::Stopped(_)));
    // Far too little for its size: misread.
    assert!(matches!(run("3 GP", "5,000", 30), Step::Stopped(_)));
    // Too little GP: the site would take Credits.
    assert!(matches!(run("300 GP", "299", 10), Step::Wait(..)));
    // The highest price it can have is over the limit, and the price page hasn't been seen lately.
    assert!(matches!(run("300 GP", "5,000", 400), Step::Wait(..)));

    // Signed out, turned off meanwhile, or a record that can't be read.
    let (_tmp, conn) = library(&[1]);
    let s = site();
    s.gallery(101, 10, "200 GP");
    assert!(matches!(
        newer::step(&conn, &s, &s, None, &rules, NOW, &|| {}).unwrap(),
        Step::Wait(..)
    ));
    db::set_setting(&conn, newer::ON, "0").unwrap();
    assert_eq!(step(&conn, &s, &rules, NOW), Step::Idle);
    db::set_setting(&conn, newer::ON, "1").unwrap();
    db::set_setting(&conn, "newer_gp", "nonsense").unwrap();
    assert!(newer::step(&conn, &s, &s, Some(SIGNED_IN), &rules, NOW, &|| {}).is_err());
    assert_eq!(s.asked(), 0);
}

#[test]
fn only_free_ones_never_costs_anything() {
    let (_tmp, conn) = library(&[1, 2, 3, 4, 5, 6]);
    let s = site();
    for (gid, price) in [
        (106, "Free!"),
        (105, "Free!"),
        (104, "600 GP"),
        (103, "600 GP"),
        (102, "600 GP"),
        (101, "600 GP"),
    ] {
        s.gallery(gid, 30, price);
    }
    let rules = Rules {
        free_only: true,
        ..Rules::default()
    };
    // No page is opened until the user says the site shows prices.
    assert!(matches!(step(&conn, &s, &rules, NOW), Step::Wait(..)));
    assert_eq!(s.read("archiver"), 0);
    newer::price_is_shown(&conn, NOW).unwrap();
    for i in 1..=2 {
        assert!(matches!(step(&conn, &s, &rules, NOW + i), Step::Queued(w) if w.contains("free")));
        finish_all(&conn);
    }
    // The free amount is used up: three looks, then a rest. Nothing is asked for.
    for i in 3..=5 {
        assert!(matches!(step(&conn, &s, &rules, NOW + i), Step::Skipped(_)));
    }
    assert!(
        matches!(step(&conn, &s, &rules, NOW + 6), Step::Wait(until, _) if until == NOW + 3 + DAY / 4)
    );
    assert_eq!((s.asked(), newer::spent(&conn, NOW + 6).unwrap()), (2, 0));
    // A day later there is more: the newest that wasn't free goes first.
    s.gallery(104, 30, "Free!");
    assert!(
        matches!(step(&conn, &s, &rules, NOW + DAY + 10), Step::Queued(w) if w.contains("104"))
    );
    assert_eq!(newer::spent(&conn, NOW + DAY + 10).unwrap(), 0);
}

#[test]
fn the_free_amount_of_a_week_is_counted_from_the_downloads() {
    let (_tmp, conn) = library(&[1, 2, 3, 4]);
    let s = site();
    for (gid, mib, days) in [
        (104, 3000, 5),
        (103, 400, 40),
        (102, 10, 364),
        (101, 10, 366),
    ] {
        s.gallery(gid, mib, "Free!");
        s.posted
            .lock()
            .unwrap()
            .insert(gid, (NOW - days * DAY) / 1000);
    }
    newer::price_is_shown(&conn, NOW).unwrap();
    let rules = Rules {
        free_only: true,
        free_gb: 5,
        day_bytes: 100 * newer::GB,
        ..Rules::default()
    };
    // Archives of the user's own: 4 GB six days ago, one over a week ago, and the same one
    // twice. What came image by image, or from another site, is no archive of the site's.
    let add = |url: &str, days: i64, bytes: i64, mode: &str| {
        conn.execute(
            "INSERT INTO downloads(url, name, state, bytes_total, added_at, mode) VALUES (?1, 'x', 'done', ?2, ?3, ?4)",
            params![url, bytes, NOW - days * DAY, mode],
        )
        .unwrap();
    };
    let a = "https://a.hath.network/archive";
    add(&format!("{a}/901/k/0/0?start=1"), 6, 4 * newer::GB, "");
    add(&format!("{a}/902/k/0/0?start=1"), 8, 9 * newer::GB, "");
    add(&format!("{a}/903/k/0/0?start=1"), 5, newer::GB / 4, "");
    add(&format!("{a}/903/k/0/0?start=1"), 5, newer::GB / 4, "");
    add(
        "https://exhentai.org/g/904/abc904/",
        1,
        9 * newer::GB,
        "images",
    );
    add("https://files.example.com/905.zip", 1, 9 * newer::GB, "");
    let used = |now: i64| newer::archives_week(&conn, now).unwrap();
    assert_eq!(used(NOW), 4 * newer::GB + newer::GB / 4);

    // 0.75 GB left: not the 3 GB one, but the next.
    let got = step(&conn, &s, &rules, NOW);
    assert!(
        matches!(&got, Step::Queued(w) if w.contains("103")),
        "{got:?}"
    );
    assert_eq!(s.read("gid=104"), 0);
    conn.execute(
        "UPDATE downloads SET state='done', added_at=?1, bytes_total=?2 WHERE state<>'done'",
        params![NOW, newer::GB / 2],
    )
    .unwrap();
    let got = step(&conn, &s, &rules, NOW + 1);
    assert!(
        matches!(&got, Step::Queued(w) if w.contains("102")),
        "{got:?}"
    );
    conn.execute(
        "UPDATE downloads SET state='done', added_at=?1, bytes_total=?2 WHERE state<>'done'",
        params![NOW, 10 * MIB],
    )
    .unwrap();
    // The 3 GB one fits once the 4 GB are a week old. 101 is over a year old: never opened.
    let got = step(&conn, &s, &rules, NOW + 2);
    assert!(
        matches!(got, Step::Wait(until, _) if until == NOW + DAY),
        "{got:?}"
    );
    assert!(matches!(step(&conn, &s, &rules, NOW + DAY + 1), Step::Queued(w) if w.contains("104")));
    finish_all(&conn);
    // Only the one posted over a year ago is left, and it is never opened.
    let plenty = Rules {
        free_gb: 50,
        ..rules
    };
    let got = step(&conn, &s, &plenty, NOW + DAY + 2);
    assert!(
        matches!(&got, Step::Wait(_, w) if w.contains("over a year ago")),
        "{got:?}"
    );
    assert_eq!(s.read("gid=101"), 0);
    // All used: until the oldest is a week old.
    let got = step(
        &conn,
        &s,
        &Rules {
            free_gb: 4,
            ..rules
        },
        NOW + 3,
    );
    assert!(
        matches!(got, Step::Wait(..)) && s.read("gid=101") == 0,
        "{got:?}"
    );
}

#[test]
fn archives_taken_off_the_list_still_count() {
    let (_tmp, conn) = library(&[]);
    let now = pandeh_core::now_ms();
    for (gid, days, bytes) in [(901, 6, 700), (902, 1, 30), (903, 9, 5)] {
        conn.execute(
            "INSERT INTO downloads(url, name, state, bytes_total, added_at) VALUES (?1, 'x', 'done', ?2, ?3)",
            params![format!("https://a.hath.network/archive/{gid}/k/0/0?start=1"), bytes, now - days * DAY],
        )
        .unwrap();
    }
    assert_eq!(newer::archives_week(&conn, now).unwrap(), 730);
    assert_eq!(download::clear_finished(&conn, None).unwrap(), 3);
    assert_eq!(newer::archives_week(&conn, now).unwrap(), 730);
    // And stop counting when they are a week old.
    assert_eq!(newer::archives_week(&conn, now + 2 * DAY).unwrap(), 30);
}

/// The page as both sites write it: ExHentai's has no funds, and its price is not them.
fn as_written(host: &str, price: &str) -> String {
    let funds = if host == "e-hentai.org" {
        "<p>Current Funds:</p><p>26,098 GP [<a href=\"https://ehwiki.org/wiki/Gallery_Points\" target=\"ehwiki\">?</a>] &nbsp; 1,486 Credits [<a href=\"https://ehwiki.org/wiki/Credits\" target=\"ehwiki\">?</a>]</p>"
    } else {
        ""
    };
    let one = |kind: &str, label: &str, price: &str| {
        format!("<div style=\"width:180px; float:left\">\n<div style=\"text-align:center; margin-top:4px\">Download Cost: &nbsp; <strong>{price}</strong></div>\n\n<form action=\"https://{host}/archiver.php?gid=101&amp;token=abc101\" method=\"post\">\n<input type=\"hidden\" name=\"dltype\" value=\"{kind}\" />\n<div style=\"margin:3px auto\"><input type=\"submit\" name=\"dlcheck\" value=\"{label}\" style=\"width:180px\" /></div>\n</form>\n\n<p>Estimated Size: &nbsp; <strong>30.0 MiB</strong></p>\n</div>")
    };
    format!("<title>Archiver</title><div id=\"db\">\n<h1>5 GP Harbor Lights</h1>\n{funds}\n<div>{}{}</div></div><form id=\"hathdl_form\" action=\"https://{host}/archiver.php?gid=101&amp;token=abc101\" method=\"post\"><input type=\"hidden\" id=\"hathdl_xres\" name=\"hathdl_xres\" value=\"\" /></form>",
        one("org", "Download Original Archive", price), one("res", "Download Resample Archive", "40 GP"))
}

#[test]
fn archives_go_through_e_hentai_where_they_can() {
    let on = |host: &str| format!("https://{host}/archiver.php?gid=101&token=abc101");
    let (eh, ex) = (on("e-hentai.org"), on("exhentai.org"));
    let funds = |host: &str, at: &str| {
        let o = archive_offer(&as_written(host, "600 GP"), at).unwrap();
        assert_eq!((o.price, o.action.as_str()), (Price::Gp(600), at));
        o.funds
    };
    assert_eq!(funds("e-hentai.org", &eh), Some(26_098));
    assert_eq!(funds("exhentai.org", &ex), None);

    let run = |on_eh: &str, price: &str| {
        let (_tmp, conn) = library(&[1]);
        let s = site();
        s.gallery(101, 30, price);
        s.put(&eh, on_eh);
        s.put(&ex, as_written("exhentai.org", price));
        let got = step(&conn, &s, &Rules::default(), NOW);
        let asked: Vec<String> = s
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.0.clone())
            .collect();
        let spent = newer::spent(&conn, NOW).unwrap();
        (got, asked, s.read("exhentai.org/archiver"), spent)
    };
    // E-Hentai has it: ExHentai's archive page isn't opened.
    let (got, asked, on_ex, spent) = run(&as_written("e-hentai.org", "600 GP"), "600 GP");
    assert!(matches!(got, Step::Queued(_)), "{got:?}");
    assert_eq!((asked, on_ex, spent), (vec![eh.clone()], 0, 600));
    // Only ExHentai has it. Free: taken there, though that page doesn't show the GP.
    let gone = "This gallery is unavailable.";
    let (got, asked, on_ex, spent) = run(gone, "Free!");
    assert!(matches!(got, Step::Queued(_)), "{got:?}");
    assert_eq!((asked, on_ex, spent), (vec![ex.clone()], 1, 0));
    // For GP: not paid, as it could go into Credits.
    let (got, asked, _, spent) = run(gone, "600 GP");
    assert!(matches!(got, Step::Skipped(_)), "{got:?}");
    assert_eq!((asked.len(), spent), (0, 0));
    // The page was skipped, so it is bought already: not a second time on ExHentai.
    let (got, asked, on_ex, _) = run(READY, "600 GP");
    assert!(matches!(got, Step::Stopped(_)), "{got:?}");
    assert_eq!((asked.len(), on_ex), (0, 0));
}

#[test]
fn a_lost_answer_counts_as_paid_and_stops() {
    let (_tmp, conn) = library(&[1, 2]);
    let s = site();
    s.gallery(101, 10, "200 GP");
    s.gallery(102, 11, "220 GP");
    *s.answer.lock().unwrap() = None;
    let rules = Rules::default();
    assert!(matches!(step(&conn, &s, &rules, NOW), Step::Stopped(_)));
    assert_eq!(newer::spent(&conn, NOW).unwrap(), 200);
    assert!(matches!(step(&conn, &s, &rules, NOW + 1), Step::Stopped(_)));
    // Carried on: the other one, never the same again.
    newer::carry_on(&conn).unwrap();
    *s.answer.lock().unwrap() =
        Some("You do not have enough funds to download this archive.".into());
    assert!(matches!(step(&conn, &s, &rules, NOW + 2), Step::Wait(..)));
    assert_eq!(
        newer::spent(&conn, NOW).unwrap(),
        200,
        "refused, so not paid"
    );
    assert!(s.asked.lock().unwrap()[1].0.contains("gid=102"));
    newer::try_again(&conn).unwrap();
    assert!(newer::waiting(&conn, &rules, NOW)
        .unwrap()
        .iter()
        .all(|w| w.newest == 102));
}

#[test]
fn a_site_set_to_skip_the_price_is_counted_at_its_worst_and_stops() {
    let (_tmp, conn) = library(&[1, 2]);
    let s = site();
    s.gallery(101, 10, "");
    s.gallery(102, 500, "");
    s.put(&archiver(101), READY);
    s.put(&archiver(102), READY);
    let rules = Rules::default();
    assert!(
        matches!(step(&conn, &s, &rules, NOW), Step::Stopped(w) if w.contains("Manual Select"))
    );
    let spent = newer::spent(&conn, NOW).unwrap();
    assert!((600..=rules.gallery_gp).contains(&spent), "{spent}");
    // What was bought is downloaded; the big one's page was never opened.
    assert_eq!(download::list(&conn).unwrap().len(), 1);
    assert_eq!((s.read("gid=102"), s.asked()), (0, 0));
}

#[test]
fn only_wanted_galleries_wait_and_the_newest_version_is_got() {
    let (_tmp, conn) = library(&[1, 2, 3]);
    let id = |n: i64| -> i64 {
        conn.query_row(
            "SELECT gallery_id FROM gallery_chain WHERE gid=?1",
            [n],
            |r| r.get(0),
        )
        .unwrap()
    };
    conn.execute(
        "INSERT INTO delete_queue(gallery_id, added_at, reason) VALUES (?1, 0, '')",
        [id(2)],
    )
    .unwrap();
    pandeh_core::internal::set(&conn, id(3), pandeh_core::internal::HIDDEN, true).unwrap();
    let list = chain::waiting(&conn).unwrap();
    assert_eq!(list.iter().map(|w| w.newest).collect::<Vec<_>>(), [101]);
    // A version newer still came out since: that one, not the one known of.
    let s = site();
    s.gallery(101, 10, "200 GP");
    s.gallery(150, 12, "240 GP");
    s.sizes.lock().unwrap().insert(101, (10 * MIB, 150));
    assert!(
        matches!(step(&conn, &s, &Rules::default(), NOW), Step::Queued(w) if w.contains("150"))
    );
    assert_eq!(download::list(&conn).unwrap()[0].gallery_url, link(150));
}

fn picture(n: u8, len: usize) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
    v.extend((0..len).map(|i| (i as u8).wrapping_mul(7).wrapping_add(n)));
    v
}

/// The gallery's page list: (code, name) for each page, and each page's picture.
fn list_page(s: &Site, gid: i64, pages: &[(String, &str)]) {
    let mut html = format!(
        "<p class=\"gpc\">Showing 1 - {0} of {0} images</p>",
        pages.len()
    );
    for (i, (code, name)) in pages.iter().enumerate() {
        let n = i + 1;
        html.push_str(&format!("<a href=\"https://exhentai.org/s/{code}/{gid}-{n}\"><div title=\"Page {n}: {name}\"></div></a>"));
        s.put(
            &format!("https://exhentai.org/s/{code}/{gid}-{n}"),
            format!("<img id=\"img\" src=\"https://h.hath.network/i/{code}.jpg\">"),
        );
        s.put(
            &format!("https://h.hath.network/i/{code}.jpg"),
            picture(200 + n as u8, 300),
        );
    }
    s.put(&link(gid), html);
}

#[test]
fn image_by_image_only_the_new_pages_are_fetched() {
    std::env::set_var("PANDEH_IMAGE_GAP_MS", "1");
    std::env::set_var("PANDEH_TEST_SESSION", SIGNED_IN);
    // Originals here (from an archive), then the site's resized pictures (an image download).
    // Then originals again, with the new version's added page a WebP and original files asked
    // for: the old pages stay the JPEGs they are, and only the WebP's original is fetched.
    // And an image download whose files are numbered, as their names alone don't sort in order.
    for (resized, webp, names) in [
        (false, false, ["a.jpg", "b.jpg"]),
        (true, false, ["a.jpg", "b.jpg"]),
        (true, false, ["1_a.jpg", "2_b.jpg"]),
        (false, true, ["a.jpg", "b.jpg"]),
    ] {
        let (tmp, conn) = library(&[1]);
        let id: i64 = conn
            .query_row("SELECT id FROM galleries", [], |r| r.get(0))
            .unwrap();
        let here = tmp.path().join("library/Harbor Lights 1");
        std::fs::create_dir_all(&here).unwrap();
        let originals = [picture(1, 900), picture(2, 900)];
        let codes: Vec<String> = originals
            .iter()
            .map(|o| filehash::sha1_hex(o)[..10].to_string())
            .collect();
        let mine: Vec<Vec<u8>> = if resized {
            vec![picture(3, 400), picture(4, 400)]
        } else {
            originals.to_vec()
        };
        for (i, (name, data)) in names.iter().zip(&mine).enumerate() {
            std::fs::write(here.join(name), data).unwrap();
            conn.execute("INSERT INTO pages(gallery_id, idx, filename, width, height, size_bytes, mtime) VALUES (?1, ?2, ?3, 1, 1, ?4, 0)", params![id, i as i64, name, data.len() as i64]).unwrap();
        }
        if resized {
            pandeh_core::internal::set(&conn, id, pandeh_core::internal::IMAGE_DOWNLOAD, true)
                .unwrap();
        }
        // The library was moved since its folder was added.
        let dir = tmp.path().join("library");
        conn.execute(
            "UPDATE roots SET path=?1",
            [tmp.path().join("before").to_str()],
        )
        .unwrap();
        let root: i64 = conn
            .query_row("SELECT id FROM roots", [], |r| r.get(0))
            .unwrap();
        db::set_root_path(&conn, root, dir.to_str().unwrap()).unwrap();
        let s = Arc::new(site());
        s.sizes.lock().unwrap().insert(101, (MIB, 101));
        s.put("https://e-hentai.org/home.php", "<p>You are currently at <strong>1</strong> towards your account limit of <strong>5,000</strong>.</p>");
        list_page(
            &s,
            1,
            &[(codes[0].clone(), "a.png"), (codes[1].clone(), "b.png")],
        );
        // The new version: a new page first, the second page renamed, the first replaced.
        list_page(
            &s,
            101,
            &[
                (
                    "aaaaaaaaaa".into(),
                    if webp { "new.webp" } else { "new.jpg" },
                ),
                (codes[1].clone(), "02.jpg"),
                ("bbbbbbbbbb".into(), "a.jpg"),
            ],
        );
        let full = "https://exhentai.org/fullimg/101/1/key/new.webp";
        let mut original = b"RIFF\x40\0\0\0WEBPVP8 ".to_vec();
        original.extend([7; 60]);
        if webp {
            s.put(
                "https://exhentai.org/s/aaaaaaaaaa/101-1",
                format!("<img id=\"img\" src=\"https://h.hath.network/i/aaaaaaaaaa.jpg\"><a href=\"{full}\">Download original 1280 x 1808 1.2 MiB</a>"),
            );
            s.put(full, original.clone());
        }
        let rules = Rules {
            way: Way::Images,
            ..Rules::default()
        };
        assert!(matches!(step(&conn, &s, &rules, NOW), Step::Queued(_)));
        let out = tmp.path().join("downloads");
        let mgr = Manager::start(
            tmp.path().join("index.db"),
            s.clone(),
            Settings {
                dir: out.clone(),
                image_originals: webp,
                ..Settings::default()
            },
            true,
            |_| {},
        )
        .unwrap();
        for _ in 0..600 {
            if download::list(&conn).unwrap()[0].state != "queued"
                && download::list(&conn).unwrap()[0].state != "active"
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let row = download::list(&conn).unwrap().remove(0);
        assert_eq!((row.state.as_str(), row.error.as_str()), ("done", ""));
        drop(mgr);
        // Under the new version's name, its pages in its order, the shared one from here.
        assert!(
            row.dest.ends_with("[Circle] Harbor Lights 101.zip"),
            "{}",
            row.dest
        );
        let mut zip =
            zip::ZipArchive::new(std::fs::File::open(Path::new(&row.dest)).unwrap()).unwrap();
        assert_eq!(zip.len(), 3);
        let mut shared = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_index(1).unwrap(), &mut shared).unwrap();
        assert_eq!(shared, mine[1]);
        assert_eq!(s.read(&format!("/i/{}", codes[1])), 0);
        let shown = if webp { 0 } else { 1 };
        assert_eq!(
            (s.read("/i/aaaaaaaaaa"), s.read("/i/bbbbbbbbbb"), s.asked()),
            (shown, 1, 0)
        );
        if webp {
            let packed: Vec<String> = zip.file_names().map(|n| n.unwrap().to_string()).collect();
            let has = |ext: &str| packed.iter().filter(|n| n.ends_with(ext)).count();
            assert_eq!((has(".webp"), has(".jpg")), (1, 2), "{packed:?}");
            let mut new = Vec::new();
            std::io::Read::read_to_end(&mut zip.by_index(0).unwrap(), &mut new).unwrap();
            assert_eq!((new, s.read(full)), (original, 1));
        }
        // The copy here is as it was.
        assert_eq!(std::fs::read(here.join(names[0])).unwrap(), mine[0]);
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    }
}

/// Four pages in the copy `n`, and its newest version's list: those, with `new` pages more.
fn with_pages(tmp: &Path, conn: &Connection, s: &Site, n: i64, new: usize) {
    let id: i64 = conn
        .query_row(
            "SELECT id FROM galleries WHERE folder_name=?1",
            [format!("Harbor Lights {n}")],
            |r| r.get(0),
        )
        .unwrap();
    let here = tmp.join(format!("library/Harbor Lights {n}"));
    std::fs::create_dir_all(&here).unwrap();
    let mut pages: Vec<(String, &str)> = Vec::new();
    for i in 0..4u8 {
        let data = picture(i + 10 * n as u8, 500);
        let name = format!("{i}.jpg");
        std::fs::write(here.join(&name), &data).unwrap();
        conn.execute("INSERT INTO pages(gallery_id, idx, filename, width, height, size_bytes, mtime) VALUES (?1, ?2, ?3, 1, 1, ?4, 0)", params![id, i, name, data.len() as i64]).unwrap();
        pages.push((filehash::sha1_hex(&data)[..10].to_string(), "same.jpg"));
    }
    for i in 0..new {
        pages.push((format!("{:010x}", i + 1), "new.webp"));
    }
    list_page(s, n + 100, &pages);
}

fn mode(conn: &Connection, gid: i64) -> String {
    conn.query_row(
        "SELECT mode FROM downloads WHERE gallery_url LIKE ?1",
        [format!("%/g/{gid}/%")],
        |r| r.get(0),
    )
    .unwrap()
}

fn choose(conn: &Connection, n: i64, way: &str) {
    use pandeh_core::internal;
    let id: i64 = conn
        .query_row(
            "SELECT id FROM galleries WHERE folder_name=?1",
            [format!("Harbor Lights {n}")],
            |r| r.get(0),
        )
        .unwrap();
    internal::set_update_way(conn, id, Some(way)).unwrap();
}

#[test]
fn a_gallery_is_got_the_way_chosen_for_it() {
    use pandeh_core::internal::{UPDATE_BY_ARCHIVE, UPDATE_BY_IMAGES};
    for all in [Way::Archive, Way::Images, Way::Each] {
        let (_tmp, conn) = library(&[1, 2]);
        let s = site();
        s.gallery(101, 10, "Free!");
        s.gallery(102, 10, "Free!");
        newer::price_is_shown(&conn, NOW).unwrap();
        choose(&conn, 1, UPDATE_BY_ARCHIVE);
        choose(&conn, 2, UPDATE_BY_IMAGES);
        // The last choice is the one that holds.
        choose(&conn, 1, UPDATE_BY_IMAGES);
        choose(&conn, 1, UPDATE_BY_ARCHIVE);
        let rules = Rules {
            way: all,
            free_only: true,
            ..Rules::default()
        };
        assert!(matches!(step(&conn, &s, &rules, NOW), Step::Queued(_)));
        assert_eq!((mode(&conn, 102).as_str(), s.asked()), ("images", 0));
        finish_all(&conn);
        assert!(matches!(step(&conn, &s, &rules, NOW + 1), Step::Queued(_)));
        assert_eq!((mode(&conn, 101).as_str(), s.asked()), ("", 1));
    }
}

#[test]
fn each_is_got_the_way_that_suits_it() {
    let (tmp, conn) = library(&[1, 2]);
    let s = site();
    s.gallery(101, 10, "Free!");
    s.gallery(102, 10, "Free!");
    newer::price_is_shown(&conn, NOW).unwrap();
    // 102 is one page longer; of 101 half the pages are new, and its page has the archive too.
    with_pages(tmp.path(), &conn, &s, 2, 1);
    with_pages(tmp.path(), &conn, &s, 1, 4);
    let both = format!(
        "{}{}",
        String::from_utf8(s.pages.lock().unwrap()[&link(101)].clone()).unwrap(),
        "<a href=\"#\" onclick=\"return popUp('https://exhentai.org/archiver.php?gid=101&amp;token=abc101',480,320)\">Archive Download</a>"
    );
    s.put(&link(101), both);
    let rules = Rules {
        way: Way::Each,
        free_only: true,
        ..Rules::default()
    };
    // The library's drive is away: nothing is made of that, and nothing is asked for.
    let (dir, away) = (tmp.path().join("library"), tmp.path().join("away"));
    std::fs::rename(&dir, &away).unwrap();
    let got = step(&conn, &s, &rules, NOW);
    assert!(
        matches!(&got, Step::Wait(_, w) if w.contains("can't be reached")),
        "{got:?}"
    );
    std::fs::rename(&away, &dir).unwrap();

    let got = step(&conn, &s, &rules, NOW + 1);
    assert!(
        matches!(&got, Step::Skipped(w) if w.contains("image by image")),
        "{got:?}"
    );
    assert!(matches!(step(&conn, &s, &rules, NOW + 2), Step::Queued(_)));
    assert_eq!((mode(&conn, 102).as_str(), s.asked()), ("images", 0));
    finish_all(&conn);
    let got = step(&conn, &s, &rules, NOW + 3);
    assert!(
        matches!(&got, Step::Skipped(w) if w.contains("its archive")),
        "{got:?}"
    );
    assert!(matches!(step(&conn, &s, &rules, NOW + 4), Step::Queued(_)));
    assert_eq!((mode(&conn, 101).as_str(), s.asked()), ("", 1));
    finish_all(&conn);
    assert_eq!(step(&conn, &s, &rules, NOW + 5), Step::Idle);
    // Compared once each (and once in vain), then the archive's own look at the page.
    assert_eq!((s.read("/g/102/"), s.read("/g/101/")), (2, 2));
}

#[test]
fn one_way_at_its_limit_does_not_hold_up_the_other() {
    use pandeh_core::internal::UPDATE_BY_IMAGES;
    let (_tmp, conn) = library(&[1, 2, 3, 4]);
    let s = site();
    for gid in 101..=104 {
        s.gallery(gid, 60, "Free!");
    }
    newer::price_is_shown(&conn, NOW).unwrap();
    let rules = Rules {
        free_only: true,
        day_bytes: 100 * MIB,
        ..Rules::default()
    };
    choose(&conn, 1, UPDATE_BY_IMAGES);
    choose(&conn, 2, UPDATE_BY_IMAGES);
    assert!(matches!(step(&conn, &s, &rules, NOW), Step::Queued(_)));
    assert_eq!(mode(&conn, 104), "");
    finish_all(&conn);
    // The day has no room for 103's archive, so 102 is next, image by image.
    assert!(matches!(step(&conn, &s, &rules, NOW + 1), Step::Queued(_)));
    assert_eq!((mode(&conn, 102).as_str(), s.asked()), ("images", 1));
    // It reaches the image limit. Both wait now, until the first of the two can go on.
    conn.execute(
        "UPDATE downloads SET state='failed', error='the site''s image limit is reached' WHERE gallery_url LIKE '%/g/102/%'",
        [],
    )
    .unwrap();
    let got = step(&conn, &s, &rules, NOW + 2);
    assert!(
        matches!(&got, Step::Wait(until, w) if *until == NOW + 1 + DAY / 2 && w.contains("image limit")),
        "{got:?}"
    );
    // Paused at the share set in Downloads: it goes on by itself, and this waits for that.
    conn.execute(
        "UPDATE downloads SET state='paused', error='paused at 70% of the image limit' WHERE gallery_url LIKE '%/g/102/%'",
        [],
    )
    .unwrap();
    let got = step(&conn, &s, &rules, NOW + 2);
    assert!(
        matches!(&got, Step::Wait(_, w) if w.contains("share of the image limit")),
        "{got:?}"
    );
    // With room for archives, those go on while the images rest.
    let more = Rules {
        day_bytes: 1000 * MIB,
        ..rules
    };
    assert!(matches!(step(&conn, &s, &more, NOW + 3), Step::Queued(_)));
    assert_eq!((mode(&conn, 103).as_str(), s.asked()), ("", 2));
}

#[test]
fn one_linked_on_e_hentai_that_only_exhentai_shows_is_got_from_there() {
    let on_eh = |gid: i64| link(gid).replace("//exhentai", "//e-hentai");
    let with = |cookie: &str| {
        let (_tmp, conn) = library(&[1]);
        conn.execute("UPDATE gallery_chain SET current_url=?1", [on_eh(101)])
            .unwrap();
        // Its page is at ExHentai's address only.
        let s = site();
        s.gallery(101, 10, "Free!");
        newer::price_is_shown(&conn, NOW).unwrap();
        let rules = Rules {
            free_only: true,
            ..Rules::default()
        };
        let got = newer::step(&conn, &s, &s, Some(cookie), &rules, NOW, &|| {}).unwrap();
        (got, s.read(&on_eh(101)), s.read(&link(101)), s.asked())
    };
    let (got, eh, ex, asked) = with(SIGNED_IN);
    assert!(matches!(got, Step::Queued(_)), "{got:?}");
    assert_eq!((eh, ex, asked), (1, 1, 1));
    // Without ExHentai's sign-in it isn't asked.
    let (got, eh, ex, asked) = with("ipb_member_id=1; ipb_pass_hash=x");
    assert!(matches!(got, Step::Skipped(_)), "{got:?}");
    assert_eq!((eh, ex, asked), (1, 0, 0));
}

#[test]
fn downloads_queued_here_are_told_from_those_added_by_hand() {
    use pandeh_lookup::{download, newer};
    let (_tmp, conn) = library(&[1]);
    let s = site();
    s.gallery(101, 10, "200 GP");
    let rules = Rules {
        gallery_gp: 1000,
        day_gp: 1000,
        ..Rules::default()
    };
    let queued = step(&conn, &s, &rules, NOW);
    assert!(matches!(queued, Step::Queued(_)), "{queued:?}");
    assert!(newer::by_itself(&conn, &link(101)));
    assert_eq!(download::unfinished(&conn), 1);
    assert_eq!(download::unfinished_by_hand(&conn), 0);
    // Another gallery, one of another site with the same number, and a link on its own.
    for (i, page) in [
        "https://e-hentai.org/g/555/abcdef0123/",
        "https://koakuma.example.invalid/g/101/abcdef0123",
        "",
    ]
    .iter()
    .enumerate()
    {
        assert!(!newer::by_itself(&conn, page), "{page}");
        download::add(&conn, &format!("https://x.invalid/{i}"), page, "By hand").unwrap();
    }
    assert_eq!(download::unfinished(&conn), 4);
    assert_eq!(download::unfinished_by_hand(&conn), 3);
}
