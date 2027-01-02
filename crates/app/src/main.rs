//! PandEH: native, GPU-rendered local gallery viewer.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod ai_ui;
mod bench;
mod browsers;
mod bulk;
mod companion_ui;
mod dialogs;
mod doubles_ui;
mod downloads_ui;
mod dupes_ui;
mod editions_ui;
mod find;
mod fonts;
mod gpu;
mod groups_ui;
mod help;
mod jobs;
mod keys;
mod library;
mod listview;
mod lookup_stats_ui;
mod lookup_ui;
mod newer_ui;
mod notify;
mod organize;
mod place;
mod playlist;
mod rbench;
mod reader;
mod report;
mod scrub;
mod single;
mod stats_ui;
mod store;
mod textures;
mod tools;
mod updates;
mod whatsnew;
mod widgets;
mod winplace;
mod wizard;

use anyhow::Result;
use eframe::egui;
use pandeh_core::rusqlite::Connection;
use pandeh_core::thumbs::{ThumbId, ThumbRequest, ThumbService};
use pandeh_core::{db, query, scan};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Command-line options.
#[derive(Default, Clone)]
pub struct Args {
    /// Seconds of automated grid scrolling to benchmark, then exit.
    pub bench_grid: Option<f32>,
    pub no_scan: bool,
    /// Number of galleries to open in the automated reader benchmark, then exit.
    pub bench_reader: Option<usize>,
    /// Development aid: save a picture of the app's own window to this file, then exit.
    pub screenshot: Option<PathBuf>,
    /// With `screenshot`: start with this search, open this list position, show the detail panel.
    pub query: Option<String>,
    pub open: Option<usize>,
    pub details: bool,
    /// With `screenshot`: open the tag manager; multi-select the first N tiles.
    pub manager: bool,
    pub select: Option<usize>,
    /// With `screenshot`: reader mode, page strip, shortcuts window, page to show.
    pub mode: Option<String>,
    pub strip: bool,
    pub keys: bool,
    /// Open the Lookup view on this shelf (for screenshots): review, waiting, matched, notfound, failed.
    pub lookup_shelf: Option<String>,
    /// Open Help on this topic (for screenshots).
    pub help: Option<String>,
    pub page: Option<usize>,
    /// With `screenshot`: open the Tools window on this tab; mark the first N galleries for deletion.
    pub tools: Option<String>,
    /// With `screenshot`: open the setup wizard at this step (0 = Welcome).
    pub wizard: Option<usize>,
    /// With `screenshot`: open What's new as after an update from this version.
    pub whats_new: Option<String>,
    /// With `screenshot`: click at this point (logical pixels) once the window has settled.
    pub click: Option<(f32, f32)>,
    /// With `screenshot`: press this key (egui's name: "Escape", "ArrowRight") once the window
    /// has settled. Several one after another with commas; one starting with "=" types what follows.
    pub press: Option<String>,
    /// With `click`: "shift" or "ctrl" held for it.
    pub click_mod: String,
    pub mark: Option<usize>,
    /// With `screenshot`: library view style, full names, the tag highlight menu, sample highlights.
    pub view: Option<String>,
    pub full: bool,
    pub tagstyles: bool,
    pub demo_styles: bool,
    /// With `screenshot`: install this upscaler first and use it; extra seconds to wait before the picture.
    pub install: Option<String>,
    pub wait: f32,
    /// With `screenshot`: how the reader's page progress bar shows (off, hover, always).
    pub bar: Option<String>,
    /// With `screenshot`: open the activity log window.
    pub activity: bool,
    /// With `screenshot`: open the Downloads window.
    pub downloads: bool,
    /// Made-up downloads for a screenshot (the manager is not started).
    pub demo_downloads: bool,
    /// Open the Doubled pages view.
    pub doubles: bool,
    /// Open the Dupe Checker on Duplicate galleries and look for them.
    pub dupes: bool,
    /// With `screenshot`: open the Dupe Checker on what was kept, without searching.
    pub dupes_view: bool,
    /// With `screenshot`: put the first N galleries of the list on the playlist.
    pub playlist: Option<usize>,
    /// With `screenshot`: start Tools → Benchmark's "grid" or "reader" run (use --wait for its length).
    pub run_bench: Option<String>,
    /// Points added to every text size, instead of the setting (not saved).
    pub text_bump: Option<f32>,
    /// With `--tools settings`: the Settings page shown (its name in the list, lowercase).
    pub settings_page: Option<String>,
    /// With `dupes`: open the first group side by side once found.
    pub dupes_compare: bool,
    /// Open the first newer version side by side once the search is done (screenshots).
    pub versions_compare: Option<usize>,
    /// With `doubles`: show the "remove copies in all folders" confirmation.
    pub doubles_confirm: bool,
    /// With `doubles`: compare the first gallery's first set of copies.
    pub doubles_pages: bool,
    /// With `doubles_pages`: at full resolution (not saved).
    pub doubles_full: bool,
    /// With `screenshot`: "Check Duplicate Images" on the first this many galleries listed.
    pub doubles_check: Option<usize>,
    /// With `screenshot`: ask to delete the first this many galleries listed (the confirmation).
    pub delete_ask: Option<usize>,
    /// Pack every folder, or with "unpack" unpack every archive, right away.
    pub pack_all: Option<String>,
    /// The window's size, "800x1300" (to check layouts: a portrait monitor, a small screen).
    pub window: Option<(f32, f32)>,
    /// With `screenshot`: the reader in its own window (not saved).
    pub reader_window: bool,
    /// Remove PandEH's data folder once the instance that asked has closed (Settings →
    /// Remove PandEH's data), the note of where it was, and the standard folder if left empty.
    pub remove_data: Option<PathBuf>,
    pub remove_also: Option<PathBuf>,
    pub remove_if_empty: Option<PathBuf>,
    /// With `screenshot`: open the Lookup view (on its Statistics page with `lookup_stats`).
    pub lookup: bool,
    /// With `screenshot`: open the AI check view.
    pub ai: bool,
    pub ai_stats: bool,
    /// With `ai`: the step shown (notfound, dupes).
    pub ai_step: Option<String>,
    pub lookup_stats: bool,
    /// With `screenshot` and `open`: show every page as thumbnails.
    pub grid: bool,
    /// Started by "Restart now": wait for the old instance to close instead of showing it.
    pub restarted: bool,
}

fn parse_args() -> Args {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data-dir" => {
                if let Some(dir) = it.next() {
                    std::env::set_var("PANDEH_DATA", dir);
                }
            }
            "--bench-grid" => args.bench_grid = it.next().and_then(|s| s.parse().ok()),
            "--no-scan" => args.no_scan = true,
            "--screenshot" => args.screenshot = it.next().map(PathBuf::from),
            "--query" => args.query = it.next(),
            "--open" => args.open = it.next().and_then(|s| s.parse().ok()),
            "--details" => args.details = true,
            "--manager" => args.manager = true,
            "--mode" => args.mode = it.next(),
            "--strip" => args.strip = true,
            "--keys" => args.keys = true,
            "--help-topic" => args.help = it.next(),
            "--lookup-shelf" => args.lookup_shelf = it.next(),
            "--view" => args.view = it.next(),
            "--full" => args.full = true,
            "--tagstyles" => args.tagstyles = true,
            "--demo-styles" => args.demo_styles = true,
            "--install-upscaler" => args.install = it.next(),
            "--bar" => args.bar = it.next(),
            "--activity" => args.activity = true,
            "--downloads" => args.downloads = true,
            "--demo-downloads" => args.demo_downloads = true,
            "--doubles" => args.doubles = true,
            "--doubles-check" => args.doubles_check = it.next().and_then(|s| s.parse().ok()),
            "--pack-all" => args.pack_all = it.next(),
            "--delete-ask" => args.delete_ask = it.next().and_then(|s| s.parse().ok()),
            "--reader-window" => args.reader_window = true,
            "--remove-data" => args.remove_data = it.next().map(PathBuf::from),
            "--remove-also" => args.remove_also = it.next().map(PathBuf::from),
            "--remove-if-empty" => args.remove_if_empty = it.next().map(PathBuf::from),
            "--window" => {
                args.window = it.next().and_then(|s| {
                    s.split_once('x')
                        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                })
            }
            "--doubles-full" => {
                args.doubles = true;
                args.doubles_pages = true;
                args.doubles_full = true;
            }
            "--doubles-pages" => {
                args.doubles = true;
                args.doubles_pages = true;
            }
            "--doubles-confirm" => {
                args.doubles = true;
                args.doubles_confirm = true;
            }
            "--dupes" => args.dupes = true,
            "--dupes-view" => args.dupes_view = true,
            "--playlist" => args.playlist = it.next().and_then(|s| s.parse().ok()),
            "--versions-compare" => {
                args.tools = Some("versions".into());
                args.versions_compare = Some(it.next().and_then(|s| s.parse().ok()).unwrap_or(0));
            }
            "--dupes-compare" => {
                args.dupes = true;
                args.dupes_compare = true;
            }
            "--lookup" => args.lookup = true,
            "--ai" => args.ai = true,
            "--ai-step" => {
                args.ai = true;
                args.ai_step = it.next();
            }
            "--ai-stats" => {
                args.ai = true;
                args.ai_stats = true;
            }
            "--grid" => args.grid = true,
            "--restarted" => args.restarted = true,
            "--lookup-stats" => {
                args.lookup = true;
                args.lookup_stats = true;
            }
            "--wait" => args.wait = it.next().and_then(|s| s.parse().ok()).unwrap_or(0.0),
            "--tools" => args.tools = it.next(),
            "--wizard" => args.wizard = it.next().and_then(|s| s.parse().ok()),
            "--whats-new" => args.whats_new = it.next(),
            "--press" => args.press = it.next(),
            "--click" => {
                let v = it.next().unwrap_or_default();
                let mut parts = v.split(',');
                args.click =
                    (|| Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?)))();
                args.click_mod = parts.next().unwrap_or("").to_string();
            }
            "--run-bench" => args.run_bench = it.next(),
            "--text-bump" => args.text_bump = it.next().and_then(|s| s.parse().ok()),
            "--settings-page" => args.settings_page = it.next(),
            "--mark" => args.mark = it.next().and_then(|s| s.parse().ok()),
            "--page" => args.page = it.next().and_then(|s| s.parse().ok()),
            "--select" => args.select = it.next().and_then(|s| s.parse().ok()),
            "--bench-reader" => args.bench_reader = it.next().and_then(|s| s.parse().ok()),
            _ => {}
        }
    }
    args
}

/// The crying panda, for the title bar and taskbar.
pub(crate) fn window_icon() -> std::sync::Arc<egui::IconData> {
    let img = image::load_from_memory_with_format(
        include_bytes!("../assets/icon-256.png"),
        image::ImageFormat::Png,
    )
    .map(|i| i.into_rgba8())
    .unwrap_or_else(|_| image::RgbaImage::new(1, 1));
    std::sync::Arc::new(egui::IconData {
        width: img.width(),
        height: img.height(),
        rgba: img.into_raw(),
    })
}

impl App {
    /// Koakuma numbers its galleries anew; old links are replaced with the new
    /// ones in the background, one request every 2 s. Closing PandEH partway just means
    /// it carries on at the next start; only when Koakuma asked to slow down (or could not be
    /// reached), or some links have no new one, does it wait until the next day.
    fn update_old_koakuma_links(&mut self) {
        const DAY_SETTING: &str = "koakuma_relink_day";
        match pandeh_lookup::schale::mend_main_links(&self.conn) {
            Ok(0) => {}
            Ok(n) => pandeh_core::log::info("lookup", format!("Koakuma: {n} galleries had an old address as their main link; it is their new one now")),
            Err(e) => pandeh_core::log::warn("lookup", format!("Koakuma: mending main links failed: {e:#}")),
        }
        let today = (pandeh_core::now_ms() / 86_400_000).to_string();
        if db::get_setting(&self.conn, DAY_SETTING).as_deref() == Some(today.as_str()) {
            return;
        }
        let Ok(old) = pandeh_lookup::schale::old_links(&self.conn) else {
            return;
        };
        if old.is_empty() {
            return;
        }
        pandeh_core::log::info(
            "lookup",
            format!(
                "Koakuma: updating {} old link(s) to its new gallery numbers",
                old.len()
            ),
        );
        let started = store::own_thread(&self.db_path, "koakuma links", move |conn| {
            static NEVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            let wait = || std::thread::sleep(std::time::Duration::from_secs(2));
            match pandeh_lookup::schale::update_old_links(
                conn,
                &pandeh_lookup::net::redirect,
                &wait,
                &NEVER,
            ) {
                Ok(r) => {
                    if r.stopped.is_some() || r.left > 0 {
                        let _ = db::set_setting(conn, DAY_SETTING, &today);
                    }
                    let mut msg = format!(
                        "Koakuma: {} link(s) updated to the new gallery numbers",
                        r.updated
                    );
                    if r.left > 0 {
                        msg.push_str(&format!("; {} had no new link (left as they were)", r.left));
                    }
                    match r.stopped {
                        Some(why) => pandeh_core::log::warn(
                            "lookup",
                            format!("{msg}; stopped: {why}. The rest are tried again tomorrow."),
                        ),
                        None => pandeh_core::log::info("lookup", msg),
                    }
                }
                Err(e) => {
                    let _ = db::set_setting(conn, DAY_SETTING, &today);
                    pandeh_core::log::warn(
                        "lookup",
                        format!("Koakuma: updating old links failed: {e:#}"),
                    );
                }
            }
        });
        if let Err(e) = started {
            pandeh_core::log::warn(
                "lookup",
                format!("Koakuma: could not start updating old links: {e:#}"),
            );
        }
    }
}

fn main() -> eframe::Result {
    let started = Instant::now();
    let args = parse_args();
    // Settings → Remove PandEH's data: this is the copy that deletes it, once the
    // instance that asked has closed. No window.
    if let Some(dir) = args.remove_data.clone() {
        remove_data_when_closed(
            &dir,
            args.remove_also.as_deref(),
            args.remove_if_empty.as_deref(),
        );
        std::process::exit(0);
    }
    // Screenshots and benchmarks set their own size and run beside the real window.
    let scripted = args.window.is_some()
        || args.screenshot.is_some()
        || args.bench_grid.is_some()
        || args.bench_reader.is_some();
    // One PandEH per data folder: started again, the running one comes forward. Before
    // the data folder moves, so a restart for the move finds the old instance by the old folder.
    let mut single = None;
    if !scripted {
        match single::claim(
            &pandeh_core::paths::data_dir(),
            if args.restarted { 30_000 } else { 0 },
        ) {
            single::Claim::First(guard) => single = Some(guard),
            single::Claim::Shown => std::process::exit(0),
        }
    }
    // A move of the data folder asked for in Settings: done now, before anything is opened.
    let moved = pandeh_core::paths::apply_pending_move();
    if let Err(e) = &moved {
        // Still waiting: the data is in two places, and opening either would start an
        // empty library. No log either, which would be written into one of them.
        if let Some(to) = pandeh_core::paths::pending_move() {
            let from = pandeh_core::paths::data_dir();
            let text = format!("Moving the data folder stopped part of the way, so PandEH has not opened. Nothing is lost: some of it is in\n{}\nand the rest in\n{}\n\nClose any program using these folders and start PandEH again: it carries on with the move.\n\n{e:#}", from.display(), to.display());
            if scripted {
                eprintln!("{text}");
            } else {
                dialogs::warn(&text);
            }
            std::process::exit(1);
        }
        if !scripted {
            dialogs::warn(&format!(
                "The data folder was not moved. It stays in\n{}\n\n{e:#}",
                pandeh_core::paths::data_dir().display()
            ));
        }
    }
    pandeh_core::log::init(&pandeh_core::paths::data_dir().join("logs"));
    pandeh_core::log::install_panic_hook();
    match &moved {
        Ok(Some(to)) => {
            pandeh_core::log::info("app", format!("Data folder moved to {}", to.display()))
        }
        Err(e) => pandeh_core::log::error(
            "app",
            format!("Moving the data folder failed (it stays where it was): {e:#}"),
        ),
        Ok(None) => {}
    }
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PandEH")
            .with_inner_size(args.window.map_or([1360.0, 900.0], |(w, h)| [w, h]))
            .with_min_inner_size([480.0, 360.0])
            .with_icon(window_icon()),
        ..Default::default()
    };
    // Where the window was last time, when that place is on a monitor connected now (not for
    // screenshots and benchmarks, which set their own size).
    if !scripted {
        let place = db::open(&pandeh_core::paths::data_dir().join("library.db"))
            .ok()
            .and_then(|conn| db::get_setting(&conn, "main_window"))
            .and_then(|s| winplace::Place::parse(&s))
            .and_then(winplace::Place::usable);
        if let Some(p) = place {
            let [x, y, w, h] = p.rect;
            options.viewport = options
                .viewport
                .with_position([x, y])
                .with_inner_size([w, h])
                .with_maximized(p.maximized);
        }
    }
    // Probing every graphics backend costs about a second at launch. Use one, and the
    // integrated GPU: this is a 2D viewer. WGPU_BACKEND / WGPU_POWER_PREF still override.
    let mut pinned = false;
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
            pinned = true;
            // PANDEH_TEST_NO_DX12 simulates a machine without DirectX 12.
            setup.instance_descriptor.backends =
                if std::env::var_os("PANDEH_TEST_NO_DX12").is_some() {
                    eframe::wgpu::Backends::empty()
                } else {
                    eframe::wgpu::Backends::DX12
                };
        }
        if std::env::var_os("WGPU_POWER_PREF").is_none() {
            setup.power_preference = eframe::wgpu::PowerPreference::LowPower;
            // Which card draws: Settings → Graphics card (PANDEH_GPU overrides it: auto,
            // integrated, dedicated, or name:<card>).
            let choice = match std::env::var("PANDEH_GPU") {
                Ok(s) => gpu::Choice::from_id(&s),
                Err(_) => gpu::saved_choice(&pandeh_core::paths::data_dir()),
            };
            setup.native_adapter_selector = Some(gpu::selector(choice, setup.power_preference));
        }
        gpu::small_blocks(setup);
    }
    let result = eframe::run_native(
        "PandEH",
        options,
        Box::new(move |cc| match App::new(cc, args, started) {
            Ok(app) => Ok(Box::new(app) as Box<dyn eframe::App>),
            Err(e) => Err(e.into()),
        }),
    );
    // No usable DirectX 12: start again letting wgpu probe Vulkan and OpenGL.
    // (The event loop cannot be created twice in one process, hence the relaunch.)
    if pinned && matches!(result, Err(eframe::Error::Wgpu(_))) {
        if let Some(guard) = single.take() {
            guard.release();
        }
        if let Ok(exe) = std::env::current_exe() {
            let status = std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .env("WGPU_BACKEND", "vulkan,gl")
                .status();
            if let Ok(status) = status {
                std::process::exit(status.code().unwrap_or(1));
            }
        }
    }
    result
}

/// Results coming back from background threads.
pub enum Event {
    List(u64, Vec<query::ListRow>),
    ScanDone(Result<scan::ScanReport, String>),
    Offline(HashSet<i64>),
    RandomPick(Option<i64>),
    TagsChanged(i64),
    /// A bulk edit finished.
    DataChanged,
    /// A change to many galleries is done: the rest of it, on the UI thread (jobs.rs).
    JobDone(Box<dyn FnOnce(&mut App, &egui::Context) + Send>),
    /// A tool finished; show this.
    Message(String),
    /// Duplicate groups, and newer versions of galleries.
    Dupes(
        Vec<pandeh_core::dupes::Group>,
        Vec<pandeh_core::versions::Version>,
    ),
    Stats(Box<pandeh_core::stats::Stats>),
    /// The holding area was checked against the copies that replaced its originals.
    HoldingChecked(Vec<pandeh_core::pack::HeldCheck>),
    QueueChanged,
    /// An upscaler install finished (with this message).
    UpscalerInstalled(String),
    /// A candidate cover requested from the review list arrived (or failed).
    /// A cover for the lookup: its address, the picture, and the file it came from.
    LookupCover(
        String,
        Option<pandeh_core::decode::Rgba>,
        Option<Arc<Vec<u8>>>,
    ),
    /// A sign-in was stored in the background (ExHentai's cookie fetched): re-read it.
    LookupSignedIn(String),
    /// Setting up from a library export finished (the setup wizard).
    SetupImported(Result<wizard::Imported, String>),
    /// E-Hentai's My Tags, read for the tag highlight importer.
    MyTags(Result<Vec<pandeh_core::styles::ImportedSet>, String>),
    /// A download finished or failed (its message).
    DownloadEnded(pandeh_lookup::download::Ended),
    /// Tell the user, if they are away (notify.rs): the lookup finished or a site stopped it.
    Ping(notify::Ping),
    /// The browser companion asks to show a gallery (its pages as thumbnails), and whether
    /// to bring the window to the front.
    OpenFromBrowser(i64, bool),
    /// Galleries deleted from the details panel or the right-click menu (with this message).
    Deleted(String),
    /// Galleries that look doubled (pages in them twice).
    Doubles(
        Vec<pandeh_core::doubles::Doubled>,
        Option<(pandeh_core::doubles::Stage, usize, usize)>,
    ),
    /// Doubled pages were removed from these galleries (with this message).
    /// (the galleries asked for, those fixed, the message)
    DoublesFixed(Vec<i64>, Vec<i64>, String),
    /// Chosen galleries checked for doubled pages: (galleries, those with copies, why the others are not).
    DoublesFocus(
        Vec<i64>,
        Vec<pandeh_core::doubles::Doubled>,
        Vec<(i64, String)>,
    ),
    /// Torrent downloads checked against their pieces: how many were linked.
    TorrentsLinked(usize),
}

pub struct RootsDialog {
    pub open: bool,
    pub name: String,
    pub path: String,
    pub inbox: bool,
    pub error: Option<String>,
    pub confirm_remove: Option<i64>,
}

pub struct App {
    pub started: Instant,
    pub args: Args,
    pub frame: u64,
    pub db_path: PathBuf,
    /// UI-thread connection: reads only.
    pub conn: Connection,
    pub worker: store::DbWorker,
    /// A change to many galleries going on (jobs.rs).
    pub(crate) long_job: jobs::Running,
    pub events_tx: mpsc::Sender<Event>,
    pub events_rx: mpsc::Receiver<Event>,

    pub roots: HashMap<i64, db::Root>,
    pub offline: HashSet<i64>,
    pub spec: query::ListSpec,
    pub ids: Vec<i64>,
    /// Layout hints for each entry of `ids` (same order), for the list views.
    pub rows: Vec<query::ListRow>,
    pub rows_version: u64,
    pub view: listview::ListStyle,
    pub list_layout: listview::Layout,
    /// Tags per gallery, for the rows on screen.
    pub gtags: HashMap<i64, Arc<Vec<pandeh_core::tags::Tag>>>,
    /// Tag highlights in effect: tag id -> color, weight, hidden.
    pub styles: HashMap<i64, pandeh_core::styles::Effective>,
    /// The `category:uncategorized` tag, for galleries without a category.
    pub uncategorized_id: Option<i64>,
    pub tagstyle: listview::TagStyleUi,
    pub list_gen: u64,
    pub cards: HashMap<i64, Arc<query::Card>>,

    pub thumbs: Arc<ThumbService>,
    pub tex: textures::TexCache,
    pub failed: HashSet<ThumbId>,

    pub tile_w: f32,
    pub selected: Option<usize>,
    pub scroll_to: Option<f32>,
    /// Tile index to bring into view (keyboard navigation).
    pub reveal: Option<usize>,
    /// Center the revealed tile rather than just bringing it on screen (back from the reader).
    pub reveal_center: bool,
    /// A gallery to select and reveal once the list being loaded arrives (it may have moved).
    pub reveal_gid: Option<i64>,
    /// The gallery to keep in sight when galleries came or went around it: its number, and
    /// its place in the list as last drawn (library::keep_in_sight).
    pub hold: Option<(i64, usize)>,
    /// The part of the library's list on screen when last drawn: its top and bottom.
    pub list_seen: (f32, f32),
    /// What the list shown was read for.
    pub listed_for: Option<(query::ListSpec, pandeh_core::meta::TitleParts)>,
    pub grid_stats: library::GridStats,
    /// Remember your place (Settings → General).
    pub place: place::PlaceUi,

    pub scan: Option<Arc<scan::ScanProgress>>,
    /// The running scan is one PandEH started by itself.
    pub scan_by_itself: bool,
    pub last_scan: Option<scan::ScanReport>,
    pub last_list_refresh: Instant,
    pub status: Option<String>,
    /// Taskbar flash, Windows notifications and the notice they leave in the status bar.
    pub notify: notify::Notify,
    pub roots_dialog: RootsDialog,
    pub bench: Option<bench::GridBench>,
    pub rbench: Option<rbench::ReaderBench>,

    pub reader: Option<reader::Reader>,
    /// Galleries put aside to read in order (not kept across starts).
    pub playlist: playlist::Playlist,
    /// Gallery groups: copies shown as one.
    pub groups: groups_ui::GroupsUi,
    pub loader: pandeh_core::pages::PageLoader,
    /// What draws, to ask how much memory it holds (Settings → Data → Memory).
    pub gpu_device: Option<eframe::wgpu::Device>,
    /// Since when nobody is reading (see maybe_release_pages).
    pages_idle: Option<Instant>,
    pub fit: pandeh_core::pages::Fit,
    pub fullscreen: bool,
    /// The reader opens in a window of its own (to move to another monitor) beside the library.
    pub reader_window: bool,
    /// Animated pages: playback speed (1.0 as written), and short frame delays played as
    /// browsers do (under 20 ms as 100 ms) rather than as written.
    pub anim_speed: f32,
    pub anim_browser_timing: bool,
    /// Where that window was last: (x, y, width, height) in points; and where it opened this
    /// time (kept as it was, so the window is not pushed back while it is moved).
    pub reader_window_rect: Option<[f32; 4]>,
    /// Where the main window is (kept on exit, and opened at again when still on a monitor).
    main_window_place: Option<winplace::Place>,
    pub reader_window_start: Option<[f32; 4]>,
    /// A gallery was just opened: bring the reader window to the front.
    pub focus_reader: bool,
    /// Pages skipped by Page Down / Page Up (Settings → Reader).
    pub skip_pages: usize,
    /// Mouse on the page: left click back and right click forward (true), or the older
    /// click zones (left or right third turns, right click goes back to the library).
    pub click_turns: bool,
    pub icon: Option<std::sync::Arc<egui::IconData>>,
    pub bindings: keys::Bindings,
    /// Reader view size and page overflow in points, from the last frame.
    pub reader_view: (egui::Vec2, egui::Vec2),
    /// Time spent in the previous `ui` call.
    pub last_ui: Duration,
    pub frame_stats: FrameStats,
    /// Small text follows the monitor (Settings → Small text: Automatic), and the monitor
    /// height in pixels it was last set for.
    pub small_text_auto: bool,
    pub small_text_for: Option<u32>,
    /// Lists' column widths and sorts (widgets::col_header), read from settings when first shown.
    pub cols: HashMap<&'static str, widgets::ColState>,
    pub filter: pandeh_core::decode::Filter,
    pub upscaler: pandeh_core::upscale::Upscaler,
    /// Decode big JPEG and WebP pages at about the size they are shown (Settings, Reader).
    pub scaled_decode: bool,
    pub upscalers_found: [bool; 4],
    /// What the shown titles include besides the title (event, circle, artist…).
    pub title_parts: pandeh_core::meta::TitleParts,
    /// The parts the full-names key switches back to from the title alone.
    pub title_parts_last: pandeh_core::meta::TitleParts,
    pub window_title: String,
    /// The upscaler program being downloaded, if any.
    pub installing: Option<pandeh_core::upscale::Upscaler>,
    pub org: organize::Organize,
    /// Whether this sitting of the open gallery has been added to its read count.
    pub counted_read: bool,
    pub counted_for: Option<i64>,
    /// Multi-selection in the grid (gallery ids) and the tile range selection started from.
    pub multi: std::collections::BTreeSet<i64>,
    pub anchor: Option<usize>,
    pub bulk: bulk::BulkUi,
    pub mode: reader::Mode,
    /// Right-to-left reading: swaps the pages of a spread and the click zones.
    pub rtl: bool,
    /// Page thumbnail strip shown in the reader.
    pub strip: bool,
    /// The page progress bar along the bottom of the reader.
    pub progress_bar: reader::ProgressBar,
    /// The page strip shows over the page only while the pointer is near the bottom.
    pub strip_hover: bool,
    /// Fullscreen on-screen display: which corner (None = off), and what it shows.
    pub osd: reader::Osd,
    /// Stop at a gallery's last page: the next one opens only on a fresh press.
    pub pause_at_end: bool,
    /// Next, previous, Random and Shuffle pass over galleries in the delete queue.
    pub skip_marked: bool,
    /// Problem reports and copied logs have labels for gallery data (names, links, folders).
    pub scrub_reports: bool,
    /// Marked for deletion while open in the reader: going back still stops there.
    pub marked_reading: HashSet<i64>,
    pub shortcuts: keys::ShortcutsUi,
    pub help: help::HelpUi,
    pub tools: tools::ToolsUi,
    pub privacy: tools::Privacy,
    /// When the slideshow next turns the page.
    pub slideshow: Option<Instant>,
    /// Roots whose pages go through the local disk page cache (network shares).
    pub cacheable: HashSet<i64>,
    /// What kind of storage each library folder is on (network share, hard disk, SSD).
    pub root_kinds: HashMap<i64, pandeh_core::platform::DriveKind>,
    pub lookup: lookup_ui::LookupUi,
    pub ai: ai_ui::AiUi,
    pub lookup_stats: lookup_stats_ui::StatsUi,
    pub jump: library::Jump,
    pub activity: activity::ActivityUi,
    pub companion: companion_ui::CompanionUi,
    pub downloads: downloads_ui::DownloadsUi,
    pub doubles: doubles_ui::DoublesUi,
    pub wizard: wizard::Wizard,
    pub whats_new: whatsnew::WhatsNew,
    pub updates: updates::Updates,
    pub newer: newer_ui::Newer,
    /// For threads that need to wake the UI.
    pub egui_ctx: Option<egui::Context>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, args: Args, started: Instant) -> Result<Self> {
        let t_new = started.elapsed();
        let ctx = cc.egui_ctx.clone();
        ctx.set_theme(egui::Theme::Dark);
        // In place of eframe's system font fallback, which it wraps (see fonts.rs).
        ctx.set_font_providers(vec![std::sync::Arc::new(fonts::Fallback::new())]);
        let data_dir = pandeh_core::paths::data_dir();
        let db_path = data_dir.join("library.db");
        let conn = db::open(&db_path)?;
        let worker = store::DbWorker::new(db_path.clone())?;
        let (events_tx, events_rx) = mpsc::channel();

        let mut spec = query::ListSpec::default();
        if let Some(s) = db::get_setting(&conn, "sort") {
            if let Some(k) = query::SortKey::ALL.iter().find(|k| k.label() == s) {
                spec.sort = *k;
            }
        }
        if let Some(s) = db::get_setting(&conn, "sort_desc") {
            spec.desc = s == "1";
        }
        spec.seed = fastrand::u64(..);
        spec.query = args.query.clone().unwrap_or_default();
        let tile_w = db::get_setting(&conn, "tile_w")
            .and_then(|s| s.parse().ok())
            .unwrap_or(200.0);

        // Show the grid straight from the index; the filesystem is reconciled afterward.
        spec.show_hidden = db::get_setting(&conn, "show_hidden").is_some_and(|s| s == "1");
        spec.show_hidden_galleries =
            db::get_setting(&conn, "show_hidden_galleries").is_some_and(|s| s == "1");
        spec.show_grouped = db::get_setting(&conn, "show_grouped").is_some_and(|s| s == "1");
        // A search asked for on the command line, or a benchmark, starts from there instead.
        let scripted =
            args.query.is_some() || args.bench_grid.is_some() || args.bench_reader.is_some();
        let place = place::saved(&conn).filter(|_| !scripted);
        if let Some(p) = &place {
            place::put_back_filters(&conn, p, &mut spec);
        }
        let rows = query::list_rows(&conn, &spec, listview::load_title_parts(&conn).0)?;
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();

        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .saturating_sub(1)
            .clamp(2, 16);
        let repaint = ctx.clone();
        let thumbs = Arc::new(ThumbService::new(
            data_dir.join("thumbs"),
            threads,
            move || repaint.request_repaint(),
        ));

        let bench = args.bench_grid.map(bench::GridBench::new);
        let rbench = args.bench_reader.map(rbench::ReaderBench::new);
        let repaint = ctx.clone();
        let loader =
            pandeh_core::pages::PageLoader::new(threads.min(8), 512 << 20, 160 << 20, move || {
                repaint.request_repaint()
            });
        let fit = pandeh_core::pages::Fit::from_id(
            &db::get_setting(&conn, "fit_mode").unwrap_or_default(),
        );
        let mut app = App {
            started,
            args,
            frame: 0,
            db_path,
            conn,
            worker,
            long_job: Default::default(),
            events_tx,
            events_rx,
            roots: HashMap::new(),
            offline: HashSet::new(),
            spec,
            ids,
            rows,
            rows_version: 0,
            view: listview::ListStyle::default(),
            list_layout: listview::Layout::default(),
            gtags: HashMap::new(),
            styles: HashMap::new(),
            uncategorized_id: None,
            tagstyle: listview::TagStyleUi::default(),
            list_gen: 0,
            cards: HashMap::new(),
            thumbs,
            tex: textures::TexCache::new(320 << 20),
            gpu_device: cc.wgpu_render_state.as_ref().map(|r| r.device.clone()),
            pages_idle: None,
            failed: HashSet::new(),
            tile_w,
            selected: None,
            scroll_to: None,
            reveal: None,
            reveal_center: false,
            reveal_gid: None,
            hold: None,
            list_seen: (0.0, 0.0),
            listed_for: None,
            grid_stats: library::GridStats::default(),
            place: Default::default(),
            scan: None,
            scan_by_itself: false,
            last_scan: None,
            last_list_refresh: Instant::now(),
            status: None,
            notify: notify::Notify::new(cc.egui_ctx.clone()),
            roots_dialog: RootsDialog {
                open: false,
                name: String::new(),
                path: String::new(),
                inbox: false,
                error: None,
                confirm_remove: None,
            },
            bench,
            rbench,
            reader: None,
            playlist: Default::default(),
            groups: Default::default(),
            loader,
            fit,
            fullscreen: false,
            reader_window: false,
            anim_speed: 1.0,
            anim_browser_timing: true,
            reader_window_rect: None,
            main_window_place: None,
            reader_window_start: None,
            focus_reader: false,
            skip_pages: 10,
            click_turns: true,
            icon: None,
            bindings: keys::Bindings::default(),
            reader_view: (egui::Vec2::ZERO, egui::Vec2::ZERO),
            last_ui: Duration::ZERO,
            frame_stats: FrameStats::new(),
            small_text_auto: true,
            small_text_for: None,
            cols: HashMap::new(),
            filter: pandeh_core::decode::Filter::Lanczos,
            upscaler: pandeh_core::upscale::Upscaler::None,
            scaled_decode: false,
            upscalers_found: [true, false, false, false],
            title_parts: pandeh_core::meta::TitleParts::NONE,
            title_parts_last: pandeh_core::meta::TitleParts::ALL,
            window_title: String::new(),
            installing: None,
            org: organize::Organize::default(),
            counted_read: false,
            counted_for: None,
            multi: Default::default(),
            anchor: None,
            bulk: bulk::BulkUi::default(),
            mode: reader::Mode::Single,
            rtl: false,
            strip: false,
            progress_bar: reader::ProgressBar::Hover,
            osd: reader::Osd::default(),
            strip_hover: false,
            pause_at_end: false,
            skip_marked: true,
            scrub_reports: true,
            marked_reading: HashSet::new(),
            shortcuts: keys::ShortcutsUi::default(),
            help: help::HelpUi::default(),
            tools: tools::ToolsUi::default(),
            privacy: tools::Privacy::default(),
            slideshow: None,
            cacheable: HashSet::new(),
            root_kinds: HashMap::new(),
            lookup: lookup_ui::LookupUi::default(),
            ai: ai_ui::AiUi::default(),
            lookup_stats: lookup_stats_ui::StatsUi::default(),
            jump: Default::default(),
            activity: Default::default(),
            companion: Default::default(),
            downloads: Default::default(),
            doubles: Default::default(),
            wizard: Default::default(),
            whats_new: Default::default(),
            updates: Default::default(),
            newer: Default::default(),
            egui_ctx: Some(ctx.clone()),
        };
        if app.bench.is_some() {
            println!(
                "startup: window+gpu ready at {:.0} ms, app state ready at {:.0} ms",
                t_new.as_secs_f32() * 1000.0,
                started.elapsed().as_secs_f32() * 1000.0
            );
        }
        app.reload_roots();
        app.load_organize();
        app.load_tools();
        app.view = listview::ListStyle::from_label(
            &db::get_setting(&app.conn, "view").unwrap_or_default(),
        );
        app.styles = pandeh_core::styles::effective(&app.conn).unwrap_or_default();
        app.uncategorized_id = pandeh_core::styles::uncategorized_id(&app.conn);
        app.filter = pandeh_core::decode::Filter::from_id(
            &db::get_setting(&app.conn, "scale_filter").unwrap_or_default(),
        );
        app.upscaler = pandeh_core::upscale::Upscaler::from_id(
            &db::get_setting(&app.conn, "upscaler").unwrap_or_default(),
        );
        app.scaled_decode = db::get_setting(&app.conn, "scaled_decode").is_some_and(|s| s == "1");
        app.find_upscalers();
        // Whatever the last session left behind (it may have been closed mid-gallery).
        app.discard_upscaled();
        (app.title_parts, app.title_parts_last) = listview::load_title_parts(&app.conn);
        app.load_lookup();
        app.load_companion();
        app.load_downloads();
        app.ai_load_enabled();
        app.load_newer();
        if app.bench.is_some() || app.rbench.is_some() || app.args.screenshot.is_some() {
            app.privacy.locked = false;
        }
        app.mode = db::get_setting(&app.conn, "mode")
            .map_or(reader::Mode::Single, |s| reader::mode_from_name(&s));
        app.rtl = db::get_setting(&app.conn, "rtl").is_some_and(|s| s == "1");
        app.strip = db::get_setting(&app.conn, "strip").is_some_and(|s| s == "1");
        app.reader_window = db::get_setting(&app.conn, "reader_window").is_some_and(|s| s == "1");
        app.anim_speed = db::get_setting(&app.conn, "anim_speed")
            .and_then(|s| s.parse().ok())
            .filter(|s: &f32| *s > 0.0)
            .unwrap_or(1.0);
        app.anim_browser_timing =
            db::get_setting(&app.conn, "anim_browser_timing").is_none_or(|s| s == "1");
        app.reader_window_rect = db::get_setting(&app.conn, "reader_window_rect").and_then(|s| {
            let v: Vec<f32> = s.split(',').filter_map(|n| n.parse().ok()).collect();
            (v.len() == 4)
                .then(|| [v[0], v[1], v[2], v[3]])
                .and_then(reader::sane_window_rect)
        });
        // Settings → Small text (or --text-bump for screenshots). Automatic (unset, or "auto")
        // follows the monitor's height each frame (see `follow_monitor_for_text`).
        let fixed = app
            .args
            .text_bump
            .or_else(|| db::get_setting(&app.conn, "text_bump").and_then(|s| s.parse().ok()));
        app.small_text_auto = fixed.is_none();
        widgets::set_text_bump(&ctx, fixed.unwrap_or(0.0));
        app.skip_pages = db::get_setting(&app.conn, "skip_pages")
            .and_then(|s| s.parse().ok())
            .filter(|n| *n >= 1)
            .unwrap_or(10);
        app.click_turns = db::get_setting(&app.conn, "click_turns").is_none_or(|s| s == "1");
        app.load_notify_settings();
        app.progress_bar = db::get_setting(&app.conn, "progress_bar")
            .map_or(reader::ProgressBar::Hover, |s| {
                reader::ProgressBar::from_id(&s)
            });
        app.osd = db::get_setting(&app.conn, "osd")
            .map(|s| reader::Osd::parse(&s))
            .unwrap_or_default();
        app.strip_hover = db::get_setting(&app.conn, "strip_hover").is_some_and(|s| s == "1");
        app.scrub_reports = db::get_setting(&app.conn, "report_scrub").is_none_or(|s| s != "0");
        app.skip_marked = db::get_setting(&app.conn, "skip_marked").is_none_or(|s| s != "0");
        app.pause_at_end = db::get_setting(&app.conn, "pause_at_end").is_some_and(|s| s == "1");
        if let Some(saved) = db::get_setting(&app.conn, "bindings") {
            app.bindings = keys::Bindings::deserialize(&saved);
        }
        keys::set_quick_jump(db::get_setting(&app.conn, "quick_jump").is_some_and(|s| s == "1"));
        app.bulk.collections = pandeh_core::collections::list(&app.conn).unwrap_or_default();
        app.bulk.rescan_minutes = db::get_setting(&app.conn, "rescan_minutes")
            .and_then(|s| s.parse().ok())
            .unwrap_or(15);
        if app.bench.is_none() && app.rbench.is_none() {
            app.watch_roots(&ctx);
        }
        // The first start on this computer, nothing set up: the setup wizard.
        if app.args.screenshot.is_none() && app.bench.is_none() && app.rbench.is_none() {
            app.maybe_open_wizard();
            let first_start = app.wizard.open;
            app.maybe_open_whats_new(first_start);
            app.start_updates();
            app.update_old_koakuma_links();
        }
        if let (Some(step), true) = (app.args.wizard, app.args.screenshot.is_some()) {
            app.open_wizard_at(step);
        }
        if let (Some(from), true) = (app.args.whats_new.clone(), app.args.screenshot.is_some()) {
            app.open_whats_new_since(&from);
        }
        app.org.search_text = app.spec.query.clone();
        if app.args.screenshot.is_some() && app.args.query.is_some() {
            app.prime_search();
        }
        app.bulk.manager_open = app.args.manager;
        if app.args.screenshot.is_some() {
            if let Some(m) = &app.args.mode {
                app.mode = reader::mode_from_name(m);
            }
            app.strip = app.args.strip;
            app.activity.open = app.args.activity;
            app.downloads.open = app.args.downloads;
            if app.args.doubles {
                app.open_dupe_checker(dupes_ui::DupeTab::Pages);
                app.doubles.confirm_all = app.args.doubles_confirm;
                if app.args.doubles_full {
                    app.doubles.full_res = Some(true);
                }
            }
            if let Some(n) = app.args.playlist {
                app.playlist.ids = app.ids.iter().take(n).copied().collect();
            }
            match app.args.run_bench.as_deref() {
                Some("grid") => app.bench = Some(bench::GridBench::in_app(8.0)),
                Some("reader") => app.rbench = Some(rbench::ReaderBench::in_app(3)),
                Some("all") => {
                    app.bench = Some(bench::GridBench::in_app(8.0));
                    app.tools.bench_queue = vec![tools::BenchKind::Reader];
                }
                _ => {}
            }
            if let Some(what) = app.args.pack_all.clone() {
                let ids = tools::packable(&app.conn, what != "unpack");
                app.pack_ids(&cc.egui_ctx, ids, what != "unpack");
            }
            if let Some(n) = app.args.delete_ask {
                let ids: Vec<i64> = app.ids.iter().take(n).copied().collect();
                app.ask_delete(ids);
            }
            if let Some(n) = app.args.doubles_check {
                let ids: Vec<i64> = app.ids.iter().take(n).copied().collect();
                app.check_doubles(ids);
            }
            if app.args.dupes {
                app.check_dupes(&ctx, None);
            }
            if app.args.dupes_view {
                app.open_dupe_checker(dupes_ui::DupeTab::Galleries);
            }
            app.lookup.open = app.args.lookup;
            app.ai.open = app.args.ai;
            app.ai.stats_open = app.args.ai_stats;
            app.ai.step = match app.args.ai_step.as_deref() {
                Some("notfound") => ai_ui::Step::NotFound,
                Some("dupes") => ai_ui::Step::Dupes,
                _ => ai_ui::Step::Review,
            };
            if let Some(name) = app.args.lookup_shelf.clone() {
                app.show_lookup_shelf(&name);
            }
            app.lookup.stats = app.args.lookup_stats;
            if let Some(b) = &app.args.bar {
                app.progress_bar = reader::ProgressBar::from_id(b);
            }
            app.shortcuts.open = app.args.keys;
            if let Some(topic) = app.args.help.clone() {
                app.open_help(&topic);
            }
            if let Some(v) = &app.args.view {
                app.view = listview::ListStyle::from_label(v);
            }
            if app.args.demo_styles {
                let set = pandeh_core::styles::create_tagset(&app.conn, "Default").unwrap_or(1);
                for (tag, color, weight) in [
                    ("language:english", "#FFFFFF", 99),
                    ("language:japanese", "#AFAFAF", 98),
                    ("parody:original", "#FFFA31", 80),
                    ("parody:moon saga", "#50E6FF", 10),
                ] {
                    let _ =
                        pandeh_core::styles::set_style(&app.conn, set, tag, color, weight, false);
                }
                app.styles = pandeh_core::styles::effective(&app.conn).unwrap_or_default();
                app.rows =
                    query::list_rows(&app.conn, &app.spec, app.title_parts).unwrap_or_default();
            }
            if app.args.full {
                app.title_parts = pandeh_core::meta::TitleParts::ALL;
                app.rows =
                    query::list_rows(&app.conn, &app.spec, app.title_parts).unwrap_or_default();
            }
            app.tagstyle.open = app.args.tagstyles;
            if let Some(id) = app.args.install.clone() {
                let u = pandeh_core::upscale::Upscaler::from_id(&id);
                if pandeh_core::upscale::find(u).is_none() {
                    app.install_upscaler(&ctx, u);
                }
            }
            if let Some(tab) = app.args.tools.clone() {
                app.tools.open = tab != "settings" && tab != "roots" && tab != "remove";
                app.roots_dialog.open = tab == "roots";
                if tab == "remove" {
                    app.tools.remove_data = Some((
                        String::new(),
                        std::sync::Arc::new(std::sync::Mutex::new(Some(123_456_789))),
                    ));
                }
                app.tools.settings_open = tab == "settings";
                if let Some(name) = app.args.settings_page.clone() {
                    app.tools.settings_page = tools::SettingsPage::LISTED
                        .into_iter()
                        .find(|(_, label)| label.eq_ignore_ascii_case(&name))
                        .map_or(tools::SettingsPage::Remove, |(p, _)| p);
                }
                app.tools.tab = match tab.as_str() {
                    "delete" => tools::Tab::Delete,
                    "undo" => tools::Tab::Undo,
                    "problems" => tools::Tab::Problems,
                    "pack" => tools::Tab::Pack,
                    "backup" => tools::Tab::Backup,
                    "stats" => tools::Tab::Stats,
                    "bench" => tools::Tab::Bench,
                    "settings" => tools::Tab::Settings,
                    "lookup" => {
                        app.lookup.enabled = true;
                        tools::Tab::Lookup
                    }
                    _ => tools::Tab::Delete,
                };
                if tab == "versions" {
                    app.tools.open = false;
                    app.find_dupes(&ctx, None);
                    app.open_dupe_checker(dupes_ui::DupeTab::Versions);
                }
            }
            if let Some(n) = app.args.mark {
                let ids: Vec<i64> = app.ids.iter().take(n).copied().collect();
                app.mark_ids(&ctx, ids);
            }
        }
        if let Some(n) = app.args.select {
            app.multi = app.ids.iter().take(n).copied().collect();
        }
        if app.args.details {
            app.org.show_details = true;
            app.selected = Some(0);
        }
        if !app.args.no_scan && !app.roots.is_empty() {
            app.scan_by_itself(&ctx);
        } else if app.rbench.is_none() {
            app.refresh_doubles();
            app.refresh_groups();
            app.load_saved_dupes();
            app.queue_background_covers(None);
        }
        app.go_to_place(place);
        Ok(app)
    }

    pub fn reload_roots(&mut self) {
        self.roots = db::list_roots(&self.conn)
            .unwrap_or_default()
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        self.follow_library_for_downloads();
        // Pages are kept in the local cache as each folder says: automatically on a network
        // share or a hard disk (slow to read many small files), not on an SSD.
        let all = std::env::var_os("PANDEH_CACHE_ALL").is_some();
        self.root_kinds = self
            .roots
            .values()
            .map(|r| {
                (
                    r.id,
                    pandeh_core::platform::drive_kind(std::path::Path::new(&r.path)),
                )
            })
            .collect();
        self.cacheable = self
            .roots
            .values()
            .filter(|r| all || r.cache.caches(self.root_kinds[&r.id]))
            .map(|r| r.id)
            .collect();
    }

    /// Re-run the list query in the background; the grid keeps showing the old list until it lands.
    pub fn refresh_list(&mut self, ctx: &egui::Context) {
        self.list_gen += 1;
        let (gen, spec, tx, ctx, full) = (
            self.list_gen,
            self.spec.clone(),
            self.events_tx.clone(),
            ctx.clone(),
            self.title_parts,
        );
        let newest = self.worker.newest_list.clone();
        newest.store(gen, Ordering::Relaxed);
        self.worker.run(move |conn| {
            // Superseded while waiting its turn: the newer request will answer.
            if newest.load(Ordering::Relaxed) != gen {
                return;
            }
            if let Ok(rows) = query::list_rows(conn, &spec, full) {
                let _ = tx.send(Event::List(gen, rows));
                ctx.request_repaint();
            }
        });
        self.last_list_refresh = Instant::now();
    }

    pub fn save_setting(&self, key: &'static str, value: String) {
        self.worker.run(move |conn| {
            let _ = db::set_setting(conn, key, &value);
        });
    }

    /// `start_scan` without being asked to: the status bar leaves it to its Background state.
    pub fn scan_by_itself(&mut self, ctx: &egui::Context) {
        if self.scan.is_none() {
            self.start_scan(ctx, false);
            self.scan_by_itself = true;
        }
    }

    /// Look through all library folders for what is new or changed.
    pub fn start_scan(&mut self, ctx: &egui::Context, force: bool) {
        if self.scan.is_none() {
            // It sees everything there is by now.
            self.bulk.forget_touched();
            self.scan_by_itself = false;
            self.run_scan(ctx, force, Vec::new());
        }
    }

    /// Take in these files, just saved by downloads, without looking at anything else. Where
    /// that can't tell what they are, the whole library is looked through after all.
    pub fn start_scan_of(&mut self, ctx: &egui::Context, files: Vec<PathBuf>) {
        if self.scan.is_none() {
            self.bulk.taking_in(&files);
            self.scan_by_itself = true;
            self.run_scan(ctx, false, files);
        }
    }

    fn run_scan(&mut self, ctx: &egui::Context, force: bool, files: Vec<PathBuf>) {
        let progress = Arc::new(scan::ScanProgress::default());
        progress.running.store(true, Ordering::Relaxed);
        self.scan = Some(progress.clone());
        let (db_path, tx, ctx) = (self.db_path.clone(), self.events_tx.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("scan".into())
            .spawn(move || {
                let what = match (files.len(), force) {
                    (0, true) => "Rescanning everything".to_string(),
                    (0, false) => "Scanning the library".to_string(),
                    (1, _) => "Taking in 1 download".to_string(),
                    (n, _) => format!("Taking in {n} downloads"),
                };
                let running = pandeh_core::log::begin("scan", what);
                let result = db::open(&db_path)
                    .and_then(|mut conn| {
                        let alone = if files.is_empty() { None } else { scan::scan_files(&conn, &files, &progress)? };
                        let report = match alone {
                            Some(report) => report,
                            None => {
                                if !files.is_empty() {
                                    running.set("Scanning the library");
                                    pandeh_core::log::info("scan", "Scanning the library: one download is not clearly a new gallery on its own");
                                }
                                scan::scan_all(&mut conn, &scan::ScanOptions { force, ..Default::default() }, &progress)?
                            }
                        };
                        // Galleries from a setup import, found by this scan.
                        match pandeh_core::export::apply_waiting(&mut conn) {
                            Ok(0) => {}
                            Ok(n) => pandeh_core::log::info("scan", format!("Brought in the imported data of {n} galleries found by this scan")),
                            Err(e) => pandeh_core::log::warn("scan", format!("Bringing in imported data failed: {e:#}")),
                        }
                        Ok(report)
                    })
                    .map_err(|e| format!("{e:#}"));
                progress.running.store(false, Ordering::Relaxed);
                let _ = tx.send(Event::ScanDone(result));
                ctx.request_repaint();
            })
            .expect("spawning scan thread");
    }

    /// Generate covers for every gallery that has none yet, at low priority; or for these
    /// alone, after the ones already waiting.
    pub fn queue_background_covers(&self, only: Option<HashSet<i64>>) {
        if only.as_ref().is_some_and(HashSet::is_empty) {
            return;
        }
        let thumbs = self.thumbs.clone();
        let roots: HashMap<i64, PathBuf> = self
            .roots
            .iter()
            .map(|(id, r)| (*id, PathBuf::from(&r.path)))
            .collect();
        let tx = self.events_tx.clone();
        self.worker.run(move |conn| {
            // Which roots can be reached right now? (Local index and thumbnails work regardless.)
            // (Not asked for a download just saved there.)
            let offline: HashSet<i64> = match &only {
                Some(_) => HashSet::new(),
                None => roots.iter().filter(|(_, p)| !p.is_dir()).map(|(id, _)| *id).collect(),
            };
            if only.is_none() {
                let _ = tx.send(Event::Offline(offline.clone()));
            }
            // One pass over the thumbnail folder instead of a probe per gallery.
            let mut have: HashSet<std::ffi::OsString> = HashSet::new();
            if let (None, Ok(shards)) = (&only, std::fs::read_dir(thumbs.dir())) {
                for shard in shards.flatten() {
                    if let Ok(files) = std::fs::read_dir(shard.path()) {
                        have.extend(files.flatten().map(|f| f.file_name()));
                    }
                }
            }
            let Ok(mut st) = conn.prepare(
                "SELECT g.id, g.cover_page, g.fingerprint, g.root_id, g.path, g.kind, p.filename, p.size_bytes, p.mtime
                 FROM galleries g JOIN pages p ON p.gallery_id=g.id AND p.idx=g.cover_page
                 WHERE g.missing=0 ORDER BY g.added_at DESC",
            ) else {
                return;
            };
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            });
            let Ok(rows) = rows else { return };
            let mut reqs = Vec::new();
            for (id, page, fingerprint, root_id, path, kind, filename, size, mtime) in rows.flatten() {
                if only.as_ref().is_some_and(|o| !o.contains(&id)) {
                    continue;
                }
                let Some(root) = roots.get(&root_id) else { continue };
                if offline.contains(&root_id) {
                    continue;
                }
                let file = pandeh_core::thumbs::thumb_path(thumbs.dir(), &fingerprint, page, size, mtime);
                if file.file_name().is_some_and(|n| have.contains(n)) || (only.is_some() && file.exists()) {
                    continue;
                }
                reqs.push(ThumbRequest {
                    id: (id, page),
                    fingerprint,
                    size,
                    mtime,
                    source: pandeh_core::io::PageSource::new(root, &path, kind, &filename),
                    order: 0,
                });
            }
            if only.is_none() {
                thumbs.clear_background();
            }
            thumbs.enqueue_background(reqs);
        });
    }

    /// The name shown for a gallery: its title with the name parts chosen in View → Title shows.
    /// A title edited by hand is shown as written.
    pub fn shown_title(&self, g: &query::GalleryRow) -> String {
        self.shown_name(&g.folder_name, &g.title, g.title_edited, &g.title_jpn)
    }

    /// The same from its parts: the folder name, the library title, whether that was edited by
    /// hand, and the site's Japanese title ("" when none).
    pub fn shown_name(
        &self,
        folder_name: &str,
        title: &str,
        edited: bool,
        title_jpn: &str,
    ) -> String {
        self.title_parts
            .shown(folder_name, title, edited, title_jpn)
    }

    /// A gallery's card, from the cache or by primary key.
    pub fn card(&mut self, id: i64) -> Option<Arc<query::Card>> {
        if let Some(c) = self.cards.get(&id) {
            return Some(c.clone());
        }
        let card = Arc::new(query::card(&self.conn, id).ok()??);
        if self.cards.len() > 4000 {
            self.cards.clear();
        }
        self.cards.insert(id, card.clone());
        Some(card)
    }

    pub fn cover_request(&self, card: &query::Card, order: u32) -> Option<ThumbRequest> {
        let cover = card.cover.as_ref()?;
        let root = self.roots.get(&card.g.root_id)?;
        Some(ThumbRequest {
            id: (card.g.id, card.g.cover_page),
            fingerprint: card.g.fingerprint.clone(),
            size: cover.size_bytes,
            mtime: cover.mtime,
            source: pandeh_core::io::PageSource::new(
                std::path::Path::new(&root.path),
                &card.g.path,
                card.g.kind,
                &cover.filename,
            ),
            order,
        })
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                Event::List(gen, rows) => {
                    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
                    if gen == self.list_gen {
                        let old_rows = std::mem::replace(&mut self.rows, rows);
                        self.rows_version += 1;
                        let old = std::mem::replace(&mut self.ids, ids);
                        self.hold_place(&old);
                        self.keep_open_listed(&old, &old_rows);
                        let was = self.selected.and_then(|i| old.get(i).map(|id| (i, *id)));
                        self.selected =
                            was.and_then(|(_, id)| self.ids.iter().position(|&x| x == id));
                        // Hidden (in the reader, say) and so gone from the list: the one after it.
                        if let Some((at, _)) = was.filter(|(_, id)| {
                            self.selected.is_none() && self.tools.hidden_ids.contains(id)
                        }) {
                            self.selected = reader::next_listed(&old, at, &self.ids);
                            self.anchor = self.selected;
                            self.reveal = self.selected;
                        }
                        // Back from the reader: the gallery it showed, wherever the new list has it.
                        // Another copy of a gallery group: the one listed for it.
                        if let Some(pos) = self.reveal_gid.take().and_then(|g| {
                            let at = |g: i64| self.ids.iter().position(|&x| x == g);
                            at(g).or_else(|| self.groups.of(g)?.ids().into_iter().find_map(at))
                        }) {
                            self.selected = Some(pos);
                            self.anchor = Some(pos);
                            self.reveal = Some(pos);
                            self.reveal_center = true;
                        }
                    }
                }
                Event::Offline(set) => self.offline = set,
                Event::RandomPick(pick) => self.random_picked(pick),
                Event::TagsChanged(gid) => {
                    self.tags_changed(gid);
                    // Its language or translator may rank it otherwise now.
                    if self.groups.of(gid).is_some() {
                        self.refresh_groups();
                        self.refresh_list(ctx);
                    }
                }
                Event::DataChanged => self.data_changed(ctx),
                Event::JobDone(done) => done(self, ctx),
                Event::Message(msg) => {
                    self.tools.busy = false;
                    self.tools.message = Some(msg);
                }
                Event::Dupes(groups, versions) => {
                    self.tools.busy = false;
                    self.tools.dupes = Some(groups);
                    self.tools.dupes_aside = Default::default();
                    self.sort_dupe_lists();
                    self.doubles.data_text.clear();
                    if std::mem::take(&mut self.args.dupes_compare) {
                        self.open_compare(ctx, 0);
                    }
                    // The pair picked before, where it is now; else the list starts at its top.
                    let at = self.tools.versions.get(self.doubles.versions_at);
                    let picked = at.map(|v| (v.older, v.newer));
                    self.tools.versions = versions;
                    self.doubles.versions_at = self
                        .tools
                        .versions
                        .iter()
                        .position(|v| Some((v.older, v.newer)) == picked)
                        .unwrap_or(usize::MAX);
                    self.sort_dupe_lists();
                    // Looked at again now, with what the search found.
                    self.doubles.auto_versions_at = None;
                    if let Some(ids) = self.doubles.go_to.take() {
                        self.go_to_undone(ctx, &ids);
                    }
                    if let Some(i) = self.args.versions_compare.take() {
                        self.open_version(ctx, i);
                    }
                }
                Event::Stats(stats) => {
                    self.tools.stats_loading = false;
                    self.tools.stats = Some(*stats);
                }
                Event::HoldingChecked(checks) => {
                    self.tools.busy = false;
                    self.tools.holding_check = Some(checks);
                    self.tools_holding_checked();
                }
                Event::QueueChanged => {
                    self.refresh_queued();
                    // Marked galleries leave the Doubled pages list and the lookup; unmarked ones come back.
                    self.refresh_doubles();
                    self.reload_lookup_shelf();
                }
                Event::UpscalerInstalled(msg) => {
                    self.installing = None;
                    self.find_upscalers();
                    self.tools.message = Some(msg.clone());
                    self.status = Some(msg);
                }
                Event::LookupCover(url, img, file) => self.lookup_cover(ctx, url, img, file),
                Event::DownloadEnded(ended) => self.download_ended(ctx, ended),
                Event::Ping(ping) => self.ping(ctx, ping),
                Event::OpenFromBrowser(id, focus) => self.open_from_browser(ctx, id, focus),
                Event::Deleted(msg) => {
                    self.status = Some(msg);
                    self.cards.clear();
                    self.refresh_queued();
                }
                Event::Doubles(rows, progress) => {
                    if self.args.doubles_pages
                        && rows
                            .iter()
                            .any(|r| r.checked == pandeh_core::doubles::Checked::Full)
                    {
                        self.args.doubles_pages = false;
                        if let Some(r) = rows.iter().find(|r| r.merged) {
                            self.doubles.selected = Some(r.gallery_id);
                            self.open_pages_view(r.gallery_id, 0);
                        }
                    }
                    self.doubles.rows = Some(rows);
                    self.doubles.progress = progress;
                }
                Event::DoublesFixed(asked, fixed, msg) => {
                    self.doubles_fixed(ctx, asked, fixed, msg)
                }
                Event::TorrentsLinked(n) => self.torrents_linked(n),
                Event::DoublesFocus(ids, rows, why) => {
                    if let Some(f) = self.doubles.focus.as_mut().filter(|f| f.ids == ids) {
                        f.rows = Some(rows);
                        f.why = why;
                    }
                }
                Event::MyTags(result) => {
                    self.tagstyle.importing = false;
                    self.tagstyle.import = Some(result);
                }
                Event::SetupImported(result) => self.setup_imported(ctx, result),
                Event::LookupSignedIn(msg) => {
                    self.lookup.has_session.clear();
                    // From the Lookup view's sidebar, no window is open to say it in.
                    if self.lookup.open && !self.tools.open && !self.tools.settings_open {
                        self.status = Some(msg);
                    } else {
                        self.tools.message = Some(msg);
                    }
                }
                Event::ScanDone(result) => {
                    self.scan = None;
                    self.cards.clear();
                    // Statistics count what the scan found.
                    self.tools.stats_stale = true;
                    self.failed.clear();
                    // Only the downloads it was for were looked at: what is done after looking
                    // through everything can wait for that.
                    let only: Option<HashSet<i64>> = result
                        .as_ref()
                        .ok()
                        .filter(|r| r.files_only)
                        .map(|r| r.new.iter().chain(&r.changed).copied().collect());
                    self.bulk.scanned(only.is_some());
                    match result {
                        Ok(report) if report.files_only => {
                            self.forget_pages(&report.changed);
                            pandeh_core::log::info(
                                "scan",
                                format!(
                                    "Downloads taken in, in {:.1} s: {} new, {} updated",
                                    report.elapsed.as_secs_f32(),
                                    report.added,
                                    report.updated
                                ),
                            );
                        }
                        Ok(report) => {
                            self.forget_pages(&report.changed);
                            let r = &report;
                            let mut line = format!(
                                "Scan done in {:.1} s: {} galleries seen, {} new, {} updated, {} moved, {} gone from disk, {} back",
                                r.elapsed.as_secs_f32(), r.galleries_seen, r.added, r.updated, r.moved, r.missing, r.restored
                            );
                            if !r.roots_offline.is_empty() {
                                line.push_str(&format!(
                                    "; offline: {}",
                                    r.roots_offline.join(", ")
                                ));
                            }
                            pandeh_core::log::info("scan", line.clone());
                            for e in r.errors.iter().take(50) {
                                pandeh_core::log::warn("scan", e.clone());
                            }
                            if !self.scan_by_itself {
                                self.status = None;
                                self.activity.say(line);
                            } else if self
                                .status
                                .as_ref()
                                .is_some_and(|s| s.starts_with("Scan failed"))
                            {
                                self.status = None;
                            }
                            self.last_scan = Some(report);
                        }
                        Err(e) => {
                            pandeh_core::log::error("scan", format!("Scan failed: {e}"));
                            self.status = Some(format!("Scan failed: {e}"));
                        }
                    }
                    self.refresh_list(ctx);
                    self.link_waiting_downloads();
                    // Copies may have been deleted or come back: version marks follow.
                    if pandeh_core::chain::recompute_all(&self.conn).is_ok_and(|n| n > 0) {
                        self.cards.clear();
                    }
                    self.link_finished_downloads();
                    if only.is_some() {
                        self.refresh_doubles();
                    } else {
                        self.doubles_after_scan();
                    }
                    self.load_saved_dupes();
                    self.ai_changed();
                    self.keep_inbox_prefetched(ctx);
                    if std::mem::take(&mut self.downloads.rescan) {
                        self.scan_by_itself(ctx);
                    }
                    self.take_in_arrived(ctx);
                    if self.rbench.is_none() {
                        self.queue_background_covers(only);
                    }
                }
            }
        }
        // While a scan runs, let new galleries appear as they are found.
        if self.scan.is_some() {
            if self.last_list_refresh.elapsed() > Duration::from_millis(1500) {
                self.cards.clear();
                self.refresh_list(ctx);
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    /// Pages stay in memory to turn back to (up to some 670 MB). Once the reader has been
    /// closed for a few minutes, or soon after the window is minimized or closed to the
    /// notification area, they are let go, but for those an open gallery is showing.
    fn maybe_release_pages(&mut self, ctx: &egui::Context) {
        const CLOSED: Duration = Duration::from_secs(3 * 60);
        const AWAY: Duration = Duration::from_secs(10);
        let away = self.notify.hidden || ctx.input(|i| i.viewport().minimized == Some(true));
        // In a window of its own the reader goes on with the library minimized.
        let reading = self.reader.is_some() && (!away || self.reader_window);
        if reading || !self.tools.free_memory {
            self.pages_idle = None;
            return;
        }
        let since = *self.pages_idle.get_or_insert_with(Instant::now);
        if self.loader.held() == 0 {
            return;
        }
        match (if away { AWAY } else { CLOSED }).checked_sub(since.elapsed()) {
            Some(left) if !left.is_zero() => ctx.request_repaint_after(left),
            _ => self.loader.release(),
        }
    }

    /// Upload finished thumbnails, a bounded number per frame.
    fn pump_thumbnails(&mut self, ctx: &egui::Context) {
        let begin = Instant::now();
        while let Ok(r) = self.thumbs.results.try_recv() {
            if let Some((w, h)) = r.orig {
                let (gid, page) = r.id;
                self.worker.run(move |conn| {
                    let _ = query::set_page_size(conn, gid, page, w, h);
                });
            }
            if r.background {
                continue;
            }
            match r.image {
                // Blurred thumbnails: a few pixels, smoothed by the GPU when drawn large.
                Some(img) if self.privacy.blur => {
                    let (w, h) = pandeh_core::decode::fit_within(img.w, img.h, 10, 10);
                    if let Ok(tiny) = pandeh_core::decode::resize(img, w, h) {
                        self.tex.insert(ctx, r.id, &tiny, self.frame);
                    }
                }
                Some(img) => self.tex.insert(ctx, r.id, &img, self.frame),
                None => {
                    self.failed.insert(r.id);
                }
            }
            if begin.elapsed() > Duration::from_millis(6) {
                ctx.request_repaint();
                break;
            }
        }
    }
}

impl eframe::App for App {
    /// Screenshots with `--press` and `--click`: the key on frame 30 (more of them every third
    /// one after), then the pointer moves there on 40, presses on 41 and lets go on 42 (frames
    /// counted from the start; the window has settled by then, and shows what the key did).
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        let press = self.args.press.as_deref();
        let nth = self.frame.checked_sub(30).filter(|n| n % 3 == 0);
        // Ctrl held for one of them is let go on the frame after it.
        if let (Some(keys), Some(n)) = (press, self.frame.checked_sub(31).filter(|n| n % 3 == 0)) {
            let before = keys.split(',').nth(n as usize / 3).unwrap_or_default();
            if before.starts_with("Ctrl+") {
                raw.events
                    .push(egui::Event::ModifiersChanged(Default::default()));
            }
        }
        if let (Some(keys), true, Some(n)) = (press, self.args.screenshot.is_some(), nth) {
            let step = keys.split(',').nth(n as usize / 3).unwrap_or_default();
            if let Some(text) = step.strip_prefix('=') {
                raw.events.push(egui::Event::Text(text.into()));
            } else if let Some(key) =
                egui::Key::from_name(step.strip_prefix("Ctrl+").unwrap_or(step))
            {
                let modifiers = if step.starts_with("Ctrl+") {
                    egui::Modifiers::CTRL | egui::Modifiers::COMMAND
                } else {
                    Default::default()
                };
                raw.events.push(egui::Event::ModifiersChanged(modifiers));
                for pressed in [true, false] {
                    raw.events.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    });
                }
            }
        }
        let Some((x, y)) = self.args.click.filter(|_| self.args.screenshot.is_some()) else {
            return;
        };
        let pos = egui::pos2(x, y);
        match self.frame {
            40 => raw.events.push(egui::Event::PointerMoved(pos)),
            41 | 42 => {
                let modifiers = egui::Modifiers {
                    shift: self.args.click_mod == "shift",
                    ctrl: self.args.click_mod == "ctrl",
                    command: self.args.click_mod == "ctrl",
                    ..Default::default()
                };
                if self.frame == 41 {
                    raw.events.push(egui::Event::ModifiersChanged(modifiers));
                }
                raw.events.push(egui::Event::PointerButton {
                    pos,
                    button: if self.args.click_mod == "right" {
                        egui::PointerButton::Secondary
                    } else {
                        egui::PointerButton::Primary
                    },
                    pressed: self.frame == 41,
                    modifiers,
                });
            }
            43 => raw
                .events
                .push(egui::Event::ModifiersChanged(Default::default())),
            _ => {}
        }
    }

    /// Closing with the reader in its own window: where that window was is kept (written
    /// now, not through the worker, which may not run again).
    fn on_exit(&mut self) {
        self.keep_place(None);
        if let (true, Some(r)) = (self.reader.is_some(), self.reader_window_rect) {
            let _ = db::set_setting(
                &self.conn,
                "reader_window_rect",
                &format!("{},{},{},{}", r[0], r[1], r[2], r[3]),
            );
        }
        // Where the main window was, for next time (screenshots and benchmarks leave it alone).
        let scripted = self.args.window.is_some()
            || self.args.screenshot.is_some()
            || self.args.bench_grid.is_some()
            || self.args.bench_reader.is_some();
        if let (false, Some(p)) = (scripted, self.main_window_place) {
            let _ = db::set_setting(&self.conn, "main_window", &p.format());
        }
    }

    /// What runs whether or not the window shows: before `ui` each frame, and on its own
    /// while the window is hidden in the notification area. Work that finished elsewhere
    /// (scans, downloads, the lookup) is taken in here, so it carries on while hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let start = Instant::now();
        self.handle_events(ctx);
        self.maybe_check_updates(ctx);
        self.maybe_read_comments(ctx);
        self.maybe_resume_lookup(ctx);
        self.maybe_end_bans(ctx);
        self.maybe_auto_delete(ctx);
        self.maybe_auto_versions(ctx);
        self.maybe_look_for_update(ctx);
        self.maybe_get_newer(ctx);
        self.say_downloads_ended(ctx);
        self.keep_place(Some(ctx));
        self.tray_logic(ctx);
        self.maybe_release_pages(ctx);
        stalled("Taking in finished work", start.elapsed());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame_start = Instant::now();
        let ctx = ui.ctx().clone();
        self.frame += 1;
        self.follow_monitor_for_text(&ctx);
        self.org.typing = ctx.memory(|m| m.focused().is_some());
        widgets::note_row_keys(&ctx);
        self.thumbs.tick();
        self.pump_thumbnails(&ctx);
        // Where the main window is (not while minimized), saved when the app closes.
        if let Some(p) = winplace::current(&ctx, self.main_window_place) {
            self.main_window_place = Some(p);
        }
        if tools::lock_screen(self, ui) {
            return;
        }

        if let Some(mut b) = self.rbench.take() {
            if b.step(self, &ctx) {
                self.rbench = Some(b);
            }
        }

        // The reader in a window of its own: the library stays here, the reader goes there.
        if self.reader.is_some() && self.reader_window {
            self.show_reader_window(&ctx);
        }
        if self.reader.is_some() && !self.reader_window {
            reader::show(self, ui);
            organize::quick_tag(self, &ctx);
            activity::window(self, &ctx);
            report::crash_window(self, &ctx);
            keys::shortcuts_window(self, &ctx);
            help::window(self, &ctx);
            updates::window(self, &ctx);
            tools::window(self, &ctx);
            tools::delete_window(self, &ctx);
            tools::undo_window(self, &ctx);
            tools::pack_choice_window(self, &ctx);
            tools::remove_data_window(self, &ctx);
            library::roots_dialog(self, &ctx);
            wizard::window(self, &ctx);
        } else {
            library::top_bar(self, ui);
            activity::status_bar(self, ui);
            activity::window(self, &ctx);
            report::crash_window(self, &ctx);
            if !self.downloads.open && !self.lookup.open && !self.doubles.open && !self.ai.open {
                if !self.org.hide_sidebar {
                    organize::sidebar(self, ui);
                }
                if self.multi.len() > 1 {
                    bulk::bulk_panel(self, ui);
                } else {
                    organize::details_panel(self, ui);
                }
            }
            bulk::tag_manager(self, &ctx);
            bulk::rename_window(self, &ctx);
            groups_ui::translator_window(self, &ctx);
            self.mytags_from_browser(&ctx);
            listview::tag_highlights(self, &ctx);
            tools::window(self, &ctx);
            tools::delete_window(self, &ctx);
            tools::undo_window(self, &ctx);
            tools::pack_choice_window(self, &ctx);
            tools::remove_data_window(self, &ctx);
            keys::shortcuts_window(self, &ctx);
            help::window(self, &ctx);
            updates::window(self, &ctx);
            self.poll_watcher(&ctx);
            library::roots_dialog(self, &ctx);
            wizard::window(self, &ctx);
            // In every view (the reader has its own keys).
            if !self.org.typing && self.bindings.pressed(&ctx, keys::Action::Undo) {
                self.undo_last(&ctx);
            }
            self.back_to_origin();
            self.escape_to_library(&ctx);
            if self.downloads.open {
                downloads_ui::view(self, ui);
            } else if self.lookup.open {
                lookup_ui::view(self, ui);
            } else if self.doubles.open {
                dupes_ui::view(self, ui);
            } else if self.ai.open {
                ai_ui::view(self, ui);
            } else {
                egui::CentralPanel::default().show(ui, |ui| {
                    if self.view == listview::ListStyle::Thumbnail || self.ids.is_empty() {
                        library::grid(self, ui);
                    } else {
                        listview::show(self, ui);
                    }
                });
            }
        }

        // Links opened anywhere this frame go to the browser chosen in Settings.
        browsers::route_links(&ctx, self.companion.link_browser.as_deref());

        if let Some(mut b) = self.bench.take() {
            if b.step(self, &ctx, frame_start) {
                self.bench = Some(b);
            }
        }
        // The window title names what is open.
        let title = match &self.reader {
            // (The reader in its own window has its own title.)
            Some(r) if !self.reader_window => format!(
                "{} — {} / {} — {} — PandEH",
                self.shown_title(&r.g),
                r.page + 1,
                r.pages.len(),
                r.location()
            ),
            _ => "PandEH".to_string(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }

        // --open without --screenshot (for measuring a live reader, e.g. with frame stats):
        // open once the list is there, without redrawing continuously as screenshots do.
        if self.args.screenshot.is_none() && self.args.open.is_some() {
            if self.ids.is_empty() && self.started.elapsed() < Duration::from_secs(10) {
                ctx.request_repaint_after(Duration::from_millis(100));
            } else if let Some(idx) = self.args.open.take() {
                self.reader_window |= self.args.reader_window;
                let ok = self.open_gallery_at(idx, reader::Start::First);
                pandeh_core::log::info(
                    "app",
                    format!(
                        "--open {idx}: {} ({} in the list)",
                        if ok { "opened" } else { "could not open" },
                        self.ids.len()
                    ),
                );
                if let Some(p) = self.args.page {
                    self.go_to_page(p);
                }
            }
        }
        if let Some(path) = self.args.screenshot.clone() {
            ctx.request_repaint();
            if self.frame == 15 && self.args.reader_window {
                self.reader_window = true;
            }
            if self.frame == 20 {
                if let Some(idx) = self.args.open {
                    self.open_gallery_at(idx, reader::Start::First);
                    if let Some(p) = self.args.page {
                        self.go_to_page(p);
                    }
                    if let Some(r) = self.reader.as_mut() {
                        r.grid = self.args.grid;
                    }
                }
            }
            // An upscaler being installed for the picture: use it as soon as it is there.
            if let (None, Some(id)) = (self.installing, self.args.install.clone()) {
                let u = pandeh_core::upscale::Upscaler::from_id(&id);
                if self.upscaler != u && pandeh_core::upscale::find(u).is_some() {
                    self.find_upscalers();
                    self.upscaler = u;
                    self.started = Instant::now();
                }
            }
            let wait = Duration::from_millis(3500) + Duration::from_secs_f32(self.args.wait);
            if self.installing.is_none() && self.frame > 90 && self.started.elapsed() > wait {
                self.args.screenshot = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |img| {
                        let _ = image::save_buffer(
                            &path,
                            img.as_raw(),
                            img.size[0] as u32,
                            img.size[1] as u32,
                            image::ExtendedColorType::Rgba8,
                        );
                        std::process::exit(0);
                    }),
                ));
            }
        }
        self.last_ui = frame_start.elapsed();
        self.frame_stats.count(&ctx, self.last_ui);
        stalled("Drawing the window", self.last_ui);
    }
}

/// A frame that kept the window from answering for a second or more goes in the
/// activity log, so a hang can be traced to what it happened during.
fn stalled(what: &str, took: Duration) {
    if took >= Duration::from_secs(1) {
        let running: Vec<String> = pandeh_core::log::running()
            .into_iter()
            .map(|r| r.1)
            .collect();
        let during = if running.is_empty() {
            String::new()
        } else {
            format!(" while running: {}", running.join(", "))
        };
        pandeh_core::log::warn(
            "ui",
            format!(
                "{what} kept the window from answering for {:.1} s{during}",
                took.as_secs_f64()
            ),
        );
    }
}

/// Monitors this many pixels tall or more get the larger small text (Settings → Small text:
/// Automatic): on 1440p and up the 9 pt text is hard to read; below it reads fine.
const LARGE_MONITOR_PX: u32 = 1440;

impl App {
    /// Small text on Automatic: +2 on a large monitor, normal otherwise, set again whenever
    /// the window's monitor changes (dragged to another one, say).
    pub fn follow_monitor_for_text(&mut self, ctx: &egui::Context) {
        if !self.small_text_auto {
            return;
        }
        let Some(height) = ctx.input(|i| {
            i.viewport()
                .monitor_size
                .map(|s| (s.y * i.pixels_per_point).round() as u32)
        }) else {
            return;
        };
        if self.small_text_for != Some(height) {
            self.small_text_for = Some(height);
            widgets::set_text_bump(ctx, if height >= LARGE_MONITOR_PX { 2.0 } else { 0.0 });
        }
    }

    /// A list's headings (widgets::col_header), with its widths and sort kept in settings
    /// as "cols:<id>". Returns the columns' places, and whether the sort changed.
    pub fn list_header(
        &mut self,
        ui: &mut egui::Ui,
        id: &'static str,
        cols: &[widgets::Col],
    ) -> (Vec<(f32, f32)>, Option<(usize, bool)>) {
        if !self.cols.contains_key(id) {
            let saved = db::get_setting(&self.conn, &format!("cols:{id}"))
                .map(|s| widgets::ColState::parse(&s))
                .unwrap_or_default();
            self.cols.insert(id, saved);
        }
        let st = self.cols.get_mut(id).expect("just inserted");
        let (places, changed) = widgets::col_header(ui, id, cols, st);
        let sort = st.sort;
        if changed {
            let value = st.to_setting();
            let key = format!("cols:{id}");
            self.worker.run(move |conn| {
                let _ = db::set_setting(conn, &key, &value);
            });
        }
        (places, sort)
    }

    /// A list's column state, taken out for a list drawn where the app is borrowed
    /// otherwise: draw it with widgets::col_header, then give it back with put_cols.
    pub fn take_cols(&mut self, id: &'static str) -> widgets::ColState {
        self.cols.remove(id).unwrap_or_else(|| {
            db::get_setting(&self.conn, &format!("cols:{id}"))
                .map(|s| widgets::ColState::parse(&s))
                .unwrap_or_default()
        })
    }

    /// Give back what take_cols took, saved when `changed`.
    pub fn put_cols(&mut self, id: &'static str, st: widgets::ColState, changed: bool) {
        if changed {
            let (value, key) = (st.to_setting(), format!("cols:{id}"));
            self.worker.run(move |conn| {
                let _ = db::set_setting(conn, &key, &value);
            });
        }
        self.cols.insert(id, st);
    }

    /// Settings → Small text: `None` for Automatic, or a fixed step.
    pub fn set_small_text(&mut self, ctx: &egui::Context, step: Option<f32>) {
        self.small_text_auto = step.is_none();
        self.small_text_for = None;
        match step {
            Some(b) => {
                widgets::set_text_bump(ctx, b);
                self.save_setting("text_bump", b.to_string());
            }
            None => self.save_setting("text_bump", "auto".into()),
        }
        self.follow_monitor_for_text(ctx);
    }
}

/// With PANDEH_FRAME_STATS set: every 5 seconds, log how many frames were drawn, the
/// time spent building them, and which lines asked for them. For finding what keeps the
/// window redrawing when nothing seems to happen.
#[derive(Default)]
pub struct FrameStats {
    on: bool,
    since: Option<Instant>,
    frames: u32,
    busy: Duration,
    causes: HashMap<String, u32>,
}

impl FrameStats {
    fn new() -> Self {
        FrameStats {
            on: std::env::var_os("PANDEH_FRAME_STATS").is_some(),
            ..Default::default()
        }
    }

    fn count(&mut self, ctx: &egui::Context, spent: Duration) {
        if !self.on {
            return;
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        self.frames += 1;
        self.busy += spent;
        for c in ctx.repaint_causes() {
            let file = c.file.rsplit(['/', '\\']).next().unwrap_or(c.file);
            *self.causes.entry(format!("{file}:{}", c.line)).or_default() += 1;
        }
        let secs = since.elapsed().as_secs_f32();
        if secs >= 5.0 {
            let mut top: Vec<(String, u32)> =
                std::mem::take(&mut self.causes).into_iter().collect();
            top.sort_by_key(|e| std::cmp::Reverse(e.1));
            let causes: Vec<String> = top
                .iter()
                .take(6)
                .map(|(k, n)| format!("{k} ×{n}"))
                .collect();
            pandeh_core::log::info(
                "perf",
                format!(
                    "{:.1} frames/s, {:.1} ms each to build; asked for by {}",
                    self.frames as f32 / secs,
                    self.busy.as_secs_f32() * 1000.0 / self.frames.max(1) as f32,
                    if causes.is_empty() {
                        "input only".into()
                    } else {
                        causes.join(", ")
                    }
                ),
            );
            self.since = Some(Instant::now());
            self.frames = 0;
            self.busy = Duration::ZERO;
        }
    }
}

/// Delete PandEH's data folder (once the instance using it has let go of it: tried
/// again for up to a minute), then the note of where it was, and the standard folder if
/// nothing is left in it. Only a folder that holds PandEH's database is removed.
fn remove_data_when_closed(
    dir: &std::path::Path,
    also: Option<&std::path::Path>,
    if_empty: Option<&std::path::Path>,
) {
    if dir.parent().is_none() || !dir.join("library.db").exists() {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::fs::remove_dir_all(dir).is_err() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
    }
    if let Some(f) = also {
        let _ = std::fs::remove_file(f);
    }
    if let Some(d) = if_empty {
        // remove_dir removes only an empty folder.
        let _ = std::fs::remove_dir(d);
    }
}
