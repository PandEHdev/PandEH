//! Koakuma: searched through its API with an API key,
//! and sent from the browser companion.

use pandeh_core::db;
use pandeh_core::rusqlite::{params, Connection};
use pandeh_lookup::companion::{self, Outcome, Sent};
use serde_json::json;

fn gallery(conn: &Connection, folder: &str, pages: i64, added: i64) -> i64 {
    let root = conn
        .query_row("SELECT id FROM roots LIMIT 1", [], |r| r.get(0))
        .unwrap_or_else(|_| db::add_root(conn, "library", "x", db::RootRole::Library).unwrap());
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         VALUES (?1, ?2, ?2, ?2, ?2, ?3, 0, 0, ?4)",
        params![root, folder, pages, added],
    )
    .unwrap();
    conn.last_insert_rowid()
}

/// What the userscript reads from the gallery page.
fn page() -> Sent {
    Sent::from_json(&page_json()).unwrap()
}

fn page_json() -> serde_json::Value {
    json!({
        "url": "https://niyaniya.moe/g/90020/decaf0000004",
        "title": "[Mizuno Kai] Don’t Drift Off! I’m Only the Ferry Keeper!",
        "pages": 97,
        "tags": ["language:english", "language:translated", "artist:mizuno kai", "tag:blowjob", "tag:non human", "female:busty", "circle:some circle"],
        "thumb": "https://hikari.erocdn.net/thumbnail/x/896.jpg",
    })
}

#[test]
fn koakuma_links_from_every_address_are_kept_in_one_form() {
    let (p, c) =
        pandeh_lookup::recognise("https://schale.network/g/90020/decaf0000004/read/1").unwrap();
    assert_eq!((p.site(), p.name()), ("schale", "Koakuma"));
    assert!(p.needs_sign_in(), "searched through its API, with a key");
    assert_eq!(
        c.url, "https://koakuma.moe/g/90020/decaf0000004",
        "one form, whichever address it came from"
    );
    for u in [
        "https://niyaniya.moe/g/90020/decaf0000004",
        "https://koakuma.si/g/90020/decaf0000004/",
    ] {
        assert_eq!(
            pandeh_lookup::recognise(u).unwrap().1.url,
            "https://koakuma.moe/g/90020/decaf0000004",
            "{u}"
        );
    }
    // Without its key (the API's own gallery links).
    assert_eq!(
        pandeh_lookup::recognise("https://koakuma.moe/g/90020")
            .unwrap()
            .1
            .url,
        "https://koakuma.moe/g/90020"
    );
    assert!(pandeh_lookup::recognise("https://niyaniya.moe/browse?s=pages:97").is_none());
    assert!(pandeh_lookup::recognise("https://example.com/g/90020/decaf0000004").is_none());
    // In the lookup's site list; its metadata comes after E-Hentai's and chaika's.
    assert!(pandeh_lookup::providers()
        .iter()
        .any(|p| p.site() == "schale"));
    assert!(pandeh_lookup::site_rank("schale") > pandeh_lookup::site_rank("e-hentai"));
    assert!(pandeh_lookup::site_rank("schale") > pandeh_lookup::site_rank("pandachaika"));
}

#[test]
fn a_schale_download_links_up_with_its_tags_when_scanned() {
    let conn = db::open_in_memory().unwrap();
    gallery(&conn, "something else", 20, 0);
    let sent = page();
    let at = pandeh_core::now_ms();
    assert_eq!(
        companion::receive(&conn, &sent, at).unwrap(),
        Outcome::Waiting
    );
    // The download: a straight apostrophe and a group tag the page did not show.
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        at + 60_000,
    );
    assert_eq!(companion::match_pending(&conn, at + 120_000).unwrap(), 1);
    let source: (String, String) = conn
        .query_row(
            "SELECT url, site FROM gallery_sources WHERE gallery_id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        source,
        (
            "https://koakuma.moe/g/90020/decaf0000004".to_string(),
            "schale".to_string()
        )
    );
    let tags: Vec<String> = pandeh_core::tags::for_gallery(&conn, id)
        .unwrap()
        .iter()
        .map(|t| {
            if t.namespace.is_empty() {
                t.name.clone()
            } else {
                format!("{}:{}", t.namespace, t.name)
            }
        })
        .collect();
    for want in [
        "blowjob",
        "non human",
        "female:busty",
        "artist:mizuno kai",
        "group:some circle",
        "language:english",
        "category:manga",
    ] {
        assert!(tags.contains(&want.to_string()), "{want} in {tags:?}");
    }
    assert!(!tags
        .iter()
        .any(|t| t.starts_with("tag:") || t.starts_with("circle:")));
    // Seen again in the browser: already in the library.
    let known = companion::known(&conn, "https://niyaniya.moe/g/90020/decaf0000004/", "").unwrap();
    assert!(
        matches!(known, Some(companion::Known::Have { gallery_id, .. }) if gallery_id == id),
        "{known:?}"
    );
    // And at Koakuma's address with its key; but Koakuma's own gallery 90020 (no key) is
    // another gallery, as it numbers its galleries anew.
    let known = companion::known(&conn, "https://koakuma.moe/g/90020/decaf0000004", "").unwrap();
    assert!(
        matches!(known, Some(companion::Known::Have { gallery_id, .. }) if gallery_id == id),
        "{known:?}"
    );
    assert!(companion::known(&conn, "https://koakuma.si/g/90020", "")
        .unwrap()
        .is_none());
}

#[test]
fn a_link_saved_before_the_move_is_known_by_its_old_link_only() {
    let conn = db::open_in_memory().unwrap();
    let id = gallery(&conn, "Saved before", 10, 0);
    db::add_source(
        &conn,
        id,
        "https://niyaniya.moe/g/90050/decaf0000001",
        "schale",
    )
    .unwrap();
    let known = companion::known(&conn, "https://koakuma.moe/g/90050/decaf0000001", "").unwrap();
    assert!(
        matches!(known, Some(companion::Known::Have { gallery_id, .. }) if gallery_id == id),
        "{known:?}"
    );
    // Koakuma's gallery 90050 is another one (its numbers are new): see update_old_links.
    assert!(companion::known(&conn, "https://koakuma.moe/g/90050", "")
        .unwrap()
        .is_none());
    // Another gallery number that starts the same is not it.
    assert!(companion::known(&conn, "https://koakuma.moe/g/2502", "")
        .unwrap()
        .is_none());
}

#[test]
fn sending_a_gallery_the_lookup_did_not_find_settles_it_as_matched() {
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    pandeh_lookup::enqueue(&conn, &["ehentai"], &[id], 1).unwrap();
    conn.execute("UPDATE lookup_queue SET state='none'", [])
        .unwrap();
    // "Send to PandEH" on the gallery page: clearly this one, so it is linked at once.
    assert!(matches!(
        companion::receive(&conn, &page(), 10).unwrap(),
        Outcome::Linked(_)
    ));
    let state: String = conn
        .query_row(
            "SELECT state FROM lookup_queue WHERE gallery_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "done");
    let tags = pandeh_core::tags::for_gallery(&conn, id).unwrap();
    assert!(tags
        .iter()
        .any(|t| t.namespace == "artist" && t.name == "mizuno kai"));
}

#[test]
fn a_link_to_a_site_no_longer_known_stays_and_gives_way_to_a_known_one() {
    let old = "https://hdoujin.org/g/91234/0abc12def345";
    assert!(pandeh_lookup::recognise(old).is_none());
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    // As such a gallery was left: its link, and the tags read from the site.
    db::add_source(&conn, id, old, "hdoujin").unwrap();
    pandeh_core::tags::add_from_site(&conn, id, "female", "stockings", "hdoujin").unwrap();
    conn.execute("UPDATE galleries SET meta_site='hdoujin' WHERE id=?1", [id])
        .unwrap();
    // Nothing is asked of a site that isn't known, and its link and tags stay.
    pandeh_lookup::refresh_linked(&conn, 1).unwrap();
    let queued: i64 = conn
        .query_row("SELECT COUNT(*) FROM lookup_queue", [], |r| r.get(0))
        .unwrap();
    assert_eq!(queued, 0);
    let labels = || -> Vec<String> {
        pandeh_core::tags::for_gallery(&conn, id)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect()
    };
    assert!(labels().contains(&"female:stockings".to_string()));
    // Koakuma's page takes over as the one its tags come from; the old link is not removed.
    companion::link(&conn, id, &Sent::from_json(&page_json()).unwrap()).unwrap();
    let owner: String = conn
        .query_row("SELECT meta_site FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(owner, "schale");
    let now = labels();
    assert!(
        now.contains(&"blowjob".to_string()) && !now.contains(&"female:stockings".to_string()),
        "{now:?}"
    );
    let links = db::sources(&conn, id).unwrap();
    assert!(
        links.len() == 2 && links.iter().any(|(u, _)| u == old),
        "{links:?}"
    );
}

#[test]
fn hdoujins_links_come_off_once_and_their_galleries_are_searched_again() {
    let mut conn = db::open_in_memory().unwrap();
    let only = gallery(&conn, "[Invented Circle] A Quiet Harbor [English]", 24, 0);
    let searched = gallery(&conn, "[Invented Circle] Paper Lanterns [English]", 20, 0);
    let both = gallery(&conn, "[Invented Circle] Elsewhere Too [English]", 30, 0);
    let other = gallery(&conn, "[Invented Circle] Not On It [English]", 12, 0);
    let eh = "https://e-hentai.org/g/22/abcdef1234/";
    for (n, id) in [only, searched, both].into_iter().enumerate() {
        let url = format!("https://hdoujin.org/g/{n}/0abc12def345");
        db::add_source(&conn, id, &url, "hdoujin").unwrap();
        pandeh_core::tags::add_from_site(&conn, id, "female", "stockings", "hdoujin").unwrap();
    }
    db::add_source(&conn, both, eh, "e-hentai").unwrap();
    db::add_source(&conn, other, "https://koakuma.moe/g/9", "schale").unwrap();
    // One had been searched for before it was linked by hand.
    conn.execute(
        "INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, 'exhentai', 'done', 0, 0)",
        [searched],
    )
    .unwrap();
    let links = |conn: &Connection, id: i64| db::sources(conn, id).unwrap();
    let main = |conn: &Connection, id: i64| -> Option<String> {
        conn.query_row("SELECT source_url FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let waiting = |conn: &Connection| -> Vec<(i64, String, String)> {
        let mut st = conn
            .prepare("SELECT gallery_id, site, then_sites FROM lookup_queue WHERE state='pending' ORDER BY gallery_id")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    // With no site to search, nothing is touched.
    let none = pandeh_lookup::leave_hdoujin(&conn, &[], 1).unwrap();
    assert_eq!((none.unlinked, none.queued), (0, 0));
    assert_eq!(links(&conn, only).len(), 1);

    let sites = ["exhentai", "schale"];
    let r = pandeh_lookup::leave_hdoujin(&conn, &sites, 1).unwrap();
    assert_eq!((r.unlinked, r.queued), (3, 2));
    assert!(links(&conn, only).is_empty() && links(&conn, searched).is_empty());
    assert_eq!(main(&conn, only), None);
    assert_eq!(main(&conn, both).as_deref(), Some(eh));
    assert_eq!(links(&conn, other).len(), 1);
    let wait = |id: i64| (id, "exhentai".to_string(), "schale".to_string());
    assert_eq!(waiting(&conn), [wait(only), wait(searched)]);
    // The tags stay until a match brings its own.
    let tags = pandeh_core::tags::for_gallery(&conn, only).unwrap();
    assert!(tags.iter().any(|t| t.label() == "female:stockings"));

    // Undone, the links are back and stay.
    let entry = pandeh_core::history::list(&conn, 1).unwrap()[0].id;
    pandeh_core::history::undo(&mut conn, entry).unwrap();
    for id in [only, searched] {
        assert!(main(&conn, id).unwrap().contains("hdoujin.org"));
    }
    assert_eq!(links(&conn, both).len(), 2);
    assert!(waiting(&conn).is_empty());
    let again = pandeh_lookup::leave_hdoujin(&conn, &sites, 2).unwrap();
    assert_eq!((again.unlinked, again.queued), (0, 0));
    assert_eq!(links(&conn, only).len(), 1);
}

#[test]
fn a_page_with_a_japanese_title_category_uploader_and_description_keeps_them() {
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    let mut v = page_json();
    v["url"] = json!("https://koakuma.moe/g/91234");
    v["title_jpn"] = json!("[たまきりん] 迷わないで！ただの灯台守です！ [英訳]");
    v["category"] = json!("Doujinshi");
    v["tags"]
        .as_array_mut()
        .unwrap()
        .push(json!("uploader:Some_Uploader_321"));
    v["description"] = json!("Translated by someone.\nThanks for reading!");
    let sent = Sent::from_json(&v).unwrap();
    companion::link(&conn, id, &sent).unwrap();
    let info = pandeh_core::query::site_info(&conn, id).unwrap();
    assert_eq!(
        info.title_jpn,
        "[たまきりん] 迷わないで！ただの灯台守です！ [英訳]"
    );
    assert_eq!(info.title, sent.title);
    assert_eq!(
        info.description,
        "Translated by someone.\nThanks for reading!"
    );
    let tags: Vec<String> = pandeh_core::tags::for_gallery(&conn, id)
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect();
    assert!(
        tags.contains(&"category:doujinshi".to_string()),
        "its own category, not Manga: {tags:?}"
    );
    assert!(
        tags.contains(&"uploader:some uploader 321".to_string()),
        "{tags:?}"
    );
    // The Japanese title is in the gallery row, for the title setting.
    let g = pandeh_core::query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(g.title_jpn, info.title_jpn);

    // A lower-ranked site's page does not replace the description of the site the tags came from.
    let mut nexus = page_json();
    nexus["url"] = json!("https://hentainexus.com/view/123");
    nexus["description"] = json!("Another description");
    // (HentaiNexus ranks below Koakuma? Either way: only into an empty one, or from the owner.)
    let owner: String = conn
        .query_row("SELECT meta_site FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    let sent2 = Sent::from_json(&nexus).unwrap();
    companion::link(&conn, id, &sent2).unwrap();
    let now = pandeh_core::query::site_info(&conn, id)
        .unwrap()
        .description;
    let owner_after: String = conn
        .query_row("SELECT meta_site FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    if owner_after == owner {
        assert_eq!(now, "Translated by someone.\nThanks for reading!");
    } else {
        assert_eq!(now, "Another description", "the new owner's description");
    }
}

#[test]
fn refreshing_linked_galleries_queues_koakumas_and_passes_over_unknown_sites() {
    let conn = db::open_in_memory().unwrap();
    let only_schale = gallery(&conn, "Only on Schale", 10, 0);
    let both = gallery(&conn, "On Schale and E-Hentai", 12, 0);
    let only_gone = gallery(&conn, "Only on a site gone since", 14, 0);
    db::add_source(
        &conn,
        only_schale,
        "https://niyaniya.moe/g/1/aaaaaaaaaaaa",
        "schale",
    )
    .unwrap();
    db::add_source(
        &conn,
        both,
        "https://niyaniya.moe/g/2/bbbbbbbbbbbb",
        "schale",
    )
    .unwrap();
    db::add_source(
        &conn,
        both,
        "https://e-hentai.org/g/22/abcdef1234/",
        "e-hentai",
    )
    .unwrap();
    db::add_source(
        &conn,
        only_gone,
        "https://hdoujin.org/g/3/cccccccccccc",
        "hdoujin",
    )
    .unwrap();
    // Koakuma's links are read through its API; a site PandEH doesn't know is never asked.
    pandeh_lookup::refresh_linked(&conn, 1).unwrap();
    let queued: Vec<(i64, String)> = {
        let mut st = conn
            .prepare("SELECT gallery_id, site FROM lookup_queue")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert!(queued.iter().any(|(g, _)| *g == only_schale), "{queued:?}");
    assert!(queued.iter().any(|(g, _)| *g == both), "{queued:?}");
    assert!(
        queued
            .iter()
            .all(|(g, s)| *g != only_gone && s != "hdoujin"),
        "{queued:?}"
    );
}

#[test]
fn hentainexus_does_not_replace_schales_namespaced_tags() {
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    // Schale first: E-Hentai-style namespaced tags.
    let schale = Sent::from_json(&page_json()).unwrap();
    companion::link(&conn, id, &schale).unwrap();
    // Then the same work on HentaiNexus: plain tags, one of them Schale has under a namespace.
    let mut nexus = page_json();
    nexus["url"] = json!("https://hentainexus.com/view/123");
    nexus["tags"] = json!(["tag:busty", "tag:vanilla", "artist:mizuno kai"]);
    nexus["description"] = json!("From HentaiNexus");
    companion::link(&conn, id, &Sent::from_json(&nexus).unwrap()).unwrap();
    let tags: Vec<String> = pandeh_core::tags::for_gallery(&conn, id)
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect();
    // Schale's tags stay (it ranks higher); HentaiNexus only adds its link and its description.
    assert!(
        tags.contains(&"female:busty".to_string())
            && tags.contains(&"group:some circle".to_string()),
        "{tags:?}"
    );
    assert!(
        !tags.contains(&"busty".to_string()) && !tags.contains(&"vanilla".to_string()),
        "{tags:?}"
    );
    assert_eq!(
        pandeh_core::query::site_info(&conn, id)
            .unwrap()
            .description,
        "From HentaiNexus",
        "an empty description is filled"
    );
    let links: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM gallery_sources WHERE gallery_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(links, 2);
    assert!(pandeh_lookup::site_rank("schale") < pandeh_lookup::site_rank("hentainexus"));
}

/// Koakuma's API, as its documentation shows it.
struct Api {
    seen: std::cell::RefCell<Vec<(String, Option<String>)>>,
}

impl pandeh_lookup::Transport for Api {
    fn get(&self, url: &str, cookie: Option<&str>) -> anyhow::Result<pandeh_lookup::Response> {
        self.seen
            .borrow_mut()
            .push((url.to_string(), cookie.map(str::to_string)));
        let doc = json!({
            "jsonapi": {"version": "1.1"},
            "data": [{
                "type": "galleries", "id": "90020",
                "attributes": {"title": "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper!", "url": "/g/90020/decaf0000004",
                    "cover": {"url": "/covers/90020.webp", "srcset": "", "width": 250, "height": 350},
                    "category": {"slug": "manga", "name": "Manga", "url": "/categories/manga"},
                    "partition": null, "language": {"code": "gb", "name": "English"}, "pages": 97, "expunged": false, "published_at": null},
                "relationships": {"tags": {"data": [{"type": "tags", "id": "5031"}, {"type": "tags", "id": "7"}]}},
                "links": {"self": "/api/v1/galleries/90020"}
            }],
            "included": [
                {"type": "tags", "id": "5031", "attributes": {"name": "busty", "namespace": "female", "url": "/tags/5031"}},
                {"type": "tags", "id": "7", "attributes": {"name": "non human", "namespace": "tag", "url": "/tags/7"}}
            ]
        });
        // Galleries kept from an E-Hentai gallery: only 91111's has one here (the doc's 90020).
        if url.contains("filter%5Bq%5D=source%3A")
            && !url.contains("e-hentai.org%2Fg%2F91111%2Fdecaf00001a1")
        {
            return Ok(pandeh_lookup::Response {
                status: 200,
                body: r#"{"jsonapi":{"version":"1.1"},"data":[],"included":[]}"#.into(),
                retry_after: None,
            });
        }
        // Over the limit: 429, the wait in Retry-After and in the error's meta.retry.
        if url.contains("filter%5Bq%5D=busy") {
            let body = r#"{"errors":[{"status":"429","code":"rate-limited","detail":"Too many requests.","meta":{"retry":42}}]}"#.to_string();
            let header = if url.contains("lang") { None } else { Some(40) };
            return Ok(pandeh_lookup::Response {
                status: 429,
                body,
                retry_after: header,
            });
        }
        // Chapter marks: 90020 has two; any other gallery none.
        if url.ends_with("/chapter-marks") && cookie.is_some() {
            let marks = if url.contains("/galleries/90020/") {
                json!([{"from": 1, "to": 48, "title": "Part one"}, {"from": 49, "to": 97, "title": "Part two"}])
            } else {
                json!([])
            };
            let body = json!({"jsonapi": {"version": "1.1"}, "data": {"type": "chapter_marks", "id": "90020", "attributes": {"marks": marks}, "links": {"self": url}, "meta": {"me": {"can_edit": false}}}});
            return Ok(pandeh_lookup::Response {
                status: 200,
                body: body.to_string(),
                retry_after: None,
            });
        }
        let (status, body) = if cookie.is_none() {
            (403, r#"{"errors":[{"status":"403","code":"age-gate","detail":"Confirm on the site that you're 18 or older, then try again."}]}"#.to_string())
        } else if url.contains("/galleries/90020") || url.contains("/galleries/90015") {
            // 90015 was merged into 90020: its link leads there (followed, with the key).
            let mut one = doc.clone();
            one["data"] = doc["data"][0].clone();
            (200, one.to_string())
        } else {
            (200, doc.to_string())
        };
        Ok(pandeh_lookup::Response {
            status,
            body,
            retry_after: None,
        })
    }
    fn post_json(
        &self,
        _url: &str,
        _body: &str,
        _cookie: Option<&str>,
    ) -> anyhow::Result<pandeh_lookup::Response> {
        unreachable!()
    }
}

#[test]
fn koakuma_is_searched_and_read_through_its_api_with_the_key() {
    use pandeh_lookup::Provider;
    let api = Api {
        seen: Default::default(),
    };
    let p = &pandeh_lookup::schale::SCHALE;
    let key = Some("api_key=abcdef0123456789");
    let found = p
        .search(
            &api,
            key,
            &["wander".into(), "lighthouse".into()],
            false,
            Some("english"),
        )
        .unwrap();
    let (url, sent) = api.seen.borrow()[0].clone();
    assert!(
        url.starts_with("https://koakuma.moe/api/v1/galleries?filter%5Bq%5D=wander%20lighthouse"),
        "{url}"
    );
    assert!(url.contains("filter%5Blang%5D=en"), "{url}");
    assert_eq!(sent.as_deref(), key);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].url, "https://koakuma.moe/g/90020/decaf0000004");
    let m = found[0].listing.as_ref().unwrap();
    assert_eq!((m.pages, m.category.as_str()), (97, "Manga"));
    assert_eq!(m.thumb, "https://koakuma.moe/covers/90020.webp");
    for want in [
        ("female", "busty"),
        ("", "non human"),
        ("language", "english"),
    ] {
        assert!(
            m.tags.contains(&(want.0.to_string(), want.1.to_string())),
            "{want:?} in {:?}",
            m.tags
        );
    }
    let got = p.fetch(&api, key, &found).unwrap();
    assert_eq!(
        got[0].title,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper!"
    );
    assert!(api.seen.borrow()[1].0.ends_with("/api/v1/galleries/90020"));

    // No key: the age gate, said plainly.
    match p.search(&api, None, &["x".into()], false, None) {
        Err(pandeh_lookup::Failure::Other(m)) => assert!(m.contains("API key"), "{m}"),
        other => panic!("{other:?}"),
    }
    // Over the limit: the wait Koakuma asks for, from the header, or else from the error.
    match p.search(&api, key, &["busy".into()], false, None) {
        Err(pandeh_lookup::Failure::Throttled(429, Some(40))) => {}
        other => panic!("{other:?}"),
    }
    match p.search(&api, key, &["busy".into()], false, Some("english")) {
        Err(pandeh_lookup::Failure::Throttled(429, Some(42))) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_download_with_its_own_link_still_gets_the_pages_tags() {
    let conn = db::open_in_memory().unwrap();
    let at = pandeh_core::now_ms();
    let mut v = page_json();
    v["url"] = json!("https://koakuma.moe/g/90040");
    v["category"] = json!("Manga");
    let sent = Sent::from_json(&v).unwrap();
    assert_eq!(
        companion::receive(&conn, &sent, at).unwrap(),
        Outcome::Waiting
    );
    // The download is scanned with a metadata file naming its link (kept without a site).
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [90040].zip",
        97,
        at + 60_000,
    );
    db::add_source(&conn, id, "https://koakuma.moe/g/90040", "").unwrap();
    assert_eq!(companion::match_pending(&conn, at + 120_000).unwrap(), 1);
    let tags: Vec<String> = pandeh_core::tags::for_gallery(&conn, id)
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect();
    for want in [
        "female:busty",
        "artist:mizuno kai",
        "category:manga",
        "blowjob",
    ] {
        assert!(tags.contains(&want.to_string()), "{want} in {tags:?}");
    }
    let site: String = conn
        .query_row(
            "SELECT site FROM gallery_sources WHERE gallery_id=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(site, "schale", "the link gets its site");
    let waiting: i64 = conn
        .query_row("SELECT COUNT(*) FROM pending_links", [], |r| r.get(0))
        .unwrap();
    assert_eq!(waiting, 0);
}

/// E-Hentai's page for the same work: its own category and tags, the truth where they differ.
fn ehentai_json() -> serde_json::Value {
    json!({
        "url": "https://e-hentai.org/g/3000000/abcdef1234/",
        "title": "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        "category": "Doujinshi",
        "pages": 97,
        "tags": ["language:english", "artist:mizuno kai", "female:busty", "female:succubus", "uploader:someone"],
    })
}

fn labels(conn: &Connection, id: i64) -> Vec<String> {
    let mut v: Vec<String> = pandeh_core::tags::for_gallery(conn, id)
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect();
    v.sort();
    v
}

#[test]
fn ehentai_stays_the_truth_and_koakuma_adds_what_it_lacks() {
    for koakuma_first in [false, true] {
        let conn = db::open_in_memory().unwrap();
        let id = gallery(
            &conn,
            "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
            97,
            0,
        );
        let eh = Sent::from_json(&ehentai_json()).unwrap();
        let mut k = page_json();
        k["category"] = json!("Manga");
        k["tags"]
            .as_array_mut()
            .unwrap()
            .push(json!("uploader:Another Uploader"));
        k["tags"].as_array_mut().unwrap().push(json!("tag:busty"));
        // The publisher, from the page's links row (E-Hentai has no such tag).
        k["tags"]
            .as_array_mut()
            .unwrap()
            .push(json!("publisher:example comics"));
        let koakuma = Sent::from_json(&k).unwrap();
        if koakuma_first {
            companion::link(&conn, id, &koakuma).unwrap();
            companion::link(&conn, id, &eh).unwrap();
        } else {
            companion::link(&conn, id, &eh).unwrap();
            companion::link(&conn, id, &koakuma).unwrap();
        }
        let tags = labels(&conn, id);
        let order = if koakuma_first {
            "Koakuma first"
        } else {
            "E-Hentai first"
        };
        // E-Hentai's category and uploader only.
        assert!(
            tags.contains(&"category:doujinshi".to_string())
                && !tags.contains(&"category:manga".to_string()),
            "{order}: {tags:?}"
        );
        assert!(
            tags.contains(&"uploader:someone".to_string())
                && !tags.iter().any(|t| t.contains("another uploader")),
            "{order}: {tags:?}"
        );
        // E-Hentai's tags, and Koakuma's that E-Hentai lacks (under no name of its own).
        for want in [
            "female:busty",
            "female:succubus",
            "artist:mizuno kai",
            "blowjob",
            "non human",
            "group:some circle",
            "publisher:example comics",
        ] {
            assert!(
                tags.contains(&want.to_string()),
                "{order}: {want} in {tags:?}"
            );
        }
        assert!(
            !tags.contains(&"busty".to_string()),
            "{order}: no plain copy of female:busty: {tags:?}"
        );
        let owner: String = conn
            .query_row("SELECT meta_site FROM galleries WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(owner, "e-hentai", "{order}");
    }
}

#[test]
fn hentainexus_never_overrides_ehentai_either_way() {
    for nexus_first in [false, true] {
        let conn = db::open_in_memory().unwrap();
        let id = gallery(
            &conn,
            "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
            97,
            0,
        );
        let eh = Sent::from_json(&ehentai_json()).unwrap();
        let mut n = page_json();
        n["url"] = json!("https://hentainexus.com/view/123");
        n["category"] = json!("");
        n["tags"] = json!([
            "tag:busty",
            "tag:vanilla",
            "artist:mizuno kai",
            "publisher:fakku"
        ]);
        let nexus = Sent::from_json(&n).unwrap();
        if nexus_first {
            companion::link(&conn, id, &nexus).unwrap();
            companion::link(&conn, id, &eh).unwrap();
        } else {
            companion::link(&conn, id, &eh).unwrap();
            companion::link(&conn, id, &nexus).unwrap();
        }
        let tags = labels(&conn, id);
        let order = if nexus_first {
            "HentaiNexus first"
        } else {
            "E-Hentai first"
        };
        assert!(
            tags.contains(&"category:doujinshi".to_string())
                && !tags.contains(&"category:manga".to_string()),
            "{order}: {tags:?}"
        );
        assert!(
            tags.contains(&"female:busty".to_string()),
            "{order}: {tags:?}"
        );
        // Its plain tags never mix in; its publisher (E-Hentai has none) does.
        assert!(
            !tags.contains(&"busty".to_string()) && !tags.contains(&"vanilla".to_string()),
            "{order}: {tags:?}"
        );
        assert!(
            tags.contains(&"publisher:fakku".to_string()),
            "{order}: {tags:?}"
        );
        let owner: String = conn
            .query_row("SELECT meta_site FROM galleries WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(owner, "e-hentai", "{order}");
    }
}

#[test]
fn old_niyaniya_links_are_replaced_with_koakumas_new_numbers() {
    use pandeh_lookup::schale::{new_link, old_numbering, update_old_links};
    use std::sync::atomic::AtomicBool;
    assert!(old_numbering("https://niyaniya.moe/g/90061/decaf0000003"));
    assert!(old_numbering("https://koakuma.moe/g/90061/decaf0000003"));
    assert!(old_numbering("https://schale.network/g/90061"));
    assert!(!old_numbering("https://koakuma.moe/g/90060"));
    assert!(!old_numbering("https://e-hentai.org/g/1/abcdef1234/"));
    assert_eq!(
        new_link("https://koakuma.moe/g/90060").as_deref(),
        Some("https://koakuma.moe/g/90060")
    );
    assert_eq!(
        new_link("/g/90060").as_deref(),
        Some("https://koakuma.moe/g/90060")
    );
    assert_eq!(new_link("https://koakuma.moe/"), None);

    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root = pandeh_core::db::add_root(&conn, "library", "x", pandeh_core::db::RootRole::Library)
        .unwrap();
    let mut ids = Vec::new();
    for name in ["moved", "gone", "both", "other"] {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?2, ?2, 1, 0, 0, 0)",
            pandeh_core::rusqlite::params![root, name],
        )
        .unwrap();
        ids.push(conn.last_insert_rowid());
    }
    pandeh_core::db::add_source(
        &conn,
        ids[0],
        "https://niyaniya.moe/g/90061/decaf0000003",
        "schale",
    )
    .unwrap();
    pandeh_core::db::add_source(
        &conn,
        ids[1],
        "https://niyaniya.moe/g/500/aaaaaaaaaaaa",
        "schale",
    )
    .unwrap();
    // Linked to both already: the old one just goes.
    pandeh_core::db::add_source(
        &conn,
        ids[2],
        "https://niyaniya.moe/g/600/bbbbbbbbbbbb",
        "schale",
    )
    .unwrap();
    pandeh_core::db::add_source(&conn, ids[2], "https://koakuma.moe/g/590", "schale").unwrap();
    pandeh_core::db::add_source(
        &conn,
        ids[3],
        "https://e-hentai.org/g/1/abcdef1234/",
        "e-hentai",
    )
    .unwrap();

    let asked = std::cell::RefCell::new(Vec::new());
    let resolve = |url: &str| -> anyhow::Result<(u16, Option<String>)> {
        asked.borrow_mut().push(url.to_string());
        Ok(match url {
            "https://koakuma.moe/g/90061/decaf0000003" => {
                (301, Some("https://koakuma.moe/g/90060".into()))
            }
            "https://koakuma.moe/g/600/bbbbbbbbbbbb" => (301, Some("/g/590".into())),
            _ => (404, None),
        })
    };
    let waits = std::cell::Cell::new(0);
    let r = update_old_links(
        &conn,
        &resolve,
        &|| waits.set(waits.get() + 1),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!((r.updated, r.left, r.stopped), (2, 1, None));
    // Asked at koakuma.moe, one at a time with a wait between; E-Hentai untouched.
    assert_eq!(asked.borrow().len(), 3);
    assert!(asked
        .borrow()
        .iter()
        .all(|u| u.starts_with("https://koakuma.moe/g/")));
    assert_eq!(waits.get(), 2);
    let links = |g: i64| -> Vec<String> {
        let mut st = conn
            .prepare("SELECT url FROM gallery_sources WHERE gallery_id=?1 ORDER BY url")
            .unwrap();
        st.query_map([g], |r| r.get(0)).unwrap().flatten().collect()
    };
    assert_eq!(links(ids[0]), ["https://koakuma.moe/g/90060"]);
    assert_eq!(links(ids[1]), ["https://niyaniya.moe/g/500/aaaaaaaaaaaa"]);
    assert_eq!(links(ids[2]), ["https://koakuma.moe/g/590"]);
    assert_eq!(links(ids[3]), ["https://e-hentai.org/g/1/abcdef1234/"]);

    // Asked to slow down: it stops there, the rest wait.
    pandeh_core::db::add_source(
        &conn,
        ids[3],
        "https://niyaniya.moe/g/700/cccccccccccc",
        "schale",
    )
    .unwrap();
    let r = update_old_links(
        &conn,
        &|_: &str| Ok((429, None)),
        &|| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(r.updated, 0);
    assert!(r.stopped.unwrap().contains("429"));
}

#[test]
fn an_old_number_is_not_taken_for_koakumas_gallery_with_the_same_number() {
    use pandeh_lookup::companion::{marks, Listed, Mark};
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root = pandeh_core::db::add_root(&conn, "library", "x", pandeh_core::db::RootRole::Library)
        .unwrap();
    for (name, link) in [
        ("Old One", "https://niyaniya.moe/g/90061/decaf0000003"),
        ("New One", "https://koakuma.moe/g/90040"),
    ] {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?2, ?2, 1, 0, 0, 0)",
            pandeh_core::rusqlite::params![root, name],
        )
        .unwrap();
        pandeh_core::db::add_source(&conn, conn.last_insert_rowid(), link, "schale").unwrap();
    }
    let l = |url: &str| Listed {
        url: url.into(),
        title: "Something Else Entirely".into(),
        pages: 0,
        origin: String::new(),
    };
    let got = marks(
        &conn,
        &[
            l("https://koakuma.moe/g/90061"),
            l("https://koakuma.moe/g/90040"),
            l("https://koakuma.moe/g/90061/decaf0000003"),
        ],
    )
    .unwrap();
    assert_eq!(
        got,
        [
            Mark::None,
            Mark::Have("New One".into()),
            Mark::Have("Old One".into())
        ]
    );
}

#[test]
fn a_merged_koakuma_gallery_is_read_and_linked_under_its_new_number() {
    use pandeh_lookup::Clock;
    struct Time(std::cell::Cell<i64>);
    impl Clock for Time {
        fn now_ms(&self) -> i64 {
            self.0.get()
        }
        fn sleep_ms(&self, ms: i64) {
            self.0.set(self.0.get() + ms.max(1));
        }
    }
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    db::add_source(&conn, id, "https://koakuma.moe/g/90015", "schale").unwrap();
    let clock = Time(std::cell::Cell::new(1_700_000_000_000));
    assert_eq!(
        pandeh_lookup::refresh_some(&conn, &[id], clock.now_ms()).unwrap(),
        1
    );
    let api = Api {
        seen: Default::default(),
    };
    let never = std::sync::atomic::AtomicBool::new(false);
    pandeh_lookup::run(
        &conn,
        &pandeh_lookup::schale::SCHALE,
        &api,
        &clock,
        &pandeh_lookup::Settings::default(),
        Some("api_key=abcdef0123456789"),
        &never,
    )
    .unwrap();
    assert!(api
        .seen
        .borrow()
        .iter()
        .any(|(u, _)| u.ends_with("/api/v1/galleries/90015")));
    // Read (not "no metadata"), and linked under the number it has now.
    let state: String = conn
        .query_row(
            "SELECT state FROM lookup_queue WHERE gallery_id=?1 AND site='schale'",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "done");
    let links: Vec<String> = {
        let mut st = conn
            .prepare("SELECT url FROM gallery_sources WHERE gallery_id=?1")
            .unwrap();
        st.query_map([id], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(links, ["https://koakuma.moe/g/90020"]);
    let main: String = conn
        .query_row("SELECT source_url FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(main, "https://koakuma.moe/g/90020");
    assert!(labels(&conn, id).contains(&"female:busty".to_string()));
}

#[test]
fn a_koakuma_page_naming_its_e_hentai_original_links_it_too() {
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    db::add_source(&conn, id, "https://koakuma.moe/g/90020", "schale").unwrap();
    // The page's links row: its ExHentai original and a publisher's store.
    let mut k = page_json();
    k["url"] = json!("https://koakuma.moe/g/90020");
    k["origin"] = json!("https://exhentai.org/g/3000999/0123456789/");
    k["tags"]
        .as_array_mut()
        .unwrap()
        .push(json!("publisher:example comics"));
    companion::link(&conn, id, &Sent::from_json(&k).unwrap()).unwrap();
    let links: Vec<(String, String)> = {
        let mut st = conn
            .prepare("SELECT url, site FROM gallery_sources WHERE gallery_id=?1 ORDER BY url")
            .unwrap();
        st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert!(
        links.contains(&(
            "https://exhentai.org/g/3000999/0123456789/".to_string(),
            "exhentai".to_string()
        )),
        "{links:?}"
    );
    // Its metadata is read from there (one metadata request), which then takes over.
    let queued: String = conn
        .query_row(
            "SELECT state FROM lookup_queue WHERE gallery_id=?1 AND site='exhentai'",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, "identified");
    assert!(labels(&conn, id).contains(&"publisher:example comics".to_string()));
}

#[test]
fn a_likely_koakuma_gallery_kept_from_one_here_becomes_in_library() {
    use companion::{koakuma_check, listing_marks, Listed, Mark};
    let conn = db::open_in_memory().unwrap();
    let api = Api {
        seen: Default::default(),
    };
    let key = || Some("api_key=abcdef0123456789".to_string());
    // Downloaded from E-Hentai; Koakuma's copy (90020) was kept from that gallery.
    let have = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        1,
    );
    db::add_source(
        &conn,
        have,
        "https://e-hentai.org/g/91111/decaf00001a1/",
        "e-hentai",
    )
    .unwrap();
    // Another from E-Hentai that Koakuma keeps nothing from, with a copy on Koakuma by title (90030).
    let other = gallery(
        &conn,
        "[Invented Circle] Lantern Festival Afterglow [English]",
        31,
        2,
    );
    db::add_source(
        &conn,
        other,
        "https://exhentai.org/g/91112/decaf00001a2/",
        "exhentai",
    )
    .unwrap();
    let listed = vec![
        Listed {
            url: "https://koakuma.moe/g/90020".into(),
            title: "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]".into(),
            pages: 97,
            origin: String::new(),
        },
        Listed {
            url: "https://koakuma.moe/g/90030".into(),
            title: "[Invented Circle] Lantern Festival Afterglow [English]".into(),
            pages: 31,
            origin: String::new(),
        },
    ];
    let mut now = 1_700_000_000_000;
    let (m, checking, linked) = listing_marks(&conn, &listed, now).unwrap();
    assert!(
        matches!(m[0], Mark::Likely(_)) && matches!(m[1], Mark::Likely(_)),
        "{m:?}"
    );
    assert_eq!(checking, [true, true]);
    assert!(linked.is_empty());
    // Asked again before Koakuma answered: nothing asked twice.
    listing_marks(&conn, &listed, now).unwrap();
    // One search, then the next only after a search's interval.
    assert!(koakuma_check(&conn, &api, &key, now).unwrap());
    assert!(!koakuma_check(&conn, &api, &key, now + 1000).unwrap());
    now += pandeh_lookup::MIN_SEARCH_INTERVAL_MS;
    assert!(koakuma_check(&conn, &api, &key, now).unwrap());
    assert!(
        !koakuma_check(
            &conn,
            &api,
            &key,
            now + pandeh_lookup::MIN_SEARCH_INTERVAL_MS
        )
        .unwrap(),
        "nothing left to ask"
    );
    let searched: Vec<String> = api.seen.borrow().iter().map(|s| s.0.clone()).collect();
    assert_eq!(searched.len(), 2, "{searched:#?}");
    assert!(
        searched[0].contains("filter%5Bq%5D=source%3Ae-hentai.org%2Fg%2F91111%2Fdecaf00001a1"),
        "{}",
        searched[0]
    );
    assert!(
        searched[1].contains("filter%5Bq%5D=source%3Aexhentai.org%2Fg%2F91112%2Fdecaf00001a2"),
        "{}",
        searched[1]
    );
    // Kept from the gallery here: In library, and linked. Nothing kept: still Likely, not asked again.
    let (m, checking, linked) = listing_marks(&conn, &listed, now).unwrap();
    assert!(
        matches!(&m[0], Mark::Have(f) if f.contains("Ferry Keeper")),
        "{m:?}"
    );
    assert!(matches!(m[1], Mark::Likely(_)), "{m:?}");
    assert_eq!(checking, [false, false]);
    assert_eq!(linked.len(), 1);
    let link: String = conn
        .query_row(
            "SELECT url FROM gallery_sources WHERE gallery_id=?1 AND site='schale'",
            [have],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(link, "https://koakuma.moe/g/90020");
    // From then on by its link, with no answer needed.
    conn.execute("DELETE FROM koakuma_kept WHERE eh_gid=91111", [])
        .unwrap();
    assert!(matches!(
        listing_marks(&conn, &listed, now).unwrap().0[0],
        Mark::Have(_)
    ));
    // "Nothing" holds for a month; then Koakuma is asked again.
    assert_eq!(
        listing_marks(&conn, &listed, now + 29 * 86_400_000)
            .unwrap()
            .1,
        [false, false]
    );
    let (_, checking, _) = listing_marks(&conn, &listed, now + 31 * 86_400_000).unwrap();
    assert_eq!(checking, [false, true]);
}

fn chapters(conn: &Connection, id: i64) -> Vec<(i64, i64, String)> {
    pandeh_core::chapters::get(conn, id)
        .unwrap()
        .into_iter()
        .map(|c| (c.first, c.last, c.title))
        .collect()
}

#[test]
fn koakumas_chapters_come_with_its_metadata_and_in_the_background() {
    use pandeh_lookup::Clock;
    struct Time(std::cell::Cell<i64>);
    impl Clock for Time {
        fn now_ms(&self) -> i64 {
            self.0.get()
        }
        fn sleep_ms(&self, ms: i64) {
            self.0.set(self.0.get() + ms.max(1));
        }
    }
    let two = vec![
        (1, 48, "Part one".to_string()),
        (49, 97, "Part two".to_string()),
    ];
    let key = Some("api_key=abcdef0123456789");
    let never = std::sync::atomic::AtomicBool::new(false);
    let clock = Time(std::cell::Cell::new(1_700_000_000_000));

    // Read with its metadata (a refresh): the marks are asked for too, and kept.
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    db::add_source(&conn, id, "https://koakuma.moe/g/90020", "schale").unwrap();
    assert_eq!(
        pandeh_lookup::refresh_some(&conn, &[id], clock.now_ms()).unwrap(),
        1
    );
    let api = Api {
        seen: Default::default(),
    };
    pandeh_lookup::run(
        &conn,
        &pandeh_lookup::schale::SCHALE,
        &api,
        &clock,
        &pandeh_lookup::Settings::default(),
        key,
        &never,
    )
    .unwrap();
    assert!(api
        .seen
        .borrow()
        .iter()
        .any(|(u, _)| u.ends_with("/api/v1/galleries/90020/chapter-marks")));
    assert_eq!(chapters(&conn, id), two);
    // Asked once: nothing left for the background pass.
    assert_eq!(
        pandeh_lookup::chapters_left(&conn, &pandeh_lookup::schale::SCHALE, clock.now_ms())
            .unwrap(),
        0
    );

    // Linked before chapters were read: the background pass asks, once per gallery, with
    // nothing else queued. An old link (Koakuma's old numbering) is never asked.
    let conn = db::open_in_memory().unwrap();
    let id = gallery(
        &conn,
        "[Mizuno Kai] Don't Drift Off! I'm Only the Ferry Keeper! [English]",
        97,
        0,
    );
    db::add_source(&conn, id, "https://koakuma.moe/g/90020", "schale").unwrap();
    let none = gallery(&conn, "[Invented Circle] A Quiet Harbor [English]", 20, 0);
    db::add_source(&conn, none, "https://koakuma.moe/g/90031", "schale").unwrap();
    let old = gallery(&conn, "[Invented Circle] An Old Link [English]", 20, 0);
    db::add_source(
        &conn,
        old,
        "https://niyaniya.moe/g/1234/decaf0000005",
        "schale",
    )
    .unwrap();
    assert_eq!(
        pandeh_lookup::chapters_left(&conn, &pandeh_lookup::schale::SCHALE, clock.now_ms())
            .unwrap(),
        2
    );
    let api = Api {
        seen: Default::default(),
    };
    pandeh_lookup::run(
        &conn,
        &pandeh_lookup::schale::SCHALE,
        &api,
        &clock,
        &pandeh_lookup::Settings::default(),
        key,
        &never,
    )
    .unwrap();
    assert_eq!(chapters(&conn, id), two);
    assert!(chapters(&conn, none).is_empty());
    let asked: Vec<String> = api.seen.borrow().iter().map(|(u, _)| u.clone()).collect();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(
        !asked.iter().any(|u| u.contains("/galleries/1234")),
        "{asked:?}"
    );
    assert_eq!(
        pandeh_lookup::chapters_left(&conn, &pandeh_lookup::schale::SCHALE, clock.now_ms())
            .unwrap(),
        0
    );

    // Switched off: not asked.
    let conn = db::open_in_memory().unwrap();
    let id = gallery(&conn, "[Invented Circle] Switched Off [English]", 97, 0);
    db::add_source(&conn, id, "https://koakuma.moe/g/90020", "schale").unwrap();
    db::set_setting(&conn, pandeh_lookup::CHAPTERS_SETTING, "0").unwrap();
    let api = Api {
        seen: Default::default(),
    };
    pandeh_lookup::run(
        &conn,
        &pandeh_lookup::schale::SCHALE,
        &api,
        &clock,
        &pandeh_lookup::Settings::default(),
        key,
        &never,
    )
    .unwrap();
    assert!(api.seen.borrow().is_empty());
}

/// Koakuma's API with one gallery's versions: 700 (24 pages) → 701 (30) → 702 (36, the
/// newest). 710 → 711, whose older version isn't shown; 721 → 720, which leads back to 721.
struct Versions(std::cell::RefCell<Vec<String>>);

impl pandeh_lookup::Transport for Versions {
    fn get(&self, url: &str, _cookie: Option<&str>) -> anyhow::Result<pandeh_lookup::Response> {
        self.0.borrow_mut().push(url.to_string());
        let reply = |status, body: serde_json::Value| {
            Ok(pandeh_lookup::Response {
                status,
                body: body.to_string(),
                retry_after: None,
            })
        };
        if url.ends_with("/chapter-marks") {
            return reply(200, json!({"data": {"attributes": {"marks": []}}}));
        }
        // Several at once: those hidden (404) or merged into another are left out.
        if let Some((_, ids)) = url.split_once("filter%5Bid%5D=") {
            let one = |id: &str| -> serde_json::Value {
                serde_json::from_str(
                    &self
                        .get(&format!("https://koakuma.moe/api/v1/galleries/{id}"), None)
                        .unwrap()
                        .body,
                )
                .unwrap()
            };
            let shown: Vec<_> = ids
                .split("%2C")
                .map(|id| (id, one(id)))
                .filter(|(id, v)| v["data"]["id"] == *id)
                .map(|(_, v)| v["data"].clone())
                .collect();
            let mine = self.0.borrow().iter().rposition(|u| u == url).unwrap() + 1;
            self.0.borrow_mut().truncate(mine);
            return reply(200, json!({"data": shown, "included": []}));
        }
        let (id, pages, before, newest) = match url.rsplit('/').next().unwrap() {
            "700" => ("700", 24, None, Some("702")),
            "701" => ("701", 30, Some("700"), Some("702")),
            "702" => ("702", 36, Some("701"), None),
            "711" => ("711", 36, Some("710"), None),
            "720" | "721" => ("721", 36, Some("720"), None),
            _ => {
                return reply(
                    404,
                    json!({"errors": [{"status": "404", "code": "not-found", "detail": "Not found."}]}),
                )
            }
        };
        let rel =
            |n: Option<&str>| json!({"data": n.map(|n| json!({"type": "galleries", "id": n}))});
        reply(
            200,
            json!({"data": {"type": "galleries", "id": id,
            "attributes": {"title": "[Invented Circle] A Quiet Harbor", "url": format!("/g/{id}"), "category": {"name": "Manga"}, "language": {"name": "English"}, "pages": pages},
            "relationships": {"tags": {"data": []}, "previous_version": rel(before), "newer_version": rel(newest)}}, "included": []}),
        )
    }
    fn post_json(
        &self,
        _url: &str,
        _body: &str,
        _cookie: Option<&str>,
    ) -> anyhow::Result<pandeh_lookup::Response> {
        unreachable!()
    }
}

struct Ticking(std::cell::Cell<i64>);
impl pandeh_lookup::Clock for Ticking {
    fn now_ms(&self) -> i64 {
        self.0.get()
    }
    fn sleep_ms(&self, ms: i64) {
        self.0.set(self.0.get() + ms.max(1));
    }
}

fn read_versions(conn: &Connection, clock: &Ticking) -> Vec<String> {
    let api = Versions(Default::default());
    let never = std::sync::atomic::AtomicBool::new(false);
    pandeh_lookup::run(
        conn,
        &pandeh_lookup::schale::SCHALE,
        &api,
        clock,
        &pandeh_lookup::Settings::default(),
        Some("api_key=abcdef0123456789"),
        &never,
    )
    .unwrap();
    api.0
        .into_inner()
        .into_iter()
        .filter(|u| !u.ends_with("/chapter-marks"))
        .collect()
}

/// Waiting for its metadata, found by a search as gallery `n`.
fn found_as(conn: &Connection, id: i64, n: i64) {
    let remote = json!([{"id": n.to_string(), "token": "", "title": "[Invented Circle] A Quiet Harbor", "url": format!("https://koakuma.moe/g/{n}"), "score": 1.0}]);
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, remote, detail, queued_at, updated_at) VALUES (?1, 'schale', 'identified', ?2, '', 1, 1)", params![id, remote.to_string()]).unwrap();
}

fn state_and_link(conn: &Connection, id: i64) -> (String, Option<String>) {
    let state = conn
        .query_row(
            "SELECT state FROM lookup_queue WHERE gallery_id=?1 AND site='schale'",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    (
        state,
        conn.query_row("SELECT source_url FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap(),
    )
}

#[test]
fn an_older_copy_is_matched_to_koakumas_version_with_its_pages() {
    use pandeh_core::internal::{has, NEWER_COPY, NEWER_VERSION};
    let clock = Ticking(std::cell::Cell::new(1_700_000_000_000));
    let conn = db::open_in_memory().unwrap();
    let old = gallery(&conn, "[Invented Circle] A Quiet Harbor [English]", 24, 0);
    found_as(&conn, old, 702);
    let asked = read_versions(&conn, &clock);
    assert_eq!(asked.len(), 3, "each version once: {asked:?}");
    assert_eq!(
        state_and_link(&conn, old),
        ("done".into(), Some("https://koakuma.moe/g/700".into()))
    );
    assert!(has(&conn, old, NEWER_VERSION).unwrap());
    // Its numbers are not E-Hentai's: they stay out of that chain.
    assert!(pandeh_core::chain::place(&conn, old).unwrap().is_none());
    let newest = |id: i64| pandeh_core::chain::newest_on_site(&conn, id).unwrap();
    assert_eq!(newest(old).as_deref(), Some("https://koakuma.moe/g/702"));

    // The newest one here too: the old one is its older copy.
    let new = gallery(
        &conn,
        "[Invented Circle] A Quiet Harbor (Updated) [English]",
        36,
        0,
    );
    db::add_source(&conn, new, "https://koakuma.moe/g/702", "schale").unwrap();
    pandeh_lookup::refresh_some(&conn, &[old, new], clock.0.get()).unwrap();
    read_versions(&conn, &clock);
    assert!(has(&conn, old, NEWER_COPY).unwrap() && !has(&conn, old, NEWER_VERSION).unwrap());
    assert!(!has(&conn, new, NEWER_COPY).unwrap() && !has(&conn, new, NEWER_VERSION).unwrap());
    assert_eq!(pandeh_core::chain::superseded(&conn).unwrap(), [(old, new)]);
    assert_eq!((newest(old), newest(new)), (None, None));
}

#[test]
fn koakumas_versions_that_lead_nowhere_go_to_review() {
    let clock = Ticking(std::cell::Cell::new(1_700_000_000_000));
    let conn = db::open_in_memory().unwrap();
    let hidden = gallery(&conn, "[Invented Circle] A Quiet Harbor [English]", 24, 0);
    found_as(&conn, hidden, 711);
    let round = gallery(
        &conn,
        "[Invented Circle] A Quiet Harbor (2) [English]",
        24,
        0,
    );
    found_as(&conn, round, 721);
    let asked = read_versions(&conn, &clock);
    // Both at once; then their older versions at once, each left out and asked for alone.
    assert_eq!(asked.len(), 4, "{asked:?}");
    assert_eq!(state_and_link(&conn, hidden), ("review".into(), None));
    assert_eq!(state_and_link(&conn, round), ("review".into(), None));
}

#[test]
fn the_update_check_passes_over_sites_without_versions_and_waits_a_week_for_koakuma() {
    let clock = Ticking(std::cell::Cell::new(1_700_000_000_000));
    let conn = db::open_in_memory().unwrap();
    for (n, url) in [
        "https://niyaniya.moe/g/1234/decaf0000005",
        "https://hentainexus.com/view/91234",
        "https://panda.chaika.moe/gallery/1234/",
    ]
    .iter()
    .enumerate()
    {
        let id = gallery(&conn, &format!("[Invented Circle] Elsewhere {n}"), 20, 0);
        db::add_source(
            &conn,
            id,
            url,
            pandeh_lookup::recognise(url).unwrap().0.site(),
        )
        .unwrap();
    }
    let id = gallery(&conn, "[Invented Circle] A Quiet Harbor [English]", 24, 0);
    db::add_source(&conn, id, "https://koakuma.moe/g/700", "schale").unwrap();
    // A limit of one: the first three don't use it up.
    assert_eq!(
        pandeh_lookup::queue_update_checks(&conn, clock.0.get(), 1).unwrap(),
        1
    );
    assert_eq!(read_versions(&conn, &clock).len(), 1);
    assert!(pandeh_core::internal::has(&conn, id, pandeh_core::internal::NEWER_VERSION).unwrap());
    assert_eq!(
        pandeh_lookup::queue_update_checks(&conn, clock.0.get() + 1000, 1).unwrap(),
        0
    );
    // One marked before the newest version's link was kept: asked once more, for the link.
    conn.execute("DELETE FROM settings WHERE key LIKE 'newest_version:%'", [])
        .unwrap();
    for asked in [1, 0] {
        let now = clock.0.get() + 1000;
        assert_eq!(
            pandeh_lookup::queue_update_checks(&conn, now, 1).unwrap(),
            asked
        );
        read_versions(&conn, &clock);
        assert!(pandeh_core::chain::newest_on_site(&conn, id)
            .unwrap()
            .is_some());
    }
    assert_eq!(
        pandeh_lookup::queue_update_checks(&conn, clock.0.get() + 8 * 86_400_000, 1).unwrap(),
        1
    );
}

/// `filter[id]`, as documented: 800 and 801, 802 left out (merged into 803).
struct Many(std::cell::RefCell<Vec<String>>);

impl pandeh_lookup::Transport for Many {
    fn get(&self, url: &str, _cookie: Option<&str>) -> anyhow::Result<pandeh_lookup::Response> {
        self.0.borrow_mut().push(url.to_string());
        let one = |id: &str, source: serde_json::Value| {
            json!({"type": "galleries", "id": id,
                "attributes": {"title": format!("[Invented Circle] Lantern {id}"), "subtitle": "静かな港", "url": format!("/g/{id}"), "category": {"name": "Manga"},
                    "language": {"name": "English"}, "pages": 20, "size": 48_000_000, "source": source},
                "relationships": {"tags": {"data": (1..=12).map(|n| json!({"type": "tags", "id": n.to_string()})).collect::<Vec<_>>()},
                    "previous_version": {"data": null}, "newer_version": {"data": null}}})
        };
        let included: Vec<_> = (1..=12).map(|n| json!({"type": "tags", "id": n.to_string(), "attributes": {"name": format!("invented {n}"), "namespace": "female"}})).collect();
        let eh = json!({"site": "ehentai", "url": "https://e-hentai.org/g/3999001/decaf00001/"});
        let body = if url.ends_with("/me") {
            json!({"data": {"type": "members", "id": "x"}, "meta": {"key": {"scopes": ["library", "read"], "expires_at": "2027-03-01T12:00:00Z"}}})
        } else if url.contains("filter%5Bid%5D=") {
            json!({"data": [one("800", eh), one("801", json!({"site": "fakku", "url": "https://www.fakku.net/hentai/invented"}))], "included": included})
        } else {
            json!({"data": one("803", json!(null)), "included": included})
        };
        Ok(pandeh_lookup::Response {
            status: 200,
            body: body.to_string(),
            retry_after: None,
        })
    }
    fn post_json(
        &self,
        _url: &str,
        _body: &str,
        _cookie: Option<&str>,
    ) -> anyhow::Result<pandeh_lookup::Response> {
        unreachable!()
    }
}

#[test]
fn koakuma_galleries_are_read_many_at_once_with_all_their_tags() {
    let clock = Ticking(std::cell::Cell::new(1_700_000_000_000));
    let conn = db::open_in_memory().unwrap();
    db::set_setting(&conn, pandeh_lookup::CHAPTERS_SETTING, "0").unwrap();
    let ids: Vec<i64> = [800, 801, 802]
        .iter()
        .map(|n| {
            let id = gallery(
                &conn,
                &format!("[Invented Circle] Lantern {n} [English]"),
                20,
                0,
            );
            db::add_source(&conn, id, &format!("https://koakuma.moe/g/{n}"), "schale").unwrap();
            id
        })
        .collect();
    let read = || {
        pandeh_lookup::refresh_some(&conn, &ids, clock.0.get()).unwrap();
        let api = Many(Default::default());
        let never = std::sync::atomic::AtomicBool::new(false);
        pandeh_lookup::run(
            &conn,
            &pandeh_lookup::schale::SCHALE,
            &api,
            &clock,
            &pandeh_lookup::Settings::default(),
            Some("api_key=abcdef0123456789"),
            &never,
        )
        .unwrap();
        api.0.into_inner()
    };
    let asked = read();
    assert_eq!(
        asked,
        [
            "https://koakuma.moe/api/v1/galleries?filter%5Bid%5D=800%2C801%2C802",
            "https://koakuma.moe/api/v1/galleries/802"
        ]
    );
    for id in &ids {
        assert_eq!(
            labels(&conn, *id)
                .iter()
                .filter(|t| t.starts_with("female:invented"))
                .count(),
            12
        );
    }
    let info = pandeh_core::query::site_info(&conn, ids[1]).unwrap();
    assert_eq!(
        (info.title_jpn.as_str(), info.site_size),
        ("静かな港", 48_000_000)
    );
    let links = |id: i64| {
        db::sources(&conn, id)
            .unwrap()
            .into_iter()
            .map(|s| s.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        links(ids[2]),
        ["https://koakuma.moe/g/803"],
        "merged: its new number"
    );
    assert_eq!(
        links(ids[1]),
        ["https://koakuma.moe/g/801"],
        "a store is not linked"
    );
    // Imported from E-Hentai: linked there too, and that gallery's metadata is to be read, once.
    assert_eq!(links(ids[0]).len(), 2);
    let waiting = || {
        conn.query_row(
            "SELECT COUNT(*) FROM lookup_queue WHERE state='identified' AND site<>'schale'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(waiting(), 1);
    conn.execute("UPDATE lookup_queue SET state='done'", [])
        .unwrap();
    read();
    assert_eq!(waiting(), 0);
}

#[test]
fn koakuma_says_when_its_key_expires() {
    let k = pandeh_lookup::schale::key_info(&Many(Default::default()), "api_key=abcdef0123456789")
        .unwrap();
    assert_eq!(
        k,
        pandeh_lookup::schale::KeyInfo {
            expires_ms: Some(1_803_902_400_000),
            reads: true
        }
    );
}

#[test]
fn a_main_link_left_at_its_old_address_is_mended() {
    let conn = db::open_in_memory().unwrap();
    let id = gallery(&conn, "[Invented Circle] Moved", 20, 0);
    db::add_source(&conn, id, "https://koakuma.moe/g/700", "schale").unwrap();
    let kept = gallery(&conn, "[Invented Circle] Not Moved", 20, 0);
    db::add_source(
        &conn,
        kept,
        "https://niyaniya.moe/g/500/aaaaaaaaaaaa",
        "schale",
    )
    .unwrap();
    conn.execute(
        "UPDATE galleries SET source_url='https://niyaniya.moe/g/1234/decaf0000005' WHERE id=?1",
        [id],
    )
    .unwrap();
    assert_eq!(pandeh_lookup::schale::mend_main_links(&conn).unwrap(), 1);
    assert_eq!(pandeh_lookup::schale::mend_main_links(&conn).unwrap(), 0);
    let main = |id: i64| {
        conn.query_row("SELECT source_url FROM galleries WHERE id=?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
    };
    assert_eq!(
        (main(id).as_str(), main(kept).as_str()),
        (
            "https://koakuma.moe/g/700",
            "https://niyaniya.moe/g/500/aaaaaaaaaaaa"
        )
    );
}
