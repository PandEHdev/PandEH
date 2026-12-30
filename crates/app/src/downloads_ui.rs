//! The Downloads view (in place of the library): archives handed over by the browser companion (or
//! pasted by hand), downloaded here, resumed, and linked to their gallery
//! once a scan picks them up.

use crate::{App, Event};
use eframe::egui::{self, Color32};
use pandeh_core::db::RootRole;
use pandeh_lookup::download::{self, Manager, Row, Settings};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WARN: Color32 = Color32::from_rgb(240, 120, 100);

/// The most days "Clear finished downloads after" takes.
const CLEAR_DAYS_MAX: u32 = 3650;

pub struct DownloadsUi {
    pub open: bool,
    /// Its settings are shown, on the left.
    pub show_settings: bool,
    manager: Option<Manager>,
    pub dir: String,
    /// Automatic: downloads go to the library's folder (the first inbox, else the first library
    /// folder), following it when folders are added: no other folder set (`download_dir` empty).
    pub follow: bool,
    pub at_once: usize,
    pub cbz: bool,
    /// Downloads unfinished when the program closed carry on at launch (a setting, on by default).
    pub resume: bool,
    pub template: String,
    /// Downloads image by image: seconds between pages, and the share of the image limit to stop at (%).
    pub image_gap_secs: u64,
    pub image_ceiling_pct: u8,
    /// Downloads image by image take the original files (about 10 hits of the image limit per MB).
    pub image_originals: bool,
    /// Finished downloads leave the list this many days after they finished (a setting).
    pub clear_after: bool,
    pub clear_days: u32,
    /// Torrents sent from the browser go to the client through this watched folder ('' not)
    /// and/or the RSS feed on the companion's port.
    pub torrent_watch: String,
    pub torrent_feed: bool,
    /// When finished downloads were last cleared by age.
    cleared_at: Option<Instant>,
    add_url: String,
    /// The download whose details are shown.
    selected: Option<i64>,
    /// The rows picked (Ctrl or Shift for more than one), which the buttons act on.
    picked: std::collections::HashSet<i64>,
    anchor: Option<i64>,
    /// Unfinished downloads to delete, once the answer is yes.
    deleting: Option<Vec<i64>>,
    rows: Option<(Vec<Row>, Instant)>,
    /// A finished download arrived while a scan was running: scan again after it.
    pub rescan: bool,
    /// Files saved by finished downloads, not taken into the library yet.
    pub arrived: Vec<PathBuf>,
    /// A download being renamed, and the new name.
    renaming: Option<(i64, String)>,
    /// `--demo-downloads` (screenshots): made-up progress in place of the manager's, which
    /// is never started then, so nothing is downloaded.
    demo: Option<std::collections::HashMap<i64, download::Live>>,
}

impl Default for DownloadsUi {
    fn default() -> Self {
        DownloadsUi {
            open: false,
            manager: None,
            dir: String::new(),
            follow: true,
            at_once: 3,
            cbz: false,
            resume: true,
            template: "{original}".into(),
            image_gap_secs: download::IMAGE_GAP_MIN,
            image_ceiling_pct: download::IMAGE_CEILING_MAX,
            image_originals: false,
            clear_after: false,
            clear_days: 30,
            torrent_watch: String::new(),
            torrent_feed: false,
            show_settings: false,
            cleared_at: None,
            add_url: String::new(),
            selected: None,
            picked: Default::default(),
            anchor: None,
            deleting: None,
            rows: None,
            rescan: false,
            arrived: Vec::new(),
            renaming: None,
            demo: None,
        }
    }
}

impl App {
    pub fn load_downloads(&mut self) {
        let get = |k: &str| pandeh_core::db::get_setting(&self.conn, k);
        // By default into the first inbox folder (else the first library folder), so a scan finds them.
        let chosen = get("download_dir").filter(|d| !d.trim().is_empty());
        self.downloads.follow = chosen.is_none();
        self.downloads.dir =
            chosen.unwrap_or_else(|| self.library_download_dir().unwrap_or_default());
        self.downloads.at_once = get("download_at_once")
            .and_then(|s| s.parse().ok())
            .unwrap_or(3)
            .clamp(1, download::MAX_AT_ONCE);
        self.downloads.cbz = get("download_cbz").is_some_and(|s| s == "1");
        self.downloads.resume = get("resume_downloads").is_none_or(|s| s == "1");
        self.downloads.template = get("download_template")
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "{original}".into());
        self.downloads.image_gap_secs = get("download_image_gap")
            .and_then(|s| s.parse().ok())
            .unwrap_or(download::IMAGE_GAP_MIN)
            .max(download::IMAGE_GAP_MIN);
        self.downloads.image_ceiling_pct = get("download_image_ceiling")
            .and_then(|s| s.parse().ok())
            .unwrap_or(download::IMAGE_CEILING_MAX)
            .clamp(10, download::IMAGE_CEILING_MAX);
        self.downloads.image_originals = get("download_image_originals").is_some_and(|s| s == "1");
        self.downloads.clear_after = get("download_clear_after").is_some_and(|s| s == "1");
        self.downloads.clear_days = get("download_clear_days")
            .and_then(|s| s.parse().ok())
            .unwrap_or(30)
            .clamp(1, CLEAR_DAYS_MAX);
        self.downloads.torrent_watch =
            get(pandeh_lookup::torrents::WATCH_SETTING).unwrap_or_default();
        self.downloads.show_settings =
            pandeh_core::db::get_setting(&self.conn, "downloads_sidebar").as_deref() == Some("1");
        self.downloads.torrent_feed =
            get(pandeh_lookup::torrents::FEED_SETTING).is_some_and(|s| s == "1");
        if self.args.demo_downloads {
            self.demo_downloads();
            return;
        }
        // Screenshots and benchmarks never carry on with the user's downloads.
        let scripted = self.args.screenshot.is_some()
            || self.args.bench_grid.is_some()
            || self.args.bench_reader.is_some()
            || self.args.window.is_some();
        let (tx, ctx) = (self.events_tx.clone(), self.egui_ctx.clone());
        match Manager::start(
            self.db_path.clone(),
            Arc::new(download::HttpFetch::default()),
            self.download_settings(),
            self.downloads.resume && !scripted,
            move |ended| {
                let _ = tx.send(Event::DownloadEnded(ended));
                if let Some(ctx) = &ctx {
                    ctx.request_repaint();
                }
            },
        ) {
            Ok(m) => self.downloads.manager = Some(m),
            Err(e) => {
                pandeh_core::log::error("download", format!("Downloads could not start: {e:#}"))
            }
        }
    }

    /// Made-up downloads for a screenshot of the Downloads view: three running at 1-3 Mbit/s
    /// (one of them a 1 GB file), some waiting, finished and paused, 20-100 MB each. Added to
    /// this data folder's list once; the manager is not started, so nothing is fetched.
    fn demo_downloads(&mut self) {
        const MB: u64 = 1 << 20;
        // (name, state, done, total, bit/s)
        let rows: [(&str, &str, u64, u64, f64); 9] = [
            ("[Lantern Works (Mika Sora)] Lanterns Over the Harbor [English]", "done", 46 * MB, 46 * MB, 0.0),
            ("[Paper Crane (Haru Kiri)] The Quiet Mountain Road [English]", "done", 83 * MB, 83 * MB, 0.0),
            ("[Starlight Atelier (Hoshi Umi)] Counting Stars at the Lake - Complete Artbook [English]", "active", 128 * MB, 1_024 * MB, 2_800_000.0),
            ("[Kumo Press (Tsuki Nami)] Midnight Train to Autumn [Japanese]", "active", 41 * MB, 67 * MB, 1_900_000.0),
            ("[Blue Hour (Yoru Asa)] Harbor Lights, Volume 2 [English]", "active", 9 * MB, 38 * MB, 1_150_000.0),
            ("[Kitsune Studio (Momo Yama)] The Fox Who Kept the Bridge [English]", "queued", 0, 54 * MB, 0.0),
            ("[Morning Glass (Kaze Ume)] Velvet Thunder [English]", "queued", 0, 92 * MB, 0.0),
            ("[Lantern Works (Sakura Ishi)] Festival of Small Lights [English]", "queued", 0, 23 * MB, 0.0),
            ("[Kumo Press (Ringo Take)] Ember Valley [English]", "paused", 12 * MB, 71 * MB, 0.0),
        ];
        let empty: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM downloads", [], |r| r.get(0))
            .unwrap_or(1);
        let now = pandeh_core::now_ms();
        if empty == 0 {
            for (i, (name, state, done, total, _)) in rows.iter().enumerate() {
                let added = now - (rows.len() - i) as i64 * 240_000;
                let _ = self.conn.execute(
                    "INSERT INTO downloads(url, name, state, bytes_done, bytes_total, added_at, finished_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    pandeh_core::rusqlite::params![
                        format!("https://archive.example.invalid/{}/{}.zip", 4100 + i, i),
                        name,
                        state,
                        *done as i64,
                        *total as i64,
                        added,
                        (*state == "done").then_some(added + 180_000)
                    ],
                );
            }
        }
        let ids: Vec<(i64, String)> = {
            let mut st = match self.conn.prepare("SELECT id, name FROM downloads") {
                Ok(st) => st,
                Err(_) => return,
            };
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map(|m| m.flatten().collect())
                .unwrap_or_default()
        };
        self.downloads.demo = Some(
            rows.iter()
                .filter(|r| r.1 == "active")
                .filter_map(|(name, _, done, total, bits)| {
                    let id = ids.iter().find(|(_, n)| n == name)?.0;
                    Some((
                        id,
                        download::Live {
                            done: *done,
                            total: *total,
                            rate: bits / 8.0,
                        },
                    ))
                })
                .collect(),
        );
    }

    /// The library's folder for downloads: the first inbox folder, else the first library
    /// folder (None: no library folder yet).
    pub fn library_download_dir(&self) -> Option<String> {
        let mut roots: Vec<&pandeh_core::db::Root> = self.roots.values().collect();
        roots.sort_by_key(|r| (r.role != RootRole::Inbox, r.id));
        roots.first().map(|r| r.path.clone())
    }

    /// Library folders changed: downloads that follow the library go to its folder now.
    pub fn follow_library_for_downloads(&mut self) {
        if !self.downloads.follow {
            return;
        }
        let dir = self.library_download_dir().unwrap_or_default();
        if dir != self.downloads.dir {
            self.downloads.dir = dir;
            if let Some(m) = &self.downloads.manager {
                m.set_settings(self.download_settings());
            }
        }
    }

    /// Downloads are run here (never in screenshots' demos).
    pub(crate) fn downloads_running(&self) -> bool {
        self.downloads.manager.is_some() && self.args.screenshot.is_none()
    }

    /// One was added to the list: shown and started now.
    pub(crate) fn downloads_added(&mut self) {
        self.downloads.rows = None;
        if let Some(m) = &self.downloads.manager {
            m.wake();
        }
    }

    /// Where downloads can go: the alternate folder set, or the library's. None: neither yet.
    pub fn download_target(&self) -> Option<&str> {
        Some(self.downloads.dir.as_str()).filter(|d| !d.trim().is_empty())
    }

    fn download_settings(&self) -> Settings {
        Settings {
            dir: PathBuf::from(&self.downloads.dir),
            at_once: self.downloads.at_once,
            cbz: self.downloads.cbz,
            image_gap_secs: self.downloads.image_gap_secs,
            image_ceiling_pct: self.downloads.image_ceiling_pct,
            image_originals: self.downloads.image_originals,
        }
    }

    pub(crate) fn save_download_settings(&mut self) {
        // Empty: following the library's folder.
        self.save_setting(
            "download_dir",
            if self.downloads.follow {
                String::new()
            } else {
                self.downloads.dir.clone()
            },
        );
        self.save_setting("download_at_once", self.downloads.at_once.to_string());
        self.save_setting("download_cbz", (self.downloads.cbz as u8).to_string());
        self.save_setting("download_template", self.downloads.template.clone());
        self.save_setting(
            "download_image_gap",
            self.downloads.image_gap_secs.to_string(),
        );
        self.save_setting(
            "download_image_ceiling",
            self.downloads.image_ceiling_pct.to_string(),
        );
        self.save_setting(
            "download_image_originals",
            (self.downloads.image_originals as u8).to_string(),
        );
        self.save_setting(
            "download_clear_after",
            (self.downloads.clear_after as u8).to_string(),
        );
        self.save_setting("download_clear_days", self.downloads.clear_days.to_string());
        self.save_setting(
            pandeh_lookup::torrents::WATCH_SETTING,
            self.downloads.torrent_watch.trim().to_string(),
        );
        self.save_setting(
            pandeh_lookup::torrents::FEED_SETTING,
            (self.downloads.torrent_feed as u8).to_string(),
        );
        // Cleared by the new setting at the next look at the list.
        self.downloads.cleared_at = None;
        if let Some(m) = &self.downloads.manager {
            m.set_settings(self.download_settings());
        }
    }

    /// A download finished (or failed): what it saved is taken into the library.
    pub fn download_ended(&mut self, ctx: &egui::Context, ended: download::Ended) {
        let msg = ended.text.clone();
        if download::is_refusal(&msg) {
            // Said at once, but not for each of those it stops.
            if self.notify.ends.stop_is_news(Instant::now()) {
                let ping = crate::notify::Ping {
                    about: crate::notify::About::NeedsYou,
                    text: msg.clone(),
                    title: "Downloads stopped",
                    body: "The site banned this connection; see Downloads for when it ends.".into(),
                    critical: true,
                };
                self.ping(ctx, ping);
            }
        } else if self.notify.wants(&ended) {
            self.notify.ends.add(&ended, Instant::now());
        }
        // One PandEH chose itself is only news when it fails.
        if ended.ok && ended.by_itself {
            pandeh_core::log::info("download", msg);
        } else {
            self.status = Some(msg);
        }
        self.downloads.rows = None;
        self.downloads.arrived.extend(ended.saved);
        self.take_in_arrived(ctx);
    }

    /// Take in what downloads saved: those files alone, not the whole library. With a scan
    /// running, once that is done.
    pub fn take_in_arrived(&mut self, ctx: &egui::Context) {
        if self.scan.is_none() && !self.downloads.arrived.is_empty() {
            let files = std::mem::take(&mut self.downloads.arrived);
            self.start_scan_of(ctx, files);
        }
    }

    /// After a scan: finished downloads become linked to their gallery page, from
    /// what the browser sent (else with one metadata request, if the lookup is on).
    pub fn link_finished_downloads(&mut self) {
        self.link_downloads();
        if download::settle_notes(&self.conn).is_ok_and(|n| n > 0) {
            self.downloads.rows = None;
        }
    }

    fn link_downloads(&mut self) {
        self.mark_image_downloads();
        let Ok(list) = download::unlinked(&self.conn) else {
            return;
        };
        let mut replaced: Vec<String> = Vec::new();
        // Whether any of the downloads was the user's own doing.
        let mut asked = false;
        for (id, dest, gallery_url) in list {
            let Some(gid) = self.gallery_at(Path::new(&dest)) else {
                continue;
            };
            // Linked already, from the page the browser sent (the scan's own matching runs first
            // and uses that page up): nothing more to do. Linking it "by hand" again would queue
            // a metadata read it does not need, left showing as lookup waiting.
            if already_linked(&self.conn, gid, &gallery_url) {
                let _ = download::mark_linked(&self.conn, id);
                let by_images: bool = self
                    .conn
                    .query_row(
                        "SELECT mode=?2 FROM downloads WHERE id=?1",
                        pandeh_core::rusqlite::params![id, download::BY_IMAGES],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                // Image by image or as an archive: the marker says which (an archive saved where an
                // image download was clears it).
                let _ = pandeh_core::internal::set(
                    &self.conn,
                    gid,
                    pandeh_core::internal::IMAGE_DOWNLOAD,
                    by_images,
                );
                self.tags_changed(gid);
                continue;
            }
            let sent = pandeh_lookup::companion::remembered(&self.conn, &gallery_url)
                .ok()
                .flatten();
            let parent = sent.as_ref().map(|s| s.parent.clone()).unwrap_or_default();
            let result = match &sent {
                Some(sent) => pandeh_lookup::companion::link(&self.conn, gid, sent),
                None => pandeh_lookup::link_by_hand(
                    &self.conn,
                    gid,
                    &gallery_url,
                    self.lookup.enabled,
                    pandeh_core::now_ms(),
                )
                .map(|_| ()),
            };
            match result {
                Ok(()) => {
                    let _ = download::mark_linked(&self.conn, id);
                    // Downloaded image by image: marked so (its size is compared with the site's, an archive's is not).
                    let by_images: bool = self
                        .conn
                        .query_row(
                            "SELECT mode=?2 FROM downloads WHERE id=?1",
                            pandeh_core::rusqlite::params![id, download::BY_IMAGES],
                            |r| r.get(0),
                        )
                        .unwrap_or(false);
                    // Image by image or as an archive: the marker says which (an archive saved where an
                    // image download was clears it).
                    let _ = pandeh_core::internal::set(
                        &self.conn,
                        gid,
                        pandeh_core::internal::IMAGE_DOWNLOAD,
                        by_images,
                    );
                    self.cards.remove(&gid);
                    self.tags_changed(gid);
                    // A newer version: the copy it replaces is marked for deletion (reviewed in Tools).
                    let marked = pandeh_lookup::companion::mark_replaced(
                        &self.conn,
                        gid,
                        &parent,
                        pandeh_core::now_ms(),
                    )
                    .unwrap_or_default();
                    asked |= !marked.is_empty()
                        && !pandeh_lookup::newer::by_itself(&self.conn, &gallery_url);
                    replaced.extend(marked);
                }
                Err(e) => {
                    pandeh_core::log::warn("download", format!("Could not link {dest}: {e:#}"))
                }
            }
        }
        if !replaced.is_empty() {
            self.refresh_queued();
            let text = match replaced.as_slice() {
                [one] => format!("A newer or fuller copy was downloaded: your rating, tags, collections and reading place moved to it, and {one} is marked for deletion (Tools → Delete queue)"),
                many => format!("Newer or fuller copies were downloaded: what you gave {} copies they replace moved to them, and those are marked for deletion (Tools → Delete queue)", many.len()),
            };
            if asked {
                self.status = Some(text);
            } else {
                pandeh_core::log::info("download", text);
            }
        }
    }

    /// `internal:image download` follows the last download saved to each file: set when it came
    /// image by image (its size is compared with the site's, an archive's is not), taken off
    /// when an archive since took its place (saved under the same name, or given the marker
    /// by carrying over from the copy it replaced, which no longer happens). Also marks those
    /// from before the marker existed.
    fn mark_image_downloads(&mut self) {
        let latest: Vec<(String, bool)> = self
            .conn
            .prepare(
                "SELECT dest, mode=?1 FROM downloads d WHERE state='done' AND dest<>''
                   AND NOT EXISTS(SELECT 1 FROM downloads d2 WHERE d2.dest=d.dest AND d2.state='done'
                                  AND (COALESCE(d2.finished_at, 0), d2.id) > (COALESCE(d.finished_at, 0), d.id))",
            )
            .and_then(|mut st| st.query_map([download::BY_IMAGES], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .unwrap_or_default();
        for (dest, by_images) in latest {
            let Some(gid) = self.gallery_at(Path::new(&dest)) else {
                continue;
            };
            if pandeh_core::internal::has(&self.conn, gid, pandeh_core::internal::IMAGE_DOWNLOAD)
                .unwrap_or(by_images)
                != by_images
            {
                let _ = pandeh_core::internal::set(
                    &self.conn,
                    gid,
                    pandeh_core::internal::IMAGE_DOWNLOAD,
                    by_images,
                );
                if !by_images {
                    pandeh_core::log::info("downloads", format!("{dest}: an archive download now, no longer marked as downloaded image by image"));
                }
                self.tags_changed(gid);
            }
        }
    }

    /// The gallery a file on disk is, if it is in a library folder.
    fn gallery_at(&self, file: &Path) -> Option<i64> {
        let file = file.to_string_lossy().replace('\\', "/");
        self.roots.values().find_map(|r| {
            let root = r.path.replace('\\', "/");
            let rel = file
                .strip_prefix(root.trim_end_matches('/'))?
                .trim_start_matches('/');
            self.conn
                .query_row(
                    "SELECT id FROM galleries WHERE root_id=?1 AND path=?2",
                    pandeh_core::rusqlite::params![r.id, rel],
                    |row| row.get(0),
                )
                .ok()
        })
    }

    /// Waiting and running downloads, for the top bar.
    pub fn downloads_busy(&mut self) -> usize {
        self.download_rows()
            .iter()
            .filter(|r| r.state == "queued" || r.state == "active")
            .count()
    }

    /// Settings → Clear finished downloads after N days: at most once an hour (and at
    /// once after the setting changes), never in screenshots or demos.
    fn clear_old_downloads(&mut self) {
        let d = &self.downloads;
        if !d.clear_after
            || d.demo.is_some()
            || self.args.screenshot.is_some()
            || d.cleared_at
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3600))
        {
            return;
        }
        self.downloads.cleared_at = Some(Instant::now());
        let before = pandeh_core::now_ms() - i64::from(self.downloads.clear_days) * 86_400_000;
        match download::clear_finished(&self.conn, Some(before)) {
            Ok(0) => {}
            Ok(n) => {
                pandeh_core::log::info(
                    "download",
                    format!(
                        "Cleared {n} finished downloads older than {} days from the list",
                        self.downloads.clear_days
                    ),
                );
                self.downloads.rows = None;
            }
            Err(e) => pandeh_core::log::error("download", format!("Clearing old downloads: {e:#}")),
        }
    }

    /// Pause, resume or remove these downloads.
    fn act_on_downloads(&mut self, ctx: &egui::Context, ids: Vec<i64>, what: Act) {
        let Some(m) = &self.downloads.manager else {
            return;
        };
        self.downloads.rows = None;
        if what == Act::Remove {
            let remove = m.remover(ids);
            return self.job(
                ctx,
                "Removing downloads",
                crate::jobs::MANY,
                move |conn| remove(conn),
                |app, _, result| {
                    if let Err(e) = result {
                        app.status = Some(format!("Could not remove them all: {e:#}"));
                    }
                    app.downloads.rows = None;
                },
            );
        }
        // One write for all of them, then the queue looks again.
        let all = || -> anyhow::Result<()> {
            let tx = self.conn.unchecked_transaction()?;
            for id in &ids {
                match what {
                    Act::Pause => m.pause(&tx, *id)?,
                    _ => m.resume(&tx, *id)?,
                }
            }
            tx.commit()?;
            m.wake();
            Ok(())
        };
        if let Err(e) = all() {
            self.status = Some(format!("Could not change the downloads: {e:#}"));
        }
    }

    fn download_rows(&mut self) -> Vec<Row> {
        self.clear_old_downloads();
        if self
            .downloads
            .rows
            .as_ref()
            .is_none_or(|r| r.1.elapsed() > Duration::from_millis(700))
        {
            self.downloads.rows = Some((
                download::list(&self.conn).unwrap_or_default(),
                Instant::now(),
            ));
        }
        self.downloads
            .rows
            .as_ref()
            .map(|r| r.0.clone())
            .unwrap_or_default()
    }
}

fn size(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.2} GB", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} MB", b as f64 / (1u64 << 20) as f64)
    }
}

fn duration(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, s / 60 % 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

const DONE: Color32 = Color32::from_rgb(120, 200, 120);
const NOTE: Color32 = Color32::from_rgb(230, 190, 90);

/// What a row shows in its state column, and its colour.
fn state_text(r: &Row, live: Option<download::Live>) -> (String, Option<Color32>) {
    match r.state.as_str() {
        "active" if live.is_some() => {
            ("Downloading".into(), Some(Color32::from_rgb(110, 170, 240)))
        }
        "active" => ("Starting…".into(), None),
        "queued" => ("Waiting".into(), None),
        "paused" if r.done == 0 && r.note.starts_with("Already") => {
            ("Held: already in your library".into(), Some(NOTE))
        }
        "paused" if r.resting() => ("Paused: image limit".into(), Some(NOTE)),
        "paused" => ("Paused".into(), None),
        "done" if r.linked => ("Linked".into(), Some(DONE)),
        "done" if !r.gallery_url.is_empty() => ("Done, links when scanned".into(), Some(DONE)),
        "done" => ("Done".into(), Some(DONE)),
        _ => ("Failed".into(), Some(WARN)),
    }
}

/// Actions on downloads, from the buttons or the right-click menu.
#[derive(Clone, Copy, PartialEq)]
enum Act {
    Pause,
    Resume,
    /// Off the list; an unfinished one's files go too.
    Remove,
}

/// Held because the library has the gallery: it waits for a decision.
fn held(r: &Row) -> bool {
    r.state == "paused" && r.done == 0 && r.note.starts_with("Already")
}

/// The buttons for these downloads: each acts on those it fits, and says how many when
/// several are picked.
fn act_buttons(ui: &mut egui::Ui, rows: &[&Row], act: &mut Option<(Vec<i64>, Act)>) {
    let mut button = |label: &str, hint: &str, what: Act, fits: &dyn Fn(&Row) -> bool| {
        let ids: Vec<i64> = rows.iter().filter(|r| fits(r)).map(|r| r.id).collect();
        if ids.is_empty() {
            return;
        }
        let resp = ui.button(if rows.len() > 1 {
            format!("{label} ({})", ids.len())
        } else {
            label.to_string()
        });
        let resp = if hint.is_empty() {
            resp
        } else {
            resp.on_hover_text(hint)
        };
        if resp.clicked() {
            *act = Some((ids, what));
        }
    };
    button("Pause", "", Act::Pause, &|r| {
        matches!(r.state.as_str(), "active" | "queued")
    });
    button("Download anyway", "", Act::Resume, &held);
    button("Resume", "", Act::Resume, &|r| {
        r.state == "paused" && !held(r)
    });
    button(
        "Keep paused",
        "It doesn't go on by itself, only with Resume",
        Act::Pause,
        &Row::resting,
    );
    // What a retry costs depends on how it is downloaded.
    let failed = |r: &Row| r.state == "failed";
    let archives = rows.iter().any(|r| failed(r) && !r.by_images);
    let images = rows.iter().any(|r| failed(r) && r.by_images);
    let hint = [
        (images, "Image by image: carries on with the pages that are missing."),
        (archives, "Archives: one more try, resuming from what was downloaded if the server allows it. Each try counts against the archive server's allowance for this gallery."),
    ]
    .iter()
    .filter(|(any, _)| *any)
    .map(|(_, text)| *text)
    .collect::<Vec<_>>()
    .join("\n");
    button("Retry", &hint, Act::Resume, &failed);
    button(
        "Remove from Downloads",
        "Off the Downloads list only: the file and the gallery in your library stay",
        Act::Remove,
        &|r| r.state == "done",
    );
    button(
        "Stop and delete",
        "Stops it, deletes what was downloaded so far and takes it off the Downloads list. Asks first if there is anything to delete",
        Act::Remove,
        &|r| r.state != "done",
    );
}

/// Asks before what unfinished downloads had fetched is deleted. Returns them once the
/// answer is yes.
fn delete_window(app: &mut App, ctx: &egui::Context, rows: &[Row]) -> Option<Vec<i64>> {
    let ids = app.downloads.deleting.take()?;
    // Finished or gone while the question was open: nothing of it is deleted.
    let these: Vec<&Row> = rows
        .iter()
        .filter(|r| ids.contains(&r.id) && r.state != "done")
        .collect();
    if these.is_empty() {
        return None;
    }
    let choice = egui::Modal::new(egui::Id::unique("delete-downloads")).show(ctx, |ui| {
        ui.set_max_width(480.0);
        ui.heading(if these.len() == 1 {
            "Stop and delete this download?".to_string()
        } else {
            format!("Stop and delete {} downloads?", these.len())
        });
        ui.add_space(4.0);
        for r in these.iter().take(5) {
            ui.label(&r.name);
        }
        if these.len() > 5 {
            ui.weak(format!("and {} more", these.len() - 5));
        }
        ui.add_space(6.0);
        let fetched: u64 = these.iter().map(|r| r.done).sum();
        ui.colored_label(
            WARN,
            format!(
                "What was downloaded so far ({}) is deleted PERMANENTLY: no restoring from the Recycle Bin.",
                size(fetched)
            ),
        );
        crate::tools::delete_buttons(ui)
    });
    match choice.inner {
        Some(true) => return Some(these.iter().map(|r| r.id).collect()),
        Some(false) => {}
        None => app.downloads.deleting = Some(ids),
    }
    None
}

const ROW_H: f32 = 30.0;
/// The list's columns: click a heading to sort, drag an edge to resize (widgets::col_header).
const COLS: [crate::widgets::Col; 9] = [
    crate::widgets::Col {
        label: "Name",
        width: 300.0,
        flex: true,
        sort: Some(true),
        hide: false,
    },
    crate::widgets::Col {
        label: "Type",
        width: 70.0,
        flex: false,
        sort: Some(true),
        hide: false,
    },
    crate::widgets::Col {
        label: "Source",
        width: 90.0,
        flex: false,
        sort: Some(true),
        hide: false,
    },
    crate::widgets::Col {
        label: "Progress",
        width: 150.0,
        flex: false,
        sort: Some(false),
        hide: false,
    },
    crate::widgets::Col {
        label: "Size",
        width: 130.0,
        flex: false,
        sort: Some(false),
        hide: false,
    },
    crate::widgets::Col {
        label: "Speed",
        width: 80.0,
        flex: false,
        sort: Some(false),
        hide: false,
    },
    crate::widgets::Col {
        label: "Time left",
        width: 80.0,
        flex: false,
        sort: Some(false),
        hide: false,
    },
    crate::widgets::Col {
        label: "State",
        width: 150.0,
        flex: false,
        sort: Some(true),
        hide: false,
    },
    crate::widgets::Col {
        label: "Added",
        width: 120.0,
        flex: false,
        sort: Some(false),
        hide: false,
    },
];

/// The site a download comes from: its gallery page's (E-Hentai, ExHentai, Koakuma …), or
/// for one added by its file's link alone, that link's.
fn source(r: &download::Row) -> &'static str {
    let site = |u: &str| pandeh_lookup::recognise(u).map(|(p, _)| p.name());
    site(&r.gallery_url)
        .or_else(|| site(&r.url))
        .unwrap_or_else(|| {
            let host = r
                .url
                .split("://")
                .nth(1)
                .and_then(|x| x.split('/').next())
                .unwrap_or("");
            if host.ends_with("hath.network") {
                "E-Hentai"
            } else if host.is_empty() {
                ""
            } else {
                "Other"
            }
        })
}

/// The Downloads view, in place of the library: the list in the middle, the
/// selected download's details and the settings on the right.
pub fn view(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let rows = app.download_rows();
    let live = app.downloads.demo.clone().unwrap_or_else(|| {
        app.downloads
            .manager
            .as_ref()
            .map(|m| m.live())
            .unwrap_or_default()
    });
    if app
        .downloads
        .selected
        .is_none_or(|s| !rows.iter().any(|r| r.id == s))
    {
        app.downloads.selected = rows
            .iter()
            .find(|r| r.state == "active")
            .or(rows.last())
            .map(|r| r.id);
    }
    // Picks that have left the list drop out.
    app.downloads
        .picked
        .retain(|id| rows.iter().any(|r| r.id == *id));
    if let (1, Some(id)) = (
        app.downloads.picked.len(),
        app.downloads.picked.iter().next(),
    ) {
        app.downloads.selected = Some(*id);
    }
    let mut act: Option<(Vec<i64>, Act)> = None;
    let mut open: Option<String> = None;

    app.view_sidebar_key(ui.ctx());
    if app.downloads.show_settings {
        crate::library::settings_side(ui, "download_settings", SETTINGS, 320.0, |ui| {
            settings_body(app, ui, false)
        });
    }
    crate::library::side_or_bottom(ui.ctx(), "download_details", 320.0).show(ui, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let picked: Vec<&Row> = rows
                        .iter()
                        .filter(|r| app.downloads.picked.contains(&r.id))
                        .collect();
                    if picked.len() > 1 {
                        return picked_details(ui, &picked, &mut act);
                    }
                    match rows.iter().find(|r| Some(r.id) == app.downloads.selected) {
                        Some(r) => details(app, ui, r, live.get(&r.id).copied(), &mut act),
                        None => {
                            ui.add_space(4.0);
                            ui.weak("Select a download to see its details.");
                        }
                    }
                });
        });
    });

    egui::CentralPanel::default().show(ui, |ui| {
        // Adding a link by hand, and the whole list.
        ui.horizontal_wrapped(|ui| {
            if ui.button("Back to library").clicked() {
                app.downloads.open = false;
            }
            if crate::library::settings_toggle(app, ui, SETTINGS, app.downloads.show_settings) {
                app.toggle_sidebar();
            }
            ui.separator();
            let field = ui.add(egui::TextEdit::singleline(&mut app.downloads.add_url).hint_text("Paste an archive download link").desired_width(360.0));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let url = app.downloads.add_url.trim().to_string();
            let go = (ui.add_enabled(!url.is_empty(), egui::Button::new("Download")).clicked() || enter) && !url.is_empty();
            if go && app.download_target().is_none() {
                app.status = Some(NO_FOLDER.to_string());
            } else if go {
                let name = url.rsplit('/').find(|s| !s.is_empty()).unwrap_or("download").split('?').next().unwrap_or("download").to_string();
                match download::add(&app.conn, &url, "", &name) {
                    Ok(id) => {
                        app.downloads.add_url.clear();
                        app.downloads.selected = Some(id);
                        app.downloads.picked.clear();
                    }
                    Err(e) => app.status = Some(format!("Could not add the download: {e:#}")),
                }
                if let Some(m) = &app.downloads.manager {
                    m.wake();
                }
                app.downloads.rows = None;
            }
            ui.separator();
            if ui.button("Resume all").on_hover_text("Starts every paused download again, except those held because you already have the gallery").clicked() {
                if let Some(m) = &app.downloads.manager {
                    match m.resume_all(&app.conn) {
                        Ok(n) => app.status = Some(format!("Resumed {n} downloads.")),
                        Err(e) => app.status = Some(format!("Could not resume: {e:#}")),
                    }
                }
                app.downloads.rows = None;
            }
            if ui.button("Clear finished").on_hover_text("Removes finished downloads that are linked (or have no gallery page) from the list; the files stay").clicked() {
                let _ = download::clear_finished(&app.conn, None);
                app.downloads.rows = None;
            }
            if ui.button("Open folder").clicked() {
                crate::reader::open_external(Path::new(&app.downloads.dir));
            }
            crate::help::link(app, ui, "downloads");
        });
        if app.downloads.dir.trim().is_empty() || outside_library(&app.roots, &app.downloads.dir) {
            ui.colored_label(WARN, "The download folder is not inside a library folder: downloads will not show up in the library or link to their gallery.");
        }
        if !app.companion.enabled {
            ui.horizontal(|ui| {
                ui.weak("The browser companion is off, so Archive Download in the browser is not handed over here.");
                if ui.small_button("Set it up").clicked() {
                    app.tools.settings_open = true;
                }
            });
        }
        ui.add_space(4.0);

        crate::companion_ui::waiting_list(app, ui);
        crate::companion_ui::torrents_list(app, ui);

        // Column headings: click to sort, drag an edge to resize.
        let weak = ui.visuals().weak_text_color();
        // "downloads-3": Source came third, so widths saved before start afresh.
        let (places, sort) = app.list_header(ui, "downloads-3", &COLS);
        ui.separator();
        let mut rows = rows.clone();
        if let Some((col, high_first)) = sort {
            use std::cmp::Ordering;
            let progress = |r: &download::Row| {
                let (done, total) = live.get(&r.id).map_or((r.done, r.total), |l| (l.done, l.total));
                if r.state == "done" { 1.0 } else if total > 0 { done as f64 / total as f64 } else { 0.0 }
            };
            let rate = |r: &download::Row| live.get(&r.id).map_or(0.0, |l| l.rate);
            let left = |r: &download::Row| {
                let l = live.get(&r.id);
                let (done, total) = l.map_or((r.done, r.total), |l| (l.done, l.total));
                match l.map(|l| l.rate).filter(|x| *x > 0.0) {
                    Some(x) if total > done => (total - done) as f64 / x,
                    _ => f64::MAX,
                }
            };
            let num = |a: f64, b: f64| a.partial_cmp(&b).unwrap_or(Ordering::Equal);
            rows.sort_by(|a, b| {
                let o = match col {
                    0 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                    1 => a.by_images.cmp(&b.by_images),
                    2 => source(a).cmp(source(b)),
                    3 => num(progress(a), progress(b)),
                    4 => a.total.max(a.done).cmp(&b.total.max(b.done)),
                    5 => num(rate(a), rate(b)),
                    6 => num(left(a), left(b)),
                    7 => a.state.cmp(&b.state),
                    _ => a.added_at.cmp(&b.added_at),
                };
                if high_first { o.reverse() } else { o }
            });
        }

        if rows.is_empty() {
            ui.add_space(8.0);
            ui.weak("No downloads yet.");
            return;
        }
        let keys: Vec<i64> = rows.iter().map(|r| r.id).collect();
        let typing = ui.memory(|m| m.focused().is_some());
        if !typing
            && !app.tools.open
            && !app.tools.settings_open
            && app.downloads.deleting.is_none()
        {
            let (all, escape) = ui.input(|i| {
                (
                    i.modifiers.command && i.key_pressed(egui::Key::A),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if all {
                app.downloads.picked = keys.iter().copied().collect();
            }
            if escape {
                app.downloads.picked.clear();
            }
        }
        egui::ScrollArea::vertical().id_salt("downloads-list").auto_shrink([false, false]).show(ui, |ui| {
            for (at_row, r) in rows.iter().enumerate() {
                let l = live.get(&r.id).copied();
                let (done, total) = l.map_or((r.done, r.total), |l| (l.done, l.total));
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                // With none picked, the one whose details show is marked more faintly.
                let picked = app.downloads.picked.contains(&r.id);
                let shown = app.downloads.picked.is_empty() && app.downloads.selected == Some(r.id);
                let text = ui.visuals().text_color();
                let sel_fill = ui.visuals().selection.bg_fill.gamma_multiply(0.6);
                let hover_fill = ui.visuals().widgets.hovered.weak_bg_fill;
                let track = ui.visuals().extreme_bg_color;
                let p = ui.painter();
                if picked {
                    p.rect_filled(rect, 3.0, sel_fill);
                } else if shown {
                    p.rect_filled(rect, 3.0, sel_fill.gamma_multiply(0.5));
                } else if resp.hovered() {
                    p.rect_filled(rect, 3.0, hover_fill);
                }
                let y = rect.center().y;
                // Each cell starts where its heading does, cut to its column.
                let at = |i: usize| (rect.min.x + places[i].0, places[i].1);
                let clip_to = |i: usize| {
                    if !crate::widgets::shown(&places, i) {
                        return egui::Rect::NOTHING;
                    }
                    let (x, w) = at(i);
                    egui::Rect::from_min_max(egui::pos2(x, rect.min.y), egui::pos2(x + w - 8.0, rect.max.y)).intersect(p.clip_rect())
                };
                // Name.
                let (x, _) = at(0);
                let galley = p.layout_no_wrap(r.name.clone(), crate::widgets::font(13.5), text);
                p.with_clip_rect(clip_to(0)).galley(egui::pos2(x, y - galley.size().y / 2.0), galley, text);
                // How: an archive, or image by image.
                {
                    let (x, _) = at(1);
                    let how = if r.by_images { "Images" } else { "Archive" };
                    p.with_clip_rect(clip_to(1)).text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, how, crate::widgets::font(12.5), weak);
                }
                // Progress bar.
                // Where from: the gallery's site.
                {
                    let (x, _) = at(2);
                    p.with_clip_rect(clip_to(2)).text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, source(r), crate::widgets::font(12.5), weak);
                }
                let (x, w) = at(3);
                let frac = if r.state == "done" { 1.0 } else if total > 0 { (done as f32 / total as f32).min(1.0) } else { 0.0 };
                let bar = egui::Rect::from_min_size(egui::pos2(x, y - 7.0), egui::vec2((w - 14.0).max(20.0), 14.0));
                // Only its own column (nothing when it's hidden).
                let bp = if crate::widgets::shown(&places, 3) { p.with_clip_rect(clip_to(3).expand2(egui::vec2(8.0, 0.0))) } else { p.with_clip_rect(egui::Rect::NOTHING) };
                bp.rect_filled(bar, 3.0, track);
                let fill = match r.state.as_str() {
                    "done" => Color32::from_rgb(70, 150, 80),
                    "failed" => Color32::from_rgb(150, 70, 60),
                    "paused" | "queued" => Color32::from_gray(110),
                    _ => Color32::from_rgb(60, 120, 200),
                };
                if frac > 0.0 {
                    bp.rect_filled(egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * frac, bar.height())), 3.0, fill);
                }
                bp.text(bar.center(), egui::Align2::CENTER_CENTER, format!("{:.0}%", frac * 100.0), crate::widgets::font(10.5), Color32::WHITE);
                // Size, speed, time left, state, added.
                let cell = |i: usize, s: String, c: Color32| {
                    p.with_clip_rect(clip_to(i)).text(egui::pos2(at(i).0, y), egui::Align2::LEFT_CENTER, s, crate::widgets::font(12.5), c);
                };
                let size_text = match (r.state.as_str(), total) {
                    ("done", t) if t > 0 => size(t),
                    (_, 0) if done > 0 => format!("{} of ?", size(done)),
                    (_, 0) => String::new(),
                    _ => format!("{} of {}", size(done), size(total)),
                };
                cell(4, size_text, text);
                let rate = l.map(|l| l.rate).filter(|r| *r > 0.0);
                cell(5, rate.map(|r| format!("{:.1} MB/s", r / 1e6)).unwrap_or_default(), text);
                let left = match rate {
                    Some(rate) if total > done => duration((total - done) as f64 / rate),
                    _ => String::new(),
                };
                cell(6, left, text);
                let (state, color) = state_text(r, l);
                cell(7, state, color.unwrap_or(weak));
                cell(8, crate::listview::date(r.added_at), weak);
                // A finished one: double-click opens it in the library.
                if resp.double_clicked() && r.state == "done" {
                    open = Some(r.dest.clone());
                }
                crate::widgets::pick_rows(ui, &resp, &mut app.downloads.picked, &mut app.downloads.anchor, &keys, at_row);
                if resp.clicked() || resp.secondary_clicked() {
                    app.downloads.selected = Some(r.id);
                }
                let resp = match r.state.as_str() {
                    "failed" => resp.on_hover_text(&r.error),
                    "paused" if r.resting() => resp.on_hover_text(&r.error),
                    "done" => resp.on_hover_text("Double-click to read it"),
                    _ => resp,
                };
                resp.context_menu(|ui| {
                    let these: Vec<&Row> = rows.iter().filter(|x| app.downloads.picked.contains(&x.id)).collect();
                    act_buttons(ui, &these, &mut act);
                    // The rest is for one.
                    if these.len() == 1 {
                        ui.separator();
                        if r.state == "done" && ui.button("Read").clicked() {
                            open = Some(r.dest.clone());
                            ui.close();
                        }
                        if !r.gallery_url.is_empty() && ui.button("Open the gallery page").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(&r.gallery_url));
                            ui.close();
                        }
                        if ui.button("Copy the download link").clicked() {
                            ui.ctx().copy_text(r.url.clone());
                            ui.close();
                        }
                    }
                    if act.is_some() {
                        ui.close();
                    }
                });
            }
        });
    });

    if let Some(dest) = open {
        match app.gallery_at(Path::new(&dest)) {
            Some(gid) if app.read_gallery(gid) => app.downloads.open = false,
            _ => {
                app.status = Some(
                    "That download isn't in the library (yet): it is linked after the next scan"
                        .into(),
                )
            }
        }
    }
    // What was fetched is deleted only after asking.
    if let Some((ids, Act::Remove)) = &act {
        let any = rows.iter().any(|r| {
            ids.contains(&r.id)
                && match r.state.as_str() {
                    "done" => false,
                    "queued" | "paused" => r.done > 0,
                    _ => true,
                }
        });
        if any {
            app.downloads.deleting = Some(ids.clone());
            act = None;
        }
    }
    if let Some(ids) = delete_window(app, &ctx, &rows) {
        act = Some((ids, Act::Remove));
    }
    if let Some((ids, what)) = act {
        app.act_on_downloads(&ctx, ids, what);
    }
    if !live.is_empty() || rows.iter().any(|r| r.state == "queued") {
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

/// Several picked: how many, and what can be done with them.
fn picked_details(ui: &mut egui::Ui, picked: &[&Row], act: &mut Option<(Vec<i64>, Act)>) {
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(format!("{} downloads picked", picked.len()))
            .strong()
            .size(15.0),
    )
    .on_hover_text(
        "Ctrl+click adds or drops one, Shift+click picks a range, Ctrl+A picks all, Esc clears",
    );
    let total: u64 = picked.iter().map(|r| r.total.max(r.done)).sum();
    if total > 0 {
        ui.weak(size(total));
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| act_buttons(ui, picked, act));
}

/// The selected download: what it is, the gallery page and tags the browser sent, where it goes.
fn details(
    app: &mut App,
    ui: &mut egui::Ui,
    r: &Row,
    l: Option<download::Live>,
    act: &mut Option<(Vec<i64>, Act)>,
) {
    let ctx = ui.ctx().clone();
    ui.add_space(4.0);
    let g = r.sent();
    let title = g
        .as_ref()
        .map(|g| g.title.clone())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| r.name.clone());
    ui.add(
        egui::Label::new(egui::RichText::new(&title).strong().size(15.0))
            .wrap()
            .selectable(true),
    );
    if let Some(g) = g.as_ref().filter(|g| !g.title_jpn.is_empty()) {
        ui.add(
            egui::Label::new(egui::RichText::new(&g.title_jpn).weak())
                .wrap()
                .selectable(true),
        );
    }
    ui.add_space(4.0);
    let (state, color) = state_text(r, l);
    let (done, total) = l.map_or((r.done, r.total), |l| (l.done, l.total));
    ui.horizontal_wrapped(|ui| {
        match color {
            Some(c) => ui.colored_label(c, egui::RichText::new(state).strong()),
            None => ui.strong(state),
        };
        if r.state != "done" && total > 0 {
            ui.weak(format!("{} of {}", size(done), size(total)));
        } else if total > 0 {
            ui.weak(size(total));
        }
        if let Some(l) = l.filter(|l| l.rate > 0.0) {
            ui.weak(format!("· {:.1} MB/s", l.rate / 1e6));
            if total > done {
                ui.weak(format!(
                    "· {} left",
                    duration((total - done) as f64 / l.rate)
                ));
            }
        }
    });
    if r.state != "done" && total > 0 {
        ui.add(egui::ProgressBar::new((done as f32 / total as f32).min(1.0)).desired_height(8.0));
    }
    if r.state == "failed" {
        ui.add(egui::Label::new(egui::RichText::new(&r.error).color(WARN)).wrap());
        if !r.gallery_url.is_empty()
            && ui
                .button("Download by hand: open the gallery page")
                .on_hover_text("Archive Download there, in the browser")
                .clicked()
        {
            ctx.open_url(egui::OpenUrl::new_tab(&r.gallery_url));
        }
    }
    if r.resting() {
        ui.add(egui::Label::new(egui::RichText::new(&r.error).color(NOTE)).wrap());
    }
    // A finished one's only button is with those for its file, below.
    if r.state != "done" {
        ui.horizontal(|ui| act_buttons(ui, &[r], act));
    }
    ui.add_space(6.0);

    // Where it came from and where it goes.
    egui::Grid::new("download_facts").num_columns(2).spacing([8.0, 3.0]).show(ui, |ui| {
        if !r.gallery_url.is_empty() {
            ui.weak("Gallery");
            ui.hyperlink_to(egui::RichText::new(&r.gallery_url).small(), &r.gallery_url).on_hover_text("Opens in the browser");
            ui.end_row();
        }
        if let Some(g) = &g {
            if !g.category.is_empty() {
                ui.weak("Category");
                ui.label(&g.category);
                ui.end_row();
            }
            if g.pages > 0 {
                ui.weak("Pages");
                ui.label(g.pages.to_string());
                ui.end_row();
            }
        }
        ui.weak("Added");
        ui.label(pandeh_core::log::stamp(r.added_at));
        ui.end_row();
        // Koakuma's are fetched from the list its download page gives: E-Hentai's image
        // limit has nothing to do with them.
        let from_list = r.by_images && pandeh_lookup::recognise(&r.gallery_url).is_some_and(|(p, _)| p.site() == pandeh_lookup::schale::SITE);
        if from_list {
            ui.weak("How");
            ui.label("Picture by picture, from Koakuma's download list").on_hover_text(
                "The pictures Koakuma's own Download would fetch, one after another, each checked against the size the list gives, then packed. E-Hentai's image limit doesn't apply. Retry carries on where it stopped.",
            );
            ui.end_row();
        } else if r.by_images {
            ui.weak("How");
            ui.label("Image by image, from the gallery page")
                .on_hover_text("One picture at a time (as the site shows them to your account), about every three seconds. It pauses at 70% of your image limit, as E-Hentai's My Home shows it, and goes on by itself when there is room again. At the site's own limit picture it stops; Retry carries on from there.");
            ui.end_row();
            ui.weak("Image limit");
            let pct = app.downloads.image_ceiling_pct;
            ui.vertical(|ui| {
                for line in quota_lines(app, ui, pct) {
                    ui.label(egui::RichText::new(line).small());
                }
            });
            ui.end_row();
        }
        if let Some(f) = r.finished_at {
            ui.weak("Finished");
            ui.label(pandeh_core::log::stamp(f));
            ui.end_row();
        }
        // A newer version of one here, what it replaced, why it is held.
        if !r.note.is_empty() {
            ui.weak("Status");
            ui.add(egui::Label::new(&r.note).wrap());
            ui.end_row();
        }
        ui.weak("Saved as");
        let to = if !r.dest.is_empty() {
            r.dest.clone()
        } else if !r.rename_to.is_empty() {
            format!("{} (when done, renamed by you)", r.rename_to)
        } else if pandeh_lookup::hentainexus::is_download(&r.url) {
            format!("{} (when done; the site's own file name if it gives one)", r.name)
        } else {
            format!("{} (when done)", r.name)
        };
        ui.add(egui::Label::new(egui::RichText::new(to).small()).wrap().selectable(true));
        ui.end_row();
    });
    if r.state == "done" {
        ui.add_space(6.0);
        ui.horizontal(|ui| act_buttons(ui, &[r], act));
    }
    ui.horizontal(|ui| {
        if ui
            .small_button("Copy download link")
            .on_hover_text(&r.url)
            .clicked()
        {
            ctx.copy_text(r.url.clone());
        }
        if !r.dest.is_empty() && ui.small_button("Show file").clicked() {
            crate::reader::open_external(
                Path::new(&r.dest)
                    .parent()
                    .unwrap_or(Path::new(&app.downloads.dir)),
            );
        }
        let renaming = app
            .downloads
            .renaming
            .as_ref()
            .is_some_and(|(id, _)| *id == r.id);
        if !renaming
            && ui
                .small_button("Rename")
                .on_hover_text("Choose the file's name (an unfinished download gets it when done)")
                .clicked()
        {
            let now = if !r.dest.is_empty() {
                Path::new(&r.dest)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| r.name.clone())
            } else if !r.rename_to.is_empty() {
                r.rename_to.clone()
            } else {
                r.name.clone()
            };
            app.downloads.renaming = Some((r.id, now));
        }
    });
    if let Some((id, mut text)) = app.downloads.renaming.take().filter(|(id, _)| *id == r.id) {
        let edit = ui.add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY));
        if !ui.ctx().memory(|m| m.focused().is_some()) {
            edit.request_focus();
        }
        let safe = pandeh_core::rename::safe_file_name(&text);
        if !safe.is_empty() && safe != text.trim() {
            ui.weak(format!("Saved as: {safe}"));
        }
        let (enter, esc) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let mut go = enter;
        let mut keep = !esc;
        ui.horizontal(|ui| {
            go |= ui
                .add_enabled(!safe.is_empty(), egui::Button::new("Rename").small())
                .clicked();
            // The gallery page's title, as sent by the browser.
            if let Some(title) = r.sent().map(|s| s.title).filter(|t| !t.is_empty()) {
                if ui
                    .small_button("Use the gallery title")
                    .on_hover_text(&title)
                    .clicked()
                {
                    text = title;
                }
            }
            if ui.small_button("Cancel").clicked() {
                keep = false;
            }
        });
        if go && !safe.is_empty() {
            match download::rename(&app.conn, id, &text) {
                Ok(name) => {
                    app.tools.message = Some(if r.state == "done" {
                        format!("Renamed to {name}")
                    } else {
                        format!("Will be saved as {name}")
                    });
                    app.downloads.rows = None;
                    if r.state == "done" {
                        app.data_changed(&ctx);
                    }
                }
                Err(e) => {
                    app.tools.message = Some(format!("Could not rename: {e:#}"));
                    app.downloads.renaming = Some((id, text));
                }
            }
        } else if keep {
            app.downloads.renaming = Some((id, text));
        }
    }

    // Its tags, as the browser read them from the gallery page.
    ui.add_space(6.0);
    let tags = g.as_ref().map(|g| g.tags.clone()).unwrap_or_default();
    if tags.is_empty() {
        ui.weak(if r.data.is_empty() { "No gallery page came with this download (it was added by hand), so there are no tags to show." } else { "The gallery page had no tags." });
        return;
    }
    ui.strong("Tags");
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for t in &tags {
        let (ns, name) = t
            .split_once(':')
            .map_or((String::new(), t.clone()), |(a, b)| {
                (a.to_string(), b.to_string())
            });
        match groups.iter_mut().find(|g| g.0 == ns) {
            Some(g) => g.1.push(name),
            None => groups.push((ns, vec![name])),
        }
    }
    let mut search: Option<String> = None;
    for (ns, names) in &groups {
        ui.horizontal_wrapped(|ui| {
            ui.weak(if ns.is_empty() { "tags" } else { ns.as_str() });
            for name in names {
                if ui
                    .add(egui::Button::new(name).small())
                    .on_hover_text("Search the library for this tag")
                    .clicked()
                {
                    let quoted = if name.contains(' ') {
                        format!("\"{name}\"")
                    } else {
                        name.clone()
                    };
                    search = Some(if ns.is_empty() {
                        quoted
                    } else {
                        format!("{ns}:{quoted}")
                    });
                }
            }
        });
    }
    if let Some(q) = search {
        app.downloads.open = false;
        app.set_query(&ctx, q);
    }
}

/// Where the image limit stands, as PandEH counts it: the estimate against the
/// limit and the cap, then what it is made of (what My Home said, when, and what PandEH's
/// pictures cost since). Read every two seconds at most.
fn quota_lines(app: &App, ui: &egui::Ui, pct: u8) -> Vec<String> {
    let now = ui.input(|i| i.time);
    let id = egui::Id::unique("image-quota-shown");
    let cached = ui.data(|m| m.get_temp::<(f64, Option<download::Quota>)>(id));
    let q = match cached {
        Some((at, q)) if now - at <= 2.0 => q,
        _ => {
            let q = download::Quota::lately(&app.conn);
            ui.data_mut(|m| m.insert_temp(id, (now, q)));
            q
        }
    };
    // The last time the site stopped a download, with how much of PandEH's was still
    // counting against the limit then: where My Home gives no number, the closest thing to one.
    let last_hit =
        download::LimitHit::last(&app.conn).map(|h| {
            format!(
            "Last stopped by the site ({}): {}, with about {:.0} hits of PandEH's still counting",
            h.how,
            pandeh_core::log::stamp(h.at_ms).chars().take(16).collect::<String>(),
            h.level
        )
        });
    let Some(q) = q else {
        let tally = download::Tally::now(&app.conn);
        let mut lines = vec![match download::limit_note_today(&app.conn) {
            Some(note) => format!("Image limit: My Home gives no number ({note})"),
            None => "Image limit: not read lately (PandEH reads it from E-Hentai's My Home when an E-Hentai image download starts, when signed in)".to_string(),
        }];
        lines.push(if tally.level.round() < 1.0 {
            "PandEH's own image downloads: none still counting against it".to_string()
        } else {
            format!("PandEH's own image downloads: about {:.0} hits still counting against it (it regenerates about 3 a minute)", tally.level)
        });
        lines.extend(last_hit);
        return lines;
    };
    let n = |x: f64| {
        // 35000 as "35,000".
        let s = format!("{:.0}", x.max(0.0));
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
        out
    };
    let read_at: String = pandeh_core::log::stamp(q.home_at)
        .chars()
        .skip(11)
        .take(5)
        .collect();
    let mut lines = vec![
        format!(
            "Image limit: about {} of {} (the cap at {}% is {})",
            n(q.now(pandeh_core::now_ms())),
            n(q.max),
            pct.min(download::IMAGE_CEILING_MAX),
            n(q.ceiling(pct))
        ),
        format!(
            "My Home said {} at {read_at} · PandEH's pictures since then: about {} hits",
            n(q.home),
            n(q.hits)
        ),
    ];
    lines.extend(last_hit);
    lines
}

/// The settings beside the downloads, and the button that shows them.
const SETTINGS: &str = "Download settings";

/// Where downloads go, here and in the setup wizard: the choices, each with its hover text.
pub(crate) const AUTOMATIC: (&str, &str) = (
    "Automatic",
    "Inbox folder, if not applicable, library folder.",
);
pub(crate) const ALTERNATE: (&str, &str) = ("Set Alternate Folder", "A folder you choose yourself");
pub(crate) const OUTSIDE: &str =
    "Outside your library folders: files saved there won't be scanned into the library.";

/// Whether a download folder is set that no library folder holds, so scans don't find what
/// is saved there.
pub(crate) fn outside_library(
    roots: &std::collections::HashMap<i64, pandeh_core::db::Root>,
    dir: &str,
) -> bool {
    !dir.trim().is_empty()
        && !roots
            .values()
            .any(|r| pandeh_core::scan::is_inside(&r.path, dir))
}

/// The download settings themselves: here and on Settings → Downloads. `warn_outside`: say
/// when the folder is outside the library (the Downloads page says so itself).
pub(crate) fn settings_body(app: &mut App, ui: &mut egui::Ui, warn_outside: bool) {
    let mut changed = false;
    let library = app.library_download_dir();
    let d = &mut app.downloads;
    let mut follow = d.follow;
    ui.horizontal_wrapped(|ui| {
        ui.label("Save to");
        ui.radio_value(&mut follow, true, AUTOMATIC.0)
            .on_hover_text(AUTOMATIC.1);
        ui.radio_value(&mut follow, false, ALTERNATE.0)
            .on_hover_text(ALTERNATE.1);
    });
    if follow != d.follow {
        d.follow = follow;
        if follow {
            d.dir = library.clone().unwrap_or_default();
        }
        changed = true;
    }
    if d.follow {
        match &library {
            Some(dir) => ui.weak(dir.as_str()),
            None => ui.colored_label(
                WARN,
                "No library folder yet: downloads refused until one is selected.",
            ),
        };
    } else {
        ui.horizontal(|ui| {
            if ui.small_button("Choose").clicked() {
                if let Some(p) = crate::dialogs::pick_folder() {
                    d.dir = p.display().to_string();
                    changed = true;
                }
            }
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut d.dir)
                        .hint_text("A folder for downloads")
                        .desired_width(f32::INFINITY),
                )
                .changed();
        });
        if warn_outside && outside_library(&app.roots, &d.dir) {
            ui.colored_label(WARN, OUTSIDE);
        }
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("At most");
        changed |= ui
            .add(egui::DragValue::new(&mut d.at_once).range(1..=download::MAX_AT_ONCE))
            .changed();
        ui.label("at once").on_hover_text(format!(
            "The archive servers allow {}",
            download::MAX_AT_ONCE
        ));
        changed |= ui.checkbox(&mut d.cbz, "Save as .cbz").changed();
    });
    ui.label("File name");
    changed |= ui
        .add(egui::TextEdit::singleline(&mut d.template).desired_width(f32::INFINITY))
        .changed();
    ui.add(egui::Label::new(egui::RichText::new("{original} (the whole title), {event}, {circle}, {artist}, {title}, {parody}, {language}, {extras}. Empty brackets are dropped.").weak().small()).wrap());
    let sample = "(C105) [Blue Circle (Akane)] Little Garden (Moon Saga) [English] [Digital]";
    ui.add(
        egui::Label::new(
            egui::RichText::new(format!(
                "e.g. {}",
                pandeh_core::meta::fill_name(&d.template, sample)
            ))
            .small(),
        )
        .wrap(),
    );
    ui.horizontal_wrapped(|ui| {
        changed |= ui
            .checkbox(&mut d.clear_after, "Clear finished downloads after")
            .on_hover_text("Finished downloads linked to their gallery (or with no gallery page) leave the list this many days after they finished, as Clear finished does. The files stay.")
            .changed();
        changed |= ui.add_enabled(d.clear_after, egui::DragValue::new(&mut d.clear_days).range(1..=CLEAR_DAYS_MAX)).changed();
        ui.label(if d.clear_days == 1 { "day" } else { "days" });
    });
    // Torrents sent from the browser, handed to the user's own torrent client.
    let tip =
        "\"Send to PandEH\" beside a torrent on E-Hentai, ExHentai or Koakuma hands it to your own torrent client, which downloads it. \
         PandEH links the download to its gallery page once a scan finds it complete. It keeps no tracker address: a personalized torrent's carries your tracker key.";
    crate::library::settings_part(ui, "Torrents", tip, |ui| {
        let d = &mut app.downloads;
        ui.horizontal_wrapped(|ui| {
        ui.label("Watched folder");
        if ui.small_button("Choose").on_hover_text("A folder your torrent client adds new .torrent files from (its \"watched\" or \"automatically add torrents from\" folder)").clicked() {
            if let Some(p) = crate::dialogs::pick_folder() {
                d.torrent_watch = p.display().to_string();
                changed = true;
            }
        }
        if !d.torrent_watch.is_empty() && ui.small_button("Don't use one").clicked() {
            d.torrent_watch.clear();
            changed = true;
        }
    });
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut d.torrent_watch)
                    .hint_text("none")
                    .desired_width(f32::INFINITY),
            )
            .changed();
        changed |= ui
        .checkbox(&mut d.torrent_feed, "RSS feed for your torrent client")
        .on_hover_text("Your client subscribes to the address below and downloads each torrent sent. Served by the browser companion (127.0.0.1 only), so it needs the companion on.")
        .changed();
        let feed_url = format!(
            "http://127.0.0.1:{}/torrents.rss?key={}",
            app.companion.port, app.companion.key
        );
        let d = &mut app.downloads;
        if d.torrent_feed {
            ui.horizontal(|ui| {
            ui.add(egui::Label::new(egui::RichText::new(&feed_url).monospace().small()).truncate());
            if ui.small_button("Copy").on_hover_text("The feed's address, with the companion's key in it: give it to your torrent client only").clicked() {
                ui.ctx().copy_text(feed_url.clone());
            }
        });
        }
        ui.add(
        egui::Label::new(
            egui::RichText::new(
                "Set your client to save these downloads into a library or inbox folder (the download folder above is one), so a scan finds them. \
                 A download is linked once all its files are complete; a client that keeps unfinished files elsewhere is tidier still.",
            )
            .weak()
            .small(),
        )
        .wrap(),
    );
    });
    // Newer versions, by themselves.
    crate::library::settings_part(ui, "Newer versions", "", |ui| {
        crate::newer_ui::settings(app, ui)
    });
    // Image by image (Download images with PandEH): one at a time, paced, capped.
    let tip =
        "Galleries sent with \"Download images with PandEH\": one picture at a time, one such download at a time \
         (archive downloads are not held up). Each picture counts against your E-Hentai image limit.";
    crate::library::settings_part(ui, "Image by image", tip, |ui| {
        let d = &mut app.downloads;
        ui.horizontal_wrapped(|ui| {
        ui.label("One page every");
        changed |= ui.add(egui::DragValue::new(&mut d.image_gap_secs).range(download::IMAGE_GAP_MIN..=60)).changed();
        ui.label("seconds").on_hover_text(format!("At least {} seconds: scraping a gallery is meant to be slow, and faster led to temporary bans", download::IMAGE_GAP_MIN));
    });
        ui.horizontal_wrapped(|ui| {
        ui.label("Pause at");
        changed |= ui.add(egui::DragValue::new(&mut d.image_ceiling_pct).range(10..=download::IMAGE_CEILING_MAX)).changed();
        ui.label("% of the image limit").on_hover_text(format!(
            "At most {}%: the rest is left for browsing, and as a margin against a limit ban. Signed in, your account's limit and where it stands are read from E-Hentai's My Home when a download starts, every half hour, and before pausing. It goes on by itself when there is room again",
            download::IMAGE_CEILING_MAX
        ));
    });
        changed |= ui
        .checkbox(&mut d.image_originals, "Original files")
        .on_hover_text(
            "Where the site shows a resized picture, get the page's original file (Download original) instead, as the uploader made it.\n\
             With Original Images turned on in your settings on the site, most pages come as originals without this; it is then for the ones the site still resizes (very big files).\n\
             Warning: an original got this way costs about 10 hits of your image limit per MB (EHWiki), against about 1 for a resized picture, so the limit \
             is reached far sooner (a 3 MB page is about 30 hits); and the site may ask for GP for originals instead, in which case the \
             download stops and says so rather than spending any. Archive Download is the cheaper way to get originals.",
        )
        .changed();
        let pct = app.downloads.image_ceiling_pct;
        // Small, as the other notes in these settings.
        for line in quota_lines(app, ui, pct) {
            ui.add(egui::Label::new(egui::RichText::new(line).weak().small()).wrap());
        }
    });
    let d = &mut app.downloads;
    if changed {
        d.image_gap_secs = d.image_gap_secs.max(download::IMAGE_GAP_MIN);
        d.image_ceiling_pct = d.image_ceiling_pct.clamp(10, download::IMAGE_CEILING_MAX);
        app.downloads.at_once = app.downloads.at_once.clamp(1, download::MAX_AT_ONCE);
        app.save_download_settings();
    }
}

/// The gallery is linked to `gallery_url` already (the same gallery number on E-Hentai or
/// ExHentai, or the same link elsewhere).
fn already_linked(conn: &pandeh_core::rusqlite::Connection, gid: i64, gallery_url: &str) -> bool {
    let pattern = match pandeh_core::chain::gallery_ids(gallery_url) {
        Some((number, _)) => format!("%/g/{number}/%"),
        None => gallery_url.to_string(),
    };
    !gallery_url.is_empty()
        && conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM gallery_sources WHERE gallery_id=?1 AND url LIKE ?2)",
                pandeh_core::rusqlite::params![gid, pattern],
                |r| r.get(0),
            )
            .unwrap_or(false)
}

/// Said when a download is asked for with nowhere to put it.
const NO_FOLDER: &str = "No download folder yet: add a library folder or set an alternate folder in Settings → Downloads.";
