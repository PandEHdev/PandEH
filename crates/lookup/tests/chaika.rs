//! panda.chaika.moe: its search finds a gallery it mirrors from E-Hentai; the
//! E-Hentai original is linked too and, being first in the site order, gives the metadata.

use pandeh_core::{db, tags};
use pandeh_lookup::chaika::CHAIKA;
use pandeh_lookup::{Clock, Provider, Response, Settings, Step, Transport};
use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicBool;

struct Clk(Cell<i64>);
impl Clock for Clk {
    fn now_ms(&self) -> i64 {
        self.0.get()
    }
    fn sleep_ms(&self, ms: i64) {
        self.0.set(self.0.get() + ms);
    }
}

/// Answers like panda.chaika.moe's API, and E-Hentai's metadata API.
struct Fake {
    urls: RefCell<Vec<String>>,
}

impl Transport for Fake {
    fn get(&self, url: &str, _cookie: Option<&str>) -> anyhow::Result<Response> {
        self.urls.borrow_mut().push(url.to_string());
        let body = serde_json::json!({"count": 2, "galleries": [
            {"id": 90010, "gid": "3000456", "provider": "panda", "title": "[Hinase Tomo] Winter Orchard (COMIC Example 2007-10) [English]",
             "title_jpn": "", "category": "Manga", "filecount": 7, "link": "https://e-hentai.org/g/3000456/c0ffee0003/",
             "tags": ["artist:hinase_tomo", "language:english", "female:sole_female"], "thumbnail": "https://panda.chaika.moe/gallery/90010/thumb/"},
            {"id": 16607, "gid": "hentai/garden-toy-1-english", "provider": "fakku", "title": "Garden Toy", "filecount": 20,
             "link": "https://www.fakku.net/hentai/garden-toy-1-english", "tags": ["artist:someone"]}
        ]});
        Ok(Response {
            retry_after: None,
            status: 200,
            body: body.to_string(),
        })
    }

    fn post_json(
        &self,
        _url: &str,
        _body: &str,
        _cookie: Option<&str>,
    ) -> anyhow::Result<Response> {
        self.urls.borrow_mut().push("api.e-hentai.org".into());
        let body = serde_json::json!({"gmetadata": [{"gid": 3000456, "token": "c0ffee0003", "title": "[Hinase Tomo] Winter Orchard (COMIC Example 2007-10) [English]",
            "title_jpn": "", "category": "Manga", "thumb": "", "filecount": "7", "tags": ["artist:hinase tomo", "language:english", "female:sole female", "other:full color"]}]});
        Ok(Response {
            retry_after: None,
            status: 200,
            body: body.to_string(),
        })
    }
}

#[test]
fn a_mirrored_gallery_links_its_e_hentai_original_which_gives_the_metadata() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         VALUES (?1, 'a', '[Hinase Tomo] Winter Orchard [English]', 'Winter Orchard', 'fp', 7, 0, 0, 0)",
        [root],
    )
    .unwrap();
    let gid = conn.last_insert_rowid();
    let clock = Clk(Cell::new(1_700_000_000_000));
    let site = Fake {
        urls: RefCell::new(Vec::new()),
    };
    let never = AtomicBool::new(false);
    pandeh_lookup::enqueue(
        &conn,
        &[pandeh_lookup::chaika::SITE],
        &[gid],
        clock.now_ms(),
    )
    .unwrap();

    // panda.chaika.moe: one search, matched from the results alone (same pages, title right).
    let end = pandeh_lookup::run(
        &conn,
        &CHAIKA,
        &site,
        &clock,
        &CHAIKA.default_pace(),
        None,
        &never,
    )
    .unwrap();
    assert_eq!(end, Step::Idle);
    let links: Vec<String> = db::sources(&conn, gid)
        .unwrap()
        .into_iter()
        .map(|s| s.0)
        .collect();
    assert!(
        links.contains(&"https://panda.chaika.moe/gallery/90010/".to_string()),
        "{links:?}"
    );
    assert!(
        links.contains(&"https://e-hentai.org/g/3000456/c0ffee0003/".to_string()),
        "{links:?}"
    );
    let labels = |c: &pandeh_core::rusqlite::Connection| {
        tags::for_gallery(c, gid)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect::<Vec<_>>()
    };
    assert!(labels(&conn).contains(&"artist:hinase tomo".to_string()));

    // E-Hentai's own metadata was queued (no search), and, read, it takes over the tags.
    pandeh_lookup::run(
        &conn,
        &pandeh_lookup::ehentai::EHENTAI,
        &site,
        &clock,
        &Settings::default(),
        None,
        &never,
    )
    .unwrap();
    assert!(
        labels(&conn).contains(&"other:full color".to_string()),
        "{:?}",
        labels(&conn)
    );
    let owner: String = conn
        .query_row("SELECT meta_site FROM galleries WHERE id=?1", [gid], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(owner, "e-hentai");
    let searches = site
        .urls
        .borrow()
        .iter()
        .filter(|u| u.contains("gsp="))
        .count();
    assert_eq!(searches, 1);

    // panda.chaika.moe read again later: it only keeps its link; E-Hentai's tags stay.
    pandeh_lookup::link_by_hand(
        &conn,
        gid,
        "https://panda.chaika.moe/gallery/90010/",
        true,
        clock.now_ms(),
    )
    .unwrap();
    pandeh_lookup::run(
        &conn,
        &CHAIKA,
        &site,
        &clock,
        &CHAIKA.default_pace(),
        None,
        &never,
    )
    .unwrap();
    let owner: String = conn
        .query_row("SELECT meta_site FROM galleries WHERE id=?1", [gid], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(owner, "e-hentai");
    assert!(labels(&conn).contains(&"other:full color".to_string()));
}

#[test]
fn chaika_is_paced_slowly_and_off_until_chosen() {
    assert!(!CHAIKA.default_enabled());
    assert!(CHAIKA.default_pace().search_interval_ms >= 30_000);
    assert_eq!(
        CHAIKA
            .gallery_from_url("https://panda.chaika.moe/gallery/90010/")
            .map(|c| c.id),
        Some("90010".to_string())
    );
    assert_eq!(
        pandeh_lookup::site_rank(pandeh_lookup::ehentai::EX_SITE),
        pandeh_lookup::site_rank(pandeh_lookup::ehentai::SITE)
    );
    assert!(
        pandeh_lookup::site_rank(pandeh_lookup::chaika::SITE)
            > pandeh_lookup::site_rank(pandeh_lookup::ehentai::SITE)
    );
}
