//! The language model's side of Tools → AI check, against a stand-in server speaking the
//! OpenAI chat API: the question as sent (text and pictures), a server that refuses JSON
//! mode, the answer read into a suggestion. Invented galleries only.

use pandeh_lookup::llm::{self, Endpoint};
use pandeh_lookup::{Candidate, Metadata, Review};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// Serves `answers` in turn (status, body); keeps each request's (path, body).
fn server(answers: Vec<(u16, String)>) -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for (stream, (status, body)) in listener.incoming().zip(answers) {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut buf = vec![0u8; length];
            reader.read_exact(&mut buf).unwrap();
            log.lock()
                .unwrap()
                .push((path, String::from_utf8_lossy(&buf).into_owned()));
            let reply = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    (url, seen)
}

fn meta(title: &str, pages: i64, lang: &str) -> Metadata {
    Metadata {
        posted: None,
        id: "1".into(),
        title: title.into(),
        title_jpn: String::new(),
        category: "Doujinshi".into(),
        pages,
        tags: vec![
            ("language".into(), lang.into()),
            ("artist".into(), "invented artist".into()),
        ],
        thumb: String::new(),
        versions: None,
        origin: None,
        rating: None,
        size: None,
        moved_from: None,
        chapters: None,
    }
}

fn candidate(n: u32, title: &str, pages: i64, lang: &str) -> Candidate {
    Candidate {
        id: n.to_string(),
        token: "decaf00000".into(),
        title: title.into(),
        url: format!("https://e-hentai.org/g/{n}/decaf00000/"),
        score: 0.6,
        listing: Some(meta(title, pages, lang)),
        favorite: false,
        cover_match: false,
        favcat: String::new(),
    }
}

fn review() -> Review {
    Review {
        gallery_id: 7,
        site: "e-hentai".into(),
        local_title: "(C105) [Invented Circle (Invented Artist)] Paper Lanterns 2 [English]".into(),
        local_pages: 24,
        confidence: 0.55,
        candidates: vec![
            candidate(
                91001,
                "(C105) [Invented Circle (Invented Artist)] Paper Lanterns 2 [Chinese]",
                24,
                "chinese",
            ),
            candidate(
                91002,
                "(C105) [Invented Circle (Invented Artist)] Paper Lanterns 2 [English]",
                25,
                "english",
            ),
        ],
        metadata: None,
        versions: Vec::new(),
        missing: Vec::new(),
        repeated: 0,
        searched_at: 0,
        display_title: "Paper Lanterns 2".into(),
        title_edited: false,
        title_jpn: String::new(),
        by_maker: false,
    }
}

#[test]
fn favorites_and_cover_finds_are_told_to_the_model() {
    let mut r = review();
    r.candidates[1].favorite = true;
    r.candidates[0].cover_match = true;
    let q = llm::review_question(&r, &[], &[]);
    let lines: Vec<&str> = q.lines().collect();
    let first = lines.iter().find(|l| l.starts_with("1. ")).unwrap();
    let second = lines.iter().find(|l| l.starts_with("2. ")).unwrap();
    assert!(
        first.contains("| found by the cover") && !first.contains("favorites"),
        "{q}"
    );
    assert!(
        second.contains("| in the user's favorites") && !second.contains("found by the cover"),
        "{q}"
    );
    // The instructions say what the marks mean.
    assert!(
        llm::REVIEW_CRITERIA.contains("\"in the user's favorites\"")
            && llm::REVIEW_CRITERIA.contains("\"found by the cover\"")
    );
}

#[test]
fn a_review_question_goes_to_the_model_and_its_answer_becomes_a_suggestion() {
    let r = review();
    let q = llm::review_question(&r, &["001.jpg".into(), "002.jpg".into()], &[false, false]);
    assert!(
        q.contains(
            "folder name: (C105) [Invented Circle (Invented Artist)] Paper Lanterns 2 [English]"
        ),
        "{q}"
    );
    assert!(q.contains("2. title: (C105) [Invented Circle (Invented Artist)] Paper Lanterns 2 [English] | pages: 25"), "{q}");
    assert!(q.contains("language: english"), "{q}");

    // A server without JSON mode: refused, then asked again without it; the answer wrapped in a code block.
    let content = "```json\n{\"choice\": 2, \"confidence\": 88, \"reason\": \"Same circle, title and language; one page more.\"}\n```";
    let ok =
        serde_json::json!({"choices": [{"message": {"role": "assistant", "content": content}}]})
            .to_string();
    let (url, seen) = server(vec![
        (
            200,
            r#"{"data":[{"id":"qwen2.5vl:7b"},{"id":"gemma3:12b"}]}"#.into(),
        ),
        (
            400,
            r#"{"error":"response_format is not supported"}"#.into(),
        ),
        (200, ok),
    ]);
    let ep = Endpoint {
        url: url.clone(),
        model: "qwen2.5vl:7b".into(),
        key: None,
        pictures: true,
        think: false,
    };
    assert!(ep.local());
    assert_eq!(llm::models(&ep).unwrap(), ["gemma3:12b", "qwen2.5vl:7b"]);
    let picture = llm::picture(
        &{
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(900, 1200, image::Rgb([200, 30, 30]))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            png.into_inner()
        },
        448,
    )
    .unwrap();
    let answer = llm::ask(
        &ep,
        &format!("{} {}", llm::REVIEW_CRITERIA, llm::REVIEW_ANSWER),
        &q,
        &[picture],
    )
    .unwrap();
    let s = llm::review_answer(&r, &answer, &ep.model, 5, true);
    assert_eq!(
        s.choice.as_ref().map(|c| c.0.as_str()),
        Some("https://e-hentai.org/g/91002/decaf00000/")
    );
    assert!((s.confidence - 0.88).abs() < 1e-9);
    assert!(s.reason.starts_with("Same circle"));

    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].0, "/v1/models");
    assert_eq!(seen[1].0, "/v1/chat/completions");
    assert!(seen[1].1.contains("response_format") && !seen[2].1.contains("response_format"));
    assert!(seen[2].1.contains("\"reasoning_effort\":\"none\""));
    let sent: serde_json::Value = serde_json::from_str(&seen[2].1).unwrap();
    assert_eq!(sent["model"], "qwen2.5vl:7b");
    let parts = sent["messages"][1]["content"].as_array().unwrap();
    assert!(parts[1]["image_url"]["url"]
        .as_str()
        .unwrap()
        .starts_with("data:image/jpeg;base64,/9j/"));

    // "None of them", and a choice past the list, are no choice.
    assert!(llm::review_answer(
        &r,
        &serde_json::json!({"choice": 0, "confidence": 0.7}),
        "m",
        0,
        true
    )
    .choice
    .is_none());
    assert!(
        llm::review_answer(&r, &serde_json::json!({"choice": "9"}), "m", 0, true)
            .choice
            .is_none()
    );
}

#[test]
fn suggestions_are_kept_until_decided_and_forgotten_once_the_review_is_gone() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "x", pandeh_core::db::RootRole::Library).unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 'g', 'g', 'g', 'g', 24, 0, 0, 0)",
        [root],
    )
    .unwrap();
    let gid = conn.last_insert_rowid();
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, 'e-hentai', 'review', 0, 0)", [gid]).unwrap();
    let mut r = review();
    r.gallery_id = gid;
    let s = llm::review_answer(
        &r,
        &serde_json::json!({"choice": 1, "confidence": 0.4, "reason": "x"}),
        "m1",
        1,
        true,
    );
    llm::save(&conn, "review", &s).unwrap();
    // Made under older instructions and still waiting: asked again.
    assert!(!llm::suggested(&conn, gid, "review", "m1").unwrap());
    let s = llm::Suggestion {
        at: llm::REVIEW_INSTRUCTIONS_FROM,
        ..s
    };
    llm::save(&conn, "review", &s).unwrap();
    assert!(llm::suggested(&conn, gid, "review", "m1").unwrap());
    assert!(!llm::suggested(&conn, gid, "review", "m2").unwrap());
    assert_eq!(llm::suggestions(&conn, "review").unwrap()[0].state, "new");
    assert_eq!(llm::prune_reviews(&conn).unwrap(), 0);
    // Decided by hand meanwhile: no longer offered, kept for the statistics.
    conn.execute(
        "UPDATE lookup_queue SET state='done' WHERE gallery_id=?1",
        [gid],
    )
    .unwrap();
    assert_eq!(llm::prune_reviews(&conn).unwrap(), 1);
    assert_eq!(
        llm::suggestions(&conn, "review").unwrap()[0].state,
        llm::GONE
    );
}

#[test]
fn statistics_compare_the_model_with_your_own_decisions_and_the_lookups_top_pick() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "x", pandeh_core::db::RootRole::Library).unwrap();
    let base = review();
    let mut gids = Vec::new();
    for n in 0..5 {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?3, ?3, ?2, 24, 0, 0, 0)",
            pandeh_core::rusqlite::params![root, format!("g{n}"), base.local_title],
        )
        .unwrap();
        let gid = conn.last_insert_rowid();
        let cands: Vec<serde_json::Value> = base
            .candidates
            .iter()
            .map(|c| serde_json::json!({"id": c.id, "token": c.token, "title": c.title, "url": c.url, "listing": {"id": c.id, "title": c.title, "category": "Doujinshi", "pages": 24, "tags": [["language", "english"]], "thumb": ""}}))
            .collect();
        conn.execute(
            "INSERT INTO lookup_queue(gallery_id, site, state, remote, confidence, queued_at, updated_at) VALUES (?1, 'e-hentai', 'review', ?2, 0.6, 0, 0)",
            pandeh_core::rusqlite::params![gid, serde_json::json!({"candidates": cands}).to_string()],
        )
        .unwrap();
        gids.push(gid);
    }
    let reviews = pandeh_lookup::reviews_all(&conn, None).unwrap();
    let r = |gid: i64| {
        reviews
            .iter()
            .find(|r| r.gallery_id == gid)
            .unwrap()
            .clone()
    };
    // The model's answers: 2nd result, 2nd, none, 2nd, 1st (the last left waiting).
    for (gid, choice, conf) in [
        (gids[0], 2, 0.9),
        (gids[1], 2, 0.8),
        (gids[2], 0, 0.7),
        (gids[3], 2, 0.95),
        (gids[4], 1, 0.5),
    ] {
        let s = llm::review_answer(
            &r(gid),
            &serde_json::json!({"choice": choice, "confidence": conf}),
            "m1",
            10,
            true,
        );
        llm::save(&conn, "review", &s).unwrap();
    }
    // By hand: you chose the 2nd (the model agreed; the lookup's top was wrong), the 1st (the
    // model was wrong, the lookup right), none of them (the model agreed).
    pandeh_lookup::accept(&conn, &r(gids[0]), 1, 20).unwrap();
    pandeh_lookup::accept(&conn, &r(gids[1]), 0, 20).unwrap();
    pandeh_lookup::skip(&conn, gids[2], "e-hentai", 20).unwrap();
    // The model's own suggestion accepted: not your judgement.
    pandeh_lookup::accept(&conn, &r(gids[3]), 1, 20).unwrap();
    pandeh_core::lookup_stats::mark_ai(&conn, gids[3], "e-hentai").unwrap();
    llm::set_state(&conn, gids[3], "review", "accepted").unwrap();
    llm::prune_reviews(&conn).unwrap();

    let s = llm::review_stats(&conn, None).unwrap();
    assert_eq!(
        (s.made, s.picked, s.none, s.waiting, s.accepted),
        (5, 4, 1, 1, 1)
    );
    assert_eq!(s.judged.len(), 3);
    assert_eq!(
        s.judged
            .iter()
            .map(|j| (j.model_right, j.lookup_right))
            .collect::<Vec<_>>(),
        [(true, false), (false, true), (true, false)]
    );
    let (model, lookup) = s.rates();
    assert!(
        (model.unwrap() - 2.0 / 3.0).abs() < 1e-9 && (lookup.unwrap() - 1.0 / 3.0).abs() < 1e-9
    );
    assert_eq!(s.models, [("m1".to_string(), 5, 3, 2)]);
    // The lookup's own statistics count only your three.
    let base = pandeh_core::lookup_stats::stats(&conn, &Default::default()).unwrap();
    assert_eq!((base.reviewed, base.top_right), (3, 1));
}

fn add_gallery(
    conn: &pandeh_core::rusqlite::Connection,
    root: i64,
    name: &str,
    pages: i64,
    mtime_ms: i64,
) -> i64 {
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?2, ?2, ?3, 5242880, ?4, 0)",
        pandeh_core::rusqlite::params![root, name, pages, mtime_ms * 1_000_000],
    )
    .unwrap();
    conn.last_insert_rowid()
}

#[test]
fn not_found_galleries_get_a_name_to_search_by_and_leave_the_list_once_searched_again() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "x", pandeh_core::db::RootRole::Library).unwrap();
    let gid = add_gallery(&conn, root, "sample_scan_v2_final", 20, 0);
    for site in ["e-hentai", "nhentai"] {
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, ?2, 'none', 0, 0)", pandeh_core::rusqlite::params![gid, site]).unwrap();
    }
    let lost = llm::not_found(&conn).unwrap();
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].sites.len(), 2);
    let q = llm::not_found_question(&lost[0], &["001.jpg".into()], false);
    assert!(q.contains("sample_scan_v2_final") && q.contains("001.jpg"));
    // The same name back is no suggestion; a new one is.
    let same = llm::not_found_answer(
        &lost[0],
        &serde_json::json!({"name": " sample_scan_v2_final ", "confidence": 0.5}),
        "m",
        1,
    );
    assert!(same.choice.is_none());
    let s = llm::not_found_answer(
        &lost[0],
        &serde_json::json!({"name": "[Example Circle]  Sample Story", "confidence": 0.8, "reason": "r"}),
        "m",
        1,
    );
    assert_eq!(
        s.choice.as_ref().unwrap().1,
        "[Example Circle] Sample Story"
    );
    llm::save(&conn, llm::TASK_NOT_FOUND, &s).unwrap();
    assert_eq!(llm::prune_not_found(&conn).unwrap(), 0);
    assert_eq!(llm::search_name(&conn, gid), None);
    // Accepted, as edited: searched again by it on both sites.
    assert_eq!(
        llm::accept_search(&conn, gid, "Sample Story", 2).unwrap(),
        2
    );
    assert_eq!(
        llm::search_name(&conn, gid).as_deref(),
        Some("Sample Story")
    );
    assert!(llm::not_found(&conn).unwrap().is_empty());
    assert_eq!(llm::search_outcomes(&conn).unwrap(), (1, 0, 0, 0));
    // A waiting suggestion for a gallery linked meanwhile is no longer offered.
    let other = add_gallery(&conn, root, "another_one", 10, 0);
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, 'e-hentai', 'none', 0, 0)", [other]).unwrap();
    let n = llm::not_found(&conn).unwrap().remove(0);
    llm::save(
        &conn,
        llm::TASK_NOT_FOUND,
        &llm::not_found_answer(&n, &serde_json::json!({"name": "Another One"}), "m", 1),
    )
    .unwrap();
    conn.execute(
        "UPDATE galleries SET source_url='https://example.org/g/1/a/' WHERE id=?1",
        [other],
    )
    .unwrap();
    assert_eq!(llm::prune_not_found(&conn).unwrap(), 1);
}

#[test]
fn a_duplicate_groups_answer_keeps_one_copy_and_goes_once_the_group_does() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "x", pandeh_core::db::RootRole::Library).unwrap();
    let a = add_gallery(&conn, root, "Sample Story", 20, 1_700_000_000_000);
    let b = add_gallery(&conn, root, "Sample Story (fixed)", 21, 1_766_016_000_000);
    let copies = llm::copies(&conn, &[b, a, 9999]).unwrap();
    assert_eq!(copies.len(), 2, "a gallery no longer there is left out");
    assert_eq!(llm::ymd(copies[0].file_date), "2025-12-18");
    let q = llm::dupes_question(
        &copies,
        false,
        &["same cover".into()],
        Some("copy 1 is a newer version of copy 2"),
        0,
        0,
        &Default::default(),
    );
    assert!(
        q.contains("1. folder name: Sample Story (fixed)")
            && q.contains("not linked")
            && q.contains("version history")
    );
    // Copy 1 (b) kept; kept under the group's first gallery.
    let s = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": "1", "confidence": 0.9, "reason": "newer"}),
        "m",
        1,
        true,
        &Default::default(),
    );
    assert_eq!(s.gallery_id, a);
    assert_eq!(llm::dupes_group(&s), (vec![a, b], Some(b)));
    let none = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": 0}),
        "m",
        1,
        true,
        &Default::default(),
    );
    assert_eq!(llm::dupes_group(&none).1, None);
    let out_of_range = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": 7}),
        "m",
        1,
        true,
        &Default::default(),
    );
    assert_eq!(out_of_range.choice, None);
    llm::save(&conn, llm::TASK_DUPES, &s).unwrap();
    assert_eq!(llm::prune_dupes(&conn, &[vec![b, a]]).unwrap(), 0);
    assert_eq!(llm::prune_dupes(&conn, &[]).unwrap(), 1);
    assert_eq!(
        llm::suggestions(&conn, llm::TASK_DUPES).unwrap()[0].state,
        llm::GONE
    );
}

#[test]
fn another_edition_is_never_a_sure_pick() {
    // A colorized gallery; the model picks the original although the colorized one is listed.
    let mut r = review();
    r.local_title =
        "[Invented Circle (Invented Artist)] Paper Lanterns 2 [English] [Colorized]".into();
    r.candidates = vec![
        candidate(
            91003,
            "[Invented Circle (Invented Artist)] Paper Lanterns 2 [English]",
            24,
            "english",
        ),
        candidate(
            91004,
            "[Invented Circle (Invented Artist)] Paper Lanterns 2 [English] [Colorized]",
            24,
            "english",
        ),
    ];
    let q = llm::review_question(&r, &[], &[]);
    assert!(q.contains("edition, by its name: colorized"), "{q}");
    assert!(q.contains("2. title: [Invented Circle (Invented Artist)] Paper Lanterns 2 [English] [Colorized] | pages: 24") && q.contains("| edition: colorized"), "{q}");
    let wrong = llm::review_answer(
        &r,
        &serde_json::json!({"choice": 1, "confidence": 0.9, "reason": "same title"}),
        "m",
        1,
        true,
    );
    assert!(
        wrong.confidence <= llm::EDITION_CAP
            && wrong.reason.starts_with(
                "Edition differs: this gallery is colorized, the result the original."
            ),
        "{wrong:?}"
    );
    let right = llm::review_answer(
        &r,
        &serde_json::json!({"choice": 2, "confidence": 0.9}),
        "m",
        1,
        true,
    );
    assert_eq!(right.confidence, 0.9);
    // An original gallery and a decensored result: the same.
    let mut r = review();
    r.candidates[1].title.push_str(" [Decensored]");
    assert!(
        llm::review_answer(
            &r,
            &serde_json::json!({"choice": 2, "confidence": 0.95}),
            "m",
            1,
            true
        )
        .confidence
            <= llm::EDITION_CAP
    );
}

#[test]
fn with_editions_not_kept_apart_another_edition_is_only_noted() {
    let mut r = review();
    r.candidates[1].title.push_str(" [Uncensored]");
    let s = llm::review_answer(
        &r,
        &serde_json::json!({"choice": 2, "confidence": 0.9}),
        "m",
        1,
        false,
    );
    assert_eq!(s.confidence, 0.9);
    assert!(s.reason.starts_with("Edition differs"), "{s:?}");
}

#[test]
fn copies_of_different_editions_are_never_surely_duplicates() {
    let copy = |id: i64, name: &str| llm::Copy {
        gallery_id: id,
        folder_name: name.into(),
        pages: 20,
        ..Default::default()
    };
    let copies = vec![
        copy(1, "[Invented Circle] Sample Story [English]"),
        copy(2, "[Invented Circle] Sample Story [English] [Uncensored]"),
    ];
    let q = llm::dupes_question(&copies, false, &[], None, 0, 0, &Default::default());
    assert!(
        q.contains("edition: the original, by its name") && q.contains("edition: uncensored"),
        "{q}"
    );
    let s = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": 2, "confidence": 0.92}),
        "m",
        1,
        true,
        &Default::default(),
    );
    assert!(
        s.confidence <= llm::EDITION_CAP && s.reason.starts_with("Edition differs"),
        "{s:?}"
    );
    // Not duplicates is what it should say: left as sure as it was.
    assert_eq!(
        llm::dupes_answer(
            &copies,
            false,
            &serde_json::json!({"keep": 0, "confidence": 0.92}),
            "m",
            1,
            true,
            &Default::default()
        )
        .confidence,
        0.92
    );
}

#[test]
fn suggestions_can_be_forgotten_to_be_asked_again_but_accepted_ones_stay() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "x", pandeh_core::db::RootRole::Library).unwrap();
    let mut ids = Vec::new();
    for name in ["a", "b", "c", "d"] {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?2, ?2, 24, 0, 0, 0)",
            pandeh_core::rusqlite::params![root, name],
        )
        .unwrap();
        ids.push(conn.last_insert_rowid());
    }
    let mut r = review();
    for (g, state) in ids.iter().zip(["new", "dismissed", "accepted", "new"]) {
        r.gallery_id = *g;
        llm::save(
            &conn,
            "review",
            &llm::review_answer(
                &r,
                &serde_json::json!({"choice": 1, "confidence": 0.5}),
                "m",
                llm::REVIEW_INSTRUCTIONS_FROM,
                true,
            ),
        )
        .unwrap();
        llm::set_state(&conn, *g, "review", state).unwrap();
    }
    // Picked ones: the accepted one stays.
    assert_eq!(llm::forget(&conn, "review", &[ids[0], ids[2]]).unwrap(), 1);
    assert!(!llm::suggested(&conn, ids[0], "review", "m").unwrap());
    assert!(llm::suggested(&conn, ids[2], "review", "m").unwrap());
    // All waiting; then the dismissed too.
    assert_eq!(llm::forget_all(&conn, "review", false).unwrap(), 1);
    assert_eq!(llm::forget_all(&conn, "review", true).unwrap(), 1);
    let left: Vec<String> = llm::suggestions(&conn, "review")
        .unwrap()
        .into_iter()
        .map(|s| s.state)
        .collect();
    assert_eq!(left, vec!["accepted"]);
}

#[test]
fn an_accepted_suggestion_taken_back_with_undo_waits_again() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "x", pandeh_core::db::RootRole::Library).unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 'a', 'a', 'a', 'a', 24, 0, 0, 0)",
        [root],
    )
    .unwrap();
    let mut r = review();
    r.gallery_id = conn.last_insert_rowid();
    llm::save(
        &conn,
        "review",
        &llm::review_answer(
            &r,
            &serde_json::json!({"choice": 1, "confidence": 0.9}),
            "m",
            llm::REVIEW_INSTRUCTIONS_FROM,
            true,
        ),
    )
    .unwrap();
    llm::set_state(&conn, r.gallery_id, "review", "accepted").unwrap();
    // Decided: not in review. Nothing comes back.
    assert_eq!(llm::revive_reviews(&conn).unwrap(), 0);
    // Undo puts the gallery back in review: the suggestion waits again.
    conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (?1, ?2, 'review', 0, 0)", pandeh_core::rusqlite::params![r.gallery_id, r.site]).unwrap();
    assert_eq!(llm::revive_reviews(&conn).unwrap(), 1);
    assert_eq!(llm::suggestions(&conn, "review").unwrap()[0].state, "new");
    // A dismissed one stays dismissed.
    llm::set_state(&conn, r.gallery_id, "review", "dismissed").unwrap();
    assert_eq!(llm::revive_reviews(&conn).unwrap(), 0);
}

#[test]
fn a_colored_cover_is_never_taken_for_a_colorized_edition() {
    // Covers are commonly in color with black-and-white pages: the edition comes from names only.
    assert!(!llm::REVIEW_CRITERIA.contains("colored cover on a work"));
    assert!(llm::REVIEW_CRITERIA.contains("never from the pictures"));
    assert!(llm::NOT_FOUND_CRITERIA.contains("doesn't make a gallery colorized"));
    assert!(llm::DUPES_CRITERIA.contains("never the covers"));
}

#[test]
fn own_instructions_replace_the_built_in_ones_and_waiting_suggestions_are_asked_again() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "C:/lib", pandeh_core::db::RootRole::Library)
            .unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 'a', 'a', 'a', 'a', 24, 0, 0, 0)",
        [root],
    )
    .unwrap();
    let gid = conn.last_insert_rowid();
    assert_eq!(llm::instructions(&conn, "review"), llm::REVIEW_CRITERIA);
    assert!(!llm::instructions_edited(&conn, "review"));
    assert!(llm::system_for(&conn, "review").ends_with(llm::REVIEW_ANSWER));

    let mut r = review();
    r.gallery_id = gid;
    let at = llm::REVIEW_INSTRUCTIONS_FROM + 1000;
    llm::save(
        &conn,
        "review",
        &llm::review_answer(
            &r,
            &serde_json::json!({"choice": 1, "confidence": 0.5}),
            "m",
            at,
            true,
        ),
    )
    .unwrap();
    assert!(llm::suggested(&conn, gid, "review", "m").unwrap());

    // Own instructions: told to the model with the answer format after them, and the
    // suggestion waiting from before is asked again.
    assert!(llm::set_instructions(
        &conn,
        "review",
        "  Prefer the uncensored edition.  ",
        at + 1
    )
    .unwrap());
    assert!(llm::instructions_edited(&conn, "review"));
    assert_eq!(
        llm::system_for(&conn, "review"),
        format!("Prefer the uncensored edition. {}", llm::REVIEW_ANSWER)
    );
    assert!(!llm::suggested(&conn, gid, "review", "m").unwrap());
    // The same text again changes nothing; the other steps keep theirs.
    assert!(
        !llm::set_instructions(&conn, "review", "Prefer the uncensored edition.", at + 2).unwrap()
    );
    assert_eq!(
        llm::instructions(&conn, llm::TASK_DUPES),
        llm::DUPES_CRITERIA
    );

    // Back to the built-in ones, by empty text or the same text.
    assert!(llm::set_instructions(&conn, "review", "", at + 3).unwrap());
    assert!(!llm::instructions_edited(&conn, "review"));
    assert!(!llm::set_instructions(&conn, "review", llm::REVIEW_CRITERIA, at + 4).unwrap());
    assert!(llm::editions_apart(&conn));
    pandeh_core::db::set_setting(&conn, llm::EDITIONS_APART_SETTING, "0").unwrap();
    assert!(!llm::editions_apart(&conn));
}

#[test]
fn look_alikes_of_languages_not_known_to_be_the_same_are_never_surely_duplicates() {
    let conn = pandeh_core::db::open_in_memory().unwrap();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "x", pandeh_core::db::RootRole::Library).unwrap();
    // An English translation and two copies without a language tag (raw ones, as a rule).
    let en = add_gallery(&conn, root, "[Sample Circle] Garden Walk [English]", 20, 0);
    let raw = add_gallery(&conn, root, "[Sample Circle] Garden Walk", 19, 0);
    let raw2 = add_gallery(&conn, root, "[Sample Circle] Garden Walk (2)", 19, 0);
    pandeh_core::tags::add(
        &conn,
        en,
        "language",
        "english",
        pandeh_core::tags::SOURCE_IMPORTED,
    )
    .unwrap();
    pandeh_core::tags::add(
        &conn,
        en,
        "language",
        "translated",
        pandeh_core::tags::SOURCE_IMPORTED,
    )
    .unwrap();
    let copies = llm::copies(&conn, &[en, raw, raw2]).unwrap();
    assert_eq!(copies[0].languages, Some(vec!["english".to_string()]));
    let q = llm::dupes_question(&copies, false, &[], None, 3, 3, &Default::default());
    assert!(
        q.contains("language: english") && q.contains("language: not stated"),
        "{q}"
    );
    assert!(q.contains("Then a page from inside copies 1 to 3"), "{q}");

    // Keeping the translation over the raw copies: held for a look.
    let s = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": 1, "confidence": 0.95, "reason": "complete"}),
        "m",
        1,
        true,
        &Default::default(),
    );
    assert!(
        s.confidence <= llm::EDITION_CAP
            && s.reason.starts_with("Language differs or isn't stated"),
        "{s:?}"
    );
    // The two raw copies alone: as sure as the model says.
    let raws = llm::copies(&conn, &[raw, raw2]).unwrap();
    assert_eq!(
        llm::dupes_answer(
            &raws,
            false,
            &serde_json::json!({"keep": 1, "confidence": 0.95}),
            "m",
            1,
            true,
            &Default::default()
        )
        .confidence,
        0.95
    );

    // The same files: one release whatever the tags; "not duplicates" is a misreading.
    let q = llm::dupes_question(&copies[..2], true, &[], None, 0, 0, &Default::default());
    assert!(
        q.contains("the same pictures, checked by the program"),
        "{q}"
    );
    assert_eq!(
        llm::dupes_answer(
            &copies[..2],
            true,
            &serde_json::json!({"keep": 1, "confidence": 0.95}),
            "m",
            1,
            true,
            &Default::default()
        )
        .confidence,
        0.95
    );
    let not = llm::dupes_answer(
        &copies[..2],
        true,
        &serde_json::json!({"keep": 0, "confidence": 0.9, "reason": "The covers are different."}),
        "m",
        1,
        true,
        &Default::default(),
    );
    assert!(
        not.confidence <= llm::EDITION_CAP && not.reason.starts_with("Every file is the same"),
        "{not:?}"
    );
}

#[test]
fn dupes_follow_the_users_rules_for_which_copy_to_keep() {
    let copy = |id: i64, name: &str, lang: &str| llm::Copy {
        gallery_id: id,
        folder_name: name.into(),
        pages: 20,
        size: 1 << 20,
        languages: Some(vec![lang.into()]),
        ..Default::default()
    };
    let copies = [
        copy(1, "[Sample Circle] Garden Walk [Japanese]", "japanese"),
        copy(2, "[Sample Circle] Garden Walk [English]", "english"),
    ];
    let prefer = pandeh_core::dupes::Prefer {
        language: "english".into(),
        ..Default::default()
    };
    let q = llm::dupes_question(&copies, false, &[], None, 0, 0, &prefer);
    assert!(
        q.contains("keep a copy in english") && q.contains("copy 2 is the one to keep (English)"),
        "{q}"
    );
    // Kept as the rules say: the language difference doesn't make it unsure.
    let s = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": 2, "confidence": 0.95}),
        "m",
        1,
        true,
        &prefer,
    );
    assert_eq!(s.confidence, 0.95);
    // Kept against them: never sure, and it says why.
    let s = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": 1, "confidence": 0.95}),
        "m",
        1,
        true,
        &prefer,
    );
    assert!(
        s.confidence <= llm::EDITION_CAP && s.reason.contains("Your rules keep copy 2"),
        "{s:?}"
    );
    // No rules: as before, languages apart are never sure.
    let s = llm::dupes_answer(
        &copies,
        false,
        &serde_json::json!({"keep": 2, "confidence": 0.95}),
        "m",
        1,
        true,
        &Default::default(),
    );
    assert!(s.confidence <= llm::EDITION_CAP);
}

/// A server that reads one request and then answers with `reply` (raw), after `wait`.
fn raw_server(reply: String, wait: std::time::Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                break;
            }
            if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                length = v.trim().parse().unwrap();
            }
        }
        let mut buf = vec![0u8; length];
        let _ = reader.read_exact(&mut buf);
        std::thread::sleep(wait);
        let _ = stream.write_all(reply.as_bytes());
    });
    url
}

#[test]
fn a_streamed_answer_is_put_together_and_a_stop_does_not_wait_for_it() {
    let ep = |url: String| Endpoint {
        url,
        model: "m".into(),
        key: None,
        pictures: false,
        think: false,
    };
    // Pieces of the answer as server-sent events.
    let events: String = ["{\"choice\":", " 2, \"confidence\"", ": 0.9}"]
        .iter()
        .map(|p| format!("data: {}\n\n", serde_json::json!({"choices": [{"delta": {"content": p}}]})))
        // The token counts last (include_usage), as Ollama and llama.cpp send them.
        .chain([format!("data: {}\n\n", serde_json::json!({"choices": [], "usage": {"prompt_tokens": 300, "completion_tokens": 40}})), "data: [DONE]\n\n".to_string()])
        .collect();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{events}"
    );
    let url = raw_server(reply, std::time::Duration::ZERO);
    let answer = llm::ask(&ep(url), "s", "q", &[]).unwrap();
    assert_eq!(answer["choice"], 2);
    // Counted for the speed shown (other tests' answers may be counted too).
    let sp = llm::speed();
    assert!(
        sp.answers >= 1 && sp.out_tokens >= 40 && sp.in_tokens >= 300,
        "{sp:?}"
    );

    // A model that takes long: stopped after a quarter second, it returns then, not when the answer would come.
    let url = raw_server(String::new(), std::time::Duration::from_secs(5));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let stop = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(250));
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        });
    }
    let started = std::time::Instant::now();
    let err = llm::ask_until(&ep(url), "s", "q", &[], &stop).unwrap_err();
    assert_eq!(err.to_string(), llm::STOPPED);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn what_each_question_sends_is_tunable_and_the_answer_keeps_to_it() {
    use llm::Tuning;
    // Defaults as before; a setting round-trips; out of range or missing takes the default.
    assert_eq!(Tuning::parse(""), Tuning::default());
    let t = Tuning {
        cover_px: 320,
        inside: false,
        page_px: 512,
        results: 4,
        result_covers: 2,
    };
    assert_eq!(Tuning::parse(&t.to_setting()), t);
    let odd = Tuning::parse("cover=5000;results=0;covers=9;junk");
    assert_eq!((odd.cover_px, odd.results, odd.result_covers), (448, 6, 6));
    assert_eq!(Tuning::parse("results=2;covers=3").result_covers, 2);

    // Two results asked about: the question lists two, and a third is no choice.
    let mut r = review();
    let third = r.candidates[0].clone();
    r.candidates.push(third);
    let q = llm::review_question_of(&r, &[], &[false, false], 2);
    assert!(q.contains("2. title:") && !q.contains("3. title:"), "{q}");
    assert!(llm::review_answer_of(
        &r,
        &serde_json::json!({"choice": 3, "confidence": 0.9}),
        "m",
        0,
        true,
        2
    )
    .choice
    .is_none());
    assert!(llm::review_answer_of(
        &r,
        &serde_json::json!({"choice": 2, "confidence": 0.9}),
        "m",
        0,
        true,
        2
    )
    .choice
    .is_some());
}

#[test]
fn a_model_that_thinks_unasked_is_cut_off_and_said_so() {
    let ep = |url: String| Endpoint {
        url,
        model: "m".into(),
        key: None,
        pictures: false,
        think: false,
    };
    // Thoughts only, then cut at the length limit: no answer.
    let events: String = ["Hmm, let", " me compare", " the titles"]
        .iter()
        .map(|p| {
            format!(
                "data: {}\n\n",
                serde_json::json!({"choices": [{"delta": {"content": "", "reasoning": p}}]})
            )
        })
        .chain([
            format!(
                "data: {}\n\n",
                serde_json::json!({"choices": [{"delta": {}, "finish_reason": "length"}]})
            ),
            "data: [DONE]\n\n".to_string(),
        ])
        .collect();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{events}"
    );
    let err = llm::ask(
        &ep(raw_server(reply, std::time::Duration::ZERO)),
        "s",
        "q",
        &[],
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("always thinks"), "{err:#}");
    assert!(llm::speed().unasked_thinking >= 1);
}

#[test]
fn more_pages_here_are_explained_and_never_sure() {
    let mut r = review();
    r.local_pages = 50;
    r.repeated = 25;
    let q = llm::review_question(&r, &[], &[]);
    assert!(
        q.contains("pages: 50") && q.contains("25, so 25 different pages"),
        "{q}"
    );
    let yes = serde_json::json!({"choice": 2, "confidence": 0.95, "reason": "same title"});
    // 25 different pages, 25 on the site: as sure as it says.
    assert_eq!(llm::review_answer(&r, &yes, "m", 1, true).confidence, 0.95);
    r.repeated = 0;
    assert_eq!(
        llm::review_answer(&r, &yes, "m", 1, true).confidence,
        llm::MORE_PAGES_CAP
    );
    // A result with the very title is pointed out.
    assert!(!q.contains("own title and maker"), "{q}");
    r.candidates[1].score = 1.0;
    assert!(llm::review_question(&r, &[], &[]).contains("own title and maker: 2."));
}

#[test]
fn the_model_writes_searches_once_when_none_fits() {
    let mut r = review();
    assert!(llm::worth_searching(&r));
    r.candidates[0].score = 0.9;
    assert!(!llm::worth_searching(&r), "the search did find this title");
    let q = llm::searches_question(&r, &["lantern_001.jpg".into()], true);
    assert!(
        q.contains("Paper Lanterns 2 [Chinese]")
            && q.contains("lantern_001.jpg")
            && q.contains("cover"),
        "{q}"
    );
    let answer = serde_json::json!({"searches": ["Invented Artist: \"Lanterns\"", "invented artist lanterns", "", "74267729", "kami no tourou", "紙の灯籠", "a fifth"]});
    assert_eq!(
        llm::searches_answer(&answer),
        ["invented artist lanterns", "kami no tourou", "紙の灯籠"]
    );
    assert!(llm::searches_answer(&serde_json::json!({"searches": "none"})).is_empty());

    let conn = pandeh_core::db::open_in_memory().unwrap();
    assert!(!llm::searches_on(&conn), "a trial: off unless turned on");
    let root = pandeh_core::db::add_root(&conn, "library", "x", pandeh_core::db::RootRole::Library)
        .unwrap();
    conn.execute(
        "INSERT INTO galleries(id, root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (7, ?1, 'a', 'a', 'a', 'f', 24, 0, 0, 1)",
        [root],
    )
    .unwrap();
    pandeh_lookup::enqueue(&conn, &["e-hentai"], &[7], 1).unwrap();
    let remote = serde_json::json!({"candidates": [{"id": "91001", "token": "abc", "title": "Another", "url": "https://e-hentai.org/g/91001/abc/", "score": 0.4}]});
    conn.execute(
        "UPDATE lookup_queue SET state='review', remote=?1",
        [remote.to_string()],
    )
    .unwrap();
    llm::save(
        &conn,
        "review",
        &llm::review_answer(
            &r,
            &serde_json::json!({"choice": 0, "confidence": 0.9}),
            "m",
            llm::REVIEW_INSTRUCTIONS_FROM,
            true,
        ),
    )
    .unwrap();
    assert!(!llm::searched(&conn, 7).unwrap());
    assert!(llm::search_further(&conn, &r, &["kami no tourou".into()], "m", 5).unwrap());
    assert!(llm::searched(&conn, 7).unwrap());
    assert!(
        llm::suggestions(&conn, "review").unwrap().is_empty(),
        "asked again once it is back"
    );
    assert_eq!(pandeh_lookup::ai_searches_waiting(&conn).unwrap(), 1);
}

/// Removing PandEH's data clears everything named here from the credential store. (The list
/// only: the store itself belongs to whoever runs the tests.)
#[test]
fn the_ai_checks_key_is_among_the_saved_credentials() {
    let names = pandeh_lookup::credential_names();
    assert!(names.contains(&pandeh_lookup::llm::KEY_SITE));
    for p in pandeh_lookup::providers() {
        assert!(names.contains(&p.site()) && names.contains(&p.pace_key()));
    }
}

#[test]
fn ai_check_is_off_until_turned_on_unless_it_was_set_up_before() {
    use pandeh_core::db::{open_in_memory, set_setting};
    let new = || open_in_memory().unwrap();

    // Never set up, also with the address looked at but no model chosen.
    let conn = new();
    assert!(!llm::enabled(&conn));
    set_setting(&conn, llm::URL_SETTING, llm::DEFAULT_URL).unwrap();
    set_setting(&conn, llm::MODEL_SETTING, " ").unwrap();
    assert!(!llm::enabled(&conn));
    set_setting(&conn, llm::ENABLED_SETTING, "1").unwrap();
    assert!(llm::enabled(&conn));

    // A model chosen before there was a switch: on, until turned off.
    let conn = new();
    set_setting(&conn, llm::MODEL_SETTING, "m").unwrap();
    assert!(llm::enabled(&conn));
    set_setting(&conn, llm::ENABLED_SETTING, "0").unwrap();
    assert!(!llm::enabled(&conn));

    // Suggestions made, the model taken away since.
    let conn = new();
    let root =
        pandeh_core::db::add_root(&conn, "lib", "C:/lib", pandeh_core::db::RootRole::Library)
            .unwrap();
    let gid = add_gallery(&conn, root, "a", 24, 0);
    conn.execute(
        "INSERT INTO ai_suggestions(gallery_id, task, at) VALUES (?1, 'review', 0)",
        [gid],
    )
    .unwrap();
    assert!(llm::enabled(&conn));
}
