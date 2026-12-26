//! Tools → Statistics: the library at a glance, reading over the last 60 days, the library's
//! growth month by month, the most read galleries and the most used tags.

use crate::{App, Event};
use eframe::egui::{self, Color32, RichText};
use pandeh_core::stats;
use std::collections::HashMap;

const BAR: Color32 = Color32::from_rgb(70, 130, 200);
const BAR_HOT: Color32 = Color32::from_rgb(130, 195, 255);
const FINISHED: Color32 = Color32::from_rgb(90, 170, 110);
const IN_PROGRESS: Color32 = Color32::from_rgb(215, 170, 70);
const UNREAD: Color32 = Color32::from_gray(80);
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
/// The chart starts in this month (E-Hentai's early days); earlier dates are almost always a
/// broken folder date such as 1970, which would squeeze the rest into a sliver, so they are
/// counted under the chart instead.
const FIRST_MONTH: (i64, i64) = (2005, 7);
/// Room kept free on the right for the scroll bar, which is drawn over the content.
const GUTTER: f32 = 14.0;

/// 12345 → "12,345".
pub fn count(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

/// For the axis: 950, 1.5k, 12k, 1.2M.
fn short(v: f64) -> String {
    let trim = |x: f64| {
        let s = format!("{x:.1}");
        s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
    };
    if v >= 1_000_000.0 {
        format!("{}M", trim(v / 1_000_000.0))
    } else if v >= 10_000.0 {
        format!("{}k", (v / 1000.0).round())
    } else if v >= 1000.0 {
        format!("{}k", trim(v / 1000.0))
    } else {
        format!("{}", v.round())
    }
}

/// A round gridline step giving about `lines` lines up to `max`: 1, 2 or 5 × 10ⁿ.
fn step_for(max: f64, lines: f64) -> f64 {
    let raw = (max / lines).max(1.0);
    let mag = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * mag)
        .find(|s| *s >= raw)
        .unwrap_or(10.0 * mag)
}

/// One column of a chart.
struct Column {
    value: f64,
    /// Said when the pointer is over it.
    tip: String,
}

/// A column chart over the whole width, with gridlines and their values on the left, `ticks`
/// (column, label) along the bottom, and under it the pointed-at column's `tip`. `area` draws the columns
/// joined, as a filled line (for a running total).
fn chart(ui: &mut egui::Ui, cols: &[Column], ticks: &[(usize, String)], height: f32, area: bool) {
    const LEFT: f32 = 40.0;
    const BOTTOM: f32 = 18.0;
    let width = (ui.available_width() - GUTTER).max(200.0);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(width, height + BOTTOM), egui::Sense::hover());
    let painter = ui.painter_at(rect.expand(2.0));
    let plot = egui::Rect::from_min_max(
        egui::pos2(rect.min.x + LEFT, rect.min.y + 6.0),
        egui::pos2(rect.max.x, rect.max.y - BOTTOM),
    );
    painter.rect_filled(
        plot.expand2(egui::vec2(0.0, 6.0)).with_max_y(plot.max.y),
        3.0,
        Color32::from_gray(24),
    );
    let weak = ui.visuals().weak_text_color();
    let small = crate::widgets::font(11.0);

    let max = cols.iter().map(|c| c.value).fold(0.0, f64::max);
    let step = step_for(max, 3.0);
    let top = ((max / step).ceil() * step).max(step);
    let y_of = |v: f64| plot.max.y - (v / top) as f32 * plot.height();
    let mut v = 0.0;
    while v <= top + step * 0.01 {
        let y = y_of(v);
        if v > 0.0 {
            painter.line_segment(
                [egui::pos2(plot.min.x, y), egui::pos2(plot.max.x, y)],
                egui::Stroke::new(1.0, Color32::from_gray(40)),
            );
        }
        painter.text(
            egui::pos2(plot.min.x - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            short(v),
            small.clone(),
            weak,
        );
        v += step;
    }
    painter.line_segment(
        [
            egui::pos2(plot.min.x, plot.max.y),
            egui::pos2(plot.max.x, plot.max.y),
        ],
        egui::Stroke::new(1.0, Color32::from_gray(60)),
    );

    if cols.is_empty() {
        painter.text(
            plot.center(),
            egui::Align2::CENTER_CENTER,
            "Nothing yet",
            small,
            weak,
        );
        return;
    }
    let w = plot.width() / cols.len() as f32;
    let x_of = |i: usize| plot.min.x + i as f32 * w;
    let hovered = resp
        .hover_pos()
        .filter(|p| plot.x_range().contains(p.x))
        .map(|p| (((p.x - plot.min.x) / w) as usize).min(cols.len() - 1));

    // Ticks first, so the columns are drawn over their marks.
    let mut last_end = f32::MIN;
    for (i, label) in ticks {
        let x = x_of(*i) + w / 2.0;
        painter.line_segment(
            [egui::pos2(x, plot.max.y), egui::pos2(x, plot.max.y + 3.0)],
            egui::Stroke::new(1.0, Color32::from_gray(80)),
        );
        let galley = painter.layout_no_wrap(label.clone(), small.clone(), weak);
        let left = (x - galley.size().x / 2.0).clamp(plot.min.x, rect.max.x - galley.size().x);
        // Labels that would run into the one before are left out.
        if left > last_end + 6.0 {
            last_end = left + galley.size().x;
            painter.galley(egui::pos2(left, plot.max.y + 4.0), galley, weak);
        }
    }

    let gap = if w >= 4.0 && !area { 1.0 } else { 0.0 };
    for (i, c) in cols.iter().enumerate() {
        if c.value <= 0.0 {
            continue;
        }
        let bar = egui::Rect::from_min_max(
            egui::pos2(x_of(i) + gap, y_of(c.value)),
            egui::pos2(x_of(i + 1) - gap, plot.max.y),
        );
        let fill = if hovered == Some(i) {
            BAR_HOT
        } else if area {
            BAR.gamma_multiply(0.45)
        } else {
            BAR
        };
        painter.rect_filled(bar, if area { 0.0 } else { 1.0 }, fill);
    }
    if area {
        let points: Vec<egui::Pos2> = cols
            .iter()
            .enumerate()
            .map(|(i, c)| egui::pos2(x_of(i) + w / 2.0, y_of(c.value)))
            .collect();
        painter.add(egui::Shape::line(points, egui::Stroke::new(2.0, BAR_HOT)));
    }
    if let Some(i) = hovered {
        let x = x_of(i) + w / 2.0;
        painter.line_segment(
            [egui::pos2(x, plot.min.y - 6.0), egui::pos2(x, plot.max.y)],
            egui::Stroke::new(1.0, Color32::from_white_alpha(40)),
        );
    }
    // The pointed-at column, said under the chart at once (a tooltip waits); the last one otherwise.
    match hovered {
        Some(i) => ui.label(RichText::new(&cols[i].tip).strong()),
        None => ui.weak(cols.last().map_or("", |c| c.tip.as_str())),
    };
}

/// A large figure over its caption.
fn tile(ui: &mut egui::Ui, value: String, caption: &str, hover: &str) {
    egui::Frame::new()
        .fill(Color32::from_gray(28))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(110.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(value).size(20.0).strong());
                ui.weak(caption);
            });
        })
        .response
        .on_hover_text(hover);
}

/// Finished / in progress / unread as one bar, with a legend.
fn reading_bar(ui: &mut egui::Ui, s: &stats::Stats) {
    let parts = [
        (s.finished, FINISHED, "finished"),
        (s.in_progress, IN_PROGRESS, "in progress"),
        (s.unread, UNREAD, "unread"),
    ];
    let total = parts.iter().map(|p| p.0).sum::<i64>().max(1) as f32;
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width() - GUTTER, 12.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, UNREAD);
    let mut x = rect.min.x;
    for (n, colour, _) in parts {
        let w = n as f32 / total * rect.width();
        if w > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(x, rect.min.y), egui::pos2(x + w, rect.max.y)),
                0.0,
                colour,
            );
        }
        x += w;
    }
    resp.on_hover_text("Finished: read to the last page. In progress: opened but not finished. Unread: never opened.");
    ui.horizontal_wrapped(|ui| {
        for (n, colour, name) in parts {
            let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            ui.painter().rect_filled(dot, 2.0, colour);
            ui.label(format!(
                "{} {name} ({:.0}%)",
                count(n),
                n as f32 / total * 100.0
            ));
            ui.add_space(10.0);
        }
    });
}

/// Every month from the first (from `FIRST_MONTH` on) to this one, empty months included, and
/// how many galleries have an earlier date.
fn months(growth: &[(String, i64)], today: i64) -> (Vec<((i64, i64), i64)>, i64) {
    let mut by_month = HashMap::new();
    let mut earlier = 0;
    for (label, n) in growth {
        let mut it = label.split('-').map(|p| p.parse::<i64>().ok());
        if let (Some(Some(y)), Some(Some(m))) = (it.next(), it.next()) {
            if (y, m) >= FIRST_MONTH {
                by_month.insert((y, m), *n);
                continue;
            }
        }
        earlier += n;
    }
    let (ty, tm, _) = pandeh_core::log::civil(today);
    let Some(&first) = by_month.keys().min() else {
        return (Vec::new(), earlier);
    };
    let last = by_month
        .keys()
        .max()
        .copied()
        .unwrap_or(first)
        .max((ty, tm));
    let mut out = Vec::new();
    let (mut y, mut m) = first;
    while (y, m) <= last {
        out.push(((y, m), by_month.get(&(y, m)).copied().unwrap_or(0)));
        (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    }
    (out, earlier)
}

/// Galleries added per month, or the library's size over time.
fn growth_chart(ui: &mut egui::Ui, s: &stats::Stats) {
    let id = egui::Id::unique("stats-growth-total");
    let mut total = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    let (list, earlier) = months(&s.growth, pandeh_core::query::today());
    ui.horizontal(|ui| {
        ui.strong(if total {
            "Library size over time"
        } else {
            "Galleries added per month"
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(GUTTER);
            let mut changed = ui
                .selectable_label(total, "Total")
                .on_hover_text("How many galleries the library held at the end of each month")
                .clicked();
            changed |= ui
                .selectable_label(!total, "Per month")
                .on_hover_text("How many galleries were added each month")
                .clicked();
            if changed {
                total = !total;
                ui.data_mut(|d| d.insert_temp(id, total));
            }
        });
    });
    let mut running = earlier;
    let cols: Vec<Column> = list
        .iter()
        .map(|&((y, m), n)| {
            running += n;
            let month = format!("{} {y}", MONTHS[(m - 1) as usize]);
            if total {
                Column {
                    value: running as f64,
                    tip: format!(
                        "End of {month}: {} galleries (+{})",
                        count(running),
                        count(n)
                    ),
                }
            } else {
                Column {
                    value: n as f64,
                    tip: format!(
                        "{month}: {} added ({} in all by then)",
                        count(n),
                        count(running)
                    ),
                }
            }
        })
        .collect();
    // One mark a year when the chart spans years (every other year past 20), else every quarter.
    let years = list.len() / 12;
    let every = if years > 20 { 2 } else { 1 };
    let ticks: Vec<(usize, String)> = list
        .iter()
        .enumerate()
        .filter_map(|(i, &((y, m), _))| {
            if years >= 2 {
                (m == 1 && y % every == 0).then(|| (i, y.to_string()))
            } else {
                (m % 3 == 1).then(|| {
                    (
                        i,
                        if m == 1 {
                            y.to_string()
                        } else {
                            MONTHS[(m - 1) as usize][..3].to_string()
                        },
                    )
                })
            }
        })
        .collect();
    chart(ui, &cols, &ticks, 110.0, total);
    if earlier > 0 {
        ui.weak(format!("{} galleries have a date added before July 2005 (likely a broken folder date) and are counted from the start.", count(earlier)));
    }
    if let (Some(best), true) = (list.iter().max_by_key(|e| e.1), !total) {
        if best.1 > 0 {
            let this_year = list
                .iter()
                .filter(|e| e.0 .0 == list.last().map_or(0, |l| l.0 .0))
                .map(|e| e.1)
                .sum::<i64>();
            ui.weak(format!(
                "Busiest month: {} {} ({} added) · this year so far: {}",
                MONTHS[(best.0 .1 - 1) as usize],
                best.0 .0,
                count(best.1),
                count(this_year)
            ));
        }
    }
}

/// Pages read per day over the last 60 days.
fn reading_chart(ui: &mut egui::Ui, s: &stats::Stats) {
    let today = pandeh_core::query::today();
    let by_day: HashMap<i64, i64> = s.pages_by_day.iter().copied().collect();
    let days: Vec<i64> = (today - 59..=today).collect();
    let read: i64 = days
        .iter()
        .map(|d| by_day.get(d).copied().unwrap_or(0))
        .sum();
    let active = days
        .iter()
        .filter(|d| by_day.get(d).copied().unwrap_or(0) > 0)
        .count();
    ui.horizontal(|ui| {
        ui.strong("Pages read per day, last 60 days");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(GUTTER);
            ui.weak(format!(
                "{} pages on {active} days · {} all time",
                count(read),
                count(s.pages_read_total)
            ));
        });
    });
    let cols: Vec<Column> = days
        .iter()
        .map(|&d| {
            let (y, m, day) = pandeh_core::log::civil(d);
            let n = by_day.get(&d).copied().unwrap_or(0);
            let when = match today - d {
                0 => "Today".to_string(),
                1 => "Yesterday".to_string(),
                _ => format!(
                    "{}, {} {day} {y}",
                    DAYS[(d + 4).rem_euclid(7) as usize],
                    MONTHS[(m - 1) as usize]
                ),
            };
            Column {
                value: n as f64,
                tip: format!("{when}: {} pages", count(n)),
            }
        })
        .collect();
    // A mark on each Monday.
    let ticks: Vec<(usize, String)> = days
        .iter()
        .enumerate()
        .filter(|(_, d)| (*d + 4).rem_euclid(7) == 1)
        .map(|(i, &d)| {
            let (_, m, day) = pandeh_core::log::civil(d);
            (i, format!("{} {day}", &MONTHS[(m - 1) as usize][..3]))
        })
        .collect();
    chart(ui, &cols, &ticks, 90.0, false);
}

/// Count the statistics on a thread of their own (a long Tools job or a busy worker
/// never holds them up). `say`: written to the activity log (the first count and Refresh;
/// the quiet recounts while the page is open are not).
fn count_stats(app: &mut App, ctx: &egui::Context, say: bool) {
    app.tools.stats_loading = true;
    app.tools.stats_stale = false;
    app.tools.stats_at = Some(std::time::Instant::now());
    let (tx, ctx) = (app.events_tx.clone(), ctx.clone());
    let started = crate::store::own_thread(&app.db_path, "statistics", move |conn| {
        let t = std::time::Instant::now();
        let running =
            say.then(|| pandeh_core::log::begin("tools", "Counting the library's statistics"));
        let result = stats::collect(conn);
        drop(running);
        let s = match result {
            Ok(s) => {
                if say {
                    pandeh_core::log::info(
                        "tools",
                        format!(
                            "Statistics: {} galleries, {} artists, counted in {:.1} s",
                            s.galleries,
                            s.artists,
                            t.elapsed().as_secs_f32()
                        ),
                    );
                }
                s
            }
            Err(e) => {
                pandeh_core::log::warn(
                    "tools",
                    format!("The statistics could not be counted: {e:#}"),
                );
                stats::Stats::default()
            }
        };
        let _ = tx.send(Event::Stats(Box::new(s)));
        ctx.request_repaint();
    });
    if let Err(e) = started {
        app.tools.stats_loading = false;
        pandeh_core::log::warn(
            "tools",
            format!("The statistics could not be counted: {e:#}"),
        );
    }
}

pub fn stats_tab(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if !app.tools.stats_loading {
        if app.tools.stats.is_none() {
            count_stats(app, &ctx, true);
        } else if app.tools.stats_stale
            && app
                .tools
                .stats_at
                .is_none_or(|t| t.elapsed().as_secs() >= 60)
        {
            // The library changed (the lookup, a scan): counted again, at most once a minute.
            count_stats(app, &ctx, false);
        } else if app.tools.stats_stale {
            ctx.request_repaint_after(std::time::Duration::from_secs(5));
        }
    }
    let Some(s) = app.tools.stats.clone() else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Counting…");
        });
        return;
    };
    ui.horizontal(|ui| {
        ui.add_space(0.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(GUTTER);
            if ui
                .add_enabled(
                    !app.tools.stats_loading,
                    egui::Button::new("Refresh").small(),
                )
                .on_hover_text("Count everything again now")
                .clicked()
            {
                count_stats(app, &ctx, true);
            }
            if app.tools.stats_loading {
                ui.weak("Updating…");
                ui.spinner();
            } else if let Some(t) = app.tools.stats_at {
                let secs = t.elapsed().as_secs();
                ui.weak(if secs < 60 {
                    "Counted just now".to_string()
                } else {
                    format!("Counted {} min ago", secs / 60)
                });
                ctx.request_repaint_after(std::time::Duration::from_secs(30));
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
        tile(
            ui,
            count(s.galleries),
            "galleries",
            "Galleries in the library (not counting those gone from disk)",
        );
        tile(ui, count(s.pages), "pages", "Pages in all galleries");
        tile(
            ui,
            crate::activity::size(s.bytes),
            "on disk",
            "The galleries' size on disk",
        );
        tile(
            ui,
            count(s.artists),
            "artists",
            "Different artists with at least one gallery in the library",
        );
        tile(
            ui,
            count(s.favorites),
            "favorites",
            "Galleries marked as favorites",
        );
        tile(
            ui,
            count(s.pages_read_total),
            "pages read",
            "Pages turned in the reader, all time",
        );
    });
    ui.add_space(8.0);
    reading_bar(ui, &s);
    // Deleted or moved outside PandEH (its own deletes leave nothing behind): kept in
    // case they come back, so their tags and progress are not lost.
    if s.missing > 0 {
        let forgettable = pandeh_core::stats::gone_without_data(&app.conn).unwrap_or(0);
        ui.horizontal(|ui| {
            ui.weak(format!("{} gone from disk", count(s.missing))).on_hover_text(
                "Galleries whose folder or archive was deleted or moved outside PandEH (what it deletes itself leaves nothing behind). They are kept in the index in case they come back, so their tags, rating and progress are not lost; they are not counted above.",
            );
            if forgettable > 0
                && ui
                    .small_button(format!("Forget the {forgettable} without your data"))
                    .on_hover_text("Removes from the index those with no rating, favorite, reading progress, tags you added, comment, collections, site links or edited title. The others stay.")
                    .clicked()
            {
                let n = pandeh_core::stats::forget_gone(&app.conn).unwrap_or(0);
                app.status = Some(format!("Forgot {n} galleries gone from disk."));
                // Counted again straight away.
                app.tools.stats_stale = true;
                app.tools.stats_at = None;
            }
        });
    }
    ui.add_space(14.0);
    growth_chart(ui, &s);
    ui.add_space(14.0);
    reading_chart(ui, &s);
    ui.add_space(14.0);

    let mut search = None;
    let mut open = None;
    ui.columns(2, |cols| {
        cols[0].strong("Most read");
        if s.most_read.is_empty() {
            cols[0].weak("Nothing read yet.");
        } else {
            cols[0].weak("Click one to open it.");
        }
        egui::Grid::new("stats-most-read")
            .num_columns(2)
            .spacing(egui::vec2(10.0, 3.0))
            .show(&mut cols[0], |ui| {
                for (gid, title, n) in &s.most_read {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.weak(format!("{n}×"));
                    });
                    // Underlined while pointed at, like a link, without a link's colour.
                    let id = egui::Id::unique(("stats-most-read", *gid));
                    let hot = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
                    let text = if hot {
                        RichText::new(title.as_str()).underline()
                    } else {
                        RichText::new(title.as_str())
                    };
                    let resp = ui
                        .add(
                            egui::Label::new(text)
                                .truncate()
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.hovered() != hot {
                        ui.data_mut(|d| d.insert_temp(id, resp.hovered()));
                        ui.ctx().request_repaint();
                    }
                    if resp.clicked() {
                        open = Some(*gid);
                    }
                    ui.end_row();
                }
            });
        cols[1].strong("Most used tags");
        cols[1].weak("Click one to search for it.");
        for (ns, tags) in &s.top_tags {
            cols[1].add_space(4.0);
            cols[1].label(
                RichText::new(if ns.is_empty() { "other" } else { ns.as_str() })
                    .small()
                    .strong(),
            );
            cols[1].horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for (name, n) in tags {
                    // The name, then its count in grey.
                    let mut job = egui::text::LayoutJob::default();
                    let font = crate::widgets::font(12.0);
                    job.append(
                        name,
                        0.0,
                        egui::TextFormat::simple(font.clone(), ui.visuals().text_color()),
                    );
                    job.append(
                        &count(*n),
                        6.0,
                        egui::TextFormat::simple(font, ui.visuals().weak_text_color()),
                    );
                    if ui
                        .add(egui::Button::new(job).small())
                        .on_hover_text(format!("{} galleries", count(*n)))
                        .clicked()
                    {
                        search = Some(if ns.is_empty() {
                            name.clone()
                        } else {
                            format!("{ns}:{name}")
                        });
                    }
                }
            });
        }
    });
    if let Some(gid) = open {
        if app.read_gallery(gid) {
            app.tools.open = false;
        } else {
            app.status = Some("That gallery could not be opened.".into());
        }
    }
    if let Some(label) = search {
        let (ns, name) = pandeh_core::tags::split(&label);
        let ns = if ns.is_empty() {
            "tag".to_string()
        } else {
            ns.to_string()
        };
        let term = if name.contains(' ') {
            format!("{ns}:\"{name}\"")
        } else {
            format!("{ns}:{name}")
        };
        let ctx = ui.ctx().clone();
        app.set_query(&ctx, term);
    }
}
