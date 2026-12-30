//! The download queue against a stand-in server: resuming after a dropped
//! connection, refusing a web page instead of an archive, a dead link, the
//! limit on downloads at once, pausing and resuming.

use pandeh_core::db;
use pandeh_lookup::download::{self, Body, Fetch, Manager, Settings};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A file of `size` bytes that starts like a zip.
fn archive(size: usize, seed: u8) -> Vec<u8> {
    let mut v: Vec<u8> = (0..size)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect();
    v[..2].copy_from_slice(b"PK");
    v
}

/// Serves files by URL, honouring ranges. A URL in `drop_once` breaks off after
/// its first `drop_at` bytes the first time; `slow` paces reads.
struct Server {
    files: Mutex<Vec<(String, Vec<u8>, u16)>>,
    drop_once: Mutex<Vec<String>>,
    drop_at: usize,
    slow: Duration,
    open_now: Arc<AtomicUsize>,
    most_at_once: Arc<AtomicUsize>,
    ranges: Mutex<Vec<(String, u64)>>,
}

struct Reading {
    data: Vec<u8>,
    pos: usize,
    stop_at: usize,
    slow: Duration,
    open_now: Arc<AtomicUsize>,
}

impl Read for Reading {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.stop_at {
            if self.stop_at < self.data.len() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "connection reset",
                ));
            }
            return Ok(0);
        }
        std::thread::sleep(self.slow);
        let n = buf.len().min(64 * 1024).min(self.stop_at - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.open_now.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Fetch for Server {
    fn open(&self, url: &str, from: u64) -> anyhow::Result<Body> {
        self.ranges.lock().unwrap().push((url.to_string(), from));
        let (data, status) = self
            .files
            .lock()
            .unwrap()
            .iter()
            .find(|f| f.0 == url)
            .map(|f| (f.1.clone(), f.2))
            .unwrap_or((Vec::new(), 404));
        let now = self.open_now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_at_once.fetch_max(now, Ordering::SeqCst);
        let total = data.len();
        let mut drops = self.drop_once.lock().unwrap();
        let stop_at = if drops.contains(&url.to_string()) {
            drops.retain(|u| u != url);
            self.drop_at
        } else {
            total
        };
        let html = status == 200 && !data.starts_with(b"PK");
        Ok(Body {
            status: if from > 0 && status == 200 {
                206
            } else {
                status
            },
            total: Some(total as u64),
            content_type: if html {
                "text/html".into()
            } else {
                "application/zip".into()
            },
            range_start: (from > 0 && status == 200).then_some(from),
            range_note: String::new(),
            file_name: None,
            reader: Box::new(Reading {
                data,
                pos: from as usize,
                stop_at,
                slow: self.slow,
                open_now: self.open_now.clone(),
            }),
        })
    }
}

fn server(slow: Duration) -> Arc<Server> {
    Arc::new(Server {
        files: Mutex::new(Vec::new()),
        drop_once: Mutex::new(Vec::new()),
        drop_at: 300_000,
        slow,
        open_now: Arc::new(AtomicUsize::new(0)),
        most_at_once: Arc::new(AtomicUsize::new(0)),
        ranges: Mutex::new(Vec::new()),
    })
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn downloads_resume_refuse_pages_and_keep_to_the_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(5));
    let big = archive(1_000_000, 1);
    srv.files
        .lock()
        .unwrap()
        .push(("https://a.hath.network/1".into(), big.clone(), 200));
    srv.files.lock().unwrap().push((
        "https://a.hath.network/page".into(),
        b"<html><body>Archive not ready</body></html>".to_vec(),
        200,
    ));
    for i in 2..6u8 {
        srv.files.lock().unwrap().push((
            format!("https://a.hath.network/{i}"),
            archive(400_000, i),
            200,
        ));
    }
    // The first one breaks off part of the way; the next try must resume, not start over.
    srv.drop_once
        .lock()
        .unwrap()
        .push("https://a.hath.network/1".into());

    let messages = Arc::new(Mutex::new(Vec::new()));
    let m2 = messages.clone();
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 2,
            cbz: false,
            ..Settings::default()
        },
        true,
        move |m| m2.lock().unwrap().push(m.text),
    )
    .unwrap();
    let first = download::add(
        &conn,
        "https://a.hath.network/1",
        "https://e-hentai.org/g/1/a/",
        "[Artist] One: the \"first\"?",
    )
    .unwrap();
    let page = download::add(&conn, "https://a.hath.network/page", "", "Not an archive").unwrap();
    let dead = download::add(&conn, "https://a.hath.network/gone", "", "Dead link").unwrap();
    for i in 2..6 {
        download::add(
            &conn,
            &format!("https://a.hath.network/{i}"),
            "",
            &format!("Gallery {i}"),
        )
        .unwrap();
    }
    // The same link again is the same download.
    assert_eq!(
        download::add(&conn, "https://a.hath.network/1", "", "again").unwrap(),
        first
    );
    mgr.wake();

    wait_for("every download to end", || {
        download::list(&conn)
            .unwrap()
            .iter()
            .all(|r| r.state == "done" || r.state == "failed")
    });
    let rows = download::list(&conn).unwrap();
    let row = |id: i64| rows.iter().find(|r| r.id == id).unwrap().clone();

    // Resumed from where it broke off, and complete. The name is safe for Windows.
    let one = row(first);
    assert_eq!(one.state, "done");
    assert_eq!(std::fs::read(&one.dest).unwrap(), big);
    assert!(
        one.dest.ends_with("[Artist] One： the ＂first＂？.zip"),
        "{}",
        one.dest
    );
    assert!(srv
        .ranges
        .lock()
        .unwrap()
        .iter()
        .any(|(u, from)| u.ends_with("/1") && *from == 300_000));
    assert!(!std::fs::read_dir(&dir).unwrap().flatten().any(|e| e
        .file_name()
        .to_string_lossy()
        .starts_with("[Artist] One： the ＂first＂？.")
        && e.path().extension().is_some_and(|x| x == "part")));

    // A web page is not saved as an archive, and a dead link is not retried.
    assert_eq!(row(page).state, "failed");
    assert!(
        row(page).error.contains("Archive not ready"),
        "{}",
        row(page).error
    );
    assert_eq!(row(dead).state, "failed");
    assert!(row(dead).error.contains("HTTP 404"));
    assert_eq!(
        srv.ranges
            .lock()
            .unwrap()
            .iter()
            .filter(|(u, _)| u.ends_with("/gone"))
            .count(),
        1
    );
    assert_eq!(rows.iter().filter(|r| r.state == "done").count(), 5);
    assert!(
        srv.most_at_once.load(Ordering::SeqCst) <= 2,
        "{} at once",
        srv.most_at_once.load(Ordering::SeqCst)
    );
    assert!(messages
        .lock()
        .unwrap()
        .iter()
        .any(|m| m.starts_with("Download failed")));
}

#[test]
fn a_paused_download_resumes_from_its_partial_file() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(20));
    let data = archive(2_000_000, 7);
    srv.files
        .lock()
        .unwrap()
        .push(("https://b.hath.network/x".into(), data.clone(), 200));
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 3,
            cbz: true,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let id = download::add(&conn, "https://b.hath.network/x", "", "Big one").unwrap();
    mgr.wake();
    wait_for("some progress", || {
        mgr.live().get(&id).is_some_and(|l| l.done > 200_000)
    });
    mgr.pause(&conn, id).unwrap();
    wait_for("the pause", || mgr.live().is_empty());
    assert_eq!(download::list(&conn).unwrap()[0].state, "paused");
    let part = std::fs::metadata(dir.join(format!("Big one.{id}.part")))
        .unwrap()
        .len();
    assert!(part > 200_000 && part < data.len() as u64);

    mgr.resume(&conn, id).unwrap();
    wait_for("the end", || {
        download::list(&conn).unwrap()[0].state == "done"
    });
    let row = &download::list(&conn).unwrap()[0];
    assert!(row.dest.ends_with("Big one.cbz"));
    assert_eq!(std::fs::read(&row.dest).unwrap(), data);
    assert!(srv
        .ranges
        .lock()
        .unwrap()
        .iter()
        .any(|(_, from)| *from == part));
}

#[test]
fn galleries_of_the_same_name_downloaded_together_are_each_saved_whole() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(5));
    let mut want = Vec::new();
    for n in 1..=3u8 {
        // One length, so that a mix-up of the three shows in the bytes alone.
        let data = archive(1_500_000, n);
        let url = format!("https://b.hath.network/same/{n}");
        srv.files.lock().unwrap().push((url, data.clone(), 200));
        want.push(data);
    }
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 3,
            cbz: true,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let ids: Vec<i64> = (1..=3)
        .map(|n| {
            let url = format!("https://b.hath.network/same/{n}");
            download::add(&conn, &url, "", "Same name").unwrap()
        })
        .collect();
    mgr.wake();
    wait_for("all three", || {
        download::list(&conn)
            .unwrap()
            .iter()
            .all(|r| r.state == "done")
    });
    assert!(srv.most_at_once.load(Ordering::SeqCst) > 1, "together");
    let rows = download::list(&conn).unwrap();
    for (id, data) in ids.iter().zip(&want) {
        let row = rows.iter().find(|r| r.id == *id).unwrap();
        assert!(std::fs::read(&row.dest).unwrap() == *data, "{}", row.dest);
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
}

#[test]
fn an_unfinished_file_from_before_they_were_numbered_is_carried_on() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    std::fs::create_dir_all(&dir).unwrap();
    let srv = server(Duration::ZERO);
    let data = archive(900_000, 5);
    let url = "https://b.hath.network/older";
    srv.files
        .lock()
        .unwrap()
        .push((url.into(), data.clone(), 200));
    std::fs::write(dir.join("Older.part"), &data[..400_000]).unwrap();
    download::add(&conn, url, "", "Older").unwrap();
    let _mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    wait_for("the end", || {
        download::list(&conn).unwrap()[0].state == "done"
    });
    assert_eq!(*srv.ranges.lock().unwrap(), [(url.to_string(), 400_000)]);
    let row = &download::list(&conn).unwrap()[0];
    assert!(std::fs::read(&row.dest).unwrap() == data);
    assert!(!dir.join("Older.part").exists());
}

#[test]
fn a_name_chosen_while_it_downloads_is_the_finished_files_name() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(20));
    let data = archive(1_500_000, 9);
    srv.files
        .lock()
        .unwrap()
        .push(("https://c.hath.network/y".into(), data.clone(), 200));
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let id = download::add(&conn, "https://c.hath.network/y", "", "Queued Name").unwrap();
    mgr.wake();
    wait_for("some progress", || {
        mgr.live().get(&id).is_some_and(|l| l.done > 100_000)
    });
    download::rename(&conn, id, "Chosen Name").unwrap();
    wait_for("the end", || {
        download::list(&conn).unwrap()[0].state == "done"
    });
    let row = &download::list(&conn).unwrap()[0];
    assert!(row.dest.ends_with("Chosen Name.zip"), "{}", row.dest);
    assert_eq!(std::fs::read(&row.dest).unwrap(), data);
}

#[test]
fn an_archive_servers_ready_page_leads_to_the_file() {
    // A link to the "ready" page becomes the file link when queued.
    assert_eq!(
        download::file_link("https://abc.hath.network/archive/1/key/x/0"),
        "https://abc.hath.network/archive/1/key/x/0?start=1"
    );
    assert_eq!(
        download::file_link("https://abc.hath.network/archive/1/key/x/0?start=1"),
        "https://abc.hath.network/archive/1/key/x/0?start=1"
    );
    assert_eq!(
        download::file_link("https://example.com/archive/1/file.zip"),
        "https://example.com/archive/1/file.zip"
    );

    // And if the server sends its ready page anyway, the link on it is followed.
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(1));
    let data = archive(300_000, 3);
    let ready = "<html><body><div id=\"db\"><p>The file was successfully prepared, and is ready for download.<br><strong>Gallery.zip</strong><br>\
                 <a href=\"https://c.hath.network/archive/9/key/y/0?start=1&amp;x=2\">Click Here To Start Downloading</a></p></div></body></html>";
    srv.files.lock().unwrap().push((
        "https://c.hath.network/archive/9/key/y/0?start=1".into(),
        ready.as_bytes().to_vec(),
        200,
    ));
    srv.files.lock().unwrap().push((
        "https://c.hath.network/archive/9/key/y/0?start=1&x=2".into(),
        data.clone(),
        200,
    ));
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let id = download::add(
        &conn,
        "https://c.hath.network/archive/9/key/y/0",
        "",
        "Gallery",
    )
    .unwrap();
    mgr.wake();
    wait_for("the download", || {
        download::list(&conn)
            .unwrap()
            .iter()
            .all(|r| r.state == "done" || r.state == "failed")
    });
    let row = download::list(&conn)
        .unwrap()
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    assert_eq!(row.state, "done", "{}", row.error);
    assert_eq!(std::fs::read(&row.dest).unwrap(), data);
}

#[test]
fn a_download_gets_two_tries_and_the_allowance_notice_stops_it_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(1));
    // A server that keeps failing, and one whose allowance for the gallery is used up.
    srv.files.lock().unwrap().push((
        "https://d.hath.network/busy".into(),
        b"<html>Server busy</html>".to_vec(),
        503,
    ));
    let notice = "<html><body>You have clocked too many downloaded bytes on this gallery. Please try again later.</body></html>";
    srv.files.lock().unwrap().push((
        "https://d.hath.network/spent".into(),
        notice.as_bytes().to_vec(),
        403,
    ));
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 2,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let busy = download::add(
        &conn,
        "https://d.hath.network/busy",
        "https://e-hentai.org/g/1/a/",
        "Busy",
    )
    .unwrap();
    let spent = download::add(
        &conn,
        "https://d.hath.network/spent",
        "https://e-hentai.org/g/2/b/",
        "Spent",
    )
    .unwrap();
    mgr.wake();
    wait_for("both to fail", || {
        download::list(&conn)
            .unwrap()
            .iter()
            .all(|r| r.state == "failed")
    });
    let rows = download::list(&conn).unwrap();
    let row = |id: i64| rows.iter().find(|r| r.id == id).unwrap().clone();
    let opens = |u: &str| {
        srv.ranges
            .lock()
            .unwrap()
            .iter()
            .filter(|(x, _)| x == u)
            .count()
    };

    // Two tries, then it says to download by hand.
    assert_eq!(opens("https://d.hath.network/busy"), 2);
    assert!(
        row(busy).error.contains("by hand in the browser"),
        "{}",
        row(busy).error
    );
    // The allowance notice is read out and not tried again.
    assert_eq!(opens("https://d.hath.network/spent"), 1);
    assert!(
        row(spent).error.contains("allowance is used up"),
        "{}",
        row(spent).error
    );

    // Retrying by hand gives one more try, not a fresh pair.
    mgr.resume(&conn, busy).unwrap();
    wait_for("the retry to fail", || {
        opens("https://d.hath.network/busy") == 3
            && download::list(&conn)
                .unwrap()
                .iter()
                .all(|r| r.state == "failed")
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(opens("https://d.hath.network/busy"), 3);
}

#[test]
fn unfinished_downloads_wait_at_launch_when_resuming_is_off() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(1));
    let data = archive(100_000, 5);
    srv.files
        .lock()
        .unwrap()
        .push(("https://e.hath.network/a".into(), data.clone(), 200));
    // As left by the last session: one running, one waiting, one held because the library has it.
    let running = download::add(&conn, "https://e.hath.network/a", "", "Running").unwrap();
    let waiting = download::add(&conn, "https://e.hath.network/b", "", "Waiting").unwrap();
    let held = download::add(&conn, "https://e.hath.network/c", "", "Held").unwrap();
    conn.execute("UPDATE downloads SET state='active' WHERE id=?1", [running])
        .unwrap();
    conn.execute(
        "UPDATE downloads SET state='paused', note='Already in your library: Held' WHERE id=?1",
        [held],
    )
    .unwrap();

    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 2,
            cbz: false,
            ..Settings::default()
        },
        false,
        |_| {},
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let state = |id: i64| {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
            .state
    };
    assert_eq!(
        (state(running), state(waiting), state(held)),
        ("paused".into(), "paused".into(), "paused".into())
    );
    assert!(
        srv.ranges.lock().unwrap().is_empty(),
        "nothing is fetched until resumed"
    );

    // "Resume all" starts the two, and leaves the held one for the user to decide.
    assert_eq!(mgr.resume_all(&conn).unwrap(), 2);
    assert_eq!(state(held), "paused");
    wait_for("the running one", || state(running) == "done");
}

/// A picture as the image servers send it (starts like a JPEG).
fn picture(n: u8) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
    v.extend((0..2000).map(|i| (i as u8).wrapping_add(n)));
    v
}

#[test]
fn a_gallery_downloads_image_by_image_and_stops_at_70_percent_of_the_image_limit() {
    // Fast, and with a stand-in sign-in rather than any saved on this computer.
    std::env::set_var("PANDEH_IMAGE_GAP_MS", "1");
    std::env::set_var("PANDEH_TEST_SESSION", "ipb_member_id=1; ipb_pass_hash=x");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    {
        let mut files = srv.files.lock().unwrap();
        // The gallery page lists three pages; each image page shows its picture.
        let mut list =
            String::from("<p class=\"gpc\">Showing 1 - 3 of 3 images</p><div id=\"gdt\">");
        for n in 1..=3u8 {
            list.push_str(&format!("<a href=\"https://e-hentai.org/s/a1b2c3d4e{n}/7-{n}\"><div><div title=\"Page {n}: scan_{n:02}.png\" style=\"x\"></div><div>Page {n}</div></div></a>"));
            files.push((
                format!("https://e-hentai.org/s/a1b2c3d4e{n}/7-{n}"),
                format!("<img id=\"img\" src=\"https://h.hath.network/i/{n}.jpg\" style=\"\">")
                    .into_bytes(),
                200,
            ));
            files.push((format!("https://h.hath.network/i/{n}.jpg"), picture(n), 200));
        }
        list.push_str("</div>");
        files.push((
            "https://e-hentai.org/g/7/abc7/".into(),
            list.into_bytes(),
            200,
        ));
        // 70% of 50,000 is 35,000: room for two more pictures.
        files.push(("https://e-hentai.org/home.php".into(), b"<p>You are currently at <strong>34,998</strong> towards your account limit of <strong>50,000</strong>.</p>".to_vec(), 200));
    }
    let messages = Arc::new(Mutex::new(Vec::new()));
    let m2 = messages.clone();
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: true,
            ..Settings::default()
        },
        true,
        move |m| m2.lock().unwrap().push(m.text),
    )
    .unwrap();
    // Only E-Hentai and ExHentai galleries.
    assert!(
        download::add_images(&conn, "https://example.com/g/7/abc7/", "x", "", "", false).is_err()
    );
    let id = download::add_images(
        &conn,
        "https://e-hentai.org/g/7/abc7/",
        "[Circle] Seven",
        "",
        "",
        false,
    )
    .unwrap();
    assert_eq!(
        download::add_images(
            &conn,
            "https://e-hentai.org/g/7/abc7/",
            "again",
            "",
            "",
            false
        )
        .unwrap(),
        id
    );
    let next = download::add_images(
        &conn,
        "https://e-hentai.org/g/17/abc7/",
        "[Circle] Seventeen",
        "",
        "",
        false,
    )
    .unwrap();
    mgr.wake();
    let row = || {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
    };
    wait_for("the download to pause at the ceiling", || {
        row().state == "paused"
    });
    let r = row();
    // Not a failure: it goes on by itself.
    assert!(r.by_images && r.resting());
    // The one waiting behind it rests too, without asking the site for anything.
    let waiting = download::list(&conn).unwrap().remove(1);
    assert!(waiting.id == next && waiting.resting());
    assert!(!srv
        .ranges
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.0.contains("/g/17/")));
    conn.execute("DELETE FROM downloads WHERE id=?1", [next])
        .unwrap();
    assert!(r.error.contains("70%"), "{}", r.error);
    // Two pictures kept for the retry; My Home read once.
    let work = dir.join(format!("[Circle] Seven.{id}.images"));
    assert_eq!(std::fs::read_dir(&work).unwrap().count(), 2);
    let homes = || {
        srv.ranges
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.0.ends_with("/home.php"))
            .count()
    };
    assert_eq!(homes(), 1);

    // Kept paused by hand, it is like any other paused one; so is what a start without
    // resuming finds.
    mgr.pause(&conn, id).unwrap();
    assert!(row().state == "paused" && !row().resting());
    // An hour on it goes on by itself; one that a version before 1.3.0 stopped does too.
    conn.execute(
        "UPDATE downloads SET error='paused at 70% of the image limit' WHERE id=?1",
        [id],
    )
    .unwrap();
    // Ten minutes on My Home says less than PandEH counted: it is read before stopping again,
    // and the retry fetches only the third.
    let ago = pandeh_core::now_ms() - 10 * 60_000;
    db::set_setting(
        &conn,
        "image_quota",
        &format!("34998,50000,{ago},36000,{ago},1002"),
    )
    .unwrap();
    srv.files
        .lock()
        .unwrap()
        .iter_mut()
        .find(|f| f.0.ends_with("/home.php"))
        .unwrap()
        .1 = b"<p>You are currently at <strong>23,658</strong> towards your account limit of <strong>50,000</strong>.</p>".to_vec();
    db::set_setting(
        &conn,
        "image_rest_until",
        &pandeh_core::now_ms().to_string(),
    )
    .unwrap();
    wait_for("the download to go on and finish", || row().state == "done");
    assert_eq!(homes(), 2);
    let got = |u: &str| {
        srv.ranges
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.0 == u)
            .count()
    };
    assert_eq!(
        (
            got("https://h.hath.network/i/1.jpg"),
            got("https://h.hath.network/i/3.jpg")
        ),
        (1, 1)
    );
    // One archive, the pictures in order under the site's names (the extension they came in).
    let dest = std::path::PathBuf::from(row().dest);
    assert!(dest.ends_with("[Circle] Seven.cbz"), "{}", dest.display());
    assert!(!work.exists());
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    let names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert_eq!(names, ["scan_01.jpg", "scan_02.jpg", "scan_03.jpg"]);
    // Counted from what My Home said then: one picture since.
    let q = download::Quota::lately(&conn).unwrap();
    assert_eq!((q.home, q.max, q.hits), (23_658.0, 50_000.0, 1.0));
    drop(mgr);
    closed_in_the_middle_a_big_image_download_carries_on_where_it_was();
    odd_names_keep_the_page_order_and_a_broken_server_is_passed_over();
    signed_out_an_image_download_stops_at_the_sites_limit_picture();
}

/// Run after the signed-in case (they share process-wide test settings).
fn odd_names_keep_the_page_order_and_a_broken_server_is_passed_over() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    {
        let mut files = srv.files.lock().unwrap();
        let mut list =
            String::from("<p class=\"gpc\">Showing 1 - 3 of 3 images</p><div id=\"gdt\">");
        for (n, name) in [(1u8, "cover"), (2, "1"), (3, "1")] {
            let page = format!("https://e-hentai.org/s/e1b2c3d4e{n}/8-{n}");
            list.push_str(&format!(
                "<a href=\"{page}\"><div title=\"Page {n}: {name}.png\"></div></a>"
            ));
            let view = |i: &str| {
                format!("<img id=\"img\" src=\"https://h.hath.network/{i}.jpg\"><a onclick=\"return nl('4-{n}')\">")
                    .into_bytes()
            };
            // The server first named for page 2 is broken.
            if n == 2 {
                files.push((page.clone(), view("broken"), 200));
                files.push((format!("{page}?nl=4-2"), view("2"), 200));
                files.push(("https://h.hath.network/broken.jpg".into(), vec![], 503));
            } else {
                files.push((page, view(&n.to_string()), 200));
            }
            files.push((format!("https://h.hath.network/{n}.jpg"), picture(n), 200));
        }
        // A comment with a link to another gallery's picture.
        list.push_str("</div><div id=\"cdiv\"><a href=\"https://e-hentai.org/s/ffffffffff/5-729\">see</a></div>");
        files.push((
            "https://e-hentai.org/g/8/abc8/".into(),
            list.into_bytes(),
            200,
        ));
        files.push(("https://e-hentai.org/home.php".into(), b"<p>You are currently at <strong>1</strong> towards your account limit of <strong>50,000</strong>.</p>".to_vec(), 200));
    }
    let settings = Settings {
        dir: dir.clone(),
        at_once: 1,
        cbz: false,
        ..Settings::default()
    };
    let mgr = Manager::start(path.clone(), srv.clone(), settings, true, |_| {}).unwrap();
    let url = "https://e-hentai.org/g/8/abc8/";
    let id = download::add_images(&conn, url, "Eight", "", "", false).unwrap();
    mgr.wake();
    let row = || {
        let all = download::list(&conn).unwrap();
        all.into_iter().find(|r| r.id == id).unwrap()
    };
    wait_for("the download to end", || {
        ["done", "failed"].contains(&row().state.as_str())
    });
    assert_eq!((row().state.as_str(), row().error.as_str()), ("done", ""));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(row().dest).unwrap()).unwrap();
    for (i, name) in ["1_cover.jpg", "2_1.jpg", "3_1.jpg"].iter().enumerate() {
        let mut f = zip.by_index(i).unwrap();
        assert_eq!(f.name().unwrap(), *name);
        let mut got = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut got).unwrap();
        assert_eq!(got, picture(i as u8 + 1));
    }
}

/// Run after the signed-in case (the two share process-wide test settings).
fn closed_in_the_middle_a_big_image_download_carries_on_where_it_was() {
    const PAGES: usize = 700;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    {
        let mut files = srv.files.lock().unwrap();
        let mut list =
            format!("<p class=\"gpc\">Showing 1 - {PAGES} of {PAGES} images</p><div id=\"gdt\">");
        for n in 1..=PAGES {
            let page = format!("https://e-hentai.org/s/c1b2c3{n:04}/9-{n}");
            list.push_str(&format!("<a href=\"{page}\"><div><div title=\"Page {n}: {n:03}.jpg\" style=\"x\"></div></div></a>"));
            let img = format!("https://h.hath.network/k/{n}.jpg");
            files.push((
                page,
                format!("<img id=\"img\" src=\"{img}\">").into_bytes(),
                200,
            ));
            files.push((img, picture(n as u8), 200));
        }
        list.push_str("</div>");
        files.push((
            "https://e-hentai.org/g/9/abc9/".into(),
            list.into_bytes(),
            200,
        ));
        files.push(("https://e-hentai.org/home.php".into(), b"<p>You are currently at <strong>0</strong> towards your account limit of <strong>50,000</strong>.</p>".to_vec(), 200));
    }
    let start = || {
        let settings = Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        };
        Manager::start(path.clone(), srv.clone(), settings, true, |_| {}).unwrap()
    };
    let link = "https://e-hentai.org/g/9/abc9/";
    let id = download::add_images(&conn, link, "Nine", "", "", false).unwrap();
    let work = dir.join(format!("Nine.{id}.images"));
    // Most of it is in from before, and one page was cut short by a power cut.
    std::fs::create_dir_all(&work).unwrap();
    for n in 1..=650usize {
        std::fs::write(work.join(format!("{n:04}-{n:03}.jpg")), picture(n as u8)).unwrap();
    }
    std::fs::write(work.join("0651-651.jpg.part"), b"half").unwrap();
    let fetched = || {
        let r = srv.ranges.lock().unwrap();
        r.iter().filter(|r| r.0.contains("/k/")).count()
    };
    let state = || {
        let rows = download::list(&conn).unwrap();
        let row = rows.into_iter().find(|r| r.id == id).unwrap();
        assert_ne!(row.state, "failed", "{}", row.error);
        row.state
    };
    // Closed after a few more pages, then started again.
    let mgr = start();
    mgr.wake();
    wait_for("some pages", || state() != "done" && fetched() >= 5);
    drop(mgr);
    assert_eq!(state(), "active");
    let before = fetched();
    assert!(before < 50, "{before}");
    let mgr = start();
    wait_for("the rest", || state() == "done");
    // Each page once, but for one being fetched as it closed.
    assert!((50..=51).contains(&fetched()), "{}", fetched());
    let dest = download::list(&conn).unwrap()[0].dest.clone();
    let zip = zip::ZipArchive::new(std::fs::File::open(dest).unwrap()).unwrap();
    assert_eq!(zip.len(), PAGES);
    assert!(!work.exists());
    drop(mgr);
}

/// Run after the signed-in case (the two share process-wide test settings).
fn signed_out_an_image_download_stops_at_the_sites_limit_picture() {
    std::env::set_var("PANDEH_IMAGE_GAP_MS", "1");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    {
        let mut files = srv.files.lock().unwrap();
        let mut list =
            String::from("<p class=\"gpc\">Showing 1 - 2 of 2 images</p><div id=\"gdt\">");
        for n in 1..=2u8 {
            list.push_str(&format!("<a href=\"https://e-hentai.org/s/b1b2c3d4e{n}/8-{n}\"><div><div title=\"Page {n}: {n}.jpg\" style=\"x\"></div></div></a>"));
        }
        list.push_str("</div>");
        files.push((
            "https://e-hentai.org/g/8/abc8/".into(),
            list.into_bytes(),
            200,
        ));
        files.push((
            "https://e-hentai.org/s/b1b2c3d4e1/8-1".into(),
            b"<img id=\"img\" src=\"https://h.hath.network/j/1.jpg\">".to_vec(),
            200,
        ));
        files.push(("https://h.hath.network/j/1.jpg".into(), picture(1), 200));
        // The second page shows the site's "limit reached" picture instead.
        files.push((
            "https://e-hentai.org/s/b1b2c3d4e2/8-2".into(),
            b"<img id=\"img\" src=\"https://ehgt.org/g/509.gif\">".to_vec(),
            200,
        ));
    }
    // Signed out, so My Home is never read (the limit is the IP address's).
    std::env::set_var("PANDEH_TEST_SESSION", "");
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let id = download::add_images(
        &conn,
        "https://e-hentai.org/g/8/abc8/",
        "Eight",
        "",
        "",
        false,
    )
    .unwrap();
    mgr.wake();
    let row = || {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
    };
    wait_for("the download to stop", || row().state == "failed");
    assert!(
        row().error.contains("limit picture")
            && row().error.contains(
                "after 1 picture in this download; about 1 hit of PandEH's still counting"
            ),
        "{}",
        row().error
    );
    let hit = download::LimitHit::last(&conn).unwrap();
    assert_eq!(
        (hit.pictures, hit.level.round(), hit.how.as_str()),
        (1, 1.0, "the limit picture")
    );
    assert_eq!(
        std::fs::read_dir(dir.join(format!("Eight.{id}.images")))
            .unwrap()
            .count(),
        1
    );
    assert!(!srv
        .ranges
        .lock()
        .unwrap()
        .iter()
        .any(|r| r.0.contains("home.php") || r.0.contains("509.gif")));
    drop(mgr);
    an_ip_limited_account_is_counted_and_a_ban_says_how_far();
}

/// Two galleries image by image, with room for three downloads at once: still one at a
/// time (run last, after the cases above: they share process-wide test settings).
fn image_downloads_go_one_at_a_time() {
    a_gallery_only_exhentai_shows_is_read_there();
    std::env::set_var("PANDEH_IMAGE_GAP_MS", "60");
    std::env::set_var("PANDEH_TEST_SESSION", "");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    for g in [21u8, 22] {
        let mut files = srv.files.lock().unwrap();
        let mut list = "<p class=\"gpc\">Showing 1 - 3 of 3 images</p><div id=\"gdt\">".to_string();
        for n in 1..=3u8 {
            list.push_str(&format!("<a href=\"https://e-hentai.org/s/c1c2c3c4c{n}/{g}-{n}\"><div><div title=\"Page {n}: {n}.jpg\" style=\"x\"></div></div></a>"));
            files.push((
                format!("https://e-hentai.org/s/c1c2c3c4c{n}/{g}-{n}"),
                format!("<img id=\"img\" src=\"https://h.hath.network/{g}/{n}.jpg\">").into_bytes(),
                200,
            ));
            files.push((
                format!("https://h.hath.network/{g}/{n}.jpg"),
                picture(n),
                200,
            ));
        }
        list.push_str("</div>");
        files.push((
            format!("https://e-hentai.org/g/{g}/abc{g}/"),
            list.into_bytes(),
            200,
        ));
    }
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 3,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let a = download::add_images(
        &conn,
        "https://e-hentai.org/g/21/abc21/",
        "Twenty-one",
        "",
        "",
        false,
    )
    .unwrap();
    let b = download::add_images(
        &conn,
        "https://e-hentai.org/g/22/abc22/",
        "Twenty-two",
        "",
        "",
        false,
    )
    .unwrap();
    // An archive download alongside is not held up by them.
    srv.files.lock().unwrap().push((
        "https://a.hath.network/side".into(),
        archive(50_000, 9),
        200,
    ));
    let side = download::add(&conn, "https://a.hath.network/side", "", "Side archive").unwrap();
    mgr.wake();
    let state = |id: i64| {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
            .state
    };
    let mut most = 0;
    let start = Instant::now();
    while !(state(a) == "done" && state(b) == "done") {
        assert!(start.elapsed() < Duration::from_secs(60), "timed out");
        most = most.max([a, b].iter().filter(|id| state(**id) == "active").count());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(most, 1, "two image downloads ran at once");
    assert_eq!(state(side), "done");
    drop(mgr);
    originals_when_chosen_cost_by_size();
}

/// Original files (Settings → Downloads): each page's "Download original" file, under its own
/// name and format, counted at 10 hits per MB (run last, after the cases above).
fn originals_when_chosen_cost_by_size() {
    std::env::set_var("PANDEH_IMAGE_GAP_MS", "1");
    std::env::set_var("PANDEH_TEST_SESSION", "ipb_member_id=1; ipb_pass_hash=x");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    // A PNG of 300 KB: 10 per MB makes it 3 hits.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(300 * 1024, 7);
    {
        let mut files = srv.files.lock().unwrap();
        files.push(("https://e-hentai.org/g/31/abc31/".into(), b"<p class=\"gpc\">Showing 1 - 2 of 2 images</p><div id=\"gdt\"><a href=\"https://e-hentai.org/s/d1d2d3d4d1/31-1\"><div><div title=\"Page 1: scan_01.png\"></div></div></a><a href=\"https://e-hentai.org/s/d1d2d3d4d2/31-2\"><div><div title=\"Page 2: scan_02.jpg\"></div></div></a></div>".to_vec(), 200));
        // Page 1 is shown resized, with its original offered; page 2 is shown as it is.
        files.push(("https://e-hentai.org/s/d1d2d3d4d1/31-1".into(), b"<img id=\"img\" src=\"https://h.hath.network/r/1.webp\"><a href=\"https://e-hentai.org/fullimg/31/1/k1/scan_01.png\">Download original 900 x 1300 0.29 MiB source</a>".to_vec(), 200));
        files.push((
            "https://e-hentai.org/fullimg/31/1/k1/scan_01.png".into(),
            png.clone(),
            200,
        ));
        files.push((
            "https://e-hentai.org/s/d1d2d3d4d2/31-2".into(),
            b"<img id=\"img\" src=\"https://h.hath.network/r/2.jpg\">".to_vec(),
            200,
        ));
        files.push(("https://h.hath.network/r/2.jpg".into(), picture(2), 200));
        files.push(("https://e-hentai.org/home.php".into(), b"<p>You are currently at <strong>0</strong> towards your account limit of <strong>50,000</strong>.</p>".to_vec(), 200));
    }
    let settings = Settings {
        dir: dir.clone(),
        at_once: 1,
        cbz: false,
        image_originals: true,
        ..Settings::default()
    };
    let mgr = Manager::start(path.clone(), srv.clone(), settings, true, |_| {}).unwrap();
    let id = download::add_images(
        &conn,
        "https://e-hentai.org/g/31/abc31/",
        "Thirty-one",
        "",
        "",
        false,
    )
    .unwrap();
    mgr.wake();
    let row = || {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
    };
    wait_for("the download to finish", || {
        row().state == "done" || row().state == "failed"
    });
    assert_eq!(row().state, "done", "{}", row().error);
    // The resized picture of page 1 was never fetched; its original was, under its own name.
    let got = |u: &str| {
        srv.ranges
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.0 == u)
            .count()
    };
    assert_eq!(
        (
            got("https://h.hath.network/r/1.webp"),
            got("https://e-hentai.org/fullimg/31/1/k1/scan_01.png")
        ),
        (0, 1)
    );
    let mut zip = zip::ZipArchive::new(std::fs::File::open(row().dest).unwrap()).unwrap();
    let names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert_eq!(names, ["scan_01.png", "scan_02.jpg"]);
    // 3 hits for the original, 1 for the picture shown.
    assert_eq!(download::Quota::lately(&conn).unwrap().hits, 4.0);
    assert_eq!(download::original_cost(300 * 1024), 3.0);
    assert_eq!(download::original_cost(10), 1.0);
}

/// Run in the chain above (process-wide test settings). Signed in, but My Home gives no
/// numbers (IP-based limits): read once a day all the same, pictures counted, and a
/// temporary ban partway says how far it got.
fn an_ip_limited_account_is_counted_and_a_ban_says_how_far() {
    std::env::set_var("PANDEH_IMAGE_GAP_MS", "1");
    std::env::set_var("PANDEH_TEST_SESSION", "ipb_member_id=1; ipb_pass_hash=x");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    {
        let mut files = srv.files.lock().unwrap();
        let mut list =
            String::from("<p class=\"gpc\">Showing 1 - 3 of 3 images</p><div id=\"gdt\">");
        for n in 1..=3u8 {
            list.push_str(&format!("<a href=\"https://e-hentai.org/s/c1b2c3d4e{n}/9-{n}\"><div><div title=\"Page {n}: {n}.jpg\" style=\"x\"></div></div></a>"));
        }
        list.push_str("</div>");
        files.push((
            "https://e-hentai.org/g/9/abc9/".into(),
            list.into_bytes(),
            200,
        ));
        for n in 1..=2u8 {
            files.push((
                format!("https://e-hentai.org/s/c1b2c3d4e{n}/9-{n}"),
                format!("<img id=\"img\" src=\"https://h.hath.network/k/{n}.jpg\">").into_bytes(),
                200,
            ));
            files.push((format!("https://h.hath.network/k/{n}.jpg"), picture(n), 200));
        }
        // The third page: a temporary ban.
        files.push(("https://e-hentai.org/s/c1b2c3d4e3/9-3".into(), b"Your IP address has been temporarily banned for excessive pageloads which indicates that you are using automated mirroring/harvesting software. The ban expires in 59 minutes and 48 seconds".to_vec(), 200));
        files.push((
            "https://e-hentai.org/home.php".into(),
            b"<div class=\"homebox\"><h2>Image Limits</h2><p>Due to widespread usage of bulk downloaders, high-resolution images can be limited.</p><p>You are currently using <strong>IP-based limits</strong>. No restrictions are currently in effect.</p><p>You can get a Bronze Star or the More Pages hathperk to tie image limits to your account.</p><p>Alternatively, you can unlock a high-resolution quota for 24 hours by spending <strong>20,000</strong> GP.</p><input type=\"submit\" value=\"Unlock Quota\"></div>".to_vec(),
            200,
        ));
    }
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let id = download::add_images(
        &conn,
        "https://e-hentai.org/g/9/abc9/",
        "Nine",
        "",
        "",
        false,
    )
    .unwrap();
    mgr.wake();
    let row = || {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
    };
    wait_for("the download to stop at the ban", || {
        row().state == "failed"
    });
    let error = row().error;
    assert!(
        error.contains("banned")
            && error.contains(
                "after 2 pictures in this download; about 2 hits of PandEH's still counting"
            ),
        "{error}"
    );
    assert_eq!(
        download::limit_note_today(&conn).as_deref(),
        Some("IP-based limits. No restrictions are currently in effect.")
    );
    assert_eq!(download::Tally::now(&conn).pictures, 2);
    assert_eq!(
        download::LimitHit::last(&conn).unwrap().how,
        "a temporary ban"
    );
    // A second download that day doesn't read My Home again.
    let id2 = download::add_images(
        &conn,
        "https://e-hentai.org/g/9/abc9/",
        "Nine again",
        "",
        "",
        false,
    )
    .unwrap();
    assert_eq!(id2, id);
    mgr.resume(&conn, id).unwrap();
    wait_for("the retry to stop at the ban again", || {
        row().state == "failed" && row().error != error
    });
    assert_eq!(
        srv.ranges
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.0.ends_with("/home.php"))
            .count(),
        1
    );
    drop(mgr);
    image_downloads_go_one_at_a_time();
}

/// Run in the chain above (process-wide test settings).
fn a_gallery_only_exhentai_shows_is_read_there() {
    std::env::set_var("PANDEH_IMAGE_GAP_MS", "1");
    std::env::set_var(
        "PANDEH_TEST_SESSION",
        "ipb_member_id=1; ipb_pass_hash=x; igneous=y",
    );
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let srv = server(Duration::ZERO);
    srv.files.lock().unwrap().extend([
        ("https://e-hentai.org/home.php".to_string(), b"<p>You are currently at <strong>0</strong> towards your account limit of <strong>50,000</strong>.</p>".to_vec(), 200),
        ("https://exhentai.org/g/41/abc41/".to_string(), b"<p class=\"gpc\">Showing 1 - 1 of 1 images</p><div id=\"gdt\"><a href=\"https://exhentai.org/s/d1c2c3c4c1/41-1\"><div><div title=\"Page 1: 1.jpg\" style=\"x\"></div></div></a></div>".to_vec(), 200),
        ("https://exhentai.org/s/d1c2c3c4c1/41-1".to_string(), b"<img id=\"img\" src=\"https://h.hath.network/41/1.jpg\">".to_vec(), 200),
        ("https://h.hath.network/41/1.jpg".to_string(), picture(1), 200),
    ]);
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: tmp.path().join("downloads"),
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let url = "https://e-hentai.org/g/41/abc41/";
    download::add_images(&conn, url, "Forty-one", "", "", false).unwrap();
    mgr.wake();
    let row = || download::list(&conn).unwrap().remove(0);
    wait_for("the one on ExHentai to finish", || {
        ["done", "failed"].contains(&row().state.as_str())
    });
    assert_eq!((row().state.as_str(), row().error.as_str()), ("done", ""));
    // Still the gallery it was asked for as.
    assert_eq!(row().gallery_url, url);
}

#[test]
fn downloads_a_version_before_stopped_at_the_ceiling_go_on_unless_resuming_is_off() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let id = download::add_images(
        &conn,
        "https://e-hentai.org/g/77/abc7/",
        "Lantern Festival",
        "",
        "",
        false,
    )
    .unwrap();
    let row = || download::list(&conn).unwrap().remove(0);
    let start = |resume: bool| {
        Manager::start(
            path.clone(),
            server(Duration::ZERO),
            Settings::default(),
            resume,
            |_| {},
        )
        .unwrap()
    };
    let set = |state: &str, error: &str| {
        conn.execute(
            "UPDATE downloads SET state=?2, error=?3 WHERE id=?1",
            (id, state, error),
        )
        .unwrap();
    };
    let old = "stopped at 70% of the image limit, as PandEH counts it (about 35054 of 50000)";
    // It is tried again. No gallery link any more, so that it ends before a sign-in is looked for.
    conn.execute(
        "UPDATE downloads SET url='https://example.com/77' WHERE id=?1",
        [id],
    )
    .unwrap();
    set("failed", old);
    let mgr = start(true);
    wait_for("the old one to be tried again", || {
        row().error.contains("not a gallery link")
    });
    drop(mgr);
    // Not resuming at the start: resting ones wait for the user as well.
    set("paused", "paused at 70% of the image limit");
    assert!(row().resting());
    drop(start(false));
    assert!(row().state == "paused" && !row().resting());
}

#[test]
fn the_image_limits_count_falls_for_pictures_fetched_since_my_home_was_read_too() {
    let start = 1_800_000_000_000;
    let hour = 60 * 60_000;
    let mut q = download::Quota {
        home: 0.0,
        max: 50_000.0,
        home_at: start,
        level: 0.0,
        level_at: start,
        hits: 0.0,
    };
    q.add(600.0, start + hour);
    // 180 an hour, also with nothing used when My Home was read; never below nothing.
    assert_eq!(q.now(start + 2 * hour), 420.0);
    q.add(30.0, start + 2 * hour);
    assert_eq!((q.now(start + 2 * hour), q.hits), (450.0, 630.0));
    assert_eq!(q.now(start + 24 * hour), 0.0);
    // My Home is read again every half hour, and before stopping unless it just was.
    let q = download::Quota {
        level_at: start,
        ..q
    };
    let min = 60_000;
    assert!(!q.due(start + 29 * min, 70) && q.due(start + 30 * min, 70));
    let full = download::Quota {
        level: 40_000.0,
        ..q
    };
    assert!(!full.due(start + 4 * min, 70) && full.due(start + 5 * min, 70));
    // The count kept by 1.2.0 and before never fell: My Home is read instead.
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let now = pandeh_core::now_ms();
    db::set_setting(&conn, "image_quota", &format!("20000,0,50000,{now},35054")).unwrap();
    assert_eq!(download::Quota::lately(&conn), None);
}

#[test]
fn what_counts_against_the_image_limit_drains_a_few_a_minute_with_no_daily_reset() {
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    // 300 hits counted 40 minutes ago: 120 have regenerated since (3 a minute).
    let then = pandeh_core::now_ms() - 40 * 60_000;
    db::set_setting(&conn, "image_tally", &format!("300,{then},300")).unwrap();
    let t = download::Tally::now(&conn);
    assert!((t.level - 180.0).abs() < 1.0, "{}", t.level);
    assert_eq!(t.pictures, 300);
    // Two hours later everything has regenerated, whatever the date.
    let long_ago = pandeh_core::now_ms() - 120 * 60_000;
    db::set_setting(&conn, "image_tally", &format!("300,{long_ago},300")).unwrap();
    let t = download::Tally::now(&conn);
    assert_eq!((t.level, t.pictures), (0.0, 0));
}

#[test]
fn a_koakuma_gallery_downloads_from_the_list_its_download_page_gives() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::ZERO);
    let mut listed = Vec::new();
    {
        let mut files = srv.files.lock().unwrap();
        for n in 1..=3u8 {
            let u = format!("https://s2.ibarakasen.org/data/{n}.webp");
            files.push((u.clone(), picture(n), 200));
            listed.push(
                serde_json::json!({"n": n, "url": u, "size": picture(n).len(), "ext": "webp"}),
            );
        }
    }
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    // Without the list there is nothing to fetch from.
    assert!(
        download::add_images(&conn, "https://koakuma.moe/g/90041", "x", "{}", "", false).is_err()
    );
    let data = serde_json::json!({"url": "https://koakuma.moe/g/90041", "title": "[Hoshizora] Sunlit Harbor Days 3", "listed": listed}).to_string();
    let id = download::add_images(
        &conn,
        "https://koakuma.moe/g/90041",
        "[Hoshizora] Sunlit Harbor Days 3",
        &data,
        "",
        false,
    )
    .unwrap();
    mgr.wake();
    let row = || {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap()
    };
    wait_for("the download to finish", || {
        row().state == "done" || row().state == "failed"
    });
    let r = row();
    assert_eq!(r.state, "done", "{}", r.error);
    let dest = std::path::PathBuf::from(r.dest);
    assert!(
        dest.ends_with("[Hoshizora] Sunlit Harbor Days 3.zip"),
        "{}",
        dest.display()
    );
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    let names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        ["001.webp", "002.webp", "003.webp"],
        "as the site names them"
    );
    // Dated when downloaded, not the zip format's 1980.
    let year = zip
        .by_index(0)
        .unwrap()
        .last_modified()
        .map(|d| d.year())
        .unwrap_or(0);
    assert!(year >= 2025, "dated {year}");
    // A picture that is not the size listed is not kept.
    let mut bad = listed.clone();
    bad[1]["size"] = serde_json::json!(5);
    let data =
        serde_json::json!({"url": "https://koakuma.moe/g/99", "title": "Bad", "listed": bad})
            .to_string();
    let id2 =
        download::add_images(&conn, "https://koakuma.moe/g/99", "Bad", &data, "", false).unwrap();
    mgr.wake();
    let row2 = || {
        download::list(&conn)
            .unwrap()
            .into_iter()
            .find(|r| r.id == id2)
            .unwrap()
    };
    wait_for("the bad one to stop", || {
        row2().state == "failed" || row2().state == "done"
    });
    assert!(row2().error.contains("instead of 5"), "{}", row2().error);
}

#[test]
fn a_newer_koakuma_version_takes_the_pages_the_copy_here_has() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    // The copy here: three pages under names of its own, one of them edited since.
    let lib = tmp.path().join("lib");
    let old = lib.join("[Hoshizora] Paper Lanterns");
    std::fs::create_dir_all(&old).unwrap();
    for (name, n) in [("a.webp", 1u8), ("b.webp", 2), ("edited.webp", 90)] {
        std::fs::write(old.join(name), picture(n)).unwrap();
    }
    let root = db::add_root(&conn, "lib", &lib.to_string_lossy(), db::RootRole::Library).unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, kind, folder_name, display_title, fingerprint, page_count, mtime, added_at, size_bytes)
         VALUES (?1, '[Hoshizora] Paper Lanterns', 0, 'Paper Lanterns', 'Paper Lanterns', 'fp', 3, 0, 0, 6000)",
        [root],
    )
    .unwrap();
    let here = conn.last_insert_rowid();
    for (i, name) in ["a.webp", "b.webp", "edited.webp"].iter().enumerate() {
        conn.execute(
            "INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, ?2, ?3, 2004, 0)",
            pandeh_core::rusqlite::params![here, i as i64, name],
        )
        .unwrap();
    }
    db::add_source(&conn, here, "https://koakuma.moe/g/90100", "schale").unwrap();

    // The newer version: a new page first, then the old ones (the first used twice), as
    // Koakuma names them: by the file's SHA-256.
    let srv = server(Duration::ZERO);
    let mut listed = Vec::new();
    let link = |n: u8| {
        let sha = pandeh_core::filehash::sha256(&picture(n));
        format!("https://s2.ibarakasen.org/data/{n}/{sha}-1a2b3c.webp")
    };
    for (i, n) in [50u8, 1, 2, 3, 1].into_iter().enumerate() {
        // Only the new ones are there to be fetched: asking for another fails.
        if n == 50 || n == 3 {
            let mut files = srv.files.lock().unwrap();
            files.push((link(n), picture(n), 200));
        }
        listed.push(serde_json::json!({"n": i + 1, "url": link(n), "size": picture(n).len(), "ext": "webp"}));
    }
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let run = |url: &str, parent: &str, name: &str| {
        let data =
            serde_json::json!({"url": url, "title": name, "parent": parent, "listed": listed});
        let id = download::add_images(&conn, url, name, &data.to_string(), "", false).unwrap();
        mgr.wake();
        let row = || {
            download::list(&conn)
                .unwrap()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap()
        };
        wait_for("the download to end", || {
            row().state == "done" || row().state == "failed" || !row().error.is_empty()
        });
        row()
    };
    let r = run(
        "https://koakuma.moe/g/90101",
        "https://koakuma.moe/g/90100",
        "[Hoshizora] Paper Lanterns + Extra",
    );
    assert_eq!(r.state, "done", "{}", r.error);
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&r.dest).unwrap()).unwrap();
    let mut got = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut b = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut b).unwrap();
        got.push((f.name().unwrap().to_string(), b));
    }
    let want: Vec<(String, Vec<u8>)> = [50u8, 1, 2, 3, 1]
        .into_iter()
        .enumerate()
        .map(|(i, n)| (format!("{:03}.webp", i + 1), picture(n)))
        .collect();
    assert!(got == want, "the pages in the site's order");
    assert_eq!(std::fs::read_dir(&old).unwrap().count(), 3, "only read");

    // Not said to be a version of it: every page is fetched, which here fails.
    let r = run("https://koakuma.moe/g/90200", "", "Another gallery");
    assert_ne!(r.state, "done");
    // Asked for from the copy here (Download the newest version): its pages are taken.
    pandeh_lookup::companion::want_newer(
        &conn,
        here,
        "https://koakuma.moe/g/90300",
        pandeh_core::now_ms(),
    )
    .unwrap();
    let r = run("https://koakuma.moe/g/90300", "", "Paper Lanterns, final");
    assert_eq!(r.state, "done", "{}", r.error);
}

#[test]
fn finished_downloads_are_cleared_by_age_and_only_when_linked() {
    let dir = tempfile::tempdir().unwrap();
    let conn = db::open(&dir.path().join("library.db")).unwrap();
    let day = 86_400_000i64;
    let now = pandeh_core::now_ms();
    // (name, state, gallery page, linked, finished days ago)
    let rows = [
        (
            "old linked",
            "done",
            "https://e-hentai.org/g/1/a/",
            1,
            Some(40),
        ),
        ("old no page", "done", "", 0, Some(40)),
        (
            "old unlinked",
            "done",
            "https://e-hentai.org/g/2/b/",
            0,
            Some(40),
        ),
        (
            "new linked",
            "done",
            "https://e-hentai.org/g/3/c/",
            1,
            Some(5),
        ),
        ("old failed", "failed", "", 0, None),
    ];
    for (name, state, page, linked, ago) in rows {
        conn.execute(
            "INSERT INTO downloads(url, gallery_url, name, state, linked, added_at, finished_at) VALUES ('https://x/a.zip', ?1, ?2, ?3, ?4, ?5, ?6)",
            pandeh_core::rusqlite::params![page, name, state, linked, now - 50 * day, ago.map(|d: i64| now - d * day)],
        )
        .unwrap();
    }
    let left = |conn: &pandeh_core::rusqlite::Connection| {
        download::list(conn)
            .unwrap()
            .into_iter()
            .map(|r| r.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        download::clear_finished(&conn, Some(now - 30 * day)).unwrap(),
        2
    );
    assert_eq!(left(&conn), ["old unlinked", "new linked", "old failed"]);
    // Clear finished (the button): every linked one, whatever its age.
    assert_eq!(download::clear_finished(&conn, None).unwrap(), 1);
    assert_eq!(left(&conn), ["old unlinked", "old failed"]);
}

#[test]
fn several_are_removed_together_and_only_unfinished_files_go() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let conn = db::open(&path).unwrap();
    let dir = tmp.path().join("downloads");
    let srv = server(Duration::from_millis(2));
    let (small, big) = (archive(60_000, 7), archive(3_000_000, 8));
    srv.files.lock().unwrap().extend([
        ("https://f.hath.network/small".into(), small, 200),
        ("https://f.hath.network/big".into(), big, 200),
    ]);
    let mgr = Manager::start(
        path.clone(),
        srv.clone(),
        Settings {
            dir: dir.clone(),
            at_once: 1,
            cbz: false,
            ..Settings::default()
        },
        true,
        |_| {},
    )
    .unwrap();
    let state = |id: i64| {
        let rows = download::list(&conn).unwrap();
        rows.iter().find(|r| r.id == id).map(|r| r.state.clone())
    };
    let small = download::add(&conn, "https://f.hath.network/small", "", "Small one").unwrap();
    mgr.wake();
    wait_for("the small one", || state(small).as_deref() == Some("done"));
    let kept = download::list(&conn).unwrap()[0].dest.clone();

    let big = download::add(&conn, "https://f.hath.network/big", "", "Big one").unwrap();
    let next = download::add(&conn, "https://f.hath.network/next", "", "Next one").unwrap();
    let stays = download::add(&conn, "https://f.hath.network/none", "", "Stays").unwrap();
    mgr.pause(&conn, stays).unwrap();
    mgr.wake();
    wait_for("some progress", || {
        mgr.live().get(&big).is_some_and(|l| l.done > 100_000)
    });
    let part = dir.join(format!("Big one.{big}.part"));
    assert!(part.exists());

    // One running, one waiting, one finished, one gone already.
    let n = mgr.remover(vec![big, next, small, 9999])(&conn).unwrap();
    assert_eq!(n, 3);
    assert!(!part.exists());
    assert!(std::path::Path::new(&kept).exists());
    let left = download::list(&conn).unwrap();
    assert_eq!(left.iter().map(|r| r.id).collect::<Vec<_>>(), [stays]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(!part.exists() && !dir.join(format!("Next one.{next}.part")).exists());
}
