//! The Doubled pages view: galleries with their pages in them twice (two copies of a
//! download merged into one folder), and removing the extra copies.

use crate::widgets::{count, galleries};
use crate::{App, Event};
use eframe::egui;
use pandeh_core::doubles::{self, Checked, Copy, Doubled, Keep, Stage};
use pandeh_core::scan::KIND_FOLDER;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct DoublesUi {
    pub open: bool,
    /// Settings → Dupe Checker: older copies replaced by the newer copy by themselves, where
    /// the site's version history says so (read once from the settings).
    pub(crate) auto_versions: Option<bool>,
    /// When that was last looked at (every few minutes, and after each search).
    pub(crate) auto_versions_at: Option<std::time::Instant>,
    /// The list, once found (after each scan).
    pub rows: Option<Vec<Doubled>>,
    pub(crate) selected: Option<i64>,
    /// Scroll the chosen row into view once (after a library marker was clicked).
    pub(crate) scroll_to: bool,
    /// Galleries of a change just undone: their group or pair is chosen once the lists,
    /// being read again, have it back.
    pub(crate) go_to: Option<Vec<i64>>,
    /// Opened from AI check for a group's compare: closing the compare (Esc, or deciding
    /// the group) goes back there, as does the view's Back button.
    pub(crate) back_to_ai: bool,
    /// The group picked in Duplicate galleries and the pair in Newer versions (arrow keys
    /// move them, Enter compares).
    pub(crate) dupes_at: usize,
    pub(crate) versions_at: usize,
    /// Newer versions as last drawn: the picked row, `versions_at` and the pair there.
    pub(crate) versions_shown: (usize, usize, Option<(i64, i64)>),
    /// Rows picked for the right-click menu (Ctrl and Shift add), and where a Shift range
    /// starts: duplicate groups (by their galleries), version pairs, doubled galleries.
    pub(crate) dupes_picked: std::collections::HashSet<Vec<i64>>,
    pub(crate) dupes_anchor: Option<Vec<i64>>,
    /// Rows picked in Newer versions: (the newest copy, whether it holds chapters).
    pub(crate) versions_picked: std::collections::HashSet<(i64, bool)>,
    pub(crate) versions_anchor: Option<(i64, bool)>,
    /// What the site says of each pair (older, newer), read as the list is sorted.
    pub(crate) versions_site: std::collections::HashMap<(i64, i64), pandeh_core::chain::Says>,
    /// The version on the site newer than all copies of a row (by its newest copy), read then too.
    pub(crate) versions_newest: std::collections::HashMap<i64, String>,
    pub(crate) picked: std::collections::HashSet<i64>,
    pub(crate) picked_anchor: Option<i64>,
    /// Newer versions shows only this kind.
    pub(crate) versions_filter: crate::dupes_ui::VersionsFilter,
    /// How Duplicate galleries and Newer versions are sorted (and high to low first), read
    /// from the settings when first needed.
    /// The preference rules for which duplicate to keep (read once), and each group's
    /// choice (by its ids), worked out when first shown.
    pub(crate) prefer: Option<pandeh_core::dupes::Prefer>,
    pub(crate) preferred: std::collections::HashMap<Vec<i64>, Option<(i64, String)>>,
    pub(crate) list_sorts: Option<(
        (crate::dupes_ui::GroupSort, bool),
        (crate::dupes_ui::PairSort, bool),
    )>,
    /// Remove copies asked for these galleries only (the right-click menu), not all.
    pub(crate) confirm_ids: Option<Vec<i64>>,
    /// The selected gallery's sets of identical pages.
    sets: Option<(i64, Checked, Vec<Vec<Copy>>)>,
    /// "Remove copies in every folder gallery" waiting for its confirmation.
    pub(crate) confirm_all: bool,
    /// Its "yes, I mean it" box.
    confirm_tick: bool,
    /// List the sets that repeat pictures on purpose too.
    pub(crate) show_on_purpose: bool,
    /// The list sorted by a column: (column, highest or Z first).
    sort: Option<(usize, bool)>,
    /// One gallery's identical pages compared side by side.
    pub(crate) pages_view: Option<PagesView>,
    /// The pages of the gallery last looked at: (gallery, its pages).
    pages: Option<(i64, Vec<pandeh_core::query::PageRow>)>,
    /// The compared pages at full resolution (read from the files, kept in memory only)
    /// instead of from the thumbnail cache; None until read from the settings.
    pub(crate) full_res: Option<bool>,
    /// Duplicate galleries compared: how tall the pages are drawn (Page size); None until read.
    pub(crate) compare_h: Option<f32>,
    /// What of the user's is on each gallery shown (App::user_data_text), until the lists change.
    pub(crate) data_text: HashMap<i64, String>,
    /// "Check Duplicate Images" on chosen galleries: only those are shown, with any copies.
    pub(crate) focus: Option<Focus>,
    /// Full-resolution pages being read (None) or read, by (gallery, page).
    full_loaded: Arc<std::sync::Mutex<HashMap<(i64, i64), Option<pandeh_core::decode::Rgba>>>>,
    /// Their textures, for the set on screen only.
    full_tex: HashMap<(i64, i64), egui::TextureHandle>,
    /// Galleries whose copies are being removed (each removal on a thread of its own: the
    /// others' buttons stay usable meanwhile).
    pub removing: std::collections::HashSet<i64>,
    /// Galleries whose copies were removed: searched again once the rescan has their new page counts.
    pub research: Vec<i64>,
    /// Which tab of the Dupe Checker is shown.
    pub tab: crate::dupes_ui::DupeTab,
    /// Duplicate galleries open side by side.
    pub compare: Option<crate::dupes_ui::Compare>,
    /// Files are being checked: (which pass, galleries checked, of how many).
    pub progress: Option<(Stage, usize, usize)>,
    /// The check is running, and whether to look again when it is done.
    checking: Arc<AtomicBool>,
    again: Arc<AtomicBool>,
}

impl App {
    /// Look for doubled galleries again, on a thread of its own: what was found before
    /// is listed at once, then new candidates' files are compared (folders that are
    /// online), the list growing as they are.
    pub fn refresh_doubles(&mut self) {
        if self.doubles.checking.swap(true, Ordering::SeqCst) {
            // One is running: it looks again when it is done.
            self.doubles.again.store(true, Ordering::SeqCst);
            return;
        }
        let (tx, ctx, db_path) = (
            self.events_tx.clone(),
            self.egui_ctx.clone(),
            self.db_path.clone(),
        );
        let roots: HashMap<i64, PathBuf> = self
            .roots
            .iter()
            .filter(|(id, _)| !self.offline.contains(id))
            .map(|(id, r)| (*id, PathBuf::from(&r.path)))
            .collect();
        let (checking, again) = (self.doubles.checking.clone(), self.doubles.again.clone());
        let repaint = move || {
            if let Some(c) = &ctx {
                c.request_repaint();
            }
        };
        std::thread::Builder::new()
            .name("doubles".into())
            .spawn(move || {
                let send = |conn: &pandeh_core::rusqlite::Connection,
                            progress: Option<(Stage, usize, usize)>| {
                    if let Ok(rows) = doubles::find(conn) {
                        let _ = tx.send(Event::Doubles(rows, progress));
                    }
                    repaint();
                };
                loop {
                    again.store(false, Ordering::SeqCst);
                    let Ok(conn) = pandeh_core::db::open(&db_path) else {
                        break;
                    };
                    send(&conn, None);
                    let mut last = Instant::now();
                    let result = doubles::verify(&conn, &roots, &mut |stage, done, total| {
                        if done == 0 || done == total || last.elapsed() > Duration::from_millis(500)
                        {
                            send(&conn, Some((stage, done, total)));
                            last = Instant::now();
                        }
                        true
                    });
                    match result {
                        Ok(n) if n > 0 => pandeh_core::log::info(
                            "doubles",
                            format!("Compared the same-size pages of {n} galleries"),
                        ),
                        Ok(_) => {}
                        Err(e) => pandeh_core::log::warn(
                            "doubles",
                            format!("Comparing pages failed: {e:#}"),
                        ),
                    }
                    send(&conn, None);
                    if !again.load(Ordering::SeqCst) {
                        break;
                    }
                }
                checking.store(false, Ordering::SeqCst);
            })
            .expect("spawning the doubled pages check");
    }

    /// How many galleries have doubled pages, as far as checked (for the top bar).
    pub fn doubles_count(&self) -> usize {
        self.doubles.rows.as_ref().map_or(0, |r| {
            r.iter()
                .filter(|d| d.merged && d.checked != Checked::Size)
                .count()
        })
    }

    /// Remove the extra copies of these galleries' pages (folders only), then rescan.
    fn remove_copies(&mut self, ids: Vec<i64>, keep: Keep) {
        let share_trash = self.tools.share_trash_folder;
        let roots: Vec<(i64, PathBuf)> = self
            .roots
            .iter()
            .map(|(id, r)| (*id, PathBuf::from(&r.path)))
            .collect();
        let (tx, ctx, db_path) = (
            self.events_tx.clone(),
            self.egui_ctx.clone(),
            self.db_path.clone(),
        );
        self.doubles.removing.extend(ids.iter().copied());
        let asked = ids.clone();
        // On a thread of its own: deleting on a share can be slow, and nothing else should wait for it.
        std::thread::spawn(move || {
            let conn = match pandeh_core::db::open(&db_path) {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(Event::DoublesFixed(
                        asked,
                        Vec::new(),
                        format!("Could not remove the copies: {e:#}"),
                    ));
                    return;
                }
            };
            let conn = &conn;
            let (mut removed, mut different, mut fixed, mut errors) =
                (0, 0, Vec::new(), Vec::new());
            for gid in ids {
                let Ok(root_id) =
                    conn.query_row("SELECT root_id FROM galleries WHERE id=?1", [gid], |r| {
                        r.get::<_, i64>(0)
                    })
                else {
                    continue;
                };
                let Some(root) = roots
                    .iter()
                    .find(|(id, _)| *id == root_id)
                    .map(|(_, p)| p.clone())
                else {
                    continue;
                };
                match doubles::remove_copies(
                    conn,
                    gid,
                    &root,
                    keep,
                    pandeh_core::trash::mode_for(&root, share_trash),
                ) {
                    Ok(r) => {
                        removed += r.removed;
                        different += r.different;
                        if r.removed > 0 {
                            fixed.push(gid);
                        }
                    }
                    Err(e) => errors.push(format!("{e:#}")),
                }
            }
            let mut msg = format!(
                "Removed {removed} cop{} from {}.",
                if removed == 1 { "y" } else { "ies" },
                galleries(fixed.len())
            );
            if different > 0 {
                msg.push_str(&format!(" {different} pages the same size as another but different pictures were left alone."));
            }
            if let Some(e) = errors.first() {
                msg.push_str(&format!(" {} failed, first: {e}", errors.len()));
            }
            pandeh_core::log::info("doubles", msg.clone());
            let _ = tx.send(Event::DoublesFixed(asked, fixed, msg));
            if let Some(c) = &ctx {
                c.request_repaint();
            }
        });
    }

    /// Copies were removed: rescan, and search those galleries again once it is done.
    pub fn doubles_fixed(
        &mut self,
        ctx: &egui::Context,
        asked: Vec<i64>,
        fixed: Vec<i64>,
        msg: String,
    ) {
        for g in &asked {
            self.doubles.removing.remove(g);
        }
        self.doubles.sets = None;
        self.status = Some(msg);
        self.doubles.research.extend(fixed);
        if self.scan.is_some() {
            self.downloads.rescan = true;
        } else {
            self.scan_by_itself(ctx);
        }
    }

    /// After a scan: search the fixed galleries again (their page counts are right now), and look again.
    pub fn doubles_after_scan(&mut self) {
        let research = std::mem::take(&mut self.doubles.research);
        if !research.is_empty() {
            let now = pandeh_core::now_ms();
            let queued: usize = research
                .iter()
                .map(|g| pandeh_lookup::search_again_changed(&self.conn, *g, now).unwrap_or(0))
                .sum();
            if queued > 0 {
                self.reload_lookup_shelf();
                pandeh_core::log::info(
                    "doubles",
                    format!(
                        "{queued} searches queued again for galleries whose copies were removed"
                    ),
                );
            }
        }
        self.refresh_doubles();
        // Chosen galleries being shown: check them again (copies may have gone).
        if let Some(ids) = self.doubles.focus.as_ref().map(|f| f.ids.clone()) {
            self.recheck_doubles(ids);
        }
    }
}

const ROW_H: f32 = 26.0;

pub fn view(app: &mut App, ui: &mut egui::Ui) {
    // Chosen galleries (right-click → Check Duplicate Images) replace the list while shown.
    let focused: Option<(Option<Vec<Doubled>>, Vec<(i64, String)>, usize)> = app
        .doubles
        .focus
        .as_ref()
        .map(|f| (f.rows.clone(), f.why.clone(), f.ids.len()));
    let all = match &focused {
        Some((rows, _, _)) => rows.clone().unwrap_or_default(),
        None => app.doubles.rows.clone().unwrap_or_default(),
    };
    // Sets that repeat their own pictures on purpose (JP, EN and textless versions) wait
    // behind a checkbox: they are seldom worth touching.
    let on_purpose = if focused.is_some() {
        0
    } else {
        all.iter().filter(|r| !r.merged).count()
    };
    let mut rows: Vec<Doubled> = all
        .into_iter()
        .filter(|r| focused.is_some() || r.merged || app.doubles.show_on_purpose)
        .collect();
    // Names as View → Title shows them (and as edited by hand).
    for r in &mut rows {
        if let Some(card) = app.card(r.gallery_id) {
            r.title = app.shown_title(&card.g);
        }
    }
    if let Some((col, high_first)) = app.doubles.sort {
        sort_rows(&mut rows, col, high_first);
    }
    if app
        .doubles
        .selected
        .is_none_or(|s| !rows.iter().any(|r| r.gallery_id == s))
    {
        app.doubles.selected = rows.first().map(|r| r.gallery_id);
    }
    // ↑ ↓ move through the list (when nothing is being typed).
    let mut moved = false;
    if !app.org.typing && !app.tools.open && !app.tools.settings_open {
        let (up, down) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
            )
        });
        let at = rows
            .iter()
            .position(|r| Some(r.gallery_id) == app.doubles.selected)
            .unwrap_or(0);
        let to = if up {
            at.checked_sub(1)
        } else if down {
            (at + 1 < rows.len()).then_some(at + 1)
        } else {
            None
        };
        if let Some(to) = to {
            app.doubles.selected = Some(rows[to].gallery_id);
            moved = true;
        }
    }
    // "Remove copies in all folders": confirmed, merged, folder galleries only.
    let targets: Vec<&Doubled> = rows
        .iter()
        .filter(|r| r.kind == KIND_FOLDER && r.checked == Checked::Full && r.merged)
        .collect();
    let folders: Vec<i64> = targets.iter().map(|r| r.gallery_id).collect();
    let files: i64 = targets.iter().map(|r| r.extra).sum();

    crate::library::side_or_bottom(ui.ctx(), "doubles_details", 380.0).show(ui, |ui| {
        egui::ScrollArea::vertical()
            .id_salt("doubles-details")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                match rows
                    .iter()
                    .find(|r| Some(r.gallery_id) == app.doubles.selected)
                {
                    Some(r) => details(app, ui, r),
                    None => {
                        ui.add_space(4.0);
                        ui.weak("Select a gallery to see its doubled pages.");
                    }
                }
            });
    });

    if app.doubles.confirm_all {
        // The galleries picked in the list (right-click), or every one that qualifies.
        let (some, n) = match app.doubles.confirm_ids.clone() {
            Some(ids) => {
                let n = rows
                    .iter()
                    .filter(|r| ids.contains(&r.gallery_id))
                    .map(|r| r.extra)
                    .sum();
                (ids, n)
            }
            None => (folders.clone(), files),
        };
        // Look-alike copies (one gallery, from its details) are not the same files.
        let alike = rows
            .iter()
            .any(|r| some.contains(&r.gallery_id) && r.checked == Checked::Similar);
        confirm_remove(app, ui.ctx(), &some, n, alike);
    }

    egui::CentralPanel::default().show(ui, |ui| {
        // A set of the selected gallery compared side by side, in place of the list.
        let comparing = rows.iter().find(|r| Some(r.gallery_id) == app.doubles.selected && app.doubles.pages_view.as_ref().is_some_and(|v| v.gid == r.gallery_id)).cloned();
        if let Some(r) = comparing {
            pages_compare(app, ui, &r);
            return;
        }
        ui.horizontal(|ui| {
            if !app.doubles.removing.is_empty() {
                crate::widgets::spinner(ui);
                ui.label(format!("Removing copies ({})…", galleries(app.doubles.removing.len())));
            } else if ui
                .add_enabled(!folders.is_empty(), egui::Button::new(format!("Remove copies in all folders{}", count(folders.len()))))
                .on_hover_text("For every folder gallery whose copies are identical files and that looks like two merged downloads: keep one file of each picture and remove the others, then rescan. Asks first.")
                .clicked()
            {
                app.doubles.confirm_all = true;
                app.doubles.confirm_tick = false;
            }
            if ui.button("Look again").on_hover_text("Check the index for doubled galleries again").clicked() {
                app.refresh_doubles();
            }
            crate::help::link(app, ui, "doubles");
            if let Some((stage, done, total)) = app.doubles.progress {
                crate::widgets::spinner(ui);
                let pass = if stage == Stage::Quick { "Quick check (start, middle and end of each file)" } else { "Full check (whole files)" };
                ui.label(format!("{pass}: {done} of {total} galleries…"));
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
        });
        if let Some((frows, why, n)) = &focused {
            ui.horizontal(|ui| {
                match frows {
                    None => {
                        crate::widgets::spinner(ui);
                        ui.label(format!("Checking the {n} galleries you chose (comparing the pictures where no file is an exact copy)…"));
                    }
                    Some(_) => {
                        ui.strong(format!("The {n} galleries you chose"));
                    }
                }
                if ui.button("Show every gallery").clicked() {
                    app.doubles.focus = None;
                }
            });
            for (gid, reason) in why {
                let name = app.card(*gid).map(|c| app.shown_title(&c.g)).unwrap_or_default();
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(format!("{name}:")).strong());
                    ui.label(reason);
                });
            }
            if frows.as_ref().is_some_and(|r| r.is_empty()) {
                return;
            }
        }
        if on_purpose > 0 || app.doubles.show_on_purpose {
            ui.checkbox(&mut app.doubles.show_on_purpose, format!("Show sets that repeat pictures on purpose ({on_purpose})"))
                .on_hover_text("Galleries whose copies share one naming scheme, or differ only by a word like JP, EN or textless: usually a CG set holding several versions of each picture, where a frame without text repeats.");
        }
        ui.add_space(4.0);
        if focused.is_none() && app.doubles.rows.is_none() {
            ui.horizontal(|ui| {
                crate::widgets::spinner(ui);
                ui.label("Looking…");
            });
            return;
        }
        if rows.is_empty() {
            if focused.is_none() {
                ui.label(if app.doubles.progress.is_some() { "None found yet." } else { "No gallery has its pages in it twice." });
            }
            return;
        }
        let count = |c: Checked| rows.iter().filter(|r| r.checked == c).count();
        ui.weak(format!(
            "{} identical files · {} partly the same · {} look alike · {} same size",
            count(Checked::Full),
            count(Checked::Quick),
            count(Checked::Similar),
            count(Checked::Size)
        ));
        ui.add_space(4.0);

        let w = ui.available_width();
        // Headings: click one to sort by it (again to turn it round), drag an edge to resize.
        // Names read A to Z first; numbers high to low first.
        use crate::widgets::Col;
        let spec = [
            Col { label: "Gallery", width: 300.0, flex: true, sort: Some(true), hide: false },
            Col { label: "Pages", width: 70.0, flex: false, sort: Some(false), hide: false },
            Col { label: "Copies", width: 70.0, flex: false, sort: Some(false), hide: false },
            Col { label: "Checked", width: 160.0, flex: false, sort: Some(false), hide: false },
            Col { label: "Type", width: 80.0, flex: false, sort: Some(true), hide: false },
            Col { label: "Site", width: 70.0, flex: false, sort: Some(false), hide: false },
        ];
        let (places, sort) = app.list_header(ui, "doubles", &spec);
        // The rows are sorted by this, from the next frame on.
        app.doubles.sort = sort;
        let cols: Vec<(&str, f32, f32)> = places.iter().map(|(x, w)| ("", *x, *w)).collect();
        let weak = ui.visuals().weak_text_color();
        let text = ui.visuals().text_color();
        let keys: Vec<i64> = rows.iter().map(|r| r.gallery_id).collect();
        app.doubles.picked.retain(|k| keys.contains(k));
        let mut menu: Option<(RowMenu, Vec<i64>)> = None;
        let at = rows.iter().position(|r| app.doubles.selected == Some(r.gallery_id)).unwrap_or(0);
        if let Some(now) = keys.get(at) {
            crate::widgets::pick_follows(&mut app.doubles.picked, &mut app.doubles.picked_anchor, now, moved);
        }
        let area = crate::dupes_ui::scroll_to_row(app, ui, egui::ScrollArea::vertical().id_salt("doubles-list").auto_shrink([false, false]), ROW_H, at);
        area.show_rows(ui, ROW_H, rows.len(), |ui, range| {
            for (at, r) in rows.iter().enumerate().skip(range.start).take(range.len()) {
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, ROW_H), egui::Sense::click());
                crate::widgets::pick_rows(ui, &resp, &mut app.doubles.picked, &mut app.doubles.picked_anchor, &keys, at);
                if resp.secondary_clicked() {
                    app.doubles.selected = Some(r.gallery_id);
                }
                resp.context_menu(|ui| {
                    let these: Vec<&Doubled> = rows.iter().filter(|x| app.doubles.picked.contains(&x.gallery_id)).collect();
                    let ids = |list: &[&Doubled]| list.iter().map(|x| x.gallery_id).collect::<Vec<_>>();
                    if these.len() == 1 {
                        if ui.button("Read").clicked() {
                            menu = Some((RowMenu::Read, ids(&these)));
                            ui.close();
                        }
                        if ui.button("Show in the library").clicked() {
                            menu = Some((RowMenu::Show, ids(&these)));
                            ui.close();
                        }
                    }
                    if ui.button(format!("Not doubled{}", crate::widgets::count(these.len()))).on_hover_text("Off this list until their files change (the copies are meant to be there)").clicked() {
                        menu = Some((RowMenu::NotDoubled, ids(&these)));
                        ui.close();
                    }
                    if ui.button(format!("Select in the library{}", crate::widgets::count(these.len()))).clicked() {
                        menu = Some((RowMenu::Select, ids(&these)));
                        ui.close();
                    }
                    // Kept apart, against slips: only folder galleries whose copies are identical files.
                    let removable: Vec<&Doubled> = these.iter().copied().filter(|x| x.kind == KIND_FOLDER && x.checked == Checked::Full).collect();
                    ui.separator();
                    if ui
                        .add_enabled(!removable.is_empty(), egui::Button::new(format!("Remove copies{}…", crate::widgets::count(removable.len()))))
                        .on_hover_text("Folder galleries whose copies are identical files: keep one file of each picture and remove the others, then rescan. Asks first.")
                        .clicked()
                    {
                        menu = Some((RowMenu::Remove, ids(&removable)));
                        ui.close();
                    }
                });
                let lit = crate::widgets::row_lit(app.doubles.picked.len(), app.doubles.picked.contains(&r.gallery_id), app.doubles.selected == Some(r.gallery_id));
                let cells = [
                    (r.title.clone(), cols[0].1, cols[0].2, text),
                    (r.pages.to_string(), cols[1].1, cols[1].2, text),
                    (r.extra.to_string(), cols[2].1, cols[2].2, text),
                    (format!("{}{}", checked_label(r.checked), on_purpose_text(r)), cols[3].1, cols[3].2, if r.checked == Checked::Full && r.merged { text } else { weak }),
                    ((if r.kind == KIND_FOLDER { "Folder" } else { "Archive" }).to_string(), cols[4].1, cols[4].2, weak),
                    (site_text(r), cols[5].1, cols[5].2, weak),
                ];
                crate::lookup_ui::paint_row(ui, rect, lit, crate::widgets::row_hovered(ui, &resp), &cells);
                if moved && app.doubles.selected == Some(r.gallery_id) {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    let one = crate::widgets::sole_pick(&app.doubles.picked, &keys);
                    app.doubles.selected = Some(keys[one.unwrap_or(at)]);
                }
                if resp.double_clicked() {
                    app.read_gallery(r.gallery_id);
                }
            }
        });
        if let Some((what, ids)) = menu {
            match what {
                RowMenu::Read => {
                    if let Some(&g) = ids.first() {
                        app.read_gallery(g);
                    }
                }
                RowMenu::Show => {
                    if let Some(&g) = ids.first() {
                        app.show_in_library(g);
                    }
                }
                RowMenu::Select => app.select_in_library(&ids),
                RowMenu::NotDoubled => {
                    for r in rows.iter().filter(|r| ids.contains(&r.gallery_id)) {
                        let _ = pandeh_core::history::not_doubled(&app.conn, r.gallery_id, &format!("Not doubled: {}", r.title));
                    }
                    if let Some(list) = &mut app.doubles.rows {
                        list.retain(|x| !ids.contains(&x.gallery_id));
                    }
                }
                RowMenu::Remove => {
                    app.doubles.confirm_ids = Some(ids);
                    app.doubles.confirm_all = true;
                    app.doubles.confirm_tick = false;
                }
            }
            app.doubles.picked.clear();
        }
    });
}

/// What a Doubled pages row's right-click menu asked for.
#[derive(Clone, Copy)]
enum RowMenu {
    Read,
    Show,
    Select,
    NotDoubled,
    Remove,
}

/// The Checked column: what was found, not a verdict. Identical files can still be a
/// set that repeats a picture on purpose, so nothing here says "safe to remove".
fn checked_label(c: Checked) -> &'static str {
    match c {
        Checked::Size => "same size",
        Checked::Quick => "partly the same",
        Checked::Full => "identical files",
        Checked::Similar => "look alike",
    }
}

/// A file's time (nanoseconds) as "2026-11-14 19:27".
pub(crate) fn file_time(ns: i64) -> String {
    let s = pandeh_core::log::stamp(ns / 1_000_000);
    s.get(..16).unwrap_or(&s).to_string()
}

pub(crate) fn size_text(bytes: i64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1 << 20) as f64)
    } else {
        format!("{} KB", (bytes + 1023) / 1024)
    }
}

fn details(app: &mut App, ui: &mut egui::Ui, r: &Doubled) {
    ui.add_space(4.0);
    ui.heading(&r.title);
    if let Some(path) = app.gallery_path(r.gallery_id) {
        ui.add(
            egui::Label::new(
                egui::RichText::new(path.display().to_string())
                    .weak()
                    .small(),
            )
            .wrap()
            .selectable(true),
        );
    }
    ui.label(match r.checked {
        Checked::Size => format!("{} pages; {} of them are the same size as another page. Not checked yet: the files are compared next.", r.pages, r.extra),
        Checked::Quick => format!("{} pages; {} of them are very likely copies of another page (the same at the start, middle and end). The whole files are compared next.", r.pages, r.extra),
        Checked::Full => format!("{} pages; {} of them are identical copies of another page.", r.pages, r.extra),
        Checked::Similar => format!("{} pages; {} of them look like another page: not the same files (re-saved, resized or converted), found by comparing the pictures. Look at them side by side before removing any.", r.pages, r.extra),
    });
    if !r.linked {
        ui.weak("Not linked yet: once the copies are gone it is searched again with the right page count.");
    } else if r.site_pages > 0 {
        let (text, color) = match doubles::by_site_pages(r) {
            Some(false) => (format!("The linked gallery on the site has {} pages, as many as here: the repeats are part of the gallery as uploaded.", r.site_pages), ui.visuals().text_color()),
            Some(true) => (format!("The linked gallery on the site has {} pages, {} here: most likely two downloads merged.", r.site_pages, r.pages), crate::lookup_ui::WARN),
            None => (format!("The linked gallery on the site has {} pages ({} here).", r.site_pages, r.pages), ui.visuals().weak_text_color()),
        };
        ui.colored_label(color, text);
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if ui.button("Read").clicked() {
            app.read_gallery(r.gallery_id);
        }
        if ui.button("Open folder").clicked() {
            app.open_folder(r.gallery_id);
        }
        if ui.button("Show in the library").clicked() {
            app.show_in_library(r.gallery_id);
        }
        if ui
            .button("Not doubled")
            .on_hover_text(
                "Leave it off this list until its files change (the copies are meant to be there)",
            )
            .clicked()
        {
            let summary = format!("Not doubled: {}", r.title);
            let _ = pandeh_core::history::not_doubled(&app.conn, r.gallery_id, &summary);
            if let Some(rows) = &mut app.doubles.rows {
                rows.retain(|x| x.gallery_id != r.gallery_id);
            }
        }
    });
    // Removing is kept well apart from the buttons above, against slips.
    ui.add_space(16.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(egui::RichText::new("Remove the copies").strong());
    if !r.merged {
        ui.colored_label(
            crate::lookup_ui::WARN,
            if doubles::by_site_pages(r) == Some(false) {
                "The gallery on the site has these repeats too (as many pages as here): removing them makes this copy differ from it."
            } else {
                "These copies look intentional: they share one naming scheme and were saved at the same time, or differ only by a word like JP, EN or textless, as in a CG set holding several versions of each picture. Removing them takes pictures out of those versions."
            },
        );
    }
    if r.checked == Checked::Similar {
        ui.colored_label(crate::lookup_ui::WARN, "Look-alike copies are not the same files: check each set side by side (click it below) before removing them. Remove copies, keep largest files usually keeps the better one.");
    }
    ui.horizontal_wrapped(|ui| {
        // Once the whole files are found identical, or the pictures compared alike.
        let busy = app.doubles.removing.contains(&r.gallery_id);
        let folder = r.kind == KIND_FOLDER && matches!(r.checked, Checked::Full | Checked::Similar) && !busy;
        if busy {
            crate::widgets::spinner(ui);
            ui.label("Removing this gallery's copies…");
        }
        let tip = if r.checked == Checked::Similar {
            "Keeps one file of each look-alike set and removes the others (to the Recycle Bin, or as the delete queue does on a network share), then rescans. They are not identical files: compare them first. Asks first, and which to keep"
        } else {
            "Keeps one file of each picture and removes the others that are byte-for-byte the same (to the Recycle Bin, or as the delete queue does on a network share), then rescans. Asks first, and which to keep"
        };
        if ui.add_enabled(folder, egui::Button::new("Remove copies…")).on_hover_text(tip).clicked() {
            app.doubles.confirm_ids = Some(vec![r.gallery_id]);
            app.doubles.confirm_all = true;
            app.doubles.confirm_tick = false;
        }
    });
    if r.kind != KIND_FOLDER {
        ui.weak("The pages are inside an archive: unpack it (Tools → Pack) to fix it here, or fix it by hand.");
    } else if !matches!(r.checked, Checked::Full | Checked::Similar) {
        ui.weak("Possible once the whole files are found identical.");
    }
    ui.add_space(8.0);
    if app
        .doubles
        .sets
        .as_ref()
        .is_none_or(|(g, c, _)| *g != r.gallery_id || *c != r.checked)
    {
        let sets = match r.checked {
            Checked::Size => doubles::size_sets(&app.conn, r.gallery_id),
            _ => doubles::sets(&app.conn, r.gallery_id),
        };
        app.doubles.sets = Some((r.gallery_id, r.checked, sets.unwrap_or_default()));
    }
    let Some((_, _, sets)) = app.doubles.sets.clone() else {
        return;
    };
    let heading = egui::RichText::new(match r.checked {
        Checked::Size => "Pages of the same size",
        Checked::Quick => "Very likely identical pages",
        Checked::Full => "Identical pages",
        Checked::Similar => "Look-alike pages (not the same files)",
    })
    .strong();
    // The heading opens the side-by-side comparison too (on the first set), as a set does.
    let mut pick: Option<usize> = None;
    if ui
        .add(egui::Label::new(heading).sense(egui::Sense::click()))
        .on_hover_text("Compare side by side")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        && !sets.is_empty()
    {
        pick = Some(0);
    }
    let open = app
        .doubles
        .pages_view
        .as_ref()
        .filter(|v| v.gid == r.gallery_id)
        .map(|v| v.set);
    for (n, set) in sets.iter().enumerate() {
        let pages: Vec<String> = set.iter().map(|c| (c.idx + 1).to_string()).collect();
        ui.add_space(3.0);
        let resp = ui.selectable_label(
            open == Some(n),
            format!("Pages {} · {}", pages.join(", "), size_text(set[0].size)),
        );
        let resp = resp.on_hover_ui(|ui| {
            ui.horizontal(|ui| {
                for c in set.iter().take(4) {
                    ui.vertical(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(130.0, 185.0), egui::Sense::hover());
                        if let Some(page) = app.gallery_page(r.gallery_id, c.idx) {
                            crate::dupes_ui::page_thumb(
                                app,
                                ui.painter(),
                                rect,
                                r.gallery_id,
                                &page,
                                0,
                            );
                        }
                        ui.small(format!("Page {}", c.idx + 1));
                    });
                }
            });
        });
        if resp.clicked() {
            pick = Some(n);
        }
        for c in set {
            let when = if r.kind == KIND_FOLDER {
                format!("   {}", file_time(c.mtime))
            } else {
                String::new()
            };
            if ui
                .add(
                    egui::Label::new(
                        egui::RichText::new(format!("{}{when}", c.filename))
                            .weak()
                            .small(),
                    )
                    .wrap()
                    .sense(egui::Sense::click()),
                )
                .clicked()
            {
                pick = Some(n);
            }
        }
    }
    if let Some(n) = pick {
        app.open_pages_view(r.gallery_id, n);
    }
}

/// One gallery's identical pages compared: the set shown side by side.
pub struct PagesView {
    pub gid: i64,
    /// Index into the gallery's sets.
    pub set: usize,
}

impl App {
    /// A page of a gallery, from the index (kept for the gallery last asked about).
    fn gallery_page(&mut self, gid: i64, idx: i64) -> Option<pandeh_core::query::PageRow> {
        if self.doubles.pages.as_ref().is_none_or(|(g, _)| *g != gid) {
            self.doubles.pages = Some((
                gid,
                pandeh_core::query::pages(&self.conn, gid).unwrap_or_default(),
            ));
        }
        self.doubles
            .pages
            .as_ref()?
            .1
            .iter()
            .find(|p| p.idx == idx)
            .cloned()
    }

    pub(crate) fn open_pages_view(&mut self, gid: i64, set: usize) {
        self.doubles.pages_view = Some(PagesView { gid, set });
    }
}

/// The pages of one set side by side, over every page of the gallery as thumbnails with
/// the set (and the other copies, fainter) marked. Only here: the reader marks nothing.
fn pages_compare(app: &mut App, ui: &mut egui::Ui, r: &Doubled) {
    let Some(view) = app.doubles.pages_view.as_ref() else {
        return;
    };
    let set_index = view.set;
    let Some((_, _, sets)) = app.doubles.sets.clone() else {
        return;
    };
    let Some(set) = sets.get(set_index).cloned() else {
        app.doubles.pages_view = None;
        return;
    };
    let mut go: Option<Option<usize>> = None;
    ui.horizontal(|ui| {
        if ui.button("Back to the list").clicked() {
            go = Some(None);
        }
        if ui
            .add_enabled(set_index > 0, egui::Button::new("◀ Previous set"))
            .clicked()
        {
            go = Some(Some(set_index - 1));
        }
        ui.label(format!("Set {} of {}", set_index + 1, sets.len()));
        if ui
            .add_enabled(set_index + 1 < sets.len(), egui::Button::new("Next set ▶"))
            .clicked()
        {
            go = Some(Some(set_index + 1));
        }
        ui.separator();
        crate::dupes_ui::full_res_toggle(app, ui);
        ui.separator();
        ui.strong(&r.title);
    });
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        go = Some(None);
    }
    ui.add_space(4.0);
    // The set, side by side.
    let full_res = app.doubles.full_res == Some(true);
    let keep: Vec<(i64, i64)> = if full_res {
        set.iter().map(|c| (r.gallery_id, c.idx)).collect()
    } else {
        Vec::new()
    };
    app.drop_full_pages(&keep);
    let ctx = ui.ctx().clone();
    let n = set.len().clamp(1, 4);
    let gap = 10.0;
    let col_w = ((ui.available_width() - gap * (n as f32 - 1.0)) / n as f32).max(120.0);
    let big_h = (ui.available_height() * 0.5)
        .clamp(160.0, 560.0)
        .min(col_w * 1.42);
    ui.horizontal_top(|ui| {
        for c in set.iter().take(n) {
            ui.vertical(|ui| {
                ui.set_width(col_w);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(col_w, big_h), egui::Sense::hover());
                if let Some(page) = app.gallery_page(r.gallery_id, c.idx) {
                    if full_res {
                        match app.full_page(&ctx, r.gallery_id, &page) {
                            Some(tex) => {
                                let size = tex.size_vec2();
                                let scale = (rect.width() / size.x).min(rect.height() / size.y);
                                let uv = egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                );
                                ui.painter().image(
                                    tex.id(),
                                    egui::Rect::from_center_size(rect.center(), size * scale),
                                    uv,
                                    egui::Color32::WHITE,
                                );
                            }
                            // While it is read, a thumbnail already in memory stands in (none is made: nothing new goes to the cache).
                            None => {
                                if let Some((tex, size)) =
                                    app.tex.get(&(r.gallery_id, page.idx), app.frame)
                                {
                                    let scale = (rect.width() / size.x).min(rect.height() / size.y);
                                    let uv = egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    );
                                    ui.painter().image(
                                        tex,
                                        egui::Rect::from_center_size(rect.center(), size * scale),
                                        uv,
                                        egui::Color32::WHITE,
                                    );
                                }
                                ui.painter().text(
                                    rect.left_top() + egui::vec2(6.0, 6.0),
                                    egui::Align2::LEFT_TOP,
                                    "loading full size…",
                                    crate::widgets::font(11.0),
                                    ui.visuals().weak_text_color(),
                                );
                            }
                        }
                    } else {
                        crate::dupes_ui::page_thumb(
                            app,
                            ui.painter(),
                            rect,
                            r.gallery_id,
                            &page,
                            0,
                        );
                    }
                }
                let when = if r.kind == KIND_FOLDER {
                    format!(" · saved {}", file_time(c.mtime))
                } else {
                    String::new()
                };
                ui.label(format!("Page {} · {}{when}", c.idx + 1, size_text(c.size)));
                ui.add(
                    egui::Label::new(egui::RichText::new(&c.filename).weak().small()).truncate(),
                );
            });
            ui.add_space(gap);
        }
    });
    ui.separator();
    // Every page, the set marked.
    let in_set: Vec<i64> = set.iter().map(|c| c.idx).collect();
    let set_of = |idx: i64| sets.iter().position(|s| s.iter().any(|c| c.idx == idx));
    let pages = {
        app.gallery_page(r.gallery_id, 0);
        app.doubles
            .pages
            .as_ref()
            .map(|(_, p)| p.clone())
            .unwrap_or_default()
    };
    let tile = egui::vec2(96.0, 136.0);
    let cell = egui::vec2(tile.x + 8.0, tile.y + 22.0);
    let spacing = ui.spacing().item_spacing.x;
    let per_row = (((ui.available_width() + spacing) / (cell.x + spacing)).floor() as usize).max(1);
    let rows = pages.len().div_ceil(per_row);
    let accent = ui.visuals().selection.stroke.color;
    egui::ScrollArea::vertical()
        .id_salt(("doubles-pages", r.gallery_id))
        .auto_shrink([false, false])
        .show_rows(ui, cell.y, rows, |ui, range| {
            for row in range {
                ui.horizontal(|ui| {
                    for page in pages.iter().skip(row * per_row).take(per_row) {
                        let (rect, resp) = ui.allocate_exact_size(cell, egui::Sense::click());
                        let thumb =
                            egui::Rect::from_min_size(rect.min + egui::vec2(4.0, 2.0), tile);
                        crate::dupes_ui::page_thumb(
                            app,
                            ui.painter(),
                            thumb,
                            r.gallery_id,
                            page,
                            page.idx as u32,
                        );
                        let other = set_of(page.idx);
                        if in_set.contains(&page.idx) {
                            ui.painter().rect_stroke(
                                thumb.expand(2.0),
                                3.0,
                                egui::Stroke::new(3.0, accent),
                                egui::StrokeKind::Outside,
                            );
                        } else if other.is_some() {
                            ui.painter().rect_stroke(
                                thumb.expand(1.0),
                                3.0,
                                egui::Stroke::new(1.5, crate::lookup_ui::WARN.gamma_multiply(0.7)),
                                egui::StrokeKind::Outside,
                            );
                        }
                        let label = format!("{}", page.idx + 1);
                        let color = if in_set.contains(&page.idx) {
                            accent
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        ui.painter().text(
                            egui::pos2(thumb.center().x, thumb.max.y + 10.0),
                            egui::Align2::CENTER_CENTER,
                            label,
                            crate::widgets::font(11.0),
                            color,
                        );
                        let resp = if other.is_some() {
                            resp.on_hover_text(format!(
                                "{} · a copy: click to compare its set",
                                page.filename
                            ))
                        } else {
                            resp.on_hover_text(&page.filename)
                        };
                        if resp.clicked() {
                            if let Some(s) = other {
                                go = Some(Some(s));
                            }
                        }
                    }
                });
            }
        });
    match go {
        Some(Some(s)) => app.open_pages_view(r.gallery_id, s),
        Some(None) => app.doubles.pages_view = None,
        None => {}
    }
}

/// Removing copies, asked in a window of its own: from one gallery's details, for the ones
/// picked in the list, or in all folders. Its buttons say which copy of each picture stays.
fn confirm_remove(app: &mut App, ctx: &egui::Context, folders: &[i64], files: i64, alike: bool) {
    let mut choice: Option<Option<Keep>> = None;
    let all = app.doubles.confirm_ids.is_none();
    egui::Modal::new(egui::Id::unique("doubles-confirm-all")).show(ctx, |ui| {
        ui.set_max_width(460.0);
        ui.heading(if all {
            "Remove copies in all folders?".to_string()
        } else if folders.len() == 1 {
            "Remove copies in this gallery?".to_string()
        } else {
            format!("Remove copies in {}?", galleries(folders.len()))
        });
        ui.add_space(4.0);
        if let [one] = folders {
            if let Some(card) = app.card(*one) {
                ui.label(egui::RichText::new(app.shown_title(&card.g)).strong());
            }
        }
        ui.label(format!(
            "This removes {files} file{} from {}: {}one file of every picture stays and the others, {}, go to the Recycle Bin (on a network share, as the delete queue removes galleries). Then the library is scanned again.",
            if files == 1 { "" } else { "s" },
            galleries(folders.len()),
            if folders.len() == 1 { "" } else { "in each, " },
            if alike { "which look alike but are not the same files" } else { "byte-for-byte the same" },
        ));
        ui.add_space(4.0);
        if all {
            ui.weak("Only galleries whose copies are identical files and look like two merged downloads are included; sets that seem to repeat pictures on purpose are left out. That is a guess from names and times: look through the list first.");
        }
        ui.add_space(8.0);
        let tick = match folders.len() {
            1 => "Yes, remove the copies in this gallery".to_string(),
            n if all => format!("Yes, remove the copies in all {}", galleries(n)),
            n => format!("Yes, remove the copies in these {}", galleries(n)),
        };
        ui.checkbox(&mut app.doubles.confirm_tick, tick);
        ui.add_space(8.0);
        let ok = app.doubles.confirm_tick;
        for pair in [
            &[("shorter names", Keep::ShorterNames), ("longer names", Keep::LongerNames)][..],
            &[("oldest files", Keep::Oldest), ("newest files", Keep::Newest)],
            &[("largest files", Keep::Largest)],
        ] {
            ui.horizontal(|ui| {
                for (what, keep) in pair {
                    if ui
                        .add_enabled(ok, egui::Button::new(format!("Remove copies, keep {what}")))
                        .clicked()
                    {
                        choice = Some(Some(*keep));
                    }
                }
            });
        }
        ui.add_space(8.0);
        if ui.button("Cancel").clicked() {
            choice = Some(None);
        }
    });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        choice = Some(None);
    }
    if let Some(keep) = choice {
        app.doubles.confirm_all = false;
        app.doubles.confirm_tick = false;
        app.doubles.confirm_ids = None;
        if let Some(keep) = keep {
            app.remove_copies(folders.to_vec(), keep);
        }
    }
}

/// Sort the list by one of its columns (numbered as the list shows them).
fn sort_rows(rows: &mut [Doubled], col: usize, high_first: bool) {
    use std::cmp::Ordering;
    rows.sort_by(|a, b| {
        let o: Ordering = match col {
            0 => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
            1 => a.pages.cmp(&b.pages),
            2 => a.extra.cmp(&b.extra),
            3 => (a.checked, a.merged).cmp(&(b.checked, b.merged)),
            4 => a.kind.cmp(&b.kind).reverse(),
            _ => a.linked.cmp(&b.linked),
        };
        if high_first {
            o.reverse()
        } else {
            o
        }
    });
}

/// The largest side a full-resolution page is shown at (what graphics cards take).
const FULL_MAX: u32 = 8192;

impl App {
    /// A page at full resolution: read and decoded on a thread of its own the first time
    /// (kept in memory, never in the thumbnail cache), then its texture. None while reading.
    pub(crate) fn full_page(
        &mut self,
        ctx: &egui::Context,
        gid: i64,
        page: &pandeh_core::query::PageRow,
    ) -> Option<egui::TextureHandle> {
        let key = (gid, page.idx);
        if let Some(t) = self.doubles.full_tex.get(&key) {
            return Some(t.clone());
        }
        let loaded = self.doubles.full_loaded.clone();
        let mut map = loaded.lock().unwrap_or_else(|e| e.into_inner());
        match map.get_mut(&key) {
            Some(slot) => {
                let img = slot.take()?;
                map.remove(&key);
                drop(map);
                let tex =
                    crate::textures::upload(ctx, format!("double-full-{gid}-{}", page.idx), &img);
                self.doubles.full_tex.insert(key, tex.clone());
                Some(tex)
            }
            None => {
                map.insert(key, None);
                drop(map);
                let card = self.card(gid)?;
                let root = self.roots.get(&card.g.root_id)?;
                let src = pandeh_core::io::PageSource::new(
                    std::path::Path::new(&root.path),
                    &card.g.path,
                    card.g.kind,
                    &page.filename,
                );
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let img = pandeh_core::io::read_page(&src)
                        .ok()
                        .and_then(|b| pandeh_core::formats::decode(&b).ok())
                        .map(|d| d.img)
                        .map(|img| {
                            let (w, h) = (img.w, img.h);
                            if w.max(h) > FULL_MAX {
                                let s = FULL_MAX as f64 / w.max(h) as f64;
                                pandeh_core::decode::resize(
                                    img.clone(),
                                    ((w as f64 * s) as u32).max(1),
                                    ((h as f64 * s) as u32).max(1),
                                )
                                .unwrap_or(img)
                            } else {
                                img
                            }
                        });
                    let mut map = loaded.lock().unwrap_or_else(|e| e.into_inner());
                    match img {
                        Some(img) => {
                            map.insert(key, Some(img));
                        }
                        // Unreadable: leave a marker so it is not tried every frame.
                        None => {
                            map.insert(key, None);
                        }
                    }
                    drop(map);
                    ctx.request_repaint();
                });
                None
            }
        }
    }

    /// Let go of full-resolution pages not in `keep` (the set on screen).
    pub(crate) fn drop_full_pages(&mut self, keep: &[(i64, i64)]) {
        self.doubles.full_tex.retain(|k, _| keep.contains(k));
        let mut map = self
            .doubles
            .full_loaded
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.retain(|k, v| keep.contains(k) || v.is_none());
    }
}

/// The Site column: the linked gallery's page count there, when known.
fn site_text(r: &Doubled) -> String {
    match (r.linked, r.site_pages) {
        (true, n) if n > 0 => format!("{n} pages"),
        (true, _) => "linked".to_string(),
        _ => String::new(),
    }
}

/// After the Checked column's word: why a gallery's copies count as meant.
fn on_purpose_text(r: &Doubled) -> &'static str {
    if r.merged {
        ""
    } else if doubles::by_site_pages(r) == Some(false) {
        " · as uploaded"
    } else {
        " · on purpose?"
    }
}

/// Chosen galleries checked for doubled pages (from the library's right-click menu).
pub struct Focus {
    pub ids: Vec<i64>,
    /// Those with copies; None while checking.
    pub rows: Option<Vec<Doubled>>,
    /// Why the others are not listed: (gallery, reason).
    pub why: Vec<(i64, String)>,
}

impl App {
    /// Check these galleries for doubled pages now, whatever their number of copies, and
    /// show only them in the Doubled pages tab, saying why any are not listed.
    pub fn check_doubles(&mut self, ids: Vec<i64>) {
        self.open_dupe_checker(crate::dupes_ui::DupeTab::Pages);
        self.doubles.pages_view = None;
        self.doubles.focus = Some(Focus {
            ids: ids.clone(),
            rows: None,
            why: Vec::new(),
        });
        self.recheck_doubles(ids);
    }

    /// Check these galleries for doubled pages again in the background, updating what the
    /// Doubled pages tab shows for them, without switching to it.
    fn recheck_doubles(&mut self, ids: Vec<i64>) {
        let (tx, ctx, db_path) = (
            self.events_tx.clone(),
            self.egui_ctx.clone(),
            self.db_path.clone(),
        );
        let roots: HashMap<i64, PathBuf> = self
            .roots
            .iter()
            .filter(|(id, _)| !self.offline.contains(id))
            .map(|(id, r)| (*id, PathBuf::from(&r.path)))
            .collect();
        let thumbs = self.thumbs.dir().to_path_buf();
        std::thread::spawn(move || {
            let Ok(conn) = pandeh_core::db::open(&db_path) else {
                return;
            };
            if let Err(e) = doubles::check_now(&conn, &roots, &ids) {
                pandeh_core::log::warn("doubles", format!("Comparing pages failed: {e:#}"));
            }
            let mut rows = doubles::find_some(&conn, &ids).unwrap_or_default();
            // Compare the pictures too (re-saved, resized or converted copies), once per version
            // of a gallery: kept when it finds more than the exact check.
            let by_eye: Vec<i64> = ids.clone();
            for g in &by_eye {
                let done: bool = conn
                    .query_row("SELECT EXISTS(SELECT 1 FROM doubles_checked c JOIN galleries x ON x.id=c.gallery_id AND x.fingerprint=c.fingerprint WHERE c.gallery_id=?1 AND c.level=3)", [g], |r| r.get(0))
                    .unwrap_or(false);
                if !done {
                    if let Err(e) = doubles::check_similar(&conn, &roots, &thumbs, *g) {
                        pandeh_core::log::warn(
                            "doubles",
                            format!("Comparing pictures failed: {e:#}"),
                        );
                    }
                }
            }
            if !by_eye.is_empty() {
                rows = doubles::find_some(&conn, &ids).unwrap_or_default();
            }
            let why = ids
                .iter()
                .filter(|g| !rows.iter().any(|r| r.gallery_id == **g))
                .map(|g| {
                    (
                        *g,
                        doubles::explain(&conn, *g)
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| "Not listed.".into()),
                    )
                })
                .collect();
            let _ = tx.send(Event::DoublesFocus(ids, rows, why));
            if let Some(c) = &ctx {
                c.request_repaint();
            }
        });
    }

    /// Where a gallery is in the Dupe Checker, as far as it has looked: "doubled pages",
    /// "duplicate gallery", both, or None.
    pub fn dupe_where(&self, gid: i64) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(r) = self
            .doubles
            .rows
            .as_ref()
            .and_then(|rows| rows.iter().find(|r| r.gallery_id == gid))
        {
            parts.push(if r.merged {
                "doubled pages"
            } else {
                "repeats on purpose"
            });
        }
        if self
            .tools
            .dupes
            .as_ref()
            .is_some_and(|groups| groups.iter().any(|g| g.ids.contains(&gid)))
        {
            parts.push("duplicate gallery");
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }

    /// Open the Dupe Checker where this gallery is (doubled pages first).
    pub fn show_in_dupe_checker(&mut self, gid: i64) {
        if self
            .doubles
            .rows
            .as_ref()
            .is_some_and(|rows| rows.iter().any(|r| r.gallery_id == gid))
        {
            self.open_dupe_checker(crate::dupes_ui::DupeTab::Pages);
            self.doubles.focus = None;
            self.doubles.selected = Some(gid);
            if self
                .doubles
                .rows
                .as_ref()
                .is_some_and(|rows| rows.iter().any(|r| r.gallery_id == gid && !r.merged))
            {
                self.doubles.show_on_purpose = true;
            }
        } else {
            self.open_dupe_checker(crate::dupes_ui::DupeTab::Galleries);
        }
    }
}
