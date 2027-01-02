//! Organization UI: search box with tag autocomplete, quick filters, saved
//! searches, the gallery detail panel (tags, favorite, rating) and the
//! randomizer. Everything here has a keyboard path.

use crate::keys::Action;
use crate::{App, Event};
use eframe::egui::{self, Color32, Key, Modifiers};
use pandeh_core::history;
use pandeh_core::query::{GalleryRow, RandomOpts};
use pandeh_core::search::Status;
use pandeh_core::tags::{self, SavedSearch, Suggestion, Tag};
use std::collections::HashSet;
use std::sync::Arc;

pub const GOLD: Color32 = Color32::from_rgb(255, 205, 60);

/// Paint a five-pointed star (the bundled fonts have no star glyph).
pub fn paint_star(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    color: Color32,
    filled: bool,
) {
    let points: Vec<egui::Pos2> = (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { radius } else { radius * 0.42 };
            let a = std::f32::consts::PI * (i as f32 / 5.0 - 0.5);
            center + egui::vec2(a.cos(), a.sin()) * r
        })
        .collect();
    if filled {
        // A star is concave: fill it as triangles around the center.
        for i in 0..10 {
            painter.add(egui::Shape::convex_polygon(
                vec![center, points[i], points[(i + 1) % 10]],
                color,
                egui::Stroke::NONE,
            ));
        }
    } else {
        painter.add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(1.2, color),
        ));
    }
}

/// A heart, `size` across.
pub fn paint_heart(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let s = size * 0.5;
    let r = s * 0.54;
    for side in [-1.0, 1.0] {
        painter.circle_filled(center + egui::vec2(side * s * 0.46, -s * 0.28), r, color);
    }
    let top = -s * 0.28 + r * 0.42;
    painter.add(egui::Shape::convex_polygon(
        vec![
            center + egui::vec2(-s * 0.93, top),
            center + egui::vec2(0.0, -s * 0.2),
            center + egui::vec2(s * 0.93, top),
            center + egui::vec2(0.0, s * 0.92),
        ],
        color,
        egui::Stroke::NONE,
    ));
}

/// The favorite toggle as a heart (red when on, gray outline look when off), `size` across.
pub fn heart_button(ui: &mut egui::Ui, favorite: bool, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let color = match (favorite, resp.hovered()) {
        (true, false) => Color32::from_rgb(235, 70, 95),
        (true, true) => Color32::from_rgb(250, 105, 125),
        (false, true) => Color32::from_gray(170),
        (false, false) => Color32::from_gray(95),
    };
    paint_heart(ui.painter(), rect.center(), size * 0.9, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Selected gallery in the details panel: (id, tags, source links as (url, site)).
/// The selected gallery's details: (id, tags, links as (url, site), what its site says).
type Details = (
    i64,
    Vec<Tag>,
    Vec<(String, String)>,
    pandeh_core::query::SiteInfo,
);

/// What a gallery is on disk: a folder of images, or one archive file (a box
/// with a zipper). `size` is the icon's width.
pub fn paint_kind(
    painter: &egui::Painter,
    center: egui::Pos2,
    size: f32,
    archive: bool,
    color: Color32,
    bg: Color32,
) {
    let (w, h) = (size, size * 0.8);
    let body =
        egui::Rect::from_center_size(center + egui::vec2(0.0, h * 0.06), egui::vec2(w, h * 0.82));
    if archive {
        painter.rect_filled(body, 1.5, color);
        // Zipper teeth down the middle, in the background color.
        let cut = bg;
        let tooth = egui::vec2(w * 0.22, h * 0.1);
        let mut y = body.min.y + h * 0.08;
        let mut left = true;
        while y + tooth.y <= body.max.y - h * 0.06 {
            let x = if left { center.x - tooth.x } else { center.x };
            painter.rect_filled(egui::Rect::from_min_size(egui::pos2(x, y), tooth), 0.0, cut);
            y += tooth.y * 1.5;
            left = !left;
        }
    } else {
        // The tab on top, then the body.
        let tab = egui::Rect::from_min_size(
            egui::pos2(body.min.x, body.min.y - h * 0.16),
            egui::vec2(w * 0.45, h * 0.22),
        );
        painter.rect_filled(tab, 1.5, color);
        painter.rect_filled(body, 1.5, color);
    }
}

/// A clickable star.
/// The site's average rating, in plain yellow stars, as E-Hentai draws it.
pub const SITE_STARS: Color32 = Color32::from_rgb(255, 205, 60);

/// The color of your own rating, by band as E-Hentai colors it: red up to 2, green
/// from 2.5 to 4, blue from 4.5.
pub fn rating_color(rating: f64) -> Color32 {
    if rating <= 2.0 {
        Color32::from_rgb(232, 80, 70)
    } else if rating <= 4.0 {
        Color32::from_rgb(90, 190, 95)
    } else {
        Color32::from_rgb(80, 150, 240)
    }
}

/// One star filled to `fill` (0, a half, or whole) in `color`, over a gray outline.
pub fn paint_star_part(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    color: Color32,
    outline: Color32,
    fill: f32,
) {
    if fill >= 1.0 {
        paint_star(painter, center, radius, color, true);
        return;
    }
    paint_star(painter, center, radius, outline, false);
    if fill > 0.0 {
        // The left half, filled.
        let left = egui::Rect::from_min_max(
            center - egui::vec2(radius, radius),
            egui::pos2(center.x, center.y + radius),
        )
        .intersect(painter.clip_rect());
        paint_star(&painter.with_clip_rect(left), center, radius, color, true);
    }
}

/// Which rating a click at `x` on a star spanning `left`..`left + size` gives: the half
/// star on its left half, the whole one on its right (`n` stars before it).
pub fn star_value(n: usize, left: f32, size: f32, x: f32) -> f64 {
    n as f64 + if x - left < size * 0.5 { 0.5 } else { 1.0 }
}

/// A star of the details panel's rating (`n` stars before it): drawn filled to `fill`
/// (`color` for yours, SITE_STARS for the site's), and the rating a click on it gives.
fn star_button(
    ui: &mut egui::Ui,
    n: usize,
    fill: f32,
    color: Color32,
    size: f32,
) -> (egui::Response, Option<f64>) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let outline = if resp.hovered() {
        Color32::LIGHT_GRAY
    } else {
        Color32::GRAY
    };
    paint_star_part(
        ui.painter(),
        rect.center(),
        size * 0.46,
        color,
        outline,
        fill,
    );
    let value = resp
        .interact_pointer_pos()
        .filter(|_| resp.clicked())
        .map(|p| star_value(n, rect.min.x, size, p.x));
    (resp, value)
}

#[derive(Default)]
pub struct Organize {
    pub search_text: String,
    /// A text box had keyboard focus when this frame began: navigation keys are off.
    pub typing: bool,
    pub focus_search: bool,
    search: Autocomplete,

    pub saved: Vec<SavedSearch>,
    save_name: String,

    pub show_details: bool,
    /// The collections and saved searches on the left are hidden.
    pub hide_sidebar: bool,
    /// Tags of the gallery shown in the detail panel.
    /// Selected gallery: (id, tags, source links as (url, site)).
    details: Option<Details>,
    /// The shown gallery's worked-out internal: markers (pandeh_core::status) with why, for their hints;
    /// they are listed among its tags.
    markers: Vec<(String, String)>,
    /// When the details were read: read again now and then, so the markers follow the lookup
    /// and the Dupe Checker while the gallery stays selected.
    details_at: Option<std::time::Instant>,
    tag_input: String,
    /// A source link being typed in the details panel, and what became of the last one.
    link_input: String,
    link_note: Option<(i64, String)>,
    /// Your comment on the shown gallery as it is being typed: (gallery, text, as saved).
    comment_edit: Option<(i64, String, String)>,
    pub focus_tag: bool,
    tag_ac: Autocomplete,
    /// The tags show a ✕ to remove them, and the buttons that clear them.
    edit_tags: bool,
    /// "Remove site tags" / "Remove all tags" waiting for a second click: (gallery, all).
    clear_tags: Option<(i64, bool)>,

    pub random: RandomOpts,
    /// "Next gallery" draws random galleries without repeats.
    pub shuffle: bool,
    drawn: HashSet<i64>,
    history: Vec<i64>,

    /// Quick-tag box in the reader.
    pub quick_tag: Option<String>,
}

impl Organize {
    /// The randomizer's options changed: shuffle may draw every gallery again.
    pub fn reset_shuffle_draws(&mut self) {
        self.drawn.clear();
    }
}

#[derive(Default)]
struct Autocomplete {
    items: Vec<Suggestion>,
    selected: usize,
    hovered: bool,
    /// The search box's list: an entry without a namespace stands for every namespace.
    search: bool,
}

/// Start and text of the token being typed (the last one, honoring quotes).
fn last_token(text: &str) -> (usize, &str) {
    let mut start = 0;
    let mut quoted = false;
    for (i, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => start = i + c.len_utf8(),
            _ => {}
        }
    }
    (start, &text[start..])
}

/// How a tag is written in the search box.
fn search_term(s: &Suggestion) -> String {
    let ns = if s.namespace.is_empty() {
        "tag"
    } else {
        &s.namespace
    };
    if s.name.contains(' ') {
        format!("{ns}:\"{}\"", s.name)
    } else {
        format!("{ns}:{}", s.name)
    }
}

impl Autocomplete {
    /// Consume the navigation keys before the text box sees them. Returns the accepted suggestion.
    /// Enter and Tab accept, and so does Right arrow when the caret is at the end of `text`
    /// (elsewhere it moves the caret as usual). The keys are taken from the text box, so it
    /// keeps the focus for more typing. Esc closes the list and stays in the box, after which
    /// Enter does what it does without suggestions (search, or add the tag as typed).
    fn keys(
        &mut self,
        ui: &mut egui::Ui,
        focused: bool,
        id: egui::Id,
        text: &str,
    ) -> Option<Suggestion> {
        if !focused || self.items.is_empty() {
            return None;
        }
        let n = self.items.len();
        let len = text.chars().count();
        let at_end = egui::TextEdit::load_state(ui.ctx(), id)
            .and_then(|s| s.cursor.char_range())
            .is_none_or(|r| r.primary.index.0 == len && r.secondary.index.0 == len);
        let (mut accept, mut close) = (false, false);
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                self.selected = (self.selected + 1) % n;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                self.selected = (self.selected + n - 1) % n;
            }
            close = i.consume_key(Modifiers::NONE, Key::Escape);
            accept = !close
                && (i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Tab)
                    || (at_end && i.consume_key(Modifiers::NONE, Key::ArrowRight)));
        });
        if close {
            self.items.clear();
            return None;
        }
        accept.then(|| self.items[self.selected.min(n - 1)].clone())
    }

    /// The list under the text box. Returns a clicked suggestion.
    fn popup(
        &mut self,
        ui: &egui::Ui,
        id: &str,
        anchor: &egui::Response,
        focused: bool,
    ) -> Option<Suggestion> {
        if self.items.is_empty() || !(focused || self.hovered) {
            self.hovered = false;
            return None;
        }
        let mut clicked = None;
        let area = egui::Area::new(egui::Id::unique(id))
            .order(egui::Order::Foreground)
            .fixed_pos(anchor.rect.left_bottom() + egui::vec2(0.0, 2.0));
        let resp = area.show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(anchor.rect.width().max(220.0));
                for (i, s) in self.items.iter().enumerate() {
                    let text = if self.search && s.namespace.is_empty() {
                        format!("tag:{}   any namespace   ({})", s.name, s.count)
                    } else {
                        format!(
                            "{}   ({})",
                            pandeh_core::tags::label(&s.namespace, &s.name),
                            s.count
                        )
                    };
                    if ui.selectable_label(i == self.selected, text).clicked() {
                        clicked = Some(s.clone());
                    }
                }
            });
        });
        self.hovered = resp.response.contains_pointer();
        clicked
    }

    /// Leave out suggestions for tags already there: typed earlier in the search box, or
    /// on the gallery the tag box adds to. `have` holds (namespace, name), namespace "" for
    /// a tag searched in any namespace.
    fn drop_present(&mut self, have: &[(String, String)]) {
        self.items.retain(|s| {
            !have
                .iter()
                .any(|(ns, name)| *name == s.name && *ns == s.namespace)
        });
        self.selected = self.selected.min(self.items.len().saturating_sub(1));
    }

    /// `search`: the search box, which also knows `source:` (not a tag, so not for the tag box).
    fn update(&mut self, conn: &pandeh_core::rusqlite::Connection, token: &str, search: bool) {
        let token = token.trim_start_matches('-').replace('"', "");
        let sources = if search {
            pandeh_core::search::suggest_sources(conn, &token)
        } else {
            Vec::new()
        };
        self.items = if token.is_empty() {
            Vec::new()
        } else if !sources.is_empty() {
            sources
        } else if search {
            let mut list = tags::suggest_for_search(conn, &token, 10).unwrap_or_default();
            // internal: also offers the worked-out markers (never looked up, lookup review…), first.
            let lower = token.to_lowercase();
            let own = lower
                .split_once(':')
                .filter(|(ns, _)| tags::expand_namespace(ns) == pandeh_core::internal::NAMESPACE);
            if let Some((_, typed)) = own {
                let markers =
                    pandeh_core::status::counts(conn, typed)
                        .into_iter()
                        .map(|(m, count)| Suggestion {
                            namespace: pandeh_core::internal::NAMESPACE.to_string(),
                            name: m.name().to_string(),
                            count,
                        });
                list = markers.chain(list).collect();
            }
            list
        } else {
            tags::suggest(conn, &token, 10).unwrap_or_default()
        };
        self.search = search;
        self.selected = 0;
    }
}

impl App {
    /// The gallery that favorite/rating/tag keys act on: the one being read, else the selected tile.
    pub fn current_gid(&self) -> Option<i64> {
        match &self.reader {
            // With the reader in its own window, keys in the main one act on the library.
            Some(r) if !(self.reader_window && self.in_main_window()) => Some(r.g.id),
            _ => self.selected.and_then(|i| self.ids.get(i).copied()),
        }
    }

    /// Update the cached row at once; the database write follows in the background.
    pub(crate) fn patch_gallery(&mut self, gid: i64, f: impl Fn(&mut GalleryRow)) {
        if let Some(card) = self.card(gid) {
            let mut card = (*card).clone();
            f(&mut card.g);
            self.cards.insert(gid, Arc::new(card));
        }
        if let Some(r) = &mut self.reader {
            if r.g.id == gid {
                f(&mut r.g);
            }
        }
    }

    pub fn toggle_favorite(&mut self, gid: i64) {
        let Some(card) = self.card(gid) else { return };
        let fav = !card.g.favorite;
        self.patch_gallery(gid, |g| g.favorite = fav);
        self.worker.run(move |conn| {
            let what = history::what(conn, &[gid]);
            let summary = format!(
                "{}: {what}",
                if fav { "Favorite" } else { "Not a favorite" }
            );
            let _ = history::change(conn, "favorite", &summary, &[gid], |c| {
                tags::set_favorite(c, gid, fav)
            });
        });
    }

    pub fn set_rating(&mut self, gid: i64, rating: f64) {
        self.patch_gallery(gid, |g| g.rating = rating);
        self.worker.run(move |conn| {
            let summary = format!(
                "Rated {}: {}",
                tags::rating_text(rating),
                history::what(conn, &[gid])
            );
            let _ = history::change(conn, "rating", &summary, &[gid], |c| {
                tags::set_rating(c, gid, rating)
            });
        });
    }

    pub fn add_tag(&mut self, ctx: &egui::Context, gid: i64, text: &str) {
        let (ns, name) = tags::split(text);
        if name.is_empty() {
            return;
        }
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let label = if ns.is_empty() {
                name.clone()
            } else {
                format!("{ns}:{name}")
            };
            let summary = format!("Tag added {label}: {}", history::what(conn, &[gid]));
            let _ = history::change(conn, "tags", &summary, &[gid], |c| {
                tags::add(c, gid, &ns, &name, tags::SOURCE_USER)
            });
            let _ = tx.send(Event::TagsChanged(gid));
            ctx.request_repaint();
        });
    }

    /// Remove a gallery's tags: those from its sites, or (`all`) every one, yours too; never
    /// PandEH's own internal: markers.
    pub fn clear_tags(&mut self, ctx: &egui::Context, gid: i64, all: bool) {
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let summary = format!(
                "{}: {}",
                if all {
                    "All tags removed"
                } else {
                    "Site tags removed"
                },
                history::what(conn, &[gid])
            );
            let _ = history::change(conn, "tags", &summary, &[gid], |c| tags::clear(c, gid, all));
            let _ = tx.send(Event::TagsChanged(gid));
            ctx.request_repaint();
        });
    }

    pub fn remove_tag(&mut self, ctx: &egui::Context, gid: i64, tag_id: i64) {
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            let label: String = conn.query_row("SELECT CASE namespace WHEN '' THEN name ELSE namespace || ':' || name END FROM tags WHERE id=?1", [tag_id], |r| r.get(0)).unwrap_or_default();
            let summary = format!("Tag removed {label}: {}", history::what(conn, &[gid]));
            let _ = history::change(conn, "tags", &summary, &[gid], |c| tags::remove(c, gid, tag_id));
            let _ = tx.send(Event::TagsChanged(gid));
            ctx.request_repaint();
        });
    }

    pub fn tags_changed_all(&mut self) {
        self.org.details = None;
    }

    pub fn tags_changed(&mut self, gid: i64) {
        self.gtags.remove(&gid);
        // Which copy of a duplicate group to keep goes by tags too.
        self.doubles.preferred.retain(|ids, _| !ids.contains(&gid));
        if self.org.details.as_ref().is_some_and(|d| d.0 == gid) {
            self.org.details = None;
        }
    }

    pub fn set_query(&mut self, ctx: &egui::Context, text: String) {
        self.org.search_text = text.clone();
        if self.spec.query != text {
            self.spec.query = text;
            self.filters_changed(ctx);
        }
    }

    /// The list definition changed: requery and restart shuffle mode.
    pub fn filters_changed(&mut self, ctx: &egui::Context) {
        self.org.drawn.clear();
        self.org.history.clear();
        self.scroll_to = Some(0.0);
        self.refresh_list(ctx);
    }

    /// Open a random gallery from the current list, honoring the randomizer options.
    pub fn random_gallery(&mut self, ctx: &egui::Context) {
        let mut exclude = if self.org.shuffle {
            self.org.drawn.clone()
        } else {
            HashSet::new()
        };
        exclude.extend(self.reader.as_ref().map(|r| r.g.id));
        if self.skips_marked() {
            exclude.extend(&self.tools.queued_ids);
        }
        if !self.spec.asks_for_hidden() {
            exclude.extend(&self.tools.hidden_ids);
        }
        let (spec, opts, tx, ctx) = (
            self.spec.clone(),
            self.org.random.clone(),
            self.events_tx.clone(),
            ctx.clone(),
        );
        self.worker.run(move |conn| {
            let pick = pandeh_core::query::random_pick(
                conn,
                &spec,
                &opts,
                &exclude,
                &mut fastrand::Rng::new(),
            )
            .ok()
            .flatten();
            let _ = tx.send(Event::RandomPick(pick));
            ctx.request_repaint();
        });
    }

    pub fn random_picked(&mut self, pick: Option<i64>) {
        match pick.and_then(|id| self.ids.iter().position(|&x| x == id).map(|idx| (id, idx))) {
            Some((id, idx)) => {
                self.status = None;
                if self.open_gallery_at(idx, crate::reader::Start::Resume) && self.org.shuffle {
                    self.org.drawn.insert(id);
                    self.org.history.push(id);
                }
            }
            None if self.org.shuffle && !self.org.drawn.is_empty() => {
                self.org.drawn.clear();
                self.status = Some("Shuffle: every gallery has been shown. Starting over.".into());
            }
            None => self.status = Some("No gallery matches the randomizer options.".into()),
        }
    }

    /// Shuffle mode: step back through the galleries already drawn.
    pub fn shuffle_back(&mut self) {
        if self.org.history.len() >= 2 {
            self.org.history.pop();
            let prev = *self.org.history.last().unwrap();
            if let Some(idx) = self.ids.iter().position(|&x| x == prev) {
                self.open_gallery_at(idx, crate::reader::Start::Resume);
            }
        }
    }

    pub fn toggle_shuffle(&mut self) {
        self.org.shuffle = !self.org.shuffle;
        self.org.drawn.clear();
        self.org.history.clear();
        self.save_random_opts();
    }

    pub fn save_random_opts(&self) {
        let (r, s) = (&self.org.random, self.org.shuffle);
        self.save_setting(
            "random",
            format!(
                "{} {} {} {}",
                r.unread_only as u8, r.exclude_recent_days, r.weight_rating as u8, s as u8
            ),
        );
    }

    /// Development aid for screenshots: show the search suggestions as if just typed.
    pub fn prime_search(&mut self) {
        self.org.focus_search = true;
        let text = self.org.search_text.clone();
        self.org
            .search
            .update(&self.conn, last_token(&text).1, true);
    }

    pub fn load_organize(&mut self) {
        self.org.saved = tags::saved_searches(&self.conn).unwrap_or_default();
        if let Some(s) = pandeh_core::db::get_setting(&self.conn, "random") {
            let v: Vec<i64> = s.split(' ').filter_map(|x| x.parse().ok()).collect();
            if let [unread, days, weight, shuffle] = v[..] {
                self.org.random = RandomOpts {
                    unread_only: unread != 0,
                    exclude_recent_days: days,
                    weight_rating: weight != 0,
                };
                self.org.shuffle = shuffle != 0;
            }
        }
        self.org.show_details =
            pandeh_core::db::get_setting(&self.conn, "details").is_some_and(|s| s == "1");
        self.org.hide_sidebar =
            pandeh_core::db::get_setting(&self.conn, "hide_sidebar").is_some_and(|s| s == "1");
    }

    /// The sidebar of what is shown: a view's settings, or the library's own.
    pub fn toggle_sidebar(&mut self) {
        if self.downloads.open {
            self.downloads.show_settings = !self.downloads.show_settings;
            let on = self.downloads.show_settings as u8;
            return self.save_setting("downloads_sidebar", on.to_string());
        }
        if self.lookup.open {
            self.lookup.show_settings = !self.lookup.show_settings;
            let on = self.lookup.show_settings as u8;
            return self.save_setting("lookup_sidebar", on.to_string());
        }
        if self.ai.open {
            self.ai.show_settings = !self.ai.show_settings;
            let on = self.ai.show_settings as u8;
            return self.save_setting("ai_sidebar", on.to_string());
        }
        self.org.hide_sidebar = !self.org.hide_sidebar;
        self.save_setting("hide_sidebar", (self.org.hide_sidebar as u8).to_string());
    }

    /// The Sidebar key in a view with settings of its own, where the library's keys aren't
    /// read. Not while typing or with another window open.
    pub fn view_sidebar_key(&mut self, ctx: &egui::Context) {
        use crate::keys::Scope;
        let busy = ctx.memory(|m| m.focused().is_some())
            || self.tools.settings_open
            || self.tools.open
            || self.roots_dialog.open
            || self.shortcuts.open;
        if !busy
            && self
                .bindings
                .triggered(ctx, Scope::Library)
                .contains(&Action::ToggleSidebar)
        {
            self.toggle_sidebar();
        }
    }

    pub fn toggle_details(&mut self) {
        self.org.show_details = !self.org.show_details;
        self.save_setting("details", (self.org.show_details as u8).to_string());
    }
}

/// Second row of the top bar: search, quick filters, randomizer.
pub fn search_row(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    ui.horizontal_wrapped(|ui| {
        let id = egui::Id::unique("search-box");
        let focused = ui.memory(|m| m.has_focus(id));
        let mut text = std::mem::take(&mut app.org.search_text);
        let mut accepted = app.org.search.keys(ui, focused, id, &text);
        let resp = ui.add(
            egui::TextEdit::singleline(&mut text)
                .id(id)
                // Wider on a wide window (about half the row), never narrower than before.
                .desired_width((ui.available_width() * 0.45).clamp(380.0, 720.0))
                .hint_text("Search   artist:name  -excluded  pages:>50  title words"),
        );
        let resp = crate::keys::KeyTip::key_tip(resp, &app.bindings, Action::FocusSearch);
        let resp = if focused {
            resp
        } else {
            resp.on_hover_text(
                "artist:name  f:glasses  (short forms like the site's: a: f: m: l: …)
\n                 -word  leaves out    tag*  starts with    \"two words\"  together
\n                 /regex/  on titles    artist:/regex/  on tag names    tag:/regex/  any namespace
\n                 pages:>50  rating:>=4  fav:yes  status:unread|reading|finished
\n                 folder:name  collection:name
\n                 has:link  -has:link    source:exhentai|e-hentai|chaika|koakuma|hentainexus
\n                 lookup:waiting|review|nomatch|failed|matched
\n                 internal:auto_matched|reviewed|skipped|linked_by_hand|page_mismatch|carried_over|*  (the program's own tags; peh: for short)",
            )
        };
        if std::mem::take(&mut app.org.focus_search) {
            resp.request_focus();
        }
        if focused && ui.input(|i| i.key_pressed(Key::Escape)) {
            resp.surrender_focus();
        }
        accepted = accepted.or(app.org.search.popup(ui, "search-suggestions", &resp, focused));
        if let Some(s) = accepted {
            let (start, token) = last_token(&text);
            let neg = if token.starts_with('-') { "-" } else { "" };
            text = format!("{}{neg}{} ", &text[..start], search_term(&s));
            app.org.search.items.clear();
            resp.request_focus();
            // Put the caret at the end of the completed term.
            if let Some(mut state) = egui::TextEdit::load_state(&ctx, id) {
                let end = egui::text::CCursor::new(text.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(&ctx, id);
            }
            app.set_query(&ctx, text.clone());
        } else if resp.changed() {
            let (start, token) = last_token(&text);
            app.org.search.update(&app.conn, token, true);
            // No tag suggestions inside a /pattern/.
            if pandeh_core::search::typing_pattern(&text) {
                app.org.search.items.clear();
            }
            // Tags already typed before this one are not offered again.
            let have: Vec<(String, String)> = pandeh_core::search::parse(&text[..start])
                .into_iter()
                .filter_map(|(_, t)| match t {
                    pandeh_core::search::Term::Tag { namespace, name, prefix: false } => Some((namespace.unwrap_or_default(), name)),
                    _ => None,
                })
                .collect();
            app.org.search.drop_present(&have);
            app.set_query(&ctx, text.clone());
        }
        app.org.search_text = text;
        if !app.org.search_text.is_empty() && ui.small_button("✖").on_hover_text(app.bindings.with_key("Clear search", Action::Back)).clicked() {
            app.set_query(&ctx, String::new());
        }

        ui.separator();
        let mut changed = false;
        changed |= ui.toggle_value(&mut app.spec.favorites_only, "Favorites").changed();
        let status_label = |s: Option<Status>| match s {
            None => "Any status",
            Some(Status::Unread) => "Unread",
            Some(Status::Reading) => "In progress",
            Some(Status::Finished) => "Finished",
        };
        egui::ComboBox::from_id_salt("status").selected_text(status_label(app.spec.status)).show_ui(ui, |ui| {
            for s in [None, Some(Status::Unread), Some(Status::Reading), Some(Status::Finished)] {
                changed |= ui.selectable_value(&mut app.spec.status, s, status_label(s)).changed();
            }
        });
        let rating_label = |r: i64| if r == 0 { "Any rating".to_string() } else { format!("{r} stars and up") };
        egui::ComboBox::from_id_salt("min-rating").selected_text(rating_label(app.spec.min_rating)).show_ui(ui, |ui| {
            for r in 0..=5 {
                changed |= ui.selectable_value(&mut app.spec.min_rating, r, rating_label(r)).changed();
            }
        });
        if app.roots.len() > 1 || app.spec.root.is_some() {
            let mut roots: Vec<(i64, String)> = app.roots.values().map(|r| (r.id, if r.role == pandeh_core::db::RootRole::Inbox { format!("{} (inbox)", r.name) } else { r.name.clone() })).collect();
            roots.sort();
            let current = app.spec.root.and_then(|id| roots.iter().find(|r| r.0 == id)).map_or("All folders".to_string(), |r| r.1.clone());
            egui::ComboBox::from_id_salt("root-filter").selected_text(current).show_ui(ui, |ui| {
                changed |= ui.selectable_value(&mut app.spec.root, None, "All folders").changed();
                for (id, name) in &roots {
                    changed |= ui.selectable_value(&mut app.spec.root, Some(*id), name).changed();
                }
                ui.separator();
            });
        }
        // Among unread galleries (an inbox folder, or Unread): those new to you apart from
        // newer versions of ones you had.
        let inbox_shown = app.spec.root.and_then(|id| app.roots.get(&id)).is_some_and(|r| r.role == pandeh_core::db::RootRole::Inbox);
        if inbox_shown || app.spec.status == Some(Status::Unread) || app.spec.updated.is_some() {
            let label = |u: Option<bool>| match u {
                None => "New and updated",
                Some(false) => "New galleries",
                Some(true) => "Newer versions",
            };
            egui::ComboBox::from_id_salt("updated-filter")
                .selected_text(label(app.spec.updated))
                .show_ui(ui, |ui| {
                    for u in [None, Some(false), Some(true)] {
                        changed |= ui.selectable_value(&mut app.spec.updated, u, label(u)).changed();
                    }
                })
                .response
                .on_hover_text("New galleries: ones you never had. Newer versions: ones that replace an older copy of yours (internal:updated_copy in the search)");
        }
        if changed {
            app.filters_changed(&ctx);
        }
        // Looking at an inbox folder: its finished galleries can go to the library at once.
        if inbox_shown && ui.button("Move finished to library").on_hover_text("Every gallery in the inbox that has been read to the end").clicked() {
            let ids = pandeh_core::inbox::finished_in_inbox(&app.conn).unwrap_or_default();
            if ids.is_empty() {
                app.status = Some("Nothing in the inbox is finished.".into());
            } else {
                app.move_to_library(&ctx, ids, true);
            }
        }

        ui.separator();
        // Random opens one at once, from what the search and filters show; Shuffle makes
        // "next gallery" random too, without repeats. Their options are in Settings → Library.
        if ui.button("Random").on_hover_text(app.bindings.with_key("Open a random gallery from the list", Action::RandomGallery)).clicked() {
            app.random_gallery(&ctx);
        }
        if ui
            .selectable_label(app.org.shuffle, "Shuffle")
            .on_hover_text(app.bindings.with_key("Next gallery is a random one from the list, without repeats", Action::ToggleShuffle))
            .clicked()
        {
            app.toggle_shuffle();
        }
        if ui.selectable_label(!app.org.hide_sidebar, "Sidebar").on_hover_text(app.bindings.with_key("Collections and saved searches, on the left", Action::ToggleSidebar)).clicked() {
            app.toggle_sidebar();
        }
        if ui.selectable_label(app.org.show_details, "Details").on_hover_text(app.bindings.with_key("Tags, rating and info for the selected gallery", Action::ToggleDetails)).clicked() {
            app.toggle_details();
        }
    });
}

/// Saved searches, pinned on the left.
pub fn sidebar(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut apply: Option<String> = None;
    let mut delete: Option<i64> = None;
    let mut save = false;
    egui::Panel::left("saved_searches")
        .resizable(true)
        .default_size(170.0)
        .show(ui, |ui| {
            ui.add_space(4.0);
            crate::playlist::section(app, ui);
            crate::bulk::collections_section(app, ui);
            ui.strong("Saved searches");
            ui.add_space(2.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .max_height(ui.available_height() - 64.0)
                .show(ui, |ui| {
                    if app.org.saved.is_empty() {
                        ui.weak("None yet.");
                    }
                    for s in &app.org.saved {
                        let active = app.spec.query.trim() == s.query.trim();
                        let cross = Some("Remove this saved search");
                        let (pick, remove) =
                            crate::widgets::named_row(ui, active, &s.name, &s.query, cross);
                        if pick {
                            apply = Some(s.query.clone());
                        }
                        if remove {
                            delete = Some(s.id);
                        }
                    }
                });
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut app.org.save_name)
                    .hint_text("Name")
                    .desired_width(f32::INFINITY),
            );
            let can_save =
                !app.org.save_name.trim().is_empty() && !app.spec.query.trim().is_empty();
            save = ui
                .add_enabled(can_save, egui::Button::new("Save current search"))
                .clicked();
        });
    if let Some(q) = apply {
        app.set_query(&ctx, q);
    }
    if save {
        let _ = tags::save_search(&app.conn, app.org.save_name.trim(), app.spec.query.trim());
        app.org.save_name.clear();
        app.org.saved = tags::saved_searches(&app.conn).unwrap_or_default();
    }
    if let Some(id) = delete {
        let _ = tags::delete_saved_search(&app.conn, id);
        app.org.saved = tags::saved_searches(&app.conn).unwrap_or_default();
    }
}

/// "Rating (1 to 5, 0 clears)", from whatever keys the ratings are bound to.
fn rating_hint(keys: &crate::keys::Bindings) -> String {
    let rate: Vec<String> = (1..=5).filter_map(|n| keys.key(Action::Rate(n))).collect();
    let clear = keys
        .key(Action::Rate(0))
        .map(|k| format!(", {k} clears"))
        .unwrap_or_default();
    match rate.as_slice() {
        [] => "Rating".to_string(),
        all if all.len() == 5
            && all
                .iter()
                .zip(["1", "2", "3", "4", "5"])
                .all(|(k, d)| k == d) =>
        {
            format!("Rating (1 to 5{clear})")
        }
        all => format!("Rating ({}{clear})", all.join(", ")),
    }
}

/// The details panel's stars: your rating in half stars (a click on a star's left half
/// gives the half), colored by band as E-Hentai does, or the site's average in yellow when you have none; then the site's
/// average as a number, when known.
fn stars(ui: &mut egui::Ui, rating: f64, site: f64, site_at: i64, hint: &str) -> Option<f64> {
    let mut set = None;
    let (shown, color) = if rating > 0.0 {
        (rating, rating_color(rating))
    } else {
        (tags::half_star(site), SITE_STARS)
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for n in 0..5 {
            let fill = (shown - n as f64).clamp(0.0, 1.0) as f32;
            let (resp, value) = star_button(ui, n, fill, color, 18.0);
            resp.on_hover_text(hint);
            if let Some(v) = value {
                // Clicking the current rating clears it.
                set = Some(if v == rating { 0.0 } else { v });
            }
        }
        if site > 0.0 {
            ui.add_space(6.0);
            let when = if site_at > 0 { format!("as of {}", crate::listview::date(site_at)) } else { "when last read".to_string() };
            ui.label(egui::RichText::new(format!("{site:.2}")).color(SITE_STARS))
                .on_hover_text(format!("The site's average rating, {when} (it updates whenever the gallery's details are read from the site)"));
        }
    });
    set
}

/// Detail panel for the selected gallery: info, favorite, rating, tags.
pub fn details_panel(app: &mut App, ui: &mut egui::Ui) {
    if !app.org.show_details {
        return;
    }
    let ctx = ui.ctx().clone();
    let gid = app.current_gid();
    let _on = gid.map(pandeh_core::log::on_gallery);
    let card = gid.and_then(|id| app.card(id));
    if let Some(id) = gid {
        let stale = app
            .org
            .details_at
            .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(2));
        if app.org.details.as_ref().is_none_or(|d| d.0 != id) || stale {
            app.org.details_at = Some(std::time::Instant::now());
            let mut tags = tags::for_gallery(&app.conn, id).unwrap_or_default();
            // The worked-out markers join the internal: tags (ids below 0: never removable).
            let markers: Vec<(String, String)> = pandeh_core::status::of(&app.conn, id)
                .unwrap_or_default()
                .into_iter()
                .map(|(m, why)| (m.name().to_string(), why))
                .collect();
            for (i, (name, _)) in markers.iter().enumerate() {
                tags.push(Tag {
                    id: -1 - i as i64,
                    namespace: pandeh_core::internal::NAMESPACE.to_string(),
                    name: name.clone(),
                    source: -1,
                });
            }
            tags.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
            app.org.markers = markers;
            app.org.details = Some((
                id,
                tags,
                pandeh_core::db::sources(&app.conn, id).unwrap_or_default(),
                pandeh_core::query::site_info(&app.conn, id).unwrap_or_default(),
            ));
        }
    }
    let mut fav = false;
    let mut toggle_read = false;
    let mut rate: Option<f64> = None;
    let mut remove: Option<i64> = None;
    let mut clear: Option<bool> = None;
    let edit_tags = app.org.edit_tags;
    let mut add: Option<String> = None;
    let mut open_folder = false;
    let mut refresh = false;
    let mut delete = false;
    let mut rename_now = false;
    let mut link_add: Option<String> = None;
    let mut link_remove: Option<String> = None;
    let mut search: Option<String> = None;
    let keys = &app.bindings;
    let path_hint = match keys.key(Action::EditTitle) {
        Some(k) => format!("Where this gallery is (never changed by the app). Drag to select part of it. {k} edits the title."),
        None => "Where this gallery is (never changed by the app). Drag to select part of it.".to_string(),
    };
    let open_tip = keys.tip(Action::OpenFolder);
    let fav_label = keys.with_key("Favorite", Action::ToggleFavorite);
    let playlist_label = keys.with_key(
        "Playlist: read these in order (not kept after closing)",
        Action::TogglePlaylist,
    );
    let mut playlist = false;
    let read_tip = keys.tip(Action::ToggleUnread);
    let stars_hint = rating_hint(keys);
    let tag_tip = keys.tip(Action::QuickTag);
    // Along the bottom (a portrait window): the cover goes on the right, beside the details,
    // rather than above them where it would take most of the height.
    let along_bottom = {
        let r = ctx.content_rect();
        r.height() > r.width()
    };
    // List views without covers show the selected gallery's cover here.
    let show_cover = matches!(
        app.view,
        crate::listview::ListStyle::Minimal
            | crate::listview::ListStyle::MinimalPlus
            | crate::listview::ListStyle::Compact
    );
    crate::library::details_side(&ctx).show(ui, |ui| {
        if let Some(card) = card.clone() {
            // Delete, at the very bottom, away from everything else.
            egui::Panel::bottom("details_actions").show(ui, |ui| {
                ui.add_space(2.0);
                if ui
                    .small_button(egui::RichText::new("Delete").color(egui::Color32::from_rgb(240, 120, 100)))
                    .on_hover_text("Removes it from disk and from the library, after asking: to the Recycle Bin, or on a network share as Tools → Delete queue says")
                    .clicked()
                {
                    delete = true;
                }
            });
            if along_bottom && show_cover {
                egui::Panel::right("details_cover").resizable(false).show(ui, |ui| {
                    let h = (ui.available_height() - 8.0).clamp(60.0, 420.0);
                    ui.add_space(4.0);
                    let pic = crate::tools::cover(app, ui, card.g.id, egui::vec2(h / 1.42, h));
                    cover_marks(app, ui, &card, pic);
                });
            }
        }
        // Scrolls when there is more than fits (in a short panel along the bottom, say).
        egui::ScrollArea::vertical().id_salt("details_scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(4.0);
        let Some(card) = card else {
            ui.weak("Select a gallery to see its details.");
            return;
        };
        let g = &card.g;
        if show_cover && !along_bottom {
            // A little narrower than the space, so it can never widen the panel.
            let w = (ui.available_width() - 4.0).clamp(60.0, 240.0);
            let pic = ui.vertical_centered(|ui| crate::tools::cover(app, ui, g.id, egui::vec2(w, w * 1.42))).inner;
            cover_marks(app, ui, &card, pic);
            ui.add_space(4.0);
        }
        crate::bulk::title_editor(app, ui, g.id, &g.title);
        version_notes(app, ui, &ctx, g.id, card.newer_version);
        site_notes(app, ui, g);
        match app.gallery_path(g.id) {
            Some(path) => {
                let path = path.display().to_string();
                ui.add(egui::Label::new(egui::RichText::new(&path).weak().small()).wrap().selectable(true)).on_hover_text(&path_hint);
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Copy path").clicked() {
                        ui.ctx().copy_text(path.clone());
                    }
                    if ui.small_button("Open folder").on_hover_text(&open_tip).clicked() {
                        open_folder = true;
                    }
                    if ui.small_button("Rename on disk").on_hover_text("Rename this gallery's folder or archive (the library follows)").clicked() {
                        rename_now = true;
                    }
                    if ui
                        .small_button("Refresh")
                        .on_hover_text("Read this gallery's files again and redo its thumbnails, after changing them outside PandEH. A rescan notices files added, removed or renamed, but not a page overwritten under the same name.")
                        .clicked()
                    {
                        refresh = true;
                    }
                });
                if rename_now {
                    if let Ok(stem) = pandeh_core::rename::current_stem(&app.conn, g.id) {
                        app.bulk.rename_edit = Some((g.id, stem));
                    }
                }
                crate::bulk::rename_editor(app, ui, g);
            }
            None => {
                ui.add(egui::Label::new(egui::RichText::new(&g.folder_name).weak().small()).wrap());
            }
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            fav = heart_button(ui, g.favorite, 20.0).on_hover_text(&fav_label).clicked();
            // The playlist and collections, beside it.
            let on_list = app.playlist.contains(g.id);
            if crate::playlist::icon_button(ui, on_list, 20.0).on_hover_text(&playlist_label).clicked() {
                playlist = true;
            }
            crate::bulk::collection_icon_menu(app, ui, 20.0);
            let unread = !g.finished && g.last_read_at.is_none();
            toggle_read = ui.button(if unread { "Mark read" } else { "Mark unread" }).on_hover_text(&read_tip).clicked();
            ui.separator();
            let site_at = app.org.details.as_ref().filter(|d| d.0 == g.id).map_or(0, |d| d.3.site_rating_at);
            // Its size said beforehand, so that it goes on a line of its own where the panel
            // is too narrow for it after the rest, rather than widening the panel.
            let w = if g.site_rating > 0.0 { 136.0 } else { 96.0 };
            rate = ui.allocate_ui(egui::vec2(w, 20.0), |ui| stars(ui, g.rating, g.site_rating, site_at, &stars_hint)).inner;
        });
        let state = if g.finished {
            "finished".to_string()
        } else if g.last_read_at.is_some() {
            format!("page {} of {}", g.last_page + 1, g.page_count)
        } else {
            "unread".to_string()
        };
        // MB as E-Hentai and Windows count them (1,024 × 1,024 bytes), so the two sizes compare.
        let mb = |b: i64| b as f64 / 1_048_576.0;
        let site_size = app.org.details.as_ref().filter(|d| d.0 == g.id).map_or(0, |d| d.3.site_size);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(format!("{} pages · {:.1} MB", g.page_count, mb(g.size_bytes)));
            if site_size > 0 {
                // As internal:smaller than on site has it (folders and image downloads, sizes not ignored).
                let smaller = app.org.markers.iter().any(|(m, _)| m == pandeh_core::status::Marker::SmallerThanSite.name());
                let text = format!(" (site {:.1} MB)", mb(site_size));
                let label = if smaller { egui::RichText::new(text).color(Color32::from_rgb(240, 160, 90)) } else { egui::RichText::new(text).weak() };
                ui.label(label).on_hover_text(if smaller {
                    "Noticeably smaller than the gallery on its site (its original files' total): pages missing, or saved resized"
                } else {
                    "The gallery's size on its site: the total of its original files, as of the last time its details were read"
                });
            }
            ui.label(format!(" · {state}"));
        });
        // How often it was read to the end, when it came in, and when it was last opened.
        let date = crate::listview::date;
        let times = match g.read_count {
            0 => "never read through".to_string(),
            1 => "read once".to_string(),
            n => format!("read {n} times"),
        };
        let opened = g.last_read_at.map_or("never opened".to_string(), |t| format!("last opened {}", date(t)));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.weak(format!("{times} · added {} · {opened} · ", date(g.added_at)));
            ui.weak(format!("#{}", g.id)).on_hover_text(format!("This gallery's number in PandEH. An anonymized problem report names it by this; id:{} in the search box finds it", g.id));
        });
        // Everything here is laid out right to left with the flexible part last, so
        // it takes exactly the width left over and never pushes the panel wider.
        let links = app.org.details.as_ref().map(|d| d.2.clone()).unwrap_or_default();
        for (url, site) in &links {
            let name = pandeh_lookup::provider(site).map_or("Source", |p| p.name());
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ui.spacing().interact_size.y), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").on_hover_text("Forget this link, and the tags that came from it").clicked() {
                    link_remove = Some(url.clone());
                }
                if ui.small_button("Copy").clicked() {
                    ui.ctx().copy_text(url.clone());
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.weak(format!("{name}:"));
                    let link = egui::RichText::new(url).small().underline().color(ui.visuals().hyperlink_color);
                    if ui.add(egui::Label::new(link).truncate().sense(egui::Sense::click())).on_hover_text(format!("{url}\nClick to open in your browser")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                });
            });
        }
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), ui.spacing().interact_size.y), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can_add = !app.org.link_input.trim().is_empty();
            let add = ui.add_enabled(can_add, egui::Button::new("Add").small()).clicked();
            let field = ui.add(egui::TextEdit::singleline(&mut app.org.link_input).hint_text("Add a source link: https://e-hentai.org/g/…").desired_width(f32::INFINITY));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (add || enter) && can_add {
                link_add = Some(app.org.link_input.trim().to_string());
            }
        });
        if let Some((_, note)) = app.org.link_note.as_ref().filter(|n| n.0 == g.id) {
            ui.weak(note);
        }
        ui.horizontal_wrapped(|ui| crate::bulk::collection_menu(app, ui));
        comment_editor(app, ui, g.id);
        ui.separator();

        ui.horizontal(|ui| {
            ui.strong("Tags");
            if ui.selectable_label(app.org.edit_tags, "Edit").on_hover_text("Show a ✕ on each tag to remove it, and buttons to clear them").clicked() {
                app.org.edit_tags = !app.org.edit_tags;
                app.org.clear_tags = None;
            }
        });
        if app.org.edit_tags {
            ui.horizontal_wrapped(|ui| {
                let asked = app.org.clear_tags.filter(|c| c.0 == g.id);
                for (all, label, sure) in [(false, "Remove site tags", "Sure? Remove the site tags"), (true, "Remove all tags", "Sure? Remove every tag")] {
                    let waiting = asked.is_some_and(|c| c.1 == all);
                    let text = egui::RichText::new(if waiting { sure } else { label });
                    let hint = if all {
                        "Every tag of this gallery, yours too (not PandEH's own internal: markers). Click twice."
                    } else {
                        "The tags that came from its sites (not the ones you added, nor internal: markers). Reading its metadata again brings them back. Click twice."
                    };
                    if ui.small_button(if waiting { text.color(egui::Color32::from_rgb(240, 120, 100)) } else { text }).on_hover_text(hint).clicked() {
                        if waiting {
                            clear = Some(all);
                            app.org.clear_tags = None;
                        } else {
                            app.org.clear_tags = Some((g.id, all));
                        }
                    }
                }
            });
        }
        let id = egui::Id::unique("tag-input");
        let focused = ui.memory(|m| m.has_focus(id));
        let accepted = app.org.tag_ac.keys(ui, focused, id, &app.org.tag_input);
        let resp = ui.add(egui::TextEdit::singleline(&mut app.org.tag_input).id(id).hint_text("Add tag: artist:name").desired_width(f32::INFINITY));
        let resp = if tag_tip.is_empty() { resp } else { resp.on_hover_text(&tag_tip) };
        if std::mem::take(&mut app.org.focus_tag) {
            resp.request_focus();
        }
        let accepted = accepted.or(app.org.tag_ac.popup(ui, "tag-suggestions", &resp, focused));
        if let Some(s) = accepted {
            add = Some(s.label());
        } else if resp.changed() {
            let input = app.org.tag_input.clone();
            app.org.tag_ac.update(&app.conn, &input, false);
            // Tags the gallery has already are not offered.
            let have: Vec<(String, String)> = app.org.details.as_ref().map(|d| d.1.iter().map(|t| (t.namespace.clone(), t.name.clone())).collect()).unwrap_or_default();
            app.org.tag_ac.drop_present(&have);
        } else if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !app.org.tag_input.trim().is_empty() {
            add = Some(app.org.tag_input.clone());
        }
        if add.is_some() {
            app.org.tag_input.clear();
            app.org.tag_ac.items.clear();
            // Stay in the box so several tags can be typed in a row.
            resp.request_focus();
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let tags = app.org.details.as_ref().map(|d| d.1.as_slice()).unwrap_or_default();
            if tags.is_empty() {
                ui.weak("No tags yet.");
            }
            let mut i = 0;
            while i < tags.len() {
                let ns = &tags[i].namespace;
                let end = i + tags[i..].iter().take_while(|t| &t.namespace == ns).count();
                ui.horizontal_wrapped(|ui| {
                    ui.weak(if ns.is_empty() { "tags" } else { ns });
                    for t in &tags[i..end] {
                        let editing = edit_tags && t.namespace != "internal";
                        let text = if editing { format!("{} ✕", t.name) } else { t.name.clone() };
                        let why = (t.id < 0).then(|| app.org.markers.iter().find(|m| m.0 == t.name).map(|m| m.1.clone())).flatten().filter(|w| !w.is_empty());
                        let hint = match (editing, why) {
                            (true, _) => "Click: remove this tag".to_string(),
                            (false, Some(w)) => format!("{w}. Click: search for this"),
                            (false, None) => "Click: search for this tag. Right-click: more".to_string(),
                        };
                        let chip = ui.add(egui::Button::new(text).small()).on_hover_text(hint);
                        if chip.clicked() {
                            if editing {
                                remove = Some(t.id);
                            } else {
                                search = Some(search_term(&Suggestion { namespace: t.namespace.clone(), name: t.name.clone(), count: 0 }));
                            }
                        }
                        chip.context_menu(|ui| {
                            if ui.button("Search for this tag").clicked() {
                                search = Some(search_term(&Suggestion { namespace: t.namespace.clone(), name: t.name.clone(), count: 0 }));
                                ui.close();
                            }
                            if ui.button("Copy").clicked() {
                                ui.ctx().copy_text(t.label());
                                ui.close();
                            }
                            // Worked-out markers follow what the program knows; nothing to remove.
                            if t.id >= 0 && ui.button("Remove this tag").clicked() {
                                remove = Some(t.id);
                                ui.close();
                            }
                        });
                    }
                });
                i = end;
            }
            // Under the tags: what the Dupe Checker found for it, to settle it here.
            if let Some(id) = gid {
                crate::dupes_ui::details_notes(app, ui, &ctx, id);
            }
        });
        });
    });
    let Some(gid) = gid else { return };
    if open_folder {
        app.open_folder(gid);
    }
    if refresh {
        app.refresh_gallery(&ctx, gid);
    }
    if delete {
        app.ask_delete(vec![gid]);
    }
    if let Some(url) = link_remove {
        let summary = format!("Unlinked {url}: {}", history::what(&app.conn, &[gid]));
        let fetch = app.lookup.enabled;
        let left = history::change(&app.conn, "lookup", &summary, &[gid], |c| {
            pandeh_lookup::unlink(c, gid, &url, fetch, pandeh_core::now_ms())
        });
        app.org.link_note = match left {
            Ok(true) => {
                app.start_lookup(&ctx);
                Some((gid, "Link removed. The tags of the one left are being read, and will replace these.".to_string()))
            }
            Ok(false) => None,
            Err(e) => Some((gid, format!("Could not remove the link: {e:#}"))),
        };
        app.tags_changed(gid);
        app.cards.remove(&gid);
        app.lookup_changed();
        app.load_saved_dupes();
    }
    if let Some(url) = link_add {
        app.org.link_input.clear();
        let fetch = app.lookup.enabled;
        app.org.link_note = Some((gid, match pandeh_lookup::link_by_hand(&app.conn, gid, &url, fetch, pandeh_core::now_ms()) {
            Ok(Some(site)) if fetch => {
                app.start_lookup(&ctx);
                format!("Linked to {}. Its tags are being fetched with the online lookup.", site.name())
            }
            Ok(Some(site)) => format!("Linked to {}. Turn on online lookup (Tools → Online lookup) to fetch its tags.", site.name()),
            Ok(None) => "Link saved. PandEH cannot read tags from that site yet.".to_string(),
            Err(e) => format!("Could not save the link: {e:#}"),
        }));
        app.tags_changed(gid);
        app.cards.remove(&gid);
    }
    if fav {
        app.toggle_favorite(gid);
    }
    if playlist {
        app.playlist_toggle(gid);
    }
    if toggle_read {
        app.toggle_unread(&ctx);
    }
    if let Some(r) = rate {
        app.set_rating(gid, r);
    }
    if let Some(text) = add {
        app.add_tag(&ctx, gid, &text);
    }
    if let Some(all) = clear {
        app.clear_tags(&ctx, gid, all);
    }
    if let Some(tag_id) = remove {
        app.remove_tag(&ctx, gid, tag_id);
    }
    if let Some(q) = search {
        app.set_query(&ctx, q);
    }
}

/// Quick-tag box shown over the reader (Ctrl+T): Enter, → or Tab adds the highlighted suggestion;
/// with the list closed (Esc), Enter adds what was typed; Esc again closes the box.
pub fn quick_tag(app: &mut App, ctx: &egui::Context) {
    let Some(mut text) = app.org.quick_tag.take() else {
        return;
    };
    let Some(gid) = app.current_gid() else { return };
    let mut keep = true;
    let mut add: Option<String> = None;
    let mut open = true;
    egui::Window::new("Add tag")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_TOP, [0.0, 60.0])
        .show(ctx, |ui| {
            let id = egui::Id::unique("quick-tag-input");
            let accepted = app.org.tag_ac.keys(ui, true, id, &text);
            let resp = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .id(id)
                    .hint_text("artist:name")
                    .desired_width(280.0),
            );
            resp.request_focus();
            let accepted =
                accepted.or(app
                    .org
                    .tag_ac
                    .popup(ui, "quick-tag-suggestions", &resp, true));
            if let Some(s) = accepted {
                add = Some(s.label());
            } else if resp.changed() {
                app.org.tag_ac.update(&app.conn, &text, false);
            }
            ui.input(|i| {
                if i.key_pressed(Key::Enter) && add.is_none() && !text.trim().is_empty() {
                    add = Some(text.clone());
                }
                if i.key_pressed(Key::Escape) {
                    keep = false;
                }
            });
        });
    if let Some(t) = add {
        app.add_tag(ctx, gid, &t);
        text.clear();
        app.org.tag_ac.items.clear();
    }
    if keep && open {
        app.org.quick_tag = Some(text);
    } else {
        app.org.tag_ac.items.clear();
    }
}

/// A marker on a gallery in the library: what the site or the Dupe Checker says about it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    /// The site has a newer (longer) version (internal:newer version).
    NewVersion,
    /// A newer copy of this gallery is in the library (Dupe Checker → Newer versions, the older one).
    NewerCopy,
    /// An older copy of this gallery is in the library (Newer versions, the newer one).
    OlderCopy,
    /// This gallery is a chapter of a bigger one in the library (Newer versions, "In a bigger gallery").
    InBigger,
    /// A smaller gallery in the library is a chapter of this one.
    HoldsChapter,
    /// Dupe Checker → Duplicate galleries.
    Duplicate,
    /// Dupe Checker → Doubled pages.
    PagesTwice,
    /// Shown with its other copies as one, this many: a gallery group.
    Grouped(usize),
}

impl Mark {
    /// The label, kept short to fit beside the cover's corner and the page count.
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Mark::NewVersion => "new version".into(),
            Mark::NewerCopy => "newer copy".into(),
            Mark::OlderCopy => "older copy".into(),
            Mark::InBigger => "chapter".into(),
            Mark::HoldsChapter => "has chapter".into(),
            Mark::Duplicate => "duplicate".into(),
            Mark::PagesTwice => "doubled".into(),
            Mark::Grouped(n) => format!("{n} copies").into(),
        }
    }

    /// What clicking it shows: the Dupe Checker's list it comes from (none for the site's
    /// newer version, which is the site's, not a list here).
    pub fn hint(self) -> &'static str {
        match self {
            Mark::NewVersion => "The site has a newer version of this gallery (see Details)",
            Mark::NewerCopy | Mark::OlderCopy | Mark::InBigger | Mark::HoldsChapter => {
                "Click: show it in Dupe Checker → Newer versions"
            }
            Mark::Duplicate => "Click: show it in Dupe Checker → Duplicate galleries",
            Mark::PagesTwice => "Click: show it in Dupe Checker → Doubled pages",
            Mark::Grouped(_) => "A gallery group, shown as one: its other copies are in Details. Click: show it in Dupe Checker → Gallery groups",
        }
    }

    /// (background, text).
    fn colors(self) -> (Color32, Color32) {
        match self {
            Mark::NewVersion => (
                Color32::from_rgb(235, 175, 60),
                Color32::from_rgb(30, 22, 0),
            ),
            Mark::NewerCopy | Mark::OlderCopy => (Color32::from_gray(120), Color32::from_gray(245)),
            Mark::InBigger | Mark::HoldsChapter => {
                (Color32::from_rgb(40, 130, 130), Color32::WHITE)
            }
            Mark::Duplicate => (Color32::from_rgb(120, 90, 190), Color32::WHITE),
            Mark::PagesTwice => (Color32::from_rgb(45, 105, 175), Color32::WHITE),
            Mark::Grouped(_) => (crate::groups_ui::COLOR, Color32::WHITE),
        }
    }
}

/// Paint `marks` from `at`: one under another (`down`, each placed by `align` as for
/// [`paint_marker`]) or side by side to the right. Returns the space they took.
pub fn paint_marks(
    painter: &egui::Painter,
    marks: &[Mark],
    at: egui::Pos2,
    size: f32,
    align: egui::Align,
    down: bool,
) -> Option<egui::Rect> {
    paint_marks_each(painter, marks, at, size, align, down)
        .into_iter()
        .map(|(_, r)| r)
        .reduce(|a, b| a.union(b))
}

/// As `paint_marks`, with where each marker went (to click on).
pub fn paint_marks_each(
    painter: &egui::Painter,
    marks: &[Mark],
    at: egui::Pos2,
    size: f32,
    align: egui::Align,
    down: bool,
) -> Vec<(Mark, egui::Rect)> {
    let mut at = at;
    let mut all = Vec::new();
    for m in marks {
        let (bg, fg) = m.colors();
        let r = paint_marker(painter, at, size, align, &m.label(), bg, fg);
        if down {
            at.y = r.max.y + 3.0 + r.height() / 2.0;
        } else {
            at.x = r.max.x + 4.0;
        }
        all.push((*m, r));
    }
    all
}

/// One pill standing for several markers ("3 markers", in the first one's color), for a
/// list row with no room for them all; the details panel's cover shows each. One marker is
/// shown as itself.
pub fn paint_marks_summary(
    painter: &egui::Painter,
    marks: &[Mark],
    at: egui::Pos2,
    size: f32,
    align: egui::Align,
) -> Option<egui::Rect> {
    match marks {
        [] => None,
        [one] => paint_marks(painter, std::slice::from_ref(one), at, size, align, false),
        [first, ..] => {
            let (bg, fg) = first.colors();
            Some(paint_marker(
                painter,
                at,
                size,
                align,
                &format!("{} markers", marks.len()),
                bg,
                fg,
            ))
        }
    }
}

/// A small labeled pill. `align` places its left edge (Min), center or right edge (Max)
/// at `at`, centered on it vertically; returns its rectangle.
pub fn paint_marker(
    painter: &egui::Painter,
    at: egui::Pos2,
    size: f32,
    align: egui::Align,
    text: &str,
    bg: Color32,
    fg: Color32,
) -> egui::Rect {
    let galley = painter.layout_no_wrap(text.to_string(), crate::widgets::font(size), fg);
    let pad = egui::vec2(5.0, 1.5);
    let size = galley.size() + pad * 2.0;
    let left = match align {
        egui::Align::Min => at.x,
        egui::Align::Center => at.x - size.x / 2.0,
        egui::Align::Max => at.x - size.x,
    };
    let rect = egui::Rect::from_min_size(egui::pos2(left, at.y - size.y / 2.0), size);
    painter.rect_filled(rect, 3.0, bg);
    painter.galley(rect.min + pad, galley, fg);
    rect
}

/// A list view's markers in full, at the top right of the details panel's cover (the row
/// has room for one, or a count).
fn cover_marks(app: &mut App, ui: &egui::Ui, card: &pandeh_core::query::Card, pic: egui::Rect) {
    let marks = app.marks(card);
    paint_marks(
        ui.painter(),
        &marks,
        egui::pos2(pic.max.x - 5.0, pic.min.y + 14.0),
        10.5,
        egui::Align::Max,
        true,
    );
}

impl App {
    /// Download the newest version (`url`): opens it in the browser, and notes that it is to
    /// replace these copies, the nearest to it first.
    pub fn get_newest(&mut self, ctx: &egui::Context, copies: &[i64], url: &str) {
        let now = pandeh_core::now_ms();
        let koakuma = on_koakuma(url);
        let noted = pandeh_lookup::companion::want_newer_for(&self.conn, copies, url, now);
        self.status = Some(match noted {
            Ok(()) if self.companion.server.is_some() => {
                let which = match copies.len() {
                    1 => "this copy".to_string(),
                    n => format!("these {n} copies"),
                };
                if koakuma {
                    format!("Opened in your browser, where the companion starts the download. It replaces {which} once it's in the library.")
                } else {
                    format!("Opened in your browser: pick the archive there, then Download with PandEH. It replaces {which} once it's in the library.")
                }
            }
            Ok(()) => "Opened in your browser. The browser companion is off, so download it there yourself (Settings → Browser companion turns it on).".into(),
            Err(e) => format!("Could not note which copy it replaces: {e:#}"),
        });
        ctx.open_url(egui::OpenUrl::new_tab(url));
    }
}

/// Whether a newer version is on Koakuma, where the companion sends PandEH the pictures' list
/// and there is no archive to choose.
pub fn on_koakuma(url: &str) -> bool {
    pandeh_lookup::recognize(url).is_some_and(|(p, _)| p.site() == pandeh_lookup::schale::SITE)
}

/// Under the title in Details: the site's newer version (with its link) and the
/// other copies of the same work in the library (the site's version chain).
fn version_notes(
    app: &mut App,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    gid: i64,
    newer_version: bool,
) {
    const AMBER: Color32 = Color32::from_rgb(235, 175, 60);
    let place = pandeh_core::chain::place(&app.conn, gid).ok().flatten();
    let newest = pandeh_core::chain::newest_on_site(&app.conn, gid)
        .ok()
        .flatten();
    let off = app.tools.updates_off.contains(&gid);
    let mut turn: Option<bool> = None;
    let mut update_way = None;
    if off {
        ui.horizontal_wrapped(|ui| {
            ui.weak("Updates are off for this gallery.");
            if let Some(url) = &newest {
                ui.hyperlink_to("The site has a newer version", url)
                    .on_hover_text(url);
            }
        });
        if ui
            .small_button("Turn on updates")
            .on_hover_text(
                "Newer versions are pointed out, and downloaded by itself where that is on, again",
            )
            .clicked()
        {
            turn = Some(true);
        }
    }
    match newest {
        _ if off => {}
        Some(url) => {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(AMBER, "The site has a newer version of this gallery.");
                ui.hyperlink_to("Open the newest version", &url)
                    .on_hover_text(&url);
            });
            let koakuma = on_koakuma(&url);
            let tip = if koakuma {
                "Opens it in your browser, where the companion starts the download by itself. Pages this copy already has aren't downloaded again. \
                 Once it's in the library, your rating, tags, collections and reading place move to it, and this copy goes to the delete queue"
            } else {
                "Opens it in your browser, where the companion goes on to the archive choices: pick one, then Download with PandEH. \
                       Once it's in the library, your rating, tags, collections and reading place move to it, and this copy goes to the delete queue"
            };
            if ui
                .button("Download the newest version")
                .on_hover_text(tip)
                .clicked()
            {
                app.get_newest(ctx, &[gid], &url);
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button("Turn off updates")
                    .on_hover_text(crate::tools::UPDATES_TIP)
                    .clicked()
                {
                    turn = Some(false);
                }
                // Only E-Hentai's are downloaded by themselves.
                if koakuma {
                    return;
                }
                let button = egui::Button::new("How to update").small();
                let (resp, inner) = egui::containers::menu::MenuButton::from_button(button)
                    .ui(ui, |ui| app.update_way_menu(ui, &[gid]));
                resp.on_hover_text(crate::tools::UPDATE_WAY_TIP);
                update_way = inner.and_then(|i| i.inner);
            });
        }
        // Matched before its versions were read: the page count says so, less surely.
        None if newer_version => {
            ui.colored_label(AMBER, "The site likely has a newer version of this gallery.")
                .on_hover_text("The background update check, or Refresh linked in the Lookup view, reads its versions and gives the link to the newest.");
        }
        None => {}
    }
    if let Some(on) = turn {
        app.set_updates(ctx, vec![gid], on);
    }
    if let Some(way) = update_way {
        app.set_update_way(ctx, vec![gid], way);
    }
    let Some(place) = place.filter(|p| !p.copies.is_empty()) else {
        return;
    };
    ui.label(egui::RichText::new("Other copies of this gallery in your library:").weak());
    let mut pick: Option<i64> = None;
    for (id, title, newer) in &place.copies {
        let title = app
            .card(*id)
            .map(|c| app.shown_title(&c.g))
            .unwrap_or_else(|| title.clone());
        ui.horizontal(|ui| {
            ui.weak(if *newer { "newer" } else { "older" });
            // Cut to the panel's width (a long title would widen the panel), in full on hover.
            let link = egui::RichText::new(&title).color(ui.visuals().hyperlink_color);
            let resp = ui
                .add(
                    egui::Label::new(link)
                        .truncate()
                        .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{title}\nClick to select it"));
            if resp.clicked() {
                pick = Some(*id);
            }
        });
    }
    if ui.small_button("Compare in Newer versions").on_hover_text("Dupe Checker → Newer versions for these copies: move your data to the newest and queue the others for deletion").clicked() {
        let mut ids: Vec<i64> = place.copies.iter().map(|c| c.0).collect();
        ids.push(gid);
        app.find_dupes(ctx, Some(ids));
        app.open_dupe_checker(crate::dupes_ui::DupeTab::Versions);
    }
    // This one is an older copy: its data can go straight to the newest one.
    let newest = place.copies.iter().find(|c| c.2).map(|c| c.0);
    if let Some(newest) = newest {
        if ui
            .small_button("Use the newest copy")
            .on_hover_text("Moves your rating, favorite, tags, collections, links and reading place from this copy to the newest one, then puts this copy in the delete queue")
            .clicked()
        {
            match pandeh_core::versions::carry_over(&app.conn, gid, newest) {
                Ok(done) => {
                    let names = app.titles_of(&[gid, newest]);
                    let queue = !app.tools.queued_ids.contains(&gid);
                    let _ = history::record_carry(&app.conn, gid, newest, &done, queue, &format!("Used the newest copy: {names}"));
                    if queue {
                        app.queue_as_part(gid, pandeh_core::trash::reason::NEWER_VERSION);
                    }
                    app.status = Some(format!("Moved to the newest copy: {} tags, {} collections, {} links. This copy is in the delete queue.", done.tags, done.collections, done.links));
                    for id in [gid, newest] {
                        app.cards.remove(&id);
                        app.tags_changed(id);
                    }
                }
                Err(e) => app.status = Some(format!("Could not move the data: {e:#}")),
            }
        }
    }
    if let Some(id) = pick {
        match app.ids.iter().position(|g| *g == id) {
            Some(i) => {
                app.selected = Some(i);
                app.reveal = Some(i);
                app.multi.clear();
            }
            None => {
                app.status = Some(
                    "That copy is not in the list shown now (clear the search to see it).".into(),
                )
            }
        }
    }
}

/// Your own comment on the gallery: saved when the box loses focus (or another gallery is
/// shown), kept for Undo, and found with comment: in the search.
fn comment_editor(app: &mut App, ui: &mut egui::Ui, gid: i64) {
    let saved = app
        .org
        .details
        .as_ref()
        .filter(|d| d.0 == gid)
        .map(|d| d.3.comment.clone());
    // Another gallery: what was typed for the last one is saved first.
    if app.org.comment_edit.as_ref().is_some_and(|e| e.0 != gid) {
        save_comment(app);
    }
    match (app.org.comment_edit.as_mut(), saved) {
        (None, Some(saved)) => app.org.comment_edit = Some((gid, saved.clone(), saved)),
        (None, None) => return,
        // Changed elsewhere (a favorite note from the browser, Undo) while nothing was typed here.
        (Some(e), Some(saved)) if e.1 == e.2 && saved != e.2 => *e = (gid, saved.clone(), saved),
        _ => {}
    }
    let Some((_, text, _)) = app.org.comment_edit.as_mut() else {
        return;
    };
    let r = ui.add(
        egui::TextEdit::multiline(text)
            .hint_text("Comment")
            .desired_rows(1)
            .desired_width(f32::INFINITY),
    );
    let r = r.on_hover_text("Your own note on this gallery, found with comment:word in the search");
    // Saved on leaving the box, and on leaving the window (to the browser, say), so what
    // was typed is saved before a favorite note from there can arrive.
    if r.lost_focus() || (r.has_focus() && !ui.input(|i| i.focused)) {
        save_comment(app);
    }
}

/// Write the comment being typed, when it changed.
fn save_comment(app: &mut App) {
    let Some((gid, text, before)) = app.org.comment_edit.take() else {
        return;
    };
    let text = text.trim().to_string();
    if text == before.trim() {
        return;
    }
    if let Some(d) = app.org.details.as_mut().filter(|d| d.0 == gid) {
        d.3.comment = text.clone();
    }
    app.worker.run(move |conn| {
        let summary = format!(
            "{}: {}",
            if text.is_empty() {
                "Comment removed"
            } else {
                "Comment"
            },
            history::what(conn, &[gid])
        );
        let _ = history::change(conn, "comment", &summary, &[gid], |c| {
            pandeh_core::query::set_comment(c, gid, &text)
        });
    });
}

/// What the linked site says: its own titles (when not what is shown) and its description.
fn site_notes(app: &mut App, ui: &mut egui::Ui, g: &pandeh_core::query::GalleryRow) {
    let Some(info) = app
        .org
        .details
        .as_ref()
        .filter(|d| d.0 == g.id)
        .map(|d| d.3.clone())
    else {
        return;
    };
    let shown = app.shown_title(g);
    for (label, t) in [
        ("On the site:", &info.title),
        ("Japanese:", &info.title_jpn),
    ] {
        if !t.is_empty() && *t != shown {
            ui.horizontal_wrapped(|ui| {
                ui.weak(label);
                ui.add(
                    egui::Label::new(egui::RichText::new(t).small())
                        .wrap()
                        .selectable(true),
                );
            });
        }
    }
    if !info.description.is_empty() {
        let mut pick: Option<i64> = None;
        egui::CollapsingHeader::new("Description")
            .id_salt(("site-description", g.id))
            .default_open(true)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("site-description-scroll", g.id))
                    .max_height(180.0)
                    .show(ui, |ui| {
                        pick = description(app, ui, g.id, &info.description);
                    });
            });
        if let Some(id) = pick {
            app.jump_to_gallery(&ui.ctx().clone(), id);
        }
    }
}

impl App {
    /// Select a gallery in the library and scroll to it. Not in the list shown (a search,
    /// a filter, a collection): those are cleared first, keeping the sort.
    pub(crate) fn jump_to_gallery(&mut self, ctx: &egui::Context, gid: i64) {
        self.lookup.open = false;
        self.downloads.open = false;
        self.doubles.open = false;
        self.ai.open = false;
        if let Some(i) = self.ids.iter().position(|x| *x == gid) {
            self.selected = Some(i);
            self.anchor = Some(i);
            self.reveal = Some(i);
            self.multi.clear();
            return;
        }
        let s = &self.spec;
        // One you hid: hidden galleries are shown until turned off again (View).
        let hidden = self.tools.hidden_ids.contains(&gid);
        let sort = if s.sort == pandeh_core::query::SortKey::Collection {
            pandeh_core::query::SortKey::Added
        } else {
            s.sort
        };
        self.spec = pandeh_core::query::ListSpec {
            sort,
            desc: s.desc,
            seed: s.seed,
            show_hidden: s.show_hidden,
            show_hidden_galleries: s.show_hidden_galleries || hidden,
            ..Default::default()
        };
        self.org.search_text.clear();
        self.multi.clear();
        self.reveal_gid = Some(gid);
        self.status = Some(if hidden {
            "Search and filters cleared, and hidden galleries shown (View), to show that gallery: it is hidden.".into()
        } else {
            "Search and filters cleared to show that gallery.".into()
        });
        self.refresh_list(ctx);
    }
}

/// A description's text split into plain text and web links (`true`), in order. A link runs
/// to the next space; punctuation closing a sentence or a bracket after it is left out.
fn split_links(text: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = ["https://", "http://"]
        .iter()
        .filter_map(|p| rest.find(p))
        .min()
    {
        let tail = &rest[at..];
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        let mut url = &tail[..end];
        // A closing bracket stays when the link opened it ("…/Title_(series)").
        while let Some(c) = url.chars().last() {
            let opened = |open: char| url.matches(open).count() >= url.matches(c).count();
            let keep = match c {
                ')' => opened('('),
                ']' => opened('['),
                '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '>' => false,
                _ => true,
            };
            if keep {
                break;
            }
            url = &url[..url.len() - c.len_utf8()];
        }
        if at > 0 {
            out.push((false, &rest[..at]));
        }
        out.push((true, url));
        rest = &tail[url.len()..];
    }
    if !rest.is_empty() {
        out.push((false, rest));
    }
    out
}

/// The galleries here linked to the E-Hentai or ExHentai gallery a link points at (another
/// one than `this`): newest first. Read again every few seconds while shown.
fn linked_here(app: &App, ui: &egui::Ui, this: i64, links: &[&str]) -> Vec<Vec<(i64, String)>> {
    let id = egui::Id::unique(("description-links", this));
    let now = ui.input(|i| i.time);
    if let Some((at, found)) =
        ui.data(|d| d.get_temp::<(f64, std::sync::Arc<Vec<Vec<(i64, String)>>>)>(id))
    {
        if now - at < 5.0 && found.len() == links.len() {
            return (*found).clone();
        }
    }
    let found: Vec<Vec<(i64, String)>> = links
        .iter()
        .map(|url| {
            let Some((gid, _)) = pandeh_core::chain::gallery_ids(url) else { return Vec::new() };
            let pattern = format!("%/g/{gid}/%");
            app.conn
                .prepare_cached(
                    "SELECT DISTINCT g.id, g.display_title FROM gallery_sources s JOIN galleries g ON g.id=s.gallery_id
                      WHERE s.url LIKE ?1 AND g.missing=0 AND g.id<>?2 ORDER BY g.id DESC",
                )
                .and_then(|mut st| st.query_map(pandeh_core::rusqlite::params![pattern, this], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
                .unwrap_or_default()
        })
        .collect();
    ui.data_mut(|d| d.insert_temp(id, (now, std::sync::Arc::new(found.clone()))));
    found
}

/// The uploader's description with its links clickable, and after a link to an E-Hentai or
/// ExHentai gallery that is in the library, a link to it here. Gives the gallery clicked.
fn description(app: &mut App, ui: &mut egui::Ui, this: i64, text: &str) -> Option<i64> {
    let lines: Vec<Vec<(bool, &str)>> = text.lines().map(split_links).collect();
    let links: Vec<&str> = lines
        .iter()
        .flatten()
        .filter(|p| p.0)
        .map(|p| p.1)
        .collect();
    if links.is_empty() {
        ui.add(
            egui::Label::new(egui::RichText::new(text).small())
                .wrap()
                .selectable(true),
        );
        return None;
    }
    let here = linked_here(app, ui, this, &links);
    // As tight as plain text: one wrapped row per line.
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut pick = None;
    let mut n = 0;
    for line in &lines {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if line.is_empty() {
                ui.label(egui::RichText::new(" ").small());
            }
            for (is_link, part) in line {
                if !is_link {
                    ui.add(
                        egui::Label::new(egui::RichText::new(*part).small())
                            .wrap()
                            .selectable(true),
                    );
                    continue;
                }
                ui.add(
                    egui::Hyperlink::from_label_and_url(egui::RichText::new(*part).small(), *part)
                        .open_in_new_tab(true),
                );
                for (id, title) in here.get(n).into_iter().flatten() {
                    let shown = app
                        .card(*id)
                        .map(|c| app.shown_title(&c.g))
                        .unwrap_or_else(|| title.clone());
                    // A frameless button, not a label: a label's text can be selected, and a
                    // click that moves a little selects text instead of clicking.
                    let link = egui::RichText::new("[in library]")
                        .small()
                        .color(ui.visuals().hyperlink_color);
                    ui.add_space(4.0);
                    let button = egui::Button::new(link)
                        .frame(false)
                        .min_size(egui::Vec2::ZERO);
                    if ui
                        .add(button)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!("{shown}\nClick to go to it"))
                        .clicked()
                    {
                        pick = Some(*id);
                    }
                }
                n += 1;
            }
        });
    }
    pick
}

#[cfg(test)]
mod tests {
    #[test]
    fn links_are_found_in_a_description() {
        let parts = super::split_links(
            "Part 1: https://e-hentai.org/g/123/abc/. Next (https://example.com/a_(b)) end",
        );
        assert_eq!(
            parts,
            [
                (false, "Part 1: "),
                (true, "https://e-hentai.org/g/123/abc/"),
                (false, ". Next ("),
                (true, "https://example.com/a_(b)"),
                (false, ") end")
            ]
        );
        assert_eq!(super::split_links("no links"), [(false, "no links")]);
        assert_eq!(super::split_links("http://x.org"), [(true, "http://x.org")]);
    }
}
