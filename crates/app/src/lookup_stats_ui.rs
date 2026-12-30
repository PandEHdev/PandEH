//! The Lookup view's Statistics page: how often the matching gets it right on
//! its own, what review makes of the rest, and which galleries show where it
//! falls short. Counted from the lookup's event log (pandeh_core::lookup_stats).

use crate::App;
use eframe::egui::{self, Color32, RichText};
use pandeh_core::lookup_stats::{self as stats, Case, Cases, Filter, Stats};
use std::time::{Duration, Instant};

const DAY_MS: i64 = 86_400_000;
const PERIODS: [(&str, Option<i64>); 4] = [
    ("All time", None),
    ("Last 90 days", Some(90)),
    ("Last 30 days", Some(30)),
    ("Last 7 days", Some(7)),
];
const CASES_SHOWN: usize = 100;

#[derive(Default)]
pub struct StatsUi {
    /// Index into PERIODS.
    period: usize,
    loaded: Option<Loaded>,
}

struct Loaded {
    key: usize,
    at: Instant,
    stats: Stats,
    missed: Vec<Case>,
    wrong: Vec<Case>,
}

fn pct(x: Option<f64>) -> String {
    x.map_or("–".into(), |v| format!("{:.1}%", v * 100.0))
}

fn share(n: i64, of: i64) -> String {
    if of > 0 {
        format!("{n}  ({:.1}%)", n as f64 * 100.0 / of as f64)
    } else {
        n.to_string()
    }
}

fn site_name(site: &str) -> &'static str {
    pandeh_lookup::provider(site).map_or("", |p| p.name())
}

fn load(app: &mut App) -> &Loaded {
    let key = app.lookup_stats.period;
    let stale = app
        .lookup_stats
        .loaded
        .as_ref()
        .is_none_or(|l| l.key != key || l.at.elapsed() > Duration::from_secs(5));
    if stale {
        let since = PERIODS[key]
            .1
            .map(|days| pandeh_core::now_ms() - days * DAY_MS);
        let f = Filter {
            since,
            matcher: None,
            site: None,
        };
        app.lookup_stats.loaded = Some(Loaded {
            key,
            at: Instant::now(),
            stats: stats::stats(&app.conn, &f).unwrap_or_default(),
            missed: stats::cases(&app.conn, &f, Cases::Missed, CASES_SHOWN).unwrap_or_default(),
            wrong: stats::cases(&app.conn, &f, Cases::Wrong, CASES_SHOWN).unwrap_or_default(),
        });
    }
    app.lookup_stats.loaded.as_ref().expect("just loaded")
}

fn export(app: &mut App) {
    let path = pandeh_core::paths::data_dir().join("lookup-statistics.csv");
    app.status = Some(match stats::export_csv(&app.conn, &path) {
        Ok(n) => {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("explorer.exe")
                    .raw_arg(format!("/select,\"{}\"", path.display()))
                    .spawn();
            }
            format!("Saved {n} lookup events to {}", path.display())
        }
        Err(e) => format!("Could not save the statistics: {e:#}"),
    });
}

/// A list of cases with headings to sort, move and hide (state from App::take_cols).
fn case_list(
    ui: &mut egui::Ui,
    id: &str,
    st: &mut crate::widgets::ColState,
    changed: &mut bool,
    cases: &[Case],
    empty: &str,
) {
    if cases.is_empty() {
        ui.weak(empty);
        return;
    }
    use crate::widgets::Col;
    const COLS: [Col; 6] = [
        Col {
            label: "Score",
            width: 60.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
        Col {
            label: "Yours",
            width: 300.0,
            flex: true,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "The site's",
            width: 300.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "What",
            width: 230.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "Site",
            width: 90.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        Col {
            label: "When",
            width: 90.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
    ];
    let (places, ch) = crate::widgets::col_header(ui, id, &COLS, st);
    *changed |= ch;
    let what = |c: &Case| match c.kind.as_str() {
        stats::UNDONE => "matched on its own, link removed later",
        stats::ELSEWHERE => "linked elsewhere by hand",
        stats::ACCEPT => "accepted",
        _ => "",
    };
    let mut rows: Vec<&Case> = cases.iter().collect();
    if let Some((col, high_first)) = st.sort {
        rows.sort_by(|a, b| {
            let o = match col {
                0 => a.confidence.total_cmp(&b.confidence),
                1 => a
                    .local_title
                    .to_lowercase()
                    .cmp(&b.local_title.to_lowercase()),
                2 => a
                    .remote_title
                    .to_lowercase()
                    .cmp(&b.remote_title.to_lowercase()),
                3 => what(a).cmp(what(b)),
                4 => a.site.cmp(&b.site),
                _ => a.at.cmp(&b.at),
            };
            if high_first {
                o.reverse()
            } else {
                o
            }
        });
    }
    let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    for (i, c) in rows.iter().enumerate() {
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::hover());
        if i % 2 == 1 {
            ui.painter()
                .rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
        }
        let yours = format!("{}  ({}p)", c.local_title, c.local_pages);
        let theirs = if c.remote_pages > 0 {
            format!("{}  ({}p)", c.remote_title, c.remote_pages)
        } else {
            c.remote_title.clone()
        };
        let cells = [
            (
                format!("{:.0}%", c.confidence * 100.0),
                places[0].0,
                places[0].1,
                text,
            ),
            (yours.clone(), places[1].0, places[1].1, text),
            (theirs.clone(), places[2].0, places[2].1, text),
            (what(c).to_string(), places[3].0, places[3].1, weak),
            (
                site_name(&c.site).to_string(),
                places[4].0,
                places[4].1,
                weak,
            ),
            (crate::listview::date(c.at), places[5].0, places[5].1, weak),
        ];
        crate::lookup_ui::paint_row(ui, rect, false, false, &cells);
        resp.on_hover_text(format!("{yours}\n{theirs}"));
    }
}

pub fn view(app: &mut App, ui: &mut egui::Ui) {
    let threshold = app.lookup_threshold();
    let mut period = app.lookup_stats.period;
    let mut do_export = false;
    // The case lists' headings, taken out while `l` borrows the app.
    let (mut missed_cols, mut wrong_cols) =
        (app.take_cols("stats-missed"), app.take_cols("stats-wrong"));
    let mut cols_changed = (false, false);
    let l = load(app);
    let s = &l.stats;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("stats-period")
            .selected_text(PERIODS[period].0)
            .show_ui(ui, |ui| {
                for (i, (label, _)) in PERIODS.iter().enumerate() {
                    ui.selectable_value(&mut period, i, *label);
                }
            });
        if ui
            .button("Export CSV")
            .on_hover_text(
                "Every lookup event with both titles, for a closer look in a spreadsheet",
            )
            .clicked()
        {
            do_export = true;
        }
    });
    if let Some(first) = s.first_at {
        ui.weak(format!("Counted since {}.", crate::listview::date(first)));
    }
    ui.add_space(6.0);

    if s.searched == 0 && s.reviewed == 0 && s.undone == 0 {
        ui.weak("Nothing counted yet. Every lookup run from now on is counted, and so is what you decide in review.");
    } else {
        egui::ScrollArea::vertical().id_salt("lookup-stats").auto_shrink([false, false]).show(ui, |ui| {
            ui.columns(3, |cols| {
                cols[0].heading("What the lookup decided");
                egui::Grid::new("stats-outcomes").num_columns(2).spacing([16.0, 4.0]).show(&mut cols[0], |ui| {
                    ui.strong("Matched on its own");
                    ui.strong(share(s.auto, s.searched));
                    ui.end_row();
                    if s.auto_version > 0 {
                        ui.label("    an older version");
                        ui.label(s.auto_version.to_string());
                        ui.end_row();
                    }
                    if s.auto_recheck > 0 {
                        ui.label("    on re-checking reviews");
                        ui.label(s.auto_recheck.to_string());
                        ui.end_row();
                    }
                    ui.label("Sent to review");
                    ui.label(share(s.review, s.searched));
                    ui.end_row();
                    ui.label("Not found");
                    ui.label(share(s.none, s.searched));
                    ui.end_row();
                    ui.label("Failed");
                    ui.label(share(s.failed, s.searched));
                    ui.end_row();
                    ui.label("Decided");
                    ui.label(s.searched.to_string());
                    ui.end_row();
                });

                cols[1].heading("Reviews");
                egui::Grid::new("stats-reviews").num_columns(2).spacing([16.0, 4.0]).show(&mut cols[1], |ui| {
                    ui.strong("Top pick was right");
                    ui.strong(share(s.top_right, s.reviewed));
                    ui.end_row();
                    ui.label("Another candidate was");
                    ui.label(share(s.other_right, s.reviewed));
                    ui.end_row();
                    ui.label("Linked elsewhere by hand");
                    ui.label(share(s.elsewhere, s.reviewed));
                    ui.end_row();
                    ui.label("None of these");
                    ui.label(share(s.none_of_these, s.reviewed));
                    ui.end_row();
                    ui.label("Settled");
                    ui.label(s.reviewed.to_string());
                    ui.end_row();
                    ui.label("Mean score, right / wrong");
                    ui.label(format!("{} / {}", pct(s.mean_right), pct(s.mean_wrong)));
                    ui.end_row();
                });

                cols[2].heading("Mistakes");
                egui::Grid::new("stats-undone").num_columns(2).spacing([16.0, 4.0]).show(&mut cols[2], |ui| {
                    ui.strong("Automatic matches undone");
                    ui.strong(format!("{}  ({})", s.undone, pct(s.undone_rate())));
                    ui.end_row();
                });
                cols[2].weak("A match the lookup made on its own whose link you removed afterwards counts here.");
            });

            let m = &s.maker;
            if m.tried > 0 {
                ui.add_space(10.0);
                ui.heading("Artist or circle search (Experimental)");
                ui.weak("Galleries the title searches and the cover check found nothing for, searched once more by their artist or circle.");
                let settled = m.top_right + m.other_right + m.wrong;
                egui::Grid::new("stats-maker").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                    ui.label("Tried on");
                    ui.label(m.tried.to_string());
                    ui.end_row();
                    ui.strong("Found");
                    ui.strong(share(m.auto + m.review, m.tried));
                    ui.end_row();
                    ui.label("    matched on its own");
                    ui.label(m.auto.to_string());
                    ui.end_row();
                    ui.label("    sent to review");
                    ui.label(m.review.to_string());
                    ui.end_row();
                    ui.label("Still not found");
                    ui.label(share(m.none, m.tried));
                    ui.end_row();
                    ui.label("Its reviews settled");
                    ui.label(settled.to_string());
                    ui.end_row();
                    ui.label("    top pick right");
                    ui.label(share(m.top_right, settled));
                    ui.end_row();
                    ui.label("    another candidate right");
                    ui.label(share(m.other_right, settled));
                    ui.end_row();
                    ui.label("    wrong");
                    ui.label(share(m.wrong, settled));
                    ui.end_row();
                    if m.undone > 0 {
                        ui.label("Its automatic matches undone");
                        ui.label(m.undone.to_string());
                        ui.end_row();
                    }
                });
            }

            ui.add_space(10.0);
            ui.heading("Accept threshold");
            ui.weak(format!(
                "Reviewed galleries by their score: how many the lookup would have matched on its own at each threshold, and how many of those would have been wrong. Now set to {:.0}%.",
                threshold * 100.0
            ));
            egui::Grid::new("stats-thresholds").num_columns(4).striped(true).spacing([20.0, 3.0]).show(ui, |ui| {
                for h in ["At or above", "Right", "Wrong", "Right share"] {
                    ui.label(RichText::new(h).color(ui.visuals().weak_text_color()));
                }
                ui.end_row();
                for t in &s.thresholds {
                    let current = (t.threshold - threshold).abs() < 0.025;
                    let mut row = format!("{:.0}%", t.threshold * 100.0);
                    if current {
                        row.push_str("  (now)");
                    }
                    ui.label(if current { RichText::new(row).strong() } else { RichText::new(row) });
                    ui.label(RichText::new(t.right.to_string()).color(Color32::from_rgb(110, 190, 120)));
                    ui.label(RichText::new(t.wrong.to_string()).color(if t.wrong > 0 { Color32::from_rgb(240, 120, 100) } else { ui.visuals().text_color() }));
                    ui.label(pct((t.right + t.wrong > 0).then(|| t.right as f64 / (t.right + t.wrong) as f64)));
                    ui.end_row();
                }
            });

            ui.add_space(10.0);
            egui::CollapsingHeader::new(format!("Right, but sent to review ({}): least sure first", l.missed.len())).default_open(true).show(ui, |ui| {
                case_list(ui, "stats-missed", &mut missed_cols, &mut cols_changed.0, &l.missed, "None.");
            });
            egui::CollapsingHeader::new(format!("Top pick was wrong ({}): surest first", l.wrong.len())).default_open(true).show(ui, |ui| {
                case_list(ui, "stats-wrong", &mut wrong_cols, &mut cols_changed.1, &l.wrong, "None.");
            });
        });
    }
    app.put_cols("stats-missed", missed_cols, cols_changed.0);
    app.put_cols("stats-wrong", wrong_cols, cols_changed.1);
    if period != app.lookup_stats.period {
        app.lookup_stats.period = period;
    }
    if do_export {
        export(app);
    }
}
