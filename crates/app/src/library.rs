//! Library browser: top bar, virtualized cover grid, library-folder dialog.

use crate::App;
use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind};
use pandeh_core::{db, query};

const SPACING: f32 = 12.0;
const COVER_ASPECT: f32 = 1.42;
const TITLE_H: f32 = 36.0;
/// Rows beyond the viewport whose covers are loaded ahead of scrolling.
const OVERSCAN_ROWS: usize = 2;

/// What the grid drew this frame (read by the benchmark).
#[derive(Default, Clone, Copy)]
pub struct GridStats {
    pub visible: usize,
    pub blank: usize,
    pub content_height: f32,
    pub viewport_height: f32,
}

pub fn top_bar(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    egui::Panel::top("top_bar").show(ui, |ui| {
        ui.add_space(4.0);
        // Wraps onto a second line in a narrow window (a portrait monitor, a small screen).
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{} galleries", app.ids.len()));
            ui.separator();

            let mut changed = false;
            ui.label("Sort");
            egui::ComboBox::from_id_salt("sort").selected_text(app.spec.sort.label()).show_ui(ui, |ui| {
                let collection = app.spec.collection.map(|_| query::SortKey::Collection);
                for key in query::SortKey::ALL.into_iter().chain(collection) {
                    if ui.selectable_label(app.spec.sort == key, key.label()).clicked() && app.spec.sort != key {
                        app.spec.sort = key;
                        changed = true;
                    }
                }
            });
            if app.spec.sort == query::SortKey::Random {
                if ui.button("Reshuffle").clicked() {
                    app.spec.seed = fastrand::u64(..);
                    changed = true;
                }
            } else if ui.button(if app.spec.desc { "Descending" } else { "Ascending" }).clicked() {
                app.spec.desc = !app.spec.desc;
                changed = true;
            }
            if changed {
                app.save_setting("sort", app.spec.sort.label().to_string());
                app.save_setting("sort_desc", if app.spec.desc { "1" } else { "0" }.to_string());
                app.scroll_to = Some(0.0);
                app.refresh_list(&ctx);
            }

            ui.separator();
            ui.label("Tile size");
            let slider = ui.add(egui::Slider::new(&mut app.tile_w, 110.0..=420.0).show_value(false));
            if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                app.save_setting("tile_w", format!("{:.0}", app.tile_w));
            }

            ui.separator();
            crate::listview::view_menu(app, ui);
            ui.menu_button("Tags", |ui| {
                if crate::keys::KeyTip::key_tip(ui.button("Tag manager"), &app.bindings, crate::keys::Action::TagManager).clicked() {
                    app.bulk.manager_open = true;
                    ui.close();
                }
                if ui.button("Tag highlights").on_hover_text("Colors, weights, and hidden tags").clicked() {
                    app.tagstyle.open = true;
                    ui.close();
                }
            });
            let quick = crate::keys::quick_jump();
            if ui
                .selectable_label(quick, "Quick jump")
                .on_hover_text("On: typing letters jumps to the next gallery starting with them (by the current sort); the library's letter shortcuts move to Alt+letter. Off: only unbound letters jump.")
                .clicked()
            {
                app.set_quick_jump(!quick);
            }
            let keys = |app: &App, label: String, a: crate::keys::Action| app.bindings.with_key(&label, a);
            // Mostly in the order a batch of new galleries goes through: in, looked up, checked
            // for duplicates, cleared out (Tools → Delete queue); Rescan after the Dupe Checker
            // (the user's choice), then Settings and Help.
            let busy = app.downloads_busy();
            let label = if busy > 0 { format!("Downloads ({busy})") } else { "Downloads".to_string() };
            if ui.selectable_label(app.downloads.open, label).on_hover_text(keys(app, "Archive downloads handed over by the browser companion".into(), crate::keys::Action::OpenDownloads)).clicked() {
                app.toggle_view(TopView::Downloads);
            }
            // Everything there waiting for you, whichever shelf it's on.
            let (waiting, each) = app.lookup_waiting_on_you();
            let label = if waiting > 0 { format!("Lookup ({waiting})") } else { "Lookup".to_string() };
            let hint = if waiting > 0 { format!("Online lookup: the queue, and what waits for you there ({each})") } else { "Online lookup: the queue, and matches waiting for your review".into() };
            if ui.selectable_label(app.lookup.open, label).on_hover_text(keys(app, hint, crate::keys::Action::OpenLookup)).clicked() {
                app.toggle_view(TopView::Lookup);
            }
            // Its three lists together: duplicate groups and newer versions (kept from the last
            // search, read at launch), and galleries with doubled pages (found after every scan).
            let (groups, versions, doubled) = (app.tools.dupes.as_ref().map_or(0, Vec::len), app.tools.versions.len(), app.doubles_count());
            let total = groups + versions + doubled;
            let label = if total > 0 { format!("Dupe Checker ({total})") } else { "Dupe Checker".to_string() };
            if ui
                .selectable_label(app.doubles.open, label)
                .on_hover_text(keys(app, format!("Duplicate galleries ({groups}), newer versions ({versions}), and galleries with their pages in them twice ({doubled})"), crate::keys::Action::OpenDupeChecker))
                .clicked()
            {
                app.toggle_view(TopView::Dupes);
            }
            // Only when turned on (Settings → Tools): suggestions waiting for you in all three steps.
            if app.ai.enabled {
                app.ai_lookup_wanted(&ctx);
                let (waiting, each) = app.ai_waiting();
                let label = if waiting > 0 { format!("AI check ({waiting})") } else { "AI check".to_string() };
                let hint = if waiting > 0 { format!("A language model's suggestions for what waits for your decision ({each}), and the model server's settings") } else { "A language model's suggestions for what waits for your decision, and the model server's settings".to_string() };
                if ui.selectable_label(app.ai.open, label).on_hover_text(hint).clicked() {
                    app.toggle_view(TopView::Ai);
                }
            }
            if ui.add_enabled(app.scan.is_none() && !app.roots.is_empty(), egui::Button::new("Rescan")).on_hover_text(keys(app, "Look for new and changed galleries now".into(), crate::keys::Action::Rescan)).clicked() {
                app.start_scan(&ctx, false);
            }
            if ui.button("Tools").on_hover_text(keys(app, "Delete queue, undo, problems, pack, backup, statistics, online lookup settings".into(), crate::keys::Action::Tools)).clicked() {
                app.tools.open = true;
            }
            if ui.button("Settings").on_hover_text(keys(app, "Library folders, keyboard shortcuts, privacy, upscalers, caches".into(), crate::keys::Action::OpenSettings)).clicked() {
                app.tools.settings_open = true;
            }
            if ui.button("Help").on_hover_text(keys(app, "How everything works, with contents and search".into(), crate::keys::Action::Help)).clicked() {
                app.help_here();
            }
            crate::updates::button(app, ui);
            // Progress and messages are in the status bar along the bottom.
            if app.scan.is_some() {
                crate::widgets::spinner(ui);
            }
            if app.thumbs.background_len() > 0 {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
            // The close button only hides the window then: a real quit at the far right,
            // under it.
            if app.notify.to_tray {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Quit").on_hover_text("Close PandEH: the window's close button only hides it in the notification area").clicked() {
                        app.quit(&ctx);
                    }
                });
            }
        });
        ui.add_space(2.0);
        if !app.downloads.open && !app.lookup.open && !app.doubles.open && !app.ai.open {
            crate::organize::search_row(app, ui);
        }
        ui.add_space(4.0);
    });
}

pub fn grid(app: &mut App, ui: &mut egui::Ui) {
    if app.ids.is_empty() {
        empty_state(app, ui);
        return;
    }
    let ctx = ui.ctx().clone();

    // Ctrl + wheel resizes tiles.
    let zoom = ui.input(|i| i.zoom_delta());
    if zoom != 1.0 {
        app.tile_w = (app.tile_w * zoom).clamp(110.0, 420.0);
        app.save_setting("tile_w", format!("{:.0}", app.tile_w));
    }

    let tile_w = app.tile_w.round();
    let cover_h = (tile_w * COVER_ASPECT).round();
    let avail_w = ui.available_width();
    let cols = (((avail_w + SPACING) / (tile_w + SPACING)).floor() as usize).max(1);
    let rows = app.ids.len().div_ceil(cols);
    let row_h = cover_h + TITLE_H + SPACING;
    let content_h = rows as f32 * row_h;
    let x0 = ((avail_w - (cols as f32 * (tile_w + SPACING) - SPACING)) / 2.0).max(0.0);

    keyboard(app, ui, cols);
    let viewport_h = ui.available_height();
    let place = |i: usize| {
        let top = (i / cols) as f32 * row_h;
        Some((top, top + row_h))
    };
    app.scroll_to_place(&ctx, place);
    keep_in_sight(app, place, place);
    let mut area = egui::ScrollArea::vertical()
        .id_salt("grid")
        .auto_shrink([false, false]);
    if let Some(y) = app.scroll_to.take() {
        area = area.vertical_scroll_offset(y.clamp(0.0, (content_h - viewport_h).max(0.0)));
    }
    let reveal = app.reveal.take();

    let mut stats = GridStats {
        content_height: content_h,
        viewport_height: viewport_h,
        ..Default::default()
    };
    let mut open: Option<usize> = None;
    area.show_viewport(ui, |ui, viewport| {
        let origin = ui.max_rect().min;
        ui.set_height(content_h);
        ui.set_width(avail_w);
        app.list_seen = (viewport.min.y, viewport.max.y);
        let row = viewport.min.y.max(0.0) / row_h;
        app.place.at = (app.ids.get(row as usize * cols))
            .filter(|_| row > 0.0)
            .map(|gid| (*gid, row.fract()));

        // Bring the selected tile into view if the keyboard moved it off screen.
        if let Some(sel) = reveal {
            let top = (sel / cols) as f32 * row_h;
            if std::mem::take(&mut app.reveal_center)
                && (top < viewport.min.y || top + row_h > viewport.max.y)
            {
                // Out of view (back from the reader, or a gallery it moved on to): to the middle.
                app.scroll_to = Some((top + row_h / 2.0 - viewport.height() / 2.0).max(0.0));
                ctx.request_repaint();
            } else if top < viewport.min.y {
                app.scroll_to = Some(top);
                ctx.request_repaint();
            } else if top + row_h > viewport.max.y {
                app.scroll_to = Some(top + row_h - viewport.height());
                ctx.request_repaint();
            }
        }

        let first = (viewport.min.y / row_h).floor().max(0.0) as usize;
        let last = ((viewport.max.y / row_h).ceil() as usize).min(rows);
        let lo = first.saturating_sub(OVERSCAN_ROWS);
        let hi = (last + OVERSCAN_ROWS).min(rows);
        let mut order = 0u32;
        // Visible rows first so they get the best queue positions, then the overscan.
        for (range, visible) in [(first..last, true), (lo..first, false), (last..hi, false)] {
            for row in range {
                for col in 0..cols {
                    let idx = row * cols + col;
                    if idx >= app.ids.len() {
                        break;
                    }
                    order += 1;
                    if !visible {
                        preload(app, idx, order + 10_000);
                        continue;
                    }
                    let min = origin
                        + egui::vec2(x0 + col as f32 * (tile_w + SPACING), row as f32 * row_h);
                    let rect = Rect::from_min_size(min, egui::vec2(tile_w, cover_h + TITLE_H));
                    stats.visible += 1;
                    let (clicked, double, blank) = tile(app, ui, rect, idx, cover_h, order);
                    stats.blank += blank as usize;
                    if clicked {
                        let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
                        app.click_select(idx, ctrl, shift);
                    }
                    if double {
                        open = Some(idx);
                    }
                }
            }
        }
    });
    app.grid_stats = stats;
    if let Some(idx) = open {
        app.open_gallery(idx);
    }
}

/// Make sure a tile that is about to scroll into view has its cover loading.
fn preload(app: &mut App, idx: usize, order: u32) {
    let Some(card) = app.card(app.ids[idx]) else {
        return;
    };
    let id = (card.g.id, card.g.cover_page);
    if !app.tex.contains(&id) && !app.failed.contains(&id) {
        if let Some(req) = app.cover_request(&card, order) {
            app.thumbs.request(req);
        }
    }
}

/// Paint one tile. Returns (clicked, double-clicked, cover still loading).
fn tile(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: Rect,
    idx: usize,
    cover_h: f32,
    order: u32,
) -> (bool, bool, bool) {
    let gid = app.ids[idx];
    let Some(card) = app.card(gid) else {
        return (false, false, false);
    };
    let resp = ui.interact(rect, egui::Id::unique(("tile", gid)), Sense::click());
    let mut painter = ui.painter_at(rect.expand(4.0));
    let selected = app.selected == Some(idx);
    let in_multi = app.multi.contains(&gid);
    let visuals = ui.visuals();

    // With several selected, the current one has only its outline unless it is one of them.
    let lit = in_multi || (selected && app.multi.is_empty());
    if lit || resp.hovered() {
        let fill = if lit {
            crate::widgets::picked_fill(visuals)
        } else {
            visuals.faint_bg_color
        };
        painter.rect_filled(rect.expand(4.0), 6.0, fill);
    }

    // Hidden, and shown all the same: grayed out, as a file manager does.
    let hidden = app.tools.hidden_ids.contains(&gid);
    if hidden {
        painter.set_opacity(crate::tools::HIDDEN_OPACITY);
    }

    let cover_rect = Rect::from_min_size(rect.min, egui::vec2(rect.width(), cover_h));
    let thumb_id = (card.g.id, card.g.cover_page);
    let offline = app.offline.contains(&card.g.root_id);
    let mut blank = false;
    match app.tex.get(&thumb_id, app.frame) {
        Some((tex, size)) => {
            // Fit inside the cover area, bottom-aligned so rows share a baseline.
            let scale = (cover_rect.width() / size.x).min(cover_rect.height() / size.y);
            let draw = size * scale;
            let min = egui::pos2(
                cover_rect.center().x - draw.x / 2.0,
                cover_rect.max.y - draw.y,
            );
            let tint = if offline {
                Color32::from_gray(150)
            } else {
                Color32::WHITE
            };
            painter.image(
                tex,
                Rect::from_min_size(min, draw),
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                tint,
            );
        }
        None => {
            painter.rect_filled(cover_rect, 4.0, visuals.extreme_bg_color);
            if app.failed.contains(&thumb_id) || card.cover.is_none() {
                let label = if offline { "offline" } else { "no preview" };
                painter.text(
                    cover_rect.center(),
                    Align2::CENTER_CENTER,
                    label,
                    crate::widgets::font(12.0),
                    visuals.weak_text_color(),
                );
            } else {
                blank = true;
                if let Some(req) = app.cover_request(&card, order) {
                    app.thumbs.request(req);
                }
            }
        }
    }

    // Page-count badge.
    let badge = format!("{}p", card.g.page_count);
    let font = crate::widgets::font(11.0);
    let galley = painter.layout_no_wrap(badge, font, Color32::WHITE);
    let pad = egui::vec2(5.0, 2.0);
    // With the folder or archive icon in front of the count.
    let icon_w = 12.0;
    let size = galley.size() + pad * 2.0 + egui::vec2(icon_w + 4.0, 0.0);
    let badge_rect = Rect::from_min_size(cover_rect.max - size - egui::vec2(4.0, 4.0), size);
    let badge_bg = Color32::from_rgb(28, 28, 28);
    painter.rect_filled(badge_rect, 4.0, badge_bg.gamma_multiply(0.85));
    let archive = card.g.kind != pandeh_core::scan::KIND_FOLDER;
    crate::organize::paint_kind(
        &painter,
        egui::pos2(
            badge_rect.min.x + pad.x + icon_w / 2.0,
            badge_rect.center().y,
        ),
        icon_w,
        archive,
        Color32::WHITE,
        badge_bg,
    );
    painter.galley(
        badge_rect.min + pad + egui::vec2(icon_w + 4.0, 0.0),
        galley,
        Color32::WHITE,
    );
    // The site has a newer version: top right of the cover (the delete flag goes under it).
    // The Dupe Checker's markers go under it, one per list the gallery is in.
    let marks = app.marks(&card);
    let each = crate::organize::paint_marks_each(
        &painter,
        &marks,
        egui::pos2(cover_rect.max.x - 5.0, cover_rect.min.y + 14.0),
        10.5,
        egui::Align::Max,
        true,
    );
    let marker = each.iter().map(|(_, r)| *r).reduce(|a, b| a.union(b));
    // A marker under the pointer: says where a click goes; clicked, it goes there.
    let pointer = resp.hover_pos();
    let on_mark = pointer.and_then(|p| each.iter().find(|(_, r)| r.contains(p)).map(|(m, _)| *m));
    let open_mark = on_mark.filter(|_| resp.clicked());
    // Favorite heart, top left: always on favorites, and on the tile under the pointer so a click can set it.
    let mut toggle_fav = false;
    if card.g.favorite || resp.hovered() {
        let c = cover_rect.min + egui::vec2(15.0, 15.0);
        painter.circle_filled(c, 12.0, Color32::from_black_alpha(160));
        crate::organize::paint_heart(
            &painter,
            c,
            14.0,
            if card.g.favorite {
                Color32::from_rgb(235, 70, 95)
            } else {
                Color32::from_gray(150)
            },
        );
        toggle_fav = resp.clicked()
            && resp
                .interact_pointer_pos()
                .is_some_and(|p| p.distance(c) <= 13.0);
    }
    // Playlist, beside the heart: always when on it, and on the tile under the pointer.
    let mut toggle_list = false;
    let on_list = app.playlist.contains(gid);
    if on_list || resp.hovered() {
        let c = cover_rect.min + egui::vec2(42.0, 15.0);
        painter.circle_filled(c, 12.0, Color32::from_black_alpha(160));
        crate::playlist::paint_icon(
            &painter,
            c,
            13.0,
            if on_list {
                visuals.selection.stroke.color
            } else {
                Color32::from_gray(150)
            },
        );
        toggle_list = resp.clicked()
            && resp
                .interact_pointer_pos()
                .is_some_and(|p| p.distance(c) <= 13.0);
    }

    // Rating: shown when there is one, and on the tile under the pointer so it can be set by a click.
    let mut rate: Option<f64> = None;
    if (card.g.rating > 0.0 || resp.hovered()) && rect.width() >= 130.0 {
        let r = Rect::from_min_size(
            cover_rect.left_bottom() + egui::vec2(4.0, -22.0),
            egui::vec2(5.0 * 15.0 + 6.0, 18.0),
        );
        painter.rect_filled(r, 4.0, Color32::from_black_alpha(170));
        let click = if resp.clicked() {
            resp.interact_pointer_pos()
        } else {
            None
        };
        rate = crate::listview::stars(
            &painter,
            egui::pos2(r.min.x + 4.0, r.center().y),
            card.g.rating,
            card.g.site_rating,
            13.0,
            click,
        );
    }

    if app.tools.queued_ids.contains(&gid) {
        let top = marker.map_or(cover_rect.min.y + 4.0, |m| m.max.y + 3.0);
        let r = Rect::from_min_size(
            egui::pos2(cover_rect.max.x - 56.0, top),
            egui::vec2(52.0, 18.0),
        );
        painter.rect_filled(r, 4.0, Color32::from_rgb(170, 40, 40));
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            "delete",
            crate::widgets::font(11.0),
            Color32::WHITE,
        );
    }

    // Title: two lines, elided.
    let color = if selected || in_multi {
        visuals.strong_text_color()
    } else {
        visuals.text_color()
    };
    let mut job = egui::text::LayoutJob::simple(
        app.shown_title(&card.g),
        crate::widgets::font(12.5),
        color,
        rect.width(),
    );
    job.wrap.max_rows = 2;
    job.wrap.overflow_character = Some('…');
    let galley = painter.layout_job(job);
    painter.galley(
        egui::pos2(rect.min.x, cover_rect.max.y + 4.0),
        galley,
        color,
    );

    if selected {
        painter.rect_stroke(
            rect.expand(4.0),
            6.0,
            Stroke::new(1.5, visuals.selection.stroke.color),
            StrokeKind::Inside,
        );
    }
    app.gallery_menu(&resp, idx);
    let resp = match on_mark {
        Some(m) => resp.on_hover_text(m.hint()),
        None if hidden => resp.on_hover_text(format!("{}\nHidden", card.g.folder_name)),
        None => resp.on_hover_text(card.g.folder_name.as_str()),
    };
    if let Some(m) = open_mark {
        if !app.open_mark(m, gid) {
            // Not in a list (the site's newer version): pick the gallery as a click would.
            return (true, false, blank);
        }
        return (false, false, blank);
    }
    if toggle_fav {
        app.toggle_favorite(gid);
        return (false, false, blank);
    }
    if toggle_list {
        app.playlist_toggle(gid);
        return (false, false, blank);
    }
    if let Some(n) = rate {
        // Clicking the current rating clears it.
        app.set_rating(gid, if n == card.g.rating { 0.0 } else { n });
        return (false, false, blank);
    }
    (resp.clicked(), resp.double_clicked(), blank)
}

impl App {
    /// The list was read again and galleries came or went, a finished download say: the
    /// gallery being read (in its own window), or else the selected one, is to stay in sight.
    /// Not after a new search or sort, which starts at the top, nor when it was the selected
    /// gallery itself that moved (rated, in a list by rating): the list stays put then.
    /// `old` is the list before; `selected` and the reader still point into it.
    pub(crate) fn hold_place(&mut self, old: &[i64]) {
        let now_for = (self.spec.clone(), self.title_parts);
        let same = self.listed_for.as_ref() == Some(&now_for);
        self.listed_for = Some(now_for);
        let open = self.reader.as_ref().map(|r| r.list_idx);
        let held = open.or(self.selected).filter(|_| same);
        let place = held.and_then(|at| Some((*old.get(at)?, at)));
        let Some((gid, at)) = place else {
            self.hold = None;
            return;
        };
        if open.is_some() || same_neighbor(old, at, &self.ids) {
            // Lists that came in while the library wasn't drawn: from the one last drawn.
            self.hold = self.hold.filter(|h| h.0 == gid).or(Some((gid, at)));
        } else {
            self.hold = None;
        }
    }
}

/// Whether the gallery at `at` in `old` still has one of its neighbors beside it in `new`.
fn same_neighbor(old: &[i64], at: usize, new: &[i64]) -> bool {
    let Some(now) = new.iter().position(|id| *id == old[at]) else {
        return false;
    };
    let beside =
        |list: &[i64], i: usize| (i.checked_sub(1).map(|i| list[i]), list.get(i + 1).copied());
    let ((a, b), (c, d)) = (beside(old, at), beside(new, now));
    (a.is_some() && a == c) || (b.is_some() && b == d)
}

/// Scroll with the gallery `hold` names, if it was on screen. `before` and `now` give a
/// place's top and bottom in the list as last drawn and as it is about to be.
pub(crate) fn keep_in_sight(
    app: &mut App,
    before: impl Fn(usize) -> Option<(f32, f32)>,
    now: impl Fn(usize) -> Option<(f32, f32)>,
) {
    let Some((gid, was)) = app.hold.take() else {
        return;
    };
    if app.reveal.is_some() || app.scroll_to.is_some() {
        return;
    }
    let at = app.ids.iter().position(|id| *id == gid);
    if let (Some(b), Some(n)) = (before(was), at.and_then(now)) {
        app.scroll_to = scroll_with(app.list_seen, b, n);
    }
}

/// Where to scroll so that a row that was at `before` and is now at `now` stays in sight,
/// `seen` being what was on screen. Nothing when it wasn't on screen, or need not move.
fn scroll_with(seen: (f32, f32), before: (f32, f32), now: (f32, f32)) -> Option<f32> {
    if before.1 <= seen.0 || before.0 >= seen.1 || before == now {
        return None;
    }
    if seen.0 > 1.0 {
        // Where it was on screen.
        return Some((seen.0 + now.0 - before.0).max(0.0));
    }
    // At the top of the list what came in above shows too, for as long as there is room.
    (now.1 > seen.1).then(|| (now.1 - (seen.1 - seen.0)).min(now.0))
}

pub(crate) fn keyboard(app: &mut App, ui: &mut egui::Ui, cols: usize) {
    if app.org.typing
        || ui.ctx().memory(|m| m.focused().is_some())
        || app.roots_dialog.open
        || app.shortcuts.open
    {
        return;
    }
    let ctx = ui.ctx().clone();
    let len = app.ids.len();
    let page_rows = ((ui.available_height() / (app.tile_w * COVER_ASPECT + TITLE_H + SPACING))
        .floor() as usize)
        .max(1);
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    let pressed = |k: egui::Key| ui.input(|i| i.key_pressed(k));

    // Ctrl+Shift+Left/Right: reorder within a collection.
    if ctrl
        && shift
        && app.spec.collection.is_some()
        && (pressed(egui::Key::ArrowLeft) || pressed(egui::Key::ArrowRight))
    {
        crate::bulk::shift_in_collection(
            app,
            &ctx,
            if pressed(egui::Key::ArrowLeft) { -1 } else { 1 },
        );
        return;
    }

    // Arrow keys, Home/End and Page Up/Down always move around the grid.
    let cur = app.selected;
    let step =
        |d: isize| Some(cur.map_or(0, |c| (c as isize + d).clamp(0, len as isize - 1) as usize));
    let target = if ctrl {
        None
    } else if pressed(egui::Key::ArrowRight) {
        step(1)
    } else if pressed(egui::Key::ArrowLeft) {
        step(-1)
    } else if pressed(egui::Key::ArrowDown) {
        step(cols as isize)
    } else if pressed(egui::Key::ArrowUp) {
        step(-(cols as isize))
    } else if pressed(egui::Key::PageDown) {
        step((cols * page_rows) as isize)
    } else if pressed(egui::Key::PageUp) {
        step(-((cols * page_rows) as isize))
    } else if pressed(egui::Key::Home) {
        Some(0)
    } else if pressed(egui::Key::End) {
        Some(len - 1)
    } else {
        None
    };
    if let Some(t) = target {
        if shift {
            // Shift + arrows extends a range from where the selection started.
            let from = app.anchor.or(app.selected).unwrap_or(t);
            app.select_range(from, t);
        } else {
            app.multi.clear();
            app.anchor = Some(t);
        }
        app.selected = Some(t);
        app.reveal = Some(t);
        return;
    }

    if type_to_jump(app, ui) {
        return;
    }

    for action in app.bindings.triggered(&ctx, crate::keys::Scope::Library) {
        use crate::keys::Action;
        match action {
            Action::OpenSelected => {
                if let Some(sel) = app.selected {
                    app.open_gallery(sel);
                }
            }
            Action::FocusSearch => app.org.focus_search = true,
            Action::ToggleDetails => app.toggle_details(),
            Action::ToggleSidebar => app.toggle_sidebar(),
            Action::OpenLookup => app.toggle_view(TopView::Lookup),
            Action::OpenDownloads => app.toggle_view(TopView::Downloads),
            Action::OpenDupeChecker => app.toggle_view(TopView::Dupes),
            Action::OpenSettings => app.tools.settings_open = !app.tools.settings_open,
            Action::Rescan => {
                if app.scan.is_none() && !app.roots.is_empty() {
                    app.start_scan(&ctx, false);
                }
            }
            Action::TagManager => app.bulk.manager_open = !app.bulk.manager_open,
            Action::SelectAll => app.multi = app.ids.iter().copied().collect(),
            Action::ToggleSelect => {
                if let Some(sel) = app.selected {
                    app.click_select(sel, true, false);
                }
            }
            Action::EditTitle => app.start_title_edit(),
            Action::Back => {
                if !app.multi.is_empty() {
                    app.multi.clear();
                } else if !app.spec.query.is_empty() {
                    app.set_query(&ctx, String::new());
                }
            }
            Action::RandomGallery => app.random_gallery(&ctx),
            Action::ToggleShuffle => app.toggle_shuffle(),
            Action::ToggleFavorite => {
                if app.current_gid().is_some() {
                    app.favorite_targets(&ctx);
                }
            }
            Action::TogglePlaylist => {
                if let Some(gid) = app.current_gid() {
                    app.playlist_toggle(gid);
                }
            }
            Action::Rate(n) => {
                if app.current_gid().is_some() {
                    app.rate_targets(&ctx, n as f64);
                }
            }
            Action::QuickTag => {
                if !app.org.show_details {
                    app.toggle_details();
                }
                app.org.focus_tag = true;
            }
            Action::Shortcuts => app.shortcuts.open = true,
            Action::ToggleUnread => app.toggle_unread(&ctx),
            Action::OpenFolder => {
                if let Some(gid) = app.selected.and_then(|i| app.ids.get(i).copied()) {
                    app.open_folder(gid);
                }
            }
            Action::CycleView => {
                let all = crate::listview::ListStyle::ALL;
                let i = all.iter().position(|v| *v == app.view).unwrap_or(0);
                app.set_view(all[(i + 1) % all.len()]);
            }
            Action::FullNames => app.toggle_title_parts(&ctx),
            Action::MarkDelete => app.mark_for_deletion(&ctx),
            Action::HideGallery => app.toggle_hidden(&ctx),
            Action::GroupGalleries => app.group_selected(&ctx),
            Action::Tools => app.tools.open = !app.tools.open,
            Action::Panic => app.panic_hide(&ctx),
            Action::ToggleBlur => app.toggle_blur(),
            // Reader-only actions do nothing in the library.
            _ => {}
        }
    }
}

fn empty_state(app: &mut App, ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.3);
        if app.roots.is_empty() {
            ui.heading("No library folders yet");
            ui.add_space(8.0);
            ui.label("Add the folder that holds your galleries. Each sub-folder (or .zip/.cbz) with images becomes a gallery.");
            ui.add_space(12.0);
            // Both buttons centered as one row.
            let font = egui::TextStyle::Button.resolve(ui.style());
            let width = |t: &str| ui.painter().layout_no_wrap(t.to_string(), font.clone(), egui::Color32::WHITE).size().x + 2.0 * ui.spacing().button_padding.x;
            let row = ui.spacing().item_spacing.x + width("Add a library folder") + width("Setup wizard");
            ui.allocate_ui_with_layout(egui::vec2(row, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if ui.button("Add a library folder").clicked() {
                    app.roots_dialog.open = true;
                }
                if ui.add_enabled(!app.wizard.open, egui::Button::new("Setup wizard")).on_hover_text("The steps for a new library: folders, downloads, the browser companion, online lookup, sign-in and upscalers. Also in Tools → Setup wizard").clicked() {
                    app.open_wizard();
                }
            });
        } else if app.scan.is_some() {
            crate::widgets::spinner(ui);
            ui.label("Scanning the library…");
        } else if !app.spec.query.trim().is_empty() || app.spec.favorites_only || app.spec.status.is_some() || app.spec.min_rating > 0 || app.spec.updated.is_some() {
            ui.heading("Nothing matches");
            ui.label("No gallery matches this search and these filters. Press Esc to clear the search.");
        } else {
            ui.heading("No galleries found");
            ui.label("The library folders contain no image folders or archives.");
        }
    });
}

pub fn roots_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.roots_dialog.open {
        return;
    }
    let mut open = true;
    egui::Window::new("Library folders")
        .open(&mut open)
        .resizable(true)
        .default_width(620.0)
        .show(ctx, |ui| roots_body(app, ui));
    if !open {
        app.roots_dialog.open = false;
    }
}

/// The library folders, each with its cache setting and Remove, and a folder to add:
/// in the Library folders window and the setup wizard.
pub fn roots_body(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let ctx = &ctx;
    let mut add = false;
    let mut remove: Option<i64> = None;
    let mut set_cache: Option<(i64, db::CacheMode)> = None;
    let mut relocate: Option<(i64, String)> = None;
    {
        let mut roots: Vec<&db::Root> = app.roots.values().collect();
        roots.sort_by_key(|r| r.id);
        if roots.is_empty() {
            ui.weak("No folders added yet.");
        }
        egui::Grid::new("roots").num_columns(6).striped(true).show(ui, |ui| {
            for r in roots {
                ui.strong(&r.name);
                ui.label(if r.role == db::RootRole::Inbox { "inbox (unread)" } else { "library" });
                ui.label(&r.path);
                // Keeping its pages in the local page cache, with the kind of drive it is on.
                let kind = app.root_kinds.get(&r.id).copied().unwrap_or(pandeh_core::platform::DriveKind::Unknown);
                let on = r.cache.caches(kind);
                ui.horizontal(|ui| {
                    ui.weak("Cache:");
                    let mut mode = r.cache;
                    egui::ComboBox::from_id_salt(("root-cache", r.id))
                        .selected_text(mode.label())
                        .show_ui(ui, |ui| {
                            for m in db::CacheMode::ALL {
                                ui.selectable_value(&mut mode, m, m.label());
                            }
                        })
                        .response
                        .on_hover_text("Keep the pages read from this folder in the local page cache (Settings → Local page cache), so reading them again does not wait for the drive. Automatic: on a network share or a hard disk, not on an SSD.");
                    if mode != r.cache {
                        set_cache = Some((r.id, mode));
                    }
                    ui.weak(format!("{} · {}", kind.label(), if on { "cached" } else { "not cached" }));
                });
                if ui
                    .button("Change location")
                    .on_hover_text("The folder moved (a new drive or network share): pick where it is now. Its galleries keep their tags, ratings, collections and reading progress, as long as the folders inside are laid out as before.")
                    .clicked()
                {
                    if let Some(dir) = crate::dialogs::pick_folder() {
                        relocate = Some((r.id, dir.to_string_lossy().into_owned()));
                    }
                }
                if app.roots_dialog.confirm_remove == Some(r.id) {
                    ui.horizontal(|ui| {
                        if ui.button(egui::RichText::new("Really remove").color(egui::Color32::from_rgb(240, 120, 100))).on_hover_text("Forgets this folder's galleries, tags and progress. Files are not touched.").clicked() {
                            remove = Some(r.id);
                        }
                        if ui.button("Cancel").clicked() {
                            app.roots_dialog.confirm_remove = None;
                        }
                    });
                } else if ui.button("Remove").clicked() {
                    app.roots_dialog.confirm_remove = Some(r.id);
                }
                ui.end_row();
            }
        });
        ui.separator();
        ui.strong("Add a folder");
        // Name and Inbox first: Browse adds the folder as soon as it is picked.
        egui::Grid::new("add_root").num_columns(2).show(ui, |ui| {
            ui.label("");
            ui.checkbox(
                &mut app.roots_dialog.inbox,
                "Inbox: galleries here count as unread",
            );
            ui.end_row();
            ui.label("Name");
            ui.add(
                egui::TextEdit::singleline(&mut app.roots_dialog.name)
                    .desired_width(200.0)
                    .hint_text("the folder's own name"),
            );
            ui.end_row();
            ui.label("Folder");
            ui.horizontal(|ui| {
                let typed = ui.add(
                    egui::TextEdit::singleline(&mut app.roots_dialog.path)
                        .desired_width(380.0)
                        .hint_text(r"Z:\galleries"),
                );
                if typed.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !app.roots_dialog.path.trim().is_empty()
                {
                    add = true;
                }
                if ui
                    .button("Browse")
                    .on_hover_text("Pick the folder; it is added straight away")
                    .clicked()
                {
                    if let Some(dir) = crate::dialogs::pick_folder() {
                        app.roots_dialog.path = dir.to_string_lossy().into_owned();
                        add = true;
                    }
                }
                // A path typed or pasted in.
                if ui
                    .add_enabled(
                        !app.roots_dialog.path.trim().is_empty(),
                        egui::Button::new("Add"),
                    )
                    .clicked()
                {
                    add = true;
                }
            });
            ui.end_row();
        });
        if let Some(e) = &app.roots_dialog.error {
            ui.colored_label(Color32::from_rgb(240, 120, 100), e);
        }
    }
    if let Some((id, mode)) = set_cache {
        let _ = db::set_root_cache(&app.conn, id, mode);
        app.reload_roots();
    }
    if let Some((id, path)) = relocate {
        // Galleries are stored relative to their folder, so pointing the folder at its new
        // place keeps them all; the scan then finds them there.
        app.roots_dialog.error = match db::set_root_path(&app.conn, id, &path) {
            Ok(()) => {
                app.reload_roots();
                app.watch_roots(ctx);
                app.start_scan(ctx, false);
                None
            }
            Err(e) => Some(format!("Could not change the location: {e}")),
        };
    }

    if add {
        let d = &mut app.roots_dialog;
        let path = d.path.trim().to_string();
        // No name given: the folder's own (a whole drive: its path).
        let name = Some(d.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .or_else(|| {
                std::path::Path::new(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| path.clone());
        d.error = if path.is_empty() {
            Some("Enter a folder, or pick one with Browse.".into())
        } else if !std::path::Path::new(&path).is_dir() {
            Some("That folder does not exist or cannot be reached.".into())
        } else {
            let role = if d.inbox {
                db::RootRole::Inbox
            } else {
                db::RootRole::Library
            };
            match db::add_root(&app.conn, &name, &path, role) {
                Ok(_) => None,
                Err(e) => Some(format!("Could not add: {e}")),
            }
        };
        if d.error.is_none() {
            d.name.clear();
            d.path.clear();
            d.inbox = false;
            app.reload_roots();
            app.watch_roots(ctx);
            app.start_scan(ctx, false);
        }
    }
    if let Some(id) = remove {
        app.roots_dialog.confirm_remove = None;
        match db::remove_root(&mut app.conn, id) {
            Ok(()) => {
                app.reload_roots();
                app.watch_roots(ctx);
                app.cards.clear();
                app.refresh_list(ctx);
            }
            Err(e) => app.roots_dialog.error = Some(format!("Could not remove: {e}")),
        }
    }
}

/// Type-to-jump in the library: the letters typed in quick succession.
#[derive(Default)]
pub struct Jump {
    typed: String,
    at: f64,
    /// The sort text of every gallery, for (rows version, sort, full names).
    names: Option<(
        JumpKey,
        std::sync::Arc<std::collections::HashMap<i64, String>>,
    )>,
}

/// What the cached sort texts are valid for: (rows version, sort, full names).
type JumpKey = (u64, query::SortKey, pandeh_core::meta::TitleParts);

/// Letters typed within this many seconds of each other make one prefix.
const JUMP_GAP: f64 = 1.0;

/// The text compared when jumping: lowercased, leading brackets and symbols skipped.
fn jump_key(name: &str) -> String {
    name.trim_start_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// Letters and digits jump to the next gallery whose sort text starts with
/// what was typed: unbound keys as they are, any of them with Alt held (the
/// library's own letter keys keep their actions).
fn type_to_jump(app: &mut App, ui: &egui::Ui) -> bool {
    let bindings = &app.bindings;
    let typed: Vec<char> = ui.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.command => {
                    let name = key.name();
                    let c = name
                        .chars()
                        .next()
                        .filter(|c| name.chars().count() == 1 && c.is_ascii_alphanumeric())?;
                    let bound = bindings.0.iter().any(|b| {
                        b.key == *key
                            && !b.ctrl
                            && b.shift == modifiers.shift
                            && b.action.scope() != crate::keys::Scope::Reader
                            && !b.alt_in_library()
                    });
                    // Quick jump: Alt+letter is the shortcut, the letter alone jumps.
                    let jump = if crate::keys::quick_jump() && c.is_ascii_alphabetic() {
                        !modifiers.alt
                    } else {
                        modifiers.alt || !bound
                    };
                    jump.then(|| c.to_ascii_lowercase())
                }
                _ => None,
            })
            .collect()
    });
    if typed.is_empty() || app.ids.is_empty() {
        return false;
    }
    let now = ui.input(|i| i.time);
    if now - app.jump.at > JUMP_GAP {
        app.jump.typed.clear();
    }
    app.jump.at = now;
    app.jump.typed.extend(typed);

    let key = (app.rows_version, app.spec.sort, app.title_parts);
    if app.jump.names.as_ref().is_none_or(|n| n.0 != key) {
        let names =
            query::jump_names(&app.conn, app.spec.sort, app.title_parts).unwrap_or_default();
        app.jump.names = Some((key, std::sync::Arc::new(names)));
    }
    let names = app
        .jump
        .names
        .as_ref()
        .map(|n| n.1.clone())
        .unwrap_or_default();
    let len = app.ids.len();
    let cur = app.selected.unwrap_or(len - 1);
    let find = |prefix: &str, from: usize| {
        (0..len).map(|k| (from + k) % len).find(|&i| {
            names
                .get(&app.ids[i])
                .is_some_and(|n| jump_key(n).starts_with(prefix))
        })
    };
    let typed = app.jump.typed.clone();
    // One letter moves on from the current gallery (pressing it again cycles);
    // a longer prefix may still match the current one.
    let mut hit = if typed.chars().count() == 1 {
        find(&typed, cur + 1)
    } else {
        find(&typed, cur)
    };
    // "kkk" cycles through the K's, as in a file manager.
    let first = typed.chars().next().unwrap_or_default();
    if hit.is_none() && typed.chars().all(|c| c == first) {
        let one = first.to_string();
        hit = find(&one, cur + 1);
    }
    if let Some(t) = hit {
        app.multi.clear();
        app.anchor = Some(t);
        app.selected = Some(t);
        app.reveal = Some(t);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{same_neighbor, scroll_with};

    #[test]
    fn a_gallery_stays_in_sight_when_others_come_in_above_it() {
        // Scrolled down: it stays where it was on screen, up or down.
        let seen = (300.0, 900.0);
        assert_eq!(
            scroll_with(seen, (400.0, 500.0), (500.0, 600.0)),
            Some(400.0)
        );
        assert_eq!(
            scroll_with(seen, (400.0, 500.0), (300.0, 400.0)),
            Some(200.0)
        );
        assert_eq!(scroll_with(seen, (400.0, 500.0), (400.0, 500.0)), None);
        // Not on screen before: the list is left alone.
        assert_eq!(scroll_with(seen, (100.0, 200.0), (200.0, 300.0)), None);
        assert_eq!(scroll_with(seen, (900.0, 999.0), (999.0, 1098.0)), None);
        // At the top: the new ones show, until it would go off the bottom.
        let top = (0.0, 600.0);
        assert_eq!(scroll_with(top, (0.0, 100.0), (100.0, 200.0)), None);
        assert_eq!(
            scroll_with(top, (500.0, 600.0), (600.0, 700.0)),
            Some(100.0)
        );
        // Taller than the screen: from its top.
        assert_eq!(scroll_with(top, (0.0, 800.0), (800.0, 1600.0)), Some(800.0));
    }

    #[test]
    fn a_gallery_that_moved_by_itself_is_not_followed() {
        let old = [1, 2, 3, 4];
        assert!(same_neighbor(&old, 1, &[9, 1, 2, 3, 4]));
        assert!(same_neighbor(&old, 1, &[1, 9, 2, 3, 4]));
        assert!(same_neighbor(&old, 1, &[2, 3, 4]));
        // Rated, in a list by rating: to the other end.
        assert!(!same_neighbor(&old, 1, &[1, 3, 4, 2]));
        assert!(!same_neighbor(&old, 1, &[1, 3, 4]));
        assert!(!same_neighbor(&[1], 0, &[1]));
    }

    #[test]
    fn jump_keys_skip_leading_brackets_and_symbols() {
        assert_eq!(
            super::jump_key("[Kuroneko (Akane)] Title"),
            "kuroneko (akane)] title"
        );
        assert_eq!(
            super::jump_key("(C99) [Circle] Title"),
            "c99) [circle] title"
        );
        assert_eq!(super::jump_key("  ~Kiss~ "), "kiss~ ");
        assert_eq!(super::jump_key("「彼女」"), "彼女」");
    }
}

/// The views in place of the library, from the top bar or their keys.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TopView {
    Lookup,
    Downloads,
    Dupes,
    Ai,
}

impl App {
    /// Show this view instead of the library, or go back to the library when it is shown.
    pub fn toggle_view(&mut self, view: TopView) {
        let open = match view {
            TopView::Lookup => !self.lookup.open,
            TopView::Downloads => !self.downloads.open,
            TopView::Dupes => !self.doubles.open,
            TopView::Ai => !self.ai.open,
        };
        self.lookup.open = open && view == TopView::Lookup;
        self.downloads.open = open && view == TopView::Downloads;
        self.doubles.open = open && view == TopView::Dupes;
        self.ai.open = open && view == TopView::Ai;
    }
}

/// The details panel's place: on the right, or along the bottom when the window is taller
/// than it is wide (a portrait monitor), where a side panel takes width there is none to spare.
/// A view's details panel (Lookup, Downloads, the Dupe Checker): on the right, or along the
/// bottom in a window taller than it is wide, as the library's details are. Each place keeps
/// its own size.
pub fn side_or_bottom(ctx: &egui::Context, id: &'static str, width: f32) -> egui::Panel {
    let r = ctx.content_rect();
    if r.height() > r.width() {
        egui::Panel::bottom((id, "bottom"))
            .resizable(true)
            .default_size((r.height() * 0.45).max(200.0))
            .size_range(120.0..=r.height() * 0.75)
    } else {
        egui::Panel::right(id)
            .resizable(true)
            .default_size(width)
            .size_range(200.0..=r.width() * 0.7)
    }
}

/// A view's own settings (Downloads, Lookup, AI check): down the left as the library's sidebar is,
/// scrolling when they are longer than the window, shown and hidden by `settings_toggle`.
pub fn settings_side(
    ui: &mut egui::Ui,
    id: &'static str,
    title: &str,
    width: f32,
    body: impl FnOnce(&mut egui::Ui),
) {
    let most = (ui.ctx().content_rect().width() * 0.5).max(240.0);
    egui::Panel::left(id)
        .resizable(true)
        .default_size(width)
        .size_range(220.0..=most)
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.strong(title);
            ui.add_space(2.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Clear of the scroll bar.
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            right: 10,
                            bottom: 6,
                            ..Default::default()
                        })
                        .show(ui, body);
                });
        });
}

/// The button in a view's toolbar for its settings on the left. Whether it was clicked.
pub fn settings_toggle(app: &App, ui: &mut egui::Ui, title: &str, shown: bool) -> bool {
    ui.selectable_label(shown, title)
        .on_hover_text(app.bindings.with_key(
            "Shows or hides these settings, on the left",
            crate::keys::Action::ToggleSidebar,
        ))
        .clicked()
}

/// A part of some settings that folds away, open to start with.
pub fn settings_part<R>(
    ui: &mut egui::Ui,
    title: &str,
    tip: &str,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    part(ui, title, tip, true, body)
}

/// `settings_part`, folded away to start with.
pub fn settings_part_shut<R>(
    ui: &mut egui::Ui,
    title: &str,
    tip: &str,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    part(ui, title, tip, false, body)
}

fn part<R>(
    ui: &mut egui::Ui,
    title: &str,
    tip: &str,
    open: bool,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    ui.add_space(4.0);
    ui.separator();
    let part = egui::CollapsingHeader::new(egui::RichText::new(title).strong())
        .id_salt(("settings-part", title))
        .default_open(open)
        .open(crate::find::unfold(ui, title))
        .show_unindented(ui, body);
    if !tip.is_empty() {
        part.header_response.on_hover_text(tip);
    }
    part.body_returned
}

pub fn details_side(ctx: &egui::Context) -> egui::Panel {
    let r = ctx.content_rect();
    if r.height() > r.width() {
        egui::Panel::bottom("details_bottom")
            .resizable(true)
            .default_size(260.0)
            .size_range(80.0..=r.height() * 0.7)
    } else {
        egui::Panel::right("details")
            .resizable(true)
            .default_size(290.0)
            .size_range(160.0..=r.width() * 0.6)
    }
}
