//! The Tools window (duplicates, delete queue, problems, pack/unpack,
//! backup and export, statistics, settings) plus privacy and the slideshow.
//! Anything that changes library files happens only after an explicit
//! confirmation that says what will happen.

use crate::find;
use crate::widgets::galleries;
use crate::{App, Event};
use eframe::egui::{self, Color32, Key};
use pandeh_core::pagecache::{self, Prefetch};
use pandeh_core::trash::{DeleteMode, Queued};
use pandeh_core::{db, dupes, export, pack, problems, stats, trash};
use pandeh_lookup::newer::Way;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// How hidden galleries are drawn where they are shown all the same.
pub const HIDDEN_OPACITY: f32 = 0.4;

const WARN: Color32 = Color32::from_rgb(240, 120, 100);

/// The pages of the Settings window, listed down its left side.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum SettingsPage {
    #[default]
    General,
    Library,
    Reader,
    Browser,
    Downloads,
    Lookup,
    DupeChecker,
    Tools,
    Data,
    Shortcuts,
    /// Remove PandEH's data: set apart at the bottom of the list.
    Remove,
}

impl SettingsPage {
    pub const LISTED: [(SettingsPage, &'static str); 10] = [
        (SettingsPage::General, "General"),
        (SettingsPage::Library, "Library"),
        (SettingsPage::Reader, "Reader"),
        (SettingsPage::Browser, "Browser"),
        (SettingsPage::Downloads, "Downloads"),
        (SettingsPage::Lookup, "Lookup"),
        (SettingsPage::DupeChecker, "Dupe Checker"),
        (SettingsPage::Tools, "Tools"),
        (SettingsPage::Data, "Data"),
        (SettingsPage::Shortcuts, "Shortcuts"),
    ];
}

/// One Settings page.
fn settings_page(app: &mut App, ui: &mut egui::Ui, page: SettingsPage) {
    match page {
        SettingsPage::General => general_settings(app, ui),
        SettingsPage::Library => {
            if ui
                .button("Library folders")
                .on_hover_text("Add, move or remove the folders that hold your galleries")
                .clicked()
            {
                app.roots_dialog.open = true;
            }
            ui.add_space(4.0);
            library_settings(app, ui);
            crate::groups_ui::settings(app, ui);
        }
        SettingsPage::Reader => reader_settings(app, ui),
        SettingsPage::Browser => crate::companion_ui::settings(app, ui),
        SettingsPage::Downloads => crate::downloads_ui::settings_body(app, ui, true),
        SettingsPage::Lookup => crate::lookup_ui::tab(app, ui),
        SettingsPage::DupeChecker => crate::dupes_ui::settings(app, ui),
        SettingsPage::Tools => tools_settings(app, ui),
        SettingsPage::Data => {
            data_settings(app, ui);
            ui.separator();
            if ui
                .button("Activity log")
                .on_hover_text(
                    "What the program is doing and has done, live; also written to a log file",
                )
                .clicked()
            {
                app.activity.open = true;
            }
        }
        SettingsPage::Shortcuts => crate::keys::shortcuts_contents(app, ui),
        SettingsPage::Remove => remove_data_settings(app, ui),
    }
}

/// What packing a folder makes (Tools → Pack / unpack).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum PackFormat {
    /// As the gallery's own site gives archives: .zip from E-Hentai, ExHentai, chaika and
    /// HentaiNexus, .cbz from Koakuma; .cbz when it is linked to none.
    #[default]
    Site,
    Cbz,
    Zip,
}

impl PackFormat {
    pub const ALL: [PackFormat; 3] = [PackFormat::Site, PackFormat::Cbz, PackFormat::Zip];

    pub fn id(self) -> &'static str {
        match self {
            PackFormat::Site => "site",
            PackFormat::Cbz => "cbz",
            PackFormat::Zip => "zip",
        }
    }

    pub fn from_id(s: &str) -> PackFormat {
        PackFormat::ALL
            .into_iter()
            .find(|f| f.id() == s)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            PackFormat::Site => "Like the gallery's site (.zip from E-Hentai, .cbz otherwise)",
            PackFormat::Cbz => ".cbz",
            PackFormat::Zip => ".zip",
        }
    }

    /// The extension for one gallery: its main site (the one whose tags it has, else its
    /// first link) decides for Site.
    pub fn ext_for(
        self,
        conn: &pandeh_core::rusqlite::Connection,
        gallery_id: i64,
    ) -> &'static str {
        match self {
            PackFormat::Cbz => "cbz",
            PackFormat::Zip => "zip",
            PackFormat::Site => {
                let site: String = conn
                    .query_row(
                        "SELECT COALESCE(NULLIF(g.meta_site, ''), (SELECT s.site FROM gallery_sources s WHERE s.gallery_id=g.id ORDER BY s.added_at LIMIT 1), '')
                           FROM galleries g WHERE g.id=?1",
                        [gallery_id],
                        |r| r.get(0),
                    )
                    .unwrap_or_default();
                match site.as_str() {
                    "e-hentai" | "exhentai" | "pandachaika" | "hentainexus" => "zip",
                    _ => "cbz",
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Delete,
    /// Dupe Checker decisions, to take back (pandeh_core::history).
    Undo,
    Problems,
    Pack,
    Backup,
    Stats,
    Settings,
    Lookup,
    Bench,
}

/// The tools down the left of the Tools window, in the workflow's order first: lookup
/// settings, the delete queue, undo.
pub const TABS: [(Tab, &str); 8] = [
    (Tab::Lookup, "Online lookup"),
    (Tab::Delete, "Delete queue"),
    (Tab::Undo, "Undo"),
    (Tab::Problems, "Problems"),
    (Tab::Pack, "Pack / unpack"),
    (Tab::Backup, "Backup & export"),
    (Tab::Stats, "Statistics"),
    (Tab::Bench, "Benchmark"),
];

#[derive(Default)]
pub struct ToolsUi {
    /// The search boxes over the pages of Settings and Tools.
    pub find: crate::find::Find,
    pub open: bool,
    pub tab: Tab,
    pub message: Option<String>,
    pub busy: bool,
    /// Asks the running job to stop (only jobs that look at it: `can_stop`).
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
    pub can_stop: bool,
    /// What Stop does, for its hover text.
    stop_tip: &'static str,

    pub dupes: Option<Vec<dupes::Group>>,
    /// How many galleries the last duplicate search was for (None: the whole library).
    pub dupes_scope: Option<usize>,
    /// Newer versions found with the duplicates.
    pub versions: Vec<pandeh_core::versions::Version>,
    /// Find newer versions also matches pages by content (renamed files); None until read.
    pub match_content: Option<bool>,
    /// Tools → Undo: how many changes are kept; None until read.
    pub undo_keep: Option<usize>,
    /// Tools → Undo: the picked changes, and where a Shift+click range starts.
    pub undo_picked: HashSet<i64>,
    pub undo_anchor: Option<i64>,
    /// Tools → Problems: galleries found with their pages out of order.
    pub wrong_order: Option<Vec<i64>>,
    queue: Option<Vec<Queued>>,
    /// Galleries marked for deletion (badge on tiles).
    pub queued_ids: HashSet<i64>,
    /// Galleries the user hid (internal:hidden): grayed out where they are shown at all.
    pub hidden_ids: HashSet<i64>,
    /// Galleries the user turned updates off for (internal:updates off).
    pub updates_off: HashSet<i64>,
    /// Galleries whose newer versions the user wants as an archive, or image by image,
    /// whatever Settings say (internal:update by archive, internal:update by images).
    pub update_ways: HashMap<i64, Way>,
    /// Dupe Checker → Show hidden, until PandEH is closed.
    pub dupes_show_hidden: bool,
    /// What hidden galleries took out of the Dupe Checker's lists, whole, to put back when
    /// they are shown again.
    pub dupes_aside: (Vec<dupes::Group>, Vec<pandeh_core::versions::Version>),
    /// The Dupe Checker's markers per gallery (in the library): (frame last looked at, what
    /// they were built from, the markers), rebuilt when the Dupe Checker's lists change.
    pub dupe_marks: (
        u64,
        u64,
        std::collections::HashMap<i64, Vec<crate::organize::Mark>>,
    ),
    /// Galleries asked to be deleted now, waiting for the confirmation.
    delete_now: Option<DeleteAsk>,
    /// A change the Undo key would take back, asked about first.
    undo_ask: Option<pandeh_core::history::Last>,
    /// A wrongly named file asked to be deleted (Problems), waiting for the confirmation.
    delete_file: Option<problems::Problem>,
    pub share_trash_folder: bool,
    /// Delete queue: delete what has waited longer than `auto_delete_days` (off unless set),
    /// next looked at then.
    pub auto_delete: bool,
    pub auto_delete_days: u64,
    pub next_auto_delete: Option<std::time::Instant>,
    problems: Option<Vec<problems::Problem>>,
    /// Show only these galleries' problems (after checking a selection).
    problems_scope: Option<HashSet<i64>>,
    /// Problems: the picked rows (gallery, page, kind), and where a Shift+click range starts.
    problems_picked: HashSet<(i64, i64, String)>,
    problems_anchor: Option<(i64, i64, String)>,
    holding: Option<Vec<(PathBuf, u64)>>,
    /// The last check of the held originals against their copies.
    pub holding_check: Option<Vec<pack::HeldCheck>>,
    holding_checking: bool,
    /// The holding area is being listed: which listing (an older one's answer is dropped).
    holding_listing: Option<u64>,
    holding_listed: u64,
    confirm_holding: bool,
    confirm_pack_all: bool,
    pub stats: Option<stats::Stats>,
    /// Statistics: being counted (the page shows the last count meanwhile), and out of date.
    pub stats_loading: bool,
    pub stats_stale: bool,
    pub stats_at: Option<std::time::Instant>,
    export_cbz: bool,

    pub prefetch: Arc<Prefetch>,
    pub cache_gb: u64,
    /// Let go of the pages read once the reader has been closed for a while.
    pub free_memory: bool,
    /// Keep the inbox's newest galleries in the page cache, prefetched after every scan.
    pub prefetch_inbox: bool,
    /// What the last such prefetch took: (inbox galleries, their size, how many fit).
    pub inbox_fit: Option<(usize, u64, usize)>,
    /// "Remove PandEH's data" open: what was typed to confirm, and the data folder's size once measured.
    pub remove_data: Option<(String, Arc<std::sync::Mutex<Option<u64>>>)>,
    pub settings_open: bool,
    /// Move a gallery from an inbox folder to a library folder once it is finished; where to (0 = the first library folder).
    pub move_finished: bool,
    pub move_dest: i64,
    /// Galleries left behind while reading on; looked at when the reader closes.
    pub move_pending: Vec<i64>,
    /// Upscaled pages: how long they are kept, the size limit in MB, and whether only the page on screen is upscaled.
    pub upscale_keep: String,
    pub upscale_mb: u64,
    pub upscale_visible_only: bool,
    /// Seconds an upscaler may spend on one page (0 = no limit).
    pub upscale_timeout: u64,
    /// Noise reduction (0 off .. 3 strong) and the extra-quality (TTA) mode.
    pub upscale_denoise: u8,
    pub upscale_tta: bool,
    /// Settings → Library: sizes are not compared with the site (a library of scraped images).
    pub ignore_sizes: bool,
    pub backup_days: i64,
    /// The folder chosen for automatic backups; empty: in the data folder.
    pub backup_dir: String,
    pub slideshow_secs: f32,
    /// The Settings window's page shown.
    pub settings_page: SettingsPage,
    /// What packing makes: .cbz, .zip, or as the gallery's site gives archives.
    pub pack_format: PackFormat,
    /// A selection of both folders and archives, waiting for "pack, unpack or both".
    pub pack_choice: Option<Vec<i64>>,
    /// Tools → Benchmark: each section's last report (Markdown), read from the data folder
    /// when first shown, so running one section keeps the other's.
    pub bench_reports: Option<[Option<String>; 2]>,
    /// Sections still to run after the current one ("Run all").
    pub bench_queue: Vec<BenchKind>,
    /// Settings → Graphics card, as saved (used from the next start).
    pub gpu: crate::gpu::Choice,
    new_password: String,
}

#[derive(Default)]
pub struct Privacy {
    /// The launch password must be entered before anything is shown.
    pub locked: bool,
    /// Panic key pressed: the window is minimized and shows nothing.
    pub hidden: bool,
    pub blur: bool,
    /// salt:hash, when a launch password is set.
    pub password: Option<String>,
    entry: String,
    wrong: bool,
}

fn hash_password(salt: &str, password: &str) -> String {
    blake3::hash(format!("{salt}:{password}").as_bytes())
        .to_hex()
        .to_string()
}

/// The choices of How to update: the way, its internal tag, its label.
const UPDATE_WAYS: [(Option<Way>, Option<&str>, &str); 3] = [
    (None, None, "As in Settings"),
    (
        Some(Way::Archive),
        Some(pandeh_core::internal::UPDATE_BY_ARCHIVE),
        "Archive",
    ),
    (
        Some(Way::Images),
        Some(pandeh_core::internal::UPDATE_BY_IMAGES),
        "Image by image",
    ),
];

/// Hover text of How to update, wherever it is.
pub const UPDATE_WAY_TIP: &str = "How newer versions are downloaded where that happens by itself (Settings → Downloads), within the limits set there: the archive, or only the pages your copy doesn't have. The newer version keeps the choice. internal:update_by_images and internal:update_by_archive in the search list them";

/// Hover text of Turn off updates, wherever it is.
pub const UPDATES_TIP: &str = "With updates off, a newer version on the site isn't pointed out or downloaded by itself, and none takes this copy's place unless you say so. Tools → Undo takes it back; internal:updates_off in the search lists them";

impl App {
    pub fn load_tools(&mut self) {
        let get = |k: &str| db::get_setting(&self.conn, k);
        self.tools.share_trash_folder = get("share_trash_folder").is_some_and(|s| s == "1");
        self.tools.auto_delete = get("delete_queue_auto").is_some_and(|s| s == "1");
        self.tools.auto_delete_days = get("delete_queue_days")
            .and_then(|s| s.parse().ok())
            .unwrap_or(30)
            .clamp(1, 365);
        self.tools.free_memory = get("free_memory").is_none_or(|s| s == "1");
        self.tools.cache_gb = get("cache_gb").and_then(|s| s.parse().ok()).unwrap_or(20);
        self.tools.prefetch_inbox = get("prefetch_inbox").is_some_and(|s| s == "1");
        self.tools.move_finished = get("move_finished").is_some_and(|s| s == "1");
        self.tools.move_dest = get("move_dest").and_then(|s| s.parse().ok()).unwrap_or(0);
        self.tools.upscale_keep = get("upscale_keep").unwrap_or_default();
        self.tools.upscale_mb = get("upscale_mb")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1024);
        self.tools.upscale_visible_only = get("upscale_visible_only").is_some_and(|s| s == "1");
        pandeh_core::upscale::set_policy(
            pandeh_core::upscale::Keep::from_id(&self.tools.upscale_keep),
            self.tools.upscale_mb << 20,
        );
        self.tools.upscale_timeout = get("upscale_timeout")
            .and_then(|s| s.parse().ok())
            .unwrap_or(pandeh_core::upscale::DEFAULT_TIMEOUT_SECS);
        pandeh_core::upscale::set_timeout(self.tools.upscale_timeout);
        self.tools.upscale_denoise = get("upscale_denoise")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1)
            .min(3);
        self.tools.upscale_tta = get("upscale_tta").is_some_and(|s| s == "1");
        self.tools.ignore_sizes = get(pandeh_core::status::IGNORE_SIZES).is_some_and(|s| s == "1");
        pandeh_core::upscale::set_quality(self.tools.upscale_denoise, self.tools.upscale_tta);
        self.tools.backup_days = get("backup_days").and_then(|s| s.parse().ok()).unwrap_or(7);
        self.tools.backup_dir = get("backup_dir").unwrap_or_default();
        self.tools.slideshow_secs = get("slideshow_secs")
            .and_then(|s| s.parse().ok())
            .unwrap_or(5.0);
        self.tools.gpu = get("gpu").map_or(crate::gpu::Choice::Auto, |s| {
            crate::gpu::Choice::from_id(&s)
        });
        self.tools.pack_format =
            get("pack_format").map_or(PackFormat::Site, |s| PackFormat::from_id(&s));
        self.privacy.blur = get("blur").is_some_and(|s| s == "1");
        self.privacy.password = get("password").filter(|s| s.contains(':'));
        self.privacy.locked = self.privacy.password.is_some();
        self.refresh_queued();
        pagecache::init(
            pandeh_core::paths::data_dir().join("pages"),
            self.tools.cache_gb << 30,
        );

        // Housekeeping off the UI thread: scheduled backup and purging old share trash. The
        // backup on its own: its folder may be on a slow share.
        let (days, dir) = (self.tools.backup_days, self.tools.backup_dir.clone());
        if days > 0 {
            let started = crate::store::own_thread(&self.db_path, "backup", move |conn| {
                match back_up(conn, &dir, days) {
                    (Some(said), true) => pandeh_core::log::warn("app", said),
                    (Some(said), false) => pandeh_core::log::info("app", said),
                    (None, _) => {}
                }
            });
            if let Err(e) = started {
                pandeh_core::log::warn("app", format!("The backup could not be made: {e:#}"));
            }
        }
        let roots = self.root_paths();
        self.worker.run(move |_| {
            for root in roots.values() {
                trash::purge_trash(root);
            }
        });
    }

    /// Keep automatic backups in `dir` from now on (empty: in the data folder), and make one
    /// there now, so that a folder that can't be written shows at once.
    fn set_backup_dir(&mut self, ctx: &egui::Context, dir: String) {
        let before = backup_folder(&self.tools.backup_dir);
        self.save_setting("backup_dir", dir.clone());
        self.tools.backup_dir = dir.clone();
        let days = self.tools.backup_days;
        if days <= 0 {
            return;
        }
        self.tool_job(ctx, "Backing up the library", move |conn| {
            let mut said = back_up(conn, &dir, days).0.unwrap_or_else(|| {
                format!(
                    "Backups are kept in {} from now on; the latest there is recent.",
                    backup_folder(&dir).display()
                )
            });
            if std::fs::read_dir(&before).is_ok_and(|mut d| d.next().is_some()) {
                said += &format!("\nThose made before stay in {}", before.display());
            }
            said
        });
    }

    pub fn root_paths(&self) -> HashMap<i64, PathBuf> {
        self.roots
            .iter()
            .map(|(id, r)| (*id, PathBuf::from(&r.path)))
            .collect()
    }

    /// The library folder finished inbox galleries are moved to.
    pub fn move_dest(&self) -> Option<i64> {
        let mut libs: Vec<i64> = self
            .roots
            .values()
            .filter(|r| r.role == db::RootRole::Library)
            .map(|r| r.id)
            .collect();
        libs.sort();
        libs.iter()
            .copied()
            .find(|id| *id == self.tools.move_dest)
            .or(libs.first().copied())
    }

    /// After reading: move this gallery out of the inbox, if that is switched on and it is finished.
    pub fn move_if_finished(&mut self, ctx: &egui::Context, gid: i64) {
        if !self.tools.move_finished {
            return;
        }
        let Some(card) = self.card(gid) else { return };
        let in_inbox = self
            .roots
            .get(&card.g.root_id)
            .is_some_and(|r| r.role == db::RootRole::Inbox);
        if card.g.finished && in_inbox {
            self.move_to_library(ctx, vec![gid], false);
        }
    }

    /// Move galleries from the inbox to the library folder, in the background.
    pub fn move_to_library(&mut self, ctx: &egui::Context, ids: Vec<i64>, report: bool) {
        let Some(dest) = self.move_dest() else {
            self.tools.message = Some("There is no library folder to move to.".into());
            return;
        };
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let mut moved = 0;
            let mut errors = Vec::new();
            // Where each was, to move it back (Tools → Undo).
            let mut back = Vec::new();
            let mut done = Vec::new();
            // Older versions renamed aside to make way, and those of them queued for deletion now.
            let mut aside = Vec::new();
            let mut unqueue = Vec::new();
            for id in ids {
                let from: Option<(i64, String)> = conn
                    .query_row(
                        "SELECT root_id, path FROM galleries WHERE id=?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .ok();
                match pandeh_core::inbox::move_out_of_inbox(conn, id, dest) {
                    Ok(m) => {
                        moved += 1;
                        done.push(id);
                        // Undone in this order: the new copy out of the way, then the old one back.
                        if let Some((root, rel)) = from {
                            back.push(serde_json::json!([id, root, rel]));
                        }
                        if let Some((old, name, queued)) = m.set_aside {
                            back.push(serde_json::json!([old, dest, name]));
                            aside.push(old);
                            if queued {
                                unqueue.push(old);
                            }
                        }
                    }
                    Err(e) => errors.push(format!("{e:#}")),
                }
            }
            if !done.is_empty() {
                let mut summary = format!(
                    "Moved to the library: {}",
                    pandeh_core::history::what(conn, &done)
                );
                if !aside.is_empty() {
                    summary.push_str(&format!(
                        " (older version set aside for deletion: {})",
                        pandeh_core::history::what(conn, &aside)
                    ));
                }
                let all: Vec<i64> = done.iter().chain(&aside).copied().collect();
                let _ = pandeh_core::history::record_files(
                    conn,
                    &summary,
                    &all,
                    serde_json::json!([]),
                    serde_json::json!({ "move": back, "unqueue": unqueue }),
                );
            }
            if !aside.is_empty() {
                let _ = tx.send(Event::QueueChanged);
            }
            let _ = tx.send(Event::DataChanged);
            if report || !errors.is_empty() {
                let mut msg = format!("Moved {moved} to the library.");
                if let Some(first) = errors.first() {
                    msg.push_str(&format!(" {} not moved: {first}", errors.len()));
                }
                let _ = tx.send(Event::Message(msg));
            }
            ctx.request_repaint();
        });
    }

    /// Put a gallery in the delete queue as part of a larger change kept for undo (Use the
    /// newer one): not recorded on its own, as undoing that change takes it off again.
    pub fn queue_as_part(&mut self, gid: i64, why: &str) {
        let _ = trash::queue_because(&self.conn, gid, why);
        self.tools.queued_ids.insert(gid);
        self.tools.queue = None;
    }

    pub fn refresh_queued(&mut self) {
        self.tools.queue = None;
        self.tools.queued_ids = trash::queued(&self.conn)
            .map(|q| q.into_iter().map(|q| q.gallery_id).collect())
            .unwrap_or_default();
        let hidden = pandeh_core::internal::hidden(&self.conn).unwrap_or_default();
        let back = !self.tools.hidden_ids.is_subset(&hidden);
        self.tools.hidden_ids = hidden;
        self.tools.updates_off = pandeh_core::internal::updates_off(&self.conn).unwrap_or_default();
        self.tools.update_ways = UPDATE_WAYS
            .iter()
            .filter_map(|(way, mark, _)| Some((way, (*mark)?)))
            .flat_map(|(way, mark)| {
                let ids = pandeh_core::internal::marked(&self.conn, mark).unwrap_or_default();
                ids.into_iter().filter_map(|id| Some((id, (*way)?)))
            })
            .collect();
        if back {
            self.unhide_in_dupes();
        }
    }

    /// The menu entry for `ids`: its label, and whether it turns updates on.
    pub fn updates_label(&self, ids: &[i64]) -> (&'static str, bool) {
        let on = !ids.is_empty() && ids.iter().all(|id| self.tools.updates_off.contains(id));
        (
            if on {
                "Turn on updates"
            } else {
                "Turn off updates"
            },
            on,
        )
    }

    /// How to update, for `ids`: None when they are not all set the same.
    pub fn update_way(&self, ids: &[i64]) -> Option<Option<Way>> {
        let of = |id: &i64| self.tools.update_ways.get(id).copied();
        let first = of(ids.first()?);
        ids.iter().all(|id| of(id) == first).then_some(first)
    }

    /// The choices of How to update, in a menu: what was picked.
    pub fn update_way_menu(&self, ui: &mut egui::Ui, ids: &[i64]) -> Option<Option<Way>> {
        let now = self.update_way(ids);
        let mut picked = None;
        for (way, _, label) in UPDATE_WAYS {
            if ui.radio(now == Some(way), label).clicked() {
                picked = Some(way);
                ui.close();
            }
        }
        picked
    }

    /// Hide the current gallery or the selection, or show it again when all of it is hidden.
    pub fn toggle_hidden(&mut self, ctx: &egui::Context) {
        let ids = self.targets();
        let hide = !ids.iter().all(|id| self.tools.hidden_ids.contains(id));
        self.hide_ids(ctx, ids, hide);
    }

    /// Hide these galleries, or show them again: out of the library's list and the Dupe
    /// Checker, and passed over while reading. Their files and everything of yours on them stay.
    pub fn hide_ids(&mut self, ctx: &egui::Context, mut ids: Vec<i64>, hide: bool) {
        ids.retain(|id| self.tools.hidden_ids.contains(id) != hide);
        if ids.is_empty() {
            return;
        }
        let these: HashSet<i64> = ids.iter().copied().collect();
        if hide {
            // The one being read: going back from the next one can still get to it.
            let open = self.reader.as_ref().map(|r| r.g.id);
            self.marked_reading
                .extend(open.filter(|id| these.contains(id)));
            if !self.spec.lists_hidden() {
                // They leave the list: out of the selection too, which goes to the next one.
                self.multi.retain(|id| !these.contains(id));
                let gone = |i: usize| self.ids.get(i).is_some_and(|id| these.contains(id));
                if let Some(at) = self.selected.filter(|i| open.is_none() && gone(*i)) {
                    self.selected = (at + 1..self.ids.len())
                        .chain((0..at).rev())
                        .find(|i| !gone(*i));
                    self.anchor = self.selected;
                }
            }
            self.tools.hidden_ids.extend(&these);
        } else {
            self.tools.hidden_ids.retain(|id| !these.contains(id));
            self.unhide_in_dupes();
        }
        let n = if ids.len() == 1 {
            "1 gallery".to_string()
        } else {
            format!("{} galleries", ids.len())
        };
        self.status = Some(if hide {
            format!("Hid {n}. View → Show hidden galleries shows what is hidden; Tools → Undo takes this back.")
        } else {
            format!("{n} no longer hidden")
        });
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let summary = format!(
                "{}: {}",
                if hide { "Hidden" } else { "No longer hidden" },
                pandeh_core::history::what(conn, &ids)
            );
            let done = pandeh_core::history::change_mut(conn, "hidden", &summary, &ids, |c| {
                let t = c.transaction()?;
                for id in &ids {
                    pandeh_core::internal::set(&t, *id, pandeh_core::internal::HIDDEN, hide)?;
                }
                Ok(t.commit()?)
            });
            if let Err(e) = done {
                pandeh_core::log::warn(
                    "library",
                    format!("Hiding galleries could not be saved: {e:#}"),
                );
            }
            let _ = tx.send(Event::DataChanged);
            ctx.request_repaint();
        });
    }

    /// Turn updates off for these galleries, or on again: no newer version is pointed out,
    /// downloaded by itself or put in their place.
    pub fn set_updates(&mut self, ctx: &egui::Context, mut ids: Vec<i64>, on: bool) {
        ids.retain(|id| self.tools.updates_off.contains(id) == on);
        if ids.is_empty() {
            return;
        }
        if on {
            self.tools.updates_off.retain(|id| !ids.contains(id));
        } else {
            self.tools.updates_off.extend(&ids);
        }
        let n = if ids.len() == 1 {
            "1 gallery".to_string()
        } else {
            format!("{} galleries", ids.len())
        };
        self.status = Some(if on {
            format!("Updates are on again for {n}")
        } else {
            format!("Updates are off for {n}. Search internal:updates_off to see all that are.")
        });
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let summary = format!(
                "Updates turned {}: {}",
                if on { "on" } else { "off" },
                pandeh_core::history::what(conn, &ids)
            );
            let done = pandeh_core::history::change_mut(conn, "updates", &summary, &ids, |c| {
                let t = c.transaction()?;
                for id in &ids {
                    pandeh_core::chain::set_updates(&t, *id, on)?;
                }
                Ok(t.commit()?)
            });
            if let Err(e) = done {
                pandeh_core::log::warn(
                    "library",
                    format!("Turning updates on or off could not be saved: {e:#}"),
                );
            }
            let _ = tx.send(Event::DataChanged);
            ctx.request_repaint();
        });
    }

    /// How newer versions of these galleries are downloaded by themselves: None, as Settings say.
    pub fn set_update_way(&mut self, ctx: &egui::Context, mut ids: Vec<i64>, way: Option<Way>) {
        ids.retain(|id| self.tools.update_ways.get(id).copied() != way);
        let Some((_, mark, label)) = UPDATE_WAYS.into_iter().find(|w| w.0 == way) else {
            return;
        };
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            match way {
                Some(w) => self.tools.update_ways.insert(*id, w),
                None => self.tools.update_ways.remove(id),
            };
        }
        self.newer_changed();
        let n = if ids.len() == 1 {
            "1 gallery".to_string()
        } else {
            format!("{} galleries", ids.len())
        };
        self.status = Some(format!("How to update, for {n}: {label}"));
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let what = pandeh_core::history::what(conn, &ids);
            let summary = format!("How to update set to {label}: {what}");
            let done = pandeh_core::history::change_mut(conn, "updates", &summary, &ids, |c| {
                let t = c.transaction()?;
                for id in &ids {
                    pandeh_core::internal::set_update_way(&t, *id, mark)?;
                }
                Ok(t.commit()?)
            });
            if let Err(e) = done {
                pandeh_core::log::warn(
                    "library",
                    format!("How to update could not be saved: {e:#}"),
                );
            }
            let _ = tx.send(Event::DataChanged);
            ctx.request_repaint();
        });
    }

    pub fn tools_holding_checked(&mut self) {
        self.tools.holding_checking = false;
        self.tools.forget_holding();
    }

    /// Lists shown in the Tools window are re-read after any change.
    pub fn tools_invalidate(&mut self) {
        self.refresh_queued();
        self.tools.problems = None;
        self.tools.forget_holding();
        // Kept on screen until the new count is in. (A job still running stays busy: it
        // says when it is done.)
        self.tools.stats_stale = true;
    }

    /// Run a tool job in the background; its message is shown when it finishes.
    /// `what` names it in the status bar and the activity log while it runs.
    fn tool_job(
        &mut self,
        ctx: &egui::Context,
        what: &str,
        f: impl FnOnce(&mut pandeh_core::rusqlite::Connection) -> String + Send + 'static,
    ) {
        self.tools.busy = true;
        self.tools.message = None;
        self.tools.can_stop = false;
        self.tools.stop_tip = STOP_CHECK;
        self.tools.cancel.store(false, Ordering::Relaxed);
        let (tx, ctx, what) = (self.events_tx.clone(), ctx.clone(), what.to_string());
        // Its own thread: a long check must not hold up the library list or the other tools.
        let started = crate::store::own_thread(&self.db_path, "tool job", move |conn| {
            let msg = {
                let _running = pandeh_core::log::begin("tools", what);
                f(conn)
            };
            let failed = ["fail", "could not", "cannot"]
                .iter()
                .any(|w| msg.to_lowercase().contains(w));
            pandeh_core::log::add(
                if failed {
                    pandeh_core::log::Level::Warn
                } else {
                    pandeh_core::log::Level::Info
                },
                "tools",
                msg.clone(),
            );
            let _ = tx.send(Event::Message(msg));
            let _ = tx.send(Event::DataChanged);
            ctx.request_repaint();
        });
        if let Err(e) = started {
            self.tools.busy = false;
            self.tools.message = Some(format!("Could not start: {e:#}"));
        }
    }

    /// Open the Tools window at a tab.
    pub fn open_tool(&mut self, tab: Tab) {
        self.tools.open = true;
        self.tools.settings_open = false;
        self.tools.tab = tab;
    }

    /// The duplicates kept from the last searches (at launch, and after a scan, which can
    /// change which still hold), unless a search is running or showing chosen galleries.
    pub fn load_saved_dupes(&mut self) {
        if self.tools.busy || self.tools.dupes_scope.is_some() {
            return;
        }
        // A list shown now that comes out empty is emptied.
        let had = self.tools.dupes.is_some();
        let tx = self.events_tx.clone();
        self.worker.run(move |conn| {
            // Newer versions come too, with or without duplicates: the library marks both.
            let groups = dupes::saved(conn).unwrap_or_default();
            let versions = pandeh_core::versions::find(conn, None)
                .and_then(|v| pandeh_core::versions::to_newest(conn, v))
                .unwrap_or_default();
            if had || !groups.is_empty() || !versions.is_empty() {
                let _ = tx.send(Event::Dupes(groups, versions));
            }
        });
    }

    /// Look for duplicates: of `only` (wherever they are in the library), or among everything.
    pub fn find_dupes(&mut self, ctx: &egui::Context, only: Option<Vec<i64>>) {
        if self.tools.busy {
            return;
        }
        self.tools.busy = true;
        self.tools.dupes = None;
        self.tools.dupes_scope = only.as_ref().map(Vec::len);
        let (tx, ctx2, thumbs) = (
            self.events_tx.clone(),
            ctx.clone(),
            self.thumbs.dir().to_path_buf(),
        );
        let by_content = *self.tools.match_content.get_or_insert_with(|| {
            pandeh_core::db::get_setting(&self.conn, "versions_by_content")
                .is_some_and(|v| v == "1")
        });
        let roots = self.root_paths();
        let started = crate::store::own_thread(&self.db_path, "duplicates", move |conn| {
            let running = pandeh_core::log::begin(
                "tools",
                if only.is_some() {
                    "Looking for duplicates of the selection"
                } else {
                    "Looking for duplicates"
                },
            );
            let _ = dupes::update_hashes(conn, &thumbs);
            let groups = match &only {
                Some(ids) => dupes::find_for(conn, 6, ids),
                None => dupes::find(conn, 6),
            };
            // Among everything even for a few: the copies between one of them and the newest
            // have to be known to pair it with that.
            let mut versions = pandeh_core::versions::find(conn, None).unwrap_or_default();
            // Renamed files too: pages of the same size are read and compared (hashes kept).
            if by_content {
                let mut each = |n: usize, of: usize| {
                    running.set(format!("Matching pages by content: {n} of {of} pairs"));
                    true
                };
                match pandeh_core::versions::find_by_content(
                    conn,
                    &roots,
                    only.as_deref(),
                    &versions,
                    &mut each,
                ) {
                    Ok(more) => versions.extend(more),
                    Err(e) => pandeh_core::log::warn(
                        "tools",
                        format!("Matching pages by content failed: {e:#}"),
                    ),
                }
            }
            let mut versions = pandeh_core::versions::to_newest(conn, versions).unwrap_or_default();
            if let Some(ids) = &only {
                versions.retain(|v| ids.contains(&v.older) || ids.contains(&v.newer));
            }
            // Look-alike covers are only a start: a few pages inside each pair are compared too.
            let mut groups = {
                let mut each = |n: usize, of: usize| {
                    running.set(format!(
                        "Comparing pages of look-alike galleries: {n} of {of} groups"
                    ));
                    true
                };
                dupes::check_pages(conn, &roots, groups.unwrap_or_default(), &mut each)
            };
            // Kept, as Doubled pages' results are: shown again at the next start, and searchable.
            if let Err(e) = dupes::save(conn, &groups, only.as_deref(), pandeh_core::now_ms()) {
                pandeh_core::log::warn(
                    "tools",
                    format!("The duplicates found could not be kept: {e:#}"),
                );
            }
            if let Err(e) = dupes::rank_reposts(conn, &mut groups) {
                pandeh_core::log::warn("tools", format!("Reading the duplicates' tags: {e:#}"));
            }
            pandeh_core::log::info(
                "tools",
                format!(
                    "Duplicates: {} groups, {} newer versions",
                    groups.len(),
                    versions.len()
                ),
            );
            let _ = tx.send(Event::Dupes(groups, versions));
            ctx2.request_repaint();
        });
        if let Err(e) = started {
            self.tools.busy = false;
            self.tools.message = Some(format!("Could not start: {e:#}"));
        }
    }

    /// Read the first bytes of every page (of `only`, or of the whole library) to find wrong extensions.
    pub fn check_extensions(&mut self, ctx: &egui::Context, only: Option<Vec<i64>>) {
        if self.tools.busy {
            return;
        }
        let list: Vec<(i64, PathBuf)> = self.root_paths().into_iter().collect();
        self.tools.problems = None;
        self.tools.problems_scope = only.as_ref().map(|ids| ids.iter().copied().collect());
        let what = match &only {
            Some(ids) => format!("Checking the file extensions of {} galleries", ids.len()),
            None => "Checking every file's extension".to_string(),
        };
        let cancel = self.tools.cancel.clone();
        self.tool_job(ctx, &what, move |conn| {
            match problems::verify_extensions(conn, &list, only.as_deref(), &cancel) {
                Ok((checked, found)) if cancel.load(Ordering::Relaxed) => format!(
                    "Stopped after checking {checked} files; {found} have the wrong extension."
                ),
                Ok((checked, found)) => {
                    format!("Checked {checked} files; {found} have the wrong extension.")
                }
                Err(e) => format!("Check failed: {e:#}"),
            }
        });
        self.tools.can_stop = true;
    }

    /// Pack folders into archives (.cbz or .zip as Pack / unpack's format says), or unpack
    /// archives into folders; the others are skipped.
    pub fn pack_ids(&mut self, ctx: &egui::Context, ids: Vec<i64>, packing: bool) {
        self.pack_ids_both(ctx, ids, packing, !packing);
    }

    /// Pack the folders among `ids` (with `pack`) and unpack the archives (with `unpack`), in one job.
    pub fn pack_ids_both(&mut self, ctx: &egui::Context, ids: Vec<i64>, pack: bool, unpack: bool) {
        let format = self.tools.pack_format;
        if self.tools.busy {
            return;
        }
        self.tools.holding_check = None;
        self.tools.confirm_holding = false;
        self.tools.forget_holding();
        let roots = self.root_paths();
        let total = ids.len();
        let verb = match (pack, unpack) {
            (true, false) => "Packing",
            (false, true) => "Unpacking",
            _ => "Packing and unpacking",
        };
        let what = format!("{verb} {}", crate::widgets::galleries(total));
        let (stop, tx, ui) = (
            self.tools.cancel.clone(),
            self.events_tx.clone(),
            ctx.clone(),
        );
        self.tool_job(ctx, &what.clone(), move |conn| {
            let _awake = pandeh_core::platform::keep_awake();
            // What is to be done, and how each is undone: a packed one is unpacked, an
            // unpacked one packed as it was.
            let mut plan = Vec::new();
            for id in &ids {
                let Ok(Some(g)) = pandeh_core::query::gallery(conn, *id) else {
                    continue;
                };
                let folder = g.kind == pandeh_core::scan::KIND_FOLDER;
                if !roots.contains_key(&g.root_id)
                    || !(if folder { pack } else { unpack })
                    || g.path.is_empty()
                {
                    continue;
                }
                let undo = if folder {
                    "unpack".to_string()
                } else {
                    g.path
                        .rsplit_once('.')
                        .map(|(_, e)| e.to_lowercase())
                        .unwrap_or_default()
                };
                plan.push((*id, undo));
            }
            let skipped = total - plan.len();
            let files = |of: &[(i64, String)]| serde_json::json!({ "pack": of });
            let all: Vec<i64> = plan.iter().map(|p| p.0).collect();
            // Written down first: ended halfway (a power cut), what was done can still be undone.
            let entry = if plan.is_empty() {
                None
            } else {
                match pandeh_core::history::begin_files(conn, &what, &all, files(&plan)) {
                    Ok(e) => Some(e),
                    Err(e) => return format!("Could not start {}: {e:#}", verb.to_lowercase()),
                }
            };
            let (mut done, mut failed) = (Vec::new(), Vec::new());
            let (mut full, mut behind) = (false, false);
            let mut shown = std::time::Instant::now();
            for (n, (id, undo)) in plan.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // Looked up again: it may have been renamed or moved since the start.
                let Ok(Some(g)) = pandeh_core::query::gallery(conn, *id) else {
                    continue;
                };
                let Some(root) = roots.get(&g.root_id) else {
                    continue;
                };
                let folder = g.kind == pandeh_core::scan::KIND_FOLDER;
                if folder != (undo == "unpack") {
                    continue;
                }
                let doing = format!("{verb} {} of {}: {}", n + 1, plan.len(), g.folder_name);
                pandeh_core::log::progress(doing.clone());
                let say = |text: &str| {
                    pandeh_core::log::info("tools", text);
                    pandeh_core::log::progress(format!("{doing} ({text})"));
                };
                let control = pack::Control {
                    stop: &stop,
                    say: &say,
                };
                let result = if folder {
                    let ext = format.ext_for(conn, *id);
                    pack::pack_steadily(root, &g.path, ext, &control)
                } else {
                    pack::unpack_steadily(root, &g.path, &control)
                };
                match result {
                    Ok(rel) => {
                        done.push((*id, undo.clone()));
                        // Opens from its new place at once; what goes wrong here the scan
                        // at the end puts right.
                        if let Err(e) = pandeh_core::scan::repacked(conn, *id, root, &rel) {
                            behind = true;
                            pandeh_core::log::warn(
                                "tools",
                                format!("{rel} will show after the next scan: {e:#}"),
                            );
                        }
                    }
                    Err(e) if pack::is_stop(&e) => break,
                    Err(e) => {
                        pandeh_core::log::warn(
                            "tools",
                            format!("{verb} {} failed: {e:#}", g.folder_name),
                        );
                        failed.push(format!("{}: {e:#}", g.folder_name));
                        if pack::is_full(&e) {
                            full = true;
                            break;
                        }
                    }
                }
                if shown.elapsed().as_secs() >= 10 {
                    shown = std::time::Instant::now();
                    let _ = tx.send(Event::JobDone(Box::new(|app, ctx| {
                        app.cards.clear();
                        app.refresh_list(ctx);
                    })));
                    ui.request_repaint();
                }
            }
            if behind || !failed.is_empty() {
                let _ = pandeh_core::scan::scan_all(conn, &Default::default(), &Default::default());
            }
            let verb = match (pack, unpack) {
                (true, false) => "Packed",
                (false, true) => "Unpacked",
                _ => "Packed or unpacked",
            };
            if let Some(entry) = entry {
                let ids: Vec<i64> = done.iter().map(|d| d.0).collect();
                let summary = format!("{verb}: {}", pandeh_core::history::what(conn, &ids));
                if let Err(e) = entry.finish(conn, &summary, &ids, files(&done)) {
                    pandeh_core::log::warn("history", format!("{summary}: {e:#}"));
                }
            }
            let mut msg = match (full, stop.load(Ordering::Relaxed)) {
                (true, _) => "Stopped, as the drive is full. ".to_string(),
                (_, true) => "Stopped. ".to_string(),
                _ => String::new(),
            };
            msg.push_str(&format!("{verb} {}", crate::widgets::galleries(done.len())));
            let left = plan.len() - done.len() - failed.len();
            if left > 0 {
                msg.push_str(&format!(", {left} left as they were"));
            }
            if skipped > 0 {
                msg.push_str(&format!(" ({skipped} skipped)"));
            }
            match failed.first() {
                None => msg.push('.'),
                Some(first) => {
                    msg.push_str(&format!("; {} failed, first: {first}", failed.len()));
                }
            }
            msg
        });
        self.tools.can_stop = true;
        self.tools.stop_tip = "Stops at once: the gallery being worked on stays as it was, the ones already done are kept and can be undone";
    }

    /// Which image by image downloads show their pages out of order (Tools → Problems).
    pub fn check_page_order(&mut self, ctx: &egui::Context) {
        let roots = self.root_paths();
        let (stop, tx) = (self.tools.cancel.clone(), self.events_tx.clone());
        self.tool_job(ctx, "Checking page order", move |conn| {
            let go_on = |n: usize, of: usize| {
                pandeh_core::log::progress(format!("Checking page order: {n} of {of}"));
                !stop.load(Ordering::Relaxed)
            };
            let (wrong, unread) = match pandeh_core::order::out_of_order(conn, &roots, &go_on) {
                Ok(found) => found,
                Err(e) => return format!("Checking page order failed: {e:#}"),
            };
            let stopped = if stop.load(Ordering::Relaxed) {
                "Stopped. "
            } else {
                ""
            };
            let unread = match unread {
                0 => String::new(),
                n => format!(
                    " {} couldn't be read (see the activity log).",
                    crate::widgets::galleries(n)
                ),
            };
            let n = wrong.len();
            let _ = tx.send(Event::JobDone(Box::new(move |app, _| {
                app.tools.wrong_order = Some(wrong).filter(|w| !w.is_empty());
            })));
            match n {
                0 => format!("{stopped}No pages out of order found.{unread}"),
                n => format!(
                    "{stopped}{} with pages in the wrong order.{unread}",
                    crate::widgets::galleries(n)
                ),
            }
        });
        self.tools.can_stop = true;
        self.tools.stop_tip = STOP_CHECK;
    }

    /// Number the pages of these galleries inside their archives, as one change to undo.
    fn fix_page_order(&mut self, ctx: &egui::Context, ids: Vec<i64>) {
        let roots = self.root_paths();
        let (stop, tx) = (self.tools.cancel.clone(), self.events_tx.clone());
        self.tool_job(ctx, "Fixing page order", move |conn| {
            let _awake = pandeh_core::platform::keep_awake();
            let files = |of: &[i64]| serde_json::json!({ "page_names": of });
            // Written down first: ended halfway (a power cut), what was done can still be undone.
            let entry = match pandeh_core::history::begin_files(
                conn,
                "Fixing page order",
                &ids,
                files(&ids),
            ) {
                Ok(e) => e,
                Err(e) => return format!("Could not start: {e:#}"),
            };
            let (mut done, mut failed) = (Vec::new(), Vec::new());
            for (n, id) in ids.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let name = pandeh_core::history::names(conn, &[*id]);
                pandeh_core::log::progress(format!(
                    "Fixing page order: {} of {}: {name}",
                    n + 1,
                    ids.len()
                ));
                let root = pandeh_core::query::gallery(conn, *id)
                    .ok()
                    .flatten()
                    .and_then(|g| roots.get(&g.root_id));
                // Not in the library any more: nothing to do.
                let Some(root) = root else { continue };
                match pandeh_core::order::number_pages(conn, *id, root) {
                    Ok(true) => done.push(*id),
                    Ok(false) => {}
                    Err(e) => {
                        pandeh_core::log::warn(
                            "tools",
                            format!("Fixing the page order of {name} failed: {e:#}"),
                        );
                        failed.push(*id);
                        if pack::is_full(&e) {
                            break;
                        }
                    }
                }
            }
            let summary = format!(
                "Fixed the page order: {}",
                pandeh_core::history::what(conn, &done)
            );
            if let Err(e) = entry.finish(conn, &summary, &done, files(&done)) {
                pandeh_core::log::warn("history", format!("{summary}: {e:#}"));
            }
            let stopped = if stop.load(Ordering::Relaxed) {
                "Stopped. "
            } else {
                ""
            };
            let mut msg = format!(
                "{stopped}Fixed the page order of {}.",
                crate::widgets::galleries(done.len())
            );
            if !failed.is_empty() {
                msg.push_str(&format!(
                    " {} could not be fixed (see the activity log).",
                    crate::widgets::galleries(failed.len())
                ));
            }
            let left: Vec<i64> = ids
                .iter()
                .filter(|id| !done.contains(id))
                .copied()
                .collect();
            let again = !failed.is_empty() || stop.load(Ordering::Relaxed);
            let _ = tx.send(Event::JobDone(Box::new(move |app, _| {
                app.forget_pages(&done);
                app.tools.problems = None;
                app.tools.wrong_order = Some(left).filter(|l| again && !l.is_empty());
            })));
            msg
        });
        self.tools.can_stop = true;
        self.tools.stop_tip = "Stops after the gallery being worked on; the ones already done are kept and can be undone";
    }

    /// Copies of these galleries, with ComicInfo.xml and info.json, to a folder the user picks.
    pub fn export_copies(&mut self, ctx: &egui::Context, ids: Vec<i64>) {
        if self.tools.busy || ids.is_empty() {
            return;
        }
        let Some(dest) = crate::dialogs::pick_folder() else {
            return;
        };
        let (roots, as_cbz) = (self.root_paths(), self.tools.export_cbz);
        self.tool_job(
            ctx,
            &format!("Exporting copies of {} galleries", ids.len()),
            move |conn| {
                let (mut ok, mut failed) = (0, Vec::new());
                for id in ids {
                    let Ok(Some(g)) = pandeh_core::query::gallery(conn, id) else {
                        continue;
                    };
                    let Some(root) = roots.get(&g.root_id) else {
                        continue;
                    };
                    match export::export_gallery(conn, id, root, &dest, as_cbz) {
                        Ok(_) => ok += 1,
                        Err(e) => failed.push(format!("{}: {e:#}", g.folder_name)),
                    }
                }
                match failed.first() {
                    None => format!("Exported {ok} galleries to {}", dest.display()),
                    Some(first) => {
                        format!("Exported {ok}; {} failed, first: {first}", failed.len())
                    }
                }
            },
        );
    }

    /// Tags, favorites, ratings and progress as one JSON file: of `only`, or of the whole library.
    pub fn export_data(&mut self, ctx: &egui::Context, only: Option<Vec<i64>>) {
        if self.tools.busy {
            return;
        }
        let name = if only.is_some() {
            "pandeh-selection.json"
        } else {
            "pandeh-library.json"
        };
        let Some(path) = crate::dialogs::save_file(name, "JSON", &["json"]) else {
            return;
        };
        self.tool_job(ctx, "Exporting tags and progress", move |conn| {
            match export::export_library_for_to(conn, only.as_deref(), &path) {
                Ok(n) => format!("Exported {n} galleries to {}", path.display()),
                Err(e) => format!("Export failed: {e:#}"),
            }
        });
    }

    /// Mark (or unmark) the current gallery or selection for deletion. Nothing is deleted yet.
    pub fn mark_for_deletion(&mut self, ctx: &egui::Context) {
        let ids = self.targets();
        self.mark_ids(ctx, ids);
    }

    pub fn mark_ids(&mut self, ctx: &egui::Context, ids: Vec<i64>) {
        if ids.is_empty() {
            return;
        }
        let unmark = ids.iter().all(|id| self.tools.queued_ids.contains(id));
        // The one being read: going back from the next one can still get to it, to unmark it.
        if let Some(open) = self
            .reader
            .as_ref()
            .map(|r| r.g.id)
            .filter(|id| !unmark && ids.contains(id))
        {
            self.marked_reading.insert(open);
        }
        for id in &ids {
            if unmark {
                self.tools.queued_ids.remove(id);
            } else {
                self.tools.queued_ids.insert(*id);
            }
        }
        self.status = Some(if unmark {
            format!("Unmarked {} for deletion", ids.len())
        } else {
            format!(
                "Marked {} for deletion. Review in {}; nothing is deleted yet.",
                ids.len(),
                self.bindings.with_key("Tools", crate::keys::Action::Tools)
            )
        });
        self.tools.queue = None;
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let summary = format!(
                "{} for deletion: {}",
                if unmark { "Unmarked" } else { "Marked" },
                pandeh_core::history::what(conn, &ids)
            );
            let _ = pandeh_core::history::change(conn, "delete queue", &summary, &ids, |c| {
                for id in &ids {
                    let _ = if unmark {
                        trash::unqueue(c, *id)
                    } else {
                        trash::queue(c, *id)
                    };
                }
                Ok(())
            });
            let _ = tx.send(Event::QueueChanged);
            ctx.request_repaint();
        });
    }

    pub fn toggle_blur(&mut self) {
        self.privacy.blur = !self.privacy.blur;
        self.save_setting("blur", (self.privacy.blur as u8).to_string());
        // Thumbnails are re-uploaded in their new form.
        self.tex.clear();
    }

    /// Panic key: hide everything at once.
    pub fn panic_hide(&mut self, ctx: &egui::Context) {
        self.privacy.hidden = true;
        self.privacy.locked = self.privacy.password.is_some();
        self.slideshow = None;
        self.window_title.clear();
        ctx.send_viewport_cmd(egui::ViewportCommand::Title("Notes".into()));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    pub fn toggle_slideshow(&mut self) {
        self.slideshow = match self.slideshow {
            Some(_) => None,
            None => Some(
                std::time::Instant::now()
                    + std::time::Duration::from_secs_f32(self.tools.slideshow_secs.max(0.5)),
            ),
        };
    }

    fn start_prefetch(&mut self, ctx: &egui::Context, ids: Vec<i64>) {
        if self.tools.prefetch.running.load(Ordering::Relaxed) {
            return;
        }
        let progress = Arc::new(Prefetch::default());
        progress.running.store(true, Ordering::Relaxed);
        self.tools.prefetch = progress.clone();
        // Only galleries on network shares: the reader reads local ones straight from the disk,
        // so cached copies of them would only take room.
        let cacheable = self.cacheable.clone();
        let roots: HashMap<i64, PathBuf> = self
            .root_paths()
            .into_iter()
            .filter(|(id, _)| cacheable.contains(id))
            .collect();
        let ctx = ctx.clone();
        self.worker.run(move |conn| {
            let mut sources = Vec::new();
            for id in ids {
                let Ok(Some(g)) = pandeh_core::query::gallery(conn, id) else {
                    continue;
                };
                let Some(root) = roots.get(&g.root_id) else {
                    continue;
                };
                for p in pandeh_core::query::pages(conn, id).unwrap_or_default() {
                    let key = pagecache::key(&g.fingerprint, p.idx, p.size_bytes, p.mtime);
                    sources.push(
                        pandeh_core::io::PageSource::new(root, &g.path, g.kind, &p.filename)
                            .cached(key),
                    );
                }
            }
            // The download itself runs on its own thread so the database worker stays free.
            std::thread::spawn(move || {
                pagecache::prefetch(sources, &progress);
                ctx.request_repaint();
            });
        });
    }
}

/// Shown instead of the app while it is locked or hidden.
pub fn lock_screen(app: &mut App, ui: &mut egui::Ui) -> bool {
    if !app.privacy.locked && !app.privacy.hidden {
        return false;
    }
    let ctx = ui.ctx().clone();
    egui::CentralPanel::default().show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            if app.privacy.locked {
                ui.label("Password");
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut app.privacy.entry)
                        .password(true)
                        .desired_width(220.0),
                );
                edit.request_focus();
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    let ok = app
                        .privacy
                        .password
                        .as_deref()
                        .and_then(|p| p.split_once(':'))
                        .is_some_and(|(salt, hash)| {
                            hash_password(salt, &app.privacy.entry) == hash
                        });
                    app.privacy.entry.clear();
                    app.privacy.wrong = !ok;
                    if ok {
                        app.privacy.locked = false;
                        app.privacy.hidden = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title("PandEH".into()));
                    }
                }
                if app.privacy.wrong {
                    ui.colored_label(WARN, "Wrong password");
                }
            } else if ui
                .button("Show")
                .on_hover_text(
                    app.bindings
                        .key(crate::keys::Action::Panic)
                        .map_or("Shortcut: Enter".to_string(), |k| {
                            format!("Shortcut: {k} or Enter")
                        }),
                )
                .clicked()
                || ui.input(|i| {
                    // The panic key toggles back, whatever it is bound to.
                    i.key_pressed(Key::Enter)
                        || app.bindings.0.iter().any(|b| {
                            b.action == crate::keys::Action::Panic
                                && i.key_pressed(b.key)
                                && i.modifiers.command == b.ctrl
                                && i.modifiers.shift == b.shift
                        })
                })
            {
                app.privacy.hidden = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::Title("PandEH".into()));
            }
        });
    });
    true
}

fn mb(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    }
}

/// A gallery's cover at a fixed size, loading it if needed.
/// Returns where the picture went (the whole space until it is loaded).
pub fn cover(app: &mut App, ui: &mut egui::Ui, gid: i64, size: egui::Vec2) -> egui::Rect {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let Some(card) = app.card(gid) else {
        return rect;
    };
    let id = (gid, card.g.cover_page);
    match app.tex.get(&id, app.frame) {
        Some((tex, tsize)) => {
            let scale = (rect.width() / tsize.x).min(rect.height() / tsize.y);
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            let pic = egui::Rect::from_center_size(rect.center(), tsize * scale);
            ui.painter().image(tex, pic, uv, Color32::WHITE);
            return pic;
        }
        None => {
            ui.painter().rect_filled(rect, 3.0, Color32::from_gray(30));
            if !app.failed.contains(&id) {
                if let Some(req) = app.cover_request(&card, 0) {
                    app.thumbs.request(req);
                }
            }
        }
    }
    rect
}

/// The Settings window: library folders and keyboard shortcuts open from here too.
fn settings_window(app: &mut App, ctx: &egui::Context) {
    if !app.tools.settings_open {
        return;
    }
    let mut open = true;
    egui::Window::new("Settings")
        .open(&mut open)
        .default_size([820.0, 580.0])
        .show(ctx, |ui| {
            // The pages down the left; Remove data apart at the bottom, in red.
            egui::Panel::left("settings-pages")
                .resizable(false)
                .exact_size(SIDEBAR_W)
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    find::field(app, ui, find::Window::Settings);
                    for (page, label) in SettingsPage::LISTED {
                        let resp = ui.add_sized(
                            [ui.available_width(), 22.0],
                            egui::Button::selectable(app.tools.settings_page == page, label)
                                .wrap_mode(egui::TextWrapMode::Truncate),
                        );
                        let resp = if page == SettingsPage::Shortcuts {
                            crate::keys::KeyTip::key_tip(
                                resp,
                                &app.bindings,
                                crate::keys::Action::Shortcuts,
                            )
                        } else {
                            resp
                        };
                        if resp.clicked() {
                            app.tools.settings_page = page;
                            find::page_picked(app, find::Window::Settings);
                        }
                    }
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                        ui.add_space(4.0);
                        // A framed button set apart, as Tools' bottom ones are; red, and lit while open.
                        let text = egui::RichText::new("Remove data")
                            .color(egui::Color32::from_rgb(240, 120, 100));
                        if ui
                            .add_sized(
                                [ui.available_width(), 22.0],
                                egui::Button::new(text)
                                    .selected(app.tools.settings_page == SettingsPage::Remove),
                            )
                            .clicked()
                        {
                            app.tools.settings_page = SettingsPage::Remove;
                            find::page_picked(app, find::Window::Settings);
                        }
                        ui.separator();
                    });
                });
            if let Some(msg) = app.tools.message.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(msg);
                    if ui.small_button("✖").clicked() {
                        app.tools.message = None;
                    }
                });
            }
            let page = app.tools.settings_page;
            // A little room between the page list's edge and the settings.
            egui::ScrollArea::vertical()
                .id_salt(("settings-page", page as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: 14,
                            right: 8,
                            top: 4,
                            bottom: 4,
                        })
                        .show(ui, |ui| {
                            if !find::results(app, ui, find::Window::Settings) {
                                let here = find::Place::Settings(page);
                                find::page(app, ui, here, |app, ui| settings_page(app, ui, page));
                            }
                        });
                });
        });
    if !open {
        app.tools.settings_open = false;
    }
}

/// The width of the page list down the left of Settings and Tools (the same in both).
const SIDEBAR_W: f32 = 150.0;

pub fn window(app: &mut App, ctx: &egui::Context) {
    settings_window(app, ctx);
    if !app.tools.open {
        return;
    }
    let mut open = true;
    // Wide enough for the lists' columns (the delete queue, Undo, Problems), and never
    // smaller than that by default; it can still be resized.
    let screen = ctx.content_rect().size();
    let size = egui::vec2(
        (screen.x * 0.8).clamp(820.0, 1500.0),
        (screen.y * 0.8).clamp(580.0, 1000.0),
    );
    egui::Window::new("Tools").id(egui::Id::unique("tools-window-2")).open(&mut open).default_size(size).min_size([700.0, 420.0]).show(ctx, |ui| {
        // The tools down the left, as in Settings; the other windows' buttons at the bottom.
        egui::Panel::left("tools-pages").resizable(false).exact_size(SIDEBAR_W).show(ui, |ui| {
            ui.add_space(4.0);
            find::field(app, ui, find::Window::Tools);
            for (tab, label) in TABS {
                let label = if tab == Tab::Delete && !app.tools.queued_ids.is_empty() { format!("{label} ({})", app.tools.queued_ids.len()) } else { label.to_string() };
                if ui.add_sized([ui.available_width(), 22.0], egui::Button::selectable(app.tools.tab == tab, label).wrap_mode(egui::TextWrapMode::Truncate)).clicked() {
                    app.tools.tab = tab;
                    find::page_picked(app, find::Window::Tools);
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.add_space(4.0);
                let topic = if app.tools.tab == Tab::Lookup { "lookup" } else { "tools" };
                let title = crate::help::title(topic);
                if ui.add_sized([ui.available_width(), 22.0], egui::Button::new("Help")).on_hover_text(format!("Help: {title}")).clicked() {
                    app.open_help(topic);
                }
                if ui
                    .add_sized([ui.available_width(), 22.0], egui::Button::new("Setup wizard"))
                    .on_hover_text("The first-start steps again: library folders, downloads, lookup, sign-in, the browser companion, upscalers")
                    .clicked()
                {
                    app.open_wizard();
                }
                if ui.add_sized([ui.available_width(), 22.0], egui::Button::new("Activity log")).on_hover_text("What the program is doing and has done, live").clicked() {
                    app.activity.open = true;
                }
                ui.separator();
            });
        });
        egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 0, top: 4, bottom: 0 }).show(ui, |ui| {
            if app.tools.busy {
                ui.horizontal(|ui| {
                    crate::widgets::spinner(ui);
                    ui.label(pandeh_core::log::running_apart()[0].last().map_or("Working…".to_string(), |r| format!("{}…", r.1)));
                    if app.tools.can_stop {
                        let stopping = app.tools.cancel.load(Ordering::Relaxed);
                        let text = if stopping { "Stopping…" } else { "Stop" };
                        if ui.add_enabled(!stopping, egui::Button::new(text).small()).on_hover_text(app.tools.stop_tip).clicked() {
                            app.tools.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                });
            }
            if let Some(msg) = app.tools.message.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(msg);
                    if ui.small_button("✖").clicked() {
                        app.tools.message = None;
                    }
                });
            }
            egui::ScrollArea::vertical().id_salt(("tools-page", app.tools.tab as u8)).auto_shrink([false, false]).show(ui, |ui| {
                if find::results(app, ui, find::Window::Tools) {
                    return;
                }
                let tab = app.tools.tab;
                find::page(app, ui, find::Place::Tool(tab), |app, ui| match tab {
                    Tab::Delete => delete_tab(app, ui),
                    Tab::Undo => undo_tab(app, ui),
                    Tab::Problems => problems_tab(app, ui),
                    Tab::Pack => pack_tab(app, ui),
                    Tab::Backup => backup_tab(app, ui),
                    Tab::Stats => crate::stats_ui::stats_tab(app, ui),
                    Tab::Settings => {
                        let page = app.tools.settings_page;
                        settings_page(app, ui, page)
                    }
                    Tab::Lookup => crate::lookup_ui::tab(app, ui),
                    Tab::Bench => bench_tab(app, ui),
                });
            });
        });
    });
    if !open {
        app.tools.open = false;
    }
}

/// Changes made by hand, newest first, each with Undo; then every pair never shown again in
/// the Dupe Checker (older ones too). Rows are picked with a click (Ctrl and Shift for more);
/// right-click acts on the picked ones.
fn undo_tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let entries = pandeh_core::history::list(&app.conn, 1000).unwrap_or_default();
    let pairs = pandeh_core::history::ignored_pairs(&app.conn).unwrap_or_default();
    let mut undo: Vec<i64> = Vec::new();
    let mut select: Option<Vec<i64>> = None;
    let mut pair_again: Vec<(i64, i64)> = Vec::new();
    undo_keep_setting(app, ui);
    ui.separator();
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        app.tools.undo_picked.clear();
    }
    use crate::widgets::Col;
    const COLS: [Col; 3] = [
        Col {
            label: "When",
            width: 130.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
        Col {
            label: "Kind",
            width: 110.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "Change",
            width: 300.0,
            flex: true,
            sort: Some(true),
            hide: false,
        },
    ];
    const BUTTON_W: f32 = 70.0;
    let (places, sort) = ui
        .allocate_ui(
            egui::vec2((ui.available_width() - BUTTON_W).max(200.0), 20.0),
            |ui| app.list_header(ui, "undo", &COLS),
        )
        .inner;
    let mut entries = entries;
    if let Some((col, high_first)) = sort {
        entries.sort_by(|a, b| {
            let o = match col {
                0 => a.at.cmp(&b.at).then(a.id.cmp(&b.id)),
                1 => a.kind.cmp(&b.kind),
                _ => a.summary.to_lowercase().cmp(&b.summary.to_lowercase()),
            };
            if high_first {
                o.reverse()
            } else {
                o
            }
        });
    }
    let ids: Vec<i64> = entries.iter().map(|e| e.id).collect();
    let (text_color, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if entries.is_empty() {
                ui.weak("Nothing yet.");
            }
            for (at, e) in entries.iter().enumerate() {
                // The row's click area first, so the Undo button drawn over it still gets its clicks.
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 20.0),
                    egui::Sense::click(),
                );
                let picked = app.tools.undo_picked.contains(&e.id);
                crate::widgets::fill_row(ui, rect, picked, resp.hovered());
                let stamp = pandeh_core::log::stamp(e.at);
                let undone = e.undone_at.is_some();
                let cells = [
                    (
                        stamp.get(..16).unwrap_or(&stamp).to_string(),
                        places[0].0,
                        places[0].1,
                        weak,
                    ),
                    (e.kind.clone(), places[1].0, places[1].1, weak),
                    (
                        e.summary.clone(),
                        places[2].0,
                        places[2].1,
                        if undone { weak } else { text_color },
                    ),
                ];
                crate::lookup_ui::paint_row(ui, rect, false, false, &cells);
                if undone && crate::widgets::shown(&places, 2) {
                    // Struck through, as far as the change's text goes.
                    let w = ui
                        .painter()
                        .layout_no_wrap(e.summary.clone(), crate::widgets::font(13.0), weak)
                        .size()
                        .x
                        .min(places[2].1 - 8.0);
                    let x = rect.min.x + places[2].0;
                    ui.painter()
                        .hline(x..=x + w, rect.center().y, egui::Stroke::new(1.0, weak));
                }
                let resp = resp.on_hover_text(&e.summary);
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(egui::Rect::from_min_max(
                            egui::pos2(rect.max.x - BUTTON_W, rect.min.y),
                            rect.max,
                        ))
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                {
                    let ui = &mut row;
                    if undone {
                        ui.weak("undone");
                    } else if ui.small_button("Undo").clicked() {
                        undo = vec![e.id];
                    }
                }
                if resp.clicked() || (resp.secondary_clicked() && !picked) {
                    let m = ui.input(|i| i.modifiers);
                    if resp.clicked() && m.command {
                        if !app.tools.undo_picked.remove(&e.id) {
                            app.tools.undo_picked.insert(e.id);
                        }
                    } else if resp.clicked() && m.shift {
                        let from = app
                            .tools
                            .undo_anchor
                            .and_then(|a| ids.iter().position(|x| *x == a))
                            .unwrap_or(at);
                        let (lo, hi) = (from.min(at), from.max(at));
                        app.tools.undo_picked = ids[lo..=hi].iter().copied().collect();
                    } else {
                        app.tools.undo_picked = [e.id].into_iter().collect();
                    }
                    if !m.shift {
                        app.tools.undo_anchor = Some(e.id);
                    }
                }
                resp.context_menu(|ui| {
                    let these: Vec<&pandeh_core::history::Entry> = entries
                        .iter()
                        .filter(|x| app.tools.undo_picked.contains(&x.id))
                        .collect();
                    let open: Vec<i64> = these
                        .iter()
                        .filter(|x| x.undone_at.is_none())
                        .map(|x| x.id)
                        .collect();
                    let n = if these.len() > 1 {
                        format!(" ({})", these.len())
                    } else {
                        String::new()
                    };
                    let undo_n = if open.len() > 1 {
                        format!(" ({})", open.len())
                    } else {
                        String::new()
                    };
                    if ui
                        .add_enabled(!open.is_empty(), egui::Button::new(format!("Undo{undo_n}")))
                        .on_hover_text("Newest first; stops at one that can't be undone")
                        .clicked()
                    {
                        undo = open.clone();
                        ui.close();
                    }
                    if ui
                        .button(format!("Select the galleries in the library{n}"))
                        .on_hover_text(
                            "The galleries these changes were made to, selected in the library",
                        )
                        .clicked()
                    {
                        select = Some(
                            pandeh_core::history::galleries_of(
                                &app.conn,
                                &these.iter().map(|x| x.id).collect::<Vec<_>>(),
                            )
                            .unwrap_or_default(),
                        );
                        ui.close();
                    }
                    if ui.button(format!("Copy as text{n}")).clicked() {
                        let text: Vec<String> = these
                            .iter()
                            .map(|x| format!("{}  {}", pandeh_core::log::stamp(x.at), x.summary))
                            .collect();
                        ui.ctx().copy_text(text.join("\n"));
                        ui.close();
                    }
                });
            }
            if !pairs.is_empty() {
                ui.add_space(8.0);
                ui.separator();
                ui.strong(format!("Pairs never shown again ({})", pairs.len()));
                for &(a, b) in &pairs {
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 20.0),
                        egui::Sense::click(),
                    );
                    crate::widgets::fill_row(ui, rect, false, resp.hovered());
                    let mut row = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(rect)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    row.style_mut().interaction.selectable_labels = false;
                    let names = app.titles_of(&[a, b]);
                    let width = row.available_width() - 100.0;
                    left_label(&mut row, width, egui::RichText::new(&names), &names);
                    if row.small_button("Pair again").clicked() {
                        pair_again.push((a, b));
                    }
                    resp.context_menu(|ui| {
                        if ui
                            .button("Pair again")
                            .on_hover_text("They show in the Dupe Checker at the next search")
                            .clicked()
                        {
                            pair_again.push((a, b));
                            ui.close();
                        }
                        if ui.button("Select both in the library").clicked() {
                            select = Some(vec![a, b]);
                            ui.close();
                        }
                    });
                }
            }
        });
    if !undo.is_empty() {
        app.undo_changes(&ctx, undo, crate::jobs::MANY);
    }
    for (a, b) in pair_again {
        let _ = pandeh_core::history::unignore(&app.conn, a, b);
        app.status = Some("Paired again; they show at the next search.".into());
    }
    if let Some(gids) = select {
        let shown: std::collections::BTreeSet<i64> = gids
            .iter()
            .copied()
            .filter(|g| app.ids.contains(g))
            .collect();
        app.tools.message = Some(if shown.len() < gids.len() {
            format!(
                "Selected {} galleries; {} are hidden by the library's search or filter, or gone.",
                shown.len(),
                gids.len() - shown.len()
            )
        } else {
            format!("Selected {} galleries in the library.", shown.len())
        });
        if let Some(first) = shown
            .iter()
            .next()
            .and_then(|g| app.ids.iter().position(|x| x == g))
        {
            app.selected = Some(first);
            app.reveal = Some(first);
            app.anchor = Some(first);
        }
        app.multi = shown;
    }
}
/// The pack format (Tools → Pack / unpack and Settings → Tools).
fn pack_format_setting(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label("Packing makes");
        let mut f = app.tools.pack_format;
        egui::ComboBox::from_id_salt("pack-format")
            .selected_text(f.label())
            .show_ui(ui, |ui| {
                for c in PackFormat::ALL {
                    ui.selectable_value(&mut f, c, c.label());
                }
            });
        if f != app.tools.pack_format {
            app.tools.pack_format = f;
            app.save_setting("pack_format", f.id().to_string());
        }
    });
}

/// Deleting on a network share (Tools → Delete queue and Settings → Tools).
fn share_trash_setting(app: &mut App, ui: &mut egui::Ui) {
    if ui.checkbox(&mut app.tools.share_trash_folder, "On a network share, move to a hidden trash folder on the share (emptied after 30 days) instead of deleting permanently").changed() {
        app.save_setting("share_trash_folder", (app.tools.share_trash_folder as u8).to_string());
    }
}

impl App {
    /// Take changes back, and say how it went. `size`: how many galleries they were made to
    /// (jobs::MANY when files may have to be moved back).
    fn undo_changes(&mut self, ctx: &egui::Context, mut undo: Vec<i64>, size: usize) {
        // Newest first: an older change can't be undone over a later one to the same galleries.
        undo.sort_unstable_by(|a, b| b.cmp(a));
        // Said in the Tools window when that is open (the status bar is behind it), and in
        // the activity log.
        let in_tools = self.tools.open;
        self.job(
            ctx,
            if undo.len() == 1 {
                "Undoing a change".to_string()
            } else {
                format!("Undoing {} changes", undo.len())
            },
            size,
            move |conn| {
                let (mut done, mut said) = (0, Vec::new());
                let mut to = Vec::new();
                for id in &undo {
                    match pandeh_core::history::undo(conn, *id) {
                        Ok(msg) => {
                            done += 1;
                            said.push(msg);
                            to = pandeh_core::history::galleries_of(conn, &[*id])
                                .unwrap_or_default();
                        }
                        Err(e) => {
                            said.push(format!("Could not undo: {e:#}"));
                            break;
                        }
                    }
                }
                (done, undo.len(), said, to)
            },
            move |app, ctx, (done, of, mut said, to)| {
                for msg in &said {
                    pandeh_core::log::info("tools", msg.clone());
                }
                let last = said.pop().unwrap_or_default();
                app.say(
                    in_tools,
                    if of == 1 {
                        last
                    } else {
                        format!("Undid {done} of {of} changes. {last}")
                    },
                );
                app.tools.undo_picked.clear();
                app.doubles.go_to = (done > 0 && app.doubles.open).then_some(to);
                // Anything may have changed: galleries, collections, the lookup's lists, the queue.
                app.reload_lookup_shelf();
                app.data_changed(ctx);
            },
        );
    }

    /// The Undo key: take back the last change made by hand. One that moves files back, or was
    /// made before PandEH was started, is asked about first.
    pub(crate) fn undo_last(&mut self, ctx: &egui::Context) {
        // Held down: one change for each press.
        let fresh = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
        });
        if !fresh || self.tools.undo_ask.is_some() {
            return;
        }
        // On the worker: a change made just now may still be waiting there to be written.
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let last = pandeh_core::history::last_by_hand(conn);
            let _ = tx.send(Event::JobDone(Box::new(move |app, ctx| {
                let in_tools = app.tools.open;
                match last {
                    Ok(Some(l)) => {
                        let start =
                            pandeh_core::now_ms() - app.started.elapsed().as_millis() as i64;
                        if l.files || l.at < start {
                            app.tools.undo_ask = Some(l);
                        } else {
                            app.undo_changes(ctx, vec![l.id], l.galleries);
                        }
                    }
                    Ok(None) => app.say(in_tools, "Nothing to undo.".into()),
                    Err(e) => app.say(in_tools, format!("Could not undo: {e:#}")),
                }
            })));
            ctx.request_repaint();
        });
    }
}

/// The question before the Undo key takes back an older change, or one that moves files.
pub fn undo_window(app: &mut App, ctx: &egui::Context) {
    let Some(ask) = &app.tools.undo_ask else {
        return;
    };
    let choice = egui::Modal::new(egui::Id::unique("undo-last")).show(ctx, |ui| {
        ui.set_max_width(480.0);
        ui.heading("Undo this change?");
        ui.add_space(4.0);
        ui.label(&ask.summary);
        let stamp = pandeh_core::log::stamp(ask.at);
        ui.weak(format!("Made {}", stamp.get(..16).unwrap_or(&stamp)));
        if ask.files {
            ui.label("Its files are moved or renamed back.");
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let mut choice = None;
            let yes = ui.button("Undo");
            // Enter answers it, and no key reaches what is behind.
            if ui.memory(|m| m.focused().is_none()) {
                yes.request_focus();
            }
            if yes.clicked() {
                choice = Some(true);
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                choice = Some(false);
            }
            choice
        })
        .inner
    });
    let Some(yes) = choice.inner else {
        return;
    };
    let Some(ask) = app.tools.undo_ask.take().filter(|_| yes) else {
        return;
    };
    let size = if ask.files {
        crate::jobs::MANY
    } else {
        ask.galleries
    };
    app.undo_changes(ctx, vec![ask.id], size);
}

/// How many changes Undo keeps (Tools → Undo and Settings → Tools).
fn undo_keep_setting(app: &mut App, ui: &mut egui::Ui) {
    let (count, bytes) = pandeh_core::history::size(&app.conn).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label("Undo keeps the last");
        let keep = app.tools.undo_keep.get_or_insert_with(|| {
            db::get_setting(&app.conn, "undo_keep")
                .and_then(|v| v.parse().ok())
                .unwrap_or(pandeh_core::history::KEEP)
        });
        let resp = ui.add(egui::DragValue::new(keep).range(10..=100_000));
        ui.label("changes");
        ui.weak(format!("· {count} kept, {}", mb(bytes)));
        if resp.drag_stopped() || resp.lost_focus() {
            let keep = *keep;
            app.save_setting("undo_keep", keep.to_string());
            let _ = db::set_setting(&app.conn, "undo_keep", &keep.to_string());
            let _ = pandeh_core::history::prune(&app.conn);
        }
    });
}

/// Automatic backups (Tools → Backup & export and Settings → Tools).
fn backup_setting(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label("Automatic backup every");
        if ui
            .add(egui::DragValue::new(&mut app.tools.backup_days).range(0..=365))
            .changed()
        {
            app.save_setting("backup_days", app.tools.backup_days.to_string());
        }
        ui.label("days (0 = off)");
    });
    use crate::downloads_ui::ALTERNATE;
    let ctx = ui.ctx().clone();
    let own = !app.tools.backup_dir.is_empty();
    let mut pick = false;
    // Changing it makes a backup there at once, which is a job like any other here.
    ui.add_enabled_ui(!app.tools.busy, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Save backups to");
            if ui
                .radio(!own, "Automatic")
                .on_hover_text("The backups folder in PandEH's data folder")
                .clicked()
                && own
            {
                app.set_backup_dir(&ctx, String::new());
            }
            pick |= ui
                .radio(own, ALTERNATE.0)
                .on_hover_text("A folder you choose yourself, on another drive say, so that the backups outlive this one. While it can't be reached, they are saved in the data folder.")
                .clicked()
                && !own;
        });
        ui.horizontal(|ui| {
            pick |= own && ui.small_button("Choose").clicked();
            let dir = backup_folder(&app.tools.backup_dir);
            if ui.small_button("Open").clicked() {
                crate::reader::open_external(&dir);
            }
            ui.add(egui::Label::new(egui::RichText::new(dir.display().to_string()).weak()).truncate());
        });
    });
    if pick {
        if let Some(p) = crate::dialogs::pick_folder() {
            let dir = if p == standard_backups() {
                String::new()
            } else {
                p.display().to_string()
            };
            if dir != app.tools.backup_dir {
                app.set_backup_dir(&ctx, dir);
            }
        }
    }
}

/// Where automatic backups go unless another folder is chosen.
fn standard_backups() -> PathBuf {
    pandeh_core::paths::data_dir().join("backups")
}

/// The folder automatic backups go to: `chosen`, or the standard one when that is empty.
fn backup_folder(chosen: &str) -> PathBuf {
    if chosen.is_empty() {
        standard_backups()
    } else {
        PathBuf::from(chosen)
    }
}

/// `export::back_up` with the folder chosen, the last ten kept.
fn back_up(
    conn: &pandeh_core::rusqlite::Connection,
    chosen: &str,
    days: i64,
) -> (Option<String>, bool) {
    let own = (!chosen.is_empty()).then(|| std::path::Path::new(chosen));
    export::back_up(conn, own, &standard_backups(), days, 10)
}

/// Settings → Tools: the settings of the Tools window's tabs.
fn tools_settings(app: &mut App, ui: &mut egui::Ui) {
    section(app, ui, "Delete queue", "tools");
    share_trash_setting(app, ui);
    auto_delete_setting(app, ui);
    ui.separator();
    section(app, ui, "Undo", "tools");
    undo_keep_setting(app, ui);
    ui.separator();
    section(app, ui, "Pack / unpack", "tools");
    pack_format_setting(app, ui);
    ui.separator();
    section(app, ui, "Backup", "tools");
    backup_setting(app, ui);
    ui.separator();
    section(app, ui, "AI check", "ai");
    crate::ai_ui::enabled_setting(app, ui);
}

/// Text cut to `width`, from the left, in a row (the rest of the row follows it at the
/// same place on every line).
fn left_label(ui: &mut egui::Ui, width: f32, text: egui::RichText, hover: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width.max(60.0), 18.0), egui::Sense::hover());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    // A cut-off label shows its whole text on hover by itself: a hover that only repeats it
    // would show the text twice. Other hover text (a problem's details) is added.
    let same = hover == text.text();
    let resp = child.add(egui::Label::new(text).truncate());
    if !same {
        resp.on_hover_text(hover);
    }
}

fn delete_tab(app: &mut App, ui: &mut egui::Ui) {
    if app.tools.queue.is_none() {
        app.tools.queue = trash::queued(&app.conn).ok();
    }
    let queue = app.tools.queue.clone().unwrap_or_default();
    let roots = app.root_paths();
    share_trash_setting(app, ui);
    auto_delete_setting(app, ui);
    let share_trash = app.tools.share_trash_folder;
    let mode_of = |q: &Queued| {
        roots
            .get(&q.root_id)
            .map(|r| trash::mode_for(r, share_trash))
    };
    ui.separator();
    if queue.is_empty() {
        ui.weak("Nothing is marked for deletion.");
        return;
    }
    let mut unmark: Option<i64> = None;
    let mut delete_one: Option<i64> = None;
    let names: std::collections::HashMap<i64, String> = queue
        .iter()
        .map(|q| {
            (
                q.gallery_id,
                app.card(q.gallery_id)
                    .map(|c| app.shown_title(&c.g))
                    .unwrap_or_else(|| q.title.clone()),
            )
        })
        .collect();
    let mode_text = |q: &Queued| match mode_of(q) {
        Some(DeleteMode::RecycleBin) => "to the Recycle Bin",
        Some(DeleteMode::TrashFolder) => "to the share's trash folder",
        Some(DeleteMode::Permanent) => "PERMANENT delete",
        None => "folder unknown",
    };
    use crate::widgets::Col;
    const COLS: [Col; 6] = [
        Col {
            label: "Gallery",
            width: 300.0,
            flex: true,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "Why",
            width: 230.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "Queued",
            width: 120.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
        Col {
            label: "Pages",
            width: 60.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
        Col {
            label: "Size",
            width: 80.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
        Col {
            label: "Deleted how",
            width: 170.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
    ];
    // The headings leave room on the right for each row's buttons.
    const BUTTONS_W: f32 = 120.0;
    let (places, sort) = ui
        .allocate_ui(
            egui::vec2((ui.available_width() - BUTTONS_W).max(200.0), 20.0),
            |ui| app.list_header(ui, "delete-queue", &COLS),
        )
        .inner;
    let mut rows: Vec<&Queued> = queue.iter().collect();
    if let Some((col, high_first)) = sort {
        rows.sort_by(|a, b| {
            let o = match col {
                0 => names
                    .get(&a.gallery_id)
                    .map(|n| n.to_lowercase())
                    .cmp(&names.get(&b.gallery_id).map(|n| n.to_lowercase())),
                1 => a.reason.cmp(&b.reason),
                2 => a.added_at.cmp(&b.added_at),
                3 => a.page_count.cmp(&b.page_count),
                4 => a.size_bytes.cmp(&b.size_bytes),
                _ => mode_text(a).cmp(mode_text(b)),
            };
            if high_first {
                o.reverse()
            } else {
                o
            }
        });
    }
    let text = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    egui::ScrollArea::vertical()
        .max_height(ui.available_height() - 60.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, q) in rows.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 22.0),
                    egui::Sense::click(),
                );
                if i % 2 == 1 {
                    ui.painter()
                        .rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
                }
                let name = names.get(&q.gallery_id).unwrap_or(&q.title);
                let mode = mode_text(q);
                let cells = [
                    (name.clone(), places[0].0, places[0].1, text),
                    (
                        if q.reason.is_empty() {
                            "(queued before reasons were kept)".to_string()
                        } else {
                            q.reason.clone()
                        },
                        places[1].0,
                        places[1].1,
                        weak,
                    ),
                    (
                        crate::listview::date(q.added_at),
                        places[2].0,
                        places[2].1,
                        weak,
                    ),
                    (q.page_count.to_string(), places[3].0, places[3].1, text),
                    (mb(q.size_bytes as u64), places[4].0, places[4].1, text),
                    (
                        mode.to_string(),
                        places[5].0,
                        places[5].1,
                        if mode_of(q) == Some(DeleteMode::Permanent) {
                            WARN
                        } else {
                            weak
                        },
                    ),
                ];
                crate::lookup_ui::paint_row(ui, rect, false, resp.hovered(), &cells);
                let resp = resp.on_hover_text(name);
                resp.context_menu(|ui| {
                    if ui.button("Unmark").clicked() {
                        unmark = Some(q.gallery_id);
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            !app.tools.busy,
                            egui::Button::new(egui::RichText::new("Delete…").color(WARN)),
                        )
                        .clicked()
                    {
                        delete_one = Some(q.gallery_id);
                        ui.close();
                    }
                });
                // The buttons, at the row's right end.
                let at = egui::Rect::from_min_max(
                    egui::pos2(rect.max.x - BUTTONS_W, rect.min.y),
                    rect.max,
                );
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(at.shrink2(egui::vec2(4.0, 0.0)))
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                if row
                    .add_enabled(
                        !app.tools.busy,
                        egui::Button::new(egui::RichText::new("Delete").color(WARN)).small(),
                    )
                    .on_hover_text("Delete only this gallery now, after asking")
                    .clicked()
                {
                    delete_one = Some(q.gallery_id);
                }
                if row.small_button("Unmark").clicked() {
                    unmark = Some(q.gallery_id);
                }
            }
        });
    // Both ask first, in the window every other way of deleting uses.
    if let Some(q) = delete_one.and_then(|id| queue.iter().find(|q| q.gallery_id == id)) {
        app.ask_delete_queued(std::slice::from_ref(q), false);
    }
    ui.separator();
    let total: u64 = queue.iter().map(|q| q.size_bytes as u64).sum();
    if ui
        .add_enabled(
            !app.tools.busy,
            egui::Button::new(format!(
                "Delete {} ({})…",
                galleries(queue.len()),
                mb(total)
            )),
        )
        .on_hover_text("Everything in the queue, after asking")
        .clicked()
    {
        app.ask_delete_queued(&queue, true);
    }
    if let Some(id) = unmark {
        let summary = format!(
            "Unmarked for deletion: {}",
            pandeh_core::history::what(&app.conn, &[id])
        );
        let _ = pandeh_core::history::change(&app.conn, "delete queue", &summary, &[id], |c| {
            trash::unqueue(c, id)
        });
        app.refresh_queued();
    }
}

/// Galleries downloaded image by image before their files were numbered: found, then fixed.
fn page_order(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let idle = !app.tools.busy;
    let Some(wrong) = app.tools.wrong_order.clone() else {
        if ui
            .add_enabled(idle, egui::Button::new("Check page order"))
            .on_hover_text("Looks for galleries PandEH downloaded image by image whose pages show in the wrong order: up to version 1.1.1, the files weren't numbered when the site's names don't sort in page order. Reads only each archive's list of files.")
            .clicked()
        {
            app.check_page_order(&ctx);
        }
        return;
    };
    ui.horizontal(|ui| {
        if ui
            .add_enabled(idle, egui::Button::new(format!("Fix page order{}", crate::widgets::count(wrong.len()))))
            .on_hover_text("Puts the page number in front of each file's name inside the archive, as the site's own archives have it (01_005.jpg). Each archive is written again and checked before it takes the old one's place, and keeps its date; the pictures aren't changed. Can be taken back in Tools → Undo.")
            .clicked()
        {
            app.fix_page_order(&ctx, wrong.clone());
        }
        if ui
            .add_enabled(idle, egui::Button::new("Show in library"))
            .clicked()
        {
            app.select_in_library(&wrong);
        }
    });
}

fn problems_tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if app.tools.problems.is_none() {
        app.tools.problems = problems::list(&app.conn).ok();
    }
    let list = app.tools.problems.clone().unwrap_or_default();
    let roots = app.root_paths();
    let targets = app.targets();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!app.tools.busy, egui::Button::new("Check every file for a wrong extension"))
            .on_hover_text("Reads the first bytes of every page in the library. On a network share this takes a while.")
            .clicked()
        {
            app.check_extensions(&ctx, None);
        }
        if ui.add_enabled(!app.tools.busy && !targets.is_empty(), egui::Button::new(format!("Check the selection{}", crate::widgets::count(targets.len())))).clicked() {
            app.check_extensions(&ctx, Some(targets.clone()));
        }
    });
    page_order(app, ui);
    ui.separator();
    let list: Vec<problems::Problem> = match app.tools.problems_scope.clone() {
        Some(scope) => {
            let mut show_all = false;
            ui.horizontal(|ui| {
                ui.weak(format!(
                    "Showing problems in the {} checked galleries.",
                    scope.len()
                ));
                show_all = ui.small_button("Show all").clicked();
            });
            if show_all {
                app.tools.problems_scope = None;
            }
            list.into_iter()
                .filter(|p| scope.contains(&p.gallery_id))
                .collect()
        }
        None => list,
    };
    if list.is_empty() {
        ui.weak("No problems recorded.");
        return;
    }
    // Sorted as the headings (drawn below) were left, so the picks follow the rows shown.
    let mut list = list;
    if let Some((col, high_first)) = app.cols.get("problems").and_then(|c| c.sort) {
        list.sort_by(|a, b| {
            let o = match col {
                0 => a.kind.cmp(&b.kind).then(a.detail.cmp(&b.detail)),
                1 => a
                    .title
                    .to_lowercase()
                    .cmp(&b.title.to_lowercase())
                    .then(a.page.cmp(&b.page)),
                _ => a.filename.to_lowercase().cmp(&b.filename.to_lowercase()),
            };
            if high_first {
                o.reverse()
            } else {
                o
            }
        });
    }
    let key = |p: &problems::Problem| (p.gallery_id, p.page, p.kind.clone());
    // A damaged page inside an archive can't be repaired there (unpack it first).
    let fixable = |p: &problems::Problem| {
        p.kind == "wrong_extension"
            || (p.kind == "damaged" && p.gallery_kind == pandeh_core::scan::KIND_FOLDER)
    };
    let keys: Vec<(i64, i64, String)> = list.iter().map(key).collect();
    // Picks that are no longer listed (fixed, dismissed, filtered) drop out.
    app.tools.problems_picked.retain(|k| keys.contains(k));
    if ui.input(|i| i.key_pressed(Key::Escape)) {
        app.tools.problems_picked.clear();
    }
    let mut fix: Vec<problems::Problem> = Vec::new();
    let mut dismiss: Vec<problems::Problem> = Vec::new();
    let mut select: Option<Vec<i64>> = None;
    let mut read: Option<i64> = None;

    // The buttons act on the picked rows, or on every row shown when none are picked.
    let picked: Vec<&problems::Problem> = list
        .iter()
        .filter(|p| app.tools.problems_picked.contains(&key(p)))
        .collect();
    let scope: Vec<&problems::Problem> = if picked.is_empty() {
        list.iter().collect()
    } else {
        picked
    };
    let scope_fixable: Vec<problems::Problem> = scope
        .iter()
        .filter(|p| fixable(p))
        .map(|p| (*p).clone())
        .collect();
    let which = if app.tools.problems_picked.is_empty() {
        "all"
    } else {
        "the picked"
    };
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!app.tools.busy && !scope_fixable.is_empty(), egui::Button::new(format!("Fix {which}{}", crate::widgets::count(scope_fixable.len()))))
            .on_hover_text("Renames files to their real extension and repairs damaged ones (the original is kept as .bak). A .zip or .cbz is written again with the new names, keeping its date.")
            .clicked()
        {
            fix = scope_fixable.clone();
        }
        if ui.add_enabled(!app.tools.busy, egui::Button::new(format!("Dismiss {which}{}", crate::widgets::count(scope.len())))).on_hover_text("Takes them off this list; the files are left as they are").clicked() {
            dismiss = scope.iter().map(|p| (*p).clone()).collect();
        }
        if !app.tools.problems_picked.is_empty() {
            ui.weak("Click to pick, Ctrl or Shift for more; Esc clears.");
        }
    });
    if list.len() > 500 {
        ui.weak(format!(
            "Showing the first 500 of {}; the buttons act on all of them.",
            list.len()
        ));
    }

    // Names as View → Title shows them.
    let names: std::collections::HashMap<i64, String> = list
        .iter()
        .take(500)
        .map(|p| p.gallery_id)
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .map(|g| {
            (
                g,
                app.card(g)
                    .map(|c| app.shown_title(&c.g))
                    .unwrap_or_default(),
            )
        })
        .collect();
    use crate::widgets::Col;
    const COLS: [Col; 3] = [
        Col {
            label: "Problem",
            width: 120.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "Gallery",
            width: 300.0,
            flex: true,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "File",
            width: 200.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
    ];
    const BUTTONS_W: f32 = 190.0;
    let (places, _) = ui
        .allocate_ui(
            egui::vec2((ui.available_width() - BUTTONS_W).max(200.0), 20.0),
            |ui| app.list_header(ui, "problems", &COLS),
        )
        .inner;
    let (text_color, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    {
        for (at, p) in list.iter().take(500).enumerate() {
            // The row's click area first, so the buttons drawn over it still get their clicks.
            let (rect, resp) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::click());
            let picked = app.tools.problems_picked.contains(&keys[at]);
            crate::widgets::fill_row(ui, rect, picked, resp.hovered());
            let what = match p.kind.as_str() {
                "wrong_extension" => format!("is really .{}", p.detail),
                "damaged" => "damaged".to_string(),
                "name_taken" => "name is taken".to_string(),
                _ => "cannot be read".to_string(),
            };
            let name = names
                .get(&p.gallery_id)
                .filter(|n| !n.is_empty())
                .unwrap_or(&p.title);
            let cells = [
                (what, places[0].0, places[0].1, text_color),
                (name.clone(), places[1].0, places[1].1, text_color),
                (p.filename.clone(), places[2].0, places[2].1, weak),
            ];
            crate::lookup_ui::paint_row(ui, rect, false, false, &cells);
            let resp = resp.on_hover_text(if p.kind == "name_taken" {
                format!("Can't be renamed: {} is there too", p.detail)
            } else {
                p.detail.clone()
            });
            // The buttons at the row's right end.
            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_max(
                        egui::pos2(rect.max.x - BUTTONS_W, rect.min.y),
                        rect.max,
                    ))
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            {
                let ui = &mut row;
                {
                    ui.add_space(4.0);
                    if ui.small_button("Dismiss").clicked() {
                        dismiss = vec![p.clone()];
                    }
                    let button = match p.kind.as_str() {
                        "wrong_extension" => Some(("Rename file", "Renames the file to the correct extension")),
                        "damaged" if fixable(p) => Some(("Repair", "Saves the readable part as a clean file; the original is kept beside it as .bak")),
                        _ => None,
                    };
                    if let Some((label, tip)) = button {
                        if ui.small_button(label).on_hover_text(tip).clicked() {
                            fix = vec![p.clone()];
                        }
                    }
                    if p.kind == "name_taken" {
                        let to = roots.get(&p.root_id).map(|r| {
                            match trash::mode_for(r, app.tools.share_trash_folder) {
                                DeleteMode::Permanent => "deleted permanently (on a network share)",
                                DeleteMode::TrashFolder => "moved to the share's trash folder",
                                DeleteMode::RecycleBin => "moved to the Recycle Bin",
                            }
                        });
                        if ui
                            .add_enabled(!app.tools.busy && to.is_some(), egui::Button::new(egui::RichText::new("Delete file").color(WARN)).small())
                            .on_hover_text(format!(
                                "This file can't take its right name ({}): another file has it, most likely the same page twice, which shows as a doubled page. Deletes this wrongly named one ({}), then rescans the gallery. Asks first",
                                p.detail,
                                to.unwrap_or("its folder is unknown")
                            ))
                            .clicked()
                        {
                            app.tools.delete_file = Some(p.clone());
                        }
                    }
                }
            }
            crate::widgets::pick_rows(
                ui,
                &resp,
                &mut app.tools.problems_picked,
                &mut app.tools.problems_anchor,
                &keys,
                at,
            );
            if resp.double_clicked() {
                read = Some(p.gallery_id);
            }
            resp.context_menu(|ui| {
                let these: Vec<&problems::Problem> = list
                    .iter()
                    .filter(|x| app.tools.problems_picked.contains(&key(x)))
                    .collect();
                let n = crate::widgets::count;
                let can_fix: Vec<problems::Problem> = these
                    .iter()
                    .filter(|x| fixable(x))
                    .map(|x| (*x).clone())
                    .collect();
                if ui
                    .add_enabled(
                        !app.tools.busy && !can_fix.is_empty(),
                        egui::Button::new(format!("Fix{}", n(can_fix.len()))),
                    )
                    .clicked()
                {
                    fix = can_fix.clone();
                    ui.close();
                }
                if ui
                    .add_enabled(
                        !app.tools.busy,
                        egui::Button::new(format!("Dismiss{}", n(these.len()))),
                    )
                    .clicked()
                {
                    dismiss = these.iter().map(|x| (*x).clone()).collect();
                    ui.close();
                }
                ui.separator();
                if ui.button("Read").clicked() {
                    read = Some(p.gallery_id);
                    ui.close();
                }
                let mut gids: Vec<i64> = these.iter().map(|x| x.gallery_id).collect();
                gids.dedup();
                if ui
                    .button(format!(
                        "Select the galleries in the library{}",
                        n(gids.len())
                    ))
                    .clicked()
                {
                    select = Some(gids);
                    ui.close();
                }
            });
        }
    }

    if !dismiss.is_empty() {
        for p in &dismiss {
            let _ = problems::clear(&app.conn, p.gallery_id, p.page, &p.kind);
        }
        app.tools.problems = None;
    }
    if let Some(gids) = select {
        app.select_in_library(&gids);
    }
    if let Some(p) = delete_file_window(app, &ctx, &roots) {
        if let Some(root) = roots.get(&p.root_id).cloned() {
            let mode = trash::mode_for(&root, app.tools.share_trash_folder);
            app.status = Some(match problems::remove_copy(&app.conn, &p, &root, mode) {
                Ok(()) => {
                    pandeh_core::log::info(
                        "tools",
                        format!(
                            "Deleted {} from {} (its right name, {}, was another file's)",
                            p.filename, p.title, p.detail
                        ),
                    );
                    // The gallery's pages as they are now.
                    if app.scan.is_some() {
                        app.downloads.rescan = true;
                    } else {
                        app.scan_by_itself(&ctx);
                    }
                    format!("Deleted {}; {} stays.", p.filename, p.detail)
                }
                Err(e) => format!("Could not delete {}: {e:#}", p.filename),
            });
            app.tools.problems = None;
        }
    }
    if let Some(gid) = read {
        if app.read_gallery(gid) {
            app.tools.open = false;
        }
    }
    if !fix.is_empty() {
        let jobs: Vec<(problems::Problem, PathBuf)> = fix
            .into_iter()
            .filter_map(|p| roots.get(&p.root_id).cloned().map(|r| (p, r)))
            .collect();
        let what = match jobs.as_slice() {
            [(p, _)] => format!("Fixing {}", p.filename),
            _ => format!("Fixing {} files", jobs.len()),
        };
        let cancel = app.tools.cancel.clone();
        app.tool_job(&ctx, &what, move |conn| {
            let total = jobs.len();
            let (mut fixed, mut failed, mut done) = (0usize, Vec::new(), 0usize);
            let warn = |text: String| pandeh_core::log::add(pandeh_core::log::Level::Warn, "tools", text);
            // Wrong extensions inside one archive are fixed together: one rewrite per archive.
            let mut in_archives: Vec<(i64, Vec<problems::Problem>, PathBuf)> = Vec::new();
            for (p, root) in &jobs {
                if p.gallery_kind != pandeh_core::scan::KIND_FOLDER && p.kind == "wrong_extension" {
                    match in_archives.iter_mut().find(|a| a.0 == p.gallery_id) {
                        Some(a) => a.1.push(p.clone()),
                        None => in_archives.push((p.gallery_id, vec![p.clone()], root.clone())),
                    }
                }
            }
            for (p, root) in jobs.iter().filter(|(p, _)| p.gallery_kind == pandeh_core::scan::KIND_FOLDER || p.kind != "wrong_extension") {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                if total > 1 && done % 25 == 0 {
                    pandeh_core::log::progress(format!("Fixing files: {done} of {total}"));
                }
                done += 1;
                let result = if p.kind == "damaged" { problems::repair(conn, p, root) } else { problems::fix_extension(conn, p, root) };
                match result {
                    Ok(()) => fixed += 1,
                    Err(e) => {
                        warn(format!("Could not fix {} in {}: {e:#}", p.filename, p.title));
                        failed.push(p.filename.clone());
                    }
                }
            }
            for (_, probs, root) in &in_archives {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                if total > 1 {
                    pandeh_core::log::progress(format!("Fixing files: {done} of {total} (rewriting {})", probs[0].title));
                }
                done += probs.len();
                match problems::fix_archive_extensions(conn, probs, root) {
                    Ok((n, skipped)) => {
                        fixed += n;
                        for why in skipped {
                            warn(format!("Could not fix a page in {}: {why}", probs[0].title));
                            failed.push(why);
                        }
                    }
                    Err(e) => {
                        warn(format!("Could not fix {} pages in {}: {e:#}", probs.len(), probs[0].title));
                        failed.extend(probs.iter().map(|p| p.filename.clone()));
                    }
                }
            }
            let stopped = if cancel.load(Ordering::Relaxed) { "Stopped. " } else { "" };
            match (total, failed.len()) {
                (1, 0) => format!("Fixed {}.", jobs[0].0.filename),
                (1, _) if !problems::listed(conn, jobs[0].0.gallery_id, jobs[0].0.page, "name_taken") => {
                    format!("Could not fix {} (see the activity log).", jobs[0].0.filename)
                }
                (1, _) => format!("Could not rename {}: a file already has that name. It's listed as such now, with Delete file.", jobs[0].0.filename),
                (_, 0) => format!("{stopped}Fixed {fixed} files."),
                (_, f) => format!("{stopped}Fixed {fixed} files; could not fix {f} (see the activity log)."),
            }
        });
        app.tools.can_stop = true;
    }
}

fn pack_tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let roots = app.root_paths();
    pack_format_setting(app, ui);
    let targets = app.targets();
    let mut job: Option<(Vec<i64>, bool)> = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !targets.is_empty() && !app.tools.busy,
                egui::Button::new(format!(
                    "Pack selection{}",
                    crate::widgets::count(targets.len())
                )),
            )
            .clicked()
        {
            job = Some((targets.clone(), true));
        }
        if ui
            .add_enabled(
                !targets.is_empty() && !app.tools.busy,
                egui::Button::new(format!(
                    "Unpack selection{}",
                    crate::widgets::count(targets.len())
                )),
            )
            .clicked()
        {
            job = Some((targets.clone(), false));
        }
    });
    if !app.tools.confirm_pack_all {
        if ui
            .add_enabled(!app.tools.busy, egui::Button::new("Pack the whole library"))
            .clicked()
        {
            app.tools.confirm_pack_all = true;
        }
    } else {
        ui.colored_label(WARN, "This rewrites every loose-image gallery as an archive. The originals go to the holding area and stay there until you empty it, so the library needs about twice its space meanwhile. Galleries with videos are left out: videos play only from a folder.");
        ui.horizontal(|ui| {
            if ui.button("Yes, pack everything").clicked() {
                app.tools.confirm_pack_all = false;
                let all = packable(&app.conn, true);
                job = Some((all, true));
            }
            if ui.button("Cancel").clicked() {
                app.tools.confirm_pack_all = false;
            }
        });
    }
    if let Some((ids, packing)) = job {
        app.pack_ids(&ctx, ids, packing);
    }

    ui.separator();
    ui.strong("Holding area");
    let Some(held) = app.tools.holding.clone() else {
        if app.tools.busy {
            ui.weak("Listed once what is running is done.");
            return;
        }
        // Not here: it can be thousands of folders on a network share.
        if app.tools.holding_listing.is_none() {
            list_holding(app, &ctx, roots.values().cloned().collect());
        }
        ui.horizontal(|ui| {
            crate::widgets::spinner(ui);
            ui.weak("Looking at the holding area…");
        });
        return;
    };
    if held.is_empty() {
        ui.weak("No held originals.");
        return;
    }
    ui.label(format!(
        "{}, {}",
        originals(held.len()),
        mb(held.iter().map(|h| h.1).sum())
    ));

    // Step 1: check every original against its copy (reads both in full, in the background).
    if app.tools.holding_checking {
        ui.horizontal(|ui| {
            crate::widgets::spinner(ui);
            ui.label(format!(
                "Checking {} against their copies… (every file of both is read)",
                originals(held.len())
            ));
        });
        return;
    }
    let Some(checks) = app.tools.holding_check.clone() else {
        if ui
            .add_enabled(!app.tools.busy, egui::Button::new("Check the originals"))
            .clicked()
        {
            start_holding_check(app, &ctx, roots.values().cloned().collect());
        }
        return;
    };

    // Step 2: the itemized result, then deleting only what passed.
    let ready: Vec<&pack::HeldCheck> = checks
        .iter()
        .filter(|c| matches!(c.verdict, pack::Verdict::Ready(_)))
        .collect();
    let kept = checks.len() - ready.len();
    ui.label(format!(
        "{} ready to delete ({}) · {} kept{}",
        ready.len(),
        mb(ready.iter().map(|c| c.size).sum()),
        kept,
        if held.len() > checks.len() {
            format!(
                " · {} not checked (not included)",
                held.len() - checks.len()
            )
        } else {
            String::new()
        }
    ));
    use crate::widgets::Col;
    const COLS: [Col; 4] = [
        Col {
            label: "Result",
            width: 70.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "Original",
            width: 300.0,
            flex: true,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "Size",
            width: 90.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
        Col {
            label: "Why",
            width: 300.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
    ];
    let (places, sort) = app.list_header(ui, "holding-check", &COLS);
    let ready_of = |c: &pack::HeldCheck| matches!(c.verdict, pack::Verdict::Ready(_));
    let why_of = |c: &pack::HeldCheck| match &c.verdict {
        pack::Verdict::Ready(_) => format!("matches {}", c.copy.as_deref().unwrap_or("")),
        pack::Verdict::Kept(why) => why.to_string(),
    };
    let name_of = |c: &pack::HeldCheck| {
        c.held
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    let mut rows: Vec<&pack::HeldCheck> = checks.iter().collect();
    if let Some((col, high_first)) = sort {
        rows.sort_by(|a, b| {
            let o = match col {
                0 => ready_of(a).cmp(&ready_of(b)),
                1 => name_of(a).to_lowercase().cmp(&name_of(b).to_lowercase()),
                2 => a.size.cmp(&b.size),
                _ => why_of(a).cmp(&why_of(b)),
            };
            if high_first {
                o.reverse()
            } else {
                o
            }
        });
    }
    let weak = ui.visuals().weak_text_color();
    egui::ScrollArea::vertical()
        .id_salt("holding-check")
        .max_height(260.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, c) in rows.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 20.0),
                    egui::Sense::hover(),
                );
                if i % 2 == 1 {
                    ui.painter()
                        .rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
                }
                let (result, color) = if ready_of(c) {
                    ("Ready", Color32::from_rgb(120, 200, 120))
                } else {
                    ("Kept", WARN)
                };
                let cells = [
                    (result.to_string(), places[0].0, places[0].1, color),
                    (
                        name_of(c),
                        places[1].0,
                        places[1].1,
                        ui.visuals().text_color(),
                    ),
                    (mb(c.size), places[2].0, places[2].1, weak),
                    (
                        why_of(c),
                        places[3].0,
                        places[3].1,
                        if ready_of(c) {
                            weak
                        } else {
                            ui.visuals().text_color()
                        },
                    ),
                ];
                crate::lookup_ui::paint_row(ui, rect, false, false, &cells);
                resp.on_hover_text(why_of(c));
            }
        });
    ui.horizontal(|ui| {
        if !app.tools.confirm_holding {
            if ui.add_enabled(!ready.is_empty() && !app.tools.busy, egui::Button::new(format!("Delete {} checked", originals(ready.len())))).clicked() {
                app.tools.confirm_holding = true;
            }
            if ui.add_enabled(!app.tools.busy, egui::Button::new("Check again")).clicked() {
                start_holding_check(app, &ctx, roots.values().cloned().collect());
            }
        } else {
            ui.colored_label(WARN, format!("Permanently delete {}? What was made from them passed the check; {kept} kept, not touched.", originals(ready.len())));
            if ui.button(egui::RichText::new("Yes, delete").color(WARN)).clicked() {
                app.tools.confirm_holding = false;
                app.tools.holding_check = None;
                let checks = checks.clone();
                app.tool_job(&ctx, "Emptying the holding area", move |_| {
                    let r = pack::empty_checked(&checks);
                    let mut msg = format!("Deleted {}, {} freed.", originals(r.deleted), mb(r.freed));
                    if let Some((name, why)) = r.kept.first() {
                        msg.push_str(&format!(" {} kept, first: {name}: {why}", r.kept.len()));
                    }
                    msg
                });
            }
            if ui.button("Cancel").clicked() {
                app.tools.confirm_holding = false;
            }
        }
    });
}

/// The whole library's folders to pack, without those with videos (which play only from a
/// folder), or its archives to unpack.
pub fn packable(conn: &pandeh_core::rusqlite::Connection, folders: bool) -> Vec<i64> {
    let sql = if folders {
        "SELECT id FROM galleries g WHERE missing=0 AND kind=0 AND NOT EXISTS
         (SELECT 1 FROM pages p WHERE p.gallery_id=g.id AND
          (p.filename LIKE '%.mp4' OR p.filename LIKE '%.webm' OR p.filename LIKE '%.mkv'
           OR p.filename LIKE '%.mov'))"
    } else {
        "SELECT id FROM galleries WHERE missing=0 AND kind=1"
    };
    conn.prepare(sql)
        .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
        .unwrap_or_default()
}

/// Most checks: see `ToolsUi::stop_tip`.
const STOP_CHECK: &str = "Stops after the file being read; what was found so far is kept";

impl ToolsUi {
    /// The holding area has changed: listed again when it is next shown.
    fn forget_holding(&mut self) {
        self.holding = None;
        self.holding_listing = None;
    }
}

/// List the held originals with their sizes, in the background.
fn list_holding(app: &mut App, ctx: &egui::Context, roots: Vec<PathBuf>) {
    app.tools.holding_listed += 1;
    let n = app.tools.holding_listed;
    app.tools.holding_listing = Some(n);
    let (tx, ctx) = (app.events_tx.clone(), ctx.clone());
    std::thread::spawn(move || {
        let held: Vec<(PathBuf, u64)> = roots.iter().flat_map(|r| pack::holding(r)).collect();
        let _ = tx.send(Event::JobDone(Box::new(move |app, _| {
            if app.tools.holding_listing == Some(n) {
                app.tools.holding_listing = None;
                app.tools.holding = Some(held);
            }
        })));
        ctx.request_repaint();
    });
}

/// "1 original", "3 originals".
fn originals(n: usize) -> String {
    format!("{n} original{}", if n == 1 { "" } else { "s" })
}

fn start_holding_check(app: &mut App, ctx: &egui::Context, roots: Vec<PathBuf>) {
    app.tools.busy = true;
    app.tools.holding_checking = true;
    app.tools.confirm_holding = false;
    app.tools.message = None;
    app.tools.can_stop = true;
    app.tools.stop_tip =
        "Stops after the original being read; the ones already checked can be deleted";
    app.tools.cancel.store(false, Ordering::Relaxed);
    let stop = app.tools.cancel.clone();
    let (tx, ctx) = (app.events_tx.clone(), ctx.clone());
    std::thread::spawn(move || {
        const WHAT: &str = "Checking the held originals against their copies";
        let _running = pandeh_core::log::begin("tools", WHAT);
        let _awake = pandeh_core::platform::keep_awake();
        let held: Vec<_> = roots.iter().map(|r| pack::holding(r)).collect();
        let total: usize = held.iter().map(Vec::len).sum();
        let mut checks: Vec<pack::HeldCheck> = Vec::with_capacity(total);
        for (root, held) in roots.iter().zip(held) {
            let before = checks.len();
            checks.extend(pack::check_held(root, held, &stop, &|n| {
                pandeh_core::log::progress(format!("{WHAT}: {} of {total}", before + n + 1));
            }));
        }
        let ready = checks
            .iter()
            .filter(|c| matches!(c.verdict, pack::Verdict::Ready(_)))
            .count();
        pandeh_core::log::info(
            "tools",
            format!(
                "Holding area: {ready} ready to delete, {} kept",
                checks.len() - ready
            ),
        );
        let _ = tx.send(Event::HoldingChecked(checks));
        ctx.request_repaint();
    });
}

fn backup_tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        if ui.add_enabled(!app.tools.busy, egui::Button::new("Export library")).clicked() {
            app.export_data(&ctx, None);
        }
        let targets = app.targets();
        if ui.add_enabled(!app.tools.busy && !targets.is_empty(), egui::Button::new(format!("Export the selection's data ({})", targets.len()))).clicked() {
            app.export_data(&ctx, Some(targets));
        }
        if ui.add_enabled(!app.tools.busy, egui::Button::new("Import library")).clicked() {
            if let Some(path) = crate::dialogs::pick_file("JSON", &["json"]) {
                let tx = app.events_tx.clone();
                app.tool_job(&ctx, "Importing a library export", move |conn| match export::import_library_from(conn, &path) {
                    Ok(r) => {
                        // Tag highlights may have come with it.
                        let _ = tx.send(Event::JobDone(Box::new(|app, ctx| app.styles_changed(ctx))));
                        format!("Imported metadata for {} galleries; {} entries had no matching gallery here.", r.matched, r.unmatched)
                    }
                    Err(e) => format!("Import failed: {e:#}"),
                });
            }
        }
    });
    backup_setting(app, ui);
    ui.separator();
    ui.strong("Export with metadata");
    ui.checkbox(
        &mut app.tools.export_cbz,
        "As .cbz archives (otherwise folders)",
    );
    let targets = app.targets();
    if ui
        .add_enabled(
            !targets.is_empty() && !app.tools.busy,
            egui::Button::new(format!("Export selection ({})", targets.len())),
        )
        .clicked()
    {
        app.export_copies(&ctx, targets);
    }
}

fn general_settings(app: &mut App, ui: &mut egui::Ui) {
    section(app, ui, "Links", "settings");
    crate::companion_ui::links_setting(app, ui);
    ui.separator();
    section(app, ui, "Titles", "settings");
    crate::listview::title_parts_settings(app, ui);
    ui.horizontal(|ui| {
        ui.label("Small text");
        let now = (!app.small_text_auto).then(crate::widgets::text_bump);
        let ctx = ui.ctx().clone();
        if ui
            .selectable_label(now.is_none(), "Automatic")
            .on_hover_text("+2 on a monitor 1440 pixels tall or more, normal below")
            .clicked()
            && now.is_some()
        {
            app.set_small_text(&ctx, None);
        }
        for (bump, label) in [(0.0, "Normal"), (1.0, "+1"), (2.0, "+2")] {
            if ui.selectable_label(now == Some(bump), label).clicked() && now != Some(bump) {
                app.set_small_text(&ctx, Some(bump));
            }
        }
    });
    ui.separator();
    section(app, ui, "When PandEH starts", "settings");
    crate::place::setting(app, ui);
    if ui
        .checkbox(&mut app.lookup.resume, "Carry on with the online lookup")
        .on_hover_text("If the lookup was running when PandEH closed, it continues once the startup scan is done. A lookup you paused, or a site stopped by a ban or a lost sign-in, stays stopped.")
        .changed()
    {
        app.save_setting("resume_lookup", (app.lookup.resume as u8).to_string());
    }
    if ui
        .checkbox(&mut app.downloads.resume, "Carry on with unfinished downloads")
        .on_hover_text("Downloads that were running or waiting when PandEH closed continue from where they stopped. Off: they wait, paused, until you resume them in Downloads.")
        .changed()
    {
        app.save_setting("resume_downloads", (app.downloads.resume as u8).to_string());
    }
    crate::whatsnew::setting(app, ui);
    crate::updates::setting(app, ui);
    ui.horizontal(|ui| {
        ui.label("Graphics card:");
        let mut gpu = app.tools.gpu.clone();
        // Automatic, then every card by its own name.
        let choices: Vec<crate::gpu::Choice> = std::iter::once(crate::gpu::Choice::Auto)
            .chain(
                crate::gpu::cards()
                    .into_iter()
                    .map(crate::gpu::Choice::Named),
            )
            .collect();
        egui::ComboBox::from_id_salt("gpu-choice")
            .selected_text(gpu.label())
            .show_ui(ui, |ui| {
                for c in choices {
                    let label = c.label();
                    ui.selectable_value(&mut gpu, c, label);
                }
            });
        if gpu != app.tools.gpu {
            app.save_setting("gpu", gpu.id());
            app.tools.gpu = gpu;
        }
        ui.weak("from the next start");
    });
    ui.separator();
    section(app, ui, "Notifications", "settings");
    crate::notify::settings(app, ui);
    if cfg!(windows) {
        ui.separator();
        section(app, ui, "Closing the window", "settings");
        crate::notify::close_setting(app, ui);
    }
    ui.separator();
    section(app, ui, "Privacy", "privacy");
    ui.horizontal(|ui| {
        let mut blur = app.privacy.blur;
        if crate::keys::KeyTip::key_tip(
            ui.checkbox(&mut blur, "Blur thumbnails"),
            &app.bindings,
            crate::keys::Action::ToggleBlur,
        )
        .changed()
        {
            app.toggle_blur();
        }
    });
    ui.horizontal(|ui| {
        ui.label(if app.privacy.password.is_some() {
            "Launch password is set. New password:"
        } else {
            "Launch password:"
        });
        ui.add(
            egui::TextEdit::singleline(&mut app.tools.new_password)
                .password(true)
                .desired_width(160.0),
        );
        if ui
            .add_enabled(!app.tools.new_password.is_empty(), egui::Button::new("Set"))
            .clicked()
        {
            let salt = format!("{:016x}", fastrand::u64(..));
            let stored = format!("{salt}:{}", hash_password(&salt, &app.tools.new_password));
            app.tools.new_password.clear();
            app.save_setting("password", stored.clone());
            app.privacy.password = Some(stored);
            app.tools.message = Some(
                "Launch password set. It gates the app only; it does not encrypt the library."
                    .into(),
            );
        }
        if app.privacy.password.is_some() && ui.button("Remove").clicked() {
            app.save_setting("password", String::new());
            app.privacy.password = None;
        }
    });
}

fn reader_settings(app: &mut App, ui: &mut egui::Ui) {
    section(app, ui, "Reader", "reader");
    egui::Grid::new("reader-settings")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Fit");
            let mut fit = app.fit;
            egui::ComboBox::from_id_salt("set-fit")
                .selected_text(fit.label())
                .width(260.0)
                .show_ui(ui, |ui| {
                    for f in pandeh_core::pages::Fit::ALL {
                        ui.selectable_value(&mut fit, f, f.label());
                    }
                });
            if fit != app.fit {
                app.set_fit(fit);
            }
            ui.end_row();

            ui.label("Page layout");
            let mut mode = app.mode;
            let name = |m: crate::reader::Mode| match m {
                crate::reader::Mode::Single => "Single page",
                crate::reader::Mode::Double => "Double page",
                crate::reader::Mode::Continuous => "Continuous scroll",
            };
            egui::ComboBox::from_id_salt("set-mode")
                .selected_text(name(mode))
                .width(260.0)
                .show_ui(ui, |ui| {
                    for m in [
                        crate::reader::Mode::Single,
                        crate::reader::Mode::Double,
                        crate::reader::Mode::Continuous,
                    ] {
                        ui.selectable_value(&mut mode, m, name(m));
                    }
                });
            if mode != app.mode {
                app.set_mode(mode);
            }
            ui.end_row();

            ui.label("Resampling filter");
            let mut filter = app.filter;
            egui::ComboBox::from_id_salt("set-filter")
                .selected_text(filter.label())
                .width(260.0)
                .show_ui(ui, |ui| {
                    for f in pandeh_core::decode::Filter::ALL {
                        ui.selectable_value(&mut filter, f, f.label());
                    }
                });
            if filter != app.filter {
                app.filter = filter;
                app.save_setting("scale_filter", filter.id().to_string());
            }
            ui.end_row();

            ui.label("Neural upscaler");
            let mut up = app.upscaler;
            egui::ComboBox::from_id_salt("set-upscaler")
                .selected_text(up.label())
                .width(260.0)
                .show_ui(ui, |ui| {
                    for (i, u) in pandeh_core::upscale::Upscaler::ALL.into_iter().enumerate() {
                        if i == 0 || app.upscalers_found[i] {
                            ui.selectable_value(&mut up, u, u.label());
                        } else {
                            ui.add_enabled(
                                false,
                                egui::Button::selectable(
                                    false,
                                    format!("{} (not installed, see below)", u.label()),
                                ),
                            );
                        }
                    }
                });
            if up != app.upscaler {
                app.upscaler = up;
                app.save_setting("upscaler", up.id().to_string());
            }
            ui.end_row();
        });
    ui.horizontal(|ui| {
        use crate::keys::KeyTip;
        if ui.checkbox(&mut app.rtl, "Right to left").key_tip(&app.bindings, crate::keys::Action::ToggleRtl).changed() {
            app.save_setting("rtl", (app.rtl as u8).to_string());
        }
        if ui.checkbox(&mut app.strip, "Page thumbnail strip").key_tip(&app.bindings, crate::keys::Action::PageStrip).changed() {
            app.save_setting("strip", (app.strip as u8).to_string());
        }
        let mut hover = app.strip_hover;
        ui.add_enabled_ui(app.strip, |ui| {
            egui::ComboBox::from_id_salt("strip-hover")
                .selected_text(if hover { "When the pointer is near the bottom" } else { "Always" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut hover, false, "Always").on_hover_text("Below the page, which is fitted to the room left");
                    ui.selectable_value(&mut hover, true, "When the pointer is near the bottom").on_hover_text("Over the bottom of the page while the pointer is there; the page has the whole window otherwise");
                });
        });
        if hover != app.strip_hover {
            app.strip_hover = hover;
            app.save_setting("strip_hover", (hover as u8).to_string());
        }
    });
    let mut own = app.reader_window;
    if ui
        .checkbox(&mut own, "Read in a window of its own")
        .on_hover_text("Galleries open in a separate window, which can go to another monitor while the library stays in this one. Closing it closes the gallery; where it was is remembered.")
        .changed()
    {
        app.set_reader_window(own);
    }
    ui.indent("follow-reader", |ui| {
        crate::lookup_ui::follow_reader_setting(app, ui)
    });
    if ui
        .checkbox(&mut app.scaled_decode, "Decode large pages at screen size")
        .on_hover_text("Big JPEG and WebP pages are decoded at about the size they are shown, which opens galleries and turns pages faster. The page is read again when you zoom in. Off shows the full decode.")
        .changed()
    {
        app.save_setting("scaled_decode", (app.scaled_decode as u8).to_string());
    }
    if ui
        .checkbox(&mut app.pause_at_end, "Stop at the start and end of a gallery")
        .on_hover_text("On the last page, the next page key (or a slideshow) stops there and says so; on the first, the previous page key does. Let go and press again to open the next (or previous) gallery, so holding a key down does not run into it.")
        .changed()
    {
        app.save_setting("pause_at_end", (app.pause_at_end as u8).to_string());
    }
    if ui
        .checkbox(&mut app.skip_marked, "Skip galleries marked for deletion")
        .on_hover_text("Next and previous gallery, Random and Shuffle pass over those in the delete queue. They still show in the library and open from there. Playlists play all they hold, and a search for internal:marked_for_deletion goes through them.")
        .changed()
    {
        app.save_setting("skip_marked", (app.skip_marked as u8).to_string());
    }
    // The on-screen display: where, what, and how it looks.
    let mut osd = app.osd;
    ui.horizontal(|ui| {
        ui.label("On-screen info:");
        let name = |c: Option<bool>| match c {
            None => "Off",
            Some(false) => "Top left",
            Some(true) => "Top right",
        };
        egui::ComboBox::from_id_salt("osd-corner").selected_text(name(osd.corner)).show_ui(ui, |ui| {
            for c in [None, Some(false), Some(true)] {
                ui.selectable_value(&mut osd.corner, c, name(c));
            }
        })
        .response
        .on_hover_text("Page count, file name and the rest over the page, in a top corner. Off shows only the page number, small, at the bottom right in fullscreen.");
        ui.add_enabled_ui(osd.corner.is_some(), |ui| {
            egui::ComboBox::from_id_salt("osd-style").selected_text(if osd.boxed { "Box" } else { "Text line" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut osd.boxed, true, "Box").on_hover_text("A rounded box with a line each, as a video player shows");
                ui.selectable_value(&mut osd.boxed, false, "Text line").on_hover_text("One line of text on a dark strip, the folder and file as one path then [page/pages], as an image viewer shows");
            });
        });
    });
    ui.add_enabled_ui(osd.corner.is_some(), |ui| {
        ui.indent("osd-options", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Shows:");
                ui.checkbox(&mut osd.pages, "Page count");
                ui.checkbox(&mut osd.file, "File name");
                ui.checkbox(&mut osd.path, "Folder");
                ui.checkbox(&mut osd.title, "Title");
                ui.checkbox(&mut osd.size, "Size and zoom");
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut osd.brief, "Only for a few seconds after a page turns").on_hover_text("Then it fades out, until the next page or gallery");
                ui.checkbox(&mut osd.windowed, "In a window too").on_hover_text("Not only in fullscreen");
            });
            ui.horizontal(|ui| {
                ui.label(if osd.boxed { "Box:" } else { "Background:" });
                ui.add(egui::Slider::new(&mut osd.back, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
                    .on_hover_text("How solid it is: 0% leaves the text alone, outlined, 100% hides the page under it");
                ui.label("Text:");
                ui.add(egui::Slider::new(&mut osd.fore, 0.2..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0))).on_hover_text("How solid the text is");
            });
            ui.horizontal(|ui| {
                ui.label("Text size:");
                ui.add(egui::Slider::new(&mut osd.text, 10.0..=36.0).step_by(1.0));
                if !osd.boxed {
                    ui.label("Color:");
                    egui::ComboBox::from_id_salt("osd-color").selected_text(crate::reader::Osd::COLORS[osd.color as usize].0).show_ui(ui, |ui| {
                        for (i, (n, _)) in crate::reader::Osd::COLORS.iter().enumerate() {
                            ui.selectable_value(&mut osd.color, i as u8, *n);
                        }
                    });
                }
            });
        });
    });
    if osd != app.osd {
        app.osd = osd;
        app.save_setting("osd", osd.to_setting());
    }
    ui.horizontal(|ui| {
        ui.label("Page progress bar:");
        let mut bar = app.progress_bar;
        egui::ComboBox::from_id_salt("progress-bar")
            .selected_text(bar.label())
            .show_ui(ui, |ui| {
                for b in crate::reader::ProgressBar::ALL {
                    ui.selectable_value(&mut bar, b, b.label());
                }
            });
        if bar != app.progress_bar {
            app.set_progress_bar(bar);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Mouse on the page:");
        let mut turns = app.click_turns;
        egui::ComboBox::from_id_salt("click-turns")
            .selected_text(if turns {
                "Left click back, right click forward"
            } else {
                "Click the left or right third"
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut turns, true, "Left click back, right click forward");
                ui.selectable_value(&mut turns, false, "Click the left or right third")
                    .on_hover_text(
                        "Right click goes back to the library; double-click is fullscreen",
                    );
            });
        if turns != app.click_turns {
            app.click_turns = turns;
            app.save_setting("click_turns", (turns as u8).to_string());
        }
    });
    ui.horizontal(|ui| {
        let keys = [
            app.bindings.key(crate::keys::Action::SkipForward),
            app.bindings.key(crate::keys::Action::SkipBack),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" / ");
        let resp = ui.label("Skip ahead / back");
        if !keys.is_empty() {
            resp.on_hover_text(format!("Shortcut: {keys}"));
        }
        let mut n = app.skip_pages;
        if ui
            .add(egui::DragValue::new(&mut n).range(1..=500))
            .changed()
        {
            app.skip_pages = n;
            app.save_setting("skip_pages", n.to_string());
        }
        ui.label("pages");
    });
    ui.horizontal(|ui| {
        ui.label("Slideshow: next page every");
        if ui
            .add(
                egui::DragValue::new(&mut app.tools.slideshow_secs)
                    .range(0.5..=600.0)
                    .speed(0.1),
            )
            .changed()
        {
            app.save_setting("slideshow_secs", app.tools.slideshow_secs.to_string());
        }
        ui.label("seconds")
            .on_hover_text(app.bindings.tip(crate::keys::Action::Slideshow));
    });
    ui.separator();

    section(app, ui, "Neural upscalers", "reader");
    upscaler_installs(app, ui);
    ui.add_space(4.0);
    upscaler_rest(app, ui);
}

/// Each neural upscaler, installed or with Install: here and in the setup wizard.
pub(crate) fn upscaler_installs(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut install = None;
    for (i, u) in pandeh_core::upscale::Upscaler::ALL
        .into_iter()
        .enumerate()
        .skip(1)
    {
        ui.horizontal(|ui| {
            ui.label(u.label());
            if app.upscalers_found[i] {
                ui.weak(if app.upscaler == u { "installed, in use" } else { "installed" });
                if ui.small_button("Reinstall").clicked() && app.installing.is_none() {
                    install = Some(u);
                }
            } else if app.installing == Some(u) {
                crate::widgets::spinner(ui);
                ui.weak("downloading… (40-50 MB, this can take a few minutes)");
            } else if ui.add_enabled(app.installing.is_none(), egui::Button::new("Install")).on_hover_text("Downloads this program from its GitHub release page, checks that it is the file expected, and unpacks it into the app data folder").clicked() {
                install = Some(u);
            }
        });
    }
    if let Some(u) = install {
        app.install_upscaler(&ctx, u);
    }
}

fn upscaler_rest(app: &mut App, ui: &mut egui::Ui) {
    let mut keep = pandeh_core::upscale::Keep::from_id(&app.tools.upscale_keep);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("Upscaled pages:");
        egui::ComboBox::from_id_salt("upscale-keep")
            .selected_text(keep.label())
            .width(250.0)
            .show_ui(ui, |ui| {
                for k in pandeh_core::upscale::Keep::ALL {
                    changed |= ui.selectable_value(&mut keep, k, k.label()).changed();
                }
            });
        if keep == pandeh_core::upscale::Keep::Limit {
            changed |= ui
                .add(
                    egui::DragValue::new(&mut app.tools.upscale_mb)
                        .range(50..=200_000)
                        .speed(10),
                )
                .changed();
            ui.label("MB");
        }
        // Counting files every frame would be wasteful; a few times a second is plenty.
        let now = ui.input(|i| i.time);
        let id = egui::Id::unique("upscaled-bytes");
        let (at, bytes) = ui
            .data(|d| d.get_temp::<(f64, u64)>(id))
            .unwrap_or((-10.0, 0));
        let bytes = if now - at > 2.0 {
            let b = pandeh_core::upscale::cache_bytes();
            ui.data_mut(|d| d.insert_temp(id, (now, b)));
            b
        } else {
            bytes
        };
        ui.weak(format!(
            "· {:.0} MB in use",
            bytes as f64 / (1 << 20) as f64
        ));
    });
    if changed {
        app.tools.upscale_keep = keep.id().to_string();
        app.save_setting("upscale_keep", app.tools.upscale_keep.clone());
        app.save_setting("upscale_mb", app.tools.upscale_mb.to_string());
        pandeh_core::upscale::set_policy(keep, app.tools.upscale_mb << 20);
        app.discard_upscaled();
    }
    if ui.checkbox(&mut app.tools.upscale_visible_only, "Upscale only the page on screen").on_hover_text("Off: the whole gallery is upscaled ahead of time, from the page you are on, so turning the page is instant.\nOn: nothing is upscaled until it is shown; each page appears plain first and sharpens a moment later.").changed() {
        app.save_setting("upscale_visible_only", (app.tools.upscale_visible_only as u8).to_string());
        app.restart_upscale_ahead();
    }
    let mut quality = false;
    ui.horizontal(|ui| {
        ui.label("Noise reduction");
        let d = &mut app.tools.upscale_denoise;
        egui::ComboBox::from_id_salt("upscale-denoise").selected_text(pandeh_core::upscale::DENOISE_LABELS[*d as usize % 4]).show_ui(ui, |ui| {
            for (i, l) in pandeh_core::upscale::DENOISE_LABELS.iter().enumerate() {
                quality |= ui.selectable_value(d, i as u8, *l).changed();
            }
        })
        .response
        .on_hover_text("How much JPEG noise waifu2x and Real-CUGAN smooth away. Stronger is cleaner but softer.\nReal-ESRGAN (anime) has no choice here.\nPages already upscaled with another setting are done again when shown.");
    });
    quality |= ui
        .checkbox(&mut app.tools.upscale_tta, "Extra quality")
        .on_hover_text("Each part of the page is upscaled eight times, turned and flipped, and averaged: slightly cleaner edges, about eight times slower")
        .changed();
    if quality {
        app.save_setting("upscale_denoise", app.tools.upscale_denoise.to_string());
        app.save_setting("upscale_tta", (app.tools.upscale_tta as u8).to_string());
        pandeh_core::upscale::set_quality(app.tools.upscale_denoise, app.tools.upscale_tta);
        app.restart_upscale_ahead();
    }
    ui.horizontal(|ui| {
        ui.label("Give up on a page after");
        let label = |secs: u64| match secs {
            0 => "No limit".to_string(),
            s if s % 60 == 0 => format!("{} min", s / 60),
            s => format!("{s} s"),
        };
        let mut secs = app.tools.upscale_timeout;
        egui::ComboBox::from_id_salt("upscale-timeout").selected_text(label(secs)).show_ui(ui, |ui| {
            for s in [30, 60, 120, 300, 600, 0] {
                ui.selectable_value(&mut secs, s, label(s));
            }
        })
        .response
        .on_hover_text("An upscaler that is still running after this long is stopped, and the page is shown with the ordinary filter instead.\nIt is not tried again on that page until the app restarts or this is changed.");
        if secs != app.tools.upscale_timeout {
            app.tools.upscale_timeout = secs;
            app.save_setting("upscale_timeout", secs.to_string());
            pandeh_core::upscale::set_timeout(secs);
        }
    });
    ui.horizontal(|ui| {
        if ui.button("Clear upscaled pages").clicked() {
            std::thread::spawn(|| {
                pandeh_core::upscale::clear_cache();
            });
            app.tools.message = Some("Upscaled pages removed.".into());
        }
        if ui.button("Open upscalers folder").clicked() {
            let dir = pandeh_core::upscale::folder();
            let _ = std::fs::create_dir_all(&dir);
            crate::reader::open_external(&dir);
        }
    });
}

fn library_settings(app: &mut App, ui: &mut egui::Ui) {
    section(app, ui, "Library", "settings");
    if ui
        .checkbox(&mut app.tools.ignore_sizes, "Ignore file sizes")
        .on_hover_text("Check this setting on if your library is mostly scraped, disables size comparison when linked.")
        .changed()
    {
        app.save_setting(pandeh_core::status::IGNORE_SIZES, (app.tools.ignore_sizes as u8).to_string());
        // The markers shown in the details panel follow at once.
        app.tags_changed_all();
    }
    if app.roots.values().any(|r| r.role == db::RootRole::Inbox) {
        if ui
            .checkbox(
                &mut app.tools.move_finished,
                "Move a gallery from the inbox to the library when it is finished",
            )
            .changed()
        {
            app.save_setting("move_finished", (app.tools.move_finished as u8).to_string());
        }
        let mut libs: Vec<(i64, String)> = app
            .roots
            .values()
            .filter(|r| r.role == db::RootRole::Library)
            .map(|r| (r.id, r.name.clone()))
            .collect();
        libs.sort();
        // Moving them all at once is a button in the library, shown while an inbox folder is chosen.
        if libs.len() > 1 {
            ui.horizontal(|ui| {
                ui.label("Move to");
                let mut dest = app.move_dest().unwrap_or(0);
                let name = libs
                    .iter()
                    .find(|l| l.0 == dest)
                    .map_or(String::new(), |l| l.1.clone());
                egui::ComboBox::from_id_salt("move-dest")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (id, name) in &libs {
                            ui.selectable_value(&mut dest, *id, name);
                        }
                    });
                if Some(dest) != app.move_dest() {
                    app.tools.move_dest = dest;
                    app.save_setting("move_dest", dest.to_string());
                }
            });
        }
    }
    // Random and Shuffle (the buttons in the library's top bar).
    let mut opts_changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label("Random and Shuffle:");
        let r = &mut app.org.random;
        opts_changed |= ui.checkbox(&mut r.unread_only, "unread only").changed();
        opts_changed |= ui
            .checkbox(&mut r.weight_rating, "favor higher ratings")
            .changed();
        ui.label("skip anything opened in the last");
        opts_changed |= ui
            .add(egui::DragValue::new(&mut r.exclude_recent_days).range(0..=3650))
            .changed();
        ui.label("days (0 = off)");
    });
    if opts_changed {
        app.org.reset_shuffle_draws();
        app.save_random_opts();
    }
    ui.horizontal(|ui| {
        ui.label("Rescan in the background every");
        if ui
            .add(egui::DragValue::new(&mut app.bulk.rescan_minutes).range(0..=1440))
            .changed()
        {
            app.save_setting("rescan_minutes", app.bulk.rescan_minutes.to_string());
        }
        ui.label("minutes (0 = off)");
    });
}

fn data_settings(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    section(app, ui, "Data folder", "data");
    data_folder_settings(app, ui);
    ui.separator();

    section(app, ui, "Local page cache", "settings");
    let (used, _) = pagecache::usage();
    ui.horizontal(|ui| {
        ui.label("Size limit");
        if ui
            .add(egui::DragValue::new(&mut app.tools.cache_gb).range(0..=2000))
            .changed()
        {
            app.save_setting("cache_gb", app.tools.cache_gb.to_string());
            pagecache::set_cap(app.tools.cache_gb << 30);
        }
        ui.label(format!("GB (0 = off) · {} in use", mb(used)));
        if ui.button("Clear").clicked() {
            std::thread::spawn(pagecache::clear);
        }
    });
    let p = app.tools.prefetch.clone();
    if p.running.load(Ordering::Relaxed) {
        ui.horizontal(|ui| {
            crate::widgets::spinner(ui);
            ui.label(format!(
                "Prefetching… {} of {} pages",
                p.done.load(Ordering::Relaxed),
                p.total.load(Ordering::Relaxed)
            ));
            if ui.button("Stop").clicked() {
                p.cancel.store(true, Ordering::Relaxed);
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
    } else {
        ui.horizontal(|ui| {
            if ui.button(format!("Prefetch the current list ({} galleries)", app.ids.len())).on_hover_text("Downloads every page of the galleries now listed in the grid (a collection, a search, …) into the cache. Only galleries in folders whose pages are cached (Library folders)").clicked() {
                let ids = app.ids.clone();
                app.start_prefetch(&ctx, ids);
            }
            if ui.button("Prefetch the inbox").clicked() {
                let ids: Vec<i64> = app
                    .conn
                    .prepare("SELECT g.id FROM galleries g JOIN roots r ON r.id=g.root_id WHERE r.role='inbox' AND g.missing=0")
                    .and_then(|mut st| st.query_map([], |r| r.get(0))?.collect())
                    .unwrap_or_default();
                app.start_prefetch(&ctx, ids);
            }
        });
        let (done, failed) = (
            p.done.load(Ordering::Relaxed),
            p.failed.load(Ordering::Relaxed),
        );
        if done > 0 {
            ui.weak(format!(
                "Last prefetch: {done} pages, {failed} could not be read."
            ));
        }
    }
    if ui
        .checkbox(&mut app.tools.prefetch_inbox, "Keep the inbox prefetched")
        .on_hover_text("After every scan, the inbox's galleries are prefetched, newest first, so new downloads read without waiting. When the inbox is bigger than the cache, the newest that fit in three quarters of it are kept, leaving room for the rest.")
        .changed()
    {
        app.save_setting("prefetch_inbox", (app.tools.prefetch_inbox as u8).to_string());
        if app.tools.prefetch_inbox {
            app.keep_inbox_prefetched(&ctx);
        }
    }
    if let (true, Some((n, bytes, fit))) = (app.tools.prefetch_inbox, app.tools.inbox_fit) {
        ui.weak(if fit >= n {
            format!("The inbox: {n} galleries, {}, all kept prefetched.", mb(bytes))
        } else {
            format!("The inbox: {n} galleries, {}; the cache is {} GB, so the newest {fit} are kept prefetched.", mb(bytes), app.tools.cache_gb)
        });
    }
    ui.separator();

    section(app, ui, "Memory", "settings");
    if ui
        .checkbox(&mut app.tools.free_memory, "Free memory when not reading")
        .on_hover_text("The pages you read stay in memory, up to about 670 MB, so turning back to them is instant. On: they are let go 3 minutes after the reader is closed, or 10 seconds after the window is minimized or closed to the notification area. Opening one of those galleries again then reads its pages again. Off: they stay until PandEH closes.")
        .changed()
    {
        app.save_setting("free_memory", (app.tools.free_memory as u8).to_string());
    }
    let mut now = format!("In use now: {} of pages", mb(app.loader.held() as u64));
    if let Some(r) = app
        .gpu_device
        .as_ref()
        .and_then(|d| d.generate_allocator_report())
    {
        now += &format!(
            "; {} of graphics memory, {} of it thumbnails",
            mb(r.total_reserved_bytes),
            mb(app.tex.held() as u64)
        );
    }
    ui.weak(now);
}

/// A Settings section's heading, with a "?" to its Help topic.
fn section(app: &mut App, ui: &mut egui::Ui, title: &str, topic: &str) {
    ui.horizontal(|ui| {
        ui.strong(title);
        crate::help::link(app, ui, topic);
    });
}

impl App {
    /// Ask to delete these galleries now (a confirmation window follows).
    pub fn ask_delete(&mut self, ids: Vec<i64>) {
        let roots = self.root_paths();
        let share_trash = self.tools.share_trash_folder;
        let mut rows = Vec::new();
        for gid in ids {
            let Some(card) = self.card(gid) else { continue };
            let Some(root) = roots.get(&card.g.root_id).cloned() else {
                continue;
            };
            rows.push(DeleteRow {
                gid,
                name: self.shown_title(&card.g),
                size: card.g.size_bytes as u64,
                mode: trash::mode_for(&root, share_trash),
                root,
            });
        }
        if !rows.is_empty() {
            self.tools.delete_now = Some(DeleteAsk { rows, queue: false });
        }
    }

    /// The same for galleries in the delete queue: one of them, or the `whole` queue.
    fn ask_delete_queued(&mut self, list: &[Queued], whole: bool) {
        let roots = self.root_paths();
        let share_trash = self.tools.share_trash_folder;
        let mut rows = Vec::new();
        for q in list {
            let Some(root) = roots.get(&q.root_id).cloned() else {
                continue;
            };
            let name = self
                .card(q.gallery_id)
                .map_or_else(|| q.title.clone(), |c| self.shown_title(&c.g));
            rows.push(DeleteRow {
                gid: q.gallery_id,
                name,
                size: q.size_bytes as u64,
                mode: trash::mode_for(&root, share_trash),
                root,
            });
        }
        if rows.is_empty() {
            self.tools.message =
                Some("Nothing to delete: the library folder isn't known any more.".into());
        } else {
            self.tools.delete_now = Some(DeleteAsk { rows, queue: whole });
        }
    }
}

/// Galleries waiting for a yes in the delete window, as they were when it was asked.
struct DeleteAsk {
    rows: Vec<DeleteRow>,
    /// The whole delete queue: it runs as a tool's job, with its progress in Tools.
    queue: bool,
}

struct DeleteRow {
    gid: i64,
    name: String,
    size: u64,
    root: PathBuf,
    mode: DeleteMode,
}

/// The two buttons every window that deletes files ends with: Some(true) to delete.
pub(crate) fn delete_buttons(ui: &mut egui::Ui) -> Option<bool> {
    let mut choice = None;
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui
            .button(egui::RichText::new("Yes, delete").color(WARN))
            .clicked()
        {
            choice = Some(true);
        }
        ui.add_space(24.0);
        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            choice = Some(false);
        }
    });
    choice
}

/// Delete them, one after another, and say how it went.
fn delete_all(conn: &pandeh_core::rusqlite::Connection, rows: Vec<DeleteRow>) -> (bool, String) {
    let (mut ok, mut failed) = (0, Vec::new());
    for r in rows {
        match trash::delete_gallery(conn, r.gid, &r.root, r.mode) {
            Ok(()) => ok += 1,
            Err(e) => failed.push(format!("{e:#}")),
        }
    }
    if failed.is_empty() {
        (true, format!("Deleted {}.", galleries(ok)))
    } else {
        (
            false,
            format!("Deleted {ok}; {} failed: {}", failed.len(), failed[0]),
        )
    }
}

/// The confirmation for deleting galleries, from the details panel, the right-click menu or
/// the delete queue: what goes, and where (the Recycle Bin, or on a network share as the
/// delete queue's setting says).
pub fn delete_window(app: &mut App, ctx: &egui::Context) {
    let Some(ask) = app.tools.delete_now.take() else {
        return;
    };
    let rows = &ask.rows;
    let choice = egui::Modal::new(egui::Id::unique("delete-now")).show(ctx, |ui| {
        ui.set_max_width(480.0);
        let total: u64 = rows.iter().map(|r| r.size).sum();
        ui.heading(if rows.len() == 1 {
            "Delete this gallery?".to_string()
        } else {
            format!("Delete {}?", galleries(rows.len()))
        });
        ui.add_space(4.0);
        for r in rows.iter().take(8) {
            ui.label(format!("{}  ({})", r.name, mb(r.size)));
        }
        if rows.len() > 8 {
            ui.weak(format!("… and {} more", rows.len() - 8));
        }
        ui.add_space(6.0);
        let permanent = rows
            .iter()
            .filter(|r| r.mode == DeleteMode::Permanent)
            .count();
        let to_share_trash = rows
            .iter()
            .filter(|r| r.mode == DeleteMode::TrashFolder)
            .count();
        if permanent > 0 {
            let what = if rows.len() == 1 {
                "It is on a network share".to_string()
            } else {
                format!("{permanent} of these are on a network share")
            };
            ui.colored_label(
                WARN,
                format!(
                    "{what} and will be deleted PERMANENTLY: no restoring from the Recycle Bin."
                ),
            );
        }
        if to_share_trash > 0 {
            let what = if rows.len() == 1 {
                "It is on a network share and goes".to_string()
            } else {
                format!("{to_share_trash} on a network share go")
            };
            ui.label(format!(
                "{what} to the share's hidden trash folder (emptied after {} days).",
                trash::TRASH_DAYS
            ));
        }
        if permanent + to_share_trash < rows.len() {
            ui.label("The files go to the Recycle Bin.");
        }
        ui.weak(format!(
            "Removed from the library with {} tags and reading progress. {}",
            if rows.len() == 1 { "its" } else { "their" },
            mb(total)
        ));
        delete_buttons(ui)
    });
    match choice.inner {
        Some(true) => {
            let DeleteAsk { rows, queue } = ask;
            // A gallery being read is closed first.
            let open = app.reader.as_ref().map(|r| r.g.id);
            if rows.iter().any(|r| Some(r.gid) == open) {
                app.close_reader(ctx);
            }
            let what = format!("Deleting {}", galleries(rows.len()));
            if queue {
                app.tool_job(ctx, &what, move |conn| delete_all(conn, rows).1);
                return;
            }
            for r in &rows {
                app.tools.queued_ids.remove(&r.gid);
            }
            app.status = Some(format!("{what}…"));
            let (tx, ctx2) = (app.events_tx.clone(), ctx.clone());
            app.worker.run(move |conn| {
                let (all, msg) = delete_all(conn, rows);
                pandeh_core::log::add(
                    if all {
                        pandeh_core::log::Level::Info
                    } else {
                        pandeh_core::log::Level::Warn
                    },
                    "tools",
                    msg.clone(),
                );
                let _ = tx.send(Event::Deleted(msg));
                let _ = tx.send(Event::DataChanged);
                ctx2.request_repaint();
            });
        }
        Some(false) => {}
        None => app.tools.delete_now = Some(ask),
    }
}

/// The same question for a wrongly named file (Problems → Delete file): the file to delete,
/// once the answer is yes.
fn delete_file_window(
    app: &mut App,
    ctx: &egui::Context,
    roots: &std::collections::HashMap<i64, PathBuf>,
) -> Option<problems::Problem> {
    let p = app.tools.delete_file.take()?;
    let mode = roots
        .get(&p.root_id)
        .map(|r| trash::mode_for(r, app.tools.share_trash_folder))?;
    let choice = egui::Modal::new(egui::Id::unique("delete-file")).show(ctx, |ui| {
        ui.set_max_width(480.0);
        ui.heading("Delete this file?");
        ui.add_space(4.0);
        ui.label(&p.filename);
        ui.weak(&p.title);
        ui.add_space(6.0);
        match mode {
            DeleteMode::Permanent => {
                ui.colored_label(WARN, "It is on a network share and will be deleted PERMANENTLY: no restoring from the Recycle Bin.");
            }
            DeleteMode::TrashFolder => {
                ui.label(format!("It is on a network share and goes to the share's hidden trash folder (emptied after {} days).", trash::TRASH_DAYS));
            }
            DeleteMode::RecycleBin => {
                ui.label("The file goes to the Recycle Bin.");
            }
        }
        ui.weak(format!("{} stays, and the gallery is scanned again.", p.detail));
        delete_buttons(ui)
    });
    match choice.inner {
        Some(true) => return Some(p),
        Some(false) => {}
        None => app.tools.delete_file = Some(p),
    }
    None
}

/// Settings → Data folder: where the database, thumbnails, page cache, logs and backups are,
/// on what kind of drive, and moving them (at the next start).
pub fn data_folder_settings(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let dir = pandeh_core::paths::data_dir();
    let kind = pandeh_core::platform::drive_kind(&dir);
    ui.label(if app.tools.backup_dir.is_empty() {
        "The database, thumbnails, page cache, logs and backups are kept in:"
    } else {
        "The database, thumbnails, page cache and logs are kept in:"
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::Label::new(egui::RichText::new(dir.display().to_string()).monospace())
                .selectable(true),
        );
        ui.weak(format!("({})", kind.label()));
        if ui.small_button("Open").clicked() {
            crate::reader::open_external(&dir);
        }
    });
    if kind == pandeh_core::platform::DriveKind::Hdd {
        ui.colored_label(WARN, "This is a hard disk: moving the data folder to an SSD makes the library, searching and thumbnails a good deal faster.");
    }
    if pandeh_core::paths::set_by_environment() {
        ui.weak("Chosen by the PANDEH_DATA environment variable: change it there.");
        return;
    }
    if let Some(to) = pandeh_core::paths::pending_move() {
        ui.colored_label(
            WARN,
            format!("Moves to {} when PandEH starts next.", to.display()),
        );
        ui.horizontal(|ui| {
            if ui
                .button("Restart now")
                .on_hover_text(
                    "Closes PandEH and opens it again; the data moves before anything is opened",
                )
                .clicked()
            {
                app.restart(&ctx);
            }
            if ui.button("Cancel the move").clicked() {
                pandeh_core::paths::cancel_move();
            }
        });
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Move")
            .on_hover_text("Choose an empty folder (on a fast SSD, say). Everything in the data folder moves there when PandEH starts next, and is found there from then on.")
            .clicked()
        {
            if let Some(picked) = crate::dialogs::pick_folder() {
                // An empty folder, or one already named for it, is used as it is; else a
                // PandEH folder inside it.
                let empty = std::fs::read_dir(&picked).map(|mut d| d.next().is_none()).unwrap_or(true);
                let named = picked.file_name().is_some_and(|n| n.eq_ignore_ascii_case("PandEH"));
                let to = if empty || named { picked } else { picked.join("PandEH") };
                match pandeh_core::paths::request_move(&to) {
                    Ok(()) => app.status = Some(format!("The data folder moves to {} when PandEH starts next.", to.display())),
                    Err(e) => app.status = Some(format!("Could not arrange the move: {e:#}")),
                }
            }
        }
        let standard = pandeh_core::paths::standard_dir();
        if dir != standard && ui.button("Back to the standard folder").on_hover_text(standard.display().to_string()).clicked() {
            if let Err(e) = pandeh_core::paths::request_move(&standard) {
                app.status = Some(format!("Could not arrange the move: {e:#}"));
            }
        }
    });
}

impl App {
    /// "Keep the inbox prefetched": after a scan, the inbox's galleries in cached folders,
    /// newest first, as many as fit in three quarters of the cache (the rest is left for
    /// whatever else is read). Pages already cached are not read again.
    pub fn keep_inbox_prefetched(&mut self, ctx: &egui::Context) {
        let cap = self.tools.cache_gb << 30;
        if !self.tools.prefetch_inbox
            || cap == 0
            || self.tools.prefetch.running.load(Ordering::Relaxed)
        {
            return;
        }
        let rows: Vec<(i64, i64, i64)> = self
            .conn
            .prepare("SELECT g.id, g.size_bytes, g.root_id FROM galleries g JOIN roots r ON r.id=g.root_id WHERE r.role='inbox' AND g.missing=0 ORDER BY g.added_at DESC")
            .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
            .unwrap_or_default();
        let rows: Vec<(i64, i64)> = rows
            .into_iter()
            .filter(|r| self.cacheable.contains(&r.2))
            .map(|r| (r.0, r.1))
            .collect();
        let room = cap / 4 * 3;
        let (mut used, mut ids) = (0u64, Vec::new());
        for (id, size) in &rows {
            let size = (*size).max(0) as u64;
            if used + size > room {
                break;
            }
            used += size;
            ids.push(*id);
        }
        let total: u64 = rows.iter().map(|r| r.1.max(0) as u64).sum();
        self.tools.inbox_fit = Some((rows.len(), total, ids.len()));
        if !ids.is_empty() {
            self.start_prefetch(ctx, ids);
        }
    }
}

/// A selection of both folders and archives sent to pack / unpack: which to do.
pub fn pack_choice_window(app: &mut App, ctx: &egui::Context) {
    let Some(ids) = app.tools.pack_choice.clone() else {
        return;
    };
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let (folders, archives): (i64, i64) = app
        .conn
        .query_row(&format!("SELECT COALESCE(SUM(kind=0), 0), COALESCE(SUM(kind<>0), 0) FROM galleries WHERE id IN ({list})"), [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap_or((0, 0));
    let mut choice: Option<(bool, bool)> = None;
    let mut cancel = false;
    egui::Modal::new(egui::Id::unique("pack-choice")).show(ctx, |ui| {
        ui.set_max_width(420.0);
        ui.heading("Pack or unpack?");
        ui.add_space(4.0);
        ui.label(format!(
            "The selection has {folders} folders and {archives} archives."
        ));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(format!("Pack the {folders} folders")).clicked() {
                choice = Some((true, false));
            }
            if ui
                .button(format!("Unpack the {archives} archives"))
                .clicked()
            {
                choice = Some((false, true));
            }
            if ui
                .button("Both")
                .on_hover_text("Each folder becomes an archive and each archive a folder")
                .clicked()
            {
                choice = Some((true, true));
            }
            cancel = ui.button("Cancel").clicked();
        });
    });
    if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.tools.pack_choice = None;
    }
    if let Some((pack, unpack)) = choice {
        app.tools.pack_choice = None;
        app.pack_ids_both(ctx, ids, pack, unpack);
        app.open_tool(Tab::Pack);
    }
}

impl App {
    /// A benchmark started from Tools finished: its report, and Tools back on that tab.
    /// A benchmark section finished: keep its report (dated, also in the data folder), then
    /// run the next one queued by "Run all", or come back to Tools → Benchmark.
    pub fn bench_done(&mut self, kind: BenchKind, report: String) {
        // A run that measured nothing (an empty list) leaves the last real report alone.
        if report.starts_with('#') {
            let report = format!("{report}\nRun {}.\n", chrono_like_now());
            let _ = std::fs::write(pandeh_core::paths::data_dir().join(kind.file()), &report);
            bench_reports(self)[kind as usize] = Some(report);
        } else {
            self.status = Some(report);
        }
        if !self.tools.bench_queue.is_empty() {
            let next = self.tools.bench_queue.remove(0);
            if self.start_bench(next) {
                return;
            }
            self.tools.bench_queue.clear();
        }
        self.open_tool(Tab::Bench);
    }

    /// Start one benchmark section; false when it can't run now (an empty list, say).
    pub fn start_bench(&mut self, kind: BenchKind) -> bool {
        if self.ids.is_empty() || self.bench.is_some() || self.rbench.is_some() {
            return false;
        }
        self.tools.open = false;
        match kind {
            BenchKind::Grid => {
                if self.reader.is_some() {
                    return false;
                }
                self.view = crate::listview::ListStyle::Thumbnail;
                self.downloads.open = false;
                self.lookup.open = false;
                self.doubles.open = false;
                self.ai.open = false;
                self.bench = Some(crate::bench::GridBench::in_app(20.0));
            }
            BenchKind::Reader => self.rbench = Some(crate::rbench::ReaderBench::in_app(10)),
        }
        true
    }
}

/// The benchmark sections, in the order "Run all" runs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BenchKind {
    Grid = 0,
    Reader = 1,
}

impl BenchKind {
    /// Where its last report is kept in the data folder (also written by the command-line runs).
    fn file(self) -> &'static str {
        match self {
            BenchKind::Grid => "bench-grid.md",
            BenchKind::Reader => "bench-reader.md",
        }
    }
}

/// The reports kept, read from the data folder the first time.
fn bench_reports(app: &mut App) -> &mut [Option<String>; 2] {
    app.tools.bench_reports.get_or_insert_with(|| {
        let read = |k: BenchKind| {
            std::fs::read_to_string(pandeh_core::paths::data_dir().join(k.file()))
                .ok()
                .filter(|s| !s.trim().is_empty())
        };
        [read(BenchKind::Grid), read(BenchKind::Reader)]
    })
}

/// "2026-11-18 21:50", local time.
fn chrono_like_now() -> String {
    pandeh_core::log::stamp(pandeh_core::now_ms())
        .chars()
        .take(16)
        .collect()
}

/// Tools → Benchmark: how fast PandEH runs here, for spot checks. Each run drives the
/// app itself for a little while (Tools steps aside meanwhile) and comes back with a table.
fn bench_tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let running = app.bench.is_some() || app.rbench.is_some();
    egui::Grid::new("bench-facts")
        .num_columns(2)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            ui.label("Galleries");
            ui.label(
                app.activity
                    .totals
                    .map_or("…".to_string(), |(_, n, bytes)| {
                        format!("{n} · {}", mb(bytes as u64))
                    }),
            );
            ui.end_row();
            ui.label("Graphics card");
            ui.label(crate::gpu::chosen().unwrap_or("not known"));
            ui.end_row();
            ui.label("Page cache");
            ui.label(format!("{} in use", mb(pagecache::usage().0)));
            ui.end_row();
            ui.label("Last frame's UI work");
            ui.label(format!("{:.2} ms", app.last_ui.as_secs_f32() * 1000.0));
            ui.end_row();
        });
    ui.add_space(6.0);
    let mut start: Option<Vec<BenchKind>> = None;
    ui.horizontal_wrapped(|ui| {
        let grid_ok = !app.ids.is_empty() && app.reader.is_none();
        if ui
            .add_enabled(!running && grid_ok, egui::Button::new("Run all"))
            .on_hover_text("Library scrolling, then the reader (about a minute)")
            .clicked()
        {
            start = Some(vec![BenchKind::Grid, BenchKind::Reader]);
        }
        if ui
            .add_enabled(!running && grid_ok, egui::Button::new("Library scrolling"))
            .on_hover_text("Sweeps the whole list in the thumbnail view for 20 seconds, then jumps to 8 random spots: frame times, and covers still blank")
            .clicked()
        {
            start = Some(vec![BenchKind::Grid]);
        }
        if ui
            .add_enabled(!running && !app.ids.is_empty(), egui::Button::new("Reader"))
            .on_hover_text("Opens 10 random galleries from the list and turns their pages: time to the first page, to the next gallery, and per page turn")
            .clicked()
        {
            start = Some(vec![BenchKind::Reader]);
        }
        if running {
            crate::widgets::spinner(ui);
            ui.label("running");
        }
    });
    if let Some(mut kinds) = start {
        let first = kinds.remove(0);
        app.tools.bench_queue = kinds;
        if !app.start_bench(first) {
            app.tools.bench_queue.clear();
        }
        return;
    }
    // Each section's last results, kept until that section runs again.
    let reports: Vec<String> = bench_reports(app).iter().flatten().cloned().collect();
    if reports.is_empty() {
        ui.add_space(6.0);
        ui.weak("No results yet.");
        return;
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.strong("Last results");
        if ui
            .small_button("Copy")
            .on_hover_text("As Markdown text, both sections")
            .clicked()
        {
            ctx.copy_text(reports.join("\n"));
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("bench-report")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (i, r) in reports.iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                crate::widgets::markdown(ui, &format!("bench-{i}"), r);
            }
        });
}

/// Settings → Remove PandEH's data: always the last setting.
fn remove_data_settings(app: &mut App, ui: &mut egui::Ui) {
    ui.strong("Remove PandEH's data");
    ui.weak("Deletes PandEH's own files from this computer: its data folder (the database, thumbnails, page cache, logs, backups, upscalers), its saved sign-ins and the AI check's API key. Your library folders and galleries are never touched. Delete pandeh.exe yourself afterward.");
    // Red, like the other ways of deleting: it removes everything PandEH keeps (after asking).
    let red =
        egui::Button::new(egui::RichText::new("Remove PandEH's data").color(egui::Color32::WHITE))
            .fill(egui::Color32::from_rgb(170, 40, 40));
    if ui.add(red).clicked() {
        let size = Arc::new(std::sync::Mutex::new(None));
        let (s, dir) = (size.clone(), pandeh_core::paths::data_dir());
        std::thread::spawn(move || {
            let n = pandeh_core::paths::size_of(&dir);
            *s.lock().unwrap_or_else(|e| e.into_inner()) = Some(n);
        });
        app.tools.remove_data = Some((String::new(), size));
    }
}

/// Why the data folder may not be removed from here, if it may not: it overlaps a library
/// folder (holds one or sits inside one), or it is not a folder of PandEH's own.
pub fn removal_refused(app: &App, dir: &std::path::Path) -> Option<String> {
    let norm = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let d = norm(dir);
    for r in app.roots.values() {
        let root = norm(std::path::Path::new(&r.path));
        if root.starts_with(&d) || d.starts_with(&root) {
            return Some(format!("The data folder and the library folder \"{}\" overlap ({}), so nothing is removed from here.", r.name, r.path));
        }
    }
    if d.parent().is_none() || !d.join("library.db").exists() {
        return Some(format!(
            "{} does not look like PandEH's data folder (no library.db), so nothing is removed.",
            d.display()
        ));
    }
    None
}

/// The confirmation for removing PandEH's data: what goes, its size, typed "remove".
pub fn remove_data_window(app: &mut App, ctx: &egui::Context) {
    let Some((typed, size)) = app.tools.remove_data.clone() else {
        return;
    };
    let dir = pandeh_core::paths::data_dir();
    let refused = removal_refused(app, &dir);
    let mut typed = typed;
    let mut close = false;
    let mut go = false;
    egui::Modal::new(egui::Id::unique("remove-data")).show(ctx, |ui| {
        ui.set_max_width(520.0);
        ui.heading("Remove PandEH's data?");
        ui.add_space(4.0);
        let size = *size.lock().unwrap_or_else(|e| e.into_inner());
        ui.label(format!("The data folder: {}  ({})", dir.display(), size.map_or("measuring…".to_string(), mb)));
        ui.weak("    the database (tags, ratings, reading progress, collections, settings), thumbnails, page cache, logs, backups, upscalers");
        if !app.tools.backup_dir.is_empty() {
            ui.label(format!("Backups in the folder you chose stay: {}", app.tools.backup_dir));
        }
        ui.label("In Windows Credential Manager: the saved sign-ins (E-Hentai, ExHentai, Koakuma, HentaiNexus) and the AI check's API key");
        ui.weak("    every copy of PandEH on this Windows account shares these, portable ones too: the others lose them as well");
        let location = pandeh_core::paths::location_file();
        if location.exists() {
            ui.label(format!("The note of where the data folder is: {}", location.display()));
        }
        ui.add_space(6.0);
        ui.colored_label(egui::Color32::from_rgb(120, 200, 120), "Your library folders and the galleries in them are not touched.");
        ui.weak("PandEH closes, and the data is deleted once it has. pandeh.exe stays: delete it yourself.");
        if let Some(why) = &refused {
            ui.add_space(6.0);
            ui.colored_label(WARN, why);
        }
        ui.add_space(6.0);
        if ui.button("Export tags and progress first").on_hover_text("A JSON file of every gallery's tags, favorites, ratings and progress, to bring them back later").clicked() {
            app.export_data(ctx, None);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Type remove to confirm:");
            ui.add(egui::TextEdit::singleline(&mut typed).desired_width(120.0));
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let ok = typed.trim().eq_ignore_ascii_case("remove") && refused.is_none();
            if ui.add_enabled(ok, egui::Button::new(egui::RichText::new("Remove and close").color(WARN))).clicked() {
                go = true;
            }
            ui.add_space(24.0);
            if ui.button("Cancel").clicked() {
                close = true;
            }
        });
    });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    if close {
        app.tools.remove_data = None;
        return;
    }
    if let Some(r) = app.tools.remove_data.as_mut() {
        r.0 = typed;
    }
    if go {
        // Sign-ins and the API key now; the folder once this window has closed (the database is open until then).
        for name in pandeh_lookup::credential_names() {
            let _ = pandeh_lookup::net::set_session(name, "");
        }
        let location = pandeh_core::paths::location_file();
        let standard = pandeh_core::paths::standard_dir();
        if let Ok(exe) = std::env::current_exe() {
            let mut cmd = std::process::Command::new(exe);
            cmd.arg("--remove-data")
                .arg(&dir)
                .arg("--remove-also")
                .arg(&location)
                .arg("--remove-if-empty")
                .arg(&standard);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // no console window
            }
            match cmd.spawn() {
                Ok(_) => {
                    pandeh_core::log::info(
                        "app",
                        format!(
                            "Removing PandEH's data ({}) once it has closed",
                            dir.display()
                        ),
                    );
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(e) => app.status = Some(format!("Could not start the removal: {e}")),
            }
        }
        app.tools.remove_data = None;
    }
}

/// Delete queue → "Delete galleries that have waited … days": off unless turned on.
fn auto_delete_setting(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let changed = ui
            .checkbox(&mut app.tools.auto_delete, "Delete galleries that have waited in the queue for")
            .on_hover_text("Checked when PandEH starts and every hour after. They go as the Delete button sends them: to the Recycle Bin, or on a network share as the setting above says.")
            .changed();
        let days = ui.add_enabled(app.tools.auto_delete, egui::DragValue::new(&mut app.tools.auto_delete_days).range(1..=365));
        ui.label("days");
        if changed || days.drag_stopped() || days.lost_focus() {
            app.save_setting("delete_queue_auto", (app.tools.auto_delete as u8).to_string());
            app.save_setting("delete_queue_days", app.tools.auto_delete_days.to_string());
            app.tools.next_auto_delete = None;
        }
    });
}

impl App {
    /// The delete queue's timer: once at start and then hourly, galleries that waited longer
    /// than the setting says are deleted (not the one open in the reader).
    pub fn maybe_auto_delete(&mut self, ctx: &egui::Context) {
        if !self.tools.auto_delete
            || self
                .tools
                .next_auto_delete
                .is_some_and(|t| std::time::Instant::now() < t)
        {
            return;
        }
        self.tools.next_auto_delete =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(3600));
        let (days, roots, share_trash) = (
            self.tools.auto_delete_days,
            self.root_paths(),
            self.tools.share_trash_folder,
        );
        let open = self.reader.as_ref().map(|r| r.g.id);
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let due: Vec<(i64, i64)> = trash::overdue(conn, days, pandeh_core::now_ms()).unwrap_or_default().into_iter().filter(|(g, _)| Some(*g) != open).collect();
            if due.is_empty() {
                return;
            }
            let (mut ok, mut failed) = (0, 0);
            for (gid, root_id) in &due {
                let Some(root) = roots.get(root_id) else { continue };
                match trash::delete_gallery(conn, *gid, root, trash::mode_for(root, share_trash)) {
                    Ok(()) => ok += 1,
                    Err(e) => {
                        failed += 1;
                        pandeh_core::log::warn("tools", format!("The delete queue's timer could not delete gallery #{gid}: {e:#}"));
                    }
                }
            }
            let msg = if failed == 0 {
                format!("Deleted {} that waited in the delete queue over {days} days.", galleries(ok))
            } else {
                format!("Deleted {} that waited in the delete queue over {days} days; {failed} could not be deleted.", galleries(ok))
            };
            pandeh_core::log::info("tools", msg.clone());
            let _ = tx.send(Event::Deleted(msg));
            let _ = tx.send(Event::DataChanged);
            ctx.request_repaint();
        });
    }
}
