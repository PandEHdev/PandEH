//! List-style library views (Minimal, Minimal+, Compact, Extended) and the
//! tag highlight menu. Titles are never truncated: rows grow to fit them.

use crate::App;
use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind};
use pandeh_core::meta::TitleParts;
use pandeh_core::query::ListRow;
use pandeh_core::styles::{self, Effective, Style, Tagset};
use pandeh_core::tags::Tag;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum ListStyle {
    #[default]
    Thumbnail,
    Extended,
    Compact,
    MinimalPlus,
    Minimal,
}

impl ListStyle {
    pub const ALL: [ListStyle; 5] = [
        ListStyle::Minimal,
        ListStyle::MinimalPlus,
        ListStyle::Compact,
        ListStyle::Extended,
        ListStyle::Thumbnail,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ListStyle::Thumbnail => "Thumbnail",
            ListStyle::Extended => "Extended",
            ListStyle::Compact => "Compact",
            ListStyle::MinimalPlus => "Minimal+",
            ListStyle::Minimal => "Minimal",
        }
    }

    pub fn from_label(s: &str) -> ListStyle {
        ListStyle::ALL
            .into_iter()
            .find(|v| v.label() == s)
            .unwrap_or_default()
    }
}

/// Row positions for the current list, recomputed only when the list, the
/// style or the title column width changes.
#[derive(Default)]
pub struct Layout {
    key: (u64, usize, u32, ListStyle),
    /// Top of each row, plus the total height as the last entry.
    offsets: Vec<f32>,
}

const DATE_W: f32 = 104.0;
const RIGHT_W: f32 = 190.0;
const COVER_W: f32 = 150.0;
const EXT_H: f32 = 226.0;
const CHIP_H: f32 = 18.0;

fn title_font(style: ListStyle) -> (f32, f32) {
    // (font size, line height)
    match style {
        ListStyle::Compact | ListStyle::Extended => (16.0, 21.0),
        _ => (14.0, 18.5),
    }
}

fn row_height(style: ListStyle, row: &ListRow, title_w: f32) -> f32 {
    let (font, line) = title_font(style);
    // A little slack: the width is an estimate, and a clipped title is worse than a blank line.
    let lines = ((row.em * font * 1.08) / title_w.max(50.0)).ceil().max(1.0);
    match style {
        ListStyle::Minimal => lines * line + 8.0,
        ListStyle::MinimalPlus => {
            lines * line + 8.0 + if row.highlighted { CHIP_H + 4.0 } else { 0.0 }
        }
        ListStyle::Compact => (lines * line + CHIP_H + 16.0).max(66.0),
        _ => EXT_H,
    }
}

/// "2026-11-17", in local time (as the log and the details panel show dates; in UTC a
/// gallery added in the evening showed the next day).
pub(crate) fn date(ms: i64) -> String {
    pandeh_core::log::stamp(ms).chars().take(10).collect()
}

/// Draw the five rating stars. Returns the star (1-5) under `click`, if any.
/// The favorite heart of a row: red on favorites, gray on the row under the pointer.
/// Returns true when the click landed on it.
fn heart(
    painter: &egui::Painter,
    center: egui::Pos2,
    favorite: bool,
    hovered: bool,
    click: Option<egui::Pos2>,
) -> bool {
    if !favorite && !hovered {
        return false;
    }
    crate::organize::paint_heart(
        painter,
        center,
        13.0,
        if favorite {
            Color32::from_rgb(235, 70, 95)
        } else {
            Color32::from_gray(110)
        },
    );
    click.is_some_and(|p| p.distance(center) <= 10.0)
}

/// The playlist icon of a row, beside the heart: lit when on the playlist, gray on the row
/// under the pointer. Returns true when the click landed on it.
fn list_icon(
    painter: &egui::Painter,
    center: egui::Pos2,
    on: bool,
    hovered: bool,
    accent: Color32,
    click: Option<egui::Pos2>,
) -> bool {
    if !on && !hovered {
        return false;
    }
    crate::playlist::paint_icon(
        painter,
        center,
        12.0,
        if on { accent } else { Color32::from_gray(110) },
    );
    click.is_some_and(|p| p.distance(center) <= 10.0)
}

/// Five stars from `left_center`: your rating in half stars, colored by band as E-Hentai
/// does (red, green, blue), or the site's average in yellow when you have none. Returns the
/// rating a click on them gives (a star's left half is the half star).
pub(crate) fn stars(
    painter: &egui::Painter,
    left_center: egui::Pos2,
    rating: f64,
    site: f64,
    size: f32,
    click: Option<egui::Pos2>,
) -> Option<f64> {
    let hit = click.and_then(|p| {
        let n = ((p.x - left_center.x) / (size + 2.0)).floor();
        let ok = (p.y - left_center.y).abs() <= size * 0.75
            && (0.0..5.0).contains(&n)
            && p.x >= left_center.x;
        ok.then(|| {
            crate::organize::star_value(n as usize, left_center.x + n * (size + 2.0), size, p.x)
        })
    });
    let (shown, color) = if rating > 0.0 {
        (rating, crate::organize::rating_color(rating))
    } else {
        (
            pandeh_core::tags::half_star(site),
            crate::organize::SITE_STARS,
        )
    };
    for n in 0..5 {
        let c = left_center + egui::vec2(size * 0.5 + n as f32 * (size + 2.0), 0.0);
        let fill = (shown - n as f64).clamp(0.0, 1.0) as f32;
        crate::organize::paint_star_part(
            painter,
            c,
            size * 0.5,
            color,
            Color32::from_gray(90),
            fill,
        );
    }
    hit
}

/// Tag text with its namespace, as tags are written everywhere else: `language:english`.
fn chip_text(t: &Tag) -> String {
    t.label()
}

/// Draw one tag chip at `pos`; returns its width, or `None` (nothing drawn) if it would pass `max_x`.
fn chip(
    painter: &egui::Painter,
    pos: egui::Pos2,
    text: &str,
    style: Option<Effective>,
    max_x: f32,
) -> Option<f32> {
    let color = style.and_then(|s| s.color);
    // Flagged tags look as on E-Hentai: dark or light text by brightness, and a
    // radial gradient between the color and a shade 32 steps darker.
    let rgb = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let look = color.map(styles::chip_colors);
    let fg = look.map_or(Color32::from_gray(215), |l| rgb(l.0));
    let galley = painter.layout_no_wrap(text.to_string(), crate::widgets::font(12.0), fg);
    let w = galley.size().x + 12.0;
    if pos.x + w > max_x {
        return None;
    }
    let rect = Rect::from_min_size(pos, egui::vec2(w, CHIP_H));
    match look {
        Some((_, border, center, edge)) => {
            painter.add(radial_rounded(rect, 5.0, rgb(center), rgb(edge)));
            painter.rect_stroke(rect, 5.0, Stroke::new(1.0, rgb(border)), StrokeKind::Inside);
        }
        None => {
            painter.rect_filled(rect, 5.0, Color32::from_gray(52));
            painter.rect_stroke(
                rect,
                5.0,
                Stroke::new(1.0, Color32::from_gray(105)),
                StrokeKind::Inside,
            );
        }
    }
    painter.galley(
        pos + egui::vec2(6.0, (CHIP_H - galley.size().y) / 2.0),
        galley,
        fg,
    );
    Some(w)
}

/// A rounded rectangle filled with a radial gradient: `center` in the middle
/// fading to `edge` at the rim (a fan of triangles from the middle).
fn radial_rounded(rect: Rect, radius: f32, center: Color32, edge: Color32) -> egui::Shape {
    let r = radius.min(rect.height() / 2.0).min(rect.width() / 2.0);
    let mut rim: Vec<egui::Pos2> = Vec::new();
    // Corners clockwise from the top left, each a quarter circle of a few points.
    for (cx, cy, start) in [
        (rect.min.x + r, rect.min.y + r, 180.0_f32),
        (rect.max.x - r, rect.min.y + r, 270.0),
        (rect.max.x - r, rect.max.y - r, 0.0),
        (rect.min.x + r, rect.max.y - r, 90.0),
    ] {
        for k in 0..=4 {
            let a = (start + k as f32 * 22.5).to_radians();
            rim.push(egui::pos2(cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), center);
    for p in &rim {
        mesh.colored_vertex(*p, edge);
    }
    let n = rim.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    egui::Shape::mesh(mesh)
}

impl App {
    /// A gallery's tags, highlighted ones first (heaviest first), cached.
    pub fn gallery_tags(&mut self, gid: i64) -> Arc<Vec<Tag>> {
        if let Some(t) = self.gtags.get(&gid) {
            return t.clone();
        }
        let mut list = pandeh_core::tags::for_gallery(&self.conn, gid).unwrap_or_default();
        // By weight, as on E-Hentai: flagged tags above unflagged ones of the same
        // weight (0), negative weights below them.
        let key = |t: &Tag| {
            self.styles
                .get(&t.id)
                .map_or((0, false), |s| (s.weight, true))
        };
        list.sort_by_key(|t| std::cmp::Reverse(key(t)));
        if self.gtags.len() > 3000 {
            self.gtags.clear();
        }
        let list = Arc::new(list);
        self.gtags.insert(gid, list.clone());
        list
    }

    /// Tag highlights changed: reload them and everything drawn from them.
    pub fn styles_changed(&mut self, ctx: &egui::Context) {
        self.styles = styles::effective(&self.conn).unwrap_or_default();
        self.uncategorized_id = styles::uncategorized_id(&self.conn);
        self.gtags.clear();
        self.tagstyle.styles = None;
        self.tagstyle.sets = None;
        self.refresh_list(ctx);
    }

    pub fn set_view(&mut self, view: ListStyle) {
        self.view = view;
        self.save_setting("view", view.label().to_string());
        if let Some(sel) = self.selected {
            self.reveal = Some(sel);
        }
    }

    /// Show these name parts in titles (and sort by them, sorting by title).
    pub fn set_title_parts(&mut self, ctx: &egui::Context, parts: TitleParts) {
        if parts == self.title_parts {
            return;
        }
        self.title_parts = parts;
        self.save_setting("title_parts", parts.to_setting());
        if parts != TitleParts::NONE {
            self.title_parts_last = parts;
            self.save_setting("title_parts_last", parts.to_setting());
        }
        self.refresh_list(ctx);
    }

    /// The full-names key: between the title alone and the parts last chosen.
    pub fn toggle_title_parts(&mut self, ctx: &egui::Context) {
        // The Japanese title stays as chosen either way.
        let jp = self.title_parts.japanese;
        let parts_only = TitleParts {
            japanese: false,
            ..self.title_parts
        };
        let mut next = if parts_only == TitleParts::NONE {
            self.title_parts_last
        } else {
            TitleParts::NONE
        };
        next.japanese = jp;
        self.set_title_parts(ctx, next);
    }
}

/// The "View" menu in the top bar.
pub fn view_menu(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    ui.menu_button(format!("View: {}", app.view.label()), |ui| {
        for v in ListStyle::ALL {
            if ui.selectable_label(app.view == v, v.label()).clicked() {
                app.set_view(v);
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Title shows (in Settings)").on_hover_text("Which parts of a gallery's name its title shows: event, circle, artist, parody, language, extras").clicked() {
            app.tools.settings_open = true;
            ui.close();
        }
        if ui.checkbox(&mut app.spec.show_hidden, "Show galleries with hidden tags").changed() {
            app.save_setting("show_hidden", (app.spec.show_hidden as u8).to_string());
            app.filters_changed(&ctx);
        }
        let n = app.tools.hidden_ids.len();
        let label = if n > 0 { format!("Show hidden galleries ({n})") } else { "Show hidden galleries".to_string() };
        if ui
            .checkbox(&mut app.spec.show_hidden_galleries, label)
            .on_hover_text("Galleries you hid (right-click → Hide), grayed out. Next and previous gallery, Random and Shuffle pass over them; internal:hidden in the search lists only them")
            .changed()
        {
            app.save_setting("show_hidden_galleries", (app.spec.show_hidden_galleries as u8).to_string());
            app.filters_changed(&ctx);
        }
        if ui
            .checkbox(&mut app.spec.show_grouped, "Show every copy of a group")
            .on_hover_text("Lists each copy of a gallery group by itself, instead of only the one that opens")
            .changed()
        {
            app.save_setting("show_grouped", (app.spec.show_grouped as u8).to_string());
            app.filters_changed(&ctx);
        }
    });
}

/// The list views. `Thumbnail` is the cover grid and is drawn elsewhere.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let style = app.view;
    let ctx = ui.ctx().clone();
    let avail_w = ui.available_width();
    let extended = style == ListStyle::Extended;
    // Minimal and Minimal+ put stars, pages and the new-version marker on one line: more room.
    let (left_w, right_w) = if extended {
        (COVER_W + 160.0, 0.0)
    } else if style == ListStyle::Compact {
        (DATE_W, RIGHT_W)
    } else {
        (DATE_W, RIGHT_W + 80.0)
    };
    let title_w = (avail_w - left_w - right_w - 34.0).max(120.0);

    // Row positions, and where they were as last drawn.
    let mut before: Option<Vec<f32>> = None;
    let key = (app.rows_version, app.rows.len(), title_w as u32, style);
    if app.list_layout.key != key || app.list_layout.offsets.len() != app.rows.len() + 1 {
        let mut y = 0.0;
        let mut offsets = Vec::with_capacity(app.rows.len() + 1);
        for row in &app.rows {
            offsets.push(y);
            y += row_height(style, row, title_w);
        }
        offsets.push(y);
        let old = std::mem::replace(&mut app.list_layout, Layout { key, offsets });
        before = Some(old.offsets);
    }
    let content_h = *app.list_layout.offsets.last().unwrap_or(&0.0);

    // Header.
    if !extended {
        ui.horizontal(|ui| {
            let compact = style == ListStyle::Compact;
            ui.add_sized(
                [DATE_W, 16.0],
                egui::Label::new(
                    egui::RichText::new(if compact { "Added · rating" } else { "Added" }).strong(),
                ),
            );
            ui.add_sized(
                [title_w, 16.0],
                egui::Label::new(egui::RichText::new("Title").strong()).halign(egui::Align::LEFT),
            );
            ui.label(
                egui::RichText::new(if compact { "Pages" } else { "Rating · pages" }).strong(),
            );
        });
    }

    crate::library::keyboard(app, ui, 1);
    let viewport_h = ui.available_height();
    let rows_at = std::mem::take(&mut app.list_layout.offsets);
    let place = |offsets: &[f32], i: usize| Some((*offsets.get(i)?, *offsets.get(i + 1)?));
    app.scroll_to_place(&ctx, |i| place(&rows_at, i));
    crate::library::keep_in_sight(
        app,
        |i| place(before.as_deref().unwrap_or(&rows_at), i),
        |i| place(&rows_at, i),
    );
    app.list_layout.offsets = rows_at;
    let mut area = egui::ScrollArea::vertical()
        .id_salt("list")
        .auto_shrink([false, false]);
    if let Some(y) = app.scroll_to.take() {
        area = area.vertical_scroll_offset(y.clamp(0.0, (content_h - viewport_h).max(0.0)));
    }
    let reveal = app.reveal.take();
    let mut open: Option<usize> = None;
    area.show_viewport(ui, |ui, viewport| {
        let origin = ui.max_rect().min;
        ui.set_height(content_h);
        ui.set_width(avail_w);
        app.list_seen = (viewport.min.y, viewport.max.y);
        let offsets = std::mem::take(&mut app.list_layout.offsets);
        let n = app.ids.len().min(offsets.len().saturating_sub(1));
        if let Some(sel) = reveal.filter(|s| *s < n) {
            let (top, bottom) = (offsets[sel], offsets[sel + 1]);
            if std::mem::take(&mut app.reveal_center)
                && (top < viewport.min.y || bottom > viewport.max.y)
            {
                // Out of view (back from the reader, or a gallery it moved on to): to the middle.
                app.scroll_to = Some(((top + bottom) / 2.0 - viewport.height() / 2.0).max(0.0));
                ctx.request_repaint();
            } else if top < viewport.min.y {
                app.scroll_to = Some(top);
                ctx.request_repaint();
            } else if bottom > viewport.max.y {
                app.scroll_to = Some(bottom - viewport.height());
                ctx.request_repaint();
            }
        }
        let first = offsets[..n]
            .partition_point(|&y| y <= viewport.min.y)
            .saturating_sub(1);
        let y = viewport.min.y;
        app.place.at = (first < n && y > 0.0).then(|| {
            let (top, bottom) = (offsets[first], offsets[first + 1]);
            let into = (y - top) / (bottom - top).max(1.0);
            (app.ids[first], into.clamp(0.0, 1.0))
        });
        let mut idx = first;
        while idx < n && offsets[idx] < viewport.max.y {
            let rect = Rect::from_min_size(
                origin + egui::vec2(0.0, offsets[idx]),
                egui::vec2(avail_w - 14.0, offsets[idx + 1] - offsets[idx]),
            );
            let (clicked, double) = row(app, ui, rect, idx, style, left_w, title_w);
            if clicked {
                let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                app.click_select(idx, ctrl, shift);
            }
            if double {
                open = Some(idx);
            }
            idx += 1;
        }
        app.list_layout.offsets = offsets;
    });
    if let Some(idx) = open {
        app.open_gallery(idx);
    }
}

/// Paint one row. Returns (clicked, double-clicked).
fn row(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    idx: usize,
    style: ListStyle,
    left_w: f32,
    title_w: f32,
) -> (bool, bool) {
    let gid = app.ids[idx];
    let Some(card) = app.card(gid) else {
        return (false, false);
    };
    let g = &card.g;
    let resp = ui.interact(rect, egui::Id::unique(("row", gid)), Sense::click());
    // A click on a star sets the rating instead of selecting the row.
    let click_pos = if resp.clicked() {
        resp.interact_pointer_pos()
    } else {
        None
    };
    let mut rate: Option<f64> = None;
    let fav;
    let listed;
    let hovered = resp.hovered();
    let mut painter = ui.painter_at(rect);
    let visuals = ui.visuals().clone();
    let accent = visuals.selection.stroke.color;
    let selected = app.selected == Some(idx);
    let in_multi = app.multi.contains(&gid);
    // With several selected, the current one has only its outline unless it is one of them.
    let fill = if in_multi || (selected && app.multi.is_empty()) {
        crate::widgets::picked_fill(&visuals)
    } else if crate::widgets::row_hovered(ui, &resp) {
        Color32::from_gray(46)
    } else if idx.is_multiple_of(2) {
        Color32::from_gray(33)
    } else {
        Color32::from_gray(38)
    };
    painter.rect_filled(rect, 0.0, fill);
    if selected {
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, visuals.selection.stroke.color),
            StrokeKind::Inside,
        );
    }
    // Hidden, and shown all the same: grayed out, as a file manager does.
    let hidden = app.tools.hidden_ids.contains(&gid);
    if hidden {
        painter.set_opacity(crate::tools::HIDDEN_OPACITY);
    }
    let text = if selected || in_multi {
        visuals.strong_text_color()
    } else {
        visuals.text_color()
    };
    let weak = visuals.weak_text_color();
    let (font, _) = title_font(style);
    let title = app.shown_title(g);
    let tags = if style == ListStyle::Minimal {
        Arc::new(Vec::new())
    } else {
        app.gallery_tags(gid)
    };
    let queued = app.tools.queued_ids.contains(&gid);
    let pad = 6.0;
    // Folder or archive, drawn just after the page count.
    let archive = g.kind != pandeh_core::scan::KIND_FOLDER;
    let marks = app.marks(&card);
    // Where the markers went, to click on: each, or one pill standing for them all (the
    // first that comes from a Dupe Checker list then goes).
    let mark_spots: std::cell::RefCell<Vec<(crate::organize::Mark, Rect)>> = Default::default();
    // Returns the version marker's spot, and where it went if one was drawn (the delete flag goes
    // beside or under it).
    let kind_icon = |at: Rect| -> (egui::Pos2, Option<Rect>) {
        crate::organize::paint_kind(
            &painter,
            egui::pos2(at.max.x + 10.0, at.center().y),
            12.0,
            archive,
            weak,
            fill.to_opaque(),
        );
        // The site has a newer version: just after the icon (Extended centers it on a line of its own).
        if style == ListStyle::Extended {
            return (at.center(), None);
        }
        let at = egui::pos2(at.max.x + 21.0, at.center().y);
        // One marker, or a count of them: the details panel's cover shows each.
        let pill =
            crate::organize::paint_marks_summary(&painter, &marks, at, 10.0, egui::Align::Min);
        if let Some(r) = pill {
            let first = marks
                .iter()
                .find(|m| **m != crate::organize::Mark::NewVersion)
                .or(marks.first());
            mark_spots.borrow_mut().extend(first.map(|m| (*m, r)));
        }
        (at, pill)
    };

    if style == ListStyle::Extended {
        // Cover | category, date, rating, pages | title and tags by namespace.
        let cover = Rect::from_min_size(
            rect.min + egui::vec2(4.0, 4.0),
            egui::vec2(COVER_W, rect.height() - 8.0),
        );
        let id = (gid, g.cover_page);
        match app.tex.get(&id, app.frame) {
            Some((tex, size)) => {
                let scale = (cover.width() / size.x).min(cover.height() / size.y);
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                painter.image(
                    tex,
                    Rect::from_center_size(cover.center(), size * scale),
                    uv,
                    Color32::WHITE,
                );
            }
            None => {
                painter.rect_filled(cover, 3.0, Color32::from_gray(24));
                if !app.failed.contains(&id) {
                    if let Some(req) = app.cover_request(&card, idx as u32) {
                        app.thumbs.request(req);
                    }
                }
            }
        }
        let mx = cover.max.x + 10.0;
        let mid = mx + 70.0;
        let mut y = rect.min.y + 10.0;
        {
            // The category in E-Hentai's colors; galleries without one (other sites) are "uncategorized".
            let tag = tags.iter().find(|t| t.namespace == "category");
            let name = tag.map_or(styles::UNCATEGORIZED, |t| t.name.as_str());
            // A color given to the category in a tagset wins over the usual one.
            let id = tag.map(|t| t.id).or(app.uncategorized_id);
            let c = id
                .and_then(|id| app.styles.get(&id))
                .and_then(|e| e.color)
                .unwrap_or_else(|| styles::category_color(name));
            let r = Rect::from_min_size(egui::pos2(mx, y), egui::vec2(140.0, 26.0));
            painter.rect_filled(r, 3.0, Color32::from_rgb(c[0], c[1], c[2]));
            painter.text(
                r.center(),
                Align2::CENTER_CENTER,
                name,
                crate::widgets::font(13.0),
                Color32::WHITE,
            );
            y += 36.0;
        }
        painter.text(
            egui::pos2(mid, y),
            Align2::CENTER_TOP,
            date(g.added_at),
            crate::widgets::font(13.0),
            text,
        );
        y += 24.0;
        rate = rate.or(stars(
            &painter,
            egui::pos2(mid - 45.0, y + 7.0),
            g.rating,
            g.site_rating,
            16.0,
            click_pos,
        ));
        y += 26.0;
        let _ = kind_icon(painter.text(
            egui::pos2(mid, y),
            Align2::CENTER_TOP,
            format!("{} pages", g.page_count),
            crate::widgets::font(13.0),
            text,
        ));
        y += 22.0;
        let each = crate::organize::paint_marks_each(
            &painter,
            &marks,
            egui::pos2(mid, y + 7.0),
            10.5,
            egui::Align::Center,
            true,
        );
        if let Some(r) = each.iter().map(|(_, r)| *r).reduce(|a, b| a.union(b)) {
            y = r.max.y + 6.0;
        }
        mark_spots.borrow_mut().extend(each);
        let state = if g.finished {
            "finished".to_string()
        } else if g.last_read_at.is_some() {
            format!("page {}", g.last_page + 1)
        } else {
            "unread".to_string()
        };
        painter.text(
            egui::pos2(mid, y),
            Align2::CENTER_TOP,
            state,
            crate::widgets::font(12.0),
            weak,
        );
        if g.read_count > 1 {
            y += 16.0;
            painter.text(
                egui::pos2(mid, y),
                Align2::CENTER_TOP,
                format!("read {} times", g.read_count),
                crate::widgets::font(12.0),
                weak,
            );
        }
        // The heart and the playlist icon side by side, centered in the column together
        // (one shown alone is centered itself).
        let on_list = app.playlist.contains(gid);
        let both = (g.favorite || hovered) && (on_list || hovered);
        let off = if both { 10.0 } else { 0.0 };
        fav = heart(
            &painter,
            egui::pos2(mid - off, y + 30.0),
            g.favorite,
            hovered,
            click_pos,
        );
        listed = list_icon(
            &painter,
            egui::pos2(mid + off, y + 30.0),
            on_list,
            hovered,
            accent,
            click_pos,
        );

        let tx = rect.min.x + left_w + 10.0;
        let galley = painter.layout(title, crate::widgets::font(font), text, title_w);
        let mut ty = rect.min.y + 8.0 + galley.size().y + 8.0;
        painter.galley(egui::pos2(tx, rect.min.y + 8.0), galley, text);
        // One line per namespace, in the order the tags come (highlighted first).
        let mut order: Vec<&str> = Vec::new();
        for t in tags.iter().filter(|t| t.namespace != "category") {
            if !order.contains(&t.namespace.as_str()) {
                order.push(&t.namespace);
            }
        }
        for ns in order {
            if ty + CHIP_H > rect.max.y - 4.0 {
                break;
            }
            let label = if ns.is_empty() {
                "tags:".to_string()
            } else {
                format!("{ns}:")
            };
            painter.text(
                egui::pos2(tx + 76.0, ty + CHIP_H / 2.0),
                Align2::RIGHT_CENTER,
                label,
                crate::widgets::font(13.0),
                weak,
            );
            let mut x = tx + 84.0;
            for t in tags.iter().filter(|t| t.namespace == ns) {
                match chip(
                    &painter,
                    egui::pos2(x, ty),
                    &t.name,
                    app.styles.get(&t.id).copied(),
                    rect.max.x - 8.0,
                ) {
                    Some(w) => x += w + 5.0,
                    None => break,
                }
            }
            ty += CHIP_H + 6.0;
        }
        if queued {
            chip(
                &painter,
                egui::pos2(mx, rect.max.y - 26.0),
                "delete",
                Some(Effective {
                    color: Some([170, 40, 40]),
                    weight: 0,
                    hidden: false,
                }),
                rect.max.x,
            );
        }
        app.gallery_menu(&resp, idx);
        let on_mark = resp.hover_pos().and_then(|p| {
            mark_spots
                .borrow()
                .iter()
                .find(|(_, r)| r.contains(p))
                .map(|(m, _)| *m)
        });
        let resp = match on_mark {
            Some(m) => resp.on_hover_text(m.hint()),
            None if hidden => resp.on_hover_text(format!("{}\nHidden", g.folder_name)),
            None => resp.on_hover_text(&g.folder_name),
        };
        if let Some(m) = on_mark.filter(|_| resp.clicked()) {
            if app.open_mark(m, gid) {
                return (false, false);
            }
        }
        if fav {
            app.toggle_favorite(gid);
            return (false, false);
        }
        if listed {
            app.playlist_toggle(gid);
            return (false, false);
        }
        if let Some(n) = rate {
            app.set_rating(gid, if n == g.rating { 0.0 } else { n });
            return (false, false);
        }
        return (resp.clicked(), resp.double_clicked());
    }

    // Minimal, Minimal+, Compact: date | title (+ tags) | rating, pages.
    let x_title = rect.min.x + left_w + 10.0;
    let x_right = x_title + title_w + 12.0;
    let compact = style == ListStyle::Compact;
    painter.text(
        egui::pos2(rect.min.x + pad, rect.min.y + 5.0),
        Align2::LEFT_TOP,
        date(g.added_at),
        crate::widgets::font(12.5),
        text,
    );
    fav = heart(
        &painter,
        egui::pos2(rect.min.x + left_w - 5.0, rect.min.y + 12.0),
        g.favorite,
        hovered,
        click_pos,
    );
    listed = list_icon(
        &painter,
        egui::pos2(rect.min.x + left_w - 25.0, rect.min.y + 12.0),
        app.playlist.contains(gid),
        hovered,
        accent,
        click_pos,
    );
    let marker;
    if compact {
        rate = rate.or(stars(
            &painter,
            egui::pos2(rect.min.x + pad, rect.min.y + 34.0),
            g.rating,
            g.site_rating,
            14.0,
            click_pos,
        ));
        marker = kind_icon(painter.text(
            egui::pos2(x_right + 60.0, rect.min.y + 8.0),
            Align2::CENTER_TOP,
            format!("{} pages", g.page_count),
            crate::widgets::font(12.5),
            text,
        ));
        let state = if g.finished {
            "finished".to_string()
        } else if g.last_read_at.is_some() {
            format!("page {}", g.last_page + 1)
        } else {
            "unread".to_string()
        };
        painter.text(
            egui::pos2(x_right + 60.0, rect.min.y + 28.0),
            Align2::CENTER_TOP,
            state,
            crate::widgets::font(12.0),
            weak,
        );
    } else {
        rate = rate.or(stars(
            &painter,
            egui::pos2(x_right, rect.min.y + 13.0),
            g.rating,
            g.site_rating,
            15.0,
            click_pos,
        ));
        marker = kind_icon(painter.text(
            egui::pos2(x_right + 96.0, rect.min.y + 5.0),
            Align2::LEFT_TOP,
            format!("{}p", g.page_count),
            crate::widgets::font(12.5),
            weak,
        ));
    }
    let galley = painter.layout(title, crate::widgets::font(font), text, title_w);
    let title_h = galley.size().y;
    painter.galley(egui::pos2(x_title, rect.min.y + 4.0), galley, text);
    if style != ListStyle::Minimal {
        // Minimal+ shows only highlighted tags; Compact shows all, highlighted first.
        let y = if compact {
            rect.max.y - CHIP_H - 6.0
        } else {
            rect.min.y + 4.0 + title_h + 3.0
        };
        let mut x = x_title;
        let max_x = x_title + title_w;
        let shown: Vec<&Tag> = tags
            .iter()
            .filter(|t| compact || app.styles.contains_key(&t.id))
            .collect();
        for (i, t) in shown.iter().enumerate() {
            let style = app.styles.get(&t.id).copied().or_else(|| {
                (t.namespace == "category").then(|| Effective {
                    color: Some(styles::category_color(&t.name)),
                    weight: 0,
                    hidden: false,
                })
            });
            if !compact && style.is_none() {
                continue;
            }
            match chip(
                &painter,
                egui::pos2(x, y),
                &chip_text(t),
                style,
                max_x - 34.0,
            ) {
                Some(w) => x += w + 5.0,
                None => {
                    painter.text(
                        egui::pos2(x + 2.0, y + CHIP_H / 2.0),
                        Align2::LEFT_CENTER,
                        format!("+{}", shown.len() - i),
                        crate::widgets::font(12.0),
                        weak,
                    );
                    break;
                }
            }
        }
    }
    if queued {
        // Right-hand column, clear of the date and the rating; with a version marker, under it
        // (Compact) or just after it (one line), so the two never overlap.
        let (spot, marker) = marker;
        let at = match (compact, marker) {
            (true, Some(m)) => egui::pos2(m.min.x, m.max.y + 3.0),
            (true, None) => egui::pos2(spot.x, spot.y + 10.5),
            // A column of its own, just past the widest marker, so the flags line up row to row.
            (false, _) => {
                let widest = painter
                    .layout_no_wrap(
                        "new version".into(),
                        crate::widgets::font(10.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                    + 10.0;
                egui::pos2(
                    marker
                        .map_or(0.0, |m| m.max.x + 5.0)
                        .max(spot.x + widest + 5.0),
                    rect.min.y + 3.0,
                )
            }
        };
        chip(
            &painter,
            at,
            "delete",
            Some(Effective {
                color: Some([170, 40, 40]),
                weight: 0,
                hidden: false,
            }),
            rect.max.x,
        );
    }
    app.gallery_menu(&resp, idx);
    // These rows have no cover of their own: show it beside the pointer.
    let cover_id = (gid, g.cover_page);
    let cover = app.tex.get(&cover_id, app.frame);
    if cover.is_none() && resp.hovered() && !app.failed.contains(&cover_id) {
        if let Some(req) = app.cover_request(&card, 0) {
            app.thumbs.request(req);
        }
    }
    // Over a marker: where a click on it goes, instead of the cover; clicked, it goes there.
    let on_mark = resp.hover_pos().and_then(|p| {
        mark_spots
            .borrow()
            .iter()
            .find(|(_, r)| r.contains(p))
            .map(|(m, _)| *m)
    });
    let resp = match on_mark {
        Some(m) => resp.on_hover_text(m.hint()),
        None => resp.on_hover_ui_at_pointer(|ui| {
            if let Some((tex, size)) = cover {
                let scale = (260.0 / size.y).min(1.0);
                ui.image(egui::load::SizedTexture::new(tex, size * scale));
            }
            ui.set_max_width(320.0);
            ui.label(&g.folder_name);
            if hidden {
                ui.weak("Hidden");
            }
        }),
    };
    if let Some(m) = on_mark.filter(|_| resp.clicked()) {
        if app.open_mark(m, gid) {
            return (false, false);
        }
    }
    if fav {
        app.toggle_favorite(gid);
        return (false, false);
    }
    if listed {
        app.playlist_toggle(gid);
        return (false, false);
    }
    if let Some(n) = rate {
        app.set_rating(gid, if n == g.rating { 0.0 } else { n });
        return (false, false);
    }
    (resp.clicked(), resp.double_clicked())
}

// ---------------------------------------------------------------------------

/// State of the tag highlight menu.
pub struct TagStyleUi {
    pub open: bool,
    set: usize,
    pub sets: Option<Vec<Tagset>>,
    pub styles: Option<Vec<Style>>,
    new_tag: String,
    new_color: String,
    new_weight: String,
    new_hidden: bool,
    /// Hex field text per tag while it is being typed.
    hex: HashMap<i64, String>,
    /// Weight field text per tag while it is being typed: saved (and the list
    /// re-sorted) on Enter or when the field loses focus, not on every key.
    weights: HashMap<i64, String>,
    set_hex: String,
    selected: HashSet<i64>,
    naming: Option<(bool, String)>,
    /// Reading E-Hentai's My Tags in the background.
    pub importing: bool,
    /// What was read, waiting for the user to confirm (or why it failed).
    pub import: Option<Result<Vec<styles::ImportedSet>, String>>,
}

impl Default for TagStyleUi {
    fn default() -> Self {
        TagStyleUi {
            open: false,
            set: 0,
            sets: None,
            styles: None,
            new_tag: String::new(),
            new_color: String::new(),
            new_weight: styles::DEFAULT_WEIGHT.to_string(),
            new_hidden: false,
            hex: HashMap::new(),
            weights: HashMap::new(),
            set_hex: String::new(),
            importing: false,
            import: None,
            selected: HashSet::new(),
            naming: None,
        }
    }
}

/// A color swatch with a picker, and the matching hex field. Returns true when `hex` changed to a usable value.
fn color_field(ui: &mut egui::Ui, hex: &mut String) -> bool {
    let mut changed = false;
    let mut rgb = styles::parse_color(hex).unwrap_or([0, 0, 0]);
    if ui.color_edit_button_srgb(&mut rgb).changed() {
        *hex = styles::format_color(rgb);
        changed = true;
    }
    let edit = ui.add_sized(
        [82.0, 20.0],
        egui::TextEdit::singleline(hex).hint_text("#default"),
    );
    if edit.changed() && (hex.trim().is_empty() || styles::parse_color(hex).is_some()) {
        changed = true;
    }
    changed
}

/// The tag highlight menu: tagsets, and per tag a color, a 0-100 weight and "hidden".
pub fn tag_highlights(app: &mut App, ctx: &egui::Context) {
    if !app.tagstyle.open {
        return;
    }
    if app.tagstyle.sets.is_none() {
        app.tagstyle.sets = styles::tagsets(&app.conn).ok();
        app.tagstyle.styles = None;
    }
    let sets = app.tagstyle.sets.clone().unwrap_or_default();
    if sets.is_empty() {
        let _ = styles::create_tagset(&app.conn, "Default");
        app.tagstyle.sets = None;
        return;
    }
    app.tagstyle.set = app.tagstyle.set.min(sets.len() - 1);
    let set = sets[app.tagstyle.set].clone();
    if app.tagstyle.styles.is_none() {
        app.tagstyle.styles = styles::styles(&app.conn, set.id).ok();
        app.tagstyle.hex.clear();
        app.tagstyle.set_hex = set.color.clone();
        app.tagstyle.selected.clear();
    }
    let list = app.tagstyle.styles.clone().unwrap_or_default();

    // Read from the credential store once, not every frame.
    let signed_in = app.signed_in(pandeh_lookup::ehentai::SITE);
    // Weight fields committed this frame: re-read from the stored value afterward.
    let mut weight_done: Vec<i64> = Vec::new();
    let mut open = true;
    let mut changed = false;
    let mut want_help = false;
    egui::Window::new("Tag highlights").open(&mut open).default_size([640.0, 480.0]).show(ctx, |ui| {
        let t = &mut app.tagstyle;
        // Tagset row.
        ui.horizontal(|ui| {
            want_help |= ui.small_button("?").on_hover_text("Help: Tags").clicked();
            if ui.button("New tagset").clicked() {
                t.naming = Some((true, String::new()));
            }
            if ui.button("Rename").clicked() {
                t.naming = Some((false, set.name.clone()));
            }
            egui::ComboBox::from_id_salt("tagset").selected_text(format!("{} ({})", set.name, set.count)).show_ui(ui, |ui| {
                for (i, s) in sets.iter().enumerate() {
                    if ui.selectable_label(i == t.set, format!("{} ({})", s.name, s.count)).clicked() && i != t.set {
                        t.set = i;
                        t.styles = None;
                    }
                }
            });
            let mut enabled = set.enabled;
            if ui.checkbox(&mut enabled, "Enable").changed() {
                let _ = styles::update_tagset(&app.conn, set.id, &set.name, enabled, &set.color);
                changed = true;
            }
            if color_field(ui, &mut t.set_hex) {
                let _ = styles::update_tagset(&app.conn, set.id, &set.name, set.enabled, &t.set_hex);
                changed = true;
            }
            ui.weak("default color");
        });
        if let Some((is_new, name)) = &mut t.naming {
            let mut done = false;
            ui.horizontal(|ui| {
                ui.label(if *is_new { "Name of the new tagset" } else { "New name" });
                let edit = ui.add(egui::TextEdit::singleline(name).desired_width(200.0));
                edit.request_focus();
                if ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    if !name.trim().is_empty() {
                        // A new tagset starts with the categories, as the Default one has them, to recolor.
                        let _ = if *is_new { styles::create_tagset(&app.conn, name).and_then(|id| styles::add_categories(&app.conn, id)).map(|_| ()) } else { styles::update_tagset(&app.conn, set.id, name, set.enabled, &set.color) };
                        changed = true;
                    }
                    done = true;
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    done = true;
                }
            });
            if done {
                let was_new = *is_new;
                t.naming = None;
                if was_new {
                    t.set = sets.len();
                }
            }
        }
        // Import from E-Hentai's My Tags: fetched with the user's sign-in, or from a saved copy.
        ui.horizontal(|ui| {
            if t.importing {
                crate::widgets::spinner(ui);
                ui.label("Reading My Tags…");
            } else {
                let fetch = ui
                    .add_enabled(signed_in, egui::Button::new("Import from E-Hentai"))
                    .on_hover_text("Reads every tagset on your account's My Tags page (one request per tagset)")
                    .on_disabled_hover_text("Sign in first: Tools → Online lookup → Sign-in");
                if fetch.clicked() {
                    t.importing = true;
                    t.import = None;
                    let (tx, ctx2) = (app.events_tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let result = {
                            let _running = pandeh_core::log::begin("tags", "Reading tag highlights from E-Hentai's My Tags");
                            match pandeh_lookup::net::session(pandeh_lookup::ehentai::SITE) {
                                Some(cookie) => pandeh_lookup::ehentai::fetch_mytags(&pandeh_lookup::net::Http::default(), &pandeh_lookup::net::SystemClock, &cookie),
                                None => Err("not signed in to E-Hentai".to_string()),
                            }
                        };
                        match &result {
                            Ok(sets) => pandeh_core::log::info("tags", format!("My Tags: {} tagsets, {} tags", sets.len(), sets.iter().map(|s| s.tags.len()).sum::<usize>())),
                            Err(e) => pandeh_core::log::warn("tags", format!("My Tags could not be read: {e}")),
                        }
                        let _ = tx.send(crate::Event::MyTags(result));
                        ctx2.request_repaint();
                    });
                }
                if ui.button("From a saved page").on_hover_text("A My Tags page saved from the browser (Ctrl+S, \"Webpage, HTML only\"): imports the tagset shown on it").clicked() {
                    if let Some(path) = crate::dialogs::pick_file("Web page", &["html", "htm"]) {
                        t.import = Some(
                            std::fs::read(&path)
                                .map_err(|e| format!("{e}"))
                                .and_then(|b| pandeh_lookup::ehentai::parse_mytags(&String::from_utf8_lossy(&b)))
                                .map(|p| vec![p.set]),
                        );
                    }
                }
            }
        });
        let mut import_now: Option<Vec<styles::ImportedSet>> = None;
        let mut cancel = false;
        match t.import.clone() {
            Some(Ok(sets)) => {
                ui.group(|ui| {
                    ui.strong("Ready to import");
                    for s in &sets {
                        let hidden = s.tags.iter().filter(|t| t.hidden).count();
                        let watched = s.tags.iter().filter(|t| t.watched).count();
                        let exists = self_named(&sets_names(&app.conn), &s.name);
                        ui.label(format!(
                            "{}: {} tags ({hidden} hidden, {watched} watched){}{}",
                            s.name,
                            s.tags.len(),
                            if s.enabled { "" } else { ", disabled" },
                            if exists { ". Replaces the tagset of that name here" } else { ". New tagset" }
                        ));
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Import").clicked() {
                            import_now = Some(sets.clone());
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            }
            Some(Err(e)) => {
                let e = e.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(Color32::from_rgb(240, 120, 100), format!("Could not import: {e}"));
                    if ui.small_button("✖").clicked() {
                        cancel = true;
                    }
                });
            }
            None => {}
        }
        if cancel {
            t.import = None;
        }
        if let Some(sets) = import_now {
            t.import = None;
            match styles::import_sets(&mut app.conn, &sets) {
                Ok(n) => {
                    pandeh_core::log::info("tags", format!("Imported {n} tag highlights in {} tagsets", sets.len()));
                    app.tagstyle.set = 0;
                }
                Err(e) => pandeh_core::log::error("tags", format!("Tag highlight import failed: {e:#}")),
            }
            changed = true;
        }
        let t = &mut app.tagstyle;
        ui.separator();

        // Add row.
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut t.new_tag).desired_width(250.0).hint_text("Enter a single tag to highlight or hide"));
            ui.checkbox(&mut t.new_hidden, "Hidden");
            color_field(ui, &mut t.new_color);
            ui.add(egui::TextEdit::singleline(&mut t.new_weight).desired_width(36.0).hint_text("10")).on_hover_text("Weight, -99 to 99");
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Save").clicked() || enter) && !t.new_tag.trim().is_empty() {
                let weight = t.new_weight.trim().parse::<i64>().unwrap_or(styles::DEFAULT_WEIGHT);
                let _ = styles::set_style(&app.conn, set.id, &t.new_tag, &t.new_color, weight, t.new_hidden);
                t.new_tag.clear();
                changed = true;
            }
        });
        ui.add_space(4.0);

        egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(ui.available_height() - 40.0).show(ui, |ui| {
            egui::Grid::new("tag-styles").num_columns(6).spacing([10.0, 6.0]).show(ui, |ui| {
                for s in &list {
                    // The tag as it will look.
                    let color = styles::parse_color(&s.color).or_else(|| styles::parse_color(&set.color)).unwrap_or(styles::default_color(s.weight, s.hidden));
                    let eff = Effective { color: Some(color), weight: s.weight, hidden: s.hidden };
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(230.0, CHIP_H), Sense::hover());
                    let label = s.label();
                    let w = ui.painter().layout_no_wrap(label.clone(), crate::widgets::font(12.0), Color32::WHITE).size().x + 12.0;
                    chip(ui.painter(), egui::pos2(rect.max.x - w, rect.min.y), &label, Some(eff), f32::INFINITY);
                    if s.namespace.is_empty() {
                        // Written without a namespace: it covers the name in every namespace.
                        ui.painter().text(egui::pos2(rect.max.x - w - 6.0, rect.center().y), Align2::RIGHT_CENTER, "any:", crate::widgets::font(12.0), ui.visuals().weak_text_color());
                        // Looked up only while hovered.
                        if resp.hovered() {
                            let covered = styles::covered_by(&app.conn, &s.name).unwrap_or_default();
                            let mut text = if covered.is_empty() {
                                format!("No namespace: covers \"{}\" in every namespace. No gallery has a tag of that name yet.", s.name)
                            } else {
                                let list: Vec<String> = covered.iter().map(|(label, n)| format!("  {label}  ({n} galler{})", if *n == 1 { "y" } else { "ies" })).collect();
                                format!("No namespace: covers \"{}\" in every namespace. In your library now:
{}", s.name, list.join("
"))
                            };
                            if covered.len() > 1 {
                                text.push_str("

To cover only one of these, add it with its namespace (for example ");
                                text.push_str(&covered[0].0);
                                text.push_str(").");
                            }
                            text.push_str("
Tags of this name added later are covered too.");
                            resp.on_hover_text(text);
                        }
                    }

                    let mut hidden = s.hidden;
                    let mut weight = s.weight;
                    let hex = t.hex.entry(s.tag_id).or_insert_with(|| s.color.clone());
                    let mut dirty = ui.checkbox(&mut hidden, "Hidden").changed();
                    let mut watched = s.watched;
                    if ui.checkbox(&mut watched, "Watched").on_hover_text("As on E-Hentai; kept from an import, nothing here depends on it yet").changed() {
                        let _ = styles::set_watched(&app.conn, set.id, s.tag_id, watched);
                        changed = true;
                    }
                    ui.horizontal(|ui| dirty |= color_field(ui, hex));
                    let typed = t.weights.entry(s.tag_id).or_insert_with(|| s.weight.to_string());
                    let field = ui.add(egui::TextEdit::singleline(typed).desired_width(36.0)).on_hover_text("Weight, -99 to 100. Saved on Enter or when you click away");
                    if field.lost_focus() {
                        match typed.trim().parse::<i64>() {
                            Ok(w) if w.clamp(styles::MIN_WEIGHT, styles::MAX_WEIGHT) != s.weight => {
                                weight = w;
                                dirty = true;
                            }
                            // Unchanged, or not a number: show the stored weight again.
                            _ => *typed = s.weight.to_string(),
                        }
                        weight_done.push(s.tag_id);
                    }
                    if dirty {
                        let _ = styles::set_style(&app.conn, set.id, &label, hex, weight, hidden);
                        changed = true;
                    }
                    let mut sel = t.selected.contains(&s.tag_id);
                    if ui.checkbox(&mut sel, "").changed() {
                        if sel {
                            t.selected.insert(s.tag_id);
                        } else {
                            t.selected.remove(&s.tag_id);
                        }
                    }
                    ui.end_row();
                }
            });
            if list.is_empty() {
                ui.weak("No tags in this tagset yet.");
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.add_enabled(!t.selected.is_empty(), egui::Button::new(format!("Delete selected ({})", t.selected.len()))).clicked() {
                for id in t.selected.drain() {
                    let _ = styles::delete_style(&app.conn, set.id, id);
                }
                changed = true;
            }
            if ui
                .button("Add categories")
                .on_hover_text("Adds every gallery category, and \"uncategorized\", to this tagset in its usual color at weight 100, so they are listed first and can be recolored here. Categories already in the tagset are left as they are.")
                .clicked()
            {
                match styles::add_categories(&app.conn, set.id) {
                    Ok(n) => pandeh_core::log::info("tags", format!("Added {n} categories to the tagset {}", set.name)),
                    Err(e) => pandeh_core::log::error("tags", format!("Could not add the categories: {e:#}")),
                }
                changed = true;
            }
            if sets.len() > 1 && ui.button("Delete this tagset").clicked() {
                let _ = styles::delete_tagset(&app.conn, set.id);
                t.set = 0;
                changed = true;
            }
        });
    });
    if want_help {
        app.open_help("tags");
    }
    if !open {
        app.tagstyle.open = false;
    }
    if changed {
        // Keep what is being typed in the hex fields; everything else is re-read.
        let hex = std::mem::take(&mut app.tagstyle.hex);
        let mut weights = std::mem::take(&mut app.tagstyle.weights);
        for id in &weight_done {
            weights.remove(id);
        }
        let selected = std::mem::take(&mut app.tagstyle.selected);
        app.styles_changed(ctx);
        app.tagstyle.sets = styles::tagsets(&app.conn).ok();
        if let Some(set) = app
            .tagstyle
            .sets
            .as_ref()
            .and_then(|s| s.get(app.tagstyle.set.min(s.len().saturating_sub(1))))
        {
            app.tagstyle.styles = styles::styles(&app.conn, set.id).ok();
        }
        app.tagstyle.hex = hex;
        app.tagstyle.weights = weights;
        app.tagstyle.selected = selected;
    }
}

fn sets_names(conn: &pandeh_core::rusqlite::Connection) -> Vec<String> {
    styles::tagsets(conn)
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.name)
        .collect()
}

fn self_named(names: &[String], name: &str) -> bool {
    names.iter().any(|n| n == name.trim())
}

/// The shown-title parts: (now, the ones the full-names key switches back to).
/// Before there were parts, "full names" was all or nothing.
pub fn load_title_parts(conn: &pandeh_core::rusqlite::Connection) -> (TitleParts, TitleParts) {
    let get = |k: &str| pandeh_core::db::get_setting(conn, k);
    let now = match get("title_parts") {
        Some(s) => TitleParts::from_setting(&s),
        None if get("full_names").is_some_and(|s| s == "1") => TitleParts::ALL,
        None => TitleParts::NONE,
    };
    let last = get("title_parts_last")
        .map(|s| TitleParts::from_setting(&s))
        .filter(|p| *p != TitleParts::NONE)
        .unwrap_or(TitleParts::ALL);
    (now, last)
}

/// Settings → Titles: which parts of the gallery's name its title includes.
pub fn title_parts_settings(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut parts = app.title_parts;
    {
        ui.horizontal_wrapped(|ui| {
            for (name, label) in TitleParts::NAMES {
                let mut on = parts.get(name);
                if ui.checkbox(&mut on, label).changed() {
                    parts.set(name, on);
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Title only").clicked() {
                parts = TitleParts {
                    japanese: parts.japanese,
                    ..TitleParts::NONE
                };
            }
            if ui.button("Whole folder name").clicked() {
                parts = TitleParts {
                    japanese: parts.japanese,
                    ..TitleParts::ALL
                };
            }
        });
        ui.checkbox(&mut parts.japanese, "Japanese title, when the site has one")
            .on_hover_text("Shows the gallery's Japanese title from its site (E-Hentai, Koakuma…) in place of the folder name's, with the parts above taken from it. Galleries without one keep their usual title.");
        // An example, from the selected gallery's name when there is one.
        let sample = app
            .selected
            .and_then(|i| app.ids.get(i).copied())
            .and_then(|id| app.card(id))
            .filter(|c| !c.g.title_edited)
            .map(|c| {
                (
                    c.g.folder_name.clone(),
                    c.g.title.clone(),
                    c.g.title_jpn.clone(),
                )
            })
            .unwrap_or_else(|| {
                (
                    "(C105) [Blue Circle (Akane)] Little Garden (Moon Saga) [English] [Digital]"
                        .into(),
                    "Little Garden".into(),
                    String::new(),
                )
            });
        ui.horizontal_wrapped(|ui| {
            ui.weak("Shown as:");
            ui.label(egui::RichText::new(parts.show_jp(&sample.0, &sample.1, &sample.2)).italics());
        });
    }
    if parts != app.title_parts {
        app.set_title_parts(&ctx, parts);
    }
}
