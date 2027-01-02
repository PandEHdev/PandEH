//! Online metadata lookup tab. Off until the user enables it; nothing here
//! runs during a scan or on its own.

use crate::widgets::count;
use crate::{App, Event};
use eframe::egui::{self, Color32};
use pandeh_lookup::{Provider, QueueStatus, Review, Settings};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const WARN: Color32 = Color32::from_rgb(240, 120, 100);

/// Said the same in Tools → Online lookup and in the Lookup view, which share these buttons.
const SELECTION_TIP: &str = "The galleries selected in the library";
const LIST_TIP: &str = "Every gallery the library shows now (its current search), after asking. Galleries with a source link are skipped.";
const CLEAR_TIP: &str =
    "Takes matched, not-found and failed entries off the lookup's lists; links and tags stay";
const MISSED_TIP: &str =
    "Galleries searched before this sign-in, which may be hidden on E-Hentai. They join the queue.";

/// The question before the library's whole list is queued: the list, once it is answered yes.
fn confirm_queue_list(app: &mut App, ui: &mut egui::Ui) -> Option<Vec<i64>> {
    if !app.lookup.confirm_all {
        return None;
    }
    let est = QueueStatus {
        pending: app.ids.len() as i64,
        ..Default::default()
    };
    let pace = app.pace(pandeh_lookup::ehentai::SITE);
    let mut yes = false;
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            WARN,
            format!(
                "Queue {}? That takes {} in the background. Galleries that already have a source link are skipped.",
                crate::widgets::galleries(app.ids.len()),
                duration(pandeh_lookup::eta_ms(&est, &pace, 25))
            ),
        );
        if ui.button("Queue them").clicked() {
            yes = true;
            app.lookup.confirm_all = false;
        }
        if ui.button("Cancel").clicked() {
            app.lookup.confirm_all = false;
        }
    });
    yes.then(|| app.ids.clone())
}
pub(crate) const GOOD: Color32 = Color32::from_rgb(120, 200, 120);

/// One site in the user's list: tried in this order, when enabled.
#[derive(Clone)]
pub struct SiteEntry {
    pub provider: &'static dyn Provider,
    pub enabled: bool,
}

pub struct LookupUi {
    pub enabled: bool,
    /// Sites in the order they are tried.
    pub sites: Vec<SiteEntry>,
    /// Pace settings per pace group (sister sites share one).
    pub settings: HashMap<&'static str, Settings>,
    /// Set to stop the background runner.
    cancel: Option<Arc<AtomicBool>>,
    pub running: Arc<AtomicBool>,
    /// Carry on at launch if the lookup was running when the program closed (a setting, on by default).
    pub resume: bool,
    /// That check is still to be made, once the startup scan is out of the way.
    resume_pending: bool,
    status: Option<(Vec<QueueStatus>, Instant)>,
    reviews: Option<Vec<Review>>,
    /// The delete queue the review list was read with (how many, and their ids summed): marking
    /// or unmarking a gallery reads it again.
    reviews_queue: (usize, i64),
    /// Cookie being typed, per site.
    cookie: HashMap<&'static str, String>,
    pub has_session: HashMap<&'static str, bool>,
    confirm_all: bool,
    /// Candidate covers fetched on request, by address.
    pub(crate) covers: crate::textures::Covers,
    /// The review entry whose "None of these" box is open, and the link typed there.
    none_of_these: Option<i64>,
    none_link: String,
    /// Which candidate's cover is shown beside each gallery under review.
    shown_candidate: HashMap<i64, usize>,
    /// The Lookup view is shown in place of the library.
    pub open: bool,
    shelf: Shelf,
    /// The gallery selected in the view.
    selected: Option<i64>,
    /// Galleries picked together (Ctrl+click, Shift+click, Ctrl+A) on the shelves other than review.
    picked: std::collections::BTreeSet<i64>,
    /// Where a Shift+click range starts.
    anchor: Option<i64>,
    /// The list's sort: a column and whether it runs high to low (None: the shelf's own order).
    sort: Option<(usize, bool)>,
    /// A link being typed for a gallery on the Not found or Failed shelf.
    entry_link: (i64, String),
    /// Not-found and failed galleries searched before the matching last improved, counted now and then.
    older: Option<(i64, Instant)>,
    /// The listed shelf's entries (not the review shelf), refreshed now and then.
    entries: Option<(Shelf, Vec<pandeh_lookup::Entry>, Instant)>,
    /// With the reader in a window of its own: open each review chosen in it (Settings → Lookup).
    pub follow_reader: bool,
    /// Load the shown candidate's cover without asking (one image from the site's image server).
    pub auto_covers: bool,
    /// The settings on the left of the Lookup view.
    pub show_settings: bool,
    /// Check linked galleries for newer versions in the background, and when next.
    pub update_check: bool,
    next_check: Option<Instant>,
    /// Read uploader comments in the background (off unless chosen), when next to see
    /// whether to, and whether the user paused the lookup (then not until they start it).
    pub comments: bool,
    next_comments: Option<Instant>,
    paused_by_hand: bool,
    /// The run is one PandEH started by itself, and nobody asked for anything since.
    by_itself: Arc<AtomicBool>,
    /// What there is to read in the background while no run does it, looked at now and then.
    held: Option<(Instant, Option<(&'static str, Held)>)>,
    /// The waiting galleries are about to be put in order (`tidy_later`).
    tidying: Arc<AtomicBool>,
    /// Galleries the comment pass has left, counted now and then for the setting's label.
    comments_left: Option<(i64, Instant)>,
    /// Read favorite notes in the background (off unless chosen), and galleries left for it.
    pub notes: bool,
    notes_left: Option<(i64, Instant)>,
    /// Read Koakuma's chapters in the background (on unless switched off), and galleries left for it.
    pub chapters: bool,
    chapters_left: Option<(i64, Instant)>,
    /// The Statistics page is shown instead of a shelf.
    pub stats: bool,
    /// The Other edition page (linked galleries of another edition than their link's).
    pub(crate) editions: crate::editions_ui::EditionsUi,
    /// Resume a site by itself once its ban is over (off unless chosen); a notification says
    /// the ban ended either way. Each ban's end is said once: (site, when it ends).
    pub resume_after_ban: bool,
    bans_said: Vec<(&'static str, i64)>,
    next_ban_check: Option<Instant>,
}

impl LookupUi {
    /// Review decisions were made elsewhere: nothing half chosen here, and the lists read again.
    pub(crate) fn decided_elsewhere(&mut self) {
        self.none_of_these = None;
        self.none_link.clear();
        self.entries = None;
    }
}

impl Default for LookupUi {
    fn default() -> Self {
        LookupUi {
            enabled: false,
            // Sites that need a sign-in start switched off.
            sites: pandeh_lookup::providers()
                .into_iter()
                .map(|p| SiteEntry {
                    provider: p,
                    enabled: p.default_enabled(),
                })
                .collect(),
            settings: HashMap::new(),
            cancel: None,
            running: Arc::new(AtomicBool::new(false)),
            resume: true,
            resume_pending: true,
            resume_after_ban: false,
            bans_said: Vec::new(),
            next_ban_check: None,
            status: None,
            reviews: None,
            reviews_queue: (0, 0),
            cookie: HashMap::new(),
            has_session: HashMap::new(),
            confirm_all: false,
            covers: Default::default(),
            none_of_these: None,
            none_link: String::new(),
            shown_candidate: HashMap::new(),
            open: false,
            shelf: Shelf::Review,
            selected: None,
            picked: Default::default(),
            anchor: None,
            sort: None,
            entry_link: (0, String::new()),
            older: None,
            entries: None,
            follow_reader: false,
            auto_covers: false,
            show_settings: false,
            update_check: false,
            next_check: None,
            comments: false,
            next_comments: None,
            paused_by_hand: false,
            by_itself: Default::default(),
            held: None,
            tidying: Default::default(),
            comments_left: None,
            notes: false,
            notes_left: None,
            chapters: true,
            chapters_left: None,
            stats: false,
            editions: Default::default(),
        }
    }
}

/// Settings keys: E-Hentai's pace keeps the names it had before there were other sites.
fn pace_setting(base: &str, pace: &str) -> String {
    if pace == pandeh_lookup::ehentai::SITE {
        base.to_string()
    } else {
        format!("{base}:{pace}")
    }
}

/// Each pace group's requests today: "N requests today (site)", "N of M …" with a limit on.
fn requests_today(app: &App, statuses: &[pandeh_lookup::QueueStatus]) -> Vec<String> {
    pace_groups(&app.lookup.sites)
        .into_iter()
        .filter_map(|pace| {
            let i = app
                .lookup
                .sites
                .iter()
                .position(|e| e.provider.pace_key() == pace)?;
            let used = statuses.get(i)?.used_today;
            let name = app.lookup.sites[i].provider.name();
            let s = app.pace(pace);
            Some(if s.cap_on {
                format!("{used} of {} requests today ({name})", s.daily_cap)
            } else {
                format!("{used} requests today ({name})")
            })
        })
        .collect()
}

/// A line for each site nearly at (or at) its daily limit: the lookup stops there for the
/// day once it's reached.
fn near_limit_warning(app: &App, ui: &mut egui::Ui, statuses: &[pandeh_lookup::QueueStatus]) {
    for pace in pace_groups(&app.lookup.sites) {
        let Some(i) = app
            .lookup
            .sites
            .iter()
            .position(|e| e.provider.pace_key() == pace)
        else {
            continue;
        };
        let Some(st) = statuses.get(i) else { continue };
        let s = app.pace(pace);
        if !pandeh_lookup::near_cap(st.used_today, &s) {
            continue;
        }
        let name = app.lookup.sites[i].provider.name();
        let msg = if st.used_today >= s.daily_cap {
            format!("{name}: today's limit of {} requests is reached; the lookup carries on there tomorrow.", s.daily_cap)
        } else {
            format!("{name}: {} of today's {} requests used; the lookup stops there for the day at the limit.", st.used_today, s.daily_cap)
        };
        ui.colored_label(WARN, msg).on_hover_text(
            "The daily limit is under Settings → Lookup → Pace. Requests the browser companion makes to the site's API (panda.chaika.moe's listings) count too.",
        );
    }
}

/// Pace groups in list order, each once.
fn pace_groups(sites: &[SiteEntry]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for s in sites {
        if !out.contains(&s.provider.pace_key()) {
            out.push(s.provider.pace_key());
        }
    }
    out
}

/// Puts the waiting galleries where they will be searched: a row or more for each of them,
/// so never done on the UI thread.
struct Tidy {
    /// A site, the one standing in for it, and that one's name.
    covers: Vec<(&'static str, &'static str, &'static str)>,
    /// Sites that can't search now, and their names.
    off: Vec<(&'static str, &'static str)>,
    /// The sites searched, in order.
    chain: Vec<&'static str>,
}

impl Tidy {
    fn run(&self, conn: &pandeh_core::rusqlite::Connection) {
        // Galleries waiting on a site another one stands in for move to that one.
        for (covered, by, name) in &self.covers {
            match pandeh_lookup::hand_over_waiting(conn, covered, by) {
                Ok(0) => {}
                Ok(n) => pandeh_core::log::info(
                    "lookup",
                    format!(
                        "{n} waiting galleries moved to {name}, which shows hidden galleries too"
                    ),
                ),
                Err(e) => pandeh_core::log::warn(
                    "lookup",
                    format!("Moving the waiting galleries to {name}: {e:#}"),
                ),
            }
        }
        // Searches waiting on a site that can't search now go to the ones that can.
        if self.chain.is_empty() {
            return;
        }
        for (site, name) in &self.off {
            match pandeh_lookup::hand_over_from_off(conn, site, &self.chain) {
                Ok(0) => {}
                Ok(n) => pandeh_core::log::info("lookup", format!("{n} galleries waiting on {name}, which isn't searching now, moved on to the sites that are (and back to it if they find nothing)")),
                Err(e) => pandeh_core::log::warn("lookup", format!("Moving the galleries waiting on {name}: {e:#}")),
            }
        }
        if let Err(e) = pandeh_lookup::reorder_waiting(conn, &self.chain) {
            pandeh_core::log::warn(
                "lookup",
                format!("Putting the waiting galleries in the sites' order: {e:#}"),
            );
        }
    }
}

impl App {
    pub fn load_lookup(&mut self) {
        let get = |k: &str| pandeh_core::db::get_setting(&self.conn, k);
        self.lookup.enabled = get("lookup_enabled").is_some_and(|s| s == "1");
        self.lookup.show_settings = get("lookup_sidebar").is_some_and(|s| s == "1");
        self.lookup.auto_covers = get("lookup_auto_covers").is_some_and(|s| s == "1");
        self.lookup.follow_reader = get("lookup_follow_reader").is_some_and(|s| s == "1");
        self.lookup.update_check = get("lookup_update_check").is_some_and(|s| s == "1");
        self.lookup.comments = get(pandeh_lookup::COMMENTS_SETTING).is_some_and(|s| s == "1");
        self.lookup.notes = get(pandeh_lookup::NOTES_SETTING).is_some_and(|s| s == "1");
        self.lookup.chapters = get(pandeh_lookup::CHAPTERS_SETTING).is_none_or(|s| s == "1");
        self.lookup.resume = get("resume_lookup").is_none_or(|s| s == "1");
        self.lookup.resume_after_ban = get("lookup_resume_after_ban").is_some_and(|s| s == "1");
        // "site:1,site:0": order and on/off. Sites added since keep their default, at the end.
        if let Some(saved) = get("lookup_sites") {
            let mut ordered: Vec<SiteEntry> = Vec::new();
            for part in saved.split(',') {
                let (site, on) = part.split_once(':').unwrap_or((part, "1"));
                if let Some(p) = pandeh_lookup::provider(site)
                    .filter(|p| !ordered.iter().any(|e| e.provider.site() == p.site()))
                {
                    ordered.push(SiteEntry {
                        provider: p,
                        enabled: on == "1",
                    });
                }
            }
            for e in &self.lookup.sites {
                if !ordered
                    .iter()
                    .any(|o| o.provider.site() == e.provider.site())
                {
                    ordered.push(e.clone());
                }
            }
            self.lookup.sites = ordered;
        }
        for pace in pace_groups(&self.lookup.sites) {
            // Each site's own starting pace (slow sites slower).
            let d = self
                .lookup
                .sites
                .iter()
                .find(|e| e.provider.pace_key() == pace)
                .map(|e| e.provider.default_pace())
                .unwrap_or_default();
            let num = |base: &str, default: i64| {
                get(&pace_setting(base, pace))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(default)
            };
            let s = Settings {
                search_interval_ms: num("lookup_search_ms", d.search_interval_ms),
                api_interval_ms: num("lookup_api_ms", d.api_interval_ms),
                daily_cap: num("lookup_cap", d.daily_cap),
                cap_on: num("lookup_cap_on", d.cap_on as i64) != 0,
                accept_threshold: d.accept_threshold,
            };
            self.lookup.settings.insert(pace, s.clamped());
        }
    }

    fn save_dyn_setting(&self, key: String, value: String) {
        self.worker.run(move |conn| {
            let _ = pandeh_core::db::set_setting(conn, &key, &value);
        });
    }

    fn save_lookup_sites(&self) {
        let v: Vec<String> = self
            .lookup
            .sites
            .iter()
            .map(|e| format!("{}:{}", e.provider.site(), e.enabled as u8))
            .collect();
        self.save_setting("lookup_sites", v.join(","));
    }

    fn save_lookup_settings(&mut self, pace: &'static str) {
        let s = self
            .lookup
            .settings
            .get(&pace)
            .cloned()
            .unwrap_or_default()
            .clamped();
        self.save_dyn_setting(
            pace_setting("lookup_search_ms", pace),
            s.search_interval_ms.to_string(),
        );
        self.save_dyn_setting(
            pace_setting("lookup_api_ms", pace),
            s.api_interval_ms.to_string(),
        );
        self.save_dyn_setting(pace_setting("lookup_cap", pace), s.daily_cap.to_string());
        self.save_dyn_setting(
            pace_setting("lookup_cap_on", pace),
            (s.cap_on as u8).to_string(),
        );
        self.lookup.settings.insert(pace, s);
    }

    fn pace(&self, pace: &str) -> Settings {
        self.lookup.settings.get(pace).cloned().unwrap_or_default()
    }

    pub(crate) fn signed_in(&mut self, site: &'static str) -> bool {
        *self
            .lookup
            .has_session
            .entry(site)
            .or_insert_with(|| pandeh_lookup::net::session(site).is_some())
    }

    /// Enabled sites that can run: a site that needs a sign-in is skipped
    /// without one (it would only get blank pages, which stop its sister sites too).
    fn runnable_sites(&mut self) -> Vec<&'static dyn Provider> {
        let wanted: Vec<&'static dyn Provider> = self
            .lookup
            .sites
            .iter()
            .filter(|e| e.enabled)
            .map(|e| e.provider)
            .collect();
        wanted
            .into_iter()
            .filter(|p| !p.needs_sign_in() || self.signed_in(p.site()))
            .collect()
    }

    /// Sites switched off for searching that have linked galleries waiting to have their
    /// metadata read (a link chosen by hand, Refresh linked, the update check): they do
    /// those reads, at their own pace, and no searches.
    fn reading_sites(&mut self) -> Vec<&'static dyn Provider> {
        let runnable: Vec<&'static str> = self.runnable_sites().iter().map(|p| p.site()).collect();
        let off: Vec<&'static dyn Provider> = self
            .lookup
            .sites
            .iter()
            .filter(|e| !runnable.contains(&e.provider.site()))
            .map(|e| e.provider)
            .collect();
        let waiting: Vec<&'static dyn Provider> = off
            .into_iter()
            .filter(|p| pandeh_lookup::status(&self.conn, *p).is_ok_and(|s| s.identified > 0))
            .collect();
        waiting
            .into_iter()
            .filter(|p| !p.needs_sign_in() || self.signed_in(p.site()))
            .collect()
    }

    /// The sites a newly queued gallery is searched on, in order: a signed-in
    /// ExHentai stands in for E-Hentai, since it shows all of E-Hentai's galleries too.
    pub(crate) fn search_chain(&mut self) -> Vec<&'static str> {
        let enabled: Vec<&'static dyn Provider> = self
            .lookup
            .sites
            .iter()
            .filter(|e| e.enabled)
            .map(|e| e.provider)
            .collect();
        let runnable: Vec<&'static str> = self.runnable_sites().iter().map(|p| p.site()).collect();
        pandeh_lookup::search_chain(&enabled, |p| runnable.contains(&p.site()))
    }

    /// Sites standing in for others (see search_chain): (covered, covering).
    fn stand_ins(&mut self) -> Vec<(&'static str, &'static dyn Provider)> {
        let runnable = self.runnable_sites();
        let enabled: Vec<&'static str> = self
            .lookup
            .sites
            .iter()
            .filter(|e| e.enabled)
            .map(|e| e.provider.site())
            .collect();
        runnable
            .iter()
            .flat_map(|c| {
                c.covers()
                    .iter()
                    .filter(|s| enabled.contains(s))
                    .map(move |s| (*s, *c))
            })
            .collect()
    }

    pub fn lookup_changed(&mut self) {
        self.lookup.status = None;
        self.lookup.reviews = None;
    }

    pub fn lookup_cover(
        &mut self,
        ctx: &egui::Context,
        url: String,
        img: Option<pandeh_core::decode::Rgba>,
        file: Option<Arc<Vec<u8>>>,
    ) {
        let tex = img.map(|i| crate::textures::upload(ctx, format!("lookup-{url}"), &i));
        self.lookup.covers.insert(url, tex, file);
    }

    /// What puts the waiting galleries in order, with the sites as they are set now.
    fn tidy(&mut self) -> Tidy {
        let covers = self
            .stand_ins()
            .into_iter()
            .map(|(covered, by)| (covered, by.site(), by.name()))
            .collect();
        let chain = self.search_chain();
        let off = self
            .lookup
            .sites
            .iter()
            .map(|e| (e.provider.site(), e.provider.name()))
            .filter(|p| !chain.contains(&p.0))
            .collect();
        Tidy { covers, off, chain }
    }

    /// Put the waiting galleries in order in the background, when the lookup isn't being
    /// started (which does it first). Asked again before it has begun, once is enough.
    fn tidy_later(&self, tidy: Tidy) {
        let waiting = self.lookup.tidying.clone();
        if waiting.swap(true, Ordering::Relaxed) {
            return;
        }
        self.worker.run(move |conn| {
            waiting.store(false, Ordering::Relaxed);
            tidy.run(conn);
        });
    }

    /// Queue these galleries on the enabled sites, and `start` the lookup if any were.
    fn queue_galleries(&mut self, ctx: &egui::Context, ids: Vec<i64>, start: bool, in_tools: bool) {
        let chain = self.search_chain();
        let n = ids.len();
        self.job(
            ctx,
            format!("Queueing {n} galleries for the online lookup"),
            n,
            move |conn| {
                pandeh_lookup::enqueue_counted(conn, &chain, &ids, pandeh_core::now_ms())
                    .map_err(|e| format!("Could not queue them: {e:#}"))
            },
            move |app, ctx, q| {
                app.lookup_changed();
                app.lookup.entries = None;
                match q {
                    Ok(q) => {
                        app.say(in_tools, q.message());
                        if start && q.queued > 0 {
                            app.start_lookup(ctx);
                        }
                    }
                    Err(e) => app.say(in_tools, e),
                }
            },
        );
    }

    /// Read linked galleries' metadata again: these, or (None) every one.
    fn reread_linked(&mut self, ctx: &egui::Context, only: Option<Vec<i64>>, in_tools: bool) {
        let all = only.is_none();
        self.job(
            ctx,
            "Queueing linked galleries to be read again",
            only.as_ref().map_or(crate::jobs::MANY, Vec::len),
            move |conn| {
                let now = pandeh_core::now_ms();
                match &only {
                    Some(ids) => pandeh_lookup::refresh_some(conn, ids, now),
                    None => pandeh_lookup::refresh_linked(conn, now),
                }
                .map_err(|e| format!("Could not queue them: {e:#}"))
            },
            move |app, ctx, n| {
                app.lookup_changed();
                app.lookup.entries = None;
                match n {
                    Ok(n) => {
                        app.say(
                            in_tools,
                            if all {
                                format!(
                                    "Reading {n} linked galleries again ({} metadata requests).",
                                    n.div_ceil(25)
                                )
                            } else {
                                format!("Reading the metadata of {n} galleries again.")
                            },
                        );
                        if n > 0 {
                            app.start_lookup(ctx);
                        }
                    }
                    Err(e) => app.say(in_tools, e),
                }
            },
        );
    }

    /// Search `by` for the galleries `covered`, the site it stands in for, did not find.
    fn search_missed(
        &mut self,
        ctx: &egui::Context,
        covered: &'static str,
        by: &'static dyn Provider,
        missed: usize,
        in_tools: bool,
    ) {
        self.job(
            ctx,
            format!("Queueing {missed} galleries on {}", by.name()),
            missed,
            move |conn| {
                pandeh_lookup::retry_not_found(conn, covered, by.site(), pandeh_core::now_ms())
                    .map_err(|e| format!("Could not queue them: {e:#}"))
            },
            move |app, ctx, n| {
                app.lookup_changed();
                app.lookup.entries = None;
                match n {
                    Ok(n) => {
                        app.say(in_tools, format!("Queued {n} galleries on {}.", by.name()));
                        if app.lookup.enabled {
                            app.start_lookup(ctx);
                        }
                    }
                    Err(e) => app.say(in_tools, e),
                }
            },
        );
    }

    /// Start working through the queues, as asked.
    pub(crate) fn start_lookup(&mut self, ctx: &egui::Context) {
        self.lookup.by_itself.store(false, Ordering::Relaxed);
        self.run_lookup(ctx);
    }

    /// The same without being asked to: the status bar leaves it to its Background state.
    fn start_lookup_by_itself(&mut self, ctx: &egui::Context) {
        if !self.lookup.running.load(Ordering::Relaxed) {
            self.lookup.by_itself.store(true, Ordering::Relaxed);
            self.run_lookup(ctx);
        }
    }

    fn run_lookup(&mut self, ctx: &egui::Context) {
        let sites = self.runnable_sites();
        let tidy = self.tidy();
        let readers = self.reading_sites();
        if (sites.is_empty() && readers.is_empty())
            || self.lookup.running.swap(true, Ordering::Relaxed)
        {
            return self.tidy_later(tidy);
        }
        self.lookup.paused_by_hand = false;
        for p in &readers {
            pandeh_core::log::info("lookup", format!("{} is off for searching; only reading the galleries linked to it that are waiting", p.name()));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.lookup.cancel = Some(cancel.clone());
        // Remembered so the next launch can carry on, if the program closes while it runs.
        self.save_setting("lookup_was_running", "1".into());
        let settings = self.lookup.settings.clone();
        let by_itself = self.lookup.by_itself.clone();
        let (db_path, running, tx, ctx) = (
            self.db_path.clone(),
            self.lookup.running.clone(),
            self.events_tx.clone(),
            ctx.clone(),
        );
        std::thread::Builder::new()
            .name("lookup".into())
            .spawn(move || {
                let activity = pandeh_core::log::begin("lookup", "Online lookup");
                let began = std::time::Instant::now();
                // Galleries waiting at the start: a run that only read comments or checked for
                // updates in the background is not "the queue finished".
                let mut had_queue = false;
                // A program error (a panic; the log and the crash report have it) ends the run as a
                // failure does: left marked as running, it could not be started again.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> anyhow::Result<pandeh_lookup::Ends> {
                    let conn = pandeh_core::db::open(&db_path)?;
                    tidy.run(&conn);
                    had_queue = conn.query_row("SELECT COUNT(*) FROM lookup_queue WHERE state IN ('pending', 'identified')", [], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0;
                    // Sign-ins without a settings key get one, so results show which galleries are favorites.
                    pandeh_lookup::net::ensure_settings_keys();
                    let pace = |p: &str| settings.get(p).cloned().unwrap_or_default();
                    let cookie = |site: &str| pandeh_lookup::net::session(site);
                    // A site stopping (a ban) says so at once, though the other sites carry on;
                    // sister sites stopped by the same notice say it once.
                    let said = std::cell::RefCell::new(Vec::<String>::new());
                    let on_stop = |site: &str, why: &str| {
                        if said.borrow().iter().any(|w| w == why) {
                            return;
                        }
                        said.borrow_mut().push(why.to_string());
                        let name = pandeh_lookup::provider(site).map_or(site.to_string(), |p| p.name().to_string());
                        // The notification keeps the times (the end of the text), not the site's whole notice.
                        let short = why.rfind("(Stopped at").map_or(why, |i| &why[i..]);
                        let _ = tx.send(Event::Ping(crate::notify::Ping {
                            text: format!("{name} stopped the online lookup: {why}"),
                            about: crate::notify::About::NeedsYou,
                            title: "Online lookup stopped",
                            body: format!("{name}: {short}"),
                            critical: true,
                        }));
                        ctx.request_repaint();
                    };
                    pandeh_lookup::run_sites_reading(&conn, &sites, &readers, &pandeh_lookup::net::Http::default(), &pandeh_lookup::net::SystemClock, &pace, &cookie, &cancel, &on_stop)
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("an error in PandEH itself stopped it (see the activity log); it can be started again")));
                running.store(false, Ordering::Relaxed);
                let name = |site: &str| pandeh_lookup::provider(site).map_or(site.to_string(), |p| p.name().to_string());
                // The end worth a flash: the queue worked through (a minute or more), today's
                // limit reached, or a failure. Not a pause by hand; a stop has flashed already.
                let mut ping: Option<(&'static str, bool)> = None;
                // Nobody waits to hear that reading in the background is done, only that it can't.
                let mut news = !by_itself.load(Ordering::Relaxed) && !activity.is_background();
                let msg = match outcome {
                    Ok(ends) => {
                        let mut parts: Vec<String> = Vec::new();
                        // Sister sites report the same stop: say it once.
                        let mut halts: Vec<&String> = Vec::new();
                        for (site, end) in &ends {
                            match end {
                                pandeh_lookup::Step::Halted(m) if !halts.contains(&m) => {
                                    halts.push(m);
                                    parts.push(format!("{} stopped: {m}", name(site)));
                                }
                                pandeh_lookup::Step::CapReached => parts.push(format!("{}: today's request limit is used up; it can continue tomorrow.", name(site))),
                                _ => {}
                            }
                        }
                        if ends.iter().any(|(_, e)| *e == pandeh_lookup::Step::Wait(0)) {
                            "Online lookup paused.".to_string()
                        } else if parts.is_empty() {
                            // Nothing left to carry on with at the next launch.
                            if let Ok(conn) = pandeh_core::db::open(&db_path) {
                                let _ = pandeh_core::db::set_setting(&conn, "lookup_was_running", "0");
                            }
                            if had_queue && began.elapsed() >= Duration::from_secs(60) {
                                ping = Some(("Online lookup finished", false));
                            }
                            "Online lookup: the queue is finished.".to_string()
                        } else {
                            if halts.is_empty() {
                                ping = Some(("Online lookup paused for today", false));
                            }
                            news = true;
                            format!("Online lookup: {}", parts.join(" "))
                        }
                    }
                    Err(e) => {
                        news = true;
                        ping = Some(("Online lookup failed", true));
                        format!("Online lookup failed: {e:#}")
                    }
                };
                pandeh_core::log::info("lookup", msg.clone());
                if news {
                    let _ = tx.send(Event::Message(msg.clone()));
                    let msg = msg.clone();
                    let _ = tx.send(Event::JobDone(Box::new(move |app, _| app.activity.say(msg))));
                }
                let _ = tx.send(Event::DataChanged);
                if let Some((title, critical)) = ping {
                    let body = msg.strip_prefix("Online lookup: ").unwrap_or(&msg).to_string();
                    let _ = tx.send(Event::Ping(crate::notify::Ping { about: if critical { crate::notify::About::NeedsYou } else { crate::notify::About::Lookup }, text: msg, title, body, critical }));
                }
                ctx.request_repaint();
            })
            .expect("spawning lookup thread");
    }

    /// Queue these galleries on the enabled sites and start, from the gallery menu.
    /// Opens the lookup tab, which is where enabling, progress and review live.
    pub fn lookup_ids(&mut self, ctx: &egui::Context, ids: Vec<i64>) {
        self.open_tool(crate::tools::Tab::Lookup);
        if !self.lookup.enabled {
            self.tools.message =
                Some("Online lookup is off. Enable it here first; nothing was queued.".into());
            return;
        }
        let chain = self.search_chain();
        if chain.is_empty() {
            self.tools.message = Some("No site is enabled for lookup; nothing was queued.".into());
            return;
        }
        let n = ids.len();
        self.job(
            ctx,
            format!("Queueing {n} galleries for the online lookup"),
            n,
            move |conn| {
                pandeh_lookup::enqueue_counted(conn, &chain, &ids, pandeh_core::now_ms())
                    .map_err(|e| format!("Could not queue them: {e:#}"))
            },
            |app, ctx, q| {
                app.lookup_changed();
                app.lookup.entries = None;
                let mut msg = match q {
                    Ok(q) => q.message(),
                    Err(e) => return app.say(true, e),
                };
                let halted = app.lookup.sites.iter().any(|e| {
                    pandeh_lookup::status(&app.conn, e.provider).is_ok_and(|s| s.halted.is_some())
                });
                if halted {
                    msg.push_str(
                        " Lookups are stopped; resume them here once the cause is dealt with.",
                    );
                } else if app.runnable_sites().is_empty() {
                    msg.push_str(" No enabled site can run yet (a sign-in is missing).");
                } else {
                    app.start_lookup(ctx);
                }
                app.say(true, msg);
            },
        );
    }

    /// Pause the lookup. Paused by hand, it stays paused at the next launch too.
    pub fn stop_lookup(&mut self) {
        if let Some(c) = self.lookup.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        // The comment pass does not start it again on its own until the user does.
        self.lookup.paused_by_hand = true;
        self.save_setting("lookup_was_running", "0".into());
    }

    /// Once after launch, when the startup scan is done: carry on with a lookup
    /// that was running when the program closed, if that setting is on.
    pub fn maybe_resume_lookup(&mut self, ctx: &egui::Context) {
        if !self.lookup.resume_pending || self.scan.is_some() {
            return;
        }
        self.lookup.resume_pending = false;
        // Screenshots and benchmarks never go online with the user's accounts.
        if self.args.screenshot.is_some()
            || self.args.bench_grid.is_some()
            || self.args.bench_reader.is_some()
            || self.args.window.is_some()
        {
            return;
        }
        self.leave_hdoujin(ctx);
        self.resume_lookup(ctx);
    }

    /// Links to HDoujin, which became part of Koakuma, are taken off once and their galleries
    /// searched for on the sites chosen (`pandeh_lookup::leave_hdoujin`). Waits for a start
    /// with the lookup on.
    fn leave_hdoujin(&mut self, ctx: &egui::Context) {
        let chain = self.search_chain();
        if !self.lookup.enabled || chain.is_empty() {
            return;
        }
        let n = pandeh_lookup::hdoujin_links(&self.conn).map_or(0, |l| l.len());
        if n == 0 {
            return;
        }
        self.job(
            ctx,
            "Taking off HDoujin links, to find the galleries on another site",
            n,
            move |conn| pandeh_lookup::leave_hdoujin(conn, &chain, pandeh_core::now_ms()),
            move |app, ctx, result| {
                let text = match result {
                    Ok(r) => format!("HDoujin became part of Koakuma: its links were taken off {} galleries, and {} of them wait in the lookup to be found again (History can undo it).", r.unlinked, r.queued),
                    Err(e) => format!("Could not take off the HDoujin links: {e:#}"),
                };
                pandeh_core::log::info("lookup", &text);
                app.status = Some(text);
                app.lookup_changed();
                app.lookup.entries = None;
                app.data_changed(ctx);
                app.resume_lookup(ctx);
            },
        );
    }

    /// Carry on with a lookup that was running when the program closed (see above).
    fn resume_lookup(&mut self, ctx: &egui::Context) {
        let was_running = pandeh_core::db::get_setting(&self.conn, "lookup_was_running")
            .is_some_and(|s| s == "1");
        if !self.lookup.enabled
            || !self.lookup.resume
            || !was_running
            || self.lookup.running.load(Ordering::Relaxed)
        {
            return;
        }
        let statuses: Vec<QueueStatus> = self
            .lookup
            .sites
            .iter()
            .filter_map(|e| pandeh_lookup::status(&self.conn, e.provider).ok())
            .collect();
        let waiting: i64 = statuses.iter().map(|s| s.pending + s.identified).sum();
        // A stopped site (a ban, a lost sign-in) is left for the user to resume, as the Start button does.
        if waiting == 0
            || statuses.iter().any(|s| s.halted.is_some())
            || self.runnable_sites().is_empty()
        {
            return;
        }
        pandeh_core::log::info(
            "lookup",
            format!(
                "Carrying on with the online lookup from last time ({waiting} galleries waiting)"
            ),
        );
        self.start_lookup(ctx);
    }

    /// Once a minute: a site's ban that has run out is said in a notification, and with
    /// "Resume by itself when a ban ends" the site is resumed and the lookup started. Only
    /// bans that end while PandEH runs; one that ended while it was closed waits for
    /// the user, as before.
    pub fn maybe_end_bans(&mut self, ctx: &egui::Context) {
        if self
            .lookup
            .next_ban_check
            .is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        let first = self.lookup.next_ban_check.is_none();
        self.lookup.next_ban_check = Some(Instant::now() + Duration::from_secs(60));
        let now = pandeh_core::now_ms();
        let mut ended: Vec<&'static dyn Provider> = Vec::new();
        for e in &self.lookup.sites {
            let Ok(st) = pandeh_lookup::status(&self.conn, e.provider) else {
                continue;
            };
            if st.halted.is_none() || st.banned_until <= 0 {
                continue;
            }
            // Sister sites share a pace group and so one ban: said once.
            let key = (e.provider.pace_key(), st.banned_until);
            if self.lookup.bans_said.contains(&key) {
                continue;
            }
            if st.banned_until > now {
                continue;
            }
            self.lookup.bans_said.push(key);
            // Ended before this launch: not news, and not resumed behind the user's back.
            if first {
                continue;
            }
            ended.push(e.provider);
        }
        if ended.is_empty() {
            return;
        }
        let names: Vec<&str> = ended.iter().map(|p| p.name()).collect();
        let names = names.join(" and ");
        let scripted = self.args.screenshot.is_some()
            || self.args.bench_grid.is_some()
            || self.args.bench_reader.is_some()
            || self.args.window.is_some();
        let (title, text) = if self.lookup.resume_after_ban && self.lookup.enabled && !scripted {
            let mut resumed = Vec::new();
            for p in &ended {
                match pandeh_lookup::resume(&self.conn, *p) {
                    Ok(()) => resumed.push(p.name()),
                    Err(e) => {
                        pandeh_core::log::warn("lookup", format!("{} not resumed: {e:#}", p.name()))
                    }
                }
            }
            self.lookup.status = None;
            if resumed.is_empty() {
                (
                    "Ban ended",
                    format!(
                        "The ban on {names} has ended; resume the online lookup when you're ready."
                    ),
                )
            } else {
                self.start_lookup(ctx);
                ("Online lookup resumed", format!("The ban on {names} has ended; the online lookup carries on at half speed for a day."))
            }
        } else {
            (
                "Ban ended",
                format!(
                    "The ban on {names} has ended; resume the online lookup when you're ready."
                ),
            )
        };
        pandeh_core::log::info("lookup", text.clone());
        let _ = self.events_tx.send(Event::Ping(crate::notify::Ping {
            about: crate::notify::About::NeedsYou,
            text: text.clone(),
            title,
            body: text,
            critical: false,
        }));
        ctx.request_repaint();
    }
}

fn duration(ms: i64) -> String {
    let minutes = ms / 60_000;
    if minutes >= 2880 {
        format!("about {} days", minutes / 1440)
    } else if minutes >= 120 {
        format!("about {} hours", minutes / 60)
    } else {
        format!("about {} minutes", minutes.max(1))
    }
}

/// The setup wizard's lookup step: on or off, the sites in order, and the languages. The
/// rest (pace, covers, comments) stays in Settings → Lookup.
pub(crate) fn wizard_step(app: &mut App, ui: &mut egui::Ui) {
    if ui
        .checkbox(&mut app.lookup.enabled, "Enable online metadata lookup")
        .changed()
    {
        app.save_setting("lookup_enabled", (app.lookup.enabled as u8).to_string());
        if !app.lookup.enabled {
            app.stop_lookup();
        }
    }
    if !app.lookup.enabled {
        ui.weak("Off: galleries keep the names and tags they came with. You can turn it on later in Settings → Lookup.");
        return;
    }
    ui.add_space(4.0);
    ui.label("Sites to search, in this order:");
    let mut changed = false;
    let mut move_up: Option<usize> = None;
    egui::Grid::new("wizard_sites")
        .num_columns(3)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            let n = app.lookup.sites.len();
            for i in 0..n {
                let p = app.lookup.sites[i].provider;
                let entry = &mut app.lookup.sites[i];
                ui.horizontal(|ui| {
                    ui.label(format!("{}.", i + 1));
                    changed |= ui.checkbox(&mut entry.enabled, p.name()).changed();
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(i > 0, egui::Button::new("⬆").small())
                        .on_hover_text("Try this site earlier")
                        .clicked()
                    {
                        move_up = Some(i);
                    }
                    if ui
                        .add_enabled(i + 1 < n, egui::Button::new("⬇").small())
                        .on_hover_text("Try this site later")
                        .clicked()
                    {
                        move_up = Some(i + 1);
                    }
                });
                ui.weak(if p.needs_sign_in() {
                    "needs a sign-in (next step)"
                } else {
                    ""
                });
                ui.end_row();
            }
        });
    if let Some(i) = move_up {
        app.lookup.sites.swap(i - 1, i);
        changed = true;
    }
    if changed {
        app.save_lookup_sites();
        app.lookup.status = None;
    }
    ui.add_space(4.0);
    languages(app, ui);
}

pub fn tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if ui
        .checkbox(&mut app.lookup.enabled, "Enable online metadata lookup")
        .changed()
    {
        app.save_setting("lookup_enabled", (app.lookup.enabled as u8).to_string());
        if !app.lookup.enabled {
            app.stop_lookup();
        }
    }
    if !app.lookup.enabled {
        return;
    }
    ui.separator();

    // Queue status per site, refreshed about once a second while the tab is open.
    if app
        .lookup
        .status
        .as_ref()
        .is_none_or(|s| s.1.elapsed() > Duration::from_secs(1))
    {
        let all: Vec<QueueStatus> = app
            .lookup
            .sites
            .iter()
            .map(|e| pandeh_lookup::status(&app.conn, e.provider).unwrap_or_default())
            .collect();
        app.lookup.status = Some((all, Instant::now()));
        if app.lookup.running.load(Ordering::Relaxed) {
            app.lookup.reviews = None;
        }
    }
    let statuses = app
        .lookup
        .status
        .as_ref()
        .map(|s| s.0.clone())
        .unwrap_or_default();
    let running = app.lookup.running.load(Ordering::Relaxed);
    sites_settings(app, ui, &statuses, false);

    let waiting: i64 = statuses.iter().map(|s| s.pending + s.identified).sum();
    let runnable = app.runnable_sites();
    ui.horizontal_wrapped(|ui| {
        if running {
            crate::widgets::spinner(ui);
            ui.strong(at_work(waiting));
        }
        let used: Vec<String> = requests_today(app, &statuses);
        ui.weak(used.join(" · "));
    });
    near_limit_warning(app, ui, &statuses);
    if waiting > 0 {
        let total = QueueStatus {
            pending: statuses.iter().map(|s| s.pending).sum(),
            identified: statuses.iter().map(|s| s.identified).sum(),
            ..Default::default()
        };
        let pace = app.pace(
            runnable
                .first()
                .map_or(pandeh_lookup::ehentai::SITE, |p| p.pace_key()),
        );
        let batch = runnable.first().map_or(25, |p| p.batch_size());
        ui.weak(format!(
            "At this pace the queue needs {}.",
            duration(pandeh_lookup::eta_ms(&total, &pace, batch))
        ));
    }
    // Stops, once per pace group.
    let mut shown: Vec<&str> = Vec::new();
    for (i, e) in app.lookup.sites.clone().iter().enumerate() {
        let Some(msg) = statuses.get(i).and_then(|s| s.halted.clone()) else {
            continue;
        };
        if shown.contains(&e.provider.pace_key()) {
            continue;
        }
        shown.push(e.provider.pace_key());
        let sisters: Vec<&str> = app
            .lookup
            .sites
            .iter()
            .filter(|s| s.provider.pace_key() == e.provider.pace_key())
            .map(|s| s.provider.name())
            .collect();
        ui.colored_label(WARN, format!("{}: {msg}", sisters.join(" and ")));
        ui.horizontal(|ui| {
            ui.label("These stay stopped until you resume them. Deal with the cause first (wait out a ban, or sign in again).");
            let st = statuses.get(i).cloned().unwrap_or_default();
            resume_button(app, ui, e.provider, &st);
        });
    }
    if running {
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    let chain = app.search_chain();
    let targets = app.targets();
    let mut queue: Option<Vec<i64>> = None;
    let any_halted = statuses.iter().any(|s| s.halted.is_some());
    ui.horizontal(|ui| {
        let can_queue = !chain.is_empty();
        if ui.add_enabled(can_queue && !targets.is_empty(), egui::Button::new(format!("Queue selection{}", count(targets.len())))).on_hover_text(SELECTION_TIP).clicked() {
            queue = Some(targets.clone());
        }
        if ui.add_enabled(can_queue, egui::Button::new(format!("Queue the library list{}", count(app.ids.len())))).on_hover_text(LIST_TIP).clicked() {
            app.lookup.confirm_all = true;
        }
        if running {
            if ui.button("Pause").clicked() {
                app.stop_lookup();
            }
        } else {
            start_button(app, ui, waiting, !runnable.is_empty() && !any_halted);
        }
        if ui.button("Clear finished").on_hover_text(CLEAR_TIP).clicked() {
            let _ = pandeh_lookup::clear_finished(&app.conn);
            app.lookup.status = None;
        }
        if ui
            .add_enabled(waiting > 0, egui::Button::new("Cancel waiting"))
            .on_hover_text("Stops the lookup and empties the queue. Results so far stay.")
            .clicked()
        {
            app.stop_lookup();
            let n = pandeh_lookup::cancel_waiting(&app.conn).unwrap_or(0);
            app.tools.message = Some(format!("Took {n} waiting galleries off the queue."));
            pandeh_core::log::info("lookup", format!("Canceled {n} waiting galleries"));
            app.lookup.status = None;
        }
        if ui
            .add_enabled(!running && !any_halted, egui::Button::new("Refresh linked"))
            .on_hover_text("Reads every linked gallery's tags and details from its site again. One request per 25 galleries, no searches.")
            .clicked()
        {
            app.reread_linked(&ctx, None, true);
        }
    });
    if chain.is_empty() {
        ui.colored_label(WARN, "Enable at least one site to queue galleries.");
    }
    queue = queue.or(confirm_queue_list(app, ui));
    if let Some(ids) = queue {
        app.queue_galleries(&ctx, ids, false, true);
    }

    ui.separator();
    languages(app, ui);
    search_scope(app, ui);
    update_check_setting(app, ui);
    resume_after_ban_setting(app, ui);
    follow_reader_setting(app, ui);
    comments_setting(app, ui);
    notes_setting(app, ui);
    chapters_setting(app, ui);
    egui::CollapsingHeader::new("Pace")
        .open(crate::find::unfold(ui, "Pace"))
        .show(ui, |ui| pace_settings(app, ui, false));
    // Open until there is a sign-in to speak of.
    let none_yet = no_sign_in(app);
    egui::CollapsingHeader::new("Sign-in")
        .default_open(none_yet)
        .show(ui, |ui| sign_in(app, ui));

    ui.separator();
    let to_review: i64 = statuses.iter().map(|s| s.review).sum();
    ui.horizontal(|ui| {
        ui.label(format!("{to_review} to review."));
        if ui
            .button("Open the Lookup view")
            .on_hover_text("The queue and the reviews, in place of the library")
            .clicked()
        {
            app.lookup.open = true;
            app.ai.open = false;
            app.downloads.open = false;
            app.tools.open = false;
        }
    });
}

/// The sites in the order they are asked, each on or off. `side`: in the Lookup view's
/// sidebar, where the shelves and the toolbar already have the counts and what was missed.
fn sites_settings(app: &mut App, ui: &mut egui::Ui, statuses: &[QueueStatus], side: bool) {
    let mut sites_changed = false;
    let mut move_up: Option<usize> = None;
    egui::Grid::new("lookup_sites")
        .num_columns(4)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            let n = app.lookup.sites.len();
            for i in 0..n {
                let status = statuses.get(i).cloned().unwrap_or_default();
                let p = app.lookup.sites[i].provider;
                let signed_in = app.signed_in(p.site());
                let entry = &mut app.lookup.sites[i];
                ui.horizontal(|ui| {
                    ui.label(format!("{}.", i + 1));
                    sites_changed |= ui.checkbox(&mut entry.enabled, p.name()).changed();
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(i > 0, egui::Button::new("⬆").small())
                        .on_hover_text("Try this site earlier")
                        .clicked()
                    {
                        move_up = Some(i);
                    }
                    if ui
                        .add_enabled(i + 1 < n, egui::Button::new("⬇").small())
                        .on_hover_text("Try this site later")
                        .clicked()
                    {
                        move_up = Some(i + 1);
                    }
                });
                if side {
                    if entry.enabled && p.needs_sign_in() && !signed_in {
                        ui.colored_label(WARN, "Needs your sign-in")
                            .on_hover_text("Skipped until then: Sign-in, below");
                    }
                    ui.end_row();
                    continue;
                }
                let waiting = status.pending + status.identified;
                ui.label(format!(
                    "{waiting} waiting · {} matched · {} to review · {} not found · {} failed",
                    status.done, status.review, status.none, status.failed
                ));
                if entry.enabled && p.needs_sign_in() && !signed_in {
                    ui.colored_label(
                        WARN,
                        "Needs your sign-in (Sign-in, below): skipped until then",
                    );
                } else {
                    ui.label("");
                }
                ui.end_row();
            }
        });
    if let Some(i) = move_up {
        app.lookup.sites.swap(i - 1, i);
        sites_changed = true;
    }
    if sites_changed {
        app.save_lookup_sites();
        app.lookup.status = None;
        // The galleries waiting follow the new order (while the lookup runs, from its next start).
        if !app.lookup.running.load(Ordering::Relaxed) {
            let tidy = app.tidy();
            app.tidy_later(tidy);
        }
    }
    // A signed-in ExHentai stands in for E-Hentai; offer it the galleries E-Hentai did not find.
    for (covered, by) in app.stand_ins() {
        let covered_name = pandeh_lookup::provider(covered).map_or(covered, |p| p.name());
        ui.weak(format!(
            "{} is searched instead of {covered_name}: it shows all of {covered_name}'s galleries and the ones {covered_name} hides, so nothing has to be searched twice.",
            by.name()
        ));
        if side {
            continue;
        }
        let missed = pandeh_lookup::not_found_elsewhere(&app.conn, covered, by.site())
            .map(|v| v.len())
            .unwrap_or(0);
        if missed > 0
            && ui
                .button(format!(
                    "Search {} for the {missed} {covered_name} did not find",
                    by.name()
                ))
                .on_hover_text(MISSED_TIP)
                .clicked()
        {
            app.search_missed(ui.ctx(), covered, by, missed, true);
        }
    }
}

/// How often each group of sites is asked, and at most how much a day. `side`: in the Lookup
/// view's sidebar, a line for each.
fn pace_settings(app: &mut App, ui: &mut egui::Ui, side: bool) {
    for pace in pace_groups(&app.lookup.sites) {
        let names: Vec<&str> = app
            .lookup
            .sites
            .iter()
            .filter(|e| e.provider.pace_key() == pace)
            .map(|e| e.provider.name())
            .collect();
        ui.strong(names.join(" and "));
        let mut changed = false;
        let mut s = app.pace(pace);
        let (mut search, mut api) = (
            s.search_interval_ms as f64 / 1000.0,
            s.api_interval_ms as f64 / 1000.0,
        );
        ui.horizontal_wrapped(|ui| {
                ui.label("One search every");
                changed |= ui.add(egui::DragValue::new(&mut search).range(pandeh_lookup::MIN_SEARCH_INTERVAL_MS as f64 / 1000.0..=600.0).speed(0.1)).changed();
                if side {
                    ui.label("s");
                    ui.end_row();
                    ui.set_row_height(ui.spacing().interact_size.y);
                    ui.label("One metadata request every").on_hover_text("For 25 galleries, only when the results page lacks the tags");
                } else {
                    ui.label("s · one metadata request (25 galleries, only when the results page lacks the tags) every");
                }
                changed |= ui.add(egui::DragValue::new(&mut api).range(pandeh_lookup::MIN_API_INTERVAL_MS as f64 / 1000.0..=600.0).speed(0.1)).changed();
                if side {
                    ui.label("s");
                    ui.end_row();
                } else {
                    ui.label("s ·");
                }
                changed |= ui
                    .checkbox(&mut s.cap_on, if side { "At most" } else { "at most" })
                    .on_hover_text("A daily request limit. Off unless chosen: no daily quota has been seen on E-Hentai, only bans for asking too fast, which the pace above prevents.")
                    .changed();
                changed |= ui.add_enabled(s.cap_on, egui::DragValue::new(&mut s.daily_cap).range(1..=pandeh_lookup::MAX_DAILY_CAP)).changed();
                ui.label("requests a day");
            });
        if changed {
            s.search_interval_ms = (search * 1000.0) as i64;
            s.api_interval_ms = (api * 1000.0) as i64;
            app.lookup.settings.insert(pace, s);
            app.save_lookup_settings(pace);
        }
        ui.add_space(4.0);
    }
    ui.horizontal(|ui| {
        crate::help::link(app, ui, "lookup");
    });
}

/// Whether no site has a sign-in yet.
fn no_sign_in(app: &mut App) -> bool {
    app.lookup
        .sites
        .clone()
        .iter()
        .all(|e| !app.signed_in(e.provider.site()))
}

/// The settings beside the lookup, and the button that shows them.
const SETTINGS: &str = "Lookup settings";

/// The lookup's settings in the Lookup view: those of Settings → Lookup, in parts.
fn side_settings(app: &mut App, ui: &mut egui::Ui, statuses: &[QueueStatus]) {
    use crate::library::{settings_part, settings_part_shut};
    settings_part(ui, "Sites", "", |ui| {
        sites_settings(app, ui, statuses, true)
    });
    settings_part(ui, "Searching", "", |ui| {
        languages(app, ui);
        search_scope(app, ui);
        resume_after_ban_setting(app, ui);
    });
    settings_part(ui, "In the background", "", |ui| {
        update_check_setting(app, ui);
        comments_setting(app, ui);
        notes_setting(app, ui);
        chapters_setting(app, ui);
    });
    settings_part(ui, "Pace", "", |ui| pace_settings(app, ui, true));
    // Open until there is a sign-in to speak of.
    let none_yet = no_sign_in(app);
    let sign_in_part = |ui: &mut egui::Ui| {
        // How it went is said in the Settings window, which isn't open here: the status bar says it.
        let before = app.tools.message.take();
        sign_in(app, ui);
        if let Some(msg) = std::mem::replace(&mut app.tools.message, before) {
            app.status = Some(msg);
        }
    };
    if none_yet {
        settings_part(ui, "Sign-in", "", sign_in_part);
    } else {
        settings_part_shut(ui, "Sign-in", "", sign_in_part);
    }
}

/// Sign-in, one box per cookie, per group of sister sites (typed once for all
/// of them). Values are kept in the operating system's credential store, never
/// the database, exports or logs, and sent only to their site.
pub(crate) fn sign_in(app: &mut App, ui: &mut egui::Ui) {
    for pace in pace_groups(&app.lookup.sites) {
        let sites: Vec<&'static dyn Provider> = app
            .lookup
            .sites
            .iter()
            .filter(|e| e.provider.pace_key() == pace)
            .map(|e| e.provider)
            .collect();
        // Every field any of these sites needs, each once.
        let mut fields: Vec<pandeh_lookup::SignInField> = Vec::new();
        for p in &sites {
            for f in p.sign_in_fields() {
                if !fields.iter().any(|g| g.name == f.name) {
                    fields.push(*f);
                }
            }
        }
        if fields.is_empty() {
            continue;
        }
        let names: Vec<&str> = sites.iter().map(|p| p.name()).collect();
        ui.add_space(4.0);
        ui.label(egui::RichText::new(format!("{} account", names[0])).strong());
        let needed: Vec<&str> = sites
            .iter()
            .filter(|p| p.needs_sign_in())
            .map(|p| p.name())
            .collect();
        let optional: Vec<&str> = sites
            .iter()
            .filter(|p| !p.needs_sign_in())
            .map(|p| p.name())
            .collect();
        let mut why = Vec::new();
        if let Some(purpose) = sites.iter().find_map(|p| p.sign_in_purpose()) {
            why.push(purpose.to_string());
        } else if !optional.is_empty() {
            why.push(format!("optional for {}", optional.join(" and ")));
        }
        if !needed.is_empty() {
            why.push(format!("needed for {}", needed.join(" and ")));
        }
        ui.weak(format!(
            "{}. Paste just the value into each box, or a whole cookie line into any of them.",
            capitalize(&why.join(", "))
        ));

        // Where the user is signed in now, shown by member ID (never the secrets).
        for p in &sites {
            let stored = pandeh_lookup::net::session(p.site());
            ui.horizontal(|ui| match &stored {
                Some(c) => {
                    let id = pandeh_lookup::parse_cookie(c)
                        .into_iter()
                        .find(|(k, _)| k == "ipb_member_id")
                        .map(|(_, v)| format!(" as member {v}"))
                        .unwrap_or_default();
                    ui.label(format!("✔ {}: signed in{id}", p.name()));
                    if let Some((expires, reads, _)) = (p.site() == pandeh_lookup::schale::SITE)
                        .then(|| koakuma_key(&app.conn))
                        .flatten()
                    {
                        match key_problem(expires, reads, pandeh_core::now_ms()) {
                            Some(problem) => {
                                ui.colored_label(WARN, "⚠ see the key")
                                    .on_hover_text(problem);
                            }
                            None if expires > 0 => {
                                ui.weak(format!(
                                    "the key expires on {}",
                                    pandeh_core::log::stamp(expires)
                                        .chars()
                                        .take(10)
                                        .collect::<String>()
                                ));
                            }
                            None => {
                                ui.weak("the key doesn't expire");
                            }
                        }
                    }
                    if ui.small_button("Forget").clicked() {
                        let _ = pandeh_lookup::net::set_session(p.site(), "");
                        app.lookup.has_session.remove(p.site());
                    }
                }
                None => {
                    ui.weak(format!("{}: not signed in", p.name()));
                }
            });
        }

        let mut spread: Option<Vec<(String, String)>> = None;
        // Room for the labels in the Lookup view's sidebar.
        let box_w = (ui.available_width() - 130.0).clamp(120.0, 260.0);
        egui::Grid::new(("sign-in", pace))
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for f in &fields {
                    ui.label(f.label);
                    let text = app.lookup.cookie.entry(f.name).or_default();
                    ui.add(
                        egui::TextEdit::singleline(text)
                            .password(f.secret)
                            .desired_width(box_w),
                    );
                    ui.end_row();
                    let value = text.trim().to_string();
                    if value.contains('=')
                        && pandeh_lookup::parse_cookie(&value)
                            .iter()
                            .any(|(k, _)| fields.iter().any(|g| g.name == k))
                    {
                        // A whole cookie line pasted in (one naming a box: a value may hold "=" itself): spread it over the boxes.
                        text.clear();
                        spread = Some(pandeh_lookup::parse_cookie(&value));
                    } else if let Some(problem) =
                        (!value.is_empty()).then(|| (f.check)(&value)).flatten()
                    {
                        ui.label("");
                        ui.colored_label(WARN, format!("{} {problem}", f.label));
                        ui.end_row();
                    }
                }
            });
        for (k, v) in spread.unwrap_or_default() {
            if let Some(g) = fields.iter().find(|g| g.name == k) {
                app.lookup.cookie.insert(g.name, v);
            }
        }

        let typed: HashMap<&'static str, String> = app.lookup.cookie.clone();
        let value = |name: &str| typed.get(name).cloned();
        let ready: Vec<(&'static dyn Provider, String)> = sites
            .iter()
            .filter_map(|p| pandeh_lookup::build_cookie(p.sign_in_fields(), value).map(|c| (*p, c)))
            .collect();
        let invalid = fields.iter().any(|f| {
            value(f.name).is_some_and(|v| !v.trim().is_empty() && (f.check)(v.trim()).is_some())
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!ready.is_empty() && !invalid, egui::Button::new("Save"))
                .clicked()
            {
                let mut saved = Vec::new();
                let mut failed = None;
                let mut fetching = None;
                for (p, cookie) in &ready {
                    // ExHentai runs off the E-Hentai sign-in: its own cookie is handed out by the site.
                    if p.site() == pandeh_lookup::ehentai::EX_SITE
                        && !pandeh_lookup::parse_cookie(cookie)
                            .iter()
                            .any(|(k, _)| k == "igneous")
                    {
                        fetching = Some(p.name());
                        let (cookie, site, name, tx, ctx) = (
                            cookie.clone(),
                            p.site(),
                            p.name(),
                            app.events_tx.clone(),
                            ui.ctx().clone(),
                        );
                        std::thread::spawn(move || {
                            let msg = match pandeh_lookup::net::add_exhentai_igneous(&cookie)
                                .and_then(|full| pandeh_lookup::net::set_session(site, &full))
                            {
                                Ok(()) => format!("Signed in to {name}."),
                                Err(e) => format!("Not signed in to {name}: {e:#}"),
                            };
                            pandeh_core::log::info("lookup", msg.clone());
                            let _ = tx.send(Event::LookupSignedIn(msg));
                            ctx.request_repaint();
                        });
                        continue;
                    }
                    match pandeh_lookup::net::set_session(p.site(), cookie) {
                        Ok(()) => {
                            saved.push(p.name());
                            // Another key: what was known of the last one no longer holds.
                            if p.site() == pandeh_lookup::schale::SITE {
                                let _ = app.conn.execute(
                                    "DELETE FROM settings WHERE key IN (?1, ?2)",
                                    [KOAKUMA_KEY, KOAKUMA_KEY_TOLD],
                                );
                                app.ask_koakuma_key();
                            }
                        }
                        Err(e) => failed = Some(format!("{e:#}")),
                    }
                    app.lookup.has_session.remove(p.site());
                }
                let missing: Vec<&str> = sites
                    .iter()
                    .filter(|p| !ready.iter().any(|r| r.0.site() == p.site()))
                    .map(|p| p.name())
                    .collect();
                let mut msg = format!("Signed in to {}.", saved.join(" and "));
                if let Some(name) = fetching {
                    msg.push_str(&format!(" Asking {name} for its cookie…"));
                }
                if !missing.is_empty() {
                    let empty: Vec<&str> = fields
                        .iter()
                        .filter(|f| f.required && value(f.name).is_none_or(|v| v.trim().is_empty()))
                        .map(|f| f.label)
                        .collect();
                    msg.push_str(&format!(
                        " {} also needs: {}.",
                        missing.join(" and "),
                        empty.join(", ")
                    ));
                }
                if let Some(e) = failed {
                    msg = format!("Could not save the sign-in: {e}");
                }
                app.tools.message = Some(msg);
                for f in &fields {
                    app.lookup.cookie.remove(f.name);
                }
            }
            if invalid {
                ui.colored_label(WARN, "Fix the value marked above first.");
            } else if ready.is_empty()
                && fields
                    .iter()
                    .any(|f| value(f.name).is_some_and(|v| !v.trim().is_empty()))
            {
                ui.weak("Fill in the rest to save.");
            }
        });
        let igneous = fields.iter().any(|f| f.name == "igneous");
        let help = sites.iter().find_map(|p| p.sign_in_help());
        if igneous {
            ui.weak("Or from the browser: signed in on e-hentai.org, with the browser companion installed, click PandEH Script Settings in the site's top bar, then Send sign-in to PandEH. That fills in both sites.");
        }
        // One per site group: the same title twice would be one header to egui, and neither would open.
        egui::CollapsingHeader::new("Where do I find these?").id_salt(("sign-in help", pace)).show(ui, |ui| {
            if let Some(h) = help {
                ui.label(h);
                return;
            }
            ui.label(format!(
                "1. Sign in to {} in your browser.\n\
                 2. Press F12 to open the developer tools.\n\
                 3. Chrome or Edge: Application → Cookies. Firefox: Storage → Cookies. Pick the site.\n\
                 4. Copy the Value of ipb_member_id and ipb_pass_hash{}.",
                names[0],
                if igneous {
                    ".\n\nExHentai uses the same two: its own cookie (igneous) is fetched from exhentai.org when you save. Only if that fails, copy igneous from exhentai.org's cookies in the browser"
                } else {
                    ""
                }
            ));
        });
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// What the user decided about a review entry.
pub(crate) enum Decision {
    /// This candidate.
    Accept(usize),
    /// None of them; come back to it later.
    Skip,
    /// None of them; this link instead.
    Link(String),
}

/// What the right-click menu on the To review list does, to the galleries it was opened on.
enum RowAction {
    Skip,
    SearchAgain,
    Doubles,
    /// Off the queue or the list (`remove_entry`).
    Remove,
    /// Read a matched gallery's metadata again.
    Refresh,
    OpenSource,
    Show,
}

// ---- The Lookup view ------------------------------------------------------------
//
// In place of the library, like Downloads: the queue in the middle, sorted onto
// shelves (to review, waiting, matched, not found, failed), and the selected
// gallery on the right. Reviewing is done there, with the keyboard if wanted:
// Up/Down to move, 1-9 to look at a candidate, Enter to accept it, N for none of these.

/// The parts of the queue the view lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shelf {
    Review,
    Waiting,
    Matched,
    NotFound,
    Failed,
}

impl Shelf {
    /// In the order they are gone through: what waits, what needs you, what found nothing, then what is done.
    const ALL: [Shelf; 5] = [
        Shelf::Waiting,
        Shelf::Review,
        Shelf::NotFound,
        Shelf::Failed,
        Shelf::Matched,
    ];

    fn label(self) -> &'static str {
        match self {
            Shelf::Review => "To review",
            Shelf::Waiting => "Waiting",
            Shelf::Matched => "Matched",
            Shelf::NotFound => "Not found",
            Shelf::Failed => "Failed",
        }
    }

    fn states(self) -> &'static [&'static str] {
        match self {
            Shelf::Review => &["review"],
            Shelf::Waiting => &["pending", "identified"],
            Shelf::Matched => &["done"],
            Shelf::NotFound => &["none"],
            Shelf::Failed => &["failed"],
        }
    }

    fn count(self, s: &QueueStatus) -> i64 {
        match self {
            Shelf::Review => s.review,
            Shelf::Waiting => s.pending + s.identified,
            Shelf::Matched => s.done,
            Shelf::NotFound => s.none,
            Shelf::Failed => s.failed,
        }
    }
}

/// How many entries a shelf lists at most (the review shelf: what `reviews` returns).
const SHELF_LIMIT: usize = 2000;
const ROW_H: f32 = 26.0;

impl App {
    /// Queue counts per site, read again about once a second.
    fn lookup_statuses(&mut self) -> Vec<QueueStatus> {
        if self
            .lookup
            .status
            .as_ref()
            .is_none_or(|s| s.1.elapsed() > Duration::from_secs(1))
        {
            let all: Vec<QueueStatus> = self
                .lookup
                .sites
                .iter()
                .map(|e| pandeh_lookup::status(&self.conn, e.provider).unwrap_or_default())
                .collect();
            self.lookup.status = Some((all, Instant::now()));
            if self.lookup.running.load(Ordering::Relaxed) {
                self.lookup.reviews = None;
                self.lookup.entries = None;
            }
        }
        self.lookup
            .status
            .as_ref()
            .map(|s| s.0.clone())
            .unwrap_or_default()
    }

    /// Galleries waiting for review, for the top bar.
    /// Esc in a view (Lookup, Downloads, the Dupe Checker) goes back to the library, unless
    /// the view has something of its own for Esc first: rows picked, a side-by-side compare
    /// or a question open, text being typed, a menu or another window open. Called before
    /// the views are drawn; the key is used up when it goes back.
    pub(crate) fn escape_to_library(&mut self, ctx: &egui::Context) {
        if !(self.lookup.open || self.downloads.open || self.doubles.open || self.ai.open)
            || !ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            return;
        }
        let d = &self.doubles;
        let view_has_it = (self.ai.open && !self.ai.picked.is_empty())
            || (self.lookup.open
                && (!self.lookup.picked.is_empty()
                    || (self.lookup.editions.open && !self.lookup.editions.picked.is_empty())))
            || (self.doubles.open
                && (d.compare.is_some()
                    || d.pages_view.is_some()
                    || d.confirm_ids.is_some()
                    || d.confirm_all
                    || !d.dupes_picked.is_empty()
                    || !d.versions_picked.is_empty()
                    || !d.picked.is_empty()));
        let elsewhere = ctx.memory(|m| m.focused().is_some())
            || egui::Popup::is_any_open(ctx)
            || self.org.typing
            || self.tools.open
            || self.tools.settings_open
            || self.reader.is_some()
            || self.shortcuts.open
            || self.roots_dialog.open
            || self.bulk.manager_open;
        if view_has_it || elsewhere {
            return;
        }
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        self.lookup.open = false;
        self.downloads.open = false;
        self.doubles.open = false;
        self.ai.open = false;
    }

    /// What waits for you in the Lookup view, for the top bar: To review, Not found, Failed
    /// and Other edition together (not what's queued or matched), and each, for its hover.
    pub fn lookup_waiting_on_you(&mut self) -> (i64, String) {
        if !self.lookup.enabled {
            return (0, String::new());
        }
        let st = self.lookup_statuses();
        let sum = |f: fn(&QueueStatus) -> i64| st.iter().map(f).sum::<i64>();
        let (review, none, failed) = (sum(|s| s.review), sum(|s| s.none), sum(|s| s.failed));
        let editions = self.other_editions_count() as i64;
        (review + none + failed + editions, format!("To review {review} · Not found {none} · Failed {failed} · Other edition {editions}"))
    }

    /// Marking a gallery for deletion (or taking it off) changes what the shelves list: read again.
    fn shelves_follow_queue(&mut self) {
        let queue = (
            self.tools.queued_ids.len(),
            self.tools.queued_ids.iter().sum::<i64>(),
        );
        if self.lookup.reviews_queue != queue {
            self.lookup.reviews_queue = queue;
            self.lookup.reviews = None;
            self.lookup.entries = None;
            self.lookup.status = None;
        }
    }

    fn lookup_reviews(&mut self) -> Vec<Review> {
        self.shelves_follow_queue();
        if self.lookup.reviews.is_none() {
            let mut list = pandeh_lookup::reviews(&self.conn).ok();
            // Shown as View → Title says (display_title then holds the name as shown).
            for r in list.iter_mut().flatten() {
                r.display_title = self.shown_name(
                    &r.local_title,
                    &r.display_title,
                    r.title_edited,
                    &r.title_jpn,
                );
            }
            self.lookup.reviews = list;
        }
        self.lookup.reviews.clone().unwrap_or_default()
    }

    fn lookup_entries(&mut self, shelf: Shelf) -> Vec<pandeh_lookup::Entry> {
        self.shelves_follow_queue();
        let stale = self
            .lookup
            .entries
            .as_ref()
            .is_none_or(|e| e.0 != shelf || e.2.elapsed() > Duration::from_secs(3));
        if stale {
            let mut list =
                pandeh_lookup::entries(&self.conn, shelf.states(), SHELF_LIMIT).unwrap_or_default();
            for e in &mut list {
                e.display_title =
                    self.shown_name(&e.title, &e.display_title, e.title_edited, &e.title_jpn);
            }
            self.lookup.entries = Some((shelf, list, Instant::now()));
        }
        self.lookup
            .entries
            .as_ref()
            .map(|e| e.1.clone())
            .unwrap_or_default()
    }

    /// Download one candidate cover in the background (once; made again from the download
    /// if its picture was let go meanwhile).
    pub(crate) fn fetch_lookup_cover(&mut self, ctx: &egui::Context, url: String) {
        if url.is_empty() {
            return;
        }
        let kept = match self.lookup.covers.want(&url) {
            crate::textures::Need::Nothing => return,
            crate::textures::Need::Download => None,
            crate::textures::Need::Decode(file) => Some(file),
        };
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let file = kept.or_else(|| {
                let http = pandeh_lookup::net::Http::default();
                http.get_bytes(&url).ok().map(Arc::new)
            });
            let img = file
                .as_ref()
                .and_then(|b| pandeh_core::decode::decode(b).ok());
            let _ = tx.send(Event::LookupCover(url, img, file));
            ctx.request_repaint();
        });
    }

    /// Carry out a review decision.
    pub(crate) fn decide(&mut self, ctx: &egui::Context, r: &Review, choice: Decision) {
        let now = pandeh_core::now_ms();
        match choice {
            Decision::Accept(i) => {
                let summary = format!(
                    "Match accepted: {}",
                    pandeh_core::history::what(&self.conn, &[r.gallery_id])
                );
                let _ = pandeh_core::history::change(
                    &self.conn,
                    "lookup",
                    &summary,
                    &[r.gallery_id],
                    |c| pandeh_lookup::accept(c, r, i, now),
                );
                if self.lookup.enabled {
                    // A choice whose tags are not known yet is fetched by the queue.
                    self.start_lookup(ctx);
                }
            }
            Decision::Skip => {
                let summary = format!(
                    "Review skipped: {}",
                    pandeh_core::history::what(&self.conn, &[r.gallery_id])
                );
                let _ = pandeh_core::history::change(
                    &self.conn,
                    "lookup",
                    &summary,
                    &[r.gallery_id],
                    |c| pandeh_lookup::skip(c, r.gallery_id, &r.site, now),
                );
            }
            Decision::Link(url) => {
                let fetch = self.lookup.enabled;
                let summary = format!(
                    "Linked {url}: {}",
                    pandeh_core::history::what(&self.conn, &[r.gallery_id])
                );
                self.status = Some(
                    match pandeh_core::history::change(
                        &self.conn,
                        "lookup",
                        &summary,
                        &[r.gallery_id],
                        |c| pandeh_lookup::link_instead(c, r, &url, fetch, now),
                    ) {
                        Ok(Some(site)) => {
                            self.start_lookup(ctx);
                            format!("Linked to {}; fetching its tags.", site.name())
                        }
                        Ok(None) => {
                            "Link saved. PandEH cannot read tags from that site yet.".to_string()
                        }
                        Err(e) => format!("Could not save the link: {e:#}"),
                    },
                );
            }
        }
        self.lookup.none_of_these = None;
        self.lookup.none_link.clear();
        self.cards.remove(&r.gallery_id);
        self.tags_changed(r.gallery_id);
        self.lookup_changed();
        self.lookup.entries = None;
    }
}

/// The cover shown for a candidate: from the results page, else the first one's metadata.
fn candidate_thumb(r: &Review, i: usize) -> String {
    match (
        r.candidates.get(i).and_then(|c| c.listing.as_ref()),
        &r.metadata,
        i,
    ) {
        (Some(l), _, _) if !l.thumb.is_empty() => l.thumb.clone(),
        (_, Some(m), 0) => m.thumb.clone(),
        _ => String::new(),
    }
}

/// What is known about a candidate beyond its title.
fn candidate_meta(r: &Review, i: usize) -> Option<&pandeh_lookup::Metadata> {
    match (
        r.candidates.get(i).and_then(|c| c.listing.as_ref()),
        &r.metadata,
        i,
    ) {
        (Some(l), _, _) => Some(l),
        (None, Some(m), 0) => Some(m),
        _ => None,
    }
}

/// MB as E-Hentai and Windows count them (1,024 × 1,024 bytes), so sizes here and there compare.
fn mb(bytes: i64) -> f64 {
    bytes as f64 / 1_048_576.0
}

fn site_name(site: &str) -> &str {
    pandeh_lookup::provider(site).map_or(site, |p| p.name())
}

impl App {
    /// The lookup queue changed elsewhere: read the shown shelf again.
    pub fn reload_lookup_shelf(&mut self) {
        self.lookup.entries = None;
    }

    /// The shelf shown, by the name `show_lookup_shelf` takes.
    pub fn lookup_shelf_name(&self) -> &'static str {
        if self.lookup.editions.open {
            return "Other edition";
        }
        self.lookup.shelf.label()
    }

    /// Open the Lookup view on a shelf by name (for screenshots, and Remember your place).
    pub fn show_lookup_shelf(&mut self, name: &str) {
        if name.to_lowercase().replace(' ', "") == "otheredition" {
            self.lookup.open = true;
            self.lookup.editions.open = true;
            return;
        }
        let found = Shelf::ALL.into_iter().find(|s| {
            s.label().to_lowercase().replace(' ', "") == name.to_lowercase().replace(' ', "")
        });
        if let Some(s) = found.or(if name == "review" {
            Some(Shelf::Review)
        } else {
            None
        }) {
            self.lookup.open = true;
            self.ai.open = false;
            self.lookup.shelf = s;
        }
    }
}

/// A time as "2026-11-14 19:27" (no seconds), for the lists.
fn short_stamp(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let s = pandeh_core::log::stamp(ms);
    s.get(..16).unwrap_or(&s).to_string()
}

/// What an entry's Note column says.
fn entry_note(e: &pandeh_lookup::Entry) -> String {
    match (e.state.as_str(), e.detail.as_str()) {
        ("identified", "chosen") => "reading the chosen match".to_string(),
        ("identified", "refresh" | "relinked") => "reading again".to_string(),
        ("identified", _) => "found; reading tags".to_string(),
        ("done", _) => e.source_url.clone().unwrap_or_default(),
        (_, d) => d.to_string(),
    }
}

/// Sort the shown shelf by one of its columns (numbered as the list shows them).
fn sort_rows(
    reviews: &mut [Review],
    entries: &mut [pandeh_lookup::Entry],
    col: usize,
    high_first: bool,
) {
    use std::cmp::Ordering;
    let flip = |o: Ordering| if high_first { o.reverse() } else { o };
    let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
    let num = |a: f64, b: f64| a.partial_cmp(&b).unwrap_or(Ordering::Equal);
    reviews.sort_by(|a, b| {
        flip(match col {
            0 => text(&a.display_title, &b.display_title),
            1 => a.local_pages.cmp(&b.local_pages),
            2 => text(
                a.candidates.first().map_or("", |c| c.title.as_str()),
                b.candidates.first().map_or("", |c| c.title.as_str()),
            ),
            3 => a.candidates.len().cmp(&b.candidates.len()),
            4 => num(a.confidence, b.confidence),
            _ => a.searched_at.cmp(&b.searched_at),
        })
    });
    entries.sort_by(|a, b| {
        flip(match col {
            0 => text(&a.display_title, &b.display_title),
            1 => a.pages.cmp(&b.pages),
            2 => text(site_name(&a.site), site_name(&b.site)),
            3 => num(a.confidence, b.confidence),
            4 => a.updated_at.cmp(&b.updated_at),
            _ => text(&entry_note(a), &entry_note(b)),
        })
    });
}

/// Draw one list row's text cells; `cols` are (text, x offset, color).
pub(crate) fn paint_row(
    ui: &egui::Ui,
    rect: egui::Rect,
    selected: bool,
    hovered: bool,
    cells: &[(String, f32, f32, Color32)],
) {
    let p = ui.painter();
    crate::widgets::fill_row(ui, rect, selected, hovered);
    let weak = ui.visuals().weak_text_color();
    let lighter = crate::widgets::weak_on(ui.visuals(), selected);
    // A hidden column is 0 wide (widgets::col_layout): nothing of it is drawn.
    for (text, x, w, color) in cells.iter().filter(|c| c.2 > 0.0) {
        let color = if *color == weak { &lighter } else { color };
        let galley = p.layout_no_wrap(text.clone(), crate::widgets::font(13.0), *color);
        let clip = egui::Rect::from_min_max(
            egui::pos2(rect.min.x + x, rect.min.y),
            egui::pos2(rect.min.x + x + w - 8.0, rect.max.y),
        )
        .intersect(p.clip_rect());
        p.with_clip_rect(clip).galley(
            egui::pos2(rect.min.x + x, rect.center().y - galley.size().y / 2.0),
            galley,
            *color,
        );
    }
}

pub fn view(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if !app.lookup.enabled {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Back to library").clicked() {
                    app.lookup.open = false;
                }
            });
            ui.add_space(12.0);
            ui.label("Online lookup is off.");
            if ui.button("Turn it on in Tools → Online lookup").clicked() {
                app.open_tool(crate::tools::Tab::Lookup);
            }
        });
        return;
    }
    let statuses = app.lookup_statuses();
    let running = app.lookup.running.load(Ordering::Relaxed);
    app.view_sidebar_key(&ctx);
    if app.lookup.show_settings {
        crate::library::settings_side(ui, "lookup_settings", SETTINGS, 340.0, |ui| {
            side_settings(app, ui, &statuses)
        });
    }
    if app.lookup.editions.open && !app.lookup.stats {
        crate::editions_ui::view(app, ui, |app, ui| {
            toolbar(app, ui, &statuses, running);
            ui.add_space(4.0);
            shelves(app, ui, &statuses);
        });
        return;
    }
    if app.lookup.stats {
        egui::CentralPanel::default().show(ui, |ui| {
            toolbar(app, ui, &statuses, running);
            ui.add_space(4.0);
            shelves(app, ui, &statuses);
            ui.separator();
            crate::lookup_stats_ui::view(app, ui);
        });
        return;
    }
    let shelf = app.lookup.shelf;
    let mut reviews = if shelf == Shelf::Review {
        app.lookup_reviews()
    } else {
        Vec::new()
    };
    let mut entries = if shelf == Shelf::Review {
        Vec::new()
    } else {
        app.lookup_entries(shelf)
    };
    match app.lookup.sort {
        // The Dupe Checker column: galleries it lists first (by what it says), then the rest.
        Some((6, high_first)) => {
            let key = |gid: i64| {
                let note = app.dupe_where(gid).unwrap_or_default();
                (note.is_empty(), note)
            };
            reviews.sort_by_cached_key(|r| key(r.gallery_id));
            entries.sort_by_cached_key(|e| key(e.gallery_id));
            if high_first {
                reviews.reverse();
                entries.reverse();
            }
        }
        Some((col, high_first)) => sort_rows(&mut reviews, &mut entries, col, high_first),
        None => {}
    }
    let ids: Vec<i64> = if shelf == Shelf::Review {
        reviews.iter().map(|r| r.gallery_id).collect()
    } else {
        entries.iter().map(|e| e.gallery_id).collect()
    };
    if app.lookup.selected.is_none_or(|s| !ids.contains(&s)) {
        app.lookup.selected = ids.first().copied();
    }
    let selected_index = app
        .lookup
        .selected
        .and_then(|s| ids.iter().position(|i| *i == s));
    // Several at once on every shelf (To review too, to send a batch back to Waiting).
    let multi = true;
    app.lookup.picked.retain(|g| ids.contains(g));

    // Keyboard, when nothing is being typed.
    let mut decision: Option<(usize, Decision)> = None;
    let mut row_action: Option<(Vec<i64>, RowAction)> = None;
    let mut reveal = false;
    if !app.org.typing && !app.tools.open && !app.tools.settings_open {
        let (up, down, left, right, enter, link, choice, shift, all, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::N),
                crate::keys::choice(i),
                i.modifiers.shift,
                i.modifiers.command && i.key_pressed(egui::Key::A),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if multi && all {
            app.lookup.picked = ids.iter().copied().collect();
        }
        if multi && escape {
            app.lookup.picked.clear();
        }
        if let Some(at) = selected_index {
            let to = if up && at > 0 {
                Some(at - 1)
            } else if down && at + 1 < ids.len() {
                Some(at + 1)
            } else {
                None
            };
            if let Some(to) = to {
                // Shift+arrows pick the rows passed over; plain arrows move and pick nothing.
                if multi && shift {
                    app.lookup.picked.insert(ids[at]);
                    app.lookup.picked.insert(ids[to]);
                } else {
                    app.lookup.picked.clear();
                    app.lookup.anchor = Some(ids[to]);
                }
                app.lookup.selected = Some(ids[to]);
                app.follow_review(Some(ids[to]));
                reveal = true;
            }
            if shelf == Shelf::Review {
                let r = &reviews[at];
                let shown = app.lookup.shown_candidate.get(&r.gallery_id);
                let shown = shown.copied().unwrap_or(0);
                // ← → look at the other candidates; a number accepts that one, Q none of them.
                let look = match (left, right) {
                    (true, false) => shown.checked_sub(1),
                    (false, true) => Some(shown + 1),
                    _ => None,
                };
                if let Some(to) = look.filter(|to| *to < r.candidates.len()) {
                    app.lookup.shown_candidate.insert(r.gallery_id, to);
                }
                if enter {
                    decision = Some((at, Decision::Accept(shown)));
                }
                // With several picked it isn't plain which one is meant.
                match choice.filter(|_| app.lookup.picked.len() < 2) {
                    Some(crate::keys::Choice::Nth(n)) if n <= r.candidates.len() => {
                        decision = Some((at, Decision::Accept(n - 1)));
                    }
                    Some(crate::keys::Choice::None) => decision = Some((at, Decision::Skip)),
                    _ => {}
                }
                if link {
                    app.lookup.none_of_these = Some(r.gallery_id);
                    app.lookup.none_link.clear();
                }
            }
        }
    }

    // The selected gallery, on the right.
    crate::library::side_or_bottom(ui.ctx(), "lookup_details", 460.0).show(ui, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                match (shelf, selected_index) {
                    _ if app.lookup.picked.len() > 1 => {
                        // The review shelf lists reviews: its picked ones read as entries for the actions.
                        let source = if shelf == Shelf::Review {
                            app.lookup_entries(Shelf::Review)
                        } else {
                            entries.clone()
                        };
                        let picked: Vec<pandeh_lookup::Entry> = source
                            .iter()
                            .filter(|e| app.lookup.picked.contains(&e.gallery_id))
                            .cloned()
                            .collect();
                        picked_details(app, ui, &picked);
                    }
                    (_, None) => {
                        ui.weak("Nothing here.");
                    }
                    (Shelf::Review, Some(at)) => {
                        review_details(app, ui, &reviews[at], at, &mut decision)
                    }
                    (_, Some(at)) => entry_details(app, ui, &entries[at]),
                }
            });
    });

    egui::CentralPanel::default().show(ui, |ui| {
        toolbar(app, ui, &statuses, running);
        ui.add_space(4.0);
        shelves(app, ui, &statuses);
        if shelf == Shelf::Review {
            ui.horizontal_wrapped(|ui| {
                if !ids.is_empty()
                    && ui
                        .small_button("Re-check")
                        .on_hover_text("Scores these again with the current matching, without asking the site; ones that now pass are accepted as the lookup would have")
                        .clicked()
                {
                    let threshold = app.pace(pandeh_lookup::ehentai::SITE).accept_threshold;
                    let r = pandeh_lookup::rescore_reviews(&app.conn, threshold, pandeh_core::now_ms()).unwrap_or_default();
                    app.status = Some(format!("Re-checked the reviews: {} accepted, {} sent to read their older versions.", r.accepted, r.to_versions));
                    if r.to_versions > 0 {
                        app.start_lookup(&ctx);
                    }
                    app.lookup_changed();
                    app.cards.clear();
                    app.tags_changed_all();
                }
            });
        }
        if matches!(shelf, Shelf::NotFound | Shelf::Failed) && !ids.is_empty() {
            if app.lookup.older.is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(5)) {
                app.lookup.older = Some((pandeh_lookup::older_matching_count(&app.conn).unwrap_or(0), Instant::now()));
            }
            let older = app.lookup.older.map_or(0, |o| o.0);
            ui.horizontal(|ui| {
                if shelf == Shelf::NotFound
                    && ui.button("Search them all again").on_hover_text("Each one goes back in the queue, on the site that found nothing.").clicked()
                {
                    let n = pandeh_lookup::search_again_not_found(&app.conn, pandeh_core::now_ms()).unwrap_or(0);
                    app.status = Some(format!("Searching {} again.", crate::widgets::galleries(n)));
                    app.lookup_changed();
                    app.lookup.entries = None;
                    app.lookup.older = None;
                    app.start_lookup(&ctx);
                }
                // Only when PandEH's matching has improved since some of these were searched.
                if older > 0
                    && ui
                        .button(format!("Try the improved matching ({older})"))
                        .on_hover_text("Searches again the not-found and failed galleries that were searched before the matching last improved. The rest stay as they are.")
                        .clicked()
                {
                    let n = pandeh_lookup::search_again_older(&app.conn, pandeh_core::now_ms()).unwrap_or(0);
                    app.status = Some(format!("Searching {n} galleries again with the improved matching."));
                    app.lookup_changed();
                    app.lookup.entries = None;
                    app.lookup.older = None;
                    app.start_lookup(&ctx);
                }
            });
        }
        ui.separator();

        // Column headings: click one to sort by it (again to turn it round), drag an edge to
        // resize. Names read A to Z first (the Dupe Checker column: the galleries it lists
        // first); numbers and times high to low first.
        use crate::widgets::Col;
        let weak = ui.visuals().weak_text_color();
        let when = if shelf == Shelf::Waiting { "Queued" } else { "Searched" };
        let (places, sort) = if shelf == Shelf::Review {
            let spec = [
                Col { label: "Yours", width: 300.0, flex: true, sort: Some(true), hide: false },
                Col { label: "Pages", width: 60.0, flex: false, sort: Some(false), hide: false },
                Col { label: "Best match", width: 250.0, flex: false, sort: Some(true), hide: false },
                Col { label: "Choices", width: 60.0, flex: false, sort: Some(false), hide: false },
                Col { label: "Score", width: 60.0, flex: false, sort: Some(false), hide: false },
                Col { label: when, width: 130.0, flex: false, sort: Some(false), hide: false },
                Col { label: "Dupe Checker", width: 130.0, flex: false, sort: Some(true), hide: false },
            ];
            app.list_header(ui, "lookup-review", &spec)
        } else {
            let spec = [
                Col { label: "Gallery", width: 300.0, flex: true, sort: Some(true), hide: false },
                Col { label: "Pages", width: 60.0, flex: false, sort: Some(false), hide: false },
                Col { label: "Site", width: 90.0, flex: false, sort: Some(true), hide: false },
                Col { label: "Score", width: 60.0, flex: false, sort: Some(false), hide: false },
                Col { label: when, width: 130.0, flex: false, sort: Some(false), hide: false },
                Col { label: "Note", width: 200.0, flex: false, sort: Some(true), hide: false },
                Col { label: "Dupe Checker", width: 130.0, flex: false, sort: Some(true), hide: false },
            ];
            app.list_header(ui, "lookup-list", &spec)
        };
        // The rows are sorted by this (above), from the next frame on.
        app.lookup.sort = sort;
        let cols: Vec<(&str, f32, f32)> = places.iter().map(|(x, w)| ("", *x, *w)).collect();
        if ids.is_empty() {
            ui.add_space(8.0);
            ui.weak(match shelf {
                Shelf::Review => "Nothing to review. Matches with the same page count and a confident title match are accepted automatically.",
                Shelf::Waiting => "Nothing waiting. Queue galleries from the library: right-click → Online lookup, or the buttons above.",
                _ => "Nothing here.",
            });
            return;
        }
        let text = ui.visuals().text_color();
        egui::ScrollArea::vertical().id_salt("lookup-list").auto_shrink([false, false]).show_rows(ui, ROW_H, ids.len(), |ui, range| {
            for at in range {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                let is_sel = crate::widgets::row_lit(app.lookup.picked.len(), app.lookup.picked.contains(&ids[at]), app.lookup.selected == Some(ids[at]));
                let cells: Vec<(String, f32, f32, Color32)> = if shelf == Shelf::Review {
                    let r = &reviews[at];
                    let best = r.candidates.first();
                    let best_pages = candidate_meta(r, 0).map(|m| m.pages);
                    let pages_color = if best_pages.is_some_and(|p| p != r.local_pages) { WARN } else { text };
                    vec![
                        (r.display_title.clone(), cols[0].1, cols[0].2, text),
                        (match best_pages {
                            Some(p) if p != r.local_pages => format!("{} / {p}", r.local_pages),
                            _ => r.local_pages.to_string(),
                        }, cols[1].1, cols[1].2, pages_color),
                        (best.map(|c| c.title.clone()).unwrap_or_default(), cols[2].1, cols[2].2, weak),
                        (r.candidates.len().to_string(), cols[3].1, cols[3].2, text),
                        (format!("{:.0}%", r.confidence * 100.0), cols[4].1, cols[4].2, text),
                        (short_stamp(r.searched_at), cols[5].1, cols[5].2, weak),
                        (app.dupe_where(r.gallery_id).unwrap_or_default(), cols[6].1, cols[6].2, WARN),
                    ]
                } else {
                    let e = &entries[at];
                    let note = entry_note(e);
                    vec![
                        (e.display_title.clone(), cols[0].1, cols[0].2, text),
                        (e.pages.to_string(), cols[1].1, cols[1].2, text),
                        (site_name(&e.site).to_string(), cols[2].1, cols[2].2, text),
                        (if e.confidence > 0.0 { format!("{:.0}%", e.confidence * 100.0) } else { String::new() }, cols[3].1, cols[3].2, text),
                        (short_stamp(e.updated_at), cols[4].1, cols[4].2, weak),
                        (note, cols[5].1, cols[5].2, if e.state == "failed" { WARN } else { weak }),
                        (app.dupe_where(e.gallery_id).unwrap_or_default(), cols[6].1, cols[6].2, WARN),
                    ]
                };
                paint_row(ui, rect, is_sel, crate::widgets::row_hovered(ui, &resp), &cells);
                if is_sel && reveal {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    let id = ids[at];
                    if multi && m.command {
                        // Ctrl+click: add or drop one, keeping the rest.
                        if app.lookup.picked.is_empty() {
                            app.lookup.picked.extend(app.lookup.selected);
                        }
                        if !app.lookup.picked.remove(&id) {
                            app.lookup.picked.insert(id);
                        }
                        app.lookup.anchor = Some(id);
                    } else if multi && m.shift {
                        // Shift+click: everything from the anchor to here.
                        let from = app.lookup.anchor.or(app.lookup.selected).and_then(|a| ids.iter().position(|g| *g == a)).unwrap_or(at);
                        let (lo, hi) = (from.min(at), from.max(at));
                        app.lookup.picked = ids[lo..=hi].iter().copied().collect();
                    } else {
                        app.lookup.picked.clear();
                        app.lookup.anchor = Some(id);
                    }
                    app.lookup.selected = Some(id);
                    app.follow_review(Some(id));
                }
                if shelf == Shelf::Review {
                    // Right click: on the picked ones when this row is one of them, else on this one.
                    if resp.secondary_clicked() && !app.lookup.picked.contains(&ids[at]) {
                        app.lookup.picked.clear();
                        app.lookup.anchor = Some(ids[at]);
                        app.lookup.selected = Some(ids[at]);
                        app.follow_review(Some(ids[at]));
                    }
                    resp.context_menu(|ui| {
                        let these: Vec<i64> = if app.lookup.picked.contains(&ids[at]) { ids.iter().copied().filter(|g| app.lookup.picked.contains(g)).collect() } else { vec![ids[at]] };
                        let n = if these.len() > 1 { format!(" ({})", these.len()) } else { String::new() };
                        if ui.button(format!("Skip{n}")).on_hover_text("Marked internal:skipped to come back to (search internal:skipped); the next site in the list, if any, gets a try").clicked() {
                            row_action = Some((these.clone(), RowAction::Skip));
                            ui.close();
                        }
                        if ui.button(format!("Search again{n}")).on_hover_text("Asks the site again with the current matching (Re-check only weighs what was found before)").clicked() {
                            row_action = Some((these.clone(), RowAction::SearchAgain));
                            ui.close();
                        }
                        if ui
                            .button(format!("Doubled pages{n}"))
                            .on_hover_text("Pages in a gallery more than once: checks these now and lists them in Dupe Checker → Doubled pages, saying why one is not listed. They stay in To review.")
                            .clicked()
                        {
                            row_action = Some((these.clone(), RowAction::Doubles));
                            ui.close();
                        }
                    });
                } else {
                    // The other shelves: what fits each, on the picked ones or this one.
                    if resp.secondary_clicked() && !app.lookup.picked.contains(&ids[at]) {
                        app.lookup.picked.clear();
                        app.lookup.anchor = Some(ids[at]);
                        app.lookup.selected = Some(ids[at]);
                    }
                    resp.context_menu(|ui| {
                        let these: Vec<i64> = if app.lookup.picked.contains(&ids[at]) { ids.iter().copied().filter(|g| app.lookup.picked.contains(g)).collect() } else { vec![ids[at]] };
                        let n = if these.len() > 1 { format!(" ({})", these.len()) } else { String::new() };
                        let mut item = |ui: &mut egui::Ui, label: String, hint: &str, action: RowAction| {
                            if ui.button(label).on_hover_text(hint).clicked() {
                                row_action = Some((these.clone(), action));
                                ui.close();
                            }
                        };
                        match shelf {
                            Shelf::Waiting => item(ui, format!("Take off the lookup queue{n}"), "Not searched; they can be queued again later", RowAction::Remove),
                            Shelf::NotFound | Shelf::Failed => {
                                item(ui, format!("Search again{n}"), "Asks the site again with the current matching", RowAction::SearchAgain);
                                item(ui, format!("Remove from Lookup{n}"), "Off the Lookup view's lists; the gallery and its files stay", RowAction::Remove);
                            }
                            Shelf::Matched => {
                                item(ui, format!("Read the metadata again{n}"), "Tags and titles from the site again (one request per 25 galleries, no search)", RowAction::Refresh);
                                if these.len() == 1 {
                                    item(ui, "Open the site's page".to_string(), "In the browser", RowAction::OpenSource);
                                }
                                item(ui, format!("Remove from Lookup{n}"), "Off the Lookup view's lists; the gallery, its link and tags stay", RowAction::Remove);
                            }
                            Shelf::Review => {}
                        }
                        ui.separator();
                        if these.len() == 1 {
                            item(ui, "Show in the library".to_string(), "Closes the Lookup view and selects it", RowAction::Show);
                        }
                        item(ui, format!("Doubled pages{n}"), "Pages in a gallery more than once: checks these now and lists them in Dupe Checker → Doubled pages", RowAction::Doubles);
                    });
                }
                if resp.double_clicked() {
                    if let Some(idx) = app.ids.iter().position(|g| *g == ids[at]) {
                        app.lookup.open = false;
                        app.selected = Some(idx);
                        app.reveal = Some(idx);
                    }
                }
            }
        });
    });

    if let Some((at, choice)) = decision {
        let r = reviews[at].clone();
        app.decide(&ctx, &r, choice);
        // On to the next one in line.
        app.lookup.selected = reviews
            .get(at + 1)
            .or(at.checked_sub(1).and_then(|p| reviews.get(p)))
            .map(|n| n.gallery_id);
        app.follow_review(app.lookup.selected);
    }
    if let Some((these, action)) = row_action {
        let now = pandeh_core::now_ms();
        let picked: std::collections::HashSet<i64> = these.iter().copied().collect();
        let sites: Vec<(i64, String)> = if shelf == Shelf::Review {
            reviews
                .iter()
                .filter(|r| picked.contains(&r.gallery_id))
                .map(|r| (r.gallery_id, r.site.clone()))
                .collect()
        } else {
            entries
                .iter()
                .filter(|e| picked.contains(&e.gallery_id))
                .map(|e| (e.gallery_id, e.site.clone()))
                .collect()
        };
        let what = pandeh_core::history::what(&app.conn, &these);
        match action {
            RowAction::Doubles => app.check_doubles(these),
            RowAction::Remove => {
                let summary = format!("Taken off the lookup's list: {what}");
                app.job(
                    &ctx,
                    format!("Taking {what} off the lookup's list"),
                    these.len(),
                    move |conn| {
                        pandeh_core::history::change_steps(
                            conn,
                            "lookup",
                            &summary,
                            &these,
                            &sites,
                            |c, (g, site)| pandeh_lookup::remove_entry(c, *g, site),
                        )
                        .map_err(|e| format!("Could not take them off: {e:#}"))
                    },
                    |app, _, done| {
                        if let Err(e) = done {
                            app.status = Some(e);
                        }
                        app.lookup.picked.clear();
                        app.lookup_changed();
                        app.lookup.entries = None;
                    },
                );
            }
            RowAction::Refresh => app.reread_linked(&ctx, Some(these), false),
            RowAction::OpenSource => {
                if let Some(url) = entries
                    .iter()
                    .find(|e| these.contains(&e.gallery_id))
                    .and_then(|e| e.source_url.clone())
                {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            }
            RowAction::Show => {
                if let Some(idx) = these
                    .first()
                    .and_then(|g| app.ids.iter().position(|x| x == g))
                {
                    app.lookup.open = false;
                    app.selected = Some(idx);
                    app.reveal = Some(idx);
                } else {
                    app.status = Some(
                        "Not in the list shown now (a search or filter leaves it out).".into(),
                    );
                }
            }
            RowAction::Skip | RowAction::SearchAgain => {
                let skip = matches!(action, RowAction::Skip);
                let summary = if skip {
                    format!("Review skipped: {what}")
                } else {
                    format!("Searched again: {what}")
                };
                // The next one in line that stays, when the one shown is among them.
                let next = app
                    .lookup
                    .selected
                    .filter(|s| picked.contains(s))
                    .map(|shown| {
                        let at = reviews
                            .iter()
                            .position(|r| r.gallery_id == shown)
                            .unwrap_or(0);
                        let stays = |r: &&Review| !picked.contains(&r.gallery_id);
                        reviews[at..]
                            .iter()
                            .find(stays)
                            .or(reviews[..at].iter().rev().find(stays))
                            .map(|r| r.gallery_id)
                    });
                app.job(
                    &ctx,
                    if skip {
                        format!("Skipping the review of {what}")
                    } else {
                        format!("Queueing {what} to be searched again")
                    },
                    these.len(),
                    move |conn| {
                        let done = pandeh_core::history::change_steps(
                            conn,
                            "lookup",
                            &summary,
                            &these,
                            &sites,
                            |c, (g, site)| {
                                if skip {
                                    pandeh_lookup::skip(c, *g, site, now)
                                } else {
                                    pandeh_lookup::search_again(c, *g, site, now)
                                }
                            },
                        );
                        (these, done.map_err(|e| format!("Could not do that: {e:#}")))
                    },
                    move |app, ctx, (these, done)| {
                        if let Err(e) = done {
                            app.status = Some(e);
                        }
                        for g in &these {
                            app.cards.remove(g);
                            app.tags_changed(*g);
                        }
                        // Unless another was gone to meanwhile.
                        if app.lookup.selected.is_some_and(|s| picked.contains(&s)) {
                            if let Some(next) = next {
                                app.lookup.selected = next;
                                app.follow_review(next);
                            }
                        }
                        app.lookup.picked.clear();
                        app.lookup.none_of_these = None;
                        app.lookup_changed();
                        app.lookup.entries = None;
                        if !skip {
                            app.start_lookup(ctx);
                        }
                    },
                );
            }
        }
    }
    if running {
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

/// Along the top of the view: back, the queue's state, and what can be done with it.
/// The shelf buttons, and Statistics after them.
fn shelves(app: &mut App, ui: &mut egui::Ui, statuses: &[QueueStatus]) {
    ui.horizontal_wrapped(|ui| {
        for s in Shelf::ALL {
            let n: i64 = statuses.iter().map(|st| s.count(st)).sum();
            let on = !app.lookup.stats && !app.lookup.editions.open && app.lookup.shelf == s;
            if ui.add(egui::Button::selectable(on, format!("{} ({n})", s.label()))).clicked() && !on {
                app.lookup.stats = false;
                app.lookup.editions.open = false;
                app.lookup.shelf = s;
                app.lookup.selected = None;
                app.lookup.picked.clear();
                app.lookup.anchor = None;
                app.lookup.sort = None;
                app.lookup.entries = None;
            }
        }
        ui.separator();
        if ui
            .add(egui::Button::selectable(app.lookup.stats, "Statistics"))
            .on_hover_text("How often the matching gets it right, for improving it")
            .clicked()
        {
            app.lookup.stats = !app.lookup.stats;
            app.lookup.editions.open = false;
        }
        // Shown while there are any to check (or it's open).
        let n = app.other_editions_count();
        if (n > 0 || app.lookup.editions.open)
            && ui
                .add(egui::Button::selectable(app.lookup.editions.open, format!("Other edition ({n})")))
                .on_hover_text("Linked galleries whose folder name and link name different editions (decensored, uncensored, colorized): most likely linked to the wrong one")
                .clicked()
        {
            app.lookup.editions.open = !app.lookup.editions.open;
            app.lookup.stats = false;
        }
        crate::help::link(app, ui, "lookup-view");
    });
}

impl LookupUi {
    /// The run going on is one PandEH started by itself.
    pub fn by_itself(&self) -> bool {
        self.by_itself.load(Ordering::Relaxed)
    }
}

impl App {
    /// The score at which the lookup accepts a match without asking (E-Hentai's pace settings).
    pub(crate) fn lookup_threshold(&self) -> f64 {
        self.pace(pandeh_lookup::ehentai::SITE).accept_threshold
    }
}

fn toolbar(app: &mut App, ui: &mut egui::Ui, statuses: &[QueueStatus], running: bool) {
    let ctx = ui.ctx().clone();
    let waiting: i64 = statuses.iter().map(|s| s.pending + s.identified).sum();
    let runnable = app.runnable_sites();
    let any_halted = statuses.iter().any(|s| s.halted.is_some());
    let chain = app.search_chain();
    let targets = app.targets();
    let mut queue: Option<Vec<i64>> = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button("Back to library").clicked() {
            app.lookup.open = false;
        }
        if crate::library::settings_toggle(app, ui, SETTINGS, app.lookup.show_settings) {
            app.toggle_sidebar();
        }
        ui.separator();
        if running {
            if ui.button("Pause").clicked() {
                app.stop_lookup();
            }
        } else {
            start_button(app, ui, waiting, !runnable.is_empty() && !any_halted);
        }
        if ui
            .add_enabled(waiting > 0, egui::Button::new("Cancel waiting"))
            .on_hover_text("Stops the lookup and empties the queue. Results so far stay.")
            .clicked()
        {
            app.stop_lookup();
            let n = pandeh_lookup::cancel_waiting(&app.conn).unwrap_or(0);
            app.status = Some(format!("Took {n} waiting galleries off the queue."));
            pandeh_core::log::info("lookup", format!("Canceled {n} waiting galleries"));
            app.lookup_changed();
            app.lookup.entries = None;
        }
        ui.end_row();
        if ui.add_enabled(!chain.is_empty() && !targets.is_empty(), egui::Button::new(format!("Queue selection{}", count(targets.len())))).on_hover_text(SELECTION_TIP).clicked() {
            queue = Some(targets.clone());
        }
        if ui
            .add_enabled(!chain.is_empty(), egui::Button::new(format!("Queue the library list{}", count(app.ids.len()))))
            .on_hover_text(LIST_TIP)
            .clicked()
        {
            app.lookup.confirm_all = true;
        }
        ui.separator();
        if ui.button("Clear finished").on_hover_text(CLEAR_TIP).clicked() {
            let _ = pandeh_lookup::clear_finished(&app.conn);
            app.lookup_changed();
            app.lookup.entries = None;
        }
        if ui
            .add_enabled(!running && !any_halted, egui::Button::new("Refresh linked"))
            .on_hover_text("Reads every linked gallery's tags and details from its site again. One request per 25 galleries, no searches.")
            .clicked()
        {
            app.reread_linked(&ctx, None, false);
        }
        if ui.checkbox(&mut app.lookup.auto_covers, "Load covers").on_hover_text("Shows each candidate's cover beside yours (one image request each). Off: a button loads it.").changed() {
            app.save_setting("lookup_auto_covers", (app.lookup.auto_covers as u8).to_string());
        }
        follow_reader_setting(app, ui);
    });
    // Progress and the day's requests.
    ui.horizontal_wrapped(|ui| {
        if running {
            crate::widgets::spinner(ui);
            ui.strong(at_work(waiting));
        } else if waiting > 0 {
            ui.weak(format!("Paused · {waiting} waiting"));
        }
        if waiting > 0 {
            let total = QueueStatus {
                pending: statuses.iter().map(|s| s.pending).sum(),
                identified: statuses.iter().map(|s| s.identified).sum(),
                ..Default::default()
            };
            let pace = app.pace(
                runnable
                    .first()
                    .map_or(pandeh_lookup::ehentai::SITE, |p| p.pace_key()),
            );
            let batch = runnable.first().map_or(25, |p| p.batch_size());
            ui.weak(format!(
                "· about {} at this pace",
                duration(pandeh_lookup::eta_ms(&total, &pace, batch)).trim_start_matches("about ")
            ));
        }
        let used: Vec<String> = requests_today(app, statuses);
        ui.weak(format!("· {}", used.join(" · ")));
        if let Some(slow) = statuses
            .iter()
            .map(|s| s.slow_until)
            .max()
            .filter(|t| *t > pandeh_core::now_ms())
        {
            ui.weak(format!(
                "· half speed until {} (after a ban)",
                pandeh_core::log::stamp(slow)
            ));
        }
    });
    if chain.is_empty() {
        ui.colored_label(
            WARN,
            "No site is enabled, or none is signed in: see Lookup settings.",
        );
    }
    // Stops, once per pace group.
    let mut shown: Vec<&str> = Vec::new();
    for (i, e) in app.lookup.sites.clone().iter().enumerate() {
        let Some(msg) = statuses.get(i).and_then(|s| s.halted.clone()) else {
            continue;
        };
        if shown.contains(&e.provider.pace_key()) {
            continue;
        }
        shown.push(e.provider.pace_key());
        let sisters: Vec<&str> = app
            .lookup
            .sites
            .iter()
            .filter(|s| s.provider.pace_key() == e.provider.pace_key())
            .map(|s| s.provider.name())
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(WARN, format!("{}: {msg}", sisters.join(" and ")));
            let st = statuses.get(i).cloned().unwrap_or_default();
            resume_button(app, ui, e.provider, &st);
        });
    }
    // ExHentai standing in for E-Hentai: offer it what E-Hentai missed.
    for (covered, by) in app.stand_ins() {
        let missed = pandeh_lookup::not_found_elsewhere(&app.conn, covered, by.site())
            .map(|v| v.len())
            .unwrap_or(0);
        if missed > 0 {
            ui.horizontal(|ui| {
                ui.weak(format!("{} shows hidden galleries too.", by.name()));
                if ui
                    .button(format!(
                        "Search {} for the {missed} {} did not find",
                        by.name(),
                        site_name(covered)
                    ))
                    .on_hover_text(MISSED_TIP)
                    .clicked()
                {
                    app.search_missed(&ctx, covered, by, missed, false);
                }
            });
        }
    }
    queue = queue.or(confirm_queue_list(app, ui));
    if let Some(ids) = queue {
        app.queue_galleries(&ctx, ids, !any_halted, false);
    }
}

/// A gallery waiting for review: yours beside the candidate being looked at, every
/// candidate with what is known of it, and the decision.
fn review_details(
    app: &mut App,
    ui: &mut egui::Ui,
    r: &Review,
    at: usize,
    decision: &mut Option<(usize, Decision)>,
) {
    let pick = app
        .lookup
        .shown_candidate
        .get(&r.gallery_id)
        .copied()
        .unwrap_or(0)
        .min(r.candidates.len().saturating_sub(1));
    // Along the bottom (a window taller than wide): the title and covers beside the
    // candidates, as the library's details put the cover beside them.
    let r_ = ui.ctx().content_rect();
    if r_.height() > r_.width() {
        let head_w = (ui.available_width() * 0.42).clamp(260.0, 470.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(head_w);
                review_head(app, ui, r, pick);
            });
            ui.separator();
            ui.vertical(|ui| review_candidates(app, ui, r, at, decision, pick));
        });
    } else {
        review_head(app, ui, r, pick);
        review_candidates(app, ui, r, at, decision, pick);
    }
}

/// The gallery's titles, notes and the two covers.
fn review_head(app: &mut App, ui: &mut egui::Ui, r: &Review, pick: usize) {
    let ctx = ui.ctx().clone();
    ui.add(
        egui::Label::new(egui::RichText::new(&r.display_title).strong().size(14.5))
            .wrap()
            .selectable(true),
    );
    if r.display_title != r.local_title {
        // The folder name is what was searched for.
        ui.add(
            egui::Label::new(egui::RichText::new(&r.local_title).weak().small())
                .wrap()
                .selectable(true),
        );
    }
    dupe_note(app, ui, r.gallery_id);
    copy_names(app, ui, r.gallery_id);
    let size = app.card(r.gallery_id).map_or(String::new(), |c| {
        format!(" · {:.1} MB", mb(c.g.size_bytes))
    });
    ui.weak(format!(
        "Yours: {} pages{size} · searched on {} · confidence {:.0}%",
        r.local_pages,
        site_name(&r.site),
        r.confidence * 100.0
    ));
    if r.by_maker {
        ui.colored_label(egui::Color32::from_rgb(140, 180, 235), "Found by the artist or circle search (Experimental)")
            .on_hover_text("Nothing was found by the title, so the maker's name was searched alone and their galleries compared with yours. The title may differ more than usual: check the cover or the pages.");
    }
    if !r.missing.is_empty() {
        let list: Vec<String> = r.missing.iter().take(12).map(|p| p.to_string()).collect();
        let more = if r.missing.len() > 12 {
            format!(" and {} more", r.missing.len() - 12)
        } else {
            String::new()
        };
        ui.colored_label(WARN, format!("Missing here: page {}{more}, by the gaps in its file numbering (lost or deleted since it was downloaded).", list.join(", ")))
            .on_hover_text("Counted in when comparing page counts: a site gallery with these pages too is this copy, not a newer version. Download it again to have them.");
    }
    if !r.versions.is_empty() {
        let list: Vec<String> = r.versions.iter().map(|p| p.to_string()).collect();
        ui.colored_label(WARN, format!("The site's versions have {} pages; none has your {}: an incomplete download, or another gallery.", list.join(", "), r.local_pages + r.missing.len() as i64));
    }
    ui.add_space(4.0);

    // The two covers side by side.
    let w = ((ui.available_width() - 12.0) / 2.0).clamp(80.0, 220.0);
    let h = w * 1.42;
    let thumb = candidate_thumb(r, pick);
    // One asked for before comes back by itself when its picture was let go meanwhile.
    if app.lookup.auto_covers || app.lookup.covers.get(&thumb).is_some() {
        app.fetch_lookup_cover(&ctx, thumb.clone());
    }
    let mut fetch = false;
    let mut read = false;
    let mut grid = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            // Under the cover, not past it.
            ui.set_max_width(w);
            crate::tools::cover(app, ui, r.gallery_id, egui::vec2(w, h));
            ui.horizontal_wrapped(|ui| {
                ui.weak("Yours");
                if ui.small_button("Pages").on_hover_text("Every page of your copy as thumbnails, with file names, to compare with the site's (A in the reader). Closing the reader comes back here").clicked() {
                    read = true;
                    grid = true;
                }
                read |= ui.small_button("Read").on_hover_text("Page through your copy; closing the reader comes back here").clicked();
            });
        });
        ui.vertical(|ui| {
            match app.lookup.covers.get(&thumb) {
                Some(Some(tex)) => {
                    let size = tex.size_vec2();
                    let scale = (w / size.x).min(h / size.y);
                    ui.image((tex.id(), size * scale));
                }
                Some(None) => {
                    ui.add_sized([w, h], crate::widgets::Spinner::new());
                }
                None if thumb.is_empty() => {
                    ui.add_sized([w, h], egui::Label::new("No cover known"));
                }
                None => {
                    fetch = ui.add_sized([w, h], egui::Button::new("Show their cover")).on_hover_text("Downloads this one cover image from the site").clicked();
                }
            }
            ui.weak(format!("Candidate {}", pick + 1));
        });
    });
    if fetch {
        app.fetch_lookup_cover(&ctx, thumb);
    }
    if read {
        if app.read_gallery(r.gallery_id) {
            if let Some(reader) = app.reader.as_mut() {
                reader.grid = grid;
            }
        } else {
            app.status = Some("That gallery's pages cannot be read right now (its folder is offline, or it has none).".into());
        }
    }
    ui.add_space(6.0);
}

/// The candidates, and what to decide.
fn review_candidates(
    app: &mut App,
    ui: &mut egui::Ui,
    r: &Review,
    at: usize,
    decision: &mut Option<(usize, Decision)>,
    pick: usize,
) {
    // The candidates.
    for (i, c) in r.candidates.iter().enumerate() {
        let meta = candidate_meta(r, i);
        let shown = i == pick;
        let frame = egui::Frame::group(ui.style()).fill(if shown {
            crate::widgets::picked_fill(ui.visuals())
        } else {
            Color32::TRANSPARENT
        });
        let resp = frame
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.strong(format!("{}.", i + 1));
                    ui.add(egui::Label::new(egui::RichText::new(&c.title).strong()).wrap());
                });
                let mut facts: Vec<String> = Vec::new();
                if let Some(m) = meta {
                    facts.push(match m.pages - r.local_pages {
                        0 => format!("{} pages ✔", m.pages),
                        more if more > 0 => format!(
                            "{} pages: {more} more than yours, likely a newer version",
                            m.pages
                        ),
                        _ => format!("{} pages ≠ (fewer than yours)", m.pages),
                    });
                    // The site's size (its original files), when it gave one: within half a
                    // percent of yours is the same files, as near as sizes can tell.
                    if let Some(site) = m.size.filter(|b| *b > 0) {
                        let mine = app.card(r.gallery_id).map_or(0, |c| c.g.size_bytes);
                        let same = mine > 0 && (mine - site).abs() as f64 <= site as f64 * 0.005;
                        facts.push(format!(
                            "{:.1} MB{}",
                            mb(site),
                            if same { " ✔" } else { "" }
                        ));
                    }
                    if !m.category.is_empty() {
                        facts.push(m.category.clone());
                    }
                    if pandeh_lookup::is_repost(m) {
                        facts.push("already uploaded (counts for less)".into());
                    }
                }
                facts.push(format!("title {:.0}% alike", c.score * 100.0));
                if c.favorite {
                    facts.push("in your favorites".into());
                }
                if c.cover_match {
                    facts.push("found by your cover image".into());
                }
                ui.horizontal_wrapped(|ui| {
                    ui.weak(facts.join(" · "));
                    ui.hyperlink_to(egui::RichText::new("open").small(), &c.url)
                        .on_hover_text(&c.url);
                });
                if shown {
                    if let Some(m) = meta.filter(|m| !m.title_jpn.is_empty()) {
                        ui.weak(&m.title_jpn);
                    }
                    match meta {
                        Some(m) if !m.tags.is_empty() => {
                            let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
                            for (ns, name) in &m.tags {
                                match groups.iter_mut().find(|g| g.0 == ns) {
                                    Some(g) => g.1.push(name),
                                    None => groups.push((ns, vec![name])),
                                }
                            }
                            for (ns, names) in groups {
                                ui.horizontal_wrapped(|ui| {
                                    ui.weak(if ns.is_empty() { "tags" } else { ns });
                                    for n in names {
                                        ui.label(egui::RichText::new(n).size(12.5));
                                    }
                                });
                            }
                        }
                        _ => {
                            ui.weak("Tags are read when it is accepted.");
                        }
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .button(egui::RichText::new("Accept this one").strong())
                            .on_hover_text(format!("Enter, or {}", i + 1))
                            .clicked()
                        {
                            *decision = Some((at, Decision::Accept(i)));
                        }
                    });
                    compare_box(app, ui, r.gallery_id, &c.url);
                }
            })
            .response;
        if !shown
            && resp
                .interact(egui::Sense::click())
                .on_hover_text(format!("Look at this one (← →). {} accepts it", i + 1))
                .clicked()
        {
            app.lookup.shown_candidate.insert(r.gallery_id, i);
        }
    }

    // None of these.
    ui.add_space(6.0);
    let open = app.lookup.none_of_these == Some(r.gallery_id);
    ui.horizontal_wrapped(|ui| {
        if ui.add(egui::Button::selectable(open, "None of these")).on_hover_text("N: enter the right link. Q: skip it, as Skip does").clicked() {
            app.lookup.none_of_these = if open { None } else { Some(r.gallery_id) };
            app.lookup.none_link.clear();
        }
        if ui.button("Skip").on_hover_text("Q: none of these. Marked internal:skipped to come back to (search internal:skipped); the next site in the list, if any, gets a try").clicked() {
            *decision = Some((at, Decision::Skip));
        }
        if ui.button("Search again").on_hover_text("Asks the site again with the current matching (Re-check only weighs what was found before)").clicked() {
            let summary = format!("Searched again: {}", pandeh_core::history::what(&app.conn, &[r.gallery_id]));
            let _ = pandeh_core::history::change(&app.conn, "lookup", &summary, &[r.gallery_id], |c| pandeh_lookup::search_again(c, r.gallery_id, &r.site, pandeh_core::now_ms()));
            app.lookup_changed();
            app.start_lookup(&ui.ctx().clone());
        }
    });
    if open {
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut app.lookup.none_link)
                    .hint_text("The right gallery's link")
                    .desired_width(ui.available_width() - 90.0),
            );
            if !field.has_focus() && app.lookup.none_link.is_empty() {
                field.request_focus();
            }
            let typed = app.lookup.none_link.trim().to_string();
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui
                .add_enabled(!typed.is_empty(), egui::Button::new("Save link"))
                .clicked()
                || enter)
                && !typed.is_empty()
            {
                *decision = Some((at, Decision::Link(typed)));
            }
        });
    }
}

/// Page by page: your copy against the candidate, by file fingerprint and name.
fn compare_box(app: &mut App, ui: &mut egui::Ui, gallery_id: i64, url: &str) {
    use pandeh_lookup::compare::Status;
    let ctx = ui.ctx().clone();
    // An E-Hentai link while ExHentai stands in for it: ExHentai shows the same gallery
    // under the same number, and is the site the lookup runs on.
    let stand_in = app.stand_ins().iter().any(|(covered, by)| {
        *covered == pandeh_lookup::ehentai::SITE && by.site() == pandeh_lookup::ehentai::EX_SITE
    });
    let url = if stand_in {
        url.replacen("://e-hentai.org/", "://exhentai.org/", 1)
    } else {
        url.to_string()
    };
    let url = url.as_str();
    let status = pandeh_lookup::compare::status(&app.conn, gallery_id, url)
        .ok()
        .flatten();
    let mut start = false;
    let list = |ui: &mut egui::Ui, label: &str, pages: &[(i64, String)]| {
        if pages.is_empty() {
            return;
        }
        let shown: Vec<String> = pages
            .iter()
            .take(12)
            .map(|(n, name)| format!("{n}: {name}"))
            .collect();
        let more = if pages.len() > 12 {
            format!(" … and {} more", pages.len() - 12)
        } else {
            String::new()
        };
        ui.label(format!("{label} {}{more}", shown.join(" · ")));
    };
    match &status {
        None => {
            start = ui
                .button("Compare pages")
                .on_hover_text(
                    "Reads this gallery's page list on the site (one request per page of the list, at the lookup's pace) and fingerprints \
                     your files: shows how many pages are the very same files, and which pages differ.",
                )
                .clicked();
        }
        Some(Status::Reading { read, total }) => {
            ui.horizontal_wrapped(|ui| {
                crate::widgets::spinner(ui);
                ui.weak(if *total > 0 {
                    format!("Comparing pages: {read} of {total} listed so far…")
                } else {
                    "Comparing pages: waiting for the lookup…".to_string()
                });
            });
            if !app.lookup.running.load(Ordering::Relaxed) {
                start = ui.small_button("Start the lookup to read it").clicked();
            }
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        Some(Status::Done(o)) => {
            let ok = Color32::from_rgb(110, 190, 120);
            let all = o.identical == o.local_total && o.identical == o.site_total;
            ui.colored_label(
                if all { ok } else { ui.visuals().text_color() },
                format!(
                    "{} of your {} pages are the very same files as the site's ({} pages).",
                    o.identical, o.local_total, o.site_total
                ),
            );
            if o.same_name > 0 {
                ui.weak(format!(
                    "{} more {} the same file name but a different file (re-saved or resampled).",
                    o.same_name,
                    if o.same_name == 1 { "has" } else { "have" }
                ));
            }
            list(ui, "Only in yours:", &o.only_here);
            list(ui, "Only on the site:", &o.only_there);
            if o.partial {
                ui.weak("The site's list is long: only its first pages were read.");
            }
            start = ui.small_button("Compare again").clicked();
        }
        Some(Status::Failed(why)) => {
            ui.colored_label(WARN, format!("Could not compare: {why}"));
            start = ui.small_button("Try again").clicked();
        }
    }
    if start
        && pandeh_lookup::compare::queue(&app.conn, gallery_id, url, pandeh_core::now_ms())
            .unwrap_or(false)
    {
        app.start_lookup(&ctx);
    }
}

/// A gallery on any other shelf: what happened, and what can be done about it.
fn entry_details(app: &mut App, ui: &mut egui::Ui, e: &pandeh_lookup::Entry) {
    let w = (ui.available_width() - 8.0).clamp(80.0, 220.0);
    crate::tools::cover(app, ui, e.gallery_id, egui::vec2(w, w * 1.42));
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(egui::RichText::new(&e.display_title).strong().size(14.5))
            .wrap()
            .selectable(true),
    );
    if e.display_title != e.title {
        ui.add(
            egui::Label::new(egui::RichText::new(&e.title).weak().small())
                .wrap()
                .selectable(true),
        );
    }
    dupe_note(app, ui, e.gallery_id);
    copy_names(app, ui, e.gallery_id);
    let what = match (e.state.as_str(), e.detail.as_str()) {
        ("pending", _) => "Waiting to be searched".to_string(),
        ("identified", "chosen") => "Waiting: the match you chose is read next".to_string(),
        ("identified", "refresh" | "relinked") => "Waiting to be read again".to_string(),
        ("identified", _) => "Found; its tags are read next".to_string(),
        ("done", "linked by hand") => "Matched: linked by hand".to_string(),
        ("done", _) => "Matched".to_string(),
        ("none", _) => "Not found".to_string(),
        (_, d) => format!("Failed: {d}"),
    };
    egui::Grid::new("lookup_entry")
        .num_columns(2)
        .spacing([8.0, 3.0])
        .show(ui, |ui| {
            ui.weak("State");
            let mut what = egui::RichText::new(what);
            if e.state == "failed" {
                what = what.color(WARN);
            }
            crate::widgets::fact(ui, what);
            ui.end_row();
            ui.weak("Site");
            ui.label(site_name(&e.site));
            ui.end_row();
            ui.weak("Pages");
            ui.label(e.pages.to_string());
            ui.end_row();
            if e.confidence > 0.0 {
                ui.weak("Confidence");
                ui.label(format!("{:.0}%", e.confidence * 100.0));
                ui.end_row();
            }
            ui.weak("Changed");
            ui.label(pandeh_core::log::stamp(e.updated_at));
            ui.end_row();
            if let Some(url) = &e.source_url {
                ui.weak("Linked to");
                crate::widgets::fact_link(ui, url);
                ui.end_row();
            }
        });
    ui.add_space(6.0);
    let ctx = ui.ctx().clone();
    ui.horizontal_wrapped(|ui| {
        if matches!(e.state.as_str(), "none" | "failed") && ui.button("Search again").clicked() {
            let summary = format!(
                "Searched again: {}",
                pandeh_core::history::what(&app.conn, &[e.gallery_id])
            );
            let _ =
                pandeh_core::history::change(&app.conn, "lookup", &summary, &[e.gallery_id], |c| {
                    pandeh_lookup::search_again(c, e.gallery_id, &e.site, pandeh_core::now_ms())
                });
            app.lookup_changed();
            app.lookup.entries = None;
            app.start_lookup(&ctx);
        }
        if e.state != "done" {
            let label = if matches!(e.state.as_str(), "pending" | "identified") {
                "Take off the lookup queue"
            } else {
                "Remove from Lookup"
            };
            if ui
                .button(label)
                .on_hover_text("Off the Lookup view's lists; the gallery, its links and tags stay")
                .clicked()
            {
                let summary = format!(
                    "Taken off the lookup: {}",
                    pandeh_core::history::what(&app.conn, &[e.gallery_id])
                );
                let _ = pandeh_core::history::change(
                    &app.conn,
                    "lookup",
                    &summary,
                    &[e.gallery_id],
                    |c| pandeh_lookup::remove_entry(c, e.gallery_id, &e.site),
                );
                app.lookup_changed();
                app.lookup.entries = None;
            }
        }
    });
    // Not found, failed or still waiting: link it by hand, here.
    if matches!(e.state.as_str(), "none" | "failed" | "pending") {
        ui.add_space(8.0);
        ui.label("Know where it is? Paste its gallery link:");
        if app.lookup.entry_link.0 != e.gallery_id {
            app.lookup.entry_link = (e.gallery_id, String::new());
        }
        let mut add: Option<String> = None;
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut app.lookup.entry_link.1)
                    .hint_text("https://e-hentai.org/g/…")
                    .desired_width((ui.available_width() - 56.0).max(120.0)),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let url = app.lookup.entry_link.1.trim().to_string();
            if (ui
                .add_enabled(!url.is_empty(), egui::Button::new("Link"))
                .clicked()
                || enter)
                && !url.is_empty()
            {
                add = Some(url);
            }
        });
        let typed = app.lookup.entry_link.1.trim();
        if !typed.is_empty() {
            match pandeh_lookup::recognize(typed) {
                Some((p, _)) => ui.weak(format!(
                    "A {} gallery: its tags are read from there.",
                    p.name()
                )),
                None => ui.weak(
                    "No site PandEH reads knows this link; it is kept as a source link only.",
                ),
            };
        }
        if let Some(url) = add {
            let fetch = app.lookup.enabled;
            let summary = format!(
                "Linked {url}: {}",
                pandeh_core::history::what(&app.conn, &[e.gallery_id])
            );
            app.status = Some(
                match pandeh_core::history::change(
                    &app.conn,
                    "lookup",
                    &summary,
                    &[e.gallery_id],
                    |c| {
                        pandeh_lookup::link_by_hand(
                            c,
                            e.gallery_id,
                            &url,
                            fetch,
                            pandeh_core::now_ms(),
                        )
                    },
                ) {
                    Ok(Some(site)) if fetch => {
                        app.start_lookup(&ctx);
                        format!("Linked to {}; fetching its tags.", site.name())
                    }
                    Ok(Some(site)) => format!(
                        "Linked to {}. Turn on the online lookup to fetch its tags.",
                        site.name()
                    ),
                    Ok(None) => {
                        "Link saved. PandEH cannot read tags from that site yet.".to_string()
                    }
                    Err(e) => format!("Could not save the link: {e:#}"),
                },
            );
            app.lookup.entry_link.1.clear();
            app.tags_changed(e.gallery_id);
            app.cards.remove(&e.gallery_id);
            app.lookup_changed();
            app.lookup.entries = None;
        }
    }
    // A matched gallery against the one it is linked to, page by page.
    if let Some(url) = e
        .source_url
        .as_deref()
        .filter(|u| e.state == "done" && pandeh_lookup::recognize(u).is_some())
    {
        ui.add_space(6.0);
        compare_box(app, ui, e.gallery_id, url);
    }
}

/// Copy the gallery's title or folder name, for pasting into a site's search.
fn copy_names(app: &mut App, ui: &mut egui::Ui, gallery_id: i64) {
    ui.horizontal_wrapped(|ui| {
        let title = app
            .card(gallery_id)
            .map(|c| c.g.title.clone())
            .unwrap_or_default();
        if ui
            .add_enabled(!title.is_empty(), egui::Button::new("Copy title").small())
            .on_hover_text(&title)
            .clicked()
        {
            ui.ctx().copy_text(title.clone());
            app.status = Some(format!("Copied: {title}"));
        }
        // Without .zip or .cbz: the name as a site would title it.
        let name = pandeh_core::rename::current_stem(&app.conn, gallery_id).unwrap_or_default();
        if ui
            .add_enabled(
                !name.is_empty(),
                egui::Button::new("Copy folder name").small(),
            )
            .on_hover_text(&name)
            .clicked()
        {
            ui.ctx().copy_text(name.clone());
            app.status = Some(format!("Copied: {name}"));
        }
    });
}

/// The details panel when several galleries are picked: what can be done to all of them.
fn picked_details(app: &mut App, ui: &mut egui::Ui, picked: &[pandeh_lookup::Entry]) {
    let ctx = ui.ctx().clone();
    ui.strong(format!("{} galleries picked", picked.len()));
    ui.add_space(6.0);
    let retry: Vec<&pandeh_lookup::Entry> = picked
        .iter()
        .filter(|e| matches!(e.state.as_str(), "none" | "failed" | "review"))
        .collect();
    let removable: Vec<&pandeh_lookup::Entry> =
        picked.iter().filter(|e| e.state != "done").collect();
    let waiting = removable
        .iter()
        .all(|e| matches!(e.state.as_str(), "pending" | "identified"));
    // Search them again, or take them off the lists.
    let mut change: Option<(bool, Vec<(i64, String)>)> = None;
    let sites = |list: &[&pandeh_lookup::Entry]| -> Vec<(i64, String)> {
        list.iter()
            .map(|e| (e.gallery_id, e.site.clone()))
            .collect()
    };
    ui.horizontal_wrapped(|ui| {
        if !retry.is_empty() && ui.button(format!("Search again{}", count(retry.len()))).on_hover_text("Each goes back to Waiting, to be searched again with the current matching on its site").clicked() {
            change = Some((true, sites(&retry)));
        }
        if !removable.is_empty() {
            let label = if waiting { "Take off the lookup queue" } else { "Remove from Lookup" };
            if ui.button(format!("{label} ({})", removable.len())).on_hover_text("Off the Lookup view's lists; the galleries, their links and tags stay").clicked() {
                change = Some((false, sites(&removable)));
            }
        }
        if ui.button("Select in the library").on_hover_text("Back to the library with these galleries selected, for tagging, renaming and the like").clicked() {
            let ids: std::collections::BTreeSet<i64> = picked.iter().map(|e| e.gallery_id).filter(|g| app.ids.contains(g)).collect();
            if ids.len() < picked.len() {
                app.status = Some(format!("{} of them are hidden by the library's current search or filter.", picked.len() - ids.len()));
            }
            if let Some(first) = ids.iter().next().and_then(|g| app.ids.iter().position(|x| x == g)) {
                app.selected = Some(first);
                app.reveal = Some(first);
                app.anchor = Some(first);
            }
            app.multi = ids;
            app.lookup.open = false;
        }
    });
    if let Some((again, sites)) = change {
        let ids: Vec<i64> = sites.iter().map(|s| s.0).collect();
        let what = pandeh_core::history::what(&app.conn, &ids);
        let now = pandeh_core::now_ms();
        app.job(
            &ctx,
            if again {
                format!("Queueing {what} to be searched again")
            } else {
                format!("Taking {what} off the lookup's lists")
            },
            ids.len(),
            move |conn| {
                let summary = if again {
                    format!("Searched again: {what}")
                } else {
                    format!("Taken off the lookup: {what}")
                };
                pandeh_core::history::change_steps(
                    conn,
                    "lookup",
                    &summary,
                    &ids,
                    &sites,
                    |c, (g, site)| {
                        if again {
                            pandeh_lookup::search_again(c, *g, site, now)
                        } else {
                            pandeh_lookup::remove_entry(c, *g, site)
                        }
                    },
                )
                .map(|s| s.done)
                .map_err(|e| format!("Could not do that: {e:#}"))
            },
            move |app, ctx, done| {
                app.status = Some(match done {
                    Ok(n) if again => format!("Searching {} again.", crate::widgets::galleries(n)),
                    Ok(n) => format!(
                        "Took {} off the lookup's lists.",
                        crate::widgets::galleries(n)
                    ),
                    Err(e) => e,
                });
                app.lookup.picked.clear();
                app.lookup_changed();
                app.lookup.entries = None;
                if again {
                    app.start_lookup(ctx);
                }
            },
        );
    }
    ui.add_space(8.0);
    for e in picked.iter().take(200) {
        ui.label(egui::RichText::new(&e.display_title).small());
    }
    if picked.len() > 200 {
        ui.weak(format!("… and {} more", picked.len() - 200));
    }
}

/// Which languages results are accepted in, for galleries whose name gives none.
fn languages(app: &mut App, ui: &mut egui::Ui) {
    let mut accepted = pandeh_lookup::accepted_languages(&app.conn);
    let mut changed = false;
    egui::CollapsingHeader::new(if accepted.is_empty() { "Languages: any".to_string() } else { format!("Languages: {}", accepted.join(", ")) })
        .id_salt("lookup_languages")
        .show(ui, |ui| {
            ui.weak(
                "For galleries whose name gives no language. A name with [English], [Eng], [CN] and the like only ever matches that language. \
                 A result with no language tag counts as Japanese. With none ticked, any language is accepted.",
            );
            ui.horizontal_wrapped(|ui| {
                for lang in pandeh_lookup::LANGUAGES {
                    let mut on = accepted.iter().any(|a| a == lang);
                    if ui.checkbox(&mut on, *lang).changed() {
                        if on {
                            accepted.push(lang.to_string());
                        } else {
                            accepted.retain(|a| a != lang);
                        }
                        changed = true;
                    }
                }
            });
        });
    if changed {
        let _ = pandeh_lookup::set_accepted_languages(&app.conn, &accepted);
        // Reviews already waiting are filtered again.
        app.lookup_changed();
    }
}

/// Where searches look: the whole site, or the signed-in user's favorites first.
fn search_scope(app: &mut App, ui: &mut egui::Ui) {
    use pandeh_lookup::SearchIn;
    let now = pandeh_lookup::search_in(&app.conn);
    let mut pick = now;
    ui.horizontal_wrapped(|ui| {
        ui.label("Search in:");
        ui.radio_value(&mut pick, SearchIn::Site, "the whole site");
        ui.radio_value(&mut pick, SearchIn::FavoritesFirst, "my favorites first")
            .on_hover_text(
                "Your favorites are searched first; the whole site only if nothing fits.",
            );
        ui.radio_value(&mut pick, SearchIn::FavoritesOnly, "my favorites only")
            .on_hover_text("Nothing in your favorites counts as not found.");
    });
    if pick != SearchIn::Site
        && !app
            .lookup
            .sites
            .clone()
            .iter()
            .any(|e| e.enabled && app.signed_in(e.provider.site()))
    {
        ui.colored_label(
            WARN,
            "Favorites need a sign-in (below); until then the whole site is searched.",
        );
    }
    if pick != now {
        let _ = pandeh_lookup::set_search_in(&app.conn, pick);
    }
    let mut covers = pandeh_lookup::cover_search(&app.conn);
    if ui
        .checkbox(&mut covers, "Check the cover image when the title is not enough")
        .on_hover_text(
            "When the title alone isn't enough, your first page is searched too (one more request). A matching cover adds confidence; it doesn't decide alone.",
        )
        .changed()
    {
        let _ = pandeh_lookup::set_cover_search(&app.conn, covers);
    }
    let mut maker = pandeh_lookup::maker_search(&app.conn);
    if ui
        .checkbox(&mut maker, "Search by artist or circle when nothing else is found (Experimental)")
        .on_hover_text(
            "Before giving up, searches the artist (or circle) alone and sends a close match to review. One more request each.",
        )
        .changed()
    {
        let _ = pandeh_lookup::set_maker_search(&app.conn, maker);
    }
}

/// Between background update checks: one metadata request (25 galleries) each time.
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(30 * 60);

/// What Koakuma last said of its API key: "<expires, ms; 0 never> <1 with the Read scope> <asked, ms>".
const KOAKUMA_KEY: &str = "koakuma_key_info";
/// The day the user was last told it is about to expire.
const KOAKUMA_KEY_TOLD: &str = "koakuma_key_told";
const DAY_MS: i64 = 86_400_000;
/// Told of from this long before.
const KEY_WARN_MS: i64 = 7 * DAY_MS;

/// (expires, reads, asked) of `KOAKUMA_KEY`.
fn koakuma_key(conn: &pandeh_core::rusqlite::Connection) -> Option<(i64, bool, i64)> {
    let kept = pandeh_core::db::get_setting(conn, KOAKUMA_KEY)?;
    let mut parts = kept.split(' ');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()? == "1",
        parts.next()?.parse().ok()?,
    ))
}

/// What is wrong, or soon will be, with a key: None when all is well.
fn key_problem(expires: i64, reads: bool, now: i64) -> Option<String> {
    let day = |ms: i64| {
        pandeh_core::log::stamp(ms)
            .chars()
            .take(10)
            .collect::<String>()
    };
    if !reads {
        Some("Koakuma's API key lacks the Read scope, so it shows no galleries: make a new one with Read ticked".into())
    } else if expires > 0 && expires <= now {
        Some(format!("Koakuma's API key expired on {}: make a new one in its Settings › API keys and paste it under Settings → Lookup → Sign-in", day(expires)))
    } else if expires > 0 && expires - now < KEY_WARN_MS {
        Some(format!("Koakuma's API key expires on {}: make a new one in its Settings › API keys and paste it under Settings → Lookup → Sign-in", day(expires)))
    } else {
        None
    }
}

impl App {
    /// Koakuma's API key: asked about once a day (one request), and the user told, once a
    /// day, from a week before it expires.
    fn watch_koakuma_key(&mut self, ctx: &egui::Context) {
        let site = pandeh_lookup::schale::SITE;
        if !self
            .lookup
            .sites
            .iter()
            .any(|e| e.enabled && e.provider.site() == site)
            || !self.signed_in(site)
        {
            return;
        }
        let now = pandeh_core::now_ms();
        let known = koakuma_key(&self.conn);
        if known.is_none_or(|k| now - k.2 > DAY_MS) {
            self.ask_koakuma_key();
        }
        let Some(problem) = known.and_then(|(expires, reads, _)| key_problem(expires, reads, now))
        else {
            return;
        };
        let today = (now / DAY_MS).to_string();
        if pandeh_core::db::get_setting(&self.conn, KOAKUMA_KEY_TOLD).as_deref()
            != Some(today.as_str())
        {
            self.save_setting(KOAKUMA_KEY_TOLD, today);
            self.ping(
                ctx,
                crate::notify::Ping {
                    about: crate::notify::About::NeedsYou,
                    text: problem.clone(),
                    title: "Koakuma's API key",
                    body: problem,
                    critical: false,
                },
            );
        }
    }

    /// Asks Koakuma when its key expires and what it may do, and keeps the answer.
    fn ask_koakuma_key(&self) {
        let started = crate::store::own_thread(&self.db_path, "koakuma key", |conn| {
            let Some(cookie) = pandeh_lookup::net::session(pandeh_lookup::schale::SITE) else {
                return;
            };
            match pandeh_lookup::schale::key_info(&pandeh_lookup::net::Http::default(), &cookie) {
                Ok(k) => {
                    let _ = pandeh_core::db::set_setting(
                        conn,
                        KOAKUMA_KEY,
                        &format!(
                            "{} {} {}",
                            k.expires_ms.unwrap_or(0),
                            k.reads as u8,
                            pandeh_core::now_ms()
                        ),
                    );
                }
                Err(e) => pandeh_core::log::warn(
                    "lookup",
                    format!("Koakuma: could not ask when the API key expires: {e:?}"),
                ),
            }
        });
        if let Err(e) = started {
            pandeh_core::log::warn(
                "lookup",
                format!("Koakuma: could not ask when the API key expires: {e:#}"),
            );
        }
    }

    /// The background update check, when it is on: every half hour, if the lookup
    /// is idle and nothing is waiting, up to 25 linked galleries unchecked for a
    /// week have their metadata read again (versions, new tags).
    pub fn maybe_check_updates(&mut self, ctx: &egui::Context) {
        if !self.lookup.enabled || !self.lookup.update_check {
            self.lookup.next_check = None;
            return;
        }
        // The first one a couple of minutes after starting, not during the startup scan.
        let next = *self
            .lookup
            .next_check
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(120));
        let now = Instant::now();
        if now < next {
            ctx.request_repaint_after(next - now);
            return;
        }
        self.lookup.next_check = Some(now + UPDATE_CHECK_EVERY);
        self.watch_koakuma_key(ctx);
        if self.lookup.running.load(Ordering::Relaxed) || self.runnable_sites().is_empty() {
            return;
        }
        match pandeh_lookup::queue_update_checks(&self.conn, pandeh_core::now_ms(), 25) {
            Ok(n) if n > 0 => {
                self.lookup_changed();
                self.start_lookup_by_itself(ctx);
            }
            Ok(_) => {}
            Err(e) => {
                pandeh_core::log::warn("lookup", format!("The update check could not start: {e:#}"))
            }
        }
    }
}

/// Between looks at whether the comment pass should start.
const COMMENTS_EVERY: Duration = Duration::from_secs(120);

impl App {
    /// The background comment pass, when it is on: with the lookup on, its queue empty,
    /// no downloads running and the lookup not paused by hand, it starts the lookup, which
    /// then reads uploader comments one gallery page at a time at its search pace, last
    /// of all (see pandeh_lookup::next_comment). Anything queued meanwhile goes first.
    pub fn maybe_read_comments(&mut self, ctx: &egui::Context) {
        if !self.lookup.enabled
            || !(self.lookup.comments || self.lookup.notes || self.lookup.chapters)
            || self.lookup.paused_by_hand
            || self.scan.is_some()
        {
            return;
        }
        let next = *self
            .lookup
            .next_comments
            .get_or_insert_with(|| Instant::now() + COMMENTS_EVERY);
        let now = Instant::now();
        if now < next {
            ctx.request_repaint_after(next - now);
            return;
        }
        self.lookup.next_comments = Some(now + COMMENTS_EVERY);
        if self.lookup.running.load(Ordering::Relaxed) || self.downloads_busy() > 0 {
            return;
        }
        if let Some((what, Held::Turn)) = self.look_for_background() {
            pandeh_core::log::info("lookup", format!("Reading {what} in the background"));
            self.start_lookup_by_itself(ctx);
        }
    }

    /// What there is to read in the background, and what keeps it (`Held::Turn`: nothing).
    fn look_for_background(&mut self) -> Option<(&'static str, Held)> {
        if !self.lookup.enabled
            || !(self.lookup.comments || self.lookup.notes || self.lookup.chapters)
        {
            return None;
        }
        let now = pandeh_core::now_ms();
        let sites = self.runnable_sites();
        let mut found: Option<(&'static str, Held)> = None;
        let mut stopped = false;
        for p in sites {
            // Notes need a sign-in (the popup is the account's).
            let signed_in = self.signed_in(p.site());
            let next = |cap| pandeh_lookup::background_next(&self.conn, p, cap, signed_in, now);
            let status = pandeh_lookup::status(&self.conn, p).unwrap_or_default();
            // With something in the queue it is the queue's turn, which Start or a resumed
            // site sets going.
            if status.pending + status.identified > 0 {
                return None;
            }
            stopped |= status.halted.is_some();
            let cap = self.pace(p.pace_key()).cap();
            if let Some(b) = next(cap) {
                found = found
                    .filter(|f| f.1 == Held::Turn)
                    .or(Some((b.label(), Held::Turn)));
            } else if let Some(b) = next(i64::MAX) {
                found = found.or(Some((b.label(), Held::Limit)));
            }
        }
        found.map(|(what, why)| (what, if stopped { Held::Stopped } else { why }))
    }

    /// What there is to read in the background that no run is reading now, and why not.
    pub fn background_held(&mut self) -> Option<(&'static str, Held)> {
        if self.lookup.running.load(Ordering::Relaxed) {
            self.lookup.held = None;
            return None;
        }
        if self
            .lookup
            .held
            .as_ref()
            .is_none_or(|h| h.0.elapsed() > Duration::from_secs(30))
        {
            self.lookup.held = Some((Instant::now(), self.look_for_background()));
        }
        let (what, why) = self.lookup.held.as_ref()?.1?;
        let why = match why {
            Held::Turn if self.lookup.paused_by_hand => Held::ByHand,
            Held::Turn if self.downloads_busy() > 0 => Held::Downloads,
            why => why,
        };
        Some((what, why))
    }
}

/// Why something to be read in the background isn't being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The user paused the lookup.
    ByHand,
    /// A site stopped it.
    Stopped,
    /// Its share of today's requests is used up.
    Limit,
    Downloads,
    /// Nothing: it starts at the next look.
    Turn,
}

/// What a running lookup is at: its queue, or what it reads without one.
fn at_work(waiting: i64) -> String {
    if waiting > 0 {
        format!("Working · {waiting} waiting")
    } else {
        "Nothing waiting · reading in the background".into()
    }
}

/// The Start button: works through the queue, or goes on with the background reading that
/// Pause stopped too.
fn start_button(app: &mut App, ui: &mut egui::Ui, waiting: i64, able: bool) {
    let paused = waiting == 0 && matches!(app.background_held(), Some((_, Held::ByHand)));
    let button = ui.add_enabled(able && (waiting > 0 || paused), egui::Button::new("Start"));
    let button = if paused {
        button.on_hover_text("Nothing is waiting; goes on with what is read in the background")
    } else {
        button
    };
    if button.clicked() {
        let ctx = ui.ctx().clone();
        if paused {
            app.start_lookup_by_itself(&ctx);
        } else {
            app.start_lookup(&ctx);
        }
    }
}

/// Open the chosen review in the reader's own window, for comparing with the site side by side.
pub(crate) fn follow_reader_setting(app: &mut App, ui: &mut egui::Ui) {
    let windowed = app.reader_window;
    let resp = ui.add_enabled(
        windowed,
        egui::Checkbox::new(
            &mut app.lookup.follow_reader,
            "Open the clicked gallery in the reader window",
        ),
    );
    let resp = if windowed {
        resp.on_hover_text(
            "The gallery picked in the Lookup view opens in the reader window, as page thumbnails.",
        )
    } else {
        resp.on_disabled_hover_text("Needs the reader in a window of its own: Settings → Reader → Read in a window of its own.")
    };
    if resp.changed() {
        app.save_setting(
            "lookup_follow_reader",
            (app.lookup.follow_reader as u8).to_string(),
        );
    }
}

impl App {
    /// A review was chosen: open it in the reader's own window when that is set up to follow.
    fn follow_review(&mut self, gid: Option<i64>) {
        let Some(gid) = gid.filter(|_| self.lookup.follow_reader && self.reader_window) else {
            return;
        };
        if self.reader.as_ref().is_some_and(|r| r.g.id == gid) {
            return;
        }
        if self.read_gallery(gid) {
            // Not brought to the front: the list keeps the keys, to go on to the next one.
            self.focus_reader = false;
            // On its page thumbnails, to compare with the site's at a glance (as Pages does).
            if let Some(reader) = self.reader.as_mut() {
                reader.grid = true;
            }
        } else {
            self.status = Some("That gallery's pages cannot be read right now (its folder is offline, or it has none).".into());
        }
    }
}

/// The comment pass's setting.
fn comments_setting(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.lookup.comments;
    if on
        && app
            .lookup
            .comments_left
            .is_none_or(|c| c.1.elapsed() > Duration::from_secs(5))
    {
        let n = app
            .lookup
            .sites
            .iter()
            .filter(|e| e.enabled)
            .map(|e| pandeh_lookup::comments_left(&app.conn, e.provider).unwrap_or(0))
            .max()
            .unwrap_or(0);
        app.lookup.comments_left = Some((n, Instant::now()));
    }
    let left = app.lookup.comments_left.map_or(0, |c| c.0);
    let label = if on && left > 0 {
        format!("Read uploader comments in the background ({left} galleries left)")
    } else {
        "Read uploader comments in the background".to_string()
    };
    if ui
        .checkbox(&mut on, label)
        .on_hover_text(
            "When idle, reads the uploader's comment from each linked gallery's page, once each. Uses at most half the daily request limit.",
        )
        .changed()
    {
        app.lookup.comments = on;
        app.save_setting(pandeh_lookup::COMMENTS_SETTING, (on as u8).to_string());
        app.lookup.next_comments = None;
        app.lookup.held = None;
    }
}

/// The favorite note pass's setting.
fn notes_setting(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.lookup.notes;
    if on
        && app
            .lookup
            .notes_left
            .is_none_or(|c| c.1.elapsed() > Duration::from_secs(5))
    {
        let n = app
            .lookup
            .sites
            .iter()
            .filter(|e| e.enabled)
            .map(|e| {
                pandeh_lookup::notes_left(&app.conn, e.provider, pandeh_core::now_ms()).unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        app.lookup.notes_left = Some((n, Instant::now()));
    }
    let left = app.lookup.notes_left.map_or(0, |c| c.0);
    let label = if on && left > 0 {
        "Read favorite notes in the background (reading your favorites list)".to_string()
    } else {
        "Read favorite notes in the background".to_string()
    };
    if ui
        .checkbox(&mut on, label)
        .on_hover_text(
            "When idle, reads your favorites list and turns each favorite note into that gallery's comment (yours are never replaced). Uses at most half the daily request limit.",
        )
        .changed()
    {
        app.lookup.notes = on;
        app.save_setting(pandeh_lookup::NOTES_SETTING, (on as u8).to_string());
        app.lookup.next_comments = None;
        app.lookup.held = None;
    }
}

/// The chapter pass's setting.
fn chapters_setting(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.lookup.chapters;
    if on
        && app
            .lookup
            .chapters_left
            .is_none_or(|c| c.1.elapsed() > Duration::from_secs(5))
    {
        let n = app
            .lookup
            .sites
            .iter()
            .filter(|e| e.enabled)
            .map(|e| {
                pandeh_lookup::chapters_left(&app.conn, e.provider, pandeh_core::now_ms())
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        app.lookup.chapters_left = Some((n, Instant::now()));
    }
    let left = app.lookup.chapters_left.map_or(0, |c| c.0);
    let label = if on && left > 0 {
        format!("Read Koakuma's chapters in the background ({left} galleries left)")
    } else {
        "Read Koakuma's chapters in the background".to_string()
    };
    if ui
        .checkbox(&mut on, label)
        .on_hover_text(
            "When idle, asks Koakuma for the chapters of each gallery linked to it (one request each; galleries with none are asked again after 60 days). The reader shows them and moves between them. Galleries matched or refreshed get theirs with their metadata anyway. Uses at most half the daily request limit.",
        )
        .changed()
    {
        app.lookup.chapters = on;
        app.save_setting(pandeh_lookup::CHAPTERS_SETTING, (on as u8).to_string());
        app.lookup.next_comments = None;
        app.lookup.held = None;
    }
}

/// Resume a site by itself once its ban is over.
fn resume_after_ban_setting(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.lookup.resume_after_ban;
    if ui
        .checkbox(&mut on, "Resume by itself when a ban ends")
        .on_hover_text("A notification says when a ban has ended. On: the lookup also carries on then, at half speed for a day. Off: it waits for you to resume it.")
        .changed()
    {
        app.lookup.resume_after_ban = on;
        app.save_setting("lookup_resume_after_ban", (on as u8).to_string());
    }
}

/// The background update check's setting.
fn update_check_setting(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.lookup.update_check;
    if ui
        .checkbox(&mut on, "Check linked galleries for newer versions in the background")
        .on_hover_text(format!(
            "When idle, every half hour: one metadata request for 25 galleries not checked in {} days. Finds newer versions and new tags.",
            pandeh_lookup::UPDATE_CHECK_DAYS
        ))
        .changed()
    {
        app.lookup.update_check = on;
        app.save_setting("lookup_update_check", (on as u8).to_string());
    }
}

/// Resume a stopped site: only once a temporary ban the site announced is over.
fn resume_button(
    app: &mut App,
    ui: &mut egui::Ui,
    provider: &'static dyn Provider,
    st: &QueueStatus,
) {
    let now = pandeh_core::now_ms();
    if st.banned_until > now {
        let minutes = (st.banned_until - now + 59_999) / 60_000;
        ui.add_enabled(false, egui::Button::new("Resume"))
            .on_disabled_hover_text("Waiting out the ban: resuming early would only be refused again, and repeated bans tend to last longer");
        let then = if app.lookup.resume_after_ban { "it resumes by itself then" } else { "then resume" };
        ui.weak(format!("The ban ends at {} (in {minutes} min); {then}. It runs at half speed for a day after.", pandeh_core::log::stamp(st.banned_until)));
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    } else if ui
        .button("Resume")
        .on_hover_text("Deal with the cause first: wait out a ban, or sign in again. After a ban it runs at half speed for a day.")
        .clicked()
    {
        if let Err(e) = pandeh_lookup::resume(&app.conn, provider) {
            app.status = Some(format!("Not resumed: {e:#}"));
        }
        app.lookup.status = None;
    }
}

impl App {
    /// The title setting changed: the Lookup view's lists read their names again.
    pub fn forget_shown_names(&mut self) {
        self.lookup.reviews = None;
        self.lookup.entries = None;
    }
}

/// "In the Dupe Checker: doubled pages", with a way there, when the gallery is in it.
fn dupe_note(app: &mut App, ui: &mut egui::Ui, gallery_id: i64) {
    if let Some(place) = app.dupe_where(gallery_id) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(WARN, format!("In the Dupe Checker: {place}"));
            if ui.small_button("Show").clicked() {
                app.show_in_dupe_checker(gallery_id);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(title: &str, pages: i64, updated_at: i64) -> pandeh_lookup::Entry {
        pandeh_lookup::Entry {
            gallery_id: pages,
            site: "ehentai".into(),
            state: "none".into(),
            title: title.into(),
            pages,
            confidence: 0.0,
            detail: String::new(),
            updated_at,
            source_url: None,
            display_title: title.into(),
            title_edited: false,
            title_jpn: String::new(),
        }
    }

    #[test]
    fn shelves_sort_by_the_clicked_column() {
        let mut entries = vec![
            entry("banana", 20, 300),
            entry("Apple", 30, 100),
            entry("cherry", 10, 200),
        ];
        let titles = |e: &[pandeh_lookup::Entry]| {
            e.iter()
                .map(|e| e.display_title.clone())
                .collect::<Vec<_>>()
        };
        sort_rows(&mut [], &mut entries, 0, false);
        assert_eq!(
            titles(&entries),
            ["Apple", "banana", "cherry"],
            "names A to Z, ignoring case"
        );
        sort_rows(&mut [], &mut entries, 1, true);
        assert_eq!(
            titles(&entries),
            ["Apple", "banana", "cherry"],
            "pages high to low"
        );
        sort_rows(&mut [], &mut entries, 4, true);
        assert_eq!(
            titles(&entries),
            ["banana", "cherry", "Apple"],
            "newest search first"
        );
        sort_rows(&mut [], &mut entries, 4, false);
        assert_eq!(
            titles(&entries),
            ["Apple", "cherry", "banana"],
            "oldest search first"
        );
        assert_eq!(short_stamp(0), "");
        assert_eq!(short_stamp(1_763_150_000_000).len(), 16);
    }
}
