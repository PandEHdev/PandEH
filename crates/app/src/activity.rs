//! The status bar under the library (what is running, online lookup state,
//! library totals) and the activity log window it opens.

use crate::App;
use eframe::egui::{self, Color32};
use pandeh_core::log::{self, Entry, Level};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const WARN: Color32 = Color32::from_rgb(230, 180, 90);
const BAD: Color32 = Color32::from_rgb(240, 120, 100);
const GOOD: Color32 = Color32::from_rgb(120, 200, 120);

/// A lookup site's state for the status bar: (name, state, colour).
type SiteState = (String, String, Color32);

#[derive(Default)]
pub struct ActivityUi {
    pub open: bool,
    /// Copied from the log as it grows.
    entries: Vec<Entry>,
    seen: u64,
    problems_only: bool,
    /// (rows version it was counted at, galleries, bytes).
    pub totals: Option<(u64, i64, i64)>,
    /// Online lookup state per pace group, refreshed every few seconds.
    sites: Option<(Instant, Vec<SiteState>)>,
    /// The app's last status message and when it appeared: logged once, shown a while.
    last_status: Option<(String, Instant)>,
}

/// Entries kept in the window (the log keeps its own, larger, file).
const SHOWN: usize = 2000;

impl ActivityUi {
    fn pull(&mut self) {
        let last = log::last_seq();
        if last != self.seen {
            self.entries.extend(log::since(self.seen));
            self.seen = last;
            if self.entries.len() > SHOWN {
                let cut = self.entries.len() - SHOWN;
                self.entries.drain(..cut);
            }
        }
    }
}

fn seconds(ms: i64) -> String {
    let s = (ms / 1000).max(1);
    if s >= 120 {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

pub(crate) fn size(bytes: i64) -> String {
    let b = bytes as f64;
    if b >= 1e12 {
        format!("{:.2} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else {
        format!("{:.0} MB", b / 1e6)
    }
}

/// Each lookup site's state as the queue sees it: (name, state, colour).
fn site_states(app: &mut App) -> Vec<SiteState> {
    let mut out = Vec::new();
    if !app.lookup.enabled {
        return out;
    }
    let now = pandeh_core::now_ms();
    for e in app.lookup.sites.clone() {
        let p = e.provider;
        if !e.enabled {
            continue;
        }
        let row: Option<(Option<String>, i64, i64, i64)> = app
            .conn
            .query_row(
                "SELECT halted, next_at, backoff_ms, used_today FROM lookup_sites WHERE site=?1",
                [p.pace_key()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        let cap = app
            .lookup
            .settings
            .get(p.pace_key())
            .map_or(i64::MAX, |s| s.cap());
        let (state, color) = if p.needs_sign_in() && !app.signed_in(p.site()) {
            ("not signed in".to_string(), Color32::GRAY)
        } else {
            match row {
                Some((Some(_), ..)) => ("stopped (see the lookup tab)".to_string(), BAD),
                Some((None, next, backoff, _)) if backoff > 0 && next > now => {
                    (format!("cooling down, {}", seconds(next - now)), WARN)
                }
                Some((None, _, _, used)) if used >= cap => {
                    ("today's limit reached".to_string(), WARN)
                }
                Some((None, _, _, used))
                    if app
                        .lookup
                        .settings
                        .get(p.pace_key())
                        .is_some_and(|s| pandeh_lookup::near_cap(used, s)) =>
                {
                    (format!("nearly at today's limit ({used} of {cap})"), WARN)
                }
                _ => ("OK".to_string(), GOOD),
            }
        };
        out.push((p.name().to_string(), state, color));
    }
    out
}

/// The bar along the bottom of the library: what is happening now (or the last
/// thing that did), online lookup state, and library totals. A click opens the
/// activity log.
pub fn status_bar(app: &mut App, ui: &mut egui::Ui) {
    if let Some(msg) = &app.status {
        if app
            .activity
            .last_status
            .as_ref()
            .is_none_or(|s| &s.0 != msg)
        {
            log::info("app", msg.clone());
            app.activity.last_status = Some((msg.clone(), Instant::now()));
        }
    }
    let fresh_status: Option<String> = app.status.clone().filter(|_| {
        app.activity
            .last_status
            .as_ref()
            .is_some_and(|s| s.1.elapsed() < Duration::from_secs(15))
    });
    app.activity.pull();
    let running = log::running();
    if app.totals_stale() {
        let (n, bytes): (i64, i64) = app
            .conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM galleries WHERE missing=0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        app.activity.totals = Some((app.rows_version, n, bytes));
    }
    if app
        .activity
        .sites
        .as_ref()
        .is_none_or(|s| s.0.elapsed() > Duration::from_secs(3))
    {
        let states = site_states(app);
        app.activity.sites = Some((Instant::now(), states));
    }

    // What to say on the left, most pressing first: what a flash or notification was about
    // (held until the user has been back a little while), then work going on.
    let in_front = ui.ctx().input(|i| i.viewport().focused) == Some(true);
    let notice = app
        .notify
        .current(in_front)
        .map(|n| (n.text.clone(), if n.critical { BAD } else { GOOD }));
    if notice.is_some() {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    let scan = app.scan.as_ref().map(|p| {
        format!(
            "Scanning… {} folders, {} new",
            p.dirs_listed.load(Ordering::Relaxed),
            p.added.load(Ordering::Relaxed)
        )
    });
    let covers = app.thumbs.background_len();
    let (line, color, busy): (String, Option<Color32>, bool) = if let Some((text, color)) = notice {
        (text, Some(color), false)
    } else if let Some(s) = scan {
        (s, None, true)
    } else if let Some((_, text)) = running.last() {
        let more = if running.len() > 1 {
            format!("  (+{} more)", running.len() - 1)
        } else {
            String::new()
        };
        (format!("{text}…{more}"), None, true)
    } else if let Some(msg) = fresh_status {
        (msg, Some(WARN), false)
    } else if covers > 0 {
        (format!("Generating covers… {covers} left"), None, true)
    } else if !app.offline.is_empty() {
        (
            "Library offline: browsing from the local index".to_string(),
            Some(WARN),
            false,
        )
    } else if let Some(e) = app.activity.entries.last() {
        let color = match e.level {
            Level::Info => None,
            Level::Warn => Some(WARN),
            Level::Error => Some(BAD),
        };
        (e.text.clone(), color, false)
    } else {
        ("Ready".to_string(), None, false)
    };

    egui::Panel::bottom("library_status").show(ui, |ui| {
        ui.horizontal(|ui| {
            // Right side first, so the message on the left gets what is left over.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((_, n, bytes)) = app.activity.totals {
                    let roots = app.roots.len();
                    ui.weak(format!(
                        "{n} galleries · {roots} folder{} · {}",
                        if roots == 1 { "" } else { "s" },
                        size(bytes)
                    ));
                }
                // The userscript: whether PandEH is listening for it.
                let script = app.companion.script_state(pandeh_core::now_ms());
                ui.separator();
                use crate::companion_ui::Look;
                let script_color = match script.look {
                    Look::Armed => GOOD,
                    Look::Off => Color32::GRAY,
                    Look::Failed => BAD,
                    Look::Warn => WARN,
                };
                ui.colored_label(script_color, format!("Script: {}", script.text))
                    .on_hover_text(script.hover);
                if let Some((_, states)) = &app.activity.sites {
                    for (name, state, color) in states.iter().rev() {
                        ui.separator();
                        ui.colored_label(*color, format!("{name}: {state}"));
                    }
                }
                ui.separator();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if busy {
                        crate::widgets::spinner(ui);
                    }
                    let text = egui::RichText::new(line);
                    let text = match color {
                        Some(c) => text.color(c),
                        None => text,
                    };
                    if one_line(ui, text, ui.available_width()) {
                        app.activity.open = !app.activity.open;
                    }
                    if !running.is_empty() || app.scan.is_some() {
                        ui.ctx().request_repaint_after(Duration::from_millis(300));
                    }
                });
            });
        });
    });
    // Keep the lookup state fresh while something may change it.
    ui.ctx().request_repaint_after(Duration::from_secs(3));
}

/// A message on one line of a status bar, in at most `room` points: one too long is cut
/// and says where the whole of it is. Clicking it opens that place. Returns the click.
pub fn one_line(ui: &mut egui::Ui, text: egui::RichText, room: f32) -> bool {
    const MORE: &str = "(full message in Activity: click)";
    const HOVER: &str = "Click for the activity log";
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    if width(text.text()) <= room {
        return ui
            .add(egui::Label::new(text).sense(egui::Sense::click()))
            .on_hover_text(HOVER)
            .clicked();
    }
    let cut = (room - width(MORE) - ui.spacing().item_spacing.x).max(40.0);
    let mut clicked = false;
    ui.scope(|ui| {
        ui.set_max_width(cut);
        clicked |= ui
            .add(
                egui::Label::new(text)
                    .truncate()
                    .sense(egui::Sense::click()),
            )
            .on_hover_text(HOVER)
            .clicked();
    });
    clicked
        | ui.add(egui::Label::new(egui::RichText::new(MORE).weak()).sense(egui::Sense::click()))
            .on_hover_text(HOVER)
            .clicked()
}

impl App {
    fn totals_stale(&self) -> bool {
        self.activity
            .totals
            .is_none_or(|t| t.0 != self.rows_version)
    }
}

/// Everything the program logged this session, newest at the bottom.
pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.activity.open {
        return;
    }
    app.activity.pull();
    let mut open = true;
    egui::Window::new("Activity")
        .open(&mut open)
        .default_size([720.0, 420.0])
        .show(ctx, |ui| {
            let running = log::running();
            if !running.is_empty() {
                for (source, text) in &running {
                    ui.horizontal_wrapped(|ui| {
                        crate::widgets::spinner(ui);
                        ui.label(format!("{source}: {text}"));
                    });
                }
                ui.separator();
                ctx.request_repaint_after(Duration::from_millis(300));
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut app.activity.problems_only, "Warnings and errors only");
                if ui
                    .button("Copy a problem report")
                    .on_hover_text(crate::report::REPORT_HOVER)
                    .clicked()
                {
                    app.copy_problem_report(ui.ctx());
                }
                crate::report::scrub_option(app, ui);
                if ui
                    .button("Copy all")
                    .on_hover_text("Every line below, as text")
                    .clicked()
                {
                    let words = |t: &str| {
                        if app.scrub_reports {
                            crate::scrub::text(t)
                        } else {
                            t.to_string()
                        }
                    };
                    let text: Vec<String> = app
                        .activity
                        .entries
                        .iter()
                        .map(|e| {
                            format!(
                                "{} {} {} {}",
                                log::stamp(e.at_ms),
                                e.level.label(),
                                e.source,
                                words(&e.text)
                            )
                        })
                        .collect();
                    ui.ctx().copy_text(text.join("\n"));
                }
                if let Some(path) = log::file_path() {
                    if ui
                        .button("Open log folder")
                        .on_hover_text(path.display().to_string())
                        .clicked()
                    {
                        if let Some(dir) = path.parent() {
                            crate::reader::open_external(dir);
                        }
                    }
                }
            });
            ui.separator();
            let problems_only = app.activity.problems_only;
            use crate::widgets::Col;
            const COLS: [Col; 4] = [
                Col {
                    label: "When",
                    width: 150.0,
                    flex: false,
                    sort: Some(false),
                    hide: false,
                },
                Col {
                    label: "Kind",
                    width: 70.0,
                    flex: false,
                    sort: Some(false),
                    hide: false,
                },
                Col {
                    label: "From",
                    width: 80.0,
                    flex: false,
                    sort: Some(true),
                    hide: false,
                },
                Col {
                    label: "What",
                    width: 300.0,
                    flex: true,
                    sort: Some(true),
                    hide: false,
                },
            ];
            let (places, sort) = app.list_header(ui, "activity", &COLS);
            let mut shown: Vec<&Entry> = app
                .activity
                .entries
                .iter()
                .filter(|e| !problems_only || e.level != Level::Info)
                .collect();
            let rank = |l: Level| match l {
                Level::Info => 0,
                Level::Warn => 1,
                Level::Error => 2,
            };
            if let Some((col, high_first)) = sort {
                shown.sort_by(|a, b| {
                    let o = match col {
                        0 => a.at_ms.cmp(&b.at_ms),
                        1 => rank(a.level)
                            .cmp(&rank(b.level))
                            .then(a.at_ms.cmp(&b.at_ms)),
                        2 => a.source.cmp(b.source).then(a.at_ms.cmp(&b.at_ms)),
                        _ => a.text.to_lowercase().cmp(&b.text.to_lowercase()),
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
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show_rows(ui, 18.0, shown.len(), |ui, range| {
                    for e in &shown[range] {
                        let (kind, color) = match e.level {
                            Level::Info => ("", ui.visuals().text_color()),
                            Level::Warn => ("warning", WARN),
                            Level::Error => ("error", BAD),
                        };
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 18.0),
                            egui::Sense::hover(),
                        );
                        let cells = [
                            (log::stamp(e.at_ms), places[0].0, places[0].1, weak),
                            (kind.to_string(), places[1].0, places[1].1, color),
                            (e.source.to_string(), places[2].0, places[2].1, weak),
                            (e.text.clone(), places[3].0, places[3].1, color),
                        ];
                        crate::lookup_ui::paint_row(ui, rect, false, false, &cells);
                        resp.on_hover_text(&e.text);
                    }
                });
        });
    app.activity.open = open;
}
