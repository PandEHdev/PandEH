//! Newer versions downloaded by themselves: its settings (Settings → Downloads, off by
//! default) and the clock that takes one step after another. What may be spent and what is
//! never agreed to is decided in pandeh_lookup::newer.

use crate::{App, Event};
use eframe::egui;
use pandeh_core::db;
use pandeh_lookup::newer::{self, Rules, Step, Way};
use std::time::{Duration, Instant};

/// Looks at whether there is something to do, at the most.
const REST: Duration = Duration::from_secs(30);
const MB: i64 = newer::GB / 1000;
/// After PandEH starts: not during the startup scan.
const FIRST: Duration = Duration::from_secs(120);

/// For the settings, read now and then while they are shown.
struct Shown {
    at: Instant,
    /// The site is known to show an archive's price before charging.
    sure: bool,
    waiting: usize,
    dear: usize,
    spent: Option<i64>,
    /// Bytes of E-Hentai's archives in the last seven days.
    week: Option<i64>,
    /// In the last 24 hours: how many, and their archives' bytes.
    got: (usize, i64),
}

#[derive(Default)]
pub struct Newer {
    on: bool,
    rules: Rules,
    next: Option<Instant>,
    busy: bool,
    /// What the last step came to, and whether it needs looking at.
    last: Option<(String, bool)>,
    shown: Option<Shown>,
}

impl App {
    pub fn load_newer(&mut self) {
        let get = |k: &str| db::get_setting(&self.conn, k);
        let num = |k: &str, d: i64| get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        let d = Rules::default();
        self.newer.on = get(newer::ON).is_some_and(|v| v == "1");
        self.newer.rules = Rules {
            way: match get("newer_way").as_deref() {
                Some("images") => Way::Images,
                Some("each") => Way::Each,
                _ => Way::Archive,
            },
            free_only: get("newer_free_only").is_some_and(|v| v == "1"),
            free_gb: num("newer_free_week", d.free_gb).clamp(0, 1000),
            gallery_gp: num("newer_gallery_limit", d.gallery_gp).max(0),
            day_gp: num("newer_day_limit", d.day_gp).max(0),
            day_bytes: num("newer_day_mb", d.day_bytes / MB).clamp(100, 1_000_000) * MB,
        };
        self.newer.last = newer::stopped(&self.conn).map(|w| (w, true));
    }

    fn save_newer(&mut self) {
        let (on, r) = (self.newer.on, self.newer.rules);
        self.save_setting(newer::ON, (on as u8).to_string());
        let way = match r.way {
            Way::Images => "images",
            Way::Each => "each",
            Way::Archive => "archive",
        };
        self.save_setting("newer_way", way.into());
        self.save_setting("newer_free_only", (r.free_only as u8).to_string());
        self.save_setting("newer_free_week", r.free_gb.to_string());
        self.save_setting("newer_gallery_limit", r.gallery_gp.to_string());
        self.save_setting("newer_day_limit", r.day_gp.to_string());
        self.save_setting("newer_day_mb", (r.day_bytes / MB).to_string());
        self.newer.shown = None;
        // Time to finish setting the limits before anything is spent under them.
        self.newer.next = Some(Instant::now() + REST);
    }

    /// What is to be got, or how, was changed for some galleries: counted again, and looked
    /// at soon though it was waiting for something.
    pub fn newer_changed(&mut self) {
        self.newer.shown = None;
        let soon = Instant::now() + REST;
        self.newer.next = self.newer.next.map(|t| t.min(soon));
    }

    /// Whether any gallery may be got as an archive: then its limits count.
    fn newer_archives(&self) -> bool {
        self.newer.rules.way != Way::Images
            || self.tools.update_ways.values().any(|w| *w == Way::Archive)
    }

    /// With the setting on: the next newer version, when it is time for it.
    pub fn maybe_get_newer(&mut self, ctx: &egui::Context) {
        if !self.newer.on || self.newer.busy {
            return;
        }
        let next = *self
            .newer
            .next
            .get_or_insert_with(|| Instant::now() + FIRST);
        let now = Instant::now();
        if now < next {
            ctx.request_repaint_after(next - now);
            return;
        }
        self.newer.next = Some(now + REST);
        // No manager: a screenshot or a demo, which never download. No folder: refused anyway.
        if !self.downloads_running() || self.download_target().is_none() || self.scan.is_some() {
            return;
        }
        self.newer.busy = true;
        let (rules, path) = (self.newer.rules, self.db_path.clone());
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let done = db::open(&path).and_then(|conn| {
                let session = pandeh_lookup::download::eh_session(pandeh_lookup::ehentai::EX_SITE);
                newer::step(
                    &conn,
                    &pandeh_lookup::net::Http::default(),
                    &pandeh_lookup::download::HttpFetch::default(),
                    session.as_deref(),
                    &rules,
                    pandeh_core::now_ms(),
                    &|| {
                        std::thread::sleep(Duration::from_secs(
                            pandeh_lookup::download::IMAGE_GAP_MIN,
                        ))
                    },
                )
            });
            let _ = tx.send(Event::JobDone(Box::new(move |app, _| app.newer_done(done))));
            ctx.request_repaint();
        });
    }

    /// Why it stopped, if something needs looking at.
    pub fn newer_fault(&self) -> Option<&str> {
        let last = self.newer.last.as_ref().filter(|_| self.newer.on)?;
        last.1.then_some(last.0.as_str())
    }

    fn newer_done(&mut self, done: anyhow::Result<Step>) {
        let n = &mut self.newer;
        n.busy = false;
        n.shown = None;
        let rest = |until: i64| {
            let ms = (until - pandeh_core::now_ms()).clamp(0, newer::DAY_MS);
            Duration::from_millis(ms as u64).max(REST)
        };
        let (text, warn, wait) = match done {
            Ok(Step::Queued(what)) => {
                pandeh_core::log::info("download", what.clone());
                self.downloads_added();
                (what, false, REST)
            }
            Ok(Step::Skipped(why)) => (why, false, REST),
            Ok(Step::Wait(until, why)) => (why, false, rest(until)),
            Ok(Step::Stopped(why)) => (why, true, Duration::from_secs(3600)),
            Ok(Step::Idle) => (
                "Nothing is waiting.".into(),
                false,
                Duration::from_secs(1800),
            ),
            Err(e) => {
                pandeh_core::log::warn("download", format!("Newer versions: {e:#}"));
                (format!("{e:#}"), true, Duration::from_secs(1800))
            }
        };
        self.newer.last = Some((text, warn));
        self.newer.next = Some(Instant::now() + wait);
    }
}

/// Settings → Downloads, and the Downloads view's own settings.
pub fn settings(app: &mut App, ui: &mut egui::Ui) {
    let archives = app.newer_archives();
    let n = &mut app.newer;
    let mut changed = ui
        .checkbox(&mut n.on, "Download newer versions by itself (Experimental)")
        .on_hover_text(
            "Galleries here that E-Hentai or ExHentai has a newer version of, one at a time, the newest uploads first. \
             Once one is in the library, your rating, tags, collections and reading place move to it, and the older copy goes to the delete queue. \
             For a single gallery, right-click it in the library: Turn off updates leaves it out, and How to update picks another way for it than the one here.",
        )
        .changed();
    ui.add_enabled_ui(n.on, |ui| {
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .radio_value(&mut n.rules.way, Way::Archive, "Archive")
                .on_hover_text("The original archive, paid with your GP within the limits below. Never with Credits, and never when the price can't be read")
                .changed();
            changed |= ui
                .radio_value(&mut n.rules.way, Way::Images, "Image by image")
                .on_hover_text("Only the pages your copy doesn't have; the rest are taken from it. Costs no GP. Pictures come as set under Image by image, and count against the image limit there")
                .changed();
            changed |= ui
                .radio_value(&mut n.rules.way, Way::Each, "Choose for each gallery")
                .on_hover_text("Compares the newest version's pages with your copy first. Image by image when at most a quarter of them are new, the archive when more are")
                .changed();
        });
        if archives {
            changed |= ui
                .checkbox(&mut n.rules.free_only, "Only free ones")
                .on_hover_text("For the free archive downloads that donators get: one that would cost GP is passed over. When several in a row would, the free amount is taken to be used up, and it goes on later")
                .changed();
        }
        if archives && n.rules.free_only {
            ui.horizontal_wrapped(|ui| {
                ui.label("Free archives:");
                changed |= ui
                    .add(egui::DragValue::new(&mut n.rules.free_gb).range(0..=1000).speed(0.2))
                    .on_hover_text(
                        "What your donation tier gives in any seven days: Bronze Star 5, Silver 10, Gold 20, Tri 40, Quint 60, Septua 80, Honorary Catgirl 100. \
                         All your E-Hentai archives in Downloads count, those you start yourself too. Set it lower to keep some for yourself. \
                         With 0 nothing is counted, and only the price on the site tells",
                    )
                    .changed();
                ui.label("GB a week");
            });
        }
        if archives && !n.rules.free_only {
            ui.horizontal_wrapped(|ui| {
                ui.label("At most");
                changed |= ui
                    .add(egui::DragValue::new(&mut n.rules.gallery_gp).range(0..=1_000_000).speed(50))
                    .on_hover_text("One that costs more is passed over. An archive is about 20 GP per MiB, and three times that when it is over a year old and nobody downloaded it lately (EHWiki)")
                    .changed();
                ui.label("GP for one,");
                changed |= ui
                    .add(egui::DragValue::new(&mut n.rules.day_gp).range(0..=10_000_000).speed(200))
                    .on_hover_text("In any 24 hours")
                    .changed();
                ui.label("GP a day");
            });
        }
        if archives {
            ui.horizontal_wrapped(|ui| {
                ui.label("At most");
                let mut gb = n.rules.day_bytes as f64 / newer::GB as f64;
                if ui
                    .add(egui::DragValue::new(&mut gb).range(0.1..=1000.0).speed(0.05).max_decimals(1))
                    .on_hover_text("Of archives this gets, in any 24 hours. Those you start yourself don't count here. One larger than this is passed over")
                    .changed()
                {
                    n.rules.day_bytes = (gb * 1000.0).round() as i64 * MB;
                    changed = true;
                }
                ui.label("GB a day");
            });
        }
    });
    if changed {
        app.save_newer();
    }
    status(app, ui);
}

fn status(app: &mut App, ui: &mut egui::Ui) {
    let stale = app
        .newer
        .shown
        .as_ref()
        .is_none_or(|s| s.at.elapsed() > REST);
    if stale {
        let (rules, now) = (app.newer.rules, pandeh_core::now_ms());
        let archives = app.newer_archives();
        app.newer.shown = Some(Shown {
            at: Instant::now(),
            sure: !archives || newer::price_shown(&app.conn, now),
            waiting: newer::waiting(&app.conn, &rules, now).map_or(0, |w| w.len()),
            dear: newer::over_limit(&app.conn, &rules).unwrap_or(0),
            spent: newer::spent(&app.conn, now).ok(),
            week: newer::archives_week(&app.conn, now).ok(),
            got: newer::got_today(&app.conn, now).unwrap_or_default(),
        });
    }
    let off = app.tools.updates_off.len();
    let archives = app.newer_archives();
    let n = &app.newer;
    let Some(s) = &n.shown else { return };
    let mut line = format!("{} waiting", s.waiting);
    if s.dear > 0 {
        line += &format!(", {} over a limit", s.dear);
    }
    if off > 0 {
        line += &format!(", {off} with updates off");
    }
    line += &format!(". In the last 24 hours: {} got", s.got.0);
    if archives {
        let (got, most) = (newer::in_gb(s.got.1), newer::in_gb(n.rules.day_bytes));
        line += &format!(", {got} of {most} GB");
    }
    match s.spent {
        Some(gp) => line += &format!(", {gp} GP spent."),
        None => line += ". What was spent can't be read.",
    }
    if archives && n.rules.free_only && n.rules.free_gb > 0 {
        match s.week {
            Some(b) => {
                let gb = b as f64 / newer::GB as f64;
                line += &format!(
                    " In the last 7 days: {gb:.1} of {} GB of archives.",
                    n.rules.free_gb
                );
            }
            None => line += " The week's archives can't be counted.",
        }
    }
    ui.add(egui::Label::new(egui::RichText::new(line).weak().small()).wrap());
    if !n.on {
        return;
    }
    let mut checked = false;
    if !s.sure {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Are Archiver Settings on Manual Select, in your E-Hentai settings?",
            );
            checked = ui
                .small_button("Yes, I checked")
                .on_hover_text("The other choices skip the page with the price, so that opening it already buys the archive")
                .clicked();
        });
    }
    if checked {
        if let Err(e) = newer::price_is_shown(&app.conn, pandeh_core::now_ms()) {
            app.status = Some(format!("Could not save it: {e:#}"));
        }
        app.newer.shown = None;
        app.newer.next = Some(Instant::now());
        return;
    }
    let Some((text, warn)) = n.last.clone() else {
        return;
    };
    let text = egui::RichText::new(text).small();
    let text = if warn {
        text.color(ui.visuals().warn_fg_color)
    } else {
        text.weak()
    };
    ui.add(egui::Label::new(text).wrap());
    if warn
        && ui
            .small_button("Carry on")
            .on_hover_text("Go on with the next one, once you have looked at what stopped it")
            .clicked()
    {
        if let Err(e) = newer::carry_on(&app.conn) {
            app.status = Some(format!("Could not carry on: {e:#}"));
        }
        app.newer.last = None;
        app.newer.next = Some(Instant::now());
    }
}
