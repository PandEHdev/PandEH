//! HentaiNexus: searches built from folder names, and its pages read.

use pandeh_lookup::hentainexus::{parse_gallery, parse_search, query, HENTAINEXUS};
use pandeh_lookup::Provider;

fn saved(name: &str) -> Option<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../References")
        .join(name);
    std::fs::read_to_string(path).ok()
}

#[test]
fn a_search_is_title_words_artist_and_a_page_range() {
    let q = query(
        "[Hanamori] Summer Study Camp 3: Mrs. Hinata's Melancholy [English] [Irodori Comics]",
        77,
        true,
    )
    .unwrap();
    assert!(
        q.starts_with("summer study camp 3 mrs hinata s melancholy"),
        "{q}"
    );
    assert!(q.contains(" artist:\"Hanamori\""), "{q}");
    assert!(q.ends_with(" pages:>=70 pages:<=84"), "{q}");
    // The looser search: the first title words and the pages, no artist.
    let loose = query(
        "[Hanamori] Summer Study Camp 3: Mrs. Hinata's Melancholy",
        77,
        false,
    )
    .unwrap();
    assert!(!loose.contains("artist:"), "{loose}");
    // One plain word would be read as a tag.
    assert!(query("[Someone] Overflow", 20, true)
        .unwrap()
        .starts_with("title:overflow "));
    // A small gallery still gets a few pages' slack.
    assert!(query("Title Here", 10, false)
        .unwrap()
        .ends_with("pages:>=7 pages:<=13"));
}

#[test]
fn links_to_the_site_are_recognized() {
    for url in [
        "https://hentainexus.com/view/9001",
        "https://hentainexus.com/read/9001/001",
        "https://hentainexus.com/zip/9001",
    ] {
        let c = HENTAINEXUS.gallery_from_url(url).unwrap();
        assert_eq!(
            (c.id.as_str(), c.url.as_str()),
            ("9001", "https://hentainexus.com/view/9001")
        );
    }
    assert!(HENTAINEXUS
        .gallery_from_url("https://hentainexus.com/?q=tag:ahegao")
        .is_none());
}

#[test]
fn saved_pages_are_read() {
    let (Some(gallery), Some(tagged), Some(artist)) = (
        saved("hentainexus outerhtml example gallery.html"),
        saved("hentainexus outerhtml search result aheago.html"),
        saved("hentainexus outerhtml search result artist page count.html"),
    ) else {
        eprintln!("saved HentaiNexus pages not in References; skipped");
        return;
    };
    // Your own saved pages: checked by their shape, so nothing of what's on them is written here.
    let m = parse_gallery(&gallery, "1").unwrap();
    assert!(
        !m.title.is_empty() && m.title.starts_with('['),
        "{}",
        m.title
    );
    assert!(m.pages > 0);
    assert!(!m.category.is_empty());
    assert!(m.thumb.starts_with("https://images.hentainexus.com/"));
    let has_ns = |ns: &str| m.tags.iter().any(|(a, _)| a == ns);
    assert!(
        has_ns("artist") && has_ns("publisher") && has_ns("language"),
        "{:?}",
        m.tags
    );
    assert!(
        m.tags.iter().any(|(a, _)| a.is_empty()),
        "plain tags too: {:?}",
        m.tags
    );

    let r = parse_search(&artist).unwrap();
    assert!(!r.is_empty());
    for c in &r {
        assert!(
            !c.title.is_empty() && c.id.bytes().all(|b| b.is_ascii_digit()),
            "{c:?}"
        );
        assert_eq!(c.url, format!("https://hentainexus.com/view/{}", c.id));
    }
    assert_eq!(parse_search(&tagged).unwrap().len(), 30);
}

#[test]
fn a_search_with_no_match_is_none_and_another_page_is_not_a_result() {
    assert!(
        parse_search("<h1 class=\"title is-spaced search-title\">Results for: x</h1>")
            .unwrap()
            .is_empty()
    );
    // The page the site shows now for a search with no match.
    let none = r#"<nav class="navbar"><input class="input navbar-search-box" name="q" value="invented title pages:>=10"></nav>
        <section class="section"><div class="container"><h1 class="title">No results found</h1>
        <h3 class="subtitle">Your search did not return any results.</h3></div></section>"#;
    assert!(parse_search(none).unwrap().is_empty());
    assert!(parse_search("<html><body>Something else</body></html>").is_err());
    assert!(parse_search(r#"<h1 class="title">Something went wrong</h1>"#).is_err());
}

mod queue {
    use pandeh_core::db;
    use pandeh_core::rusqlite::params;
    use pandeh_lookup::hentainexus::HENTAINEXUS;
    use pandeh_lookup::{Clock, Response, Settings, Transport};
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::AtomicBool;

    struct FakeClock(Cell<i64>);
    impl Clock for FakeClock {
        fn now_ms(&self) -> i64 {
            self.0.get()
        }
        fn sleep_ms(&self, ms: i64) {
            self.0.set(self.0.get() + ms.max(1));
        }
    }

    /// The site, as the saved gallery page and a results page listing it.
    struct Site {
        gallery: String,
        /// The saved gallery's title as the results list it (without the artist in front).
        title: String,
        asked: RefCell<Vec<String>>,
    }
    impl Transport for Site {
        fn get(&self, url: &str, _cookie: Option<&str>) -> anyhow::Result<Response> {
            self.asked.borrow_mut().push(url.to_string());
            let body = if url.ends_with("/view/9001") {
                self.gallery.clone()
            } else {
                // A results page listing another gallery, then the saved one under its own title.
                let title = self
                    .title
                    .replace('&', "&amp;")
                    .replace('"', "&quot;")
                    .replace('\'', "&#039;");
                format!(
                    r#"<h1 class="title is-spaced search-title">Results for: x</h1>
                   <a href="/view/9"><div class="card"><header class="card-header" title="Another Gallery Altogether"></header></div></a>
                   <a href="/view/9001"><div class="card"><header class="card-header" title="{title}"></header></div></a>"#
                )
            };
            Ok(Response {
                retry_after: None,
                status: 200,
                body,
            })
        }
        fn post_json(&self, _: &str, _: &str, _: Option<&str>) -> anyhow::Result<Response> {
            unreachable!()
        }
    }

    #[test]
    fn an_english_gallery_is_found_and_tagged_from_its_page() {
        let Some(gallery) = super::saved("hentainexus outerhtml example gallery.html") else {
            return;
        };
        // The library's copy named as the saved page names it: nothing of it written here.
        let m = pandeh_lookup::hentainexus::parse_gallery(&gallery, "9001").unwrap();
        let (artist, title) = m
            .title
            .strip_prefix('[')
            .and_then(|t| t.split_once("] "))
            .map(|(a, t)| (a.to_string(), t.to_string()))
            .unwrap();
        let clock = FakeClock(Cell::new(1_700_000_000_000));
        let site = Site {
            gallery,
            title: title.clone(),
            asked: RefCell::new(Vec::new()),
        };
        let conn = db::open_in_memory().unwrap();
        // Only English accepted: the site's titles name no language, yet every one is English.
        pandeh_lookup::set_accepted_languages(&conn, &["english".to_string()]).unwrap();
        let root = db::add_root(&conn, "library", "x", db::RootRole::Library).unwrap();
        let folder = format!("[{artist}] {title} [English]");
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?2, 'fp', ?3, 0, 0, 1)",
            params![root, folder, m.pages],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        pandeh_lookup::enqueue(
            &conn,
            &[pandeh_lookup::hentainexus::SITE],
            &[id],
            clock.now_ms(),
        )
        .unwrap();
        let never = AtomicBool::new(false);
        pandeh_lookup::run(
            &conn,
            &HENTAINEXUS,
            &site,
            &clock,
            &Settings::default(),
            None,
            &never,
        )
        .unwrap();

        let asked = site.asked.borrow();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(
            asked[0].contains("artist%3A%22") && asked[0].contains("pages%3A%3E%3D"),
            "{}",
            asked[0]
        );
        let url: Option<String> = conn
            .query_row("SELECT source_url FROM galleries WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(url.as_deref(), Some("https://hentainexus.com/view/9001"));
        let tags: Vec<String> = pandeh_core::tags::for_gallery(&conn, id)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect();
        assert!(tags.iter().any(|t| t.starts_with("artist:")), "{tags:?}");
        assert!(
            tags.iter()
                .any(|t| t == "category:manga" || t.starts_with("category:")),
            "{tags:?}"
        );
    }
}
