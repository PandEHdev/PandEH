//! The Lookup view's Other edition page: linked galleries whose folder name and linked
//! gallery name different editions (decensored, uncensored, colorized), most likely linked
//! before the matching told editions apart. Each can be searched again (the link taken
//! off) or kept as it is; both are in Tools → Undo. Its pages open in the reader over the
//! page (closing it comes back), and the other copies of the same work here are listed.

use crate::App;
use eframe::egui::{self, Color32};
use pandeh_lookup::{OtherEdition, WorkCopy};
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

pub struct EditionsUi {
    /// Shown instead of a shelf.
    pub open: bool,
    /// The galleries listed, and when read (every half minute while shown, and after a change).
    list: Option<(Vec<OtherEdition>, Instant)>,
    /// Each listed gallery's other copies of the same work in the library.
    copies: HashMap<i64, Vec<WorkCopy>>,
    /// How many, for the button and the top bar's Lookup count, and when last asked for:
    /// counted on a thread of its own (a read of every linked gallery), so the window never
    /// waits for it. usize::MAX until first counted.
    count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    counted_at: Option<Instant>,
    selected: Option<i64>,
    pub(crate) picked: BTreeSet<i64>,
    anchor: Option<i64>,
}

impl Default for EditionsUi {
    fn default() -> Self {
        EditionsUi {
            open: false,
            list: None,
            copies: HashMap::new(),
            count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(usize::MAX)),
            counted_at: None,
            selected: None,
            picked: BTreeSet::new(),
            anchor: None,
        }
    }
}

enum Act {
    /// Its pages, as thumbnails, in the reader (closing it comes back here).
    Read(i64),
    SearchAgain,
    RightAsItIs,
    Open,
    Show,
}

/// Said in place of the list, and beside it.
const NOTHING: &str =
    "Nothing to check: every linked gallery's edition agrees with its link's (or isn't known).";

fn says(e: &[&str]) -> String {
    if e.is_empty() {
        "original".into()
    } else {
        e.join(", ")
    }
}

impl App {
    /// How many linked galleries the Other edition page would list (counted now and then).
    pub(crate) fn other_editions_count(&mut self) -> usize {
        use std::sync::atomic::Ordering;
        if self
            .lookup
            .editions
            .counted_at
            .is_none_or(|at| at.elapsed() > Duration::from_secs(60))
        {
            self.lookup.editions.counted_at = Some(Instant::now());
            let (count, ctx) = (self.lookup.editions.count.clone(), self.egui_ctx.clone());
            let _ = crate::store::own_thread(&self.db_path, "other editions", move |conn| {
                if let Ok(l) = pandeh_lookup::other_editions(conn) {
                    if count.swap(l.len(), Ordering::Relaxed) != l.len() {
                        if let Some(ctx) = ctx {
                            ctx.request_repaint();
                        }
                    }
                }
            });
        }
        match self.lookup.editions.count.load(Ordering::Relaxed) {
            usize::MAX => 0,
            n => n,
        }
    }

    fn other_editions_changed(&mut self) {
        self.lookup.editions.list = None;
        self.lookup.editions.counted_at = None;
    }
}

/// The page: `top` draws the Lookup view's toolbar and shelf buttons above it.
pub fn view(app: &mut App, ui: &mut egui::Ui, top: impl FnOnce(&mut App, &mut egui::Ui)) {
    let ctx = ui.ctx().clone();
    if app
        .lookup
        .editions
        .list
        .as_ref()
        .is_none_or(|(_, at)| at.elapsed() > Duration::from_secs(30))
    {
        let list = pandeh_lookup::other_editions(&app.conn).unwrap_or_default();
        let ids: Vec<i64> = list.iter().map(|o| o.gallery_id).collect();
        app.lookup.editions.copies =
            pandeh_lookup::other_copies(&app.conn, &ids).unwrap_or_default();
        app.lookup
            .editions
            .count
            .store(list.len(), std::sync::atomic::Ordering::Relaxed);
        app.lookup.editions.list = Some((list, Instant::now()));
    }
    let mut list = app
        .lookup
        .editions
        .list
        .as_ref()
        .map(|l| l.0.clone())
        .unwrap_or_default();
    let cols = [
        crate::widgets::Col {
            label: "Yours",
            width: 320.0,
            flex: true,
            sort: Some(true),
            hide: false,
        },
        crate::widgets::Col {
            label: "Edition",
            width: 100.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        crate::widgets::Col {
            label: "Linked to",
            width: 360.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        crate::widgets::Col {
            label: "There",
            width: 100.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
        crate::widgets::Col {
            label: "Copies",
            width: 60.0,
            flex: false,
            sort: Some(false),
            hide: false,
        },
        crate::widgets::Col {
            label: "Linked",
            width: 90.0,
            flex: false,
            sort: Some(true),
            hide: false,
        },
    ];
    let how = |o: &OtherEdition| if o.auto { "by itself" } else { "by hand" };
    let counts: HashMap<i64, usize> = app
        .lookup
        .editions
        .copies
        .iter()
        .map(|(g, c)| (*g, c.len()))
        .collect();
    let copies_of = |g: i64| counts.get(&g).copied().unwrap_or(0);
    let title = |app: &mut App, gid: i64, fallback: &str| {
        app.card(gid)
            .map(|c| app.shown_title(&c.g))
            .unwrap_or_else(|| fallback.to_string())
    };
    if let Some((col, high_first)) = app.cols.get("lookup-editions").and_then(|c| c.sort) {
        let key = |o: &OtherEdition| -> String {
            match col {
                // By both editions, so each kind of mismatch is together (a run to Shift-click).
                1 => format!(
                    "{} / {} / {}",
                    says(&o.yours),
                    says(&o.theirs),
                    o.folder_name.to_lowercase()
                ),
                2 => o.site_title.to_lowercase(),
                3 => format!(
                    "{} / {} / {}",
                    says(&o.theirs),
                    says(&o.yours),
                    o.folder_name.to_lowercase()
                ),
                // Most other copies first (numbers high to low, as elsewhere).
                4 => format!("{:06}", 999_999 - copies_of(o.gallery_id)),
                5 => how(o).to_string(),
                _ => o.folder_name.to_lowercase(),
            }
        };
        list.sort_by_cached_key(key);
        // Names A to Z first, as the other lists (the copies' key is reversed already).
        if !high_first {
            list.reverse();
        }
    }
    let ids: Vec<i64> = list.iter().map(|o| o.gallery_id).collect();
    let ed = &mut app.lookup.editions;
    ed.picked.retain(|g| ids.contains(g));
    if ed.selected.is_none_or(|g| !ids.contains(&g)) {
        ed.selected = ids.first().copied();
    }
    let at = ids.iter().position(|g| Some(*g) == ed.selected);
    let mut act: Option<(Vec<i64>, Act)> = None;
    let mut moved = false;
    // ↑ ↓ move (Shift picks along), Ctrl+A picks all, Esc clears, Enter searches again.
    let typing = ctx.memory(|m| m.focused().is_some());
    if !typing
        && !app.org.typing
        && !app.tools.open
        && !app.tools.settings_open
        && app.reader.is_none()
        && !ids.is_empty()
    {
        let (up, down, enter, esc, all, shift) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
                i.modifiers.command && i.key_pressed(egui::Key::A),
                i.modifiers.shift,
            )
        });
        let ed = &mut app.lookup.editions;
        let here = at.unwrap_or(0);
        let to = if up {
            here.saturating_sub(1)
        } else if down {
            (here + 1).min(ids.len() - 1)
        } else {
            here
        };
        if to != here {
            if shift {
                let from = ed
                    .anchor
                    .and_then(|a| ids.iter().position(|g| *g == a))
                    .unwrap_or(here);
                ed.anchor.get_or_insert(ids[here]);
                ed.picked = ids[from.min(to)..=from.max(to)].iter().copied().collect();
            } else {
                ed.picked.clear();
                ed.anchor = Some(ids[to]);
            }
            ed.selected = Some(ids[to]);
            moved = true;
        }
        if all {
            ed.picked = ids.iter().copied().collect();
        }
        if esc {
            ed.picked.clear();
        }
        if enter {
            let these = if ed.picked.len() > 1 {
                ed.picked.iter().copied().collect()
            } else {
                ed.selected.into_iter().collect()
            };
            act = Some((these, Act::SearchAgain));
        }
    }

    crate::library::side_or_bottom(&ctx, "lookup_editions_details", 420.0).show(ui, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(4.0);
            let picked: Vec<i64> = app.lookup.editions.picked.iter().copied().collect();
            if picked.len() > 1 {
                ui.label(egui::RichText::new(format!("{} picked", picked.len())).strong());
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button(format!("Search again ({})", picked.len())).on_hover_text("Enter. Takes each one's link off and searches for it again on that site. Tools → Undo takes it back").clicked() {
                        act = Some((picked.clone(), Act::SearchAgain));
                    }
                    if ui.button(format!("Right as they are ({})", picked.len())).on_hover_text("Keeps their links; they aren't listed here again. Tools → Undo takes it back").clicked() {
                        act = Some((picked.clone(), Act::RightAsItIs));
                    }
                });
                ui.add_space(4.0);
                ui.weak("Ctrl or Shift click to pick more, Ctrl+A for all, Esc to clear.");
                return;
            }
            let Some(o) = list.iter().find(|o| Some(o.gallery_id) == app.lookup.editions.selected).cloned() else {
                ui.weak(if list.is_empty() { NOTHING } else { "Pick one to see it here." });
                return;
            };
            let name = title(app, o.gallery_id, &o.folder_name);
            if ui.add(egui::Label::new(egui::RichText::new(&name).strong()).wrap().sense(egui::Sense::click())).on_hover_text("Click for its pages (closing the reader comes back here)").clicked() {
                act = Some((vec![o.gallery_id], Act::Read(o.gallery_id)));
            }
            ui.add_space(4.0);
            egui::Grid::new("edition-facts").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                ui.weak("Folder name");
                ui.add(egui::Label::new(&o.folder_name).wrap());
                ui.end_row();
                ui.weak("Its edition");
                crate::widgets::fact(ui, egui::RichText::new(says(&o.yours)).strong());
                ui.end_row();
                ui.weak("Linked to");
                ui.add(egui::Label::new(&o.site_title).wrap());
                ui.end_row();
                ui.weak("That edition");
                crate::widgets::fact(ui, egui::RichText::new(says(&o.theirs)).strong().color(crate::lookup_ui::WARN));
                ui.end_row();
                ui.weak("Pages");
                ui.label(if o.site_pages > 0 && o.site_pages != o.pages { format!("{} here, {} there", o.pages, o.site_pages) } else { o.pages.to_string() });
                ui.end_row();
                ui.weak("Linked");
                crate::widgets::fact(ui, if o.auto { "by the lookup, on its own" } else { "by hand, in review or from the browser" });
                ui.end_row();
            });
            ui.add_space(6.0);
            let w = ui.available_width().clamp(80.0, 220.0);
            crate::tools::cover(app, ui, o.gallery_id, egui::vec2(w, w * 1.42));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Search again").on_hover_text("Enter. Takes this link off and searches for it again on that site, where the right edition now ranks first (the folder name's edition decides). Tools → Undo takes it back").clicked() {
                    act = Some((vec![o.gallery_id], Act::SearchAgain));
                }
                if ui.button("Right as it is").on_hover_text("Keeps the link (the folder name is wrong, say); it isn't listed here again. Tools → Undo takes it back").clicked() {
                    act = Some((vec![o.gallery_id], Act::RightAsItIs));
                }
                if ui.button("Pages").on_hover_text("Its pages as thumbnails, to check; closing the reader comes back here").clicked() {
                    act = Some((vec![o.gallery_id], Act::Read(o.gallery_id)));
                }
                if ui.button("Open the site's page").clicked() {
                    act = Some((vec![o.gallery_id], Act::Open));
                }
            });
            // The other copies of this work here: another edition kept too, or the same twice.
            let copies = app.lookup.editions.copies.get(&o.gallery_id).cloned().unwrap_or_default();
            ui.add_space(10.0);
            ui.label(egui::RichText::new(format!("Other copies here ({})", copies.len())).strong())
                .on_hover_text("Galleries of the same work: the same title and circle or artist once brackets are left aside, or linked to the same gallery");
            if copies.is_empty() {
                ui.weak("None: this is the only copy of it in the library.");
            }
            for c in &copies {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    crate::tools::cover(app, ui, c.gallery_id, egui::vec2(48.0, 68.0));
                    ui.vertical(|ui| {
                        if ui.add(egui::Label::new(egui::RichText::new(&c.folder_name).small()).wrap().sense(egui::Sense::click())).on_hover_text("Click for its pages").clicked() {
                            act = Some((vec![o.gallery_id], Act::Read(c.gallery_id)));
                        }
                        let tone = if c.editions == o.yours { ui.visuals().text_color() } else { crate::lookup_ui::WARN };
                        let link = match (&c.url, c.same_link) {
                            (Some(_), true) => "linked to the same gallery",
                            (Some(_), false) => "linked elsewhere",
                            (None, _) => "not linked",
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(says(&c.editions)).small().strong().color(tone));
                            ui.label(egui::RichText::new(format!("· {} pages · {link}", c.pages)).small().weak());
                        });
                    });
                });
            }
        });
    });

    egui::CentralPanel::default().show(ui, |ui| {
        top(app, ui);
        ui.separator();
        ui.weak("Linked galleries whose folder name and link name different editions (decensored, uncensored or colorized): each edition is a separate release, so the link is most likely wrong, made before the lookup told them apart.");
        ui.add_space(4.0);
        let (places, _) = app.list_header(ui, "lookup-editions", &cols);
        if list.is_empty() {
            ui.add_space(8.0);
            ui.weak(NOTHING);
            return;
        }
        let text = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        const ROW_H: f32 = 22.0;
        egui::ScrollArea::vertical().id_salt("editions-list").auto_shrink([false, false]).show_rows(ui, ROW_H, list.len(), |ui, range| {
            for i in range {
                let o = &list[i];
                let gid = o.gallery_id;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::click());
                let name = title(app, gid, &o.folder_name);
                let cells: Vec<(String, f32, f32, Color32)> = [
                    (name, text),
                    (says(&o.yours), text),
                    (o.site_title.clone(), weak),
                    (says(&o.theirs), crate::lookup_ui::WARN),
                    (match copies_of(gid) {
                        0 => String::new(),
                        n => n.to_string(),
                    }, text),
                    (how(o).to_string(), weak),
                ]
                .into_iter()
                .zip(&places)
                .map(|((t, c), (x, w))| (t, *x, *w, c))
                .collect();
                let ed = &mut app.lookup.editions;
                let sel = crate::widgets::row_lit(ed.picked.len(), ed.picked.contains(&gid), Some(gid) == ed.selected);
                crate::lookup_ui::paint_row(ui, rect, sel, crate::widgets::row_hovered(ui, &resp), &cells);
                if sel && moved && Some(gid) == ed.selected {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    let m = ui.input(|i| i.modifiers);
                    if m.command {
                        if ed.picked.is_empty() {
                            ed.picked.extend(ed.selected);
                        }
                        if !ed.picked.remove(&gid) {
                            ed.picked.insert(gid);
                        }
                        ed.anchor = Some(gid);
                    } else if m.shift {
                        let from = ed.anchor.or(ed.selected).and_then(|a| ids.iter().position(|g| *g == a)).unwrap_or(i);
                        ed.picked = ids[from.min(i)..=from.max(i)].iter().copied().collect();
                    } else {
                        ed.picked.clear();
                        ed.anchor = Some(gid);
                    }
                    ed.selected = Some(gid);
                }
                if resp.secondary_clicked() && !ed.picked.contains(&gid) {
                    ed.picked.clear();
                    ed.anchor = Some(gid);
                    ed.selected = Some(gid);
                }
                if resp.double_clicked() {
                    act = Some((vec![gid], Act::Read(gid)));
                }
                let these: Vec<i64> = if ed.picked.contains(&gid) { ids.iter().copied().filter(|g| ed.picked.contains(g)).collect() } else { vec![gid] };
                resp.context_menu(|ui| {
                    let n = crate::widgets::count(these.len());
                    if ui.button(format!("Search again{n}")).on_hover_text("Enter. Takes the link off and searches for it again on that site. Tools → Undo takes it back").clicked() {
                        act = Some((these.clone(), Act::SearchAgain));
                        ui.close();
                    }
                    if ui.button(format!("{}{n}", if these.len() > 1 { "Right as they are" } else { "Right as it is" })).on_hover_text("Keeps the link; not listed here again. Tools → Undo takes it back").clicked() {
                        act = Some((these.clone(), Act::RightAsItIs));
                        ui.close();
                    }
                    ui.separator();
                    if these.len() == 1 && ui.button("Pages").clicked() {
                        act = Some((these.clone(), Act::Read(these[0])));
                        ui.close();
                    }
                    if these.len() == 1 && ui.button("Open the site's page").clicked() {
                        act = Some((these.clone(), Act::Open));
                        ui.close();
                    }
                    if ui.button(format!("Show in the library{n}")).clicked() {
                        act = Some((these.clone(), Act::Show));
                        ui.close();
                    }
                });
            }
        });
    });

    let Some((these, a)) = act else { return };
    if let Act::Read(gid) = a {
        if app.read_gallery(gid) {
            if let Some(reader) = app.reader.as_mut() {
                reader.grid = true;
            }
        }
        return;
    }
    let picked: std::collections::HashSet<i64> = these.iter().copied().collect();
    let chosen: Vec<OtherEdition> = list
        .iter()
        .filter(|o| picked.contains(&o.gallery_id))
        .cloned()
        .collect();
    if chosen.is_empty() {
        return;
    }
    // The next one along, once these are gone.
    let last = ids.iter().rposition(|g| picked.contains(g)).unwrap_or(0);
    let next = ids[last..]
        .iter()
        .chain(ids[..last].iter().rev())
        .find(|g| !picked.contains(g))
        .copied();
    let go_on = move |app: &mut App| {
        let ed = &mut app.lookup.editions;
        ed.picked.clear();
        ed.selected = next;
        ed.anchor = next;
        app.other_editions_changed();
    };
    let what = pandeh_core::history::what(&app.conn, &these);
    match a {
        Act::SearchAgain => {
            let of = chosen.len();
            app.job(
                &ctx,
                format!("Taking the links off {what} to search again"),
                of,
                move |conn| {
                    let now = pandeh_core::now_ms();
                    let mut queued = 0;
                    let summary =
                        format!("Other edition, link taken off and searched again: {what}");
                    pandeh_core::history::change_steps(
                        conn,
                        "lookup",
                        &summary,
                        &these,
                        &chosen,
                        |c, o| {
                            if pandeh_lookup::unlink_and_search(c, o, now)? {
                                queued += 1;
                            }
                            Ok(())
                        },
                    )
                    .map(|_| queued)
                },
                move |app, ctx, result| {
                    app.status = Some(match &result {
                        Err(e) => format!("Couldn't search again: {e:#}"),
                        Ok(queued) if *queued == of => format!("Searching again for {queued} (their links taken off)."),
                        Ok(queued) => format!("Links taken off {of}; {queued} searched again (the others are still linked elsewhere, or their site isn't searched)."),
                    });
                    app.lookup_changed();
                    if result.is_ok_and(|queued| queued > 0) {
                        app.start_lookup(ctx);
                    }
                    go_on(app);
                },
            );
        }
        Act::RightAsItIs => app.job(
            &ctx,
            format!("Marking {what} right as it is"),
            chosen.len(),
            move |conn| {
                let summary = format!("Other edition, right as it is: {what}");
                pandeh_core::history::change_steps(
                    conn,
                    "lookup",
                    &summary,
                    &these,
                    &chosen,
                    |c, o| pandeh_lookup::edition_checked(c, o.gallery_id),
                )
            },
            move |app, _, result| {
                if let Err(e) = result {
                    app.status = Some(format!("Could not save that: {e:#}"));
                }
                go_on(app);
            },
        ),
        Act::Open => ctx.open_url(egui::OpenUrl::new_tab(chosen[0].url.clone())),
        Act::Show => {
            app.lookup.open = false;
            app.select_in_library(&these);
        }
        Act::Read(_) => {}
    }
}
