//! Small widgets shared by the views.

use eframe::egui::{self, emath::lerp, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Widget};
use std::time::Duration;

/// How often a spinner moves on. egui's own spinner asks for a new frame every frame, which
/// redraws the whole window at the monitor's refresh rate for as long as anything is busy
/// (a lookup in the background is enough): heavy on the GPU, and very slow in a virtual
/// machine. Sixteen steps a second turn smoothly (eight looked choppy, as if the app were
/// lagging), still a small fraction of the redraws.
const STEP: Duration = Duration::from_millis(62);

/// Settings → Small text size: points added to the small text (paths, notes, counts on
/// tiles: egui's Small style and painted text under 12 pt), which is what gets hard to read
/// on large, sharp screens; body text and buttons keep their size. Kept as an f32's bits so
/// painted text, all over the views, can read it without the app at hand.
static TEXT_BUMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn text_bump() -> f32 {
    f32::from_bits(TEXT_BUMP.load(std::sync::atomic::Ordering::Relaxed))
}

/// Set the text size step and apply it to egui's text styles (from their defaults, so it
/// can be changed again and again).
pub fn set_text_bump(ctx: &egui::Context, bump: f32) {
    TEXT_BUMP.store(bump.to_bits(), std::sync::atomic::Ordering::Relaxed);
    let small = egui::Style::default()
        .text_styles
        .get(&egui::TextStyle::Small)
        .map_or(9.0, |f| f.size);
    ctx.all_styles_mut(|style| {
        if let Some(font) = style.text_styles.get_mut(&egui::TextStyle::Small) {
            font.size = small + bump;
        }
    });
}

/// Painted text under this size counts as small text (see TEXT_BUMP).
const SMALL_BELOW: f32 = 12.0;

/// A proportional font of `size` points for text painted directly (tiles, list rows, the
/// reader's overlay): small sizes get the small text step.
pub fn font(size: f32) -> egui::FontId {
    egui::FontId::proportional(if size < SMALL_BELOW {
        size + text_bump()
    } else {
        size
    })
}

/// One column of a list (Downloads, the Lookup list, Doubled pages).
#[derive(Clone, Copy)]
pub struct Col {
    pub label: &'static str,
    /// Its width at first; the flexible column takes what the others leave.
    pub width: f32,
    pub flex: bool,
    /// Sortable by clicking its heading: Some(true) when it reads A to Z first (names),
    /// Some(false) when high to low first (numbers, times).
    pub sort: Option<bool>,
    /// Hidden until shown from the headings' right-click menu (a column few want).
    pub hide: bool,
}

/// A list's columns as the user left them (kept in settings per list): widths, sort, the
/// order they're shown in and those hidden. Columns are always named by their place in
/// the list's own [`Col`] array, whatever order they're shown in.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct ColState {
    pub widths: Vec<f32>,
    /// (column, high to low first).
    pub sort: Option<(usize, bool)>,
    /// The columns in the order shown (empty: as the list has them).
    pub order: Vec<usize>,
    /// Columns not shown.
    pub hidden: Vec<usize>,
    /// Columns hidden at first (`Col::hide`) that are shown.
    pub shown: Vec<usize>,
}

impl ColState {
    /// From a setting: "w1,w2,…;col,1;order…;hidden…;shown…" (later parts may be missing).
    pub fn parse(s: &str) -> ColState {
        let mut parts = s.split(';');
        let nums = |p: Option<&str>| -> Vec<usize> {
            p.unwrap_or("")
                .split(',')
                .filter_map(|x| x.parse().ok())
                .collect()
        };
        let widths = parts
            .next()
            .unwrap_or("")
            .split(',')
            .filter_map(|x| x.parse().ok())
            .collect();
        let sort = parts
            .next()
            .unwrap_or("")
            .split_once(',')
            .and_then(|(c, h)| Some((c.parse().ok()?, h == "1")));
        let order = nums(parts.next());
        let hidden = nums(parts.next());
        let shown = nums(parts.next());
        ColState {
            widths,
            sort,
            order,
            hidden,
            shown,
        }
    }

    pub fn to_setting(&self) -> String {
        let join = |v: &[usize]| v.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
        let w: Vec<String> = self.widths.iter().map(|x| format!("{x:.0}")).collect();
        let sort = self
            .sort
            .map_or(String::new(), |(c, high)| format!("{c},{}", high as u8));
        let mut out = format!("{};{sort}", w.join(","));
        if !self.order.is_empty() || !self.hidden.is_empty() || !self.shown.is_empty() {
            out += &format!(";{};{}", join(&self.order), join(&self.hidden));
        }
        if !self.shown.is_empty() {
            out += &format!(";{}", join(&self.shown));
        }
        out.trim_end_matches(';').to_string()
    }

    /// The columns in the order shown, hidden ones included. An order saved before columns
    /// were added keeps its place, the new ones after it; one that doesn't fit is ignored.
    pub fn shown_order(&self, n: usize) -> Vec<usize> {
        let mut seen = vec![false; n];
        let valid = !self.order.is_empty()
            && self.order.len() <= n
            && self
                .order
                .iter()
                .all(|&i| i < n && !std::mem::replace(&mut seen[i], true));
        if !valid {
            return (0..n).collect();
        }
        let mut out = self.order.clone();
        out.extend((0..n).filter(|i| !seen[*i]));
        out
    }

    /// Whether column `i` is hidden (the flexible column never is: it takes the room left).
    pub fn is_hidden(&self, cols: &[Col], i: usize) -> bool {
        let Some(c) = cols.get(i) else { return false };
        !c.flex && (self.hidden.contains(&i) || (c.hide && !self.shown.contains(&i)))
    }

    /// The columns' widths: as saved, the list's own for columns added since.
    pub fn widths_for(&self, cols: &[Col]) -> Vec<f32> {
        cols.iter()
            .enumerate()
            .map(|(i, c)| {
                if self.widths.len() <= cols.len() {
                    self.widths.get(i).copied().unwrap_or(c.width)
                } else {
                    c.width
                }
            })
            .collect()
    }
}

/// Space before the first column, and the narrowest a column can be dragged.
const COL_PAD: f32 = 6.0;
const COL_MIN: f32 = 40.0;

/// Where each column is for a row `width` wide: (x from the row's left edge, width), by
/// the column's place in `cols`. A hidden column is 0 wide: see [`shown`].
pub fn col_layout(cols: &[Col], st: &ColState, width: f32) -> Vec<(f32, f32)> {
    let widths = st.widths_for(cols);
    let fixed: f32 = (0..cols.len())
        .filter(|&i| !cols[i].flex && !st.is_hidden(cols, i))
        .map(|i| widths[i])
        .sum();
    let flex = (width - COL_PAD - fixed - 8.0).max(80.0);
    let mut out = vec![(0.0, 0.0); cols.len()];
    let mut x = COL_PAD;
    for i in st.shown_order(cols.len()) {
        if st.is_hidden(cols, i) {
            out[i] = (x, 0.0);
            continue;
        }
        let w = if cols[i].flex { flex } else { widths[i] };
        out[i] = (x, w);
        x += w;
    }
    out
}

/// Whether a column is shown (not hidden from the headings' right-click menu).
pub fn shown(places: &[(f32, f32)], i: usize) -> bool {
    places.get(i).is_some_and(|p| p.1 > 0.0)
}

/// The headings of a list: click a sortable one to sort by it (again to turn it round),
/// drag the edge between two to resize them, drag a heading to move its column, and
/// right-click for the columns to show. Returns the columns' places (see col_layout) and
/// whether `st` changed in a way worth saving.
pub fn col_header(
    ui: &mut egui::Ui,
    id: &str,
    cols: &[Col],
    st: &mut ColState,
) -> (Vec<(f32, f32)>, bool) {
    let (head, head_resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::click());
    let places = col_layout(cols, st, head.width());
    let order: Vec<usize> = st
        .shown_order(cols.len())
        .into_iter()
        .filter(|&i| shown(&places, i))
        .collect();
    let mut changed = false;
    let weak = ui.visuals().weak_text_color();
    let strong = ui.visuals().strong_text_color();
    let mut moved: Option<(usize, usize)> = None;
    for (pos, &i) in order.iter().enumerate() {
        let c = &cols[i];
        let (x, w) = places[i];
        let cell = Rect::from_min_size(
            egui::pos2(head.min.x + x, head.min.y),
            egui::vec2(w, head.height()),
        );
        let resp = ui.interact(
            cell,
            egui::Id::unique((id, "col", i)),
            Sense::click_and_drag(),
        );
        let arrow = match st.sort {
            Some((s, high)) if s == i => {
                if high {
                    " \u{25BC}"
                } else {
                    " \u{25B2}"
                }
            }
            _ => "",
        };
        let color = if !arrow.is_empty() || resp.dragged() || (c.sort.is_some() && resp.hovered()) {
            strong
        } else {
            weak
        };
        ui.painter().with_clip_rect(cell).text(
            egui::pos2(cell.min.x, cell.center().y),
            egui::Align2::LEFT_CENTER,
            format!("{}{arrow}", c.label),
            font(12.0),
            color,
        );
        // Dragged onto another place: a line where it would go, and moved when let go.
        let slot = |px: f32| {
            order
                .iter()
                .position(|&j| px < head.min.x + places[j].0 + places[j].1 / 2.0)
                .unwrap_or(order.len())
        };
        if resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            if let Some(p) = ui.ctx().pointer_interact_pos() {
                let line_x = match order.get(slot(p.x)) {
                    Some(&j) => head.min.x + places[j].0,
                    None => order
                        .last()
                        .map_or(head.max.x, |&j| head.min.x + places[j].0 + places[j].1),
                };
                ui.painter().vline(
                    line_x,
                    head.y_range(),
                    Stroke::new(2.0, ui.visuals().selection.stroke.color),
                );
            }
        } else if resp.drag_stopped() {
            if let Some(p) = ui.ctx().pointer_interact_pos() {
                moved = Some((pos, slot(p.x)));
            }
        }
        if let Some(text_first) = c.sort {
            let resp = resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                st.sort = Some(match st.sort {
                    Some((s, high)) if s == i => (i, !high),
                    _ => (i, !text_first),
                });
                changed = true;
            }
        }
        resp.context_menu(|ui| changed |= columns_menu(ui, cols, st));
        // The edge after it: drag to resize. After the last shown one too, unless that one is
        // the flexible column (it takes the room left; the others' edges size it).
        if pos + 1 < order.len() || !c.flex {
            let next = order.get(pos + 1).copied();
            let edge = Rect::from_center_size(
                egui::pos2(cell.max.x - 4.0, head.center().y),
                egui::vec2(8.0, head.height()),
            );
            let drag = ui
                .interact(edge, egui::Id::unique((id, "edge", i)), Sense::drag())
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if drag.hovered() || drag.dragged() {
                ui.painter()
                    .vline(cell.max.x - 4.0, head.y_range(), Stroke::new(1.0, weak));
            }
            if drag.dragged() {
                let dx = drag.drag_delta().x;
                if st.widths.len() != cols.len() {
                    let saved = st.widths_for(cols);
                    st.widths = places
                        .iter()
                        .zip(saved)
                        .map(|(p, w)| if p.1 > 0.0 { p.1 } else { w })
                        .collect();
                }
                // A fixed column grows or shrinks; beside the flexible one, its neighbor does.
                if !c.flex {
                    st.widths[i] = (st.widths[i] + dx).max(COL_MIN);
                    if next.is_none() {
                        // The last one stops where the flexible column is at its narrowest.
                        let others: f32 = order
                            .iter()
                            .filter(|&&j| j != i && !cols[j].flex)
                            .map(|&j| st.widths[j])
                            .sum();
                        let room = head.width()
                            - COL_PAD
                            - 8.0
                            - others
                            - if order.iter().any(|&j| cols[j].flex) {
                                80.0
                            } else {
                                0.0
                            };
                        st.widths[i] = st.widths[i].min(room).max(COL_MIN);
                    }
                } else if let Some(next) = next.filter(|&n| !cols[n].flex) {
                    st.widths[next] = (st.widths[next] - dx).max(COL_MIN);
                }
            }
            changed |= drag.drag_stopped();
        }
    }
    // Right-click past the last heading too.
    head_resp.context_menu(|ui| changed |= columns_menu(ui, cols, st));
    if let Some((from, to)) = moved {
        if to != from && to != from + 1 {
            let mut full = st.shown_order(cols.len());
            let col = order[from];
            full.retain(|&j| j != col);
            // Before the shown column now at `to` (or after the last shown one).
            let at = match order.get(to) {
                Some(&before) => full.iter().position(|&j| j == before).unwrap_or(full.len()),
                None => order
                    .last()
                    .and_then(|&last| full.iter().position(|&j| j == last))
                    .map_or(full.len(), |p| p + 1),
            };
            full.insert(at, col);
            st.order = full;
            changed = true;
        }
    }
    (places, changed)
}

/// The headings' right-click menu: each column to show or hide, and the columns as they
/// were. True when something changed.
fn columns_menu(ui: &mut egui::Ui, cols: &[Col], st: &mut ColState) -> bool {
    let mut changed = false;
    ui.weak("Columns shown (drag a heading to move it)");
    for i in st.shown_order(cols.len()) {
        let c = &cols[i];
        let mut on = !st.is_hidden(cols, i);
        let label = if c.label.is_empty() {
            "(unnamed)"
        } else {
            c.label
        };
        if ui
            .add_enabled(!c.flex, egui::Checkbox::new(&mut on, label))
            .on_disabled_hover_text("Takes the room the others leave, so it's always shown")
            .changed()
        {
            if on {
                st.hidden.retain(|&j| j != i);
                if c.hide && !st.shown.contains(&i) {
                    st.shown.push(i);
                }
            } else {
                st.shown.retain(|&j| j != i);
                if !st.hidden.contains(&i) {
                    st.hidden.push(i);
                }
                // A list sorted by a column no longer shown keeps that sort.
            }
            changed = true;
        }
    }
    ui.separator();
    if ui
        .button("Columns as they were")
        .on_hover_text("The list's own columns, order and widths (the sort stays)")
        .clicked()
    {
        st.widths.clear();
        st.order.clear();
        st.hidden.clear();
        st.shown.clear();
        changed = true;
        ui.close();
    }
    changed
}

/// A busy spinner that redraws the window a few times a second, not every frame.
#[derive(Default)]
pub struct Spinner {
    size: Option<f32>,
}

impl Spinner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn paint_at(&self, ui: &Ui, rect: Rect) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        ui.ctx().request_repaint_after(STEP);
        let color = ui.visuals().strong_text_color();
        let radius = (rect.height().min(rect.width()) * 0.5) - 2.0;
        let n_points = (radius.round() as u32).clamp(8, 128);
        // The time in whole steps, so every frame drawn in between shows the same picture.
        let step = STEP.as_secs_f64();
        let time = (ui.input(|i| i.time) / step).floor() * step;
        let start_angle = time * std::f64::consts::TAU;
        let end_angle = start_angle + 240f64.to_radians() * time.sin();
        let points: Vec<Pos2> = (0..n_points)
            .map(|i| {
                let angle = lerp(start_angle..=end_angle, i as f64 / n_points as f64);
                let (sin, cos) = angle.sin_cos();
                rect.center() + radius * egui::vec2(cos as f32, sin as f32)
            })
            .collect();
        ui.painter()
            .add(Shape::line(points, Stroke::new(3.0, color)));
    }
}

impl Widget for Spinner {
    fn ui(self, ui: &mut Ui) -> Response {
        let size = self
            .size
            .unwrap_or_else(|| ui.style().spacing.interact_size.y);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
        self.paint_at(ui, rect);
        response
    }
}

/// The value beside its name in a panel's two-column table of facts: wraps in the width
/// left. A label put straight into a grid never does, and a long one widens the whole panel.
pub fn fact(ui: &mut Ui, text: impl Into<egui::WidgetText>) -> Response {
    ui.add(egui::Label::new(text).wrap())
}

/// `fact` for a link: a click opens it in the browser.
pub fn fact_link(ui: &mut Ui, url: &str) {
    let text = egui::RichText::new(url).small();
    let text = text.color(ui.visuals().hyperlink_color);
    let label = egui::Label::new(text).wrap().sense(Sense::click());
    let resp = ui.add(label).on_hover_text("Opens in the browser");
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// A row of a side panel's list: a name to pick, cut to the panel's width (a longer one
/// would widen the panel) and whole on hover, with a ✖ at the right when `cross` says what
/// it does. Whether the name and the ✖ were clicked.
pub fn named_row(
    ui: &mut Ui,
    active: bool,
    name: &str,
    tip: &str,
    cross: Option<&str>,
) -> (bool, bool) {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    let from_right = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(size, from_right, |ui| {
        let remove = cross.is_some_and(|tip| ui.small_button("✖").on_hover_text(tip).clicked());
        let pick = ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let room = ui.available_width();
            let resp = ui.add(egui::Button::selectable(active, name).truncate());
            let whole = [name, tip].join("\n");
            let tip = if resp.rect.width() + 1.0 < room {
                tip
            } else {
                whole.trim_end()
            };
            if tip.is_empty() {
                return resp.clicked();
            }
            resp.on_hover_text(tip).clicked()
        });
        (pick.inner, remove)
    })
    .inner
}

/// How many a button acts on, after its label: nothing for one (or none), " (3)" for more.
pub fn count(n: usize) -> String {
    if n > 1 {
        format!(" ({n})")
    } else {
        String::new()
    }
}

/// "1 gallery", "3 galleries".
pub fn galleries(n: usize) -> String {
    format!("{n} galler{}", if n == 1 { "y" } else { "ies" })
}

/// `ui.spinner()`, the slow kind.
pub fn spinner(ui: &mut Ui) -> Response {
    ui.add(Spinner::new())
}

/// Show the Markdown the benchmarks write: headings, tables, bullets and plain lines
/// (the subset they use, not Markdown at large). In tables, PASS is green and FAIL red.
pub fn markdown(ui: &mut Ui, id: &str, text: &str) {
    let plain = |s: &str| s.replace("**", "").replace('`', "");
    let verdict = |ui: &Ui, s: &str| -> egui::RichText {
        let t = egui::RichText::new(s);
        if s.split_whitespace().any(|w| w == "FAIL") {
            t.color(egui::Color32::from_rgb(240, 110, 95)).strong()
        } else if s.split_whitespace().any(|w| w == "PASS") {
            t.color(egui::Color32::from_rgb(110, 200, 120))
        } else {
            t.color(ui.visuals().text_color())
        }
    };
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    let mut tables = 0;
    while i < lines.len() {
        let line = lines[i].trim_end();
        if line.trim_start().starts_with('|') {
            // One table: every following line that starts with |.
            let mut rows: Vec<Vec<String>> = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                let cells: Vec<String> = lines[i]
                    .trim()
                    .trim_matches('|')
                    .split('|')
                    .map(|c| plain(c.trim()))
                    .collect();
                // The --- row under the header.
                if !cells
                    .iter()
                    .all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':'))
                {
                    rows.push(cells);
                }
                i += 1;
            }
            tables += 1;
            ui.add_space(2.0);
            egui::Grid::new((id, tables))
                .striped(true)
                .spacing([18.0, 3.0])
                .show(ui, |ui| {
                    for (r, row) in rows.iter().enumerate() {
                        for cell in row {
                            if r == 0 {
                                ui.label(
                                    egui::RichText::new(cell).color(ui.visuals().weak_text_color()),
                                );
                            } else {
                                ui.label(verdict(ui, cell));
                            }
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(4.0);
            continue;
        }
        if let Some(h) = line.strip_prefix("## ") {
            ui.heading(plain(h));
        } else if let Some(h) = line.strip_prefix("### ") {
            ui.add_space(4.0);
            ui.strong(plain(h));
        } else if let Some(b) = line.trim_start().strip_prefix("- ") {
            let indent = (line.len() - line.trim_start().len()) as f32 * 6.0;
            ui.horizontal_wrapped(|ui| {
                ui.add_space(indent);
                ui.label("•");
                ui.label(verdict(ui, &plain(b)));
            });
        } else if line.trim().is_empty() {
            ui.add_space(4.0);
        } else {
            ui.label(plain(line));
        }
        i += 1;
    }
}

/// Picking rows of a list: a click picks one, Ctrl+click adds or drops one, Shift+click
/// picks the range from the last plain or Ctrl click; a right-click on a row not picked
/// picks it alone (so the menu acts on it). `keys` are the rows in their shown order.
pub fn pick_rows<K: Clone + Eq + std::hash::Hash>(
    ui: &Ui,
    resp: &Response,
    picked: &mut std::collections::HashSet<K>,
    anchor: &mut Option<K>,
    keys: &[K],
    at: usize,
) {
    let key = &keys[at];
    if resp.secondary_clicked() && !picked.contains(key) {
        picked.clear();
        picked.insert(key.clone());
        *anchor = Some(key.clone());
        return;
    }
    if !resp.clicked() {
        return;
    }
    let m = ui.input(|i| i.modifiers);
    if m.command {
        if !picked.remove(key) {
            picked.insert(key.clone());
        }
        *anchor = Some(key.clone());
    } else if m.shift {
        let from = anchor
            .as_ref()
            .and_then(|a| keys.iter().position(|k| k == a))
            .unwrap_or(at);
        let (lo, hi) = (from.min(at), from.max(at));
        *picked = keys[lo..=hi].iter().cloned().collect();
    } else {
        picked.clear();
        picked.insert(key.clone());
        *anchor = Some(key.clone());
    }
}

/// For a list with `pick_rows` and a row its keys act on, `at`: with `moved` (by ↑ ↓) the
/// pick goes along to it, and one left on another row is dropped. Two rows lit would look
/// like two picked, and the next Ctrl+click would add to the one left behind.
pub fn pick_follows<K: Clone + Eq + std::hash::Hash>(
    picked: &mut std::collections::HashSet<K>,
    anchor: &mut Option<K>,
    at: &K,
    moved: bool,
) {
    if moved || (picked.len() == 1 && !picked.contains(at)) {
        picked.clear();
    }
    if moved {
        picked.insert(at.clone());
        *anchor = Some(at.clone());
    }
}

/// Whether such a list's row is lit: the ones picked when there are several, else only the
/// one its keys act on (`current`).
/// `count` is how many are picked, `picked` whether this row is one of them.
pub fn row_lit(count: usize, picked: bool, current: bool) -> bool {
    if count > 1 {
        picked
    } else {
        current
    }
}

/// What a picked row or tile is filled with: the same in every list and view.
pub fn picked_fill(visuals: &egui::Visuals) -> egui::Color32 {
    visuals.selection.bg_fill.gamma_multiply(0.6)
}

/// The dim gray of a row's lesser text, lighter on `picked_fill`, where it is hard to read.
pub fn weak_on(visuals: &egui::Visuals, lit: bool) -> egui::Color32 {
    let weak = visuals.weak_text_color();
    if lit {
        weak.lerp_to_gamma(visuals.text_color(), 0.6)
    } else {
        weak
    }
}

/// A row's fill, before its text: picked, or gray with the mouse over it (`row_hovered`).
pub fn fill_row(ui: &Ui, rect: egui::Rect, lit: bool, hovered: bool) {
    let fill = if lit {
        picked_fill(ui.visuals())
    } else if hovered {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else {
        return;
    };
    ui.painter().rect_filled(rect, 3.0, fill);
}

fn by_keys() -> egui::Id {
    egui::Id::unique("rows-by-keys")
}

/// Each frame, before any list: whether rows are being gone through with the keys, the mouse
/// lying still (`row_hovered`).
pub fn note_row_keys(ctx: &egui::Context) {
    let (keys, mouse) = ctx.input(|i| {
        use egui::Key::{ArrowDown, ArrowUp, End, Home, PageDown, PageUp};
        let keys = [ArrowUp, ArrowDown, PageUp, PageDown, Home, End];
        let p = &i.pointer;
        let wheel = i.smooth_scroll_delta() != egui::Vec2::ZERO;
        let mouse = p.delta() != egui::Vec2::ZERO || p.any_pressed() || wheel;
        (keys.into_iter().any(|k| i.key_pressed(k)), mouse)
    });
    if keys || mouse {
        ctx.data_mut(|d| d.insert_temp(by_keys(), keys));
    }
}

/// Whether a list's row is to be lit for the mouse being over it. Not while the keys move
/// through the list: the row the mouse was left on would look like a second one picked.
pub fn row_hovered(ui: &Ui, resp: &Response) -> bool {
    resp.hovered() && !ui.data(|d| d.get_temp(by_keys()).unwrap_or(false))
}

/// The one row left picked after a click, if it is another than the one clicked (dropped
/// from two with Ctrl): the keys act on it from then on.
pub fn sole_pick<K: Eq + std::hash::Hash>(
    picked: &std::collections::HashSet<K>,
    keys: &[K],
) -> Option<usize> {
    let one = picked.iter().next().filter(|_| picked.len() == 1)?;
    keys.iter().position(|k| k == one)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_move_the_pick_so_one_row_is_lit() {
        let keys = [10, 20, 30];
        let lit = |picked: &std::collections::HashSet<i64>, at: usize| -> Vec<i64> {
            let on = |i: &usize| row_lit(picked.len(), picked.contains(&keys[*i]), *i == at);
            (0..keys.len()).filter(on).map(|i| keys[i]).collect()
        };
        // The first row clicked, then ↓.
        let (mut picked, mut anchor) = (std::collections::HashSet::from([10]), Some(10));
        assert_eq!(lit(&picked, 0), [10]);
        pick_follows(&mut picked, &mut anchor, &20, true);
        assert_eq!(lit(&picked, 1), [20]);
        assert_eq!((picked.contains(&10), anchor), (false, Some(20)));

        // Gone on some other way (the group was settled, say): the pick isn't left behind.
        pick_follows(&mut picked, &mut anchor, &30, false);
        assert!(picked.is_empty());
        assert_eq!(lit(&picked, 2), [30]);

        // Several picked: those and no other, wherever the last click was; ↓ picks one again.
        picked.extend([10, 20]);
        pick_follows(&mut picked, &mut anchor, &30, false);
        assert_eq!(lit(&picked, 2), [10, 20]);
        assert_eq!(sole_pick(&picked, &keys), None);
        pick_follows(&mut picked, &mut anchor, &30, true);
        assert_eq!(lit(&picked, 2), [30]);
        assert_eq!(sole_pick(&picked, &keys), Some(2));
    }

    #[test]
    fn columns_can_be_moved_and_hidden_but_never_the_flexible_one() {
        let cols = [
            Col {
                label: "Name",
                width: 200.0,
                flex: true,
                sort: Some(true),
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
                label: "Site",
                width: 90.0,
                flex: false,
                sort: Some(true),
                hide: false,
            },
        ];
        // Site first, Pages hidden; the name (flexible) asked hidden too, but shown.
        let st = ColState {
            order: vec![2, 0, 1],
            hidden: vec![1, 0],
            ..Default::default()
        };
        assert_eq!(ColState::parse(&st.to_setting()), st);
        let at = col_layout(&cols, &st, 1000.0);
        assert_eq!(at[2], (6.0, 90.0));
        assert_eq!(at[0], (96.0, 1000.0 - 6.0 - 90.0 - 8.0));
        assert!(!shown(&at, 1) && shown(&at, 0) && shown(&at, 2));
        // A broken order (or one for more columns) is the list's own; one saved before a
        // column was added keeps its place, the new column last.
        assert_eq!(
            ColState {
                order: vec![0, 0, 1],
                ..Default::default()
            }
            .shown_order(3),
            vec![0, 1, 2]
        );
        assert_eq!(
            ColState {
                order: vec![3, 0, 1, 2],
                ..Default::default()
            }
            .shown_order(3),
            vec![0, 1, 2]
        );
        assert_eq!(
            ColState {
                order: vec![1, 0],
                ..Default::default()
            }
            .shown_order(3),
            vec![1, 0, 2]
        );
        // Settings saved before columns could move still read.
        assert_eq!(ColState::parse("300,60,90;2,0").order, Vec::<usize>::new());
    }

    #[test]
    fn column_state_round_trips_and_the_flexible_column_takes_the_rest() {
        let st = ColState {
            widths: vec![300.0, 60.0, 90.0],
            sort: Some((1, true)),
            ..Default::default()
        };
        assert_eq!(st.to_setting(), "300,60,90;1,1");
        assert_eq!(ColState::parse(&st.to_setting()), st);
        assert_eq!(
            ColState::parse("300,60,90"),
            ColState {
                widths: vec![300.0, 60.0, 90.0],
                sort: None,
                ..Default::default()
            }
        );
        let cols = [
            Col {
                label: "Name",
                width: 200.0,
                flex: true,
                sort: Some(true),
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
                label: "Site",
                width: 90.0,
                flex: false,
                sort: Some(true),
                hide: false,
            },
        ];
        // Defaults when nothing is saved (or the saved widths are for other columns).
        let at = col_layout(&cols, &ColState::default(), 1000.0);
        assert_eq!(at[1], (6.0 + at[0].1, 60.0));
        assert_eq!(at[0].1, 1000.0 - 6.0 - 150.0 - 8.0);
        // Saved widths: the fixed ones as saved, the flexible one fills the row.
        let at = col_layout(
            &cols,
            &ColState {
                widths: vec![1.0, 100.0, 120.0],
                sort: None,
                ..Default::default()
            },
            1000.0,
        );
        assert_eq!((at[1].1, at[2].1), (100.0, 120.0));
        assert_eq!(at[0].1, 1000.0 - 6.0 - 220.0 - 8.0);
    }

    #[test]
    fn a_column_hidden_at_first_shows_when_asked_and_saved_widths_survive_a_new_column() {
        let cols = [
            Col {
                label: "Name",
                width: 200.0,
                flex: true,
                sort: Some(true),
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
                label: "Model",
                width: 90.0,
                flex: false,
                sort: Some(true),
                hide: true,
            },
        ];
        // Saved for the two columns before Model was added: their widths kept, Model hidden.
        let mut st = ColState::parse("200,75");
        let at = col_layout(&cols, &st, 1000.0);
        assert_eq!(at[1].1, 75.0);
        assert!(!shown(&at, 2));
        // Shown from the menu: kept so.
        st.shown.push(2);
        assert_eq!(ColState::parse(&st.to_setting()), st);
        assert!(shown(&col_layout(&cols, &st, 1000.0), 2));
    }
}
