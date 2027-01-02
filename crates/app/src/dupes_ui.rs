//! The Dupe Checker view: Duplicate galleries (galleries kept twice, compared side by
//! side page by page) and Doubled pages (pages in one gallery twice, see doubles_ui).

use crate::keys::Choice;
use crate::App;
use eframe::egui::{self, Color32};
use pandeh_core::query::PageRow;
use pandeh_core::thumbs::ThumbRequest;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DupeTab {
    #[default]
    Galleries,
    Pages,
    /// Galleries downloaded again with more pages (found with the duplicates).
    Versions,
    /// Copies shown as one in the library, and ones worth it (groups_ui).
    Groups,
}

/// What is compared side by side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A group of duplicate galleries (Duplicate galleries tab); pages lined up by place.
    Dupes,
    /// An older copy and its newer version (Newer versions tab); pages lined up by file name.
    Versions,
}

/// Galleries open side by side: (gallery, its pages) for each.
pub struct Compare {
    pub kind: Kind,
    /// Index of the group (or version pair) in its list.
    pub group: usize,
    pub sides: Vec<(i64, Vec<PageRow>)>,
    /// The rows shown: for each shown side, the index of its page in that row, if it has one.
    pub rows: Vec<Vec<Option<usize>>>,
    /// What of the user's is on each side (versions::UserData::describe).
    pub data: Vec<String>,
    /// When the pages were read: read again while some sizes are still unknown (they are
    /// learned as the thumbnails are made).
    pub read_at: std::time::Instant,
    /// Each page's file contents hashed, read in the background: (gallery, page) → its hash,
    /// None when it could not be read. The reading stops when the comparison closes.
    pub files: Files,
    /// How many pages are being hashed.
    pub to_check: usize,
    /// Which side the older copy of a version pair (or the chapter) is on.
    pub older: usize,
}

pub type Files =
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(i64, i64), Option<blake3::Hash>>>>;

/// One row of the comparison (the pages side by side), by their files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowFiles {
    /// Not all read yet, or a gallery has no page here.
    Unknown,
    /// Byte for byte the same file in every gallery.
    Identical,
    Different,
}

pub fn row_files(
    files: &std::collections::HashMap<(i64, i64), Option<blake3::Hash>>,
    sides: &[(i64, Vec<PageRow>)],
    row: &[Option<usize>],
) -> RowFiles {
    let mut hashes = Vec::new();
    for ((gid, pages), at) in sides.iter().zip(row) {
        let Some(page) = at.and_then(|i| pages.get(i)) else {
            return RowFiles::Unknown;
        };
        match files.get(&(*gid, page.idx)) {
            Some(Some(h)) => hashes.push(*h),
            _ => return RowFiles::Unknown,
        }
    }
    if hashes.len() < 2 {
        return RowFiles::Unknown;
    }
    if hashes.windows(2).all(|w| w[0] == w[1]) {
        RowFiles::Identical
    } else {
        RowFiles::Different
    }
}

/// The rows of a comparison (at most 4 sides). Duplicates line up by place. A newer version
/// usually has pages put in between the old ones, so older and newer line up by file name:
/// the newer copy's pages in order, each beside the older page of that name (if any), then
/// the older pages the newer copy doesn't have.
pub fn align(
    kind: Kind,
    sides: &[(i64, Vec<PageRow>)],
    hashes: Option<&[Hashes; 2]>,
) -> Vec<Vec<Option<usize>>> {
    let n = sides.len().min(4);
    if kind == Kind::Versions && n == 2 {
        // A pair found by content (renamed files) lines up by the pages' kept hashes, where known.
        let key = |side: usize, p: &PageRow| match hashes.and_then(|h| h[side].get(&p.idx)) {
            Some(h) => format!("#{}", blake3::Hash::from(*h).to_hex()),
            None => p
                .filename
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(&p.filename)
                .to_lowercase(),
        };
        let mut by_name: std::collections::HashMap<String, usize> = sides[0]
            .1
            .iter()
            .enumerate()
            .map(|(i, p)| (key(0, p), i))
            .collect();
        let mut rows: Vec<Vec<Option<usize>>> = sides[1]
            .1
            .iter()
            .enumerate()
            .map(|(i, p)| vec![by_name.remove(&key(1, p)), Some(i)])
            .collect();
        let mut left: Vec<usize> = by_name.into_values().collect();
        left.sort_unstable();
        rows.extend(left.into_iter().map(|i| vec![Some(i), None]));
        return rows;
    }
    let count = sides
        .iter()
        .take(n)
        .map(|(_, p)| p.len())
        .max()
        .unwrap_or(0);
    (0..count)
        .map(|r| {
            sides
                .iter()
                .take(n)
                .map(|(_, p)| (r < p.len()).then_some(r))
                .collect()
        })
        .collect()
}

/// Setting: the pairs `maybe_auto_versions` has done, "older:newer".
const AUTO_DONE: &str = "versions_auto_done";

/// What to do with a version pair (App::version_acts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionAct {
    Carry,
    Unrelated,
    Chapter,
}

/// Kept whole-file hashes of a gallery's pages, by page index (versions::kept_hashes).
pub type Hashes = std::collections::HashMap<i64, [u8; 32]>;

/// What a right-click menu in Duplicate galleries or Newer versions asked for.
#[derive(Clone, Copy)]
enum MenuAct {
    Compare,
    /// Duplicate galleries: keep the copy with the most pages in each group.
    KeepMost,
    /// Duplicate galleries: keep the copy the preference rules choose in each group.
    KeepPreferred,
    /// Not duplicates / not versions / not related.
    NotRelated,
    Select,
    /// Duplicate galleries: hide the other copies instead of queueing them for deletion.
    HideButMost,
    HideButPreferred,
    /// Newer versions: hide the older copy (or the chapter).
    HideOlder,
    Unhide,
    /// Newer versions: use the newer one, or mark as chapter.
    Carry,
    Chapter,
    /// Newer versions: get the site's newest in place of all of a row's copies.
    Newest,
}

/// Which pairs Newer versions lists.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum VersionsFilter {
    #[default]
    All,
    /// Pairs the site bears out.
    Site,
    /// Downloaded again with more pages.
    Newer,
    /// A chapter held by a bigger gallery (a compilation).
    Chapters,
    /// Matched by the pages' contents (renamed files).
    ByContent,
    /// The older copy is no longer on disk.
    Gone,
}

impl VersionsFilter {
    const ALL: [VersionsFilter; 6] = [
        VersionsFilter::All,
        VersionsFilter::Site,
        VersionsFilter::Newer,
        VersionsFilter::Chapters,
        VersionsFilter::ByContent,
        VersionsFilter::Gone,
    ];

    fn label(self) -> &'static str {
        match self {
            VersionsFilter::All => "All kinds",
            VersionsFilter::Site => "Versions on the site too",
            VersionsFilter::Newer => "Newer versions",
            VersionsFilter::Chapters => "In a bigger gallery",
            VersionsFilter::ByContent => "Matched by content",
            VersionsFilter::Gone => "Older copy gone from disk",
        }
    }

    fn keeps(self, v: &pandeh_core::versions::Version, site: bool) -> bool {
        match self {
            VersionsFilter::All => true,
            VersionsFilter::Site => site && !v.contained,
            VersionsFilter::Newer => !v.contained,
            VersionsFilter::Chapters => v.contained,
            VersionsFilter::ByContent => v.by_content,
            VersionsFilter::Gone => v.older_missing,
        }
    }
}

/// The copies of a row of Newer versions as listed and numbered, with their pages and each
/// older one's pair: the newest first, so that 1 is always the newest however many there are,
/// then the older ones from the nearest to it. Chapters stand before what holds them.
fn row_copies(
    these: &[pandeh_core::versions::Version],
) -> Vec<(i64, usize, Option<&pandeh_core::versions::Version>)> {
    let mut copies: Vec<_> = these
        .iter()
        .map(|v| (v.older, v.older_pages, Some(v)))
        .collect();
    copies.extend(these.first().map(|v| (v.newer, v.newer_pages, None)));
    if !these.first().is_some_and(|v| v.contained) {
        copies.reverse();
    }
    copies
}

/// A version pair's heading: a newer version, or a chapter held by a bigger gallery.
fn version_heading(v: &pandeh_core::versions::Version) -> &'static str {
    if v.contained {
        "In a bigger gallery"
    } else {
        "Newer version"
    }
}

/// A version pair's buttons. A chapter in a compilation is only marked (nothing moved or
/// queued); of two versions, each copy has its own Keep this one.
fn version_buttons(
    ui: &mut egui::Ui,
    v: &pandeh_core::versions::Version,
    small: bool,
) -> Option<VersionAct> {
    let mut button = |label: &str, tip: &str| {
        let b = if small {
            egui::Button::new(label).small()
        } else {
            egui::Button::new(label)
        };
        ui.add(b).on_hover_text(tip).clicked()
    };
    let mut act = None;
    if v.contained {
        if button("Mark as chapter", "1. Tags the smaller one internal:in a compilation and takes the pair off the list; nothing is moved or deleted (Tools → Undo takes it back)") {
            act = Some(VersionAct::Chapter);
        }
        if button(
            "Not related",
            "Q. Never pair these two again (Tools → Undo takes it back)",
        ) {
            act = Some(VersionAct::Unrelated);
        }
    } else if button(
        "Not versions",
        "Q. Never pair these two again (Tools → Undo takes it back)",
    ) {
        act = Some(VersionAct::Unrelated);
    }
    act
}

/// The hover text of Keep this one in Newer versions: on the newest copy, or an older one.
fn keep_version_tip(newest: bool) -> &'static str {
    if newest {
        "Moves what is yours on the older copies to this one; they go to the delete queue (Tools → Undo takes it back)"
    } else {
        "Keeps this older copy: what is yours on the others moves to it, but not their site links, and they go to the delete queue, the newest too (Tools → Undo takes it back)"
    }
}

/// Said when the copy to keep is one that is gone.
const GONE: &str = "That copy is no longer on disk, so it can't be the one kept.";

/// As in the details panel.
const NEWEST: &str = "Download the newest version";

/// Its hover text, for `n` copies compared.
fn newest_tip(n: usize, url: &str) -> String {
    let which = if n == 2 {
        "both".into()
    } else {
        format!("all {n}")
    };
    let how = if crate::organize::on_koakuma(url) {
        "the companion starts the download by itself, without the pages the newest of them already has"
    } else {
        "the companion goes on to the archive choices: pick one, then Download with PandEH"
    };
    format!(
        "The site has a version newer than {which} of these copies. Opens it in your browser, where {how}. \
         Once it's in the library, what is yours on them moves to it, and {which} copies go to the delete queue (Tools → Undo takes each back)"
    )
}

/// A version pair in a few words.
fn version_text(v: &pandeh_core::versions::Version) -> String {
    let mut text = if v.contained {
        format!(
            "{} of its {} pages are in a {}-page gallery",
            v.shared, v.older_pages, v.newer_pages
        )
    } else {
        format!(
            "{} of {} pages in common · {} new pages",
            v.shared,
            v.older_pages,
            v.newer_pages.saturating_sub(v.shared)
        )
    };
    if v.by_content {
        text.push_str(" · matched by content (renamed files)");
    }
    if v.older_missing {
        text.push_str(" · the older copy is no longer on disk");
    }
    text
}

/// What Duplicate galleries is sorted by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum GroupSort {
    /// How likely one gallery kept twice (the finder's score).
    #[default]
    Likely,
    /// The same files first, then look-alikes.
    Kind,
    Pages,
    Added,
    Title,
}

impl GroupSort {
    const ALL: [GroupSort; 5] = [
        GroupSort::Likely,
        GroupSort::Kind,
        GroupSort::Pages,
        GroupSort::Added,
        GroupSort::Title,
    ];
    fn label(self) -> &'static str {
        match self {
            GroupSort::Likely => "How likely",
            GroupSort::Kind => "Same files first",
            GroupSort::Pages => "Pages",
            GroupSort::Added => "Last added copy",
            GroupSort::Title => "Title",
        }
    }
    /// High to low first, as the list starts.
    fn high_first(self) -> bool {
        !matches!(self, GroupSort::Title)
    }
}

/// What Newer versions is sorted by.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PairSort {
    #[default]
    Title,
    /// The newer copy's pages the older one hasn't.
    NewPages,
    Shared,
    Added,
}

impl PairSort {
    const ALL: [PairSort; 4] = [
        PairSort::Title,
        PairSort::NewPages,
        PairSort::Shared,
        PairSort::Added,
    ];
    fn label(self) -> &'static str {
        match self {
            PairSort::Title => "Title",
            PairSort::NewPages => "New pages",
            PairSort::Shared => "Pages in common",
            PairSort::Added => "Newer copy added",
        }
    }
    fn high_first(self) -> bool {
        !matches!(self, PairSort::Title)
    }
}

fn sort_setting<T: Copy + PartialEq>(
    conn: &pandeh_core::rusqlite::Connection,
    key: &str,
    all: &[T],
    default: T,
    high: impl Fn(T) -> bool,
) -> (T, bool) {
    let saved = pandeh_core::db::get_setting(conn, key).unwrap_or_default();
    let (i, h) = saved.split_once(',').unwrap_or(("", ""));
    match i.parse::<usize>().ok().and_then(|i| all.get(i).copied()) {
        Some(k) => (k, h == "1"),
        None => (default, high(default)),
    }
}

impl App {
    fn list_sorts(&mut self) -> ((GroupSort, bool), (PairSort, bool)) {
        if self.doubles.list_sorts.is_none() {
            let g = sort_setting(
                &self.conn,
                "dupes_sort",
                &GroupSort::ALL,
                GroupSort::Likely,
                GroupSort::high_first,
            );
            let p = sort_setting(
                &self.conn,
                "versions_sort",
                &PairSort::ALL,
                PairSort::Title,
                PairSort::high_first,
            );
            self.doubles.list_sorts = Some((g, p));
        }
        self.doubles.list_sorts.unwrap_or_default()
    }

    /// Sort Duplicate galleries and Newer versions as chosen, in place (their places are
    /// how the rest of the Dupe Checker names them), keeping the group and pair picked.
    pub(crate) fn sort_dupe_lists(&mut self) {
        let ((gs, g_high), (ps, p_high)) = self.list_sorts();
        let picked_group = self
            .tools
            .dupes
            .as_ref()
            .and_then(|d| d.get(self.doubles.dupes_at))
            .map(|g| g.ids.clone());
        let picked_pair = self
            .tools
            .versions
            .get(self.doubles.versions_at)
            .map(|v| (v.older, v.newer));
        let ids: Vec<i64> = self
            .tools
            .dupes
            .iter()
            .flatten()
            .flat_map(|g| g.ids.iter().copied())
            .chain(self.tools.versions.iter().flat_map(|v| [v.older, v.newer]))
            .collect();
        // Each gallery's (title, pages, added), read once.
        let facts: std::collections::HashMap<i64, (Vec<u8>, i64, i64)> = ids
            .into_iter()
            .filter_map(|g| {
                self.card(g).map(|c| {
                    (
                        g,
                        (
                            pandeh_core::natsort::title_key(&self.shown_title(&c.g)),
                            c.g.page_count,
                            c.g.added_at,
                        ),
                    )
                })
            })
            .collect();
        let fact = |g: &i64| facts.get(g).cloned().unwrap_or_default();
        if let Some(groups) = self.tools.dupes.as_mut() {
            groups.sort_by(|a, b| {
                let o = match gs {
                    GroupSort::Likely => a.score.total_cmp(&b.score),
                    GroupSort::Kind => a.exact.cmp(&b.exact).then(a.score.total_cmp(&b.score)),
                    GroupSort::Pages => a
                        .ids
                        .iter()
                        .map(|g| fact(g).1)
                        .max()
                        .cmp(&b.ids.iter().map(|g| fact(g).1).max()),
                    GroupSort::Added => a
                        .ids
                        .iter()
                        .map(|g| fact(g).2)
                        .max()
                        .cmp(&b.ids.iter().map(|g| fact(g).2).max()),
                    GroupSort::Title => fact(&a.ids[0]).0.cmp(&fact(&b.ids[0]).0),
                };
                if g_high {
                    o.reverse()
                } else {
                    o
                }
            });
        }
        // The older copies one newest copy replaces stay together, the fewest pages first: a row
        // of the list. The row goes by its first pair, or by its most new pages (or in common).
        let mut rows: std::collections::HashMap<(i64, bool), (Vec<u8>, usize, usize, i64)> =
            std::collections::HashMap::new();
        for v in &self.tools.versions {
            let title = fact(&v.older).0;
            let row = rows
                .entry(row_key(v))
                .or_insert_with(|| (title.clone(), 0, 0, fact(&v.newer).2));
            row.0 = title.min(std::mem::take(&mut row.0));
            row.1 = row.1.max(v.newer_pages.saturating_sub(v.shared));
            row.2 = row.2.max(v.shared);
        }
        self.tools.versions.sort_by(|a, b| {
            let (ra, rb) = (&rows[&row_key(a)], &rows[&row_key(b)]);
            let o = match ps {
                PairSort::Title => ra.0.cmp(&rb.0),
                PairSort::NewPages => ra.1.cmp(&rb.1),
                PairSort::Shared => ra.2.cmp(&rb.2),
                PairSort::Added => ra.3.cmp(&rb.3),
            };
            let o = if p_high { o.reverse() } else { o };
            o.then_with(|| row_key(a).cmp(&row_key(b)))
                .then(a.older_pages.cmp(&b.older_pages))
                .then(a.older.cmp(&b.older))
        });
        self.doubles.versions_site = self
            .tools
            .versions
            .iter()
            .filter_map(|v| {
                let says = pandeh_core::chain::says(&self.conn, v.older, v.newer).ok()??;
                Some(((v.older, v.newer), says))
            })
            .collect();
        let mut rows: std::collections::HashMap<i64, Vec<i64>> = std::collections::HashMap::new();
        for v in self.tools.versions.iter().filter(|v| !v.contained) {
            rows.entry(v.newer).or_default().push(v.older);
        }
        self.doubles.versions_newest = rows
            .into_iter()
            .filter_map(|(newest, older)| {
                let url = pandeh_core::chain::newer_than_all(&self.conn, newest, &older).ok()??;
                Some((newest, url))
            })
            .collect();
        if let Some(i) = picked_group
            .and_then(|ids| self.tools.dupes.as_ref()?.iter().position(|g| g.ids == ids))
        {
            self.doubles.dupes_at = i;
        }
        if let Some(i) = picked_pair.and_then(|p| {
            self.tools
                .versions
                .iter()
                .position(|v| (v.older, v.newer) == p)
        }) {
            self.doubles.versions_at = i;
        }
    }

    /// The Sort line of Duplicate galleries (`groups`) or Newer versions.
    fn dupe_sort_bar(&mut self, ui: &mut egui::Ui, groups: bool) {
        let ((mut gs, mut gh), (mut ps, mut ph)) = self.list_sorts();
        let before = ((gs, gh), (ps, ph));
        ui.label("Sort");
        if groups {
            egui::ComboBox::from_id_salt("dupes-sort")
                .selected_text(gs.label())
                .show_ui(ui, |ui| {
                    for k in GroupSort::ALL {
                        if ui.selectable_label(gs == k, k.label()).clicked() && gs != k {
                            (gs, gh) = (k, k.high_first());
                        }
                    }
                });
            if ui
                .button(if gh { "High to low" } else { "Low to high" })
                .clicked()
            {
                gh = !gh;
            }
        } else {
            egui::ComboBox::from_id_salt("versions-sort")
                .selected_text(ps.label())
                .show_ui(ui, |ui| {
                    for k in PairSort::ALL {
                        if ui.selectable_label(ps == k, k.label()).clicked() && ps != k {
                            (ps, ph) = (k, k.high_first());
                        }
                    }
                });
            if ui
                .button(if ph { "High to low" } else { "Low to high" })
                .clicked()
            {
                ph = !ph;
            }
        }
        if ((gs, gh), (ps, ph)) != before {
            self.doubles.list_sorts = Some(((gs, gh), (ps, ph)));
            let pos =
                |all: &[GroupSort], k: GroupSort| all.iter().position(|x| *x == k).unwrap_or(0);
            let ppos =
                |all: &[PairSort], k: PairSort| all.iter().position(|x| *x == k).unwrap_or(0);
            self.save_setting(
                "dupes_sort",
                format!("{},{}", pos(&GroupSort::ALL, gs), gh as u8),
            );
            self.save_setting(
                "versions_sort",
                format!("{},{}", ppos(&PairSort::ALL, ps), ph as u8),
            );
            self.sort_dupe_lists();
        }
    }

    /// Open the Dupe Checker on one of its tabs (closing the other views).
    pub fn open_dupe_checker(&mut self, tab: DupeTab) {
        self.doubles.open = true;
        self.doubles.tab = tab;
        self.doubles.back_to_ai = false;
        self.lookup.open = false;
        self.ai.open = false;
        self.downloads.open = false;
        self.tools.open = false;
    }

    /// Back up the views' hierarchy (the library at the top): the Dupe Checker opened from AI
    /// check for a compare goes back there once the compare closes. Each frame, before Esc.
    pub(crate) fn back_to_origin(&mut self) {
        if !self.doubles.back_to_ai {
            return;
        }
        if !self.doubles.open || self.lookup.open || self.downloads.open {
            // Left some other way (the top bar, a gallery shown in the library).
            self.doubles.back_to_ai = false;
        } else if self.doubles.compare.is_none() {
            self.doubles.back_to_ai = false;
            self.doubles.open = false;
            self.ai.open = true;
        }
    }

    /// A library marker clicked: the Dupe Checker's list it comes from, with the gallery's
    /// group, pair or row chosen and scrolled to. False when it's in none (the site's
    /// newer version, or the list changed since).
    pub fn open_mark(&mut self, mark: crate::organize::Mark, gid: i64) -> bool {
        use crate::organize::Mark;
        match mark {
            Mark::NewVersion => return false,
            Mark::Grouped(_) => {
                if !self.go_to_group(gid) {
                    return false;
                }
                self.open_dupe_checker(DupeTab::Groups);
            }
            Mark::NewerCopy | Mark::OlderCopy | Mark::InBigger | Mark::HoldsChapter => {
                let contained = matches!(mark, Mark::InBigger | Mark::HoldsChapter);
                let found =
                    self.tools.versions.iter().position(|v| {
                        v.contained == contained && (v.older == gid || v.newer == gid)
                    });
                let Some(i) = found.or_else(|| {
                    self.tools
                        .versions
                        .iter()
                        .position(|v| v.older == gid || v.newer == gid)
                }) else {
                    return false;
                };
                // All kinds shown, so the pair is in the list.
                self.doubles.versions_filter = VersionsFilter::All;
                self.doubles.versions_at = i;
                self.open_dupe_checker(DupeTab::Versions);
            }
            Mark::Duplicate => {
                let Some(i) = self
                    .tools
                    .dupes
                    .as_ref()
                    .and_then(|d| d.iter().position(|g| g.ids.contains(&gid)))
                else {
                    return false;
                };
                self.doubles.dupes_at = i;
                self.open_dupe_checker(DupeTab::Galleries);
            }
            Mark::PagesTwice => {
                self.doubles.selected = Some(gid);
                self.open_dupe_checker(DupeTab::Pages);
            }
        }
        self.doubles.compare = None;
        self.doubles.scroll_to = true;
        true
    }

    /// Look for duplicate galleries (of `only`, or everywhere) and show them in the Dupe Checker.
    pub fn check_dupes(&mut self, ctx: &egui::Context, only: Option<Vec<i64>>) {
        self.doubles.compare = None;
        self.find_dupes(ctx, only);
        self.open_dupe_checker(DupeTab::Galleries);
    }

    /// Back to the list, at the group or pair that was compared.
    pub(crate) fn close_compare(&mut self) {
        self.doubles.compare = None;
        self.doubles.scroll_to = true;
    }

    /// Where the galleries being compared are in their list now: it may have changed since
    /// (one marked for deletion, a search done, a change undone). None once they left it.
    fn compared_at(&self) -> Option<usize> {
        let c = self.doubles.compare.as_ref()?;
        let ids: Vec<i64> = c.sides.iter().map(|s| s.0).collect();
        match c.kind {
            Kind::Dupes => {
                let groups = self.tools.dupes.as_ref()?;
                // Some of its copies may have left the group.
                let part = |g: &pandeh_core::dupes::Group| g.ids.iter().all(|id| ids.contains(id));
                groups
                    .iter()
                    .position(|g| g.ids == ids)
                    .or_else(|| groups.iter().position(part))
            }
            Kind::Versions => self
                .tools
                .versions
                .iter()
                .position(|v| ids.contains(&v.older) && ids.contains(&v.newer)),
        }
    }

    /// The group or pair a change just undone put back in the Dupe Checker: chosen in its
    /// list, or compared again when the change was made there.
    pub(crate) fn go_to_undone(&mut self, ctx: &egui::Context, ids: &[i64]) {
        if ids.is_empty() || !self.doubles.open {
            return;
        }
        self.drop_queued_from_dupes();
        let comparing = self.doubles.compare.as_ref().map(|c| c.kind);
        match self.doubles.tab {
            DupeTab::Galleries => {
                let has = |g: &pandeh_core::dupes::Group| ids.iter().all(|id| g.ids.contains(id));
                let at = (self.tools.dupes.as_ref()).and_then(|d| d.iter().position(has));
                if let Some(i) = at {
                    self.doubles.dupes_at = i;
                    self.doubles.scroll_to = true;
                    if comparing == Some(Kind::Dupes) {
                        self.open_compare(ctx, i);
                    }
                }
            }
            DupeTab::Versions => {
                let has = |v: &pandeh_core::versions::Version| {
                    ids.iter().all(|id| [v.older, v.newer].contains(id))
                };
                if let Some(i) = self.tools.versions.iter().position(has) {
                    self.doubles.versions_at = i;
                    self.doubles.versions_shown = Default::default();
                    self.doubles.scroll_to = true;
                    if comparing == Some(Kind::Versions) {
                        self.open_version(ctx, i);
                    }
                }
            }
            DupeTab::Groups => {
                self.go_to_group(ids[0]);
            }
            DupeTab::Pages => {}
        }
    }

    /// Compare a group of duplicate galleries side by side.
    pub fn open_compare(&mut self, ctx: &egui::Context, group: usize) {
        self.doubles.dupes_at = group;
        match self
            .tools
            .dupes
            .as_ref()
            .and_then(|d| d.get(group))
            .map(|g| g.ids.clone())
        {
            Some(ids) => self.open_sides(ctx, Kind::Dupes, group, ids, None, false),
            None => self.close_compare(),
        }
    }

    /// Compare an older copy with its newer version side by side, in the list's order.
    pub fn open_version(&mut self, ctx: &egui::Context, index: usize) {
        self.doubles.versions_at = index;
        match self
            .tools
            .versions
            .get(index)
            .map(|v| (vec![v.older, v.newer], v.by_content, !v.contained))
        {
            Some((ids, by_content, newer_first)) => {
                let keys = by_content.then(|| {
                    ids.iter().map(|&g| {
                        pandeh_core::versions::kept_hashes(&self.conn, g).unwrap_or_default()
                    })
                });
                let keys =
                    keys.map(|mut k| [k.next().unwrap_or_default(), k.next().unwrap_or_default()]);
                self.open_sides(ctx, Kind::Versions, index, ids, keys, newer_first)
            }
            None => self.close_compare(),
        }
    }

    fn open_sides(
        &mut self,
        ctx: &egui::Context,
        kind: Kind,
        group: usize,
        ids: Vec<i64>,
        hashes: Option<[Hashes; 2]>,
        // The last of `ids` (a pair's newer copy) on the left.
        turned: bool,
    ) {
        let mut sides: Vec<(i64, Vec<PageRow>)> = ids
            .iter()
            .map(|&gid| {
                (
                    gid,
                    pandeh_core::query::pages(&self.conn, gid).unwrap_or_default(),
                )
            })
            .collect();
        let mut rows = align(kind, &sides, hashes.as_ref());
        if turned {
            sides.reverse();
            rows.iter_mut().for_each(|r| r.reverse());
        }
        // Hash the files of rows every shown gallery has, in the background and from the top
        // (so the first rows are known first), to tell identical files from look-alike ones.
        let mut jobs = Vec::new();
        for row in rows.iter().filter(|r| r.iter().all(Option::is_some)) {
            for ((gid, pages), at) in sides.iter().zip(row) {
                let (Some(page), Some(card)) = (at.and_then(|i| pages.get(i)), self.card(*gid))
                else {
                    continue;
                };
                let Some(root) = self.roots.get(&card.g.root_id) else {
                    continue;
                };
                jobs.push((
                    (*gid, page.idx),
                    pandeh_core::io::PageSource::new(
                        std::path::Path::new(&root.path),
                        &card.g.path,
                        card.g.kind,
                        &page.filename,
                    ),
                ));
            }
        }
        let files: Files = Default::default();
        let to_check = jobs.len();
        let (shared, ctx) = (files.clone(), ctx.clone());
        std::thread::spawn(move || {
            for (key, src) in jobs {
                // Closed (or another group opened): nobody is waiting for the rest.
                if std::sync::Arc::strong_count(&shared) == 1 {
                    return;
                }
                let hash = pandeh_core::io::read_page(&src)
                    .ok()
                    .map(|b| blake3::hash(&b));
                shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, hash);
                ctx.request_repaint();
            }
        });
        let data = sides.iter().map(|s| self.user_data_text(s.0)).collect();
        self.doubles.compare = Some(Compare {
            kind,
            group,
            sides,
            rows,
            data,
            read_at: std::time::Instant::now(),
            files,
            to_check,
            older: usize::from(turned),
        });
    }

    /// What of the user's is on a gallery ("rated 4 · in 2 collections …"), kept until the lists change.
    pub(crate) fn user_data_text(&mut self, gid: i64) -> String {
        if let Some(s) = self.doubles.data_text.get(&gid) {
            return s.clone();
        }
        // Without the site links: those are shown as links, next to it (links_note).
        let s = pandeh_core::versions::user_data(&self.conn, gid)
            .map(|mut d| {
                d.links = 0;
                d.describe()
            })
            .unwrap_or_default();
        self.doubles.data_text.insert(gid, s.clone());
        s
    }

    /// Select a gallery in the library (from a title in the Dupe Checker).
    pub(crate) fn show_in_library(&mut self, gid: i64) {
        match self.ids.iter().position(|g| *g == gid) {
            Some(i) => {
                self.doubles.open = false;
                self.selected = Some(i);
                self.reveal = Some(i);
                self.multi.clear();
            }
            None if self.tools.hidden_ids.contains(&gid) && !self.spec.lists_hidden() => self.status = Some("That gallery is hidden (View → Show hidden galleries in the library shows it).".into()),
            None if self.groups.of(gid).is_some_and(|g| self.ids.iter().any(|id| g.ids().contains(id))) => {
                // The copy that stands for its group.
                let ids = self.groups.of(gid).map(|g| g.ids()).unwrap_or_default();
                if let Some(shown) = self.ids.iter().copied().find(|id| ids.contains(id)) {
                    self.show_in_library(shown);
                    self.status = Some("That copy is in a group, shown as one: this is the copy that opens, and the others are in its details.".into());
                }
            }
            None => self.status = Some("That gallery is not in the list shown now (clear the search to see it).".into()),
        }
    }

    /// Back to the library with these galleries selected (the Dupe Checker's right-click menus).
    pub(crate) fn select_in_library(&mut self, gids: &[i64]) {
        let shown: std::collections::BTreeSet<i64> = gids
            .iter()
            .copied()
            .filter(|g| self.ids.contains(g))
            .collect();
        if shown.len() < gids.len() {
            self.status = Some(format!(
                "{} of them are hidden by the library's search or filter.",
                gids.len() - shown.len()
            ));
        }
        if let Some(first) = shown
            .iter()
            .next()
            .and_then(|g| self.ids.iter().position(|x| x == g))
        {
            self.selected = Some(first);
            self.reveal = Some(first);
            self.anchor = Some(first);
        }
        self.multi = shown;
        self.doubles.open = false;
    }

    /// Galleries' folder names for a history entry: "A / B" (folder names, as two copies
    /// often share a title and differ only in their brackets).
    pub(crate) fn titles_of(&mut self, ids: &[i64]) -> String {
        let names: Vec<String> = ids
            .iter()
            .map(|&g| {
                self.card(g)
                    .map(|c| c.g.folder_name.clone())
                    .unwrap_or_else(|| format!("gallery #{g} (no longer in the library)"))
            })
            .collect();
        names.join(" / ")
    }

    /// "Not duplicates" on a group: never grouped again (Tools → Undo takes it back).
    pub(crate) fn not_duplicates(&mut self, ctx: &egui::Context, groups: Vec<Vec<i64>>) {
        self.job(
            ctx,
            format!("Marking {} groups not duplicates", groups.len()),
            groups.iter().map(Vec::len).sum(),
            move |conn| {
                let mut settled = Vec::new();
                let steps = pandeh_core::db::in_steps(conn, &groups, |c, ids| {
                    pandeh_core::dupes::not_duplicates(c, ids)?;
                    settled.push((ids.clone(), None));
                    Ok(())
                });
                (settled, steps)
            },
            |app, _, (settled, steps)| {
                app.groups_settled(&settled);
                if let Some(e) = trouble(steps) {
                    app.status = Some(format!("Could not save that: {e}"));
                }
            },
        );
    }

    /// These groups are decided on, wherever that was done (the details panel and the AI check
    /// too): with a copy kept, the others leave their group; else the group goes.
    pub(crate) fn groups_settled(&mut self, settled: &[(Vec<i64>, Option<i64>)]) {
        use std::collections::HashMap;
        // The groups each gallery was decided on in.
        let mut of: HashMap<i64, Vec<&(Vec<i64>, Option<i64>)>> = HashMap::new();
        for d in settled {
            for id in &d.0 {
                of.entry(*id).or_default().push(d);
            }
        }
        // Marked not duplicates: all of these are in the group (and, `only`, nothing else is).
        let apart = |g: &pandeh_core::dupes::Group, only: bool| {
            let decided = g.ids.iter().filter_map(|id| of.get(id)).flatten();
            decided
                .filter(|(ids, keep)| keep.is_none() && (!only || ids.len() == g.ids.len()))
                .any(|(ids, _)| ids.iter().all(|id| g.ids.contains(id)))
        };
        if let Some(groups) = &mut self.tools.dupes {
            for g in groups.iter_mut() {
                let kept: Vec<_> = g
                    .ids
                    .iter()
                    .filter_map(|id| Some((*id, of.get(id)?)))
                    .flat_map(|(id, ds)| ds.iter().filter(move |d| d.1 == Some(id)))
                    .copied()
                    .collect();
                for (ids, keep) in kept {
                    g.ids.retain(|id| Some(*id) == *keep || !ids.contains(id));
                }
            }
            groups.retain(|g| g.ids.len() > 1 && !apart(g, true));
        }
        self.tools.dupes_aside.0.retain(|g| !apart(g, false));
    }

    /// Download the newest version, for the copies of one row of Newer versions: it replaces
    /// all of them.
    fn get_newest_for(&mut self, ctx: &egui::Context, pairs: &[pandeh_core::versions::Version]) {
        let mut pairs = pairs.to_vec();
        // The nearest to it first, as in version_acts.
        pairs.sort_by_key(|v| std::cmp::Reverse(v.older_pages));
        let Some(newest) = pairs.first().map(|v| v.newer) else {
            return;
        };
        let older: Vec<i64> = pairs.iter().map(|v| v.older).collect();
        // Asked again: the list may be from before it was downloaded.
        match pandeh_core::chain::newer_than_all(&self.conn, newest, &older) {
            Ok(Some(url)) => {
                let copies: Vec<i64> = std::iter::once(newest).chain(older).collect();
                self.get_newest(ctx, &copies, &url);
            }
            Ok(None) => {
                self.status = Some("The site has nothing newer than the newest copy here.".into());
                self.doubles.versions_newest.remove(&newest);
            }
            Err(e) => self.status = Some(format!("Could not look up the newest version: {e:#}")),
        }
    }

    /// What to do with a version pair (Newer versions), each recorded for Tools → Undo:
    /// move the user's data to the newer copy and queue the older ("Use the newer one"),
    /// never pair them again ("Not versions" / "Not related"), or mark the smaller one as a
    /// chapter of the bigger, changing nothing else ("Mark as chapter"). `by_itself`: not asked
    /// for, but found by `maybe_auto_versions`.
    pub(crate) fn version_acts(
        &mut self,
        ctx: &egui::Context,
        pairs: Vec<pandeh_core::versions::Version>,
        act: VersionAct,
        by_itself: bool,
    ) {
        if pairs.is_empty() {
            return;
        }
        // Of several copies one replaces, the nearest to it first: where two have something of
        // yours that only one can pass on (a rating, an edited title), the later one's is kept.
        let mut pairs = pairs;
        pairs.sort_by_key(|v| (v.newer, std::cmp::Reverse(v.older_pages)));
        let n = pairs.len();
        let all: Vec<(i64, i64)> = pairs.iter().map(|v| (v.older, v.newer)).collect();
        self.job(
            ctx,
            match act {
                VersionAct::Carry => format!("Using the newer copy of {n} pairs"),
                VersionAct::Chapter => format!("Marking {n} chapters of compilations"),
                VersionAct::Unrelated => format!("Marking {n} pairs not related"),
            },
            n * 2,
            move |conn| {
                let mut used = pandeh_core::versions::Used::default();
                let mut last = String::new();
                let mut gone = std::collections::HashSet::new();
                let steps = pandeh_core::db::in_steps(conn, &pairs, |c, v| {
                    let names = pandeh_core::history::names(c, &[v.older, v.newer]);
                    match act {
                        VersionAct::Unrelated => {
                            let what = if v.contained {
                                "Not related"
                            } else {
                                "Not versions"
                            };
                            last = format!("{what}: {names}");
                            pandeh_core::history::not_related(
                                c,
                                "not versions",
                                &[v.older, v.newer],
                                &last,
                            )?;
                        }
                        VersionAct::Chapter => {
                            last = format!("Marked as a chapter of a compilation: {names}");
                            pandeh_core::history::mark_chapter(c, v.older, v.newer, &last)?;
                        }
                        VersionAct::Carry => {
                            let one = |c: &pandeh_core::rusqlite::Connection| {
                                pandeh_core::versions::use_instead(
                                    c,
                                    v.older,
                                    v.newer,
                                    pandeh_core::trash::reason::NEWER_VERSION,
                                    "Used the newer one",
                                )
                            };
                            used = if by_itself {
                                pandeh_core::history::by_itself(c, one)?
                            } else {
                                one(c)?
                            };
                        }
                    }
                    gone.insert((v.older, v.newer));
                    Ok(())
                });
                // Tried once by itself: one taken back with Tools → Undo stays so. Noted only
                // now, as a job cut short by quitting has the rest still to do.
                if by_itself {
                    let mut done = pandeh_core::db::get_setting(conn, AUTO_DONE)
                        .filter(|d| !d.is_empty())
                        .map_or(Vec::new(), |d| vec![d]);
                    done.extend(pairs.iter().map(|v| format!("{}:{}", v.older, v.newer)));
                    if let Err(e) = pandeh_core::db::set_setting(conn, AUTO_DONE, &done.join(",")) {
                        pandeh_core::log::warn("tools", format!("Noting the versions done: {e:#}"));
                    }
                }
                (gone, steps, used, last)
            },
            move |app, ctx, (gone, steps, used, last)| {
                let done = steps.as_ref().map_or(0, |s| s.done);
                let trouble = trouble(steps);
                app.tools
                    .versions
                    .retain(|x| !gone.contains(&(x.older, x.newer)));
                if by_itself {
                    // The older copy is on its way out: nothing left to ask about it.
                    let older: std::collections::HashSet<i64> = gone.iter().map(|g| g.0).collect();
                    app.tools.versions.retain(|x| !older.contains(&x.older));
                }
                app.doubles.data_text.clear();
                for id in all.into_iter().flat_map(|(o, n)| [o, n]) {
                    app.cards.remove(&id);
                    app.tags_changed(id);
                }
                app.status = match (act, trouble) {
                    (VersionAct::Carry, Some(e)) => {
                        Some(format!("Used the newer copy of {done} pairs; {e}"))
                    }
                    (_, Some(e)) => Some(format!("Could not save that: {e}")),
                    (VersionAct::Carry, None) if by_itself => Some(format!(
                        "Used the newer copy for {done} older version{} the site's version history says it replaces (in the delete queue; Tools → Undo takes each back)",
                        if done == 1 { "" } else { "s" }
                    )),
                    (VersionAct::Carry, None) if n > 1 => Some(format!(
                        "Used the newer copy of {done} pairs. The older copies are in the delete queue."
                    )),
                    (VersionAct::Carry, None) => {
                        let c = &used.carried;
                        let mut msg = format!(
                            "Moved to the newer copy: {} tags, {} collections, {} links",
                            c.tags, c.collections, c.links
                        );
                        if let Some(p) = c.page {
                            msg.push_str(&format!(", reading place (page {})", p + 1));
                        }
                        msg.push_str(if used.forgotten {
                            ". The older copy was already gone from disk and is forgotten."
                        } else {
                            ". The older copy is in the delete queue."
                        });
                        Some(msg)
                    }
                    (VersionAct::Chapter, None) if n > 1 => Some(format!(
                        "Marked {done} as chapters of compilations. They are tagged internal:in a compilation; nothing else changed."
                    )),
                    (VersionAct::Chapter, None) => Some(format!(
                        "{last}. It is tagged internal:in a compilation; nothing else changed."
                    )),
                    (VersionAct::Unrelated, None) => None,
                };
                if act == VersionAct::Carry {
                    app.data_changed(ctx);
                }
            },
        );
    }
}

impl App {
    /// "Keep this one" on a copy of a row of Newer versions (`pairs`, all with one newest copy):
    /// the newest takes the place of the older ones ("Use the newer one"), or an older one is
    /// kept instead of it and of the other older ones.
    pub(crate) fn keep_version(
        &mut self,
        ctx: &egui::Context,
        pairs: Vec<pandeh_core::versions::Version>,
        keep: i64,
    ) {
        if pairs.iter().all(|v| v.newer == keep) {
            return self.version_acts(ctx, pairs, VersionAct::Carry, false);
        }
        if pairs.iter().any(|v| v.older == keep && v.older_missing) {
            self.status = Some(GONE.into());
            return;
        }
        // The newest first: where two have something of yours only one can pass on, its is kept.
        let others: Vec<i64> = row_copies(&pairs)
            .iter()
            .map(|c| c.0)
            .filter(|g| *g != keep)
            .collect();
        self.job(
            ctx,
            "Keeping an older version",
            others.len(),
            move |conn| {
                let mut gone = Vec::new();
                let steps = pandeh_core::db::in_steps(conn, &others, |c, other| {
                    pandeh_core::versions::keep_older(c, *other, keep)?;
                    gone.push(*other);
                    Ok(())
                });
                (gone, steps)
            },
            move |app, ctx, (gone, steps)| {
                app.tools
                    .versions
                    .retain(|v| !gone.contains(&v.older) && !gone.contains(&v.newer));
                app.doubles.data_text.clear();
                for id in gone.iter().chain([&keep]) {
                    app.cards.remove(id);
                    app.tags_changed(*id);
                }
                app.status = Some(match trouble(steps) {
                    Some(e) => format!("Could not keep that copy alone: {e}"),
                    None => "Kept the older version: what is yours on the others moved to it, and they are in the delete queue.".into(),
                });
                app.data_changed(ctx);
            },
        );
    }
}

/// Which copy of a group of duplicates to keep.
#[derive(Clone, Copy)]
enum Keep {
    This(i64),
    Preferred,
    /// The most pages, then the biggest, then the first listed.
    MostPages,
}

/// What keeping one copy in each of `n` groups did.
pub(crate) fn kept_text(k: &pandeh_core::dupes::Kept, n: usize) -> String {
    let queued = if k.queued == 1 {
        "the other copy".to_string()
    } else {
        format!("{} other copies", k.queued)
    };
    let moved = format!(
        "{} tags, {} collections, {} links moved to {}; {queued} in the delete queue.",
        k.tags,
        k.collections,
        k.links,
        if n == 1 { "it" } else { "them" }
    );
    let mut msg = if n == 1 {
        format!("Kept one copy: {moved}")
    } else {
        format!("Kept one copy in {} groups: {moved}", n - k.left)
    };
    if k.left > 0 {
        msg = format!(
            "{} of {n} groups left alone: nothing tells their copies apart. {msg}",
            k.left
        );
    }
    msg
}

/// What went wrong in a change to many, if anything did.
pub(crate) fn trouble(steps: anyhow::Result<pandeh_core::db::Steps>) -> Option<String> {
    match steps {
        Ok(s) => s.why.map(|why| format!("{} failed: {why}", s.failed)),
        Err(e) => Some(format!("{e:#}")),
    }
}

/// "already uploaded" on a copy E-Hentai has tagged so.
fn repost_note(app: &App, ui: &mut egui::Ui, gid: i64) {
    if pandeh_core::dupes::already_uploaded(&app.conn, gid).unwrap_or(false) {
        ui.colored_label(
            Color32::from_rgb(235, 175, 60),
            egui::RichText::new("already uploaded").small(),
        )
        .on_hover_text("This copy has E-Hentai's tag other:already uploaded: the site already had this gallery when it was uploaded, so it is almost certainly a duplicate");
    }
}

/// The ★ on the copy the preference rules choose, saying which rule did; the same room is
/// kept on the others, so what follows lines up.
fn star(ui: &mut egui::Ui, best: &Option<(i64, String)>, gid: i64) {
    const W: f32 = 14.0;
    match best {
        Some((id, why)) if *id == gid => {
            fixed(
                ui,
                W,
                egui::RichText::new("★").color(Color32::from_rgb(235, 190, 70)),
            )
            .on_hover_text(format!(
                "The copy to keep: {why} (Settings → Dupe Checker → Which copy to keep)"
            ));
        }
        _ => {
            fixed(ui, W, egui::RichText::new(""));
        }
    }
}

/// Take hidden galleries out of the duplicate groups (a group with one copy left goes),
/// keeping each group they were in whole in `aside`.
fn hide_from_groups(
    groups: &mut Vec<pandeh_core::dupes::Group>,
    hidden: &std::collections::HashSet<i64>,
    aside: &mut Vec<pandeh_core::dupes::Group>,
) {
    for g in groups
        .iter_mut()
        .filter(|g| g.ids.iter().any(|id| hidden.contains(id)))
    {
        // Already there whole, when another copy of it was hidden before.
        if !aside
            .iter()
            .any(|a| g.ids.iter().all(|id| a.ids.contains(id)))
        {
            aside.push(g.clone());
        }
        g.ids.retain(|id| !hidden.contains(id));
    }
    groups.retain(|g| g.ids.len() > 1);
}

/// Put groups set aside by `hide_from_groups` back, in place of what was left of them.
fn put_back_groups(
    groups: &mut Vec<pandeh_core::dupes::Group>,
    aside: Vec<pandeh_core::dupes::Group>,
) {
    for g in aside {
        groups.retain(|x| !x.ids.iter().all(|id| g.ids.contains(id)));
        groups.push(g);
    }
}

const HIDE_TIP: &str = "Leaves it out of the library and the Dupe Checker without moving or deleting anything (Tools → Undo, or Show hidden, takes it back)";

/// How wide a small button with this label is.
fn button_w(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(label.into(), font, Color32::WHITE);
    text.size().x + 2.0 * ui.spacing().button_padding.x
}

/// Hide or Unhide for one copy: (the gallery, whether to hide it) when clicked. As wide as
/// Unhide either way, so what follows lines up row after row.
/// `n`: its number, where Ctrl with it does the same.
fn hide_button(app: &App, ui: &mut egui::Ui, gid: i64, n: Option<usize>) -> Option<(i64, bool)> {
    let hidden = app.tools.hidden_ids.contains(&gid);
    let (label, tip) = if hidden {
        ("Unhide", "Shown in the library and the Dupe Checker again")
    } else {
        ("Hide", HIDE_TIP)
    };
    let tip = match n.filter(|n| *n <= 9) {
        Some(n) => format!("Ctrl+{n}. {tip}"),
        None => tip.to_string(),
    };
    let w = button_w(ui, "Unhide");
    ui.add(
        egui::Button::new(label)
            .small()
            .min_size(egui::vec2(w.ceil(), 0.0)),
    )
    .on_hover_text(tip)
    .clicked()
    .then_some((gid, !hidden))
}

/// The button that hides the older copy of a version pair (or the chapter).
fn hide_older(v: &pandeh_core::versions::Version) -> &'static str {
    if v.contained {
        "Hide the chapter"
    } else {
        "Hide the older one"
    }
}

/// A copy's cover in the lists, grayed out when it is hidden (and shown all the same).
pub(crate) fn list_cover(app: &mut App, ui: &mut egui::Ui, gid: i64) {
    ui.scope(|ui| {
        if app.tools.hidden_ids.contains(&gid) {
            ui.multiply_opacity(crate::tools::HIDDEN_OPACITY);
        }
        crate::tools::cover(app, ui, gid, egui::vec2(70.0, 100.0));
    });
}

/// In the library's details panel: what the Dupe Checker found for this gallery (its
/// duplicate group, its newer or older copy), with the copies and the same buttons, so a
/// pair seen side by side in the library is settled there.
pub(crate) fn details_notes(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, gid: i64) {
    const AMBER: Color32 = Color32::from_rgb(235, 175, 60);
    let group = app.tools.dupes.as_ref().and_then(|d| {
        d.iter()
            .position(|g| g.ids.contains(&gid))
            .map(|i| (i, d[i].clone()))
    });
    let pairs: Vec<(usize, pandeh_core::versions::Version)> = app
        .tools
        .versions
        .iter()
        .enumerate()
        .filter(|(_, v)| v.older == gid || v.newer == gid)
        .map(|(i, v)| (i, v.clone()))
        .collect();
    crate::groups_ui::details(app, ui, ctx, gid);
    if app.tools.hidden_ids.contains(&gid) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.weak("Hidden").on_hover_text("Left out of the library and the Dupe Checker, and passed over while reading. Its files are where they were");
            if ui.small_button("Unhide").clicked() {
                app.hide_ids(ctx, vec![gid], false);
            }
        });
    }
    if group.is_none() && pairs.is_empty() {
        return;
    }
    let mut hide: Option<(i64, bool)> = None;
    let mut keep: Option<(Vec<i64>, i64)> = None;
    let mut not_dupes: Option<Vec<i64>> = None;
    let mut compare: Option<usize> = None;
    let mut act: Option<(pandeh_core::versions::Version, VersionAct)> = None;
    let mut open_version: Option<usize> = None;
    let mut pick: Option<i64> = None;
    if let Some((at, g)) = &group {
        ui.add_space(4.0);
        ui.separator();
        let kind = if g.exact {
            "the same files"
        } else {
            "look-alike"
        };
        ui.colored_label(
            AMBER,
            format!(
                "Duplicate: {} copies, {kind} ({:.0}%)",
                g.ids.len(),
                g.score.min(1.0) * 100.0
            ),
        )
        .on_hover_text(reasons_text(g));
        // The copies' covers side by side, within the panel (never wider: it would grow).
        let n = g.ids.len().clamp(1, 4) as f32;
        let avail = ui.available_width();
        let w = ((avail - ui.spacing().item_spacing.x * (n - 1.0) - 2.0) / n)
            .floor()
            .clamp(40.0, 90.0)
            .min(avail);
        ui.horizontal_wrapped(|ui| {
            for &id in g.ids.iter().take(4) {
                let pic = crate::tools::cover(app, ui, id, egui::vec2(w, w * 1.42));
                if id == gid {
                    ui.painter().rect_stroke(
                        pic.expand(1.0),
                        2.0,
                        egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        });
        let best = app.preferred_copy(&g.ids);
        for &id in &g.ids {
            let Some(card) = app.card(id) else { continue };
            let title = app.shown_title(&card.g);
            let mine = app.user_data_text(id);
            let facts = format!(
                "{} pages · {:.1} MB · added {}",
                card.g.page_count,
                card.g.size_bytes as f64 / 1_048_576.0,
                crate::listview::date(card.g.added_at)
            );
            ui.horizontal(|ui| {
                if ui.small_button("Keep this one").on_hover_text("Keep this copy: what is yours on the others moves to it, and they go to the delete queue (Tools → Undo takes it back)").clicked() {
                    keep = Some((g.ids.clone(), id));
                }
                hide = hide.or(hide_button(app, ui, id, None));
                star(ui, &best, id);
                let text = if id == gid { egui::RichText::new(format!("This one · {facts}")).strong() } else { egui::RichText::new(&title).color(ui.visuals().hyperlink_color) };
                let resp = ui.add(egui::Label::new(text).truncate().sense(egui::Sense::click()));
                let tip = if mine.is_empty() { format!("{title}\n{facts}") } else { format!("{title}\n{facts}\nYours: {mine}") };
                if resp.on_hover_text(tip).clicked() && id != gid {
                    pick = Some(id);
                }
            });
            if id != gid {
                ui.weak(&facts);
            }
            repost_note(app, ui, id);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Compare side by side").clicked() {
                compare = Some(*at);
            }
            if !g.exact
                && ui
                    .small_button("Not duplicates")
                    .on_hover_text("Never group these again (Tools → Undo takes it back)")
                    .clicked()
            {
                not_dupes = Some(g.ids.clone());
            }
        });
    }
    for (i, v) in &pairs {
        ui.add_space(4.0);
        ui.separator();
        let other = if v.older == gid { v.newer } else { v.older };
        let head = match (v.contained, v.older == gid) {
            (true, true) => "A chapter of a bigger gallery here (a compilation)",
            (true, false) => "Holds a chapter that is also here on its own",
            (false, true) => "A newer copy of this is in your library",
            (false, false) => "An older copy of this is in your library",
        };
        ui.colored_label(AMBER, head).on_hover_text(version_text(v));
        if let Some(card) = app.card(other) {
            let title = app.shown_title(&card.g);
            let resp = ui.add(
                egui::Label::new(egui::RichText::new(&title).color(ui.visuals().hyperlink_color))
                    .truncate()
                    .sense(egui::Sense::click()),
            );
            if resp
                .on_hover_text(format!("{title}\nClick to select it"))
                .clicked()
            {
                pick = Some(other);
            }
            ui.weak(version_text(v));
        }
        ui.horizontal_wrapped(|ui| {
            if !v.contained && ui.small_button("Use the newer one").on_hover_text("Moves your rating, favorite, tags, collections, links and reading place to the newer copy, and puts the older in the delete queue (Tools → Undo takes it back)").clicked() {
                act = Some((v.clone(), VersionAct::Carry));
            }
            if v.contained && ui.small_button("Mark as chapter").on_hover_text("Tags the smaller one internal:in a compilation; nothing else changes").clicked() {
                act = Some((v.clone(), VersionAct::Chapter));
            }
            if ui.small_button("Compare side by side").clicked() {
                open_version = Some(*i);
            }
            if !app.tools.hidden_ids.contains(&v.older) && ui.small_button(hide_older(v)).on_hover_text(HIDE_TIP).clicked() {
                hide = Some((v.older, true));
            }
            if ui.small_button(if v.contained { "Not related" } else { "Not versions" }).on_hover_text("Never pair these again (Tools → Undo takes it back)").clicked() {
                act = Some((v.clone(), VersionAct::Unrelated));
            }
        });
    }
    if let Some((ids, k)) = keep {
        app.keep_duplicate(ctx, &ids, k);
    }
    if let Some((id, on)) = hide {
        app.hide_ids(ctx, vec![id], on);
    }
    if let Some(ids) = not_dupes {
        app.not_duplicates(ctx, vec![ids]);
    }
    if let Some((v, a)) = act {
        app.version_acts(ctx, vec![v], a, false);
    }
    if let Some(at) = compare {
        app.doubles.dupes_at = at;
        app.open_dupe_checker(DupeTab::Galleries);
        app.open_compare(ctx, at);
    }
    if let Some(i) = open_version {
        app.doubles.versions_filter = VersionsFilter::All;
        app.doubles.versions_at = i;
        app.open_dupe_checker(DupeTab::Versions);
        app.open_version(ctx, i);
    }
    if let Some(id) = pick {
        app.show_in_library(id);
    }
}

pub fn view(app: &mut App, ui: &mut egui::Ui) {
    app.drop_queued_from_dupes();
    egui::Panel::top("dupe_tabs").show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button(if app.doubles.back_to_ai { "Back to AI check" } else { "Back to library" }).clicked() {
                app.doubles.open = false;
                app.ai.open = app.doubles.back_to_ai;
                app.doubles.back_to_ai = false;
            }
            ui.separator();
            let groups = app.tools.dupes.as_ref().map(|d| d.len());
            let label = match groups {
                Some(n) => format!("Duplicate galleries ({n})"),
                None => "Duplicate galleries".to_string(),
            };
            if ui.selectable_label(app.doubles.tab == DupeTab::Galleries, label).clicked() {
                app.doubles.tab = DupeTab::Galleries;
            }
            let versions = app.tools.versions.len();
            let label = if app.tools.dupes.is_some() { format!("Newer versions ({versions})") } else { "Newer versions".to_string() };
            if ui.selectable_label(app.doubles.tab == DupeTab::Versions, label).on_hover_text("Galleries downloaded again with more pages: move your data to the newer copy").clicked() {
                app.doubles.tab = DupeTab::Versions;
            }
            let doubled = app.doubles_count();
            if ui.selectable_label(app.doubles.tab == DupeTab::Pages, format!("Doubled pages ({doubled})")).clicked() {
                app.doubles.tab = DupeTab::Pages;
            }
            let label = app.groups_tab_label();
            if ui.selectable_label(app.doubles.tab == DupeTab::Groups, label).on_hover_text("Translations and other releases of one gallery, shown as one in the library").clicked() {
                app.doubles.tab = DupeTab::Groups;
            }
            ui.separator();
            if ui
                .checkbox(&mut app.tools.dupes_show_hidden, "Show hidden")
                .on_hover_text("Also list the galleries you hid, grayed out, with the groups and pairs that hiding settled. Off again when PandEH is restarted")
                .changed()
                && app.tools.dupes_show_hidden
            {
                app.unhide_in_dupes();
            }
            ui.separator();
            let topic = if app.doubles.tab == DupeTab::Groups { "groups" } else { "dupes" };
            crate::help::link(app, ui, topic);
        });
    });
    match app.doubles.tab {
        DupeTab::Galleries => galleries(app, ui),
        DupeTab::Pages => crate::doubles_ui::view(app, ui),
        DupeTab::Versions => versions(app, ui),
        DupeTab::Groups => crate::groups_ui::view(app, ui),
    }
}

const ROW_H: f32 = 112.0;

/// Newer versions also matched by content (here and on Settings → Dupe Checker).
pub(crate) fn renamed_files_toggle(app: &mut App, ui: &mut egui::Ui) {
    let mut on = *app.tools.match_content.get_or_insert_with(|| {
        pandeh_core::db::get_setting(&app.conn, "versions_by_content").is_some_and(|v| v == "1")
    });
    if ui
        .checkbox(&mut on, "Also match renamed files")
        .on_hover_text("Also compare pages by their contents, for a chapter whose files were renamed in a compilation. Only pages whose sizes match another gallery's are read; what is read is remembered")
        .changed()
    {
        app.tools.match_content = Some(on);
        app.save_setting("versions_by_content", (on as u8).to_string());
    }
}

/// How tall pages are drawn side by side (here and on Settings → Dupe Checker).
pub(crate) fn page_size_slider(app: &mut App, ui: &mut egui::Ui) {
    let mut size = *app.doubles.compare_h.get_or_insert_with(|| {
        pandeh_core::db::get_setting(&app.conn, "dupes_page_h")
            .and_then(|v| v.parse().ok())
            .unwrap_or(360.0)
    });
    let resp = ui.add(egui::Slider::new(&mut size, 120.0..=1200.0).show_value(false));
    if resp.changed() {
        app.doubles.compare_h = Some(size);
    }
    if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
        app.save_setting("dupes_page_h", format!("{size:.0}"));
    }
}

/// Pages side by side read at full size (here, in Doubled pages and on Settings → Dupe Checker).
pub(crate) fn full_res_toggle(app: &mut App, ui: &mut egui::Ui) {
    let mut on = *app.doubles.full_res.get_or_insert_with(|| {
        pandeh_core::db::get_setting(&app.conn, "doubles_full_res").is_some_and(|v| v == "1")
    });
    if ui.checkbox(&mut on, "Full resolution").on_hover_text("Read the pages on screen from their files at full size (kept in memory while shown, never cached), instead of from the thumbnails").changed() {
        app.doubles.full_res = Some(on);
        app.save_setting("doubles_full_res", (on as u8).to_string());
    }
}

/// Older copies replaced by themselves where the site's version history says (here and on
/// Settings → Dupe Checker).
pub(crate) fn auto_versions_toggle(app: &mut App, ui: &mut egui::Ui) {
    let mut on = app.auto_versions_on();
    if ui
        .checkbox(&mut on, "Use the newer copy by itself where the site agrees")
        .on_hover_text("When two copies here are linked to an older and a newer version of one gallery on the site (its version history), what is yours on the older copy moves to the newer one and the older goes to the delete queue, as Use the newer one does, without asking. Checked every few minutes and after each search. Nothing is deleted until you go through the delete queue; Tools → Undo takes each back, and a pair you call Not versions is left alone.")
        .changed()
    {
        app.doubles.auto_versions = Some(on);
        app.doubles.auto_versions_at = None;
        app.save_setting("versions_auto", (on as u8).to_string());
    }
}

impl App {
    pub(crate) fn auto_versions_on(&mut self) -> bool {
        *self.doubles.auto_versions.get_or_insert_with(|| {
            pandeh_core::db::get_setting(&self.conn, "versions_auto").is_some_and(|v| v == "1")
        })
    }

    /// With the setting on: every older copy the site's version history says a newer copy
    /// here replaces gets Use the newer one (each a Tools → Undo entry). Every few minutes,
    /// or at once after `auto_versions_at` is cleared.
    pub fn maybe_auto_versions(&mut self, ctx: &egui::Context) {
        if !self.auto_versions_on()
            // It would be refused: in a moment, then.
            || self.long_job.what().is_some()
            || self
                .doubles
                .auto_versions_at
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(300))
        {
            return;
        }
        self.doubles.auto_versions_at = Some(std::time::Instant::now());
        // Pairs done by this before are not done again: one taken back with Tools → Undo stays so.
        let done_before = pandeh_core::db::get_setting(&self.conn, AUTO_DONE).unwrap_or_default();
        let seen = |o: i64, n: i64| done_before.split(',').any(|p| p == format!("{o}:{n}"));
        let pairs = match pandeh_core::chain::superseded(&self.conn) {
            Ok(p) => p
                .into_iter()
                .filter(|&(o, n)| !seen(o, n))
                .collect::<Vec<_>>(),
            Err(e) => {
                pandeh_core::log::warn(
                    "tools",
                    format!("Looking for older versions to replace failed: {e:#}"),
                );
                return;
            }
        };
        if pairs.is_empty() {
            return;
        }
        let mut acts = Vec::new();
        for &(older, newer) in &pairs {
            let mut pages = |id: i64| self.card(id).map_or(0, |c| c.g.page_count.max(0) as usize);
            let (older_pages, newer_pages) = (pages(older), pages(newer));
            let v = pandeh_core::versions::Version {
                older,
                newer,
                shared: 0,
                older_pages,
                newer_pages,
                older_missing: false,
                contained: false,
                by_content: false,
            };
            pandeh_core::log::info(
                "tools",
                format!(
                    "Newer version used by itself (the site's version history): {}",
                    self.titles_of(&[older, newer])
                ),
            );
            acts.push(v);
        }
        self.version_acts(ctx, acts, VersionAct::Carry, true);
    }
}

/// Settings → Dupe Checker.
/// Languages offered for "keep this language" (the language tags most galleries carry).
pub(crate) const PREFER_LANGUAGES: [&str; 10] = [
    "english",
    "japanese",
    "chinese",
    "korean",
    "spanish",
    "french",
    "german",
    "russian",
    "portuguese",
    "italian",
];

/// Which copy of a duplicate group to keep (Settings → Dupe Checker).
pub(crate) fn prefer_settings(app: &mut App, ui: &mut egui::Ui) {
    let mut p = app.prefer().clone();
    ui.label(egui::RichText::new("Which copy to keep").strong());
    ui.weak("Duplicate galleries marks the copy these choose (★) and offers Keep the preferred copy. Each rule is off until set; while it is off, copies it would tell apart (another language, another edition) are separate releases, never grouped as duplicates.");
    ui.horizontal(|ui| {
        ui.label("Language:");
        let cap = |l: &str| if l.is_empty() { "Don't prefer one (languages are separate)".to_string() } else { format!("Keep {}{}", l[..1].to_uppercase(), &l[1..]) };
        egui::ComboBox::from_id_salt("prefer-lang").selected_text(cap(&p.language)).show_ui(ui, |ui| {
            for l in std::iter::once("").chain(PREFER_LANGUAGES) {
                ui.selectable_value(&mut p.language, l.to_string(), cap(l));
            }
        });
    })
    .response
    .on_hover_text("Look-alike copies where one is in this language are grouped, and that one is kept; copies with no language tag come next, other languages last. Two other languages (Japanese and Chinese, say) are still never grouped.");
    ui.checkbox(&mut p.uncensored, "Keep uncensored or decensored copies over censored ones")
        .on_hover_text("Look-alike copies that differ only in that are grouped, and the uncensored or decensored one is kept (read from the name and title: [Decensored], [Uncensored], 無修正)");
    ui.horizontal(|ui| {
        ui.label("Color:");
        let name = |c: Option<bool>| match c {
            None => "Don't prefer (colorized copies are separate)",
            Some(true) => "Keep colorized copies",
            Some(false) => "Keep black and white copies",
        };
        egui::ComboBox::from_id_salt("prefer-color")
            .selected_text(name(p.color))
            .show_ui(ui, |ui| {
                for c in [None, Some(true), Some(false)] {
                    ui.selectable_value(&mut p.color, c, name(c));
                }
            });
    });
    ui.checkbox(&mut p.first_upload, "Keep copies not tagged already uploaded")
        .on_hover_text("Of copies otherwise alike by the rules above, one whose gallery has E-Hentai's tag other:already uploaded is not the one kept, even with more pages. It changes only which copy is chosen, not which are grouped");
    ui.weak("Then the copy with the most pages, then the biggest.");
    if &p != app.prefer() {
        // Which copies are grouped changes with every rule but this one: search again.
        let regroup = pandeh_core::dupes::Prefer {
            first_upload: p.first_upload,
            ..app.prefer().clone()
        } != p;
        app.save_setting(pandeh_core::dupes::Prefer::SETTING, p.to_setting());
        app.doubles.prefer = Some(p);
        app.doubles.preferred.clear();
        if regroup {
            let ctx = ui.ctx().clone();
            app.find_dupes(&ctx, None);
        }
    }
}

impl App {
    pub(crate) fn prefer(&mut self) -> &pandeh_core::dupes::Prefer {
        self.doubles
            .prefer
            .get_or_insert_with(|| pandeh_core::dupes::Prefer::load(&self.conn))
    }

    /// The copy of a duplicate group the rules choose, and why ("English", "most pages").
    pub(crate) fn preferred_copy(&mut self, ids: &[i64]) -> Option<(i64, String)> {
        if let Some(found) = self.doubles.preferred.get(ids) {
            return found.clone();
        }
        let p = self.prefer().clone();
        let found = pandeh_core::dupes::copy_facts(&self.conn, ids)
            .ok()
            .and_then(|f| pandeh_core::dupes::preferred(&f, &p));
        self.doubles.preferred.insert(ids.to_vec(), found.clone());
        found
    }
}

pub(crate) fn settings(app: &mut App, ui: &mut egui::Ui) {
    prefer_settings(app, ui);
    ui.add_space(6.0);
    auto_versions_toggle(app, ui);
    renamed_files_toggle(app, ui);
    ui.horizontal(|ui| {
        ui.label("Page size side by side");
        page_size_slider(app, ui);
    });
    full_res_toggle(app, ui);
}

/// What a group rests on, less what its heading already says (saved groups found before
/// the wording changed still say "identical files").
fn reasons_text(g: &pandeh_core::dupes::Group) -> String {
    let rest: Vec<&str> = g
        .reasons
        .iter()
        .map(|r| r.as_str())
        .filter(|r| *r != "identical files" && *r != "the same file list")
        .collect();
    rest.join(" · ")
}

/// The width of a version pair's "Older" / "Newer" ("Chapter" / "Bigger") column.
const WHICH_W: f32 = 50.0;
/// The width of a copy's date column.
const DATE_W: f32 = 66.0;

/// A label in a column of its own width, so what follows lines up row after row.
fn fixed(ui: &mut egui::Ui, w: f32, text: egui::RichText) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(w, ui.spacing().interact_size.y),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(w);
            ui.label(text)
        },
    )
    .inner
}

/// A copy's date: its files' on disk (when it was downloaded, as near as the disk says),
/// with when it was added to the library on hover.
fn copy_date(app: &App, ui: &mut egui::Ui, gid: i64) {
    let (mtime, added): (i64, i64) = app
        .conn
        .query_row(
            "SELECT mtime, added_at FROM galleries WHERE id=?1",
            [gid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0));
    // The files' time is kept in nanoseconds.
    let files = (mtime > 0).then(|| crate::listview::date(mtime / 1_000_000));
    let added = (added > 0).then(|| crate::listview::date(added));
    let tip = format!(
        "The files' date: {}\nAdded to the library: {}",
        files.as_deref().unwrap_or("not known"),
        added.as_deref().unwrap_or("not known")
    );
    fixed(
        ui,
        DATE_W,
        egui::RichText::new(files.or(added).unwrap_or_else(|| "—".into()))
            .small()
            .weak(),
    )
    .on_hover_text(tip);
}

/// The site's word on a version pair.
fn site_note(ui: &mut egui::Ui, says: Option<pandeh_core::chain::Says>) {
    use pandeh_core::chain::Says;
    let Some(says) = says else { return };
    let (text, tip) = match says {
        Says::Versions => (
            "· the site has these as versions of one gallery",
            "Both copies are linked, to an older and a newer version of the same gallery on the site, in this order",
        ),
        Says::SameGallery => (
            "· both linked to the same gallery on the site",
            "The older copy is an earlier download of it, with fewer pages",
        ),
        Says::HasEarlier => (
            "· probably an earlier version from the site",
            "The newest copy's gallery took the place of earlier uploads on the site. This copy isn't linked to any gallery, as a replaced upload no longer comes up in the site's search, but its pages are all in the newest copy: it is most likely one of those uploads",
        ),
        Says::OtherWay => (
            "· the site has these the other way round",
            "Both are linked to versions of one gallery on the site, but the copy with fewer pages is linked to the newer version",
        ),
    };
    let color = if says.agrees() {
        SAME
    } else {
        ui.visuals().warn_fg_color
    };
    ui.label(egui::RichText::new(text).small().color(color))
        .on_hover_text(tip);
}

/// A row of Newer versions: the newest copy, and whether it holds the others as chapters.
fn row_key(v: &pandeh_core::versions::Version) -> (i64, bool) {
    (v.newer, v.contained)
}

/// The parts Newer versions is listed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    /// The site bears every pair out.
    Site,
    Pages,
    Bigger,
}

/// One newest copy with the older copies it replaces (or a bigger gallery with its chapters):
/// places in the list of pairs.
#[derive(Debug, PartialEq)]
struct VersionRow {
    section: Section,
    pairs: Vec<usize>,
}

/// The rows of `pairs` (each with its place, and whether the site agrees), by section.
fn version_rows(
    pairs: impl Iterator<Item = (usize, pandeh_core::versions::Version, bool)>,
) -> Vec<VersionRow> {
    let mut at: std::collections::HashMap<(i64, bool), usize> = std::collections::HashMap::new();
    let mut rows: Vec<VersionRow> = Vec::new();
    for (i, v, site) in pairs {
        let section = match (v.contained, site) {
            (true, _) => Section::Bigger,
            (false, true) => Section::Site,
            (false, false) => Section::Pages,
        };
        match at.entry(row_key(&v)) {
            std::collections::hash_map::Entry::Occupied(e) => {
                let row = &mut rows[*e.get()];
                row.pairs.push(i);
                row.section = row.section.max(section);
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(rows.len());
                rows.push(VersionRow {
                    section,
                    pairs: vec![i],
                });
            }
        }
    }
    rows.sort_by_key(|r| r.section);
    rows
}

/// Pages that are byte for byte the same file.
const SAME: Color32 = Color32::from_rgb(110, 200, 120);

fn galleries(app: &mut App, ui: &mut egui::Ui) {
    if app
        .doubles
        .compare
        .as_ref()
        .is_some_and(|c| c.kind == Kind::Dupes)
    {
        return compare(app, ui);
    }
    let ctx = ui.ctx().clone();
    egui::CentralPanel::default().show(ui, |ui| {
        let targets = app.targets();
        ui.horizontal(|ui| {
            if ui.add_enabled(!app.tools.busy, egui::Button::new("Find duplicates")).clicked() {
                app.check_dupes(&ctx, None);
            }
            if ui
                .add_enabled(!app.tools.busy && !targets.is_empty(), egui::Button::new(format!("Duplicates of the selection ({})", targets.len())))
                .on_hover_text("Duplicates of the galleries selected in the library, wherever they are")
                .clicked()
            {
                app.check_dupes(&ctx, Some(targets.clone()));
            }
            if app.tools.busy {
                crate::widgets::spinner(ui);
                ui.label(pandeh_core::log::running_apart()[0].last().map_or("Looking…".to_string(), |r| format!("{}…", r.1)));
            }
        });
        let Some(groups) = app.tools.dupes.clone() else {
            ui.add_space(8.0);
            return;
        };
        if let Some(n) = app.tools.dupes_scope {
            ui.weak(format!("Duplicates of {n} selected galleries, anywhere in the library."));
        }
        if groups.is_empty() {
            ui.add_space(8.0);
            ui.label("No duplicates found. (Look-alike covers need covers made first: scroll the library once.)");
            let n = app.tools.dupes_aside.0.len();
            if n > 0 {
                ui.weak(format!("{n} settled by hiding copies: Show hidden lists {}.", if n == 1 { "it" } else { "them" }));
            }
            return;
        }
        ui.weak("Each group is one gallery kept more than once: the same files, or look-alike covers and page counts. Keep this one moves what is yours on the other copies (listed after their titles) to the one kept, and puts the others in the delete queue (or forgets them, when already gone from disk).");
        ui.horizontal(|ui| app.dupe_sort_bar(ui, true));
        // Sorted in place: read again.
        let Some(groups) = app.tools.dupes.clone() else { return };
        ui.add_space(4.0);
        let mut ignore: Option<Vec<i64>> = None;
        let mut together: Option<Vec<Vec<i64>>> = None;
        let mut open: Option<usize> = None;
        let mut keep: Option<(Vec<i64>, i64)> = None;
        let mut show: Option<i64> = None;
        let mut hide: Option<(i64, bool)> = None;
        // ↑ ↓ pick a group, Enter compares it.
        let (up, down, enter) = list_keys(app, ui);
        let (at, moved) = step(app.doubles.dupes_at, groups.len(), up, down);
        app.doubles.dupes_at = at;
        if enter {
            open = Some(at);
        }
        let w = ui.available_width();
        let keys: Vec<Vec<i64>> = groups.iter().map(|g| g.ids.clone()).collect();
        app.doubles.dupes_picked.retain(|k| keys.contains(k));
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.doubles.dupes_picked.clear();
        }
        let d = &mut app.doubles;
        crate::widgets::pick_follows(&mut d.dupes_picked, &mut d.dupes_anchor, &keys[at], moved);
        // A number keeps that copy of the group picked, Q says they aren't duplicates.
        match choice_key(app, ui, app.doubles.dupes_picked.len()) {
            Some(Choice::Nth(n)) => {
                let ids = &groups[at].ids;
                let copy = ids.iter().take(COPIES_LISTED).nth(n - 1);
                keep = copy.map(|gid| (ids.clone(), *gid));
            }
            Some(Choice::None) if groups[at].exact => app.status = Some(SAME_FILES.into()),
            Some(Choice::None) => ignore = Some(groups[at].ids.clone()),
            Some(Choice::Together) => together = Some(vec![groups[at].ids.clone()]),
            None => {}
        }
        // With Ctrl, it hides that copy.
        if let Some(n) = hide_key(app, ui, app.doubles.dupes_picked.len()) {
            let copy = groups[at].ids.iter().take(COPIES_LISTED).nth(n - 1);
            hide = copy.map(|gid| (*gid, !app.tools.hidden_ids.contains(gid)));
        }
        let mut menu: Option<(MenuAct, Vec<Vec<i64>>)> = None;
        let area = scroll_to_row(app, ui, egui::ScrollArea::vertical().id_salt("dupes-list").auto_shrink([false, false]), ROW_H, at);
        area.show_rows(ui, ROW_H, groups.len(), |ui, range| {
            for i in range {
                let g = &groups[i];
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, ROW_H), egui::Sense::click());
                let picked = &app.doubles.dupes_picked;
                let lit = crate::widgets::row_lit(picked.len(), picked.contains(&g.ids), i == at);
                crate::widgets::fill_row(ui, rect, lit, crate::widgets::row_hovered(ui, &resp));
                if i == at && moved {
                    resp.scroll_to_me(None);
                }
                if resp.clicked() || resp.secondary_clicked() {
                    app.doubles.dupes_at = i;
                }
                crate::widgets::pick_rows(ui, &resp, &mut app.doubles.dupes_picked, &mut app.doubles.dupes_anchor, &keys, i);
                if let Some(one) = crate::widgets::sole_pick(&app.doubles.dupes_picked, &keys).filter(|_| resp.clicked()) {
                    app.doubles.dupes_at = one;
                }
                resp.context_menu(|ui| {
                    let these: Vec<&pandeh_core::dupes::Group> = groups.iter().filter(|g| app.doubles.dupes_picked.contains(&g.ids)).collect();
                    let n = |k: usize| if k > 1 { format!(" ({k})") } else { String::new() };
                    let ids = |list: &[&pandeh_core::dupes::Group]| list.iter().map(|g| g.ids.clone()).collect::<Vec<_>>();
                    if these.len() == 1 && ui.button("Compare side by side").clicked() {
                        menu = Some((MenuAct::Compare, ids(&these)));
                        ui.close();
                    }
                    if ui
                        .button(format!("Keep the copy with the most pages{}", n(these.len())))
                        .on_hover_text("In each group: the copy with the most pages (then the biggest) is kept; what is yours on the others moves to it and they go to the delete queue. Tools → Undo takes it back.")
                        .clicked()
                    {
                        menu = Some((MenuAct::KeepMost, ids(&these)));
                        ui.close();
                    }
                    if ui
                        .button(format!("Keep the preferred copy{}", n(these.len())))
                        .on_hover_text("In each group: the copy marked ★, chosen by Settings → Dupe Checker → Which copy to keep, is kept; what is yours on the others moves to it and they go to the delete queue. Groups where nothing tells the copies apart are left alone. Tools → Undo takes it back.")
                        .clicked()
                    {
                        menu = Some((MenuAct::KeepPreferred, ids(&these)));
                        ui.close();
                    }
                    if ui
                        .button(format!("Hide all but the copy with the most pages{}", n(these.len())))
                        .on_hover_text("In each group: the other copies are left out of the library and the Dupe Checker. Nothing is moved or deleted. Tools → Undo takes it back.")
                        .clicked()
                    {
                        menu = Some((MenuAct::HideButMost, ids(&these)));
                        ui.close();
                    }
                    if ui
                        .button(format!("Hide all but the preferred copy{}", n(these.len())))
                        .on_hover_text("In each group: the copies other than the one marked ★ are left out of the library and the Dupe Checker. Nothing is moved or deleted. Groups where nothing tells the copies apart are left alone. Tools → Undo takes it back.")
                        .clicked()
                    {
                        menu = Some((MenuAct::HideButPreferred, ids(&these)));
                        ui.close();
                    }
                    let any_hidden = these.iter().filter(|g| g.ids.iter().any(|id| app.tools.hidden_ids.contains(id))).count();
                    if any_hidden > 0 && ui.button(format!("Unhide every copy{}", n(any_hidden))).clicked() {
                        menu = Some((MenuAct::Unhide, ids(&these)));
                        ui.close();
                    }
                    let alike: Vec<&pandeh_core::dupes::Group> = these.iter().copied().filter(|g| !g.exact).collect();
                    if !alike.is_empty() && ui.button(format!("Not duplicates{}", n(alike.len()))).on_hover_text("Never group these again (only look-alike groups; Tools → Undo takes it back)").clicked() {
                        menu = Some((MenuAct::NotRelated, ids(&alike)));
                        ui.close();
                    }
                    if ui.button(format!("Group these{}", n(these.len()))).on_hover_text(crate::groups_ui::TOGETHER_TIP).clicked() {
                        together = Some(ids(&these));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(format!("Select every copy in the library{}", n(these.len()))).clicked() {
                        menu = Some((MenuAct::Select, ids(&these)));
                        ui.close();
                    }
                });
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(4.0)).layout(egui::Layout::left_to_right(egui::Align::Center)));
                // Text that can be selected would take the row's clicks (picking, the right-click menu).
                child.style_mut().interaction.selectable_labels = false;
                child.visuals_mut().weak_text_color = Some(crate::widgets::weak_on(ui.visuals(), lit));
                for &gid in g.ids.iter().take(2) {
                    list_cover(app, &mut child, gid);
                }
                child.add_space(8.0);
                child.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.strong(if g.exact { "Same names and sizes" } else { "Look-alike" }).on_hover_text(if g.exact { "Every file has the same name and size. Compare side by side reads the files to tell whether they are byte for byte identical" } else { "The covers look alike (their picture hashes are close) and the page counts are similar" });
                        ui.weak(format!("score {:.0}%", g.score.min(1.0) * 100.0));
                        ui.weak(reasons_text(g));
                    });
                    // Each copy, as Newer versions lists its two: Keep, its title (to the library), what of yours is on it.
                    let best = app.preferred_copy(&g.ids);
                    for (n, &gid) in g.ids.iter().take(COPIES_LISTED).enumerate() {
                        let Some(card) = app.card(gid) else { continue };
                        let mine = app.user_data_text(gid);
                        let n = n + 1;
                        ui.horizontal(|ui| {
                            ui.strong(format!("{n}.")).on_hover_text(format!("{n} keeps this copy, on the row picked (↑ ↓)"));
                            if ui.small_button("Keep this one").on_hover_text("Moves what is yours on the other copies to this one; they go to the delete queue (Tools → Undo takes it back)").clicked() {
                                keep = Some((g.ids.clone(), gid));
                            }
                            hide = hide.or(hide_button(app, ui, gid, Some(n)));
                            if app.tools.hidden_ids.contains(&gid) {
                                ui.multiply_opacity(crate::tools::HIDDEN_OPACITY);
                            }
                            star(ui, &best, gid);
                            copy_date(app, ui, gid);
                            let size = card.g.size_bytes as f64 / (1u64 << 20) as f64;
                            let mut text = format!("{} · {} pages · {size:.1} MB", app.shown_title(&card.g), card.g.page_count);
                            if !mine.is_empty() {
                                text.push_str(&format!(" · yours: {mine}"));
                            }
                            // Room left for the site link after the title, when it has one.
                            let has_links = !pandeh_core::db::sources(&app.conn, gid).unwrap_or_default().is_empty();
                            // And for the site's "already uploaded".
                            let reposted = pandeh_core::dupes::already_uploaded(&app.conn, gid).unwrap_or(false);
                            let room = if has_links { 420.0 } else { 0.0 } + if reposted { 110.0 } else { 0.0 };
                            let title_w = if room > 0.0 { (ui.available_width() - room).max(200.0) } else { ui.available_width() };
                            let clicked = ui.scope(|ui| {
                                ui.set_max_width(title_w);
                                title_link(app, ui, gid, egui::RichText::new(text).small(), false)
                            }).inner;
                            if clicked {
                                show = Some(gid);
                            }
                            repost_note(app, ui, gid);
                            links_note(app, ui, gid, &g.ids);
                        });
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("Compare side by side").clicked() {
                            open = Some(i);
                        }
                        if !g.exact && ui.small_button("Not duplicates").on_hover_text("Q, on the row picked. Never group these again (Tools → Undo takes it back)").clicked() {
                            ignore = Some(g.ids.clone());
                        }
                        if ui.small_button("Group these").on_hover_text(format!("G, on the row picked. {}", crate::groups_ui::TOGETHER_TIP)).clicked() {
                            together = Some(vec![g.ids.clone()]);
                        }
                        if g.ids.len() > COPIES_LISTED {
                            ui.weak(format!("{} more: Compare side by side shows them all", g.ids.len() - COPIES_LISTED));
                        }
                    });
                });
                if resp.double_clicked() {
                    open = Some(i);
                }
            }
        });
        if let Some((act, list)) = menu {
            match act {
                MenuAct::Compare => open = groups.iter().position(|g| Some(&g.ids) == list.first()),
                MenuAct::KeepPreferred => app.keep_duplicates(&ctx, list, Keep::Preferred),
                MenuAct::KeepMost => app.keep_duplicates(&ctx, list, Keep::MostPages),
                MenuAct::HideButMost | MenuAct::HideButPreferred => {
                    let (mut others, mut kept, mut left) = (Vec::new(), Vec::new(), 0);
                    for ids in &list {
                        let best = if matches!(act, MenuAct::HideButMost) {
                            ids.iter().copied().max_by_key(|&g| app.card(g).map_or((0, 0), |c| (c.g.page_count, c.g.size_bytes)))
                        } else {
                            app.preferred_copy(ids).map(|b| b.0)
                        };
                        match best {
                            Some(best) => {
                                kept.push(best);
                                others.extend(ids.iter().copied().filter(|g| *g != best));
                            }
                            None => left += 1,
                        }
                    }
                    app.hide_ids(&ctx, kept, false);
                    app.hide_ids(&ctx, others, true);
                    if left > 0 {
                        app.status = Some(format!("{left} of {} groups left alone: nothing tells their copies apart.", list.len()));
                    }
                }
                MenuAct::Unhide => app.hide_ids(&ctx, list.iter().flatten().copied().collect(), false),
                MenuAct::NotRelated => {
                    app.not_duplicates(&ctx, list);
                }
                MenuAct::Select => {
                    let all: Vec<i64> = list.iter().flatten().copied().collect();
                    app.select_in_library(&all);
                }
                MenuAct::Carry | MenuAct::Chapter | MenuAct::HideOlder | MenuAct::Newest => {}
            }
            app.doubles.dupes_picked.clear();
        }
        if let Some(ids) = ignore {
            app.not_duplicates(&ctx, vec![ids]);
        }
        if let Some(sets) = together {
            app.group_galleries(&ctx, sets, None);
        }
        if let Some((ids, gid)) = keep {
            app.keep_duplicate(&ctx, &ids, gid);
        }
        if let Some((gid, on)) = hide {
            app.hide_ids(&ctx, vec![gid], on);
        }
        if let Some(gid) = show {
            app.show_in_library(gid);
        }
        if let Some(i) = open {
            app.open_compare(&ctx, i);
        }
    });
}

/// A gallery's title as a link: click to show it in the library.
pub(crate) fn title_link(
    app: &mut App,
    ui: &mut egui::Ui,
    gid: i64,
    text: egui::RichText,
    wrap: bool,
) -> bool {
    let Some(card) = app.card(gid) else {
        return false;
    };
    let label = egui::Label::new(text).sense(egui::Sense::click());
    let label = if wrap { label.wrap() } else { label.truncate() };
    let resp = ui
        .add(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{}\nClick to show it in the library",
            card.g.folder_name
        ));
    if resp.hovered() {
        ui.painter().hline(
            resp.rect.x_range(),
            resp.rect.max.y,
            egui::Stroke::new(1.0, ui.visuals().weak_text_color()),
        );
    }
    resp.clicked()
}

/// Newer versions: galleries downloaded again with more pages. A row is one newest copy with
/// every older copy it replaces.
fn versions(app: &mut App, ui: &mut egui::Ui) {
    if app
        .doubles
        .compare
        .as_ref()
        .is_some_and(|c| c.kind == Kind::Versions)
    {
        return compare(app, ui);
    }
    let ctx = ui.ctx().clone();
    egui::CentralPanel::default().show(ui, |ui| {
        let targets = app.targets();
        ui.horizontal(|ui| {
            if ui.add_enabled(!app.tools.busy, egui::Button::new("Find newer versions")).clicked() {
                app.find_dupes(&ctx, None);
            }
            if ui
                .add_enabled(!app.tools.busy && !targets.is_empty(), egui::Button::new(format!("Of the selection ({})", targets.len())))
                .on_hover_text("Newer versions of the galleries selected in the library")
                .clicked()
            {
                app.find_dupes(&ctx, Some(targets.clone()));
            }
            renamed_files_toggle(app, ui);
            auto_versions_toggle(app, ui);
            if app.tools.busy {
                crate::widgets::spinner(ui);
                ui.label(pandeh_core::log::running_apart()[0].last().map_or("Looking…".to_string(), |r| format!("{}…", r.1)));
            }
        });
        if app.tools.dupes.is_none() {
            return;
        }
        if let Some(n) = app.tools.dupes_scope {
            ui.weak(format!("Newer versions of {n} selected galleries."));
        }
        if app.tools.versions.is_empty() {
            ui.add_space(8.0);
            ui.label("No newer versions found.");
            return;
        }
        // Only the kind chosen; each pair keeps its place in the whole list (for comparing).
        ui.horizontal(|ui| {
            app.dupe_sort_bar(ui, false);
            ui.separator();
            ui.label("Show");
            let says = &app.doubles.versions_site;
            let site = |v: &pandeh_core::versions::Version| says.get(&(v.older, v.newer)).is_some_and(|s| s.agrees());
            let f = &mut app.doubles.versions_filter;
            egui::ComboBox::from_id_salt("versions-filter").selected_text(f.label()).show_ui(ui, |ui| {
                for k in VersionsFilter::ALL {
                    let n = app.tools.versions.iter().filter(|v| k.keeps(v, site(v))).count();
                    ui.selectable_value(f, k, format!("{} ({n})", k.label()));
                }
            });
        });
        let filter = app.doubles.versions_filter;
        let agrees = |app: &App, v: &pandeh_core::versions::Version| app.doubles.versions_site.get(&(v.older, v.newer)).is_some_and(|s| s.agrees());
        let rows = version_rows(
            app.tools
                .versions
                .iter()
                .enumerate()
                .map(|(i, v)| (i, v.clone(), agrees(app, v)))
                .filter(|(_, v, site)| filter.keeps(v, *site)),
        );
        if rows.is_empty() {
            ui.add_space(8.0);
            ui.label("None of this kind.");
            return;
        }
        ui.weak("Each newest copy holds (nearly) every page of the older ones listed with it, plus more: an ongoing work downloaded again. Keep this one moves what is yours on the other copies (listed after their titles) to the one kept, and puts the others in the delete queue (or forgets one that is already gone from disk).");
        ui.add_space(4.0);
        // Where each row (and each section's heading) is, as rows with more copies are taller.
        const HEAD_H: f32 = 34.0;
        let gap = ui.spacing().item_spacing.y;
        let line_h = ui.spacing().interact_size.y + gap;
        let mut heads: Vec<(Section, f32, usize)> = Vec::new();
        let mut tops: Vec<f32> = Vec::with_capacity(rows.len());
        let mut end = 0.0;
        let height = |r: &VersionRow| ROW_H + (r.pairs.len() - 1) as f32 * line_h;
        for r in &rows {
            match heads.last_mut().filter(|h| h.0 == r.section) {
                Some(h) => h.2 += r.pairs.len(),
                None => {
                    heads.push((r.section, end, r.pairs.len()));
                    end += HEAD_H + gap;
                }
            }
            tops.push(end);
            end += height(r) + gap;
        }
        let mut open: Option<usize> = None;
        let mut act: Option<(Vec<pandeh_core::versions::Version>, VersionAct)> = None;
        let mut newest: Option<Vec<pandeh_core::versions::Version>> = None;
        // The copy of a row to keep.
        let mut keep: Option<(Vec<pandeh_core::versions::Version>, i64)> = None;
        let mut show: Option<i64> = None;
        let mut hide: Option<(i64, bool)> = None;
        // ↑ ↓ pick a row, Enter compares its first pair. `versions_at` is a place in the whole list.
        let (up, down, enter) = list_keys(app, ui);
        let pair_at = |app: &App, i: usize| app.tools.versions.get(i).map(|v| (v.older, v.newer));
        let (row_before, at_before, pair_before) = app.doubles.versions_shown;
        // Another pair stands there now: the one picked was settled. Its row's place is kept.
        let settled = at_before == app.doubles.versions_at
            && pair_before.is_some()
            && pair_before != pair_at(app, at_before);
        let pos = rows
            .iter()
            .position(|r| !settled && r.pairs.contains(&app.doubles.versions_at))
            .unwrap_or(if settled { row_before } else { 0 });
        let (at, moved) = step(pos, rows.len(), up, down);
        if moved || !rows[at].pairs.contains(&app.doubles.versions_at) {
            app.doubles.versions_at = rows[at].pairs[0];
        }
        let picked_now = app.doubles.versions_at;
        app.doubles.versions_shown = (at, picked_now, pair_at(app, picked_now));
        if enter {
            open = Some(app.doubles.versions_at);
        }
        let w = ui.available_width();
        let pairs_of = |app: &App, r: &VersionRow| -> Vec<pandeh_core::versions::Version> { r.pairs.iter().map(|&i| app.tools.versions[i].clone()).collect() };
        let keys: Vec<(i64, bool)> = rows.iter().map(|r| row_key(&app.tools.versions[r.pairs[0]])).collect();
        app.doubles.versions_picked.retain(|k| keys.contains(k));
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.doubles.versions_picked.clear();
        }
        let d = &mut app.doubles;
        crate::widgets::pick_follows(&mut d.versions_picked, &mut d.versions_anchor, &keys[at], moved);
        // A number keeps that copy of the row, Q says they aren't versions of one gallery.
        // Chapters and what holds them are works of their own: 1 marks them so.
        match choice_key(app, ui, app.doubles.versions_picked.len()) {
            Some(Choice::Nth(n)) => {
                let these = pairs_of(app, &rows[at]);
                let copy = row_copies(&these).get(n - 1).map(|c| (c.0, c.2.is_some_and(|v| v.older_missing)));
                match copy {
                    _ if these[0].contained => act = (n == 1).then_some((these, VersionAct::Chapter)),
                    Some((_, true)) => app.status = Some(GONE.into()),
                    Some((gid, _)) => keep = Some((these, gid)),
                    None => {}
                }
            }
            Some(Choice::None) => act = Some((pairs_of(app, &rows[at]), VersionAct::Unrelated)),
            Some(Choice::Together) | None => {}
        }
        // With Ctrl, it hides that copy (or chapter, or what holds it), in the order listed.
        if let Some(n) = hide_key(app, ui, app.doubles.versions_picked.len()) {
            let these = pairs_of(app, &rows[at]);
            let copy = row_copies(&these).get(n - 1).map(|c| c.0);
            hide = copy.map(|gid| (gid, !app.tools.hidden_ids.contains(&gid)));
        }
        let mut menu: Option<(MenuAct, Vec<pandeh_core::versions::Version>)> = None;
        let mut area = egui::ScrollArea::vertical().id_salt("versions-list").auto_shrink([false, false]);
        if std::mem::take(&mut app.doubles.scroll_to) {
            let middle = (ui.available_height() - height(&rows[at])) / 2.0;
            area = area.vertical_scroll_offset((tops[at] - middle.max(0.0)).max(0.0));
        }
        area.show_viewport(ui, |ui, seen| {
            ui.set_height(end);
            let origin = ui.max_rect().min;
            let place = |top: f32, h: f32| egui::Rect::from_min_size(origin + egui::vec2(0.0, top), egui::vec2(w, h));
            let on_screen = |top: f32, h: f32| top + h >= seen.min.y && top <= seen.max.y;
            if moved {
                ui.scroll_to_rect(place(tops[at], height(&rows[at])), None);
            }
            for &(section, top, n) in heads.iter().filter(|h| on_screen(h.1, HEAD_H)) {
                let mut head = ui.new_child(egui::UiBuilder::new().max_rect(place(top, HEAD_H).shrink2(egui::vec2(4.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let (text, tip) = match section {
                    Section::Site => ("Versions on the site too", "The site bears these out: the copies are linked to versions of one gallery, or to the same one, or the newest copy's gallery replaced earlier versions there"),
                    Section::Pages => ("Matched by their pages alone", "The site says nothing of these, or has the copies as separate galleries: look before using the newer one"),
                    Section::Bigger => ("In a bigger gallery", "A gallery with another title and at least twice the pages holds these: chapters in a compilation, say"),
                };
                head.label(egui::RichText::new(format!("{text} ({n})")).strong().size(15.0)).on_hover_text(tip);
                if section == Section::Site {
                    let all: Vec<pandeh_core::versions::Version> = rows
                        .iter()
                        .filter(|r| r.section == Section::Site)
                        .flat_map(|r| pairs_of(app, r))
                        .filter(|v| !app.tools.hidden_ids.contains(&v.older) && !app.tools.hidden_ids.contains(&v.newer))
                        .collect();
                    let b = egui::Button::new(format!("Use the newer one for all{}", crate::widgets::count(all.len())));
                    if head
                        .add_enabled(!all.is_empty(), b)
                        .on_hover_text("For every row of this part: what is yours on the older copies moves to the newest, and the older ones go to the delete queue (nothing is deleted until you go through that). Tools → Undo takes each back.")
                        .clicked()
                    {
                        act = Some((all, VersionAct::Carry));
                    }
                }
            }
            for (i, row) in rows.iter().enumerate() {
                if !on_screen(tops[i], height(row)) {
                    continue;
                }
                let these = pairs_of(app, row);
                let (first, many) = (these[0].clone(), these.len() > 1);
                let rect = place(tops[i], height(row));
                let resp = ui.interact(rect, ui.scope_id().with(("versions", keys[i])), egui::Sense::click());
                let picked = &app.doubles.versions_picked;
                let lit = crate::widgets::row_lit(picked.len(), picked.contains(&keys[i]), i == at);
                crate::widgets::fill_row(ui, rect, lit, crate::widgets::row_hovered(ui, &resp));
                if (resp.clicked() || resp.secondary_clicked()) && i != at {
                    app.doubles.versions_at = row.pairs[0];
                }
                crate::widgets::pick_rows(ui, &resp, &mut app.doubles.versions_picked, &mut app.doubles.versions_anchor, &keys, i);
                if let Some(one) = crate::widgets::sole_pick(&app.doubles.versions_picked, &keys).filter(|one| resp.clicked() && *one != i) {
                    app.doubles.versions_at = rows[one].pairs[0];
                }
                resp.context_menu(|ui| {
                    let these: Vec<pandeh_core::versions::Version> = rows.iter().zip(&keys).filter(|(_, k)| app.doubles.versions_picked.contains(k)).flat_map(|(r, _)| pairs_of(app, r)).collect();
                    let n = |k: usize| if k > 1 { format!(" ({k})") } else { String::new() };
                    if these.len() == 1 && ui.button("Compare side by side").clicked() {
                        menu = Some((MenuAct::Compare, these.clone()));
                        ui.close();
                    }
                    let newer: Vec<pandeh_core::versions::Version> = these.iter().filter(|v| !v.contained).cloned().collect();
                    // One row at a time: each opens in the browser.
                    let one = newer.first().filter(|f| newer.iter().all(|v| v.newer == f.newer));
                    if one.and_then(|f| app.doubles.versions_newest.get(&f.newer)).is_some_and(|url| ui.button(NEWEST).on_hover_text(newest_tip(newer.len() + 1, url)).clicked()) {
                        menu = Some((MenuAct::Newest, newer.clone()));
                        ui.close();
                    }
                    let chapters: Vec<pandeh_core::versions::Version> = these.iter().filter(|v| v.contained).cloned().collect();
                    if !newer.is_empty() && ui.button(format!("Use the newer one{}", n(newer.len()))).on_hover_text("Moves what is yours to the newest copy; the older ones go to the delete queue (Tools → Undo takes it back)").clicked() {
                        menu = Some((MenuAct::Carry, newer.clone()));
                        ui.close();
                    }
                    if !chapters.is_empty() && ui.button(format!("Mark as chapter{}", n(chapters.len()))).on_hover_text("Tags the smaller one internal:in a compilation; nothing is moved or deleted (Tools → Undo takes it back)").clicked() {
                        menu = Some((MenuAct::Chapter, chapters.clone()));
                        ui.close();
                    }
                    let is_hidden = |id: &i64| app.tools.hidden_ids.contains(id);
                    let to_hide = these.iter().filter(|v| !is_hidden(&v.older)).count();
                    if to_hide > 0 {
                        let label = if these.iter().all(|v| v.contained) { "Hide the chapter" } else { "Hide the older one" };
                        if ui.button(format!("{label}{}", n(to_hide))).on_hover_text(HIDE_TIP).clicked() {
                            menu = Some((MenuAct::HideOlder, these.clone()));
                            ui.close();
                        }
                    }
                    let any_hidden = these.iter().filter(|v| is_hidden(&v.older) || is_hidden(&v.newer)).count();
                    if any_hidden > 0 && ui.button(format!("Unhide both copies{}", n(any_hidden))).clicked() {
                        menu = Some((MenuAct::Unhide, these.clone()));
                        ui.close();
                    }
                    if ui.button(format!("Not related{}", n(these.len()))).on_hover_text("Never pair these again (Tools → Undo takes it back)").clicked() {
                        menu = Some((MenuAct::NotRelated, these.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(format!("Select {} copies in the library{}", if these.len() > 1 { "all the" } else { "both" }, n(these.len()))).clicked() {
                        menu = Some((MenuAct::Select, these.clone()));
                        ui.close();
                    }
                });
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(4.0)).layout(egui::Layout::left_to_right(egui::Align::Center)));
                // Text that can be selected would take the row's clicks (picking, the right-click menu).
                child.style_mut().interaction.selectable_labels = false;
                child.visuals_mut().weak_text_color = Some(crate::widgets::weak_on(ui.visuals(), lit));
                let copies = row_copies(&these);
                for c in copies.iter().take(2) {
                    list_cover(app, &mut child, c.0);
                }
                child.add_space(8.0);
                child.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    let says = |app: &App, v: &pandeh_core::versions::Version| app.doubles.versions_site.get(&(v.older, v.newer)).copied();
                    ui.horizontal(|ui| {
                        ui.strong(version_heading(&first));
                        if many {
                            let what = if first.contained { "chapters in a" } else { "older copies of a" };
                            ui.weak(format!("{} {what} {}-page gallery", these.len(), first.newer_pages));
                        } else {
                            ui.weak(version_text(&first));
                            site_note(ui, says(app, &first));
                        }
                    });
                    let (small, big) = match (first.contained, many) {
                        (true, _) => ("Chapter", "Bigger"),
                        (false, true) => ("Older", "Newest"),
                        (false, false) => ("Older", "Newer"),
                    };
                    let unrelated = if first.contained { "Not related" } else { "Not versions" };
                    // As in Duplicate galleries: its number, Keep, Hide, its date and title.
                    for (n, &(gid, pages, pair)) in copies.iter().enumerate() {
                        let Some(card) = app.card(gid) else { continue };
                        let mine = app.user_data_text(gid);
                        let n = n + 1;
                        ui.horizontal(|ui| {
                            if !first.contained {
                                ui.strong(format!("{n}.")).on_hover_text(format!("{n} keeps this copy, on the row picked (↑ ↓)"));
                                let gone = pair.is_some_and(|v| v.older_missing);
                                if ui
                                    .add_enabled(!gone, egui::Button::new("Keep this one").small())
                                    .on_hover_text(keep_version_tip(pair.is_none()))
                                    .on_disabled_hover_text(GONE)
                                    .clicked()
                                {
                                    keep = Some((these.clone(), gid));
                                }
                            }
                            hide = hide.or(hide_button(app, ui, gid, Some(n)));
                            // Each older copy's own buttons when there are several, and as much
                            // room beside the newest, so the titles start together.
                            if let Some(v) = pair.filter(|_| many) {
                                if ui.small_button("Compare side by side").clicked() {
                                    open = app.tools.versions.iter().position(|x| x == v);
                                }
                                let tip = if v.contained { "Never pair these two again (Tools → Undo takes it back)" } else { "Never pair this one with the newest again (Tools → Undo takes it back)" };
                                if ui.small_button(unrelated).on_hover_text(tip).clicked() {
                                    act = Some((vec![v.clone()], VersionAct::Unrelated));
                                }
                            } else if many {
                                let w = button_w(ui, "Compare side by side") + button_w(ui, unrelated) + ui.spacing().item_spacing.x;
                                ui.allocate_exact_size(egui::vec2(w, 1.0), egui::Sense::hover());
                            }
                            // The same width whatever the word, for the same reason.
                            fixed(ui, WHICH_W, egui::RichText::new(if pair.is_some() { small } else { big }).small().weak());
                            copy_date(app, ui, gid);
                            if app.tools.hidden_ids.contains(&gid) {
                                ui.multiply_opacity(crate::tools::HIDDEN_OPACITY);
                            }
                            let mut text = format!("{} · {pages} pages", app.shown_title(&card.g));
                            if let Some(v) = pair.filter(|v| many && v.shared < v.older_pages) {
                                text.push_str(&format!(", {} of them in the {}", v.shared, if v.contained { "bigger one" } else { "newest" }));
                            }
                            if pair.is_some_and(|v| many && v.older_missing) {
                                text.push_str(" · no longer on disk");
                            }
                            if !mine.is_empty() {
                                text.push_str(&format!(" · yours: {mine}"));
                            }
                            let word = pair.filter(|_| many).and_then(|v| says(app, v));
                            let has_links = !pandeh_core::db::sources(&app.conn, gid).unwrap_or_default().is_empty();
                            let room = if has_links { 420.0 } else { 0.0 } + if word.is_some() { 260.0 } else { 0.0 };
                            let title_w = if room > 0.0 { (ui.available_width() - room).max(200.0) } else { ui.available_width() };
                            let clicked = ui.scope(|ui| {
                                ui.set_max_width(title_w);
                                title_link(app, ui, gid, egui::RichText::new(text).small(), false)
                            }).inner;
                            if clicked {
                                show = Some(gid);
                            }
                            site_note(ui, word);
                            let all: Vec<i64> = these.iter().map(|v| v.older).chain([first.newer]).collect();
                            links_note(app, ui, gid, &all);
                        });
                    }
                    ui.horizontal(|ui| {
                        if !first.contained
                            && app.doubles.versions_newest.get(&first.newer).is_some_and(|url| {
                                ui.small_button(NEWEST).on_hover_text(newest_tip(these.len() + 1, url)).clicked()
                            })
                        {
                            newest = Some(these.clone());
                        }
                        if many {
                            let k = these.len();
                            if first.contained && ui.small_button(format!("Mark as chapter ({k})")).on_hover_text("1. Tags the smaller ones internal:in a compilation and takes them off the list; nothing is moved or deleted (Tools → Undo takes each back)").clicked() {
                                act = Some((these.clone(), VersionAct::Chapter));
                            }
                            return;
                        }
                        if ui.small_button("Compare side by side").clicked() {
                            open = Some(row.pairs[0]);
                        }
                        if let Some(a) = version_buttons(ui, &first, true) {
                            act = Some((vec![first.clone()], a));
                        }
                    });
                });
                if resp.double_clicked() {
                    open = Some(row.pairs[0]);
                }
            }
        });
        if let Some((what, these)) = menu {
            match what {
                MenuAct::Compare => open = these.first().and_then(|v| app.tools.versions.iter().position(|x| x == v)),
                MenuAct::Carry | MenuAct::Chapter | MenuAct::NotRelated => {
                    let a = match what {
                        MenuAct::Carry => VersionAct::Carry,
                        MenuAct::Chapter => VersionAct::Chapter,
                        _ => VersionAct::Unrelated,
                    };
                    act = Some((these, a));
                }
                MenuAct::Select => {
                    let mut all: Vec<i64> = these.iter().flat_map(|v| [v.older, v.newer]).collect();
                    all.sort_unstable();
                    all.dedup();
                    app.select_in_library(&all);
                }
                MenuAct::HideOlder => app.hide_ids(&ctx, these.iter().map(|v| v.older).collect(), true),
                MenuAct::Unhide => app.hide_ids(&ctx, these.iter().flat_map(|v| [v.older, v.newer]).collect(), false),
                MenuAct::Newest => newest = Some(these),
                MenuAct::KeepMost | MenuAct::KeepPreferred | MenuAct::HideButMost | MenuAct::HideButPreferred => {}
            }
            app.doubles.versions_picked.clear();
        }
        // First, as what follows takes pairs off the list.
        if let Some(i) = open {
            app.open_version(&ctx, i);
        }
        if let Some((pairs, a)) = act {
            app.version_acts(&ctx, pairs, a, false);
        }
        if let Some((pairs, gid)) = keep {
            app.keep_version(&ctx, pairs, gid);
        }
        if let Some(pairs) = newest {
            app.get_newest_for(&ctx, &pairs);
        }
        if let Some((gid, on)) = hide {
            app.hide_ids(&ctx, vec![gid], on);
        }
        if let Some(gid) = show {
            app.show_in_library(gid);
        }
    });
}

/// A page pictured only in some of the galleries compared.
const NEW: Color32 = Color32::from_rgb(120, 170, 255);

/// Galleries side by side, their pages row by row: a group of duplicates, or an older copy
/// and its newer version (pages lined up by file name, the new ones marked).
fn compare(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    // Page sizes still unknown: read the pages again now and then, as thumbnails teach them.
    if let Some(c) = app.doubles.compare.as_mut() {
        if c.read_at.elapsed() > std::time::Duration::from_secs(2)
            && c.sides
                .iter()
                .any(|(_, p)| p.iter().any(|p| p.width.is_none()))
        {
            for (gid, pages) in c.sides.iter_mut() {
                let fresh = pandeh_core::query::pages(&app.conn, *gid).unwrap_or_default();
                // The same pages, sizes learned: the rows still point at them.
                if fresh.len() == pages.len() {
                    *pages = fresh;
                }
            }
            c.read_at = std::time::Instant::now();
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(2));
    }
    let listed = app.compared_at();
    if let (Some(at), Some(c)) = (listed, app.doubles.compare.as_mut()) {
        c.group = at;
        match c.kind {
            Kind::Dupes => app.doubles.dupes_at = at,
            Kind::Versions => app.doubles.versions_at = at,
        }
    }
    let Some(c) = app.doubles.compare.as_ref() else {
        return;
    };
    let (kind, index, sides, rows, data, to_check, older) = (
        c.kind,
        c.group,
        c.sides.clone(),
        c.rows.clone(),
        c.data.clone(),
        c.to_check,
        c.older,
    );
    let files = c.files.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let count = match kind {
        Kind::Dupes => app.tools.dupes.as_ref().map_or(0, |d| d.len()),
        Kind::Versions => app.tools.versions.len(),
    };
    if index >= count {
        app.close_compare();
        return;
    }
    // No longer in the list: the one after it stands in its place.
    let next = index + listed.is_some() as usize;
    // A chapter held by a bigger gallery rather than a newer version: worded so.
    let contained =
        kind == Kind::Versions && listed.is_some_and(|i| app.tools.versions[i].contained);
    let mut go: Option<Option<usize>> = None;
    let mut mark: Option<i64> = None;
    let mut show: Option<i64> = None;
    let mut act: Option<(pandeh_core::versions::Version, VersionAct)> = None;
    // A copy of a duplicate group to keep (the others' data moves to it, they are queued).
    let mut keep: Option<i64> = None;
    let mut hide: Option<(i64, bool)> = None;
    // They aren't duplicates of each other.
    let mut none = false;
    // They are, but to be kept: one gallery group.
    let mut together = false;
    // ← → the previous and next in the list, Esc back to it (when nothing is being typed).
    if !app.org.typing && !app.tools.open && !app.tools.settings_open {
        let (left, right, esc) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if left && index > 0 {
            go = Some(Some(index - 1));
        } else if right && next < count {
            go = Some(Some(next));
        } else if esc {
            go = Some(None);
        }
        // As in the lists: a number keeps that copy (or 1 marks the chapter), Q for neither.
        // With Ctrl, the number hides that copy.
        let nth = |n: usize| sides.iter().take(4).nth(n - 1).map(|s| s.0);
        if let Some(gid) = ui.input(crate::keys::hide_choice).and_then(nth) {
            hide = Some((gid, !app.tools.hidden_ids.contains(&gid)));
        }
        let choice = ui.input(crate::keys::choice);
        match (kind, choice) {
            (_, Some(Choice::Nth(n))) if !contained => {
                keep = nth(n);
            }
            (Kind::Dupes, Some(Choice::None)) => none = true,
            (Kind::Dupes, Some(Choice::Together)) => together = true,
            (Kind::Versions, Some(c)) => {
                let what = match c {
                    Choice::Nth(1) => Some(VersionAct::Chapter),
                    Choice::Nth(_) | Choice::Together => None,
                    Choice::None => Some(VersionAct::Unrelated),
                };
                act = listed.map(|i| app.tools.versions[i].clone()).zip(what);
            }
            _ => {}
        }
    }
    egui::CentralPanel::default().show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button("Back to the list").clicked() {
                go = Some(None);
            }
            if ui.add_enabled(index > 0, egui::Button::new("◀ Previous")).clicked() {
                go = Some(Some(index - 1));
            }
            ui.label(format!("{} of {count}", index + 1));
            if ui.add_enabled(next < count, egui::Button::new("Next ▶")).clicked() {
                go = Some(Some(next));
            }
            ui.separator();
            match kind {
                Kind::Dupes => {
                    let Some(group) = app.tools.dupes.as_ref().and_then(|d| d.get(listed?)).cloned() else { return };
                    ui.strong(if group.exact { "Same names and sizes" } else { "Look-alike" });
                    ui.weak(reasons_text(&group));
                    if none && group.exact {
                        app.status = Some(SAME_FILES.into());
                    }
                    if !group.exact && (ui.button("Not duplicates").on_hover_text("Q. Never group these again (Tools → Undo takes it back)").clicked() || none) {
                        app.not_duplicates(&ctx, vec![group.ids.clone()]);
                        let left = app.tools.dupes.as_ref().map_or(0, |d| d.len());
                        go = Some((left > 0).then(|| index.min(left - 1)));
                    }
                    if ui.button("Group these").on_hover_text(format!("G. {}", crate::groups_ui::TOGETHER_TIP)).clicked() || together {
                        app.group_galleries(&ctx, vec![group.ids.clone()], None);
                        let left = app.tools.dupes.as_ref().map_or(0, |d| d.len());
                        go = Some((left > 0).then(|| index.min(left - 1)));
                    }
                }
                Kind::Versions => {
                    let Some(v) = listed.and_then(|i| app.tools.versions.get(i)).cloned() else { return };
                    ui.strong(version_heading(&v));
                    ui.weak(version_text(&v));
                    if !v.contained
                        && app.doubles.versions_newest.get(&v.newer).is_some_and(|url| {
                            ui.button(NEWEST).on_hover_text(newest_tip(2, url)).clicked()
                        })
                    {
                        app.get_newest_for(&ctx, std::slice::from_ref(&v));
                    }
                    if let Some(a) = version_buttons(ui, &v, false) {
                        act = Some((v, a));
                    }
                }
            }
        });
        // What the files say, read byte for byte, and how big to draw the pages.
        let n = sides.len().clamp(1, 4);
        let shown: Vec<(i64, Vec<PageRow>)> = sides.iter().take(n).cloned().collect();
        let verdicts: Vec<RowFiles> = rows.iter().map(|r| row_files(&files, &shown, r)).collect();
        let in_all = rows.iter().filter(|r| r.iter().all(Option::is_some)).count();
        let same = verdicts.iter().filter(|v| **v == RowFiles::Identical).count();
        let differ = verdicts.iter().filter(|v| **v == RowFiles::Different).count();
        ui.horizontal(|ui| {
            if files.len() < to_check {
                crate::widgets::spinner(ui);
                ui.label(format!("Reading the files: {} of {to_check}", files.len()));
            } else {
                let common = if kind == Kind::Versions { " in common" } else { "" };
                let mut text = if in_all > 0 && same == in_all {
                    format!("Every page{common} is the identical file ({same} of {in_all}), byte for byte")
                } else {
                    format!("{same} of {in_all} pages{common} are the identical file, {differ} differ")
                };
                match kind {
                    Kind::Versions => {
                        let new = rows.iter().filter(|r| r.get(older).is_some_and(|x| x.is_none())).count();
                        let gone = rows.iter().filter(|r| r.get(1 - older).is_some_and(|x| x.is_none())).count();
                        text += &if contained { format!("; {new} only in the bigger gallery") } else { format!("; {new} new in the newer copy") };
                        if gone > 0 {
                            text += &format!(", {gone} not in it");
                        }
                    }
                    Kind::Dupes if in_all < rows.len() => text += &format!("; {} only in some of them", rows.len() - in_all),
                    Kind::Dupes => {}
                }
                let unreadable = files.values().filter(|h| h.is_none()).count();
                if unreadable > 0 {
                    text += &format!(", {unreadable} could not be read");
                }
                let resp = if in_all > 0 && same == in_all { ui.colored_label(SAME, text) } else { ui.label(text) };
                resp.on_hover_text("Different files can still be the same picture (saved again, resized, another format): compare them by eye");
            }
            ui.separator();
            ui.label("Page size side by side");
            page_size_slider(app, ui);
            full_res_toggle(app, ui);
        });
        ui.add_space(4.0);
        let gap = 8.0;
        let col_w = ((ui.available_width() - gap * (n as f32 - 1.0)) / n as f32).max(120.0);
        // Each gallery's name, size, what of yours is on it, and buttons.
        ui.horizontal_top(|ui| {
            for (side, (gid, pages)) in shown.iter().enumerate() {
                ui.allocate_ui_with_layout(egui::vec2(col_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(col_w);
                    let Some(card) = app.card(*gid) else { return };
                    if kind == Kind::Versions {
                        let n = side + 1;
                        match (side == older, contained) {
                            (true, true) => ui.weak("Chapter"),
                            (false, true) => ui.weak("Bigger gallery"),
                            (true, false) => ui.weak(format!("Copy {n} · older")).on_hover_text(format!("{n} keeps this copy")),
                            (false, false) => ui.weak(format!("Copy {n} · newer")).on_hover_text(format!("{n} keeps this copy")),
                        };
                    }
                    if kind == Kind::Dupes {
                        let n = side + 1;
                        ui.weak(format!("Copy {n}")).on_hover_text(format!("{n} keeps this copy"));
                    }
                    if title_link(app, ui, *gid, egui::RichText::new(app.shown_title(&card.g)).strong(), true) {
                        show = Some(*gid);
                    }
                    let size = card.g.size_bytes as f64 / (1u64 << 20) as f64;
                    let twice = pandeh_core::dupes::saved_twice(&card.g.folder_name).is_some();
                    ui.label(format!("{} pages · {size:.1} MB{}", pages.len(), if twice { " · saved twice?" } else { "" }));
                    // When it came in, and the span of its files' dates.
                    let added = pandeh_core::log::stamp(card.g.added_at);
                    let (oldest, newest) = (pages.iter().map(|p| p.mtime).min(), pages.iter().map(|p| p.mtime).max());
                    let file_dates = match (oldest, newest) {
                        (Some(a), Some(b)) if crate::doubles_ui::file_time(a) == crate::doubles_ui::file_time(b) => format!(" · files {}", crate::doubles_ui::file_time(a)),
                        (Some(a), Some(b)) => format!(" · files {} to {}", crate::doubles_ui::file_time(a), crate::doubles_ui::file_time(b)),
                        _ => String::new(),
                    };
                    ui.weak(format!("Added {}{file_dates}", added.get(..16).unwrap_or(&added)));
                    match data.get(side).filter(|d| !d.is_empty()) {
                        Some(d) => ui.add(egui::Label::new(format!("Yours: {d}")).wrap()),
                        None => ui.weak("Nothing of yours on it"),
                    }
                    .on_hover_text("Rating, favorite, tags you added, collections, site links, reading place and an edited title: what Keep this one moves");
                    let all: Vec<i64> = shown.iter().map(|s| s.0).collect();
                    ui.horizontal_wrapped(|ui| {
                        if kind == Kind::Dupes {
                            repost_note(app, ui, *gid);
                        }
                        links_note(app, ui, *gid, &all);
                    });
                    if let Some(path) = app.gallery_path(*gid) {
                        ui.add(egui::Label::new(egui::RichText::new(path.display().to_string()).weak().small()).wrap());
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("Read").clicked() {
                            app.read_gallery(*gid);
                        }
                        if ui.small_button("Open folder").clicked() {
                            app.open_folder(*gid);
                        }
                        let queued = app.tools.queued_ids.contains(gid);
                        let tip = match kind {
                            Kind::Dupes => "Moves what is yours on the other copies to this one; they go to the delete queue (Tools → Undo takes it back)",
                            Kind::Versions => keep_version_tip(side != older),
                        };
                        if !contained && ui.small_button("Keep this one").on_hover_text(tip).clicked() {
                            keep = Some(*gid);
                        }
                        hide = hide.or(hide_button(app, ui, *gid, Some(side + 1)));
                        if ui.small_button(if queued { "Unmark" } else { "Mark for deletion" }).on_hover_text("Adds it to the delete queue (Tools → Delete queue); nothing is removed until you confirm there").clicked() {
                            mark = Some(*gid);
                        }
                    });
                });
                ui.add_space(gap);
            }
        });
        if sides.len() > 4 {
            ui.weak(format!("Showing the first 4 of {} galleries.", sides.len()));
        }
        ui.separator();
        // Pages, row by row: as tall as Page size, or the column and window allow.
        let thumb_h = app.doubles.compare_h.unwrap_or(360.0).min(col_w * 2.0).min((ui.available_height() - 50.0).max(120.0));
        let row_h = thumb_h + 32.0;
        let full_res = app.doubles.full_res == Some(true);
        let mut on_screen: Vec<(i64, i64)> = Vec::new();
        // A place of its own for each comparison: the lists don't move with it, and the next
        // one starts at its top.
        let place = ("compare", sides.iter().map(|s| s.0).collect::<Vec<_>>());
        egui::ScrollArea::vertical().id_salt(place).auto_shrink([false, false]).show_rows(ui, row_h, rows.len(), |ui, range| {
            for row in range {
                ui.horizontal_top(|ui| {
                    for (side, (gid, pages)) in shown.iter().enumerate() {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(col_w, row_h), egui::Sense::hover());
                        let thumb = egui::Rect::from_min_size(rect.min, egui::vec2(col_w, thumb_h));
                        let at = rows[row].get(side).copied().flatten();
                        match at.and_then(|i| pages.get(i)) {
                            Some(page) => {
                                let full = if full_res { app.full_page(&ctx, *gid, page) } else { None };
                                match full {
                                    Some(tex) => {
                                        let size = tex.size_vec2();
                                        let scale = (thumb.width() / size.x).min(thumb.height() / size.y);
                                        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                                        ui.painter().image(tex.id(), egui::Rect::from_center_size(thumb.center(), size * scale), uv, Color32::WHITE);
                                    }
                                    None => page_thumb(app, ui.painter(), thumb, *gid, page, row as u32),
                                }
                                on_screen.push((*gid, page.idx));
                                // Same file in every gallery, or not, or only here: a mark in the corner.
                                let alone = rows[row].iter().any(Option::is_none);
                                let (tag, color) = match verdicts[row] {
                                    RowFiles::Identical => ("identical file", SAME),
                                    RowFiles::Different => ("different file", crate::lookup_ui::WARN),
                                    RowFiles::Unknown if alone && kind == Kind::Versions && side != older => (if contained { "not in the chapter" } else { "new page" }, NEW),
                                    RowFiles::Unknown if alone && kind == Kind::Versions => (if contained { "not in the bigger gallery" } else { "not in the newer copy" }, crate::lookup_ui::WARN),
                                    RowFiles::Unknown => ("", Color32::TRANSPARENT),
                                };
                                if !tag.is_empty() {
                                    let galley = ui.painter().layout_no_wrap(tag.to_string(), crate::widgets::font(11.0), color);
                                    let bg = egui::Rect::from_min_size(thumb.left_top() + egui::vec2(4.0, 4.0), galley.size() + egui::vec2(8.0, 4.0));
                                    ui.painter().rect_filled(bg, 3.0, Color32::from_black_alpha(190));
                                    ui.painter().galley(bg.min + egui::vec2(4.0, 2.0), galley, color);
                                }
                                let label = format!("{} · {}", page.idx + 1, page.filename);
                                // Its resolution (once known), size and date, to tell copies apart.
                                let res = match (page.width, page.height) {
                                    (Some(w), Some(h)) => format!("{w}×{h}"),
                                    _ => "…×…".to_string(),
                                };
                                let info = format!("{res} · {} · {}", crate::doubles_ui::size_text(page.size_bytes), crate::doubles_ui::file_time(page.mtime));
                                let clip = egui::Rect::from_min_size(egui::pos2(rect.min.x, thumb.max.y), egui::vec2(col_w, 32.0));
                                let p = ui.painter().with_clip_rect(clip);
                                p.text(egui::pos2(rect.min.x + 2.0, thumb.max.y + 9.0), egui::Align2::LEFT_CENTER, label, crate::widgets::font(11.0), ui.visuals().weak_text_color());
                                p.text(egui::pos2(rect.min.x + 2.0, thumb.max.y + 23.0), egui::Align2::LEFT_CENTER, info, crate::widgets::font(11.0), ui.visuals().text_color());
                            }
                            None => {
                                let text = match kind {
                                    Kind::Versions if side == older && contained => "only in the bigger gallery",
                                    Kind::Versions if side == older => "new in the newer copy",
                                    Kind::Versions if contained => "not in the bigger gallery",
                                    Kind::Versions => "not in the newer copy",
                                    Kind::Dupes => "no page",
                                };
                                ui.painter().rect_stroke(thumb.shrink(8.0), 4.0, egui::Stroke::new(1.0, ui.visuals().weak_text_color().gamma_multiply(0.4)), egui::StrokeKind::Inside);
                                ui.painter().text(thumb.center(), egui::Align2::CENTER_CENTER, text, crate::widgets::font(12.0), ui.visuals().weak_text_color());
                            }
                        }
                        ui.add_space(gap);
                    }
                });
            }
        });
        // Full-size pages are kept only while on screen.
        app.drop_full_pages(if full_res { &on_screen } else { &[] });
    });
    if let Some(gid) = mark {
        app.mark_ids(&ctx, vec![gid]);
    }
    if let Some(gid) = show {
        app.show_in_library(gid);
    }
    if let Some((v, a)) = act {
        app.version_acts(&ctx, vec![v], a, false);
        // The pair is off the list: on to the one that took its place, or back to the list.
        let left = app.tools.versions.len();
        go = Some((left > 0).then(|| index.min(left - 1)));
    }
    if let Some((gid, on)) = hide {
        app.hide_ids(&ctx, vec![gid], on);
        if on && !app.tools.dupes_show_hidden {
            // Out of the list: the group with the copies left, the one that took its place, or back.
            app.drop_queued_from_dupes();
            let left = if kind == Kind::Dupes {
                app.tools.dupes.as_ref().map_or(0, |d| d.len())
            } else {
                app.tools.versions.len()
            };
            go = Some((left > 0).then(|| index.min(left - 1)));
        }
    }
    let keep = keep.map(|gid| (gid, listed.filter(|_| kind == Kind::Versions)));
    if let Some((gid, Some(at))) = keep {
        app.keep_version(&ctx, vec![app.tools.versions[at].clone()], gid);
        let left = app.tools.versions.len();
        go = Some((left > 0).then(|| index.min(left - 1)));
    } else if let Some((gid, None)) = keep.filter(|_| kind == Kind::Dupes) {
        let ids: Vec<i64> = sides.iter().map(|s| s.0).collect();
        app.keep_duplicate(&ctx, &ids, gid);
        // The group is settled (its other copies are queued): on to the next, or back to the list.
        app.drop_queued_from_dupes();
        let left = app.tools.dupes.as_ref().map_or(0, |d| d.len());
        go = Some((left > 0).then(|| index.min(left - 1)));
    }
    match go {
        Some(Some(i)) => match kind {
            Kind::Dupes => app.open_compare(&ctx, i),
            Kind::Versions => app.open_version(&ctx, i),
        },
        Some(None) => app.close_compare(),
        None => {}
    }
}

/// One page's thumbnail fitted into `rect`, asked for when not made yet.
pub(crate) fn page_thumb(
    app: &mut App,
    painter: &egui::Painter,
    rect: egui::Rect,
    gid: i64,
    page: &PageRow,
    order: u32,
) {
    let id = (gid, page.idx);
    match app.tex.get(&id, app.frame) {
        Some((tex, size)) => {
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            painter.image(
                tex,
                egui::Rect::from_center_size(rect.center(), size * scale),
                uv,
                Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(rect, 3.0, Color32::from_gray(28));
            if app.failed.contains(&id) {
                return;
            }
            let Some(card) = app.card(gid) else { return };
            let Some(root) = app.roots.get(&card.g.root_id) else {
                return;
            };
            app.thumbs.request(ThumbRequest {
                id,
                fingerprint: card.g.fingerprint.clone(),
                size: page.size_bytes,
                mtime: page.mtime,
                source: pandeh_core::io::PageSource::new(
                    std::path::Path::new(&root.path),
                    &card.g.path,
                    card.g.kind,
                    &page.filename,
                ),
                order,
            });
        }
    }
}
impl App {
    /// "Keep this one" on a group of duplicates: what is yours on each of the others (rating,
    /// favorite, tags, collections, links, reading place) moves to `keep`, as Use the newer one
    /// does for a version pair, and the others go to the delete queue (or are forgotten when
    /// already gone from disk). Each move is kept for Tools → Undo.
    pub(crate) fn keep_duplicate(&mut self, ctx: &egui::Context, ids: &[i64], keep: i64) {
        self.keep_duplicates(ctx, vec![ids.to_vec()], Keep::This(keep));
    }

    /// `keep_duplicate` for many groups, the copy kept chosen in each by the same rule.
    fn keep_duplicates(&mut self, ctx: &egui::Context, groups: Vec<Vec<i64>>, keep: Keep) {
        let (n, prefer) = (groups.len(), self.prefer().clone());
        self.job(
            ctx,
            format!("Keeping one copy in {n} groups"),
            groups.iter().map(Vec::len).sum(),
            move |conn| {
                let mut kept = pandeh_core::dupes::Kept::default();
                let steps = pandeh_core::db::in_steps(conn, &groups, |c, ids| {
                    let best = match keep {
                        Keep::This(id) => Some(id),
                        Keep::Preferred => {
                            let facts = pandeh_core::dupes::copy_facts(c, ids)?;
                            pandeh_core::dupes::preferred(&facts, &prefer).map(|b| b.0)
                        }
                        Keep::MostPages => pandeh_core::dupes::most_pages(c, ids)?,
                    };
                    kept.keep(c, ids, best)
                });
                (kept, steps)
            },
            move |app, ctx, (kept, steps)| {
                app.kept(ctx, &kept);
                app.status = Some(match trouble(steps) {
                    Some(e) => format!("Could not move everything to the copies kept: {e}"),
                    None => kept_text(&kept, n),
                });
            },
        );
    }

    /// After copies were kept: the lists, and everything read about them.
    pub(crate) fn kept(&mut self, ctx: &egui::Context, kept: &pandeh_core::dupes::Kept) {
        self.groups_settled(&kept.settled);
        for id in kept.settled.iter().flat_map(|s| &s.0) {
            self.cards.remove(id);
            self.tags_changed(*id);
        }
        self.doubles.data_text.clear();
        self.data_changed(ctx);
    }

    /// A gallery's markers in the library: the site's newer version, then what each of the
    /// Dupe Checker's three lists says about it (Newer versions, Duplicate galleries,
    /// Doubled pages).
    pub fn marks(&mut self, card: &pandeh_core::query::Card) -> Vec<crate::organize::Mark> {
        use crate::organize::Mark;
        use std::hash::{Hash, Hasher};
        if self.tools.dupe_marks.0 != self.frame.max(1) {
            // Galleries marked for deletion (from anywhere) count for nothing here, even
            // while the Dupe Checker is closed.
            self.drop_queued_from_dupes();
            // What the markers come from, looked at once a frame and rebuilt when it changed.
            // Hidden galleries (listed with Show hidden) are settled: they mark nothing.
            let hidden = &self.tools.hidden_ids;
            let seen = |g: &pandeh_core::dupes::Group| -> Vec<i64> {
                let ids: Vec<i64> = g
                    .ids
                    .iter()
                    .copied()
                    .filter(|id| !hidden.contains(id))
                    .collect();
                if ids.len() > 1 {
                    ids
                } else {
                    Vec::new()
                }
            };
            let pair_seen = |v: &&pandeh_core::versions::Version| {
                !hidden.contains(&v.older) && !hidden.contains(&v.newer)
            };
            let mut h = std::collections::hash_map::DefaultHasher::new();
            if let Some(groups) = &self.tools.dupes {
                groups.iter().for_each(|g| seen(g).hash(&mut h));
            }
            self.tools
                .versions
                .iter()
                .filter(pair_seen)
                .for_each(|v| (v.older, v.newer, v.contained).hash(&mut h));
            let doubled = |r: &&pandeh_core::doubles::Doubled| {
                !hidden.contains(&r.gallery_id)
                    && r.merged
                    && r.checked != pandeh_core::doubles::Checked::Size
            };
            if let Some(rows) = &self.doubles.rows {
                rows.iter()
                    .filter(doubled)
                    .for_each(|r| r.gallery_id.hash(&mut h));
            }
            let key = h.finish();
            if key != self.tools.dupe_marks.1 || self.tools.dupe_marks.0 == 0 {
                let mut map: std::collections::HashMap<i64, Vec<Mark>> =
                    std::collections::HashMap::new();
                let mut add = |gid: i64, m: Mark| {
                    let v = map.entry(gid).or_default();
                    if !v.contains(&m) {
                        v.push(m);
                    }
                };
                for v in self.tools.versions.iter().filter(pair_seen) {
                    if v.contained {
                        add(v.older, Mark::InBigger);
                        add(v.newer, Mark::HoldsChapter);
                    } else {
                        add(v.older, Mark::NewerCopy);
                        add(v.newer, Mark::OlderCopy);
                    }
                }
                if let Some(groups) = &self.tools.dupes {
                    groups
                        .iter()
                        .flat_map(seen)
                        .for_each(|id| add(id, Mark::Duplicate));
                }
                if let Some(rows) = &self.doubles.rows {
                    rows.iter()
                        .filter(doubled)
                        .for_each(|r| add(r.gallery_id, Mark::PagesTwice));
                }
                self.tools.dupe_marks.1 = key;
                self.tools.dupe_marks.2 = map;
            }
            self.tools.dupe_marks.0 = self.frame.max(1);
        }
        let mut out = Vec::new();
        out.extend(
            self.groups
                .of(card.g.id)
                .map(|g| Mark::Grouped(g.copies.len())),
        );
        if card.newer_version {
            out.push(Mark::NewVersion);
        }
        // The older copy of a pair the site chain knows of is tagged "newer copy" too.
        if card.newer_copy {
            out.push(Mark::NewerCopy);
        }
        for m in self
            .tools
            .dupe_marks
            .2
            .get(&card.g.id)
            .into_iter()
            .flatten()
        {
            if !out.contains(m) {
                out.push(*m);
            }
        }
        out
    }

    /// Galleries marked for deletion (here, in the library, anywhere) leave the Dupe Checker's
    /// lists: a duplicate group keeps the rest (and goes when one is left), a version pair
    /// goes, and so does a gallery with doubled pages. Taken off the queue, they show at the
    /// next search. Hidden galleries leave them the same way, unless Show hidden is on; what
    /// they were in is kept aside, whole (see `unhide_in_dupes`).
    pub(crate) fn drop_queued_from_dupes(&mut self) {
        if !self.tools.dupes_show_hidden && !self.tools.hidden_ids.is_empty() {
            let hidden = &self.tools.hidden_ids;
            let (groups_aside, versions_aside) = &mut self.tools.dupes_aside;
            if let Some(groups) = &mut self.tools.dupes {
                hide_from_groups(groups, hidden, groups_aside);
            }
            let (out, stay) = std::mem::take(&mut self.tools.versions)
                .into_iter()
                .partition(|v| hidden.contains(&v.older) || hidden.contains(&v.newer));
            self.tools.versions = stay;
            versions_aside.extend::<Vec<_>>(out);
            if let Some(rows) = &mut self.doubles.rows {
                rows.retain(|r| !hidden.contains(&r.gallery_id));
            }
        }
        let queued = &self.tools.queued_ids;
        if queued.is_empty() {
            return;
        }
        if let Some(groups) = &mut self.tools.dupes {
            for g in groups.iter_mut() {
                g.ids.retain(|id| !queued.contains(id));
            }
            groups.retain(|g| g.ids.len() > 1);
        }
        self.tools
            .versions
            .retain(|v| !queued.contains(&v.older) && !queued.contains(&v.newer));
        if let Some(rows) = &mut self.doubles.rows {
            rows.retain(|r| !queued.contains(&r.gallery_id));
        }
    }

    /// Galleries were unhidden, or Show hidden turned on: what hiding took out of the Dupe
    /// Checker's lists is put back whole. Whatever is still hidden (or marked for deletion)
    /// leaves again when the lists are next looked at.
    pub(crate) fn unhide_in_dupes(&mut self) {
        let (groups, versions) = std::mem::take(&mut self.tools.dupes_aside);
        if let Some(list) = &mut self.tools.dupes {
            put_back_groups(list, groups);
        }
        for v in versions {
            if !self.tools.versions.contains(&v) {
                self.tools.versions.push(v);
            }
        }
        self.sort_dupe_lists();
        self.refresh_doubles();
    }
}

/// The Dupe Checker's list keys, when nothing is being typed: (up, down, enter).
pub(crate) fn list_keys(app: &App, ui: &egui::Ui) -> (bool, bool, bool) {
    if app.org.typing || app.tools.open || app.tools.settings_open {
        return (false, false, false);
    }
    ui.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::Enter),
        )
    })
}

/// A choice made by its key (keys::choice) for the row or group in question, when nothing
/// is being typed and no more than one row is picked: with several it isn't plain which is meant.
fn choice_key(app: &App, ui: &egui::Ui, picked: usize) -> Option<crate::keys::Choice> {
    ui.input(crate::keys::choice)
        .filter(|_| keys_choose(app, picked))
}

/// Ctrl with a number (keys::hide_choice): the copy to hide, or show again, under the same terms.
fn hide_key(app: &App, ui: &egui::Ui, picked: usize) -> Option<usize> {
    ui.input(crate::keys::hide_choice)
        .filter(|_| keys_choose(app, picked))
}

pub(crate) fn keys_choose(app: &App, picked: usize) -> bool {
    !(app.org.typing || app.tools.open || app.tools.settings_open || picked > 1)
}

/// Said when Q is pressed on a group that can't be told apart.
pub(crate) const SAME_FILES: &str = "These have the same files, so they are duplicates: a number keeps that copy, and Hide leaves one out of the library.";

/// How many copies of a group its row in the list shows.
const COPIES_LISTED: usize = 3;

/// `at` moved by the keys within `len` rows: (new place, whether it moved).
pub(crate) fn step(at: usize, len: usize, up: bool, down: bool) -> (usize, bool) {
    let at = at.min(len.saturating_sub(1));
    match (up, down) {
        (true, false) if at > 0 => (at - 1, true),
        (false, true) if at + 1 < len => (at + 1, true),
        _ => (at, false),
    }
}

/// A copy's site links, as a pair or group of copies is compared: one shown as a link to
/// open, with whether the other copies have the same one; more than one counted (listed
/// on hover). Nothing when it has none.
fn links_note(app: &App, ui: &mut egui::Ui, gid: i64, others: &[i64]) {
    let links: Vec<String> = pandeh_core::db::sources(&app.conn, gid)
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.0)
        .collect();
    let theirs: Vec<Vec<String>> = others
        .iter()
        .filter(|&&o| o != gid)
        .map(|&o| {
            pandeh_core::db::sources(&app.conn, o)
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.0)
                .collect()
        })
        .collect();
    let other = if theirs.len() == 1 {
        "the other copy"
    } else {
        "the other copies"
    };
    match links.as_slice() {
        [] => {}
        [one] => {
            ui.add(
                egui::Hyperlink::from_label_and_url(egui::RichText::new(one).small(), one)
                    .open_in_new_tab(true),
            );
            let same = |l: &Vec<String>| {
                l.iter().any(|x| {
                    pandeh_core::chain::gallery_ids(x)
                        .zip(pandeh_core::chain::gallery_ids(one))
                        .map_or(x == one, |(a, b)| a.0 == b.0)
                })
            };
            let note = if !theirs.is_empty() && theirs.iter().all(same) {
                format!("same link as {other}")
            } else if theirs.iter().all(|l| l.is_empty()) {
                format!("{other} has none").replace("copies has", "copies have")
            } else {
                format!("not {other}'s link")
            };
            ui.weak(egui::RichText::new(note).small());
        }
        many => {
            ui.weak(egui::RichText::new(format!("{} site links", many.len())).small())
                .on_hover_text(many.join("\n"));
        }
    }
}

/// A list asked to show a row (a library marker clicked): scrolled so the row is in the
/// middle, set before the list is drawn. A list drawing only its visible rows can't scroll
/// to one off screen by itself.
pub(crate) fn scroll_to_row(
    app: &mut App,
    ui: &egui::Ui,
    area: egui::ScrollArea,
    row_h: f32,
    index: usize,
) -> egui::ScrollArea {
    if !std::mem::take(&mut app.doubles.scroll_to) {
        return area;
    }
    let top = index as f32 * (row_h + ui.spacing().item_spacing.y);
    area.vertical_scroll_offset((top - (ui.available_height() - row_h) / 2.0).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(idx: i64) -> PageRow {
        PageRow {
            idx,
            filename: format!("{idx:03}.jpg"),
            width: None,
            height: None,
            size_bytes: 1,
            mtime: 0,
        }
    }

    #[test]
    fn hidden_copies_leave_their_group_and_come_back_to_it() {
        let group = |ids: &[i64]| pandeh_core::dupes::Group {
            ids: ids.to_vec(),
            exact: false,
            score: 0.9,
            reasons: vec![],
        };
        let (mut groups, mut aside) = (
            vec![group(&[1, 2]), group(&[3, 4, 5]), group(&[6, 7])],
            Vec::new(),
        );
        let ids =
            |g: &[pandeh_core::dupes::Group]| g.iter().map(|g| g.ids.clone()).collect::<Vec<_>>();
        hide_from_groups(&mut groups, &[2, 4].into(), &mut aside);
        assert_eq!(ids(&groups), [vec![3, 5], vec![6, 7]]);
        // Another copy of the same group: it is set aside once, whole.
        hide_from_groups(&mut groups, &[2, 4, 5].into(), &mut aside);
        assert_eq!(
            (ids(&groups), ids(&aside)),
            (vec![vec![6, 7]], vec![vec![1, 2], vec![3, 4, 5]])
        );
        // 5 shown again: everything is put back, and what is still hidden leaves again.
        put_back_groups(&mut groups, std::mem::take(&mut aside));
        hide_from_groups(&mut groups, &[2, 4].into(), &mut aside);
        assert_eq!(ids(&groups), [vec![6, 7], vec![3, 5]]);
        put_back_groups(&mut groups, aside);
        assert_eq!(ids(&groups), [vec![6, 7], vec![1, 2], vec![3, 4, 5]]);
    }

    #[test]
    fn a_newer_version_lines_up_by_file_name() {
        let named = |idx: i64, name: &str| PageRow {
            filename: name.to_string(),
            ..page(idx)
        };
        // Old: 01, 02, 03, extra. New: 01, 01b (put in between), 02, 03 (in a folder, other case), 04.
        let old = vec![
            named(0, "01.jpg"),
            named(1, "02.jpg"),
            named(2, "03.jpg"),
            named(3, "extra.jpg"),
        ];
        let new = vec![
            named(0, "01.jpg"),
            named(1, "01b.jpg"),
            named(2, "02.jpg"),
            named(3, "sub/03.JPG"),
            named(4, "04.jpg"),
        ];
        let rows = align(Kind::Versions, &[(1, old), (2, new)], None);
        assert_eq!(
            rows,
            [
                vec![Some(0), Some(0)],
                vec![None, Some(1)],
                vec![Some(1), Some(2)],
                vec![Some(2), Some(3)],
                vec![None, Some(4)],
                // In the older copy only: at the end.
                vec![Some(3), None],
            ]
        );
    }

    #[test]
    fn rows_are_identical_only_when_every_gallery_has_the_same_bytes() {
        let sides = vec![
            (1, vec![page(0), page(1), page(2)]),
            (2, vec![page(0), page(1)]),
        ];
        let (a, b) = (blake3::hash(b"a"), blake3::hash(b"b"));
        let mut files = std::collections::HashMap::new();
        files.insert((1, 0), Some(a));
        files.insert((2, 0), Some(a));
        files.insert((1, 1), Some(a));
        files.insert((2, 1), Some(b));
        files.insert((1, 2), Some(a));
        let rows = align(Kind::Dupes, &sides, None);
        assert_eq!(rows[2], [Some(2), None]);
        assert_eq!(row_files(&files, &sides, &rows[0]), RowFiles::Identical);
        assert_eq!(row_files(&files, &sides, &rows[1]), RowFiles::Different);
        // A gallery without that page, or a file not read yet (or unreadable): no verdict.
        assert_eq!(row_files(&files, &sides, &rows[2]), RowFiles::Unknown);
        files.insert((2, 1), None);
        assert_eq!(row_files(&files, &sides, &rows[1]), RowFiles::Unknown);
    }

    #[test]
    fn the_newest_copy_of_a_row_is_number_one() {
        let v = |older, older_pages, contained| pandeh_core::versions::Version {
            older,
            newer: 9,
            shared: 5,
            older_pages,
            newer_pages: 30,
            older_missing: false,
            contained,
            by_content: false,
        };
        let ids = |these: &[pandeh_core::versions::Version]| -> Vec<i64> {
            row_copies(these).iter().map(|c| c.0).collect()
        };
        // Listed fewest pages first in the row: the nearest to the newest follows it.
        assert_eq!(ids(&[v(1, 5, false), v(2, 12, false)]), [9, 2, 1]);
        assert_eq!(ids(&[v(1, 5, false)]), [9, 1]);
        // Chapters stand before what holds them, as ever.
        assert_eq!(ids(&[v(1, 5, true), v(2, 12, true)]), [1, 2, 9]);
    }

    #[test]
    fn the_older_copies_of_one_newest_copy_are_one_row() {
        let v = |older, newer, contained| pandeh_core::versions::Version {
            older,
            newer,
            shared: 5,
            older_pages: 5,
            newer_pages: 8,
            older_missing: false,
            contained,
            by_content: false,
        };
        // Two older copies of 9, one of them borne out by the site; one of 19, borne out; and
        // 9 also holds a chapter.
        let pairs = [
            (v(1, 9, false), true),
            (v(2, 9, false), false),
            (v(3, 9, true), false),
            (v(4, 19, false), true),
        ];
        let rows = version_rows(pairs.into_iter().enumerate().map(|(i, (v, s))| (i, v, s)));
        let row = |section, pairs: &[usize]| VersionRow {
            section,
            pairs: pairs.to_vec(),
        };
        assert_eq!(
            rows,
            [
                row(Section::Site, &[3]),
                row(Section::Pages, &[0, 1]),
                row(Section::Bigger, &[2]),
            ]
        );
    }
}
