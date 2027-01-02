//! Gallery groups (pandeh_core::groups) on screen: the Dupe Checker's Gallery groups tab, with
//! groups worth making and those made, their part of the details panel, and the ranking in
//! Settings that says which copy of a group opens.

use crate::dupes_ui::{keys_choose, list_cover, list_keys, step, title_link, trouble};
use crate::keys::Choice;
use crate::App;
use eframe::egui::{self, Color32};
use pandeh_core::groups::{self, Copy, Group, Ranking, Rule};
use pandeh_core::history;
use std::collections::{HashMap, HashSet};

/// Which list the tab shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    Suggested,
    Made,
}

#[derive(Default)]
pub struct GroupsUi {
    pub list: Vec<Group>,
    /// Each grouped gallery's group: its place in `list`.
    of: HashMap<i64, usize>,
    pub shown: Shown,
    /// Groups worth making, once looked for.
    suggested: Option<Vec<Vec<Copy>>>,
    /// Looked for before something changed: to be looked for again when next shown.
    stale: bool,
    looking: bool,
    at: usize,
    picked: HashSet<Vec<i64>>,
    anchor: Option<Vec<i64>>,
    ranking: Option<Ranking>,
    /// The translator being typed for the ranking.
    add_translator: String,
    /// The gallery whose translator is being set, and what is typed.
    translator: Option<(i64, String)>,
}

impl GroupsUi {
    pub fn of(&self, gid: i64) -> Option<&Group> {
        self.of.get(&gid).map(|i| &self.list[*i])
    }
}

/// A row of either list.
#[derive(Clone)]
struct Row {
    ids: Vec<i64>,
    copies: Vec<Copy>,
    /// The group's number, and whether it is ranked by hand; None for a suggestion.
    group: Option<(i64, bool)>,
}

/// What was asked for on a row.
enum Act {
    /// Group these, with one first or by the ranking.
    Together(Vec<Vec<i64>>, Option<i64>),
    /// Not the same gallery: all of them, or one of the rest.
    Apart(Vec<Vec<i64>>, Option<i64>),
    Order(i64, Option<Vec<i64>>),
    TakeOut(i64),
    Ungroup(Vec<i64>),
    Translator(i64),
    Read(i64),
    Show(i64),
}

pub(crate) const TOGETHER_TIP: &str = "Shows them as one in the library: the copy ranked first opens, and the others are in its details. Nothing is moved or deleted, and each keeps its own rating, tags and reading place (Tools → Undo takes it back)";
const FIRST_TIP: &str = "This copy opens, and stands for the group in the library. Ranks this group by hand, whatever the ranking in Settings says";
const UP_TIP: &str = "One place up in this group's own order";
const OUT_TIP: &str = "Takes this copy out of the group: it is listed by itself again";
const TRANSLATOR_TIP: &str = "Who translated this copy, if its name doesn't say or was read wrong. Kept as a tag, translator:name";
pub(crate) const UNGROUP_TIP: &str =
    "Lists every copy by itself again (Tools → Undo takes it back)";
const APART_TIP: &str = "Never suggest these together again (Tools → Undo takes it back)";
const BY_SETTINGS_TIP: &str =
    "Drops this group's own order: the ranking in Settings → Library says which copy opens";

impl App {
    /// Read the groups again: something they go by may have changed.
    pub(crate) fn refresh_groups(&mut self) {
        let g = &mut self.groups;
        g.list = groups::list(&self.conn).unwrap_or_else(|e| {
            pandeh_core::log::warn("library", format!("Reading the gallery groups: {e:#}"));
            Vec::new()
        });
        let of = g.list.iter().enumerate();
        g.of = of
            .flat_map(|(i, g)| g.ids().into_iter().map(move |id| (id, i)))
            .collect();
        g.stale = true;
    }

    /// Look for groups worth making, when that wasn't done since something changed.
    fn look_for_groups(&mut self, ctx: &egui::Context) {
        let g = &mut self.groups;
        if g.looking || (g.suggested.is_some() && !g.stale) {
            return;
        }
        (g.looking, g.stale) = (true, false);
        let (tx, ctx2) = (self.events_tx.clone(), ctx.clone());
        let started = crate::store::own_thread(&self.db_path, "groups", move |conn| {
            let running = pandeh_core::log::begin("tools", "Looking for galleries to group");
            let found = groups::suggest(conn);
            // Before the window draws the result, or it says it is looking until the next frame.
            drop(running);
            let _ = tx.send(crate::Event::JobDone(Box::new(move |app, _| {
                app.groups.looking = false;
                app.groups.suggested = Some(found.unwrap_or_else(|e| {
                    app.status = Some(format!("Could not look for galleries to group: {e:#}"));
                    Vec::new()
                }));
            })));
            ctx2.request_repaint();
        });
        if let Err(e) = started {
            self.groups.looking = false;
            self.groups.suggested = Some(Vec::new());
            self.status = Some(format!("Could not start: {e:#}"));
        }
    }

    /// After groups changed: what goes by them, everywhere.
    fn groups_changed(&mut self, ctx: &egui::Context) {
        self.groups.picked.clear();
        self.data_changed(ctx);
    }

    /// Group each of these sets of galleries; `first` opens, or whichever ranks first.
    pub(crate) fn group_galleries(
        &mut self,
        ctx: &egui::Context,
        sets: Vec<Vec<i64>>,
        first: Option<i64>,
    ) {
        let size = sets.iter().map(Vec::len).sum();
        self.job(
            ctx,
            format!("Grouping {} sets of galleries", sets.len()),
            size,
            move |conn| {
                let mut done = Vec::new();
                let steps = pandeh_core::db::in_steps(conn, &sets, |c, ids| {
                    groups::group(c, ids, first)?;
                    done.push(ids.clone());
                    Ok(())
                });
                (done, steps)
            },
            move |app, ctx, (done, steps)| {
                // At once, so that a key pressed again acts on the next row.
                let whole = |ids: &[i64]| done.iter().any(|d| ids.iter().all(|id| d.contains(id)));
                if let Some(list) = &mut app.groups.suggested {
                    list.retain(|s| !whole(&s.iter().map(|c| c.id).collect::<Vec<_>>()));
                }
                if let Some(list) = &mut app.tools.dupes {
                    list.retain(|g| !whole(&g.ids));
                }
                app.tools.versions.retain(|v| !whole(&[v.older, v.newer]));
                app.status = match trouble(steps) {
                    Some(e) => Some(format!("Could not group them: {e}")),
                    None if done.len() == 1 => Some(format!(
                        "Grouped {} galleries: the library shows them as one.",
                        done[0].len()
                    )),
                    None => Some(format!("Made {} groups.", done.len())),
                };
                app.groups_changed(ctx);
                if let [one] = &done[..] {
                    app.reveal_gid = app
                        .groups
                        .of(one[0])
                        .map(|g| g.copies[0].id)
                        .filter(|_| !app.doubles.open && app.reader.is_none());
                    app.multi.clear();
                }
            },
        );
    }

    /// The galleries selected in the library, as one group.
    pub(crate) fn group_selected(&mut self, ctx: &egui::Context) {
        let ids = self.targets();
        if ids.len() < 2 {
            self.status = Some("Select the copies to group first (Ctrl+click).".into());
            return;
        }
        self.group_galleries(ctx, vec![ids], None);
    }

    /// A small change to groups, done at once.
    fn change_groups(
        &mut self,
        ctx: &egui::Context,
        what: &str,
        f: impl FnOnce(&pandeh_core::rusqlite::Connection) -> anyhow::Result<()>,
    ) {
        self.status = match f(&self.conn) {
            Ok(()) => Some(what.to_string()),
            Err(e) => Some(format!("Could not change the group: {e:#}")),
        };
        self.groups_changed(ctx);
    }

    pub(crate) fn ungroup(&mut self, ctx: &egui::Context, ids: Vec<i64>) {
        self.change_groups(ctx, "Ungrouped: every copy is listed again.", |c| {
            groups::ungroup(c, &ids)
        });
    }

    fn not_the_same(&mut self, ctx: &egui::Context, sets: Vec<Vec<i64>>, one: Option<i64>) {
        self.job(
            ctx,
            "Leaving suggestions out",
            sets.iter().map(Vec::len).sum(),
            move |conn| {
                let steps = pandeh_core::db::in_steps(conn, &sets, |c, ids| {
                    groups::not_the_same(c, ids, one)
                });
                (sets, steps)
            },
            move |app, ctx, (sets, steps)| {
                if let Some(list) = &mut app.groups.suggested {
                    for s in list.iter_mut() {
                        let ids: Vec<i64> = s.iter().map(|c| c.id).collect();
                        if sets.contains(&ids) {
                            s.retain(|c| one.is_some_and(|o| o != c.id));
                        }
                    }
                    list.retain(|s| s.len() > 1);
                }
                if let Some(e) = trouble(steps) {
                    app.status = Some(format!("Could not save that: {e}"));
                }
                app.groups_changed(ctx);
            },
        );
    }

    fn set_translator(&mut self, ctx: &egui::Context, gid: i64, name: &str) {
        let name = name.trim().to_string();
        let what = history::what(&self.conn, &[gid]);
        let summary = if name.is_empty() {
            format!("Translator cleared: {what}")
        } else {
            format!("Translator {name}: {what}")
        };
        let done = history::change(&self.conn, "tags", &summary, &[gid], |c| {
            groups::set_translator(c, gid, &name)
        });
        if let Err(e) = done {
            self.status = Some(format!("Could not save the translator: {e:#}"));
        }
        self.groups_changed(ctx);
    }

    fn group_act(&mut self, ctx: &egui::Context, act: Act) {
        match act {
            Act::Together(sets, first) => self.group_galleries(ctx, sets, first),
            Act::Apart(sets, one) => self.not_the_same(ctx, sets, one),
            Act::Order(group, Some(order)) => {
                self.change_groups(ctx, "Ranked by hand.", |c| {
                    groups::set_order(c, group, Some(&order))
                });
            }
            Act::Order(group, None) => {
                self.change_groups(ctx, "Ranked as Settings say.", |c| {
                    groups::set_order(c, group, None)
                });
            }
            Act::TakeOut(gid) => {
                self.change_groups(ctx, "Taken out of its group.", |c| groups::take_out(c, gid));
            }
            Act::Ungroup(ids) => self.ungroup(ctx, ids),
            Act::Translator(gid) => {
                let copies = groups::copies(&self.conn, &[gid]).unwrap_or_default();
                let now = copies.into_iter().next().and_then(|c| c.translator);
                self.groups.translator = Some((gid, now.unwrap_or_default()));
            }
            Act::Read(gid) => {
                self.doubles.open = false;
                self.read_gallery(gid);
            }
            Act::Show(gid) => self.show_in_library(gid),
        }
    }

    /// The group or suggestion holding a gallery, chosen and scrolled to (a marker clicked, or
    /// a change undone).
    pub(crate) fn go_to_group(&mut self, gid: i64) -> bool {
        if let Some(i) = self.groups.of.get(&gid) {
            (self.groups.shown, self.groups.at) = (Shown::Made, *i);
        } else {
            let sets = self.groups.suggested.iter().flatten();
            let Some(i) = sets.clone().position(|s| s.iter().any(|c| c.id == gid)) else {
                return false;
            };
            (self.groups.shown, self.groups.at) = (Shown::Suggested, i);
        }
        self.groups.picked.clear();
        self.doubles.scroll_to = true;
        true
    }

    /// The tab's label, with how many groups there are.
    pub(crate) fn groups_tab_label(&self) -> String {
        match self.groups.list.len() {
            0 => "Gallery groups".into(),
            n => format!("Gallery groups ({n})"),
        }
    }
}

/// `ids` with the copy at `at` one place up, or first.
fn moved(ids: &[i64], at: usize, first: bool) -> Vec<i64> {
    let mut ids = ids.to_vec();
    if first {
        ids[..=at].rotate_right(1);
    } else if at > 0 {
        ids.swap(at, at - 1);
    }
    ids
}

/// Why the first copy of a group opens: "English", "ranked by hand".
fn why_first(ranking: &Ranking, copies: &[Copy], by_hand: bool) -> String {
    if by_hand {
        return "ranked by hand".into();
    }
    match copies {
        [a, b, ..] => match ranking.why(a, b) {
            Some(rule) => rule.label(),
            None => "nothing in the ranking tells them apart".into(),
        },
        _ => String::new(),
    }
}

/// A row's height: its heading, a line for each copy, and its buttons, or the covers.
fn row_h(copies: usize) -> f32 {
    (12.0 + 22.0 * (copies + 2) as f32).max(112.0)
}

pub fn view(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if app.groups.shown == Shown::Suggested {
        app.look_for_groups(&ctx);
    }
    egui::CentralPanel::default().show(ui, |ui| {
        ui.horizontal(|ui| {
            let n = app.groups.suggested.as_ref().map(Vec::len);
            let label = n.map_or("Suggested".to_string(), |n| format!("Suggested ({n})"));
            for (shown, label) in [
                (Shown::Suggested, label),
                (Shown::Made, format!("Groups ({})", app.groups.list.len())),
            ] {
                if ui.selectable_label(app.groups.shown == shown, label).clicked() {
                    app.groups.shown = shown;
                    app.groups.at = 0;
                    app.groups.picked.clear();
                }
            }
            ui.separator();
            if ui
                .button("Which copy opens (in Settings)")
                .on_hover_text("The ranking every group goes by that you haven't ranked by hand: languages, translators, editions")
                .clicked()
            {
                app.tools.settings_open = true;
                app.tools.settings_page = crate::tools::SettingsPage::Library;
            }
            if app.groups.looking {
                crate::widgets::spinner(ui);
                ui.label("Looking…");
            }
        });
        let ranking = app.ranking().clone();
        let rows: Vec<Row> = match app.groups.shown {
            Shown::Suggested => {
                ui.weak("Galleries that look like versions of one another: the same title by the same artist or circle, in another language, by another translator, or in another edition. Grouped, the library shows them as one and opens the copy ranked first. Nothing is moved or deleted.");
                let sets = app.groups.suggested.iter().flatten();
                sets.map(|s| Row { ids: s.iter().map(|c| c.id).collect(), copies: s.clone(), group: None }).collect()
            }
            Shown::Made => {
                ui.weak("Each group is one gallery in the library. Its first copy opens; the others are in the details panel. A search that only another copy matches shows that copy.");
                let list = app.groups.list.iter();
                list.map(|g| Row { ids: g.ids(), copies: g.copies.clone(), group: Some((g.id, g.own_order)) }).collect()
            }
        };
        ui.add_space(4.0);
        if rows.is_empty() {
            ui.label(match app.groups.shown {
                Shown::Suggested if app.groups.suggested.is_none() => "",
                Shown::Suggested => "Nothing to suggest. Galleries selected in the library can be grouped from their right-click menu.",
                Shown::Made => "No groups yet. Make them from Suggested, from Duplicate galleries, or from a selection in the library (right-click → Group).",
            });
            return;
        }
        if let Some(act) = list(app, ui, &rows, &ranking) {
            app.group_act(&ctx, act);
        }
    });
}

fn list(app: &mut App, ui: &mut egui::Ui, rows: &[Row], ranking: &Ranking) -> Option<Act> {
    let mut act: Option<Act> = None;
    let (up, down, enter) = list_keys(app, ui);
    let (at, moved_to) = step(app.groups.at, rows.len(), up, down);
    app.groups.at = at;
    let keys: Vec<Vec<i64>> = rows.iter().map(|r| r.ids.clone()).collect();
    let g = &mut app.groups;
    g.picked.retain(|k| keys.contains(k));
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        g.picked.clear();
    }
    crate::widgets::pick_follows(&mut g.picked, &mut g.anchor, &keys[at], moved_to);
    let row = &rows[at];
    if keys_choose(app, app.groups.picked.len()) {
        let nth = |n: usize| row.ids.get(n - 1).copied();
        match (ui.input(crate::keys::choice), row.group) {
            (Some(Choice::Nth(n)), None) => {
                act = nth(n).map(|id| Act::Together(vec![row.ids.clone()], Some(id)));
            }
            (Some(Choice::Nth(n)), Some((group, _))) if n <= row.ids.len() => {
                act = Some(Act::Order(group, Some(moved(&row.ids, n - 1, true))));
            }
            (Some(Choice::Together), None) => {
                act = Some(Act::Together(vec![row.ids.clone()], None));
            }
            (Some(Choice::None), None) => act = Some(Act::Apart(vec![row.ids.clone()], None)),
            _ => {}
        }
        if let Some(gid) = ui.input(crate::keys::hide_choice).and_then(nth) {
            let ctx = ui.ctx().clone();
            app.hide_ids(&ctx, vec![gid], !app.tools.hidden_ids.contains(&gid));
        }
        if enter {
            act = Some(Act::Show(row.ids[0]));
        }
    }

    // Where each row starts, and the end of the last.
    let gap = ui.spacing().item_spacing.y;
    let mut tops = vec![0.0];
    for r in rows {
        tops.push(tops[tops.len() - 1] + row_h(r.copies.len()) + gap);
    }
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("groups-list", app.groups.shown == Shown::Made))
        .auto_shrink([false, false]);
    if std::mem::take(&mut app.doubles.scroll_to) {
        let middle = (ui.available_height() - row_h(row.copies.len())) / 2.0;
        area = area.vertical_scroll_offset((tops[at] - middle).max(0.0));
    }
    area.show_viewport(ui, |ui, seen| {
        ui.set_height(tops[rows.len()]);
        let origin = ui.max_rect().min;
        let w = ui.available_width();
        let place = |i: usize| {
            let min = origin + egui::vec2(0.0, tops[i]);
            egui::Rect::from_min_size(min, egui::vec2(w, tops[i + 1] - tops[i] - gap))
        };
        if moved_to {
            ui.scroll_to_rect(place(at), None);
        }
        for i in 0..rows.len() {
            if tops[i + 1] < seen.min.y || tops[i] > seen.max.y {
                continue;
            }
            let done = one_row(app, ui, place(i), rows, &keys, i, at, ranking);
            act = act.take().or(done);
        }
    });
    act
}

#[allow(clippy::too_many_arguments)]
fn one_row(
    app: &mut App,
    ui: &mut egui::Ui,
    rect: egui::Rect,
    rows: &[Row],
    keys: &[Vec<i64>],
    i: usize,
    at: usize,
    ranking: &Ranking,
) -> Option<Act> {
    let row = &rows[i];
    let mut act: Option<Act> = None;
    let id = egui::Id::unique(("group-row", row.ids[0]));
    let resp = ui.interact(rect, id, egui::Sense::click());
    let picked = &app.groups.picked;
    let lit = crate::widgets::row_lit(picked.len(), picked.contains(&row.ids), i == at);
    crate::widgets::fill_row(ui, rect, lit, crate::widgets::row_hovered(ui, &resp));
    if resp.clicked() || resp.secondary_clicked() {
        app.groups.at = i;
    }
    let g = &mut app.groups;
    crate::widgets::pick_rows(ui, &resp, &mut g.picked, &mut g.anchor, keys, i);
    if let Some(one) = crate::widgets::sole_pick(&g.picked, keys).filter(|_| resp.clicked()) {
        g.at = one;
    }
    resp.context_menu(|ui| {
        let these: Vec<&Row> = rows
            .iter()
            .filter(|r| app.groups.picked.contains(&r.ids))
            .collect();
        let n = if these.len() > 1 {
            format!(" ({})", these.len())
        } else {
            String::new()
        };
        let sets = || these.iter().map(|r| r.ids.clone()).collect::<Vec<_>>();
        if row.group.is_none() {
            if ui
                .button(format!("Group these{n}"))
                .on_hover_text(TOGETHER_TIP)
                .clicked()
            {
                act = Some(Act::Together(sets(), None));
                ui.close();
            }
            if ui
                .button(format!("Not the same gallery{n}"))
                .on_hover_text(APART_TIP)
                .clicked()
            {
                act = Some(Act::Apart(sets(), None));
                ui.close();
            }
        } else if ui
            .button(format!("Ungroup{n}"))
            .on_hover_text(UNGROUP_TIP)
            .clicked()
        {
            act = Some(Act::Ungroup(sets().into_iter().flatten().collect()));
            ui.close();
        }
    });
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(4.0))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    // Text that can be selected would take the row's clicks.
    child.style_mut().interaction.selectable_labels = false;
    child.visuals_mut().weak_text_color = Some(crate::widgets::weak_on(ui.visuals(), lit));
    for &gid in row.ids.iter().take(2) {
        list_cover(app, &mut child, gid);
    }
    child.add_space(8.0);
    child.vertical(|ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.strong(format!("{} copies", row.copies.len()));
            let why = why_first(ranking, &row.copies, row.group.is_some_and(|g| g.1));
            ui.weak(format!("1 opens: {why}"));
            let into = row.ids.iter().find_map(|id| app.groups.of(*id));
            if let Some(g) = into.filter(|_| row.group.is_none()) {
                ui.weak(format!("· adds to a group of {}", g.copies.len()));
            }
        });
        for (n, copy) in row.copies.iter().enumerate() {
            let done = ui.horizontal(|ui| copy_line(app, ui, row, n, copy)).inner;
            act = act.take().or(done);
        }
        ui.horizontal(|ui| match row.group {
            None => {
                if ui
                    .small_button("Group these")
                    .on_hover_text(format!("G, on the row picked. {TOGETHER_TIP}"))
                    .clicked()
                {
                    act = Some(Act::Together(vec![row.ids.clone()], None));
                }
                if ui
                    .small_button("Not the same gallery")
                    .on_hover_text(format!("Q, on the row picked. {APART_TIP}"))
                    .clicked()
                {
                    act = Some(Act::Apart(vec![row.ids.clone()], None));
                }
            }
            Some((group, by_hand)) => {
                if ui
                    .small_button("Ungroup")
                    .on_hover_text(UNGROUP_TIP)
                    .clicked()
                {
                    act = Some(Act::Ungroup(row.ids.clone()));
                }
                if by_hand
                    && ui
                        .small_button("Rank as Settings say")
                        .on_hover_text(BY_SETTINGS_TIP)
                        .clicked()
                {
                    act = Some(Act::Order(group, None));
                }
            }
        });
    });
    if resp.double_clicked() {
        act = Some(Act::Show(row.ids[0]));
    }
    act
}

/// One copy of a row: its number and buttons, what tells it from the others, its title.
fn copy_line(app: &mut App, ui: &mut egui::Ui, row: &Row, at: usize, copy: &Copy) -> Option<Act> {
    let (gid, n) = (copy.id, at + 1);
    let mut act = None;
    let number = match row.group {
        None => format!("{n} groups these with this copy first, on the row picked (↑ ↓)"),
        Some(_) => format!("{n} puts this copy first, on the row picked (↑ ↓)"),
    };
    ui.strong(format!("{n}.")).on_hover_text(number);
    match row.group {
        None => {
            if ui
                .small_button("Group, this first")
                .on_hover_text(FIRST_TIP)
                .clicked()
            {
                act = Some(Act::Together(vec![row.ids.clone()], Some(gid)));
            }
            if row.ids.len() > 2
                && ui
                    .small_button("Leave out")
                    .on_hover_text("This one isn't the same gallery as the others: never suggested with them again (Tools → Undo takes it back)")
                    .clicked()
            {
                act = Some(Act::Apart(vec![row.ids.clone()], Some(gid)));
            }
        }
        Some((group, _)) => {
            if ui
                .add_enabled(at > 0, egui::Button::new("Put first").small())
                .on_hover_text(FIRST_TIP)
                .clicked()
            {
                act = Some(Act::Order(group, Some(moved(&row.ids, at, true))));
            }
            if ui
                .add_enabled(at > 0, egui::Button::new("Move up").small())
                .on_hover_text(UP_TIP)
                .clicked()
            {
                act = Some(Act::Order(group, Some(moved(&row.ids, at, false))));
            }
            if ui.small_button("Take out").on_hover_text(OUT_TIP).clicked() {
                act = Some(Act::TakeOut(gid));
            }
        }
    }
    if ui
        .small_button("Translator")
        .on_hover_text(TRANSLATOR_TIP)
        .clicked()
    {
        act = Some(Act::Translator(gid));
    }
    if app.tools.hidden_ids.contains(&gid) {
        ui.multiply_opacity(crate::tools::HIDDEN_OPACITY);
    }
    let about = copy.describe();
    let what = ui.scope(|ui| {
        ui.set_max_width(ABOUT_W);
        fixed_cut(ui, ABOUT_W, &about)
    });
    what.inner.on_hover_text(about);
    if let Some(card) = app.card(gid) {
        let mine = app.user_data_text(gid);
        let mut text = format!("{} · {} pages", app.shown_title(&card.g), card.g.page_count);
        if copy.queued {
            text.push_str(" · marked for deletion");
        }
        if !mine.is_empty() {
            text.push_str(&format!(" · yours: {mine}"));
        }
        if title_link(app, ui, gid, egui::RichText::new(text).small(), false) {
            act = Some(Act::Show(gid));
        }
    }
    act
}

/// The width of the column saying what a copy is.
const ABOUT_W: f32 = 230.0;

/// `fixed`, cut to its width.
fn fixed_cut(ui: &mut egui::Ui, w: f32, text: &str) -> egui::Response {
    let size = egui::vec2(w, ui.spacing().interact_size.y);
    let left = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, left, |ui| {
        ui.set_min_width(w);
        ui.add(egui::Label::new(egui::RichText::new(text).small()).truncate())
    })
    .inner
}

/// In the library's details panel: the group this gallery is in, with its other copies.
pub(crate) fn details(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, gid: i64) {
    let Some(g) = app.groups.of(gid).cloned() else {
        return;
    };
    let ranking = app.ranking().clone();
    let ids = g.ids();
    let mut act: Option<Act> = None;
    ui.add_space(4.0);
    ui.separator();
    ui.colored_label(COLOR, format!("One of {} copies", ids.len()))
        .on_hover_text(format!(
            "A gallery group: the library shows these as one, and the first opens ({})",
            why_first(&ranking, &g.copies, g.own_order)
        ));
    for (at, copy) in g.copies.iter().enumerate() {
        let Some(card) = app.card(copy.id) else {
            continue;
        };
        let title = app.shown_title(&card.g);
        ui.horizontal(|ui| {
            ui.strong(format!("{}.", at + 1));
            let about = format!("{} · {} pages", copy.describe(), card.g.page_count);
            let text = egui::RichText::new(about);
            let text = if copy.id == gid { text.strong() } else { text };
            ui.add(egui::Label::new(text).truncate())
                .on_hover_text(format!("{title}\n{}", card.g.folder_name));
        });
        ui.horizontal_wrapped(|ui| {
            if copy.id != gid
                && ui
                    .small_button("Read")
                    .on_hover_text("Opens this copy")
                    .clicked()
            {
                act = Some(Act::Read(copy.id));
            }
            if at > 0 {
                if ui
                    .small_button("Put first")
                    .on_hover_text(FIRST_TIP)
                    .clicked()
                {
                    act = Some(Act::Order(g.id, Some(moved(&ids, at, true))));
                }
                if ui.small_button("Move up").on_hover_text(UP_TIP).clicked() {
                    act = Some(Act::Order(g.id, Some(moved(&ids, at, false))));
                }
            }
            if ui
                .small_button("Translator")
                .on_hover_text(TRANSLATOR_TIP)
                .clicked()
            {
                act = Some(Act::Translator(copy.id));
            }
            if ui.small_button("Take out").on_hover_text(OUT_TIP).clicked() {
                act = Some(Act::TakeOut(copy.id));
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button("Ungroup")
            .on_hover_text(UNGROUP_TIP)
            .clicked()
        {
            act = Some(Act::Ungroup(ids.clone()));
        }
        if g.own_order
            && ui
                .small_button("Rank as Settings say")
                .on_hover_text(BY_SETTINGS_TIP)
                .clicked()
        {
            act = Some(Act::Order(g.id, None));
        }
    });
    if let Some(act) = act {
        app.group_act(ctx, act);
    }
}

/// The marker's color, and the details panel's heading.
pub(crate) const COLOR: Color32 = Color32::from_rgb(70, 145, 85);

/// The small window a translator is typed in.
pub fn translator_window(app: &mut App, ctx: &egui::Context) {
    let Some((gid, mut text)) = app.groups.translator.take() else {
        return;
    };
    let name = app.card(gid).map(|c| c.g.folder_name.clone());
    let (mut open, mut save, mut cancel) = (true, false, false);
    egui::Window::new("Translator")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.weak(name.unwrap_or_default());
            let edit = ui.add(
                egui::TextEdit::singleline(&mut text)
                    .hint_text("Empty: as the gallery's name says")
                    .desired_width(f32::INFINITY),
            );
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            save = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                save |= ui.button("Save").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
    cancel |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if save {
        app.set_translator(ctx, gid, &text);
    } else if open && !cancel {
        app.groups.translator = Some((gid, text));
    }
}

// ---- Settings ----------------------------------------------------------------------------

impl App {
    pub(crate) fn ranking(&mut self) -> &Ranking {
        let conn = &self.conn;
        self.groups
            .ranking
            .get_or_insert_with(|| Ranking::load(conn))
    }
}

/// Settings → Library: which copy of a group opens.
pub(crate) fn settings(app: &mut App, ui: &mut egui::Ui) {
    crate::library::settings_part(
        ui,
        "Gallery groups",
        "Which copy of a gallery group opens",
        |ui| ranking_settings(app, ui),
    );
}

fn ranking_settings(app: &mut App, ui: &mut egui::Ui) {
    let mut rules = app.ranking().0.clone();
    ui.label("Which copy opens:");
    ui.weak("The first line that tells two copies apart decides. A group you ranked yourself keeps its own order.");
    let (mut swap, mut gone) = (None, None);
    let last = rules.len().saturating_sub(1);
    for (i, r) in rules.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(i > 0, egui::Button::new("Up").small())
                .clicked()
            {
                swap = Some((i, i - 1));
            }
            if ui
                .add_enabled(i < last, egui::Button::new("Down").small())
                .clicked()
            {
                swap = Some((i, i + 1));
            }
            if ui.small_button("Remove").clicked() {
                gone = Some(i);
            }
            let label = ui.label(format!("{}. {}", i + 1, r.label()));
            if matches!(r, Rule::Language(l) if l == "japanese") {
                label.on_hover_text(
                    "A copy with no language tag counts as Japanese, as on E-Hentai",
                );
            }
        });
    }
    if let Some((a, b)) = swap {
        rules.swap(a, b);
    }
    if let Some(i) = gone {
        rules.remove(i);
    }
    ui.horizontal(|ui| {
        let mut add = |ui: &mut egui::Ui, rule: Rule| {
            if !rules.contains(&rule) && ui.button(rule.label()).clicked() {
                rules.push(rule);
                ui.close();
            }
        };
        ui.menu_button("Add a language", |ui| {
            for l in crate::dupes_ui::PREFER_LANGUAGES {
                add(ui, Rule::Language(l.into()));
            }
        });
        ui.menu_button("Add a rule", |ui| {
            for r in Rule::PLAIN {
                add(ui, r);
            }
        });
        // Those of the groups here, to choose from.
        let mut known: Vec<String> = Vec::new();
        let suggested = app.groups.suggested.iter().flatten().flatten();
        let copies = app
            .groups
            .list
            .iter()
            .flat_map(|g| &g.copies)
            .chain(suggested);
        known.extend(copies.filter_map(|c| c.translator.clone()));
        known.sort_by_key(|t| t.to_lowercase());
        known.dedup();
        ui.add_enabled_ui(!known.is_empty(), |ui| {
            ui.menu_button("Add a translator", |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for t in known {
                            add(ui, Rule::Translator(t));
                        }
                    });
            })
            .response
            .on_disabled_hover_text("None known from your groups yet: type a name");
        });
        let edit = ui.add(
            egui::TextEdit::singleline(&mut app.groups.add_translator)
                .hint_text("Another translator (Enter)")
                .desired_width(190.0),
        );
        let name = app.groups.add_translator.trim().to_string();
        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !name.is_empty() {
            let rule = Rule::Translator(name);
            if !rules.contains(&rule) {
                rules.push(rule);
            }
            app.groups.add_translator.clear();
        }
    });
    if rules != app.ranking().0 {
        let ranking = Ranking(rules);
        // At once: the groups are read again by it.
        let _ = pandeh_core::db::set_setting(&app.conn, Ranking::SETTING, &ranking.to_setting());
        app.groups.ranking = Some(ranking);
        app.refresh_groups();
        app.tags_changed_all();
        let ctx = ui.ctx().clone();
        app.refresh_list(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_moves_up_or_to_the_front() {
        assert_eq!(moved(&[1, 2, 3, 4], 2, true), [3, 1, 2, 4]);
        assert_eq!(moved(&[1, 2, 3, 4], 2, false), [1, 3, 2, 4]);
        assert_eq!(moved(&[1, 2], 0, false), [1, 2]);
    }

    #[test]
    fn it_says_which_line_of_the_ranking_decided() {
        let copy = |language: &str, pages| Copy {
            languages: vec![language.into()],
            pages,
            ..Default::default()
        };
        let r = Ranking::default();
        let why = |a, b, hand| why_first(&r, &[a, b], hand);
        assert_eq!(
            why(copy("english", 9), copy("japanese", 10), false),
            "English"
        );
        assert_eq!(
            why(copy("english", 10), copy("english", 9), false),
            "The most pages"
        );
        assert_eq!(
            why(copy("chinese", 9), copy("english", 9), true),
            "ranked by hand"
        );
    }
}
