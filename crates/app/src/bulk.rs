//! Multi-selection and bulk edits, the tag manager, collections, title
//! editing and the file watcher.

use crate::{App, Event};
use eframe::egui::{self, Color32, Key};
use pandeh_core::collections::{self, Collection};
use pandeh_core::history;
use pandeh_core::query::SortKey;
use pandeh_core::tags::{self, Suggestion};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const RED: Color32 = Color32::from_rgb(240, 120, 100);

/// The bulk rename window's contents: the galleries, where names come from, and the preview.
pub struct RenamePlan {
    pub source: pandeh_core::rename::NameSource,
    pub ids: Vec<i64>,
    pub rows: Vec<pandeh_core::rename::Proposal>,
}

#[derive(Default)]
pub struct BulkUi {
    pub collections: Vec<Collection>,
    new_collection: String,
    confirm_delete: Option<i64>,

    pub manager_open: bool,
    manager_ns: Option<String>,
    manager_filter: String,
    manager_rows: Option<(Vec<(String, i64)>, Vec<(i64, Suggestion)>)>,
    /// Tag being renamed and the edit text.
    renaming: Option<(i64, String)>,
    confirm_tag_delete: Option<i64>,

    /// Title being edited in the detail panel.
    pub title_edit: Option<(i64, String)>,
    /// A gallery whose folder or archive is being renamed, and the new name.
    pub rename_edit: Option<(i64, String)>,
    /// The bulk rename window: what would be renamed to what.
    pub rename_plan: Option<RenamePlan>,
    /// The naming template as being edited in the bulk rename window.
    rename_template: Option<String>,
    /// The rename was running last frame: when it stops, the preview is read again.
    rename_was_running: bool,
    /// A bulk rename (or its undoing) is running in the background.
    pub rename_running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    bulk_tag: String,
    bulk_remove: bool,

    watcher: Option<notify::RecommendedWatcher>,
    /// What the watcher saw change (no paths: something, it can't say what).
    watch_rx: Option<mpsc::Receiver<Vec<PathBuf>>>,
    /// What it reported that has not been scanned yet.
    touched: Touched,
    /// Downloads taken in on their own, and when that was done: the watcher reports those too.
    looked_at: Vec<(PathBuf, Option<Instant>)>,
    last_auto_scan: Option<Instant>,
    /// Minutes between fallback rescans (0 = off). Change notifications are unreliable on network shares.
    pub rescan_minutes: u64,
}

/// Changes in the library folders since the last look through them.
#[derive(Default)]
struct Touched {
    paths: HashMap<PathBuf, Instant>,
    /// Something changed that has no path here (see `Touched::MOST`).
    more: bool,
    last: Option<Instant>,
}

impl Touched {
    /// Beyond this many paths it is a big change, whatever they are.
    const MOST: usize = 2000;
    /// A change this long after a download was taken in is another one: its file is only
    /// reported a moment later than it happened.
    const LATE: Duration = Duration::from_secs(2);

    fn add(&mut self, paths: Vec<PathBuf>, now: Instant) {
        self.more |= paths.is_empty() || self.paths.len() > Self::MOST;
        self.last = Some(now);
        if !self.more {
            self.paths.extend(paths.into_iter().map(|p| (p, now)));
        }
    }

    /// Leave out what is explained by the downloads taken in: their files, what is in them,
    /// and the folder they are in (reported too, as its list of files changed).
    fn without(&mut self, looked_at: &[(PathBuf, Option<Instant>)]) {
        use pandeh_core::scan::is_inside;
        let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
        for (file, done) in looked_at {
            let Some(done) = done else { continue };
            let folder = file.parent().map(text).unwrap_or_default();
            let file = text(file);
            self.paths.retain(|p, at| {
                let p = text(p);
                let its =
                    is_inside(&file, &p) || (is_inside(&folder, &p) && is_inside(&p, &folder));
                !(its && *at <= *done + Self::LATE)
            });
        }
        if self.paths.is_empty() && !self.more {
            self.last = None;
        }
    }
}

impl BulkUi {
    fn drain_watcher(&mut self) {
        if let Some(rx) = &self.watch_rx {
            let now = Instant::now();
            for paths in rx.try_iter() {
                self.touched.add(paths, now);
            }
        }
    }

    /// A look through the whole library begins: whatever changed until now, it sees.
    pub fn forget_touched(&mut self) {
        self.drain_watcher();
        self.touched = Touched::default();
        self.looked_at.clear();
    }

    /// These downloads are about to be taken in on their own.
    pub fn taking_in(&mut self, files: &[PathBuf]) {
        // Those before are still reported for a moment.
        self.looked_at
            .retain(|x| x.1.is_none_or(|t| t.elapsed() < Duration::from_secs(60)));
        self.looked_at
            .extend(files.iter().map(|f| (f.clone(), None)));
    }

    /// A scan ended: of some downloads only, or of everything.
    pub fn scanned(&mut self, files_only: bool) {
        let now = Instant::now();
        for (_, done) in &mut self.looked_at {
            done.get_or_insert(now);
        }
        if !files_only {
            self.last_auto_scan = Some(now);
        }
    }
}

impl App {
    /// Galleries that bulk actions apply to: the multi-selection, else the current gallery.
    pub fn targets(&self) -> Vec<i64> {
        if self.multi.is_empty() {
            self.current_gid().into_iter().collect()
        } else {
            self.multi.iter().copied().collect()
        }
    }

    /// Mouse selection: plain click selects one, Ctrl toggles, Shift selects a range.
    pub fn click_select(&mut self, idx: usize, ctrl: bool, shift: bool) {
        if shift {
            let from = self.anchor.or(self.selected).unwrap_or(idx);
            self.select_range(from, idx);
        } else if ctrl {
            if self.multi.is_empty() {
                // Start from the tile that was already selected.
                if let Some(prev) = self.selected.and_then(|i| self.ids.get(i)) {
                    self.multi.insert(*prev);
                }
            }
            let gid = self.ids[idx];
            if !self.multi.remove(&gid) {
                self.multi.insert(gid);
            }
            self.anchor = Some(idx);
        } else {
            self.multi.clear();
            self.anchor = Some(idx);
        }
        self.selected = Some(idx);
    }

    pub fn select_range(&mut self, from: usize, to: usize) {
        self.anchor = Some(from);
        self.multi.clear();
        let (lo, hi) = (
            from.min(to),
            from.max(to).min(self.ids.len().saturating_sub(1)),
        );
        self.multi.extend(self.ids[lo..=hi].iter().copied());
    }

    /// Something changed many rows: drop caches and requery.
    pub fn data_changed(&mut self, ctx: &egui::Context) {
        self.cards.clear();
        self.gtags.clear();
        self.doubles.preferred.clear();
        // A sign-in may have come from the browser companion.
        self.lookup.has_session.clear();
        self.tags_changed_all();
        self.bulk.manager_rows = None;
        self.tools_invalidate();
        self.refresh_groups();
        // Duplicate groups go by tags too (language, "already uploaded").
        if self.tools.dupes.is_some() {
            self.load_saved_dupes();
        }
        self.lookup_changed();
        self.ai_changed();
        self.bulk.collections = collections::list(&self.conn).unwrap_or_default();
        self.refresh_list(ctx);
    }

    /// Run a bulk write in the background, then refresh.
    fn bulk_write(
        &self,
        ctx: &egui::Context,
        f: impl FnOnce(&mut pandeh_core::rusqlite::Connection) + Send + 'static,
    ) {
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        self.worker.run(move |conn| {
            f(conn);
            let _ = tx.send(Event::DataChanged);
            ctx.request_repaint();
        });
    }

    /// Favorite key on a selection: favorite all, unless all already are.
    pub fn favorite_targets(&mut self, ctx: &egui::Context) {
        let ids = self.targets();
        if let [gid] = ids[..] {
            return self.toggle_favorite(gid);
        }
        let all = self.all_are(&ids, "favorite<>0");
        self.bulk_write(ctx, move |conn| {
            let before = history::capture(conn, &ids).ok();
            if let Ok(tx) = conn.transaction() {
                for id in &ids {
                    let _ = tags::set_favorite(&tx, *id, !all);
                }
                let _ = tx.commit();
            }
            let summary = format!(
                "{}: {}",
                if all { "Not favorites" } else { "Favorites" },
                history::what(conn, &ids)
            );
            remember(conn, "favorite", &summary, &ids, before);
        });
    }

    pub fn rate_targets(&mut self, ctx: &egui::Context, rating: f64) {
        let ids = self.targets();
        if let [gid] = ids[..] {
            return self.set_rating(gid, rating);
        }
        self.bulk_write(ctx, move |conn| {
            let before = history::capture(conn, &ids).ok();
            if let Ok(tx) = conn.transaction() {
                for id in &ids {
                    let _ = tags::set_rating(&tx, *id, rating);
                }
                let _ = tx.commit();
            }
            remember(
                conn,
                "rating",
                &format!(
                    "Rated {}: {}",
                    tags::rating_text(rating),
                    history::what(conn, &ids)
                ),
                &ids,
                before,
            );
        });
    }

    /// Read/unread for the current gallery or the selection: everything becomes unread,
    /// unless it all already is, in which case it becomes read.
    pub fn toggle_unread(&mut self, ctx: &egui::Context) {
        let ids = self.targets();
        if ids.is_empty() {
            return;
        }
        let all_unread = self.all_are(&ids, "finished=0 AND last_read_at IS NULL");
        self.set_read_state(ctx, !all_unread);
    }

    /// Mark the current gallery or the selection read or unread.
    pub fn set_read_state(&mut self, ctx: &egui::Context, unread: bool) {
        let ids = self.targets();
        if ids.is_empty() {
            return;
        }
        let now = pandeh_core::now_ms();
        self.patch_shown(&ids, |g| {
            if unread {
                g.finished = false;
                g.last_read_at = None;
                g.last_page = 0;
            } else {
                g.finished = true;
                g.last_read_at.get_or_insert(now);
            }
        });
        self.status = Some(format!(
            "Marked {} as {}",
            ids.len(),
            if unread { "unread" } else { "read" }
        ));
        self.bulk_write(ctx, move |conn| {
            let summary = format!(
                "Marked {}: {}",
                if unread { "unread" } else { "read" },
                history::what(conn, &ids)
            );
            let _ = history::change_mut(conn, "read", &summary, &ids, |c| {
                tags::set_read_state(c, &ids, unread)
            });
        });
    }

    pub fn tag_targets(&mut self, ctx: &egui::Context, text: &str, remove: bool) {
        let ids = self.targets();
        let (ns, name) = tags::split(text);
        if name.is_empty() || ids.is_empty() {
            return;
        }
        self.bulk_write(ctx, move |conn| {
            let label = if ns.is_empty() {
                name.clone()
            } else {
                format!("{ns}:{name}")
            };
            let summary = format!(
                "Tag {} {label}: {}",
                if remove { "removed" } else { "added" },
                history::what(conn, &ids)
            );
            let _ = history::change_mut(conn, "tags", &summary, &ids, |c| {
                if remove {
                    tags::remove_many(c, &ids, &ns, &name)
                } else {
                    tags::add_many(c, &ids, &ns, &name)
                }
            });
        });
    }

    pub fn add_targets_to_collection(&mut self, ctx: &egui::Context, collection: i64) {
        let ids = self.targets();
        self.bulk_write(ctx, move |conn| {
            let name: String = conn
                .query_row(
                    "SELECT name FROM collections WHERE id=?1",
                    [collection],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            let summary = format!("Added to {name}: {}", history::what(conn, &ids));
            let _ = history::change(conn, "collection", &summary, &ids, |c| {
                collections::add(c, collection, &ids)
            });
        });
    }

    pub fn view_collection(&mut self, ctx: &egui::Context, id: Option<i64>) {
        self.spec.collection = id;
        match id {
            Some(_) => {
                self.spec.sort = SortKey::Collection;
                self.spec.desc = false;
            }
            None if self.spec.sort == SortKey::Collection => {
                self.spec.sort = SortKey::Added;
                self.spec.desc = true;
            }
            None => {}
        }
        self.multi.clear();
        self.filters_changed(ctx);
    }

    pub fn start_title_edit(&mut self) {
        if let Some(gid) = self.current_gid() {
            if let Some(card) = self.card(gid) {
                self.bulk.title_edit = Some((gid, card.g.title.clone()));
                if !self.org.show_details {
                    self.toggle_details();
                }
            }
        }
    }

    /// (Re)start watching the library folders for changes.
    pub fn watch_roots(&mut self, ctx: &egui::Context) {
        use notify::Watcher;
        self.bulk.watcher = None;
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let roots: Vec<std::path::PathBuf> =
            self.roots.values().map(|r| (&r.path).into()).collect();
        let handler = move |res: notify::Result<notify::Event>| {
            // A download saving its pages would otherwise start one scan after another.
            // (An event without a path says that some were missed.)
            let own = |e: &notify::Event| {
                !e.paths.is_empty()
                    && e.paths
                        .iter()
                        .all(|p| pandeh_core::scan::only_temporary(&roots, p))
            };
            if let Some(e) = res.ok().filter(|e| !e.kind.is_access() && !own(e)) {
                let _ = tx.send(e.paths);
                ctx.request_repaint_after(Duration::from_secs(3));
            }
        };
        let Ok(mut watcher) = notify::recommended_watcher(handler) else {
            return;
        };
        for root in self.roots.values() {
            // A root that cannot be watched (offline, or a share without notifications) is covered by the periodic rescan.
            let _ = watcher.watch(
                std::path::Path::new(&root.path),
                notify::RecursiveMode::Recursive,
            );
        }
        self.bulk.watcher = Some(watcher);
        self.bulk.watch_rx = Some(rx);
    }

    /// Start a scan when the watcher saw changes settle, or the fallback interval passed.
    pub fn poll_watcher(&mut self, ctx: &egui::Context) {
        self.bulk.drain_watcher();
        if self.args.no_scan || self.roots.is_empty() {
            return;
        }
        if self.scan.is_some() {
            return;
        }
        if self.bulk.touched.last.is_some() {
            self.bulk.touched.without(&self.bulk.looked_at);
        }
        let last = self.bulk.touched.last;
        let settled = last.is_some_and(|t| t.elapsed() >= Duration::from_secs(3));
        let interval = Duration::from_secs(self.bulk.rescan_minutes * 60);
        let due = self.bulk.rescan_minutes > 0
            && self
                .bulk
                .last_auto_scan
                .get_or_insert_with(Instant::now)
                .elapsed()
                >= interval;
        if settled || due {
            self.bulk.last_auto_scan = Some(Instant::now());
            self.scan_by_itself(ctx);
        } else if last.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        } else if self.bulk.rescan_minutes > 0 {
            // A slow heartbeat so the fallback rescan fires even when the app sits idle.
            ctx.request_repaint_after(Duration::from_secs(30));
        }
    }
}

/// Collections list, shown at the top of the sidebar.
pub fn collections_section(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut view: Option<Option<i64>> = None;
    let mut delete: Option<i64> = None;
    ui.strong("Collections");
    if ui
        .selectable_label(app.spec.collection.is_none(), "All galleries")
        .clicked()
    {
        view = Some(None);
    }
    for c in &app.bulk.collections {
        let active = app.spec.collection == Some(c.id);
        let asked = app.bulk.confirm_delete == Some(c.id);
        let name = format!("{}  ({})", c.name, c.count);
        let cross = (!asked).then_some("Delete this collection");
        let (pick, delete_it) = crate::widgets::named_row(ui, active, &name, "", cross);
        if pick {
            view = Some(Some(c.id));
        }
        if delete_it {
            app.bulk.confirm_delete = Some(c.id);
        }
        // Under the name: beside it, the panel is too narrow for both.
        if app.bulk.confirm_delete == Some(c.id) {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button(egui::RichText::new("Really delete").color(RED))
                    .on_hover_text("Deletes the collection, not its galleries")
                    .clicked()
                {
                    delete = Some(c.id);
                }
                if ui.small_button("Cancel").clicked() {
                    app.bulk.confirm_delete = None;
                }
            });
        }
    }
    // No button beside the box: anything wider than the panel would make it grow every frame.
    let edit = ui.add(
        egui::TextEdit::singleline(&mut app.bulk.new_collection)
            .hint_text("New collection (Enter)")
            .desired_width(f32::INFINITY),
    );
    let create = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if create && !app.bulk.new_collection.trim().is_empty() {
        let name = app.bulk.new_collection.trim().to_string();
        if let Ok(cid) = collections::create(&app.conn, &name) {
            let _ = history::record_collection(
                &app.conn,
                &format!("Collection created: {name}"),
                cid,
                serde_json::Value::Null,
            );
        }
        app.bulk.new_collection.clear();
        app.bulk.collections = collections::list(&app.conn).unwrap_or_default();
    }
    if let Some(id) = delete {
        let before = history::capture_collection(&app.conn, id).unwrap_or_default();
        let name = before["name"].as_str().unwrap_or_default().to_string();
        if collections::delete(&app.conn, id).is_ok() {
            let _ = history::record_collection(
                &app.conn,
                &format!("Collection deleted: {name}"),
                id,
                before,
            );
        }
        app.bulk.confirm_delete = None;
        app.bulk.collections = collections::list(&app.conn).unwrap_or_default();
        if app.spec.collection == Some(id) {
            view = Some(None);
        }
    }
    if let Some(v) = view {
        app.bulk.confirm_delete = None;
        app.view_collection(&ctx, v);
    }
    ui.separator();
}

/// "Add to collection" menu, for the current gallery or the selection.
pub fn collection_menu(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut add: Option<i64> = None;
    let mut remove = false;
    ui.menu_button("Add to collection", |ui| {
        if app.bulk.collections.is_empty() {
            ui.weak("Create a collection in the sidebar first.");
        }
        for c in &app.bulk.collections {
            if ui.button(&c.name).clicked() {
                add = Some(c.id);
                ui.close();
            }
        }
    });
    if app.spec.collection.is_some() {
        remove = ui.button("Remove from this collection").clicked();
    }
    if let Some(c) = add {
        app.add_targets_to_collection(&ctx, c);
    }
    if let (true, Some(c)) = (remove, app.spec.collection) {
        let ids = app.targets();
        app.bulk_write(&ctx, move |conn| {
            let name: String = conn
                .query_row("SELECT name FROM collections WHERE id=?1", [c], |r| {
                    r.get(0)
                })
                .unwrap_or_default();
            let summary = format!("Removed from {name}: {}", history::what(conn, &ids));
            let _ = history::change(conn, "collection", &summary, &ids, |cn| {
                collections::remove(cn, c, &ids)
            });
        });
    }
}

/// The same menu as `collection_menu`, from a small icon (two stacked cards) beside the
/// favorite heart: pick a collection to add the gallery (or selection) to.
pub fn collection_icon_menu(app: &mut App, ui: &mut egui::Ui, size: f32) {
    let ctx = ui.ctx().clone();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let color = if resp.hovered() {
        egui::Color32::from_gray(170)
    } else {
        egui::Color32::from_gray(95)
    };
    let card = egui::vec2(size * 0.5, size * 0.62);
    let stroke = egui::Stroke::new((size * 0.09).max(1.3), color);
    for k in [0.0, 1.0] {
        let min = rect.center() - card / 2.0
            + egui::vec2(-size * 0.1 + k * size * 0.2, size * 0.08 - k * size * 0.16);
        ui.painter().rect_stroke(
            egui::Rect::from_min_size(min, card),
            2.0,
            stroke,
            egui::StrokeKind::Middle,
        );
    }
    let resp = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Add to a collection");
    let mut add: Option<i64> = None;
    egui::Popup::menu(&resp).show(|ui| {
        if app.bulk.collections.is_empty() {
            ui.weak("Create a collection in the sidebar first.");
        }
        for c in &app.bulk.collections {
            if ui.button(&c.name).clicked() {
                add = Some(c.id);
                ui.close();
            }
        }
    });
    if let Some(c) = add {
        app.add_targets_to_collection(&ctx, c);
    }
}

/// Move the selected gallery earlier/later while viewing a collection in its own order.
pub fn shift_in_collection(app: &mut App, ctx: &egui::Context, delta: i64) {
    let (Some(c), Some(gid), SortKey::Collection) =
        (app.spec.collection, app.current_gid(), app.spec.sort)
    else {
        return;
    };
    if let Some(sel) = app.selected {
        let moved = sel as i64 + delta;
        if moved >= 0 && (moved as usize) < app.ids.len() {
            app.selected = Some(moved as usize);
        }
    }
    app.bulk_write(ctx, move |conn| {
        let _ = collections::shift(conn, c, gid, delta);
    });
}

/// Title line of the detail panel, editable with F2.
pub fn title_editor(app: &mut App, ui: &mut egui::Ui, gid: i64, title: &str) {
    let ctx = ui.ctx().clone();
    match app.bulk.title_edit.take() {
        Some((id, mut text)) if id == gid => {
            let edit = ui.add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY));
            edit.request_focus();
            let (enter, esc) =
                ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
            if enter && !text.trim().is_empty() {
                let title = pandeh_core::meta::typed_title(&text);
                app.cards.remove(&gid);
                app.bulk_write(&ctx, move |conn| {
                    let summary = format!("Title set to {title}: {}", history::what(conn, &[gid]));
                    let _ = history::change(conn, "title", &summary, &[gid], |c| {
                        tags::set_title(c, gid, &title)
                    });
                });
            } else if !esc {
                app.bulk.title_edit = Some((id, text));
            }
        }
        _ => {
            let label = ui.add(
                egui::Label::new(egui::RichText::new(title).strong().size(15.0))
                    .wrap()
                    .sense(egui::Sense::click()),
            );
            if label
                .on_hover_cursor(egui::CursorIcon::Text)
                .on_hover_text("Click to edit the title (F2)")
                .clicked()
            {
                app.bulk.title_edit = Some((gid, title.to_string()));
            }
        }
    }
}

/// Renaming the selected gallery's folder or archive on disk (the detail panel's
/// "Rename on disk"). Offers the title shown when it is not just read from the
/// name (a site's title, or one set by hand), the way names usually go.
pub fn rename_editor(app: &mut App, ui: &mut egui::Ui, g: &pandeh_core::query::GalleryRow) {
    let Some((id, mut text)) = app.bulk.rename_edit.take() else {
        return;
    };
    if id != g.id {
        return;
    }
    let ext = if g.kind == pandeh_core::scan::KIND_ARCHIVE {
        g.folder_name
            .rfind('.')
            .map(|i| g.folder_name[i..].to_string())
            .unwrap_or_default()
    } else {
        String::new()
    };
    ui.horizontal(|ui| {
        let edit = ui
            .add(egui::TextEdit::singleline(&mut text).desired_width(ui.available_width() - 40.0));
        if !edit.has_focus() && !ui.ctx().memory(|m| m.focused().is_some()) {
            edit.request_focus();
        }
        ui.label(egui::RichText::new(&ext).weak());
    });
    let safe = pandeh_core::rename::safe_file_name(&text);
    if !safe.is_empty() && safe != text.trim() {
        ui.weak(format!("Saved as: {safe}{ext}"));
    }
    let (enter, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
    let mut go = enter;
    let mut keep = !esc;
    ui.horizontal_wrapped(|ui| {
        go |= ui
            .add_enabled(!safe.is_empty(), egui::Button::new("Rename").small())
            .clicked();
        let derived = pandeh_core::meta::default_title(&g.folder_name);
        if g.title != derived
            && !g.title.is_empty()
            && ui
                .small_button("Use the title")
                .on_hover_text(&g.title)
                .clicked()
        {
            text = g.title.clone();
        }
        if ui.small_button("Cancel").clicked() {
            keep = false;
        }
    });
    if go && !safe.is_empty() {
        let old_stem = pandeh_core::rename::current_stem(&app.conn, g.id).unwrap_or_default();
        let before = history::capture(&app.conn, &[g.id]).unwrap_or_default();
        match pandeh_core::rename::rename_by_hand(&app.conn, g.id, &text) {
            // The same name: nothing was renamed, so nothing to keep for Undo.
            Ok(name) if name == g.folder_name => {
                app.tools.message = Some("The name is unchanged.".into());
            }
            Ok(name) => {
                let _ = history::record_files(
                    &app.conn,
                    &format!("Renamed {} to {name}", g.folder_name),
                    &[g.id],
                    before,
                    serde_json::json!({ "rename": [g.id, old_stem] }),
                );
                app.tools.message = Some(format!("Renamed to {name}"));
                app.cards.remove(&g.id);
                let ctx = ui.ctx().clone();
                app.data_changed(&ctx);
            }
            Err(e) => {
                app.tools.message = Some(format!("Could not rename: {e:#}"));
                app.bulk.rename_edit = Some((id, text));
            }
        }
        return;
    }
    if keep {
        app.bulk.rename_edit = Some((id, text));
    }
}

/// Right-hand panel when several galleries are selected.
pub fn bulk_panel(app: &mut App, ui: &mut egui::Ui) {
    if !app.org.show_details {
        return;
    }
    let ctx = ui.ctx().clone();
    let n = app.multi.len();
    let mut fav = false;
    let mut rate: Option<i64> = None;
    let mut tag: Option<String> = None;
    let mut clear = false;
    let mut open_rename = false;
    let mut set_read: Option<bool> = None;
    let mut updates: Option<(Vec<i64>, bool)> = None;
    let mut update_way = None;
    let mut hide = false;
    let mut group: Option<bool> = None;
    use crate::keys::Action;
    let keys = &app.bindings;
    let fav_hint = format!(
        "Favorite all; if all already are, clears it{}",
        keys.key(Action::ToggleFavorite)
            .map(|k| format!("`nShortcut: {k}"))
            .unwrap_or_default()
    );
    let rate_hints: Vec<String> = (0..=5u8)
        .map(|r| keys.with_key(&Action::Rate(r).label(), Action::Rate(r)))
        .collect();
    let tag_tip = keys.tip(Action::QuickTag);
    let clear_tip = keys.tip(Action::Back);
    crate::library::details_side(&ctx).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("bulk_scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(format!("{n} galleries selected")).strong().size(15.0));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            fav = ui.button("Favorite").on_hover_text(&fav_hint).clicked();
            for r in 0..=5 {
                if ui.small_button(r.to_string()).on_hover_text(&rate_hints[r as usize]).clicked() {
                    rate = Some(r);
                }
            }
        });
        ui.separator();
        ui.strong("Tags");
        let edit = ui.add(egui::TextEdit::singleline(&mut app.bulk.bulk_tag).hint_text("artist:name").desired_width(f32::INFINITY));
        let edit = if tag_tip.is_empty() { edit } else { edit.on_hover_text(&tag_tip) };
        if std::mem::take(&mut app.org.focus_tag) {
            edit.request_focus();
        }
        ui.checkbox(&mut app.bulk.bulk_remove, "Remove this tag instead of adding it");
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let label = if app.bulk.bulk_remove { format!("Remove from {n}") } else { format!("Add to {n}") };
        if (ui.button(label).clicked() || enter) && !app.bulk.bulk_tag.trim().is_empty() {
            tag = Some(std::mem::take(&mut app.bulk.bulk_tag));
            edit.request_focus();
        }
        ui.separator();
        collection_menu(app, ui);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui.button("Mark read").clicked() {
                set_read = Some(false);
            }
            if ui.button("Mark unread").clicked() {
                set_read = Some(true);
            }
            let all_hidden = app.multi.iter().all(|id| app.tools.hidden_ids.contains(id));
            let resp = ui.button(if all_hidden { "Unhide" } else { "Hide" }).on_hover_text("Hidden galleries are left out of the library and the Dupe Checker, and passed over while reading. Nothing is moved or deleted; View → Show hidden galleries shows them grayed out");
            hide = crate::keys::KeyTip::key_tip(resp, &app.bindings, crate::keys::Action::HideGallery).clicked();
            let picked: Vec<i64> = app.multi.iter().copied().collect();
            let resp = ui.button("Group these").on_hover_text(crate::groups_ui::TOGETHER_TIP);
            if crate::keys::KeyTip::key_tip(resp, &app.bindings, Action::GroupGalleries).clicked() {
                group = Some(true);
            }
            if picked.iter().any(|id| app.groups.of(*id).is_some()) && ui.button("Ungroup").on_hover_text(crate::groups_ui::UNGROUP_TIP).clicked() {
                group = Some(false);
            }
            let (label, on) = app.updates_label(&picked);
            if ui.button(label).on_hover_text(crate::tools::UPDATES_TIP).clicked() {
                updates = Some((picked.clone(), on));
            }
            if !on {
                let menu = ui.menu_button("How to update", |ui| app.update_way_menu(ui, &picked));
                menu.response.on_hover_text(crate::tools::UPDATE_WAY_TIP);
                update_way = menu.inner.flatten().map(|way| (picked, way));
            }
        });
        ui.separator();
        if ui.button("Rename on disk").on_hover_text("Rename the selected galleries' folders and archives, with a preview first").clicked() {
            open_rename = true;
        }
        clear = ui.button("Clear selection").on_hover_text(&clear_tip).clicked();
        });
    });
    if hide {
        app.toggle_hidden(&ctx);
    }
    match group {
        Some(true) => app.group_selected(&ctx),
        Some(false) => {
            let ids = app.targets();
            app.ungroup(&ctx, ids);
        }
        None => {}
    }
    if let Some((ids, on)) = updates {
        app.set_updates(&ctx, ids, on);
    }
    if let Some((ids, way)) = update_way {
        app.set_update_way(&ctx, ids, way);
    }
    if fav {
        app.favorite_targets(&ctx);
    }
    if let Some(r) = rate {
        app.rate_targets(&ctx, r as f64);
    }
    if let Some(t) = tag {
        let remove = app.bulk.bulk_remove;
        app.tag_targets(&ctx, &t, remove);
    }
    if let Some(unread) = set_read {
        app.set_read_state(&ctx, unread);
    }
    if open_rename {
        let ids = app.targets();
        app.bulk.rename_plan = pandeh_core::rename::propose(
            &app.conn,
            &ids,
            &pandeh_core::rename::NameSource::ShownTitle,
        )
        .ok()
        .map(|rows| RenamePlan {
            source: pandeh_core::rename::NameSource::ShownTitle,
            ids,
            rows,
        });
    }
    if clear {
        app.multi.clear();
    }
}

/// Renaming the selected galleries on disk: where the names come from, every
/// old → new name (and why some are left alone) before anything changes, and
/// undoing the last batch.
pub fn rename_window(app: &mut App, ctx: &egui::Context) {
    use pandeh_core::rename::{self, NameSource};
    use std::sync::atomic::Ordering;
    if app.bulk.rename_plan.is_none() {
        return;
    }
    let running = app.bulk.rename_running.load(Ordering::Relaxed);
    // Just finished: the names changed, so the preview is read again (and shows what is left).
    if app.bulk.rename_was_running && !running {
        if let Some(plan) = app.bulk.rename_plan.as_mut() {
            plan.rows = rename::propose(&app.conn, &plan.ids, &plan.source).unwrap_or_default();
        }
    }
    app.bulk.rename_was_running = running;
    let last = rename::last_batch(&app.conn).ok().flatten();
    let mut open = true;
    let mut go = false;
    let mut undo = None;
    let mut source_changed = None;
    let mut want_help = false;
    egui::Window::new("Rename on disk").open(&mut open).default_size([720.0, 460.0]).show(ctx, |ui| {
        let Some(plan) = app.bulk.rename_plan.as_ref() else { return };
        ui.horizontal(|ui| {
            ui.label("New names from:");
            let template = match &plan.source {
                NameSource::Template(t) => t.clone(),
                _ => rename::saved_template(&app.conn),
            };
            egui::ComboBox::from_id_salt("rename source").selected_text(plan.source.label()).show_ui(ui, |ui| {
                for s in [NameSource::ShownTitle, NameSource::Template(template.clone())] {
                    let same = std::mem::discriminant(&plan.source) == std::mem::discriminant(&s);
                    if ui.selectable_label(same, s.label()).clicked() && !same {
                        source_changed = Some(s);
                    }
                }
            });
            want_help |= ui.small_button("?").on_hover_text("Help: Renaming on disk").clicked();
        });
        // The template, edited here; the preview follows on Enter or Preview (each preview
        // looks at every new name on disk, so not on every key).
        if let NameSource::Template(_) = plan.source {
            let mut text = app.bulk.rename_template.get_or_insert_with(|| match &plan.source {
                NameSource::Template(t) => t.clone(),
                _ => String::new(),
            }).clone();
            ui.horizontal(|ui| {
                let edit = ui.add(egui::TextEdit::singleline(&mut text).desired_width(ui.available_width() - 150.0).font(egui::TextStyle::Monospace));
                let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui.button("Preview").clicked() || entered {
                    source_changed = Some(NameSource::Template(text.clone()));
                }
                if ui.small_button("Default").on_hover_text(rename::DEFAULT_TEMPLATE).clicked() {
                    text = rename::DEFAULT_TEMPLATE.to_string();
                    source_changed = Some(NameSource::Template(text.clone()));
                }
            });
            app.bulk.rename_template = Some(text);
            ui.weak("{event} {circle} {artist} {title} {parody} {language} {extras}, and {original} for the name as it is. Brackets left empty go.");
        }
        let will = plan.rows.iter().filter(|p| p.new.is_ok()).count();
        ui.label(format!("{will} of {} will be renamed; the rest are left as they are.", plan.rows.len()));
        ui.separator();
        use crate::widgets::Col;
        const COLS: [Col; 2] = [
            Col { label: "Now", width: 360.0, flex: false, sort: Some(true), hide: false },
            Col { label: "New name", width: 360.0, flex: true, sort: Some(true), hide: false },
        ];
        let plan_rows = plan.rows.clone();
        let (places, sort) = app.list_header(ui, "rename-preview", &COLS);
        let mut rows: Vec<&rename::Proposal> = plan_rows.iter().collect();
        let new_text = |p: &rename::Proposal| match &p.new {
            Ok(new) => format!("→ {new}"),
            Err(why) => format!("left alone: {why}"),
        };
        if let Some((col, high_first)) = sort {
            rows.sort_by(|a, b| {
                let o = if col == 0 { a.old.to_lowercase().cmp(&b.old.to_lowercase()) } else { new_text(a).to_lowercase().cmp(&new_text(b).to_lowercase()) };
                if high_first { o.reverse() } else { o }
            });
        }
        let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
        egui::ScrollArea::vertical().max_height(ui.available_height() - 70.0).auto_shrink([false, false]).show(ui, |ui| {
            for (i, p) in rows.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::hover());
                if i % 2 == 1 {
                    ui.painter().rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
                }
                let cells = [(p.old.clone(), places[0].0, places[0].1, weak), (new_text(p), places[1].0, places[1].1, if p.new.is_ok() { text } else { weak })];
                crate::lookup_ui::paint_row(ui, rect, false, false, &cells);
                resp.on_hover_text(format!("{}\n{}", p.old, new_text(p)));
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            if running {
                crate::widgets::spinner(ui);
                ui.label("Renaming…");
            } else {
                go = ui.add_enabled(will > 0, egui::Button::new(format!("Rename {will}"))).clicked();
            }
            if let Some((batch, n, at)) = last {
                ui.separator();
                ui.weak(format!("Last bulk rename: {n} galler{} on {}", if n == 1 { "y" } else { "ies" }, pandeh_core::log::stamp(at)));
                if ui.add_enabled(!running, egui::Button::new("Undo it")).on_hover_text("Put those galleries back to their old names").clicked() {
                    undo = Some(batch);
                }
            }
        });
    });
    if let Some(s) = source_changed {
        if let NameSource::Template(t) = &s {
            let _ = rename::save_template(&app.conn, t);
            app.bulk.rename_template = Some(t.clone());
        }
        if let Some(plan) = app.bulk.rename_plan.as_mut() {
            plan.rows = rename::propose(&app.conn, &plan.ids, &s).unwrap_or_default();
            plan.source = s;
        }
    }
    let job = if go {
        app.bulk
            .rename_plan
            .as_ref()
            .map(|p| (None, p.rows.clone()))
    } else {
        undo.map(|b| (Some(b), Vec::new()))
    };
    if let Some((undo_batch, rows)) = job {
        let (tx, flag, c) = (
            app.events_tx.clone(),
            app.bulk.rename_running.clone(),
            ctx.clone(),
        );
        flag.store(true, Ordering::Relaxed);
        app.bulk.rename_was_running = true;
        app.worker.run(move |conn| {
            let result = match undo_batch {
                Some(b) => rename::undo_batch(conn, b).map(|o| (o, "Put back")),
                None => rename::apply(conn, &rows).map(|o| {
                    let ids: Vec<i64> = rows.iter().map(|r| r.gallery_id).collect();
                    let summary = format!("Bulk rename: {}", history::what(conn, &ids));
                    let _ = history::record_files(
                        conn,
                        &summary,
                        &ids,
                        serde_json::json!([]),
                        serde_json::json!({ "rename_batch": o.batch }),
                    );
                    (o, "Renamed")
                }),
            };
            let msg = match result {
                Ok((o, verb)) if o.failed.is_empty() => format!(
                    "{verb} {} galler{}.",
                    o.renamed,
                    if o.renamed == 1 { "y" } else { "ies" }
                ),
                Ok((o, verb)) => {
                    let first = o
                        .failed
                        .iter()
                        .take(3)
                        .map(|(n, why)| format!("{n}: {why}"))
                        .collect::<Vec<_>>()
                        .join("; ");
                    format!(
                        "{verb} {}; {} could not be ({first}{})",
                        o.renamed,
                        o.failed.len(),
                        if o.failed.len() > 3 { "; …" } else { "" }
                    )
                }
                Err(e) => format!("Bulk rename failed: {e:#}"),
            };
            flag.store(false, Ordering::Relaxed);
            let _ = tx.send(Event::Message(msg));
            let _ = tx.send(Event::DataChanged);
            c.request_repaint();
        });
    }
    if want_help {
        app.open_help("renaming");
    }
    if !open {
        app.bulk.rename_plan = None;
        app.bulk.rename_template = None;
    }
}

/// Tag manager: browse by namespace with counts, rename, merge, delete.
pub fn tag_manager(app: &mut App, ctx: &egui::Context) {
    if !app.bulk.manager_open {
        return;
    }
    if app.bulk.manager_rows.is_none() {
        let ns = app.bulk.manager_ns.clone();
        app.bulk.manager_rows = Some((
            tags::namespaces(&app.conn).unwrap_or_default(),
            tags::browse(&app.conn, ns.as_deref(), &app.bulk.manager_filter, 500)
                .unwrap_or_default(),
        ));
    }
    let (namespaces, rows) = app.bulk.manager_rows.clone().unwrap_or_default();
    let mut open = true;
    let mut reload = false;
    let mut search: Option<String> = None;
    let mut rename: Option<(i64, String)> = None;
    let mut delete: Option<i64> = None;
    let mut reimport = false;
    egui::Window::new("Tag manager").open(&mut open).default_size([640.0, 520.0]).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label("Filter");
            reload |= ui.add(egui::TextEdit::singleline(&mut app.bulk.manager_filter).desired_width(200.0)).changed();
            ui.separator();
            reimport = ui.button("Re-import from folder names").on_hover_text("Re-derives titles and imported tags from folder names for every gallery. Tags you added and titles you edited are kept.").clicked();
        });
        ui.separator();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(150.0);
                if ui.selectable_label(app.bulk.manager_ns.is_none(), "All namespaces").clicked() {
                    app.bulk.manager_ns = None;
                    reload = true;
                }
                for (ns, count) in &namespaces {
                    let label = format!("{}  ({count})", if ns.is_empty() { "(none)" } else { ns.as_str() });
                    if ui.selectable_label(app.bulk.manager_ns.as_deref() == Some(ns.as_str()), label).clicked() {
                        app.bulk.manager_ns = Some(ns.clone());
                        reload = true;
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                use crate::widgets::Col;
                const COLS: [Col; 3] = [
                    Col { label: "Tag", width: 240.0, flex: true, sort: Some(true), hide: false },
                    Col { label: "Namespace", width: 100.0, flex: false, sort: Some(true), hide: false },
                    Col { label: "Galleries", width: 70.0, flex: false, sort: Some(false), hide: false },
                ];
                const BUTTONS_W: f32 = 170.0;
                let (places, sort) = ui.allocate_ui(egui::vec2((ui.available_width() - BUTTONS_W).max(200.0), 20.0), |ui| app.list_header(ui, "tag-manager", &COLS)).inner;
                let mut rows: Vec<&(i64, tags::Suggestion)> = rows.iter().collect();
                if let Some((col, high_first)) = sort {
                    rows.sort_by(|(_, a), (_, b)| {
                        let o = match col {
                            0 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                            1 => a.namespace.cmp(&b.namespace).then(a.name.cmp(&b.name)),
                            _ => a.count.cmp(&b.count),
                        };
                        if high_first { o.reverse() } else { o }
                    });
                }
                let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if rows.is_empty() {
                        ui.weak("No tags here.");
                    }
                    for (i, (id, tag)) in rows.iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
                        if i % 2 == 1 {
                            ui.painter().rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
                        }
                        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(4.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                        match &mut app.bulk.renaming {
                            Some((rid, edit_text)) if rid == id => {
                                let ui = &mut row;
                                let edit = ui.add(egui::TextEdit::singleline(edit_text).desired_width(240.0));
                                edit.request_focus();
                                ui.label(tag.count.to_string());
                                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                                if ui.button("Save").on_hover_text("If a tag with this name exists, the two are merged").clicked() || enter {
                                    rename = Some((*id, edit_text.clone()));
                                }
                                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                                    rename = Some((*id, String::new()));
                                }
                            }
                            _ => {
                                let cells = [
                                    (tag.name.clone(), places[0].0, places[0].1, ui.visuals().hyperlink_color),
                                    (if tag.namespace.is_empty() { "(none)".to_string() } else { tag.namespace.clone() }, places[1].0, places[1].1, weak),
                                    (tag.count.to_string(), places[2].0, places[2].1, text),
                                ];
                                crate::lookup_ui::paint_row(ui, rect, false, resp.hovered(), &cells);
                                if resp.on_hover_text("Click to search for this tag").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    search = Some(tag.label());
                                }
                                let at = egui::Rect::from_min_max(egui::pos2(rect.max.x - BUTTONS_W, rect.min.y), rect.max);
                                let mut buttons = ui.new_child(egui::UiBuilder::new().max_rect(at.shrink2(egui::vec2(4.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
                                if app.bulk.confirm_tag_delete == Some(*id) {
                                    if buttons.small_button("Cancel").clicked() {
                                        app.bulk.confirm_tag_delete = None;
                                    }
                                    if buttons.small_button(egui::RichText::new("Really delete").color(RED)).on_hover_text("Removes the tag from every gallery").clicked() {
                                        delete = Some(*id);
                                    }
                                } else if buttons.small_button("Delete").on_hover_text("Removes the tag from every gallery").clicked() {
                                    app.bulk.confirm_tag_delete = Some(*id);
                                }
                                if app.bulk.confirm_tag_delete != Some(*id) && buttons.small_button("Rename / merge").clicked() {
                                    app.bulk.renaming = Some((*id, tag.label()));
                                }
                            }
                        }
                    }
                });
            });
        });
    });
    if !open {
        app.bulk.manager_open = false;
    }
    if reload {
        app.bulk.manager_rows = None;
    }
    if let Some(label) = search {
        let (ns, name) = tags::split(&label);
        let term = if name.contains(' ') {
            format!("{}:\"{name}\"", if ns.is_empty() { "tag" } else { &ns })
        } else {
            format!("{}:{name}", if ns.is_empty() { "tag" } else { &ns })
        };
        app.set_query(ctx, term);
    }
    if let Some((id, text)) = rename {
        app.bulk.renaming = None;
        if !text.trim().is_empty() {
            let (ns, name) = tags::split(&text);
            app.bulk_write(ctx, move |conn| {
                let ids = tag_holders(conn, id);
                let old: String = conn.query_row("SELECT CASE namespace WHEN '' THEN name ELSE namespace || ':' || name END FROM tags WHERE id=?1", [id], |r| r.get(0)).unwrap_or_default();
                let summary = format!("Tag renamed {old} to {text}: {}", history::what(conn, &ids));
                let _ = history::change_mut(conn, "tags", &summary, &ids, |c| tags::rename(c, id, &ns, &name));
            });
        }
    }
    if let Some(id) = delete {
        app.bulk.confirm_tag_delete = None;
        app.bulk_write(ctx, move |conn| {
            let ids = tag_holders(conn, id);
            let old: String = conn.query_row("SELECT CASE namespace WHEN '' THEN name ELSE namespace || ':' || name END FROM tags WHERE id=?1", [id], |r| r.get(0)).unwrap_or_default();
            let summary = format!("Tag deleted {old}: {}", history::what(conn, &ids));
            let _ = history::change_mut(conn, "tags", &summary, &ids, |c| tags::delete(c, id));
        });
    }
    if reimport {
        app.job(
            ctx,
            "Reading titles and tags from the folder names again",
            crate::jobs::MANY,
            |conn| pandeh_core::meta::reimport_names(conn),
            |app, ctx, result| {
                app.status = Some(match result {
                    Ok(s) => match s.why {
                        None => format!("Read the names of {} galleries again.", s.done),
                        Some(why) => format!(
                            "Read the names of {} galleries again; {} could not be ({why}).",
                            s.done, s.failed
                        ),
                    },
                    Err(e) => format!("Reading the names again stopped: {e:#}"),
                });
                app.data_changed(ctx);
            },
        );
    }
}

/// The galleries that have a tag (to keep their state before renaming or deleting it).
fn tag_holders(conn: &pandeh_core::rusqlite::Connection, tag_id: i64) -> Vec<i64> {
    let Ok(mut st) = conn.prepare("SELECT gallery_id FROM gallery_tags WHERE tag_id=?1") else {
        return Vec::new();
    };
    st.query_map([tag_id], |r| r.get(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Keep a bulk change for Tools → Undo, with the state captured before it.
fn remember(
    conn: &pandeh_core::rusqlite::Connection,
    kind: &str,
    summary: &str,
    ids: &[i64],
    before: Option<serde_json::Value>,
) {
    if let Some(b) = before {
        let _ = history::record_change(conn, kind, summary, ids, b);
    }
}
impl App {
    /// Right-click → Reset page progress: these galleries open at the first page next time.
    pub fn reset_page(&mut self, ctx: &egui::Context, ids: Vec<i64>) {
        let n = ids.len();
        self.job(
            ctx,
            format!("Resetting the page progress of {n} galleries"),
            n,
            move |conn| {
                let summary = format!("Page progress reset: {}", history::what(conn, &ids));
                let done = history::change_steps(conn, "read", &summary, &ids, &ids, |c, g| {
                    tags::reset_page(c, *g)
                });
                (ids, done)
            },
            move |app, _, (ids, done)| {
                app.patch_shown(&ids, |g| g.last_page = 0);
                app.status = Some(match done {
                    Err(e) => format!("Could not reset the page progress: {e:#}"),
                    Ok(_) if n == 1 => "Opens at the first page next time.".to_string(),
                    Ok(s) => format!("{} galleries open at the first page next time.", s.done),
                });
            },
        );
    }

    /// `patch_gallery` for many: only those in memory (the others are read when shown).
    fn patch_shown(&mut self, ids: &[i64], f: impl Fn(&mut pandeh_core::query::GalleryRow)) {
        let read = self.reader.as_ref().map(|r| r.g.id);
        for id in ids {
            if self.cards.contains_key(id) || read == Some(*id) {
                self.patch_gallery(*id, &f);
            }
        }
    }

    /// Whether `is` (SQL on galleries) holds for every one of these, in one question to the
    /// database rather than a gallery read for each.
    fn all_are(&self, ids: &[i64], is: &str) -> bool {
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        self.conn
            .query_row(
                &format!("SELECT COUNT(*) FROM galleries WHERE id IN ({list}) AND {is}"),
                [],
                |r| r.get::<_, i64>(0),
            )
            .is_ok_and(|n| n as usize == ids.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_watcher_says_nothing_new_about_a_download_just_taken_in() {
        let inbox = PathBuf::from("lib").join("Unread");
        let (file, folder) = (inbox.join("Paper Boats.zip"), inbox.join("Paper Lanterns"));
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let taken = [(file.clone(), Some(at(2))), (folder.clone(), Some(at(2)))];
        let after = |changes: &[(&PathBuf, u64)], taken: &[(PathBuf, Option<Instant>)]| {
            let mut t = Touched::default();
            for (p, s) in changes {
                t.add(vec![(*p).clone()], at(*s));
            }
            t.without(taken);
            t.last.is_some()
        };
        let page = folder.join("001.jpg");
        assert!(!after(
            &[(&file, 1), (&inbox, 1), (&page, 1), (&folder, 3)],
            &taken
        ));
        // Not taken in yet, changed again since, or something else beside them.
        assert!(after(&[(&file, 1)], &[(file.clone(), None)]));
        assert!(after(&[(&file, 9)], &taken));
        assert!(after(&[(&file, 1), (&inbox.join("By Hand"), 1)], &taken));
        assert!(after(&[(&PathBuf::from("lib"), 1)], &taken));
        // Something, but the watcher can't say what; and very much at once.
        let mut t = Touched::default();
        t.add(Vec::new(), at(1));
        t.without(&taken);
        assert!(t.last.is_some());
        let mut t = Touched::default();
        for i in 0..=Touched::MOST + 1 {
            t.add(vec![folder.join(i.to_string())], at(1));
        }
        t.without(&taken);
        assert!(t.last.is_some() && t.paths.len() <= Touched::MOST + 1);
    }
}
