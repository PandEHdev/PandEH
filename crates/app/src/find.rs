//! The search box over the pages of Settings and Tools: what is on them by name, what else
//! each is called, and going to one. The page opens scrolled to it, with it lit for a moment.
//!
//! The list is kept by hand (`ENTRIES`), as a page's contents depend on what is switched on;
//! the tests below hold it against the code that draws the pages.

use crate::keys::Action;
use crate::tools::{SettingsPage, Tab, TABS};
use crate::App;
use eframe::egui::{self, Color32};
use std::time::{Duration, Instant};

/// How long what was gone to stays lit.
const LIT: Duration = Duration::from_millis(2500);
/// Frames to look for it on its page: a part folded away takes a few to open.
const LOOK: u8 = 30;

/// A page of either window.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    Settings(SettingsPage),
    Tool(Tab),
}

/// The window searched from: its own pages come first.
#[derive(Clone, Copy, PartialEq)]
pub enum Window {
    Settings,
    Tools,
}

struct Entry {
    page: Place,
    /// The heading it is under, opened if folded away; empty when it needs no telling.
    part: &'static str,
    title: &'static str,
    /// The text on the page to go to, where it isn't the title.
    at: &'static str,
    /// Other words to find it by.
    words: &'static str,
}

const fn e(
    page: SettingsPage,
    part: &'static str,
    title: &'static str,
    words: &'static str,
) -> Entry {
    Entry {
        page: Place::Settings(page),
        part,
        title,
        at: title,
        words,
    }
}

/// One whose own name isn't on the page: `at` is.
const fn at(
    page: SettingsPage,
    part: &'static str,
    title: &'static str,
    at: &'static str,
    words: &'static str,
) -> Entry {
    Entry {
        page: Place::Settings(page),
        part,
        title,
        at,
        words,
    }
}

const fn t(page: Tab, title: &'static str, words: &'static str) -> Entry {
    Entry {
        page: Place::Tool(page),
        part: "",
        title,
        at: title,
        words,
    }
}

use SettingsPage as P;

#[rustfmt::skip]
const ENTRIES: &[Entry] = &[
    e(P::General, "Links", "Open links in", "browser firefox chrome edge"),
    e(P::General, "Titles", "Title only", "names shown"),
    e(P::General, "Titles", "Whole folder name", "full names event circle artist parody language extras title parts shown"),
    e(P::General, "Titles", "Japanese title, when the site has one", "names"),
    e(P::General, "Titles", "Small text", "font size bigger larger scale"),
    at(P::General, "When PandEH starts", "Remember your place", "Remember your place:", "startup reopen restore last session position scroll filters search view gallery page"),
    e(P::General, "When PandEH starts", "Carry on with the online lookup", "startup resume launch"),
    e(P::General, "When PandEH starts", "Carry on with unfinished downloads", "startup resume launch"),
    e(P::General, "When PandEH starts", "Show what's new after an update", "changelog startup"),
    e(P::General, "When PandEH starts", "Look for new versions of PandEH once a day", "update program github check"),
    at(P::General, "When PandEH starts", "Graphics card", "Graphics card:", "gpu"),
    e(P::General, "Notifications", "Flash the taskbar button", "alert"),
    e(P::General, "Notifications", "Show a Windows notification", "toast alert popup"),
    e(P::General, "Notifications", "With a sound", "notification mute quiet"),
    e(P::General, "Notifications", "Notify about", "notification downloads newer versions lookup bans stops"),
    e(P::General, "Notifications", "Wait until no download has ended for", "notification grouped spam minutes"),
    e(P::General, "Closing the window", "Keep running in the notification area", "tray close minimize exit quit background"),
    e(P::General, "Privacy", "Blur thumbnails", "hide covers"),
    at(P::General, "Privacy", "Launch password", "Launch password", "lock privacy"),

    e(P::Library, "", "Library folders", "add remove move roots inbox share path"),
    e(P::Library, "Library", "Ignore file sizes", "match compare linked scraped"),
    e(P::Library, "Library", "Move a gallery from the inbox to the library when it is finished", "sort read"),
    at(P::Library, "Library", "Random and Shuffle", "Random and Shuffle:", "unread only favor higher ratings skip opened days"),
    e(P::Library, "Library", "Rescan in the background every", "scan minutes watch refresh"),

    e(P::Reader, "Reader", "Fit", "width height screen zoom size"),
    e(P::Reader, "Reader", "Page layout", "single double continuous mode spread"),
    e(P::Reader, "Reader", "Resampling filter", "scaling quality lanczos sharp"),
    e(P::Reader, "Reader", "Neural upscaler", "scaling ai waifu2x realesrgan"),
    e(P::Reader, "Reader", "Right to left", "rtl manga direction"),
    e(P::Reader, "Reader", "Page thumbnail strip", "pages bottom"),
    e(P::Reader, "Reader", "Read in a window of its own", "separate second monitor"),
    e(P::Reader, "Reader", "Open the clicked gallery in the reader window", "lookup review follow"),
    e(P::Reader, "Reader", "Decode large pages at screen size", "speed memory quality"),
    e(P::Reader, "Reader", "Stop at the start and end of a gallery", "next previous last page"),
    e(P::Reader, "Reader", "Skip galleries marked for deletion", "next previous delete queue"),
    at(P::Reader, "Reader", "On-screen info", "On-screen info:", "osd page count file name folder title size zoom overlay text box color colour background fade"),
    e(P::Reader, "Reader", "Size and zoom", "on-screen info osd"),
    e(P::Reader, "Reader", "Only for a few seconds after a page turns", "on-screen info osd fade"),
    e(P::Reader, "Reader", "In a window too", "on-screen info osd fullscreen"),
    at(P::Reader, "Reader", "Page progress bar", "Page progress bar:", "bottom"),
    at(P::Reader, "Reader", "Mouse on the page", "Mouse on the page:", "click wheel buttons"),
    at(P::Reader, "Reader", "Skip ahead / back", "Skip ahead / back", "pages page down page up"),
    at(P::Reader, "Reader", "Slideshow", "Slideshow: next page every", "seconds automatic timer"),
    e(P::Reader, "", "Neural upscalers", "install download reinstall waifu2x realesrgan"),
    at(P::Reader, "Neural upscalers", "Upscaled pages", "Upscaled pages:", "keep cache"),

    e(P::Browser, "Browser companion", "Listen for the browser companion", "userscript script server"),
    at(P::Browser, "Browser companion", "Port", "on port", "random companion"),
    e(P::Browser, "Browser companion", "Mark the galleries you have on listing pages", "in library likely newer version userscript"),
    e(P::Browser, "Browser companion", "Install Userscript", "violentmonkey script manager"),
    e(P::Browser, "Browser companion", "New key", "companion script"),

    e(P::Downloads, "", "Save to", "download folder path alternate automatic inbox"),
    at(P::Downloads, "", "Downloads at once", "At most", "how many simultaneous parallel limit"),
    e(P::Downloads, "", "Save as .cbz", "zip archive extension"),
    e(P::Downloads, "", "File name", "naming template"),
    e(P::Downloads, "", "Clear finished downloads after", "list remove days"),
    e(P::Downloads, "Torrents", "Watched folder", "torrent client"),
    e(P::Downloads, "Torrents", "RSS feed for your torrent client", "address"),
    e(P::Downloads, "Newer versions", "Download newer versions by itself (Experimental)", "automatic update replace"),
    e(P::Downloads, "Newer versions", "Choose for each gallery", "archive image by image how to update"),
    e(P::Downloads, "Newer versions", "Only free ones", "gp donator archives"),
    at(P::Downloads, "Newer versions", "Free archives a week", "Free archives:", "gb donator star limit"),
    at(P::Downloads, "Newer versions", "Limits: GP and GB a day", "GP a day", "cost spend maximum newer versions"),
    e(P::Downloads, "Image by image", "One page every", "pace seconds speed"),
    e(P::Downloads, "Image by image", "Pause at", "image limit percent"),
    e(P::Downloads, "Image by image", "Original files", "resized quality hath"),

    e(P::Lookup, "", "Enable online metadata lookup", "tags search on off"),
    at(P::Lookup, "", "Sites", "Enable online metadata lookup", "e-hentai exhentai koakuma chaika hentainexus order"),
    at(P::Lookup, "", "Languages", "Languages:", "english japanese chinese match"),
    e(P::Lookup, "", "Search in:", "favorites whole site"),
    e(P::Lookup, "", "Check the cover image when the title is not enough", "match picture"),
    e(P::Lookup, "", "Search by artist or circle when nothing else is found (Experimental)", "maker match"),
    e(P::Lookup, "", "Check linked galleries for newer versions in the background", "updates"),
    e(P::Lookup, "", "Resume by itself when a ban ends", "carry on"),
    e(P::Lookup, "", "Read uploader comments in the background", "description"),
    e(P::Lookup, "", "Read favorite notes in the background", "favorites comments"),
    e(P::Lookup, "", "Read Koakuma's chapters in the background", ""),
    e(P::Lookup, "Pace", "One search every", "seconds speed slow bans"),
    at(P::Lookup, "Pace", "Metadata requests", "s · one metadata request", "seconds speed pace"),
    at(P::Lookup, "Pace", "Requests a day", "requests a day", "daily limit pace"),
    at(P::Lookup, "", "Sign-in", "Sign-in", "login cookies account api key koakuma exhentai member"),

    e(P::Library, "", "Gallery groups", "translations versions copies as one language"),
    at(P::Library, "Gallery groups", "Which copy opens", "Which copy opens:", "ranking order preferred language english translator group"),

    e(P::DupeChecker, "", "Which copy to keep", "prefer preferred star duplicates"),
    at(P::DupeChecker, "Which copy to keep", "Preferred language", "Language:", "english japanese duplicates"),
    e(P::DupeChecker, "Which copy to keep", "Keep uncensored or decensored copies over censored ones", "edition prefer"),
    at(P::DupeChecker, "Which copy to keep", "Color or black and white", "Color:", "colour colorized colourised prefer edition"),
    e(P::DupeChecker, "Which copy to keep", "Keep copies not tagged already uploaded", "repost original first upload prefer"),
    e(P::DupeChecker, "", "Use the newer copy by itself where the site agrees", "newer versions automatic"),
    e(P::DupeChecker, "", "Also match renamed files", "contents newer versions chapters"),
    e(P::DupeChecker, "", "Page size side by side", "compare thumbnails"),
    e(P::DupeChecker, "", "Full resolution", "compare side by side"),

    at(P::Tools, "Delete queue", "Trash folder on network shares", "On a network share, move to a hidden trash folder", "recycle bin delete permanent"),
    e(P::Tools, "Delete queue", "Delete galleries that have waited in the queue for", "automatic days timer"),
    e(P::Tools, "Undo", "Undo keeps the last", "history changes"),
    e(P::Tools, "Pack / unpack", "Packing makes", "zip cbz format archive"),
    e(P::Tools, "Backup", "Automatic backup every", "days"),
    e(P::Tools, "Backup", "Save backups to", "folder alternate"),
    e(P::Tools, "AI check", "Enable AI check (Experimental)", "language model llm"),

    e(P::Data, "", "Data folder", "database move ssd location path"),
    at(P::Data, "Local page cache", "Page cache size", "Size limit", "gb disk clear"),
    at(P::Data, "Local page cache", "Prefetch the current list", "Prefetch the current list", "cache offline"),
    e(P::Data, "Local page cache", "Keep the inbox prefetched", "cache"),
    e(P::Data, "Memory", "Free memory when not reading", "ram vram graphics pages idle minimized"),
    e(P::Data, "", "Activity log", "what it is doing"),

    e(P::Shortcuts, "", "Quick jump: letters jump to galleries in the library; its letter shortcuts move to Alt+letter", "type keyboard"),
    e(P::Shortcuts, "", "Reset all to defaults", "keys keyboard"),
    e(P::Remove, "", "Remove PandEH's data", "uninstall delete"),

    t(Tab::Problems, "Check every file for a wrong extension", "repair damaged corrupted webp jpg"),
    t(Tab::Pack, "Pack the whole library", "zip cbz archives folders"),
    t(Tab::Pack, "Holding area", "originals packed"),
    t(Tab::Backup, "Export library", "json tags ratings favorites"),
    t(Tab::Backup, "Import library", "json restore"),
    t(Tab::Backup, "Export with metadata", "comicinfo cbz komga kavita"),
    t(Tab::Stats, "Most read", "numbers counts"),
    t(Tab::Stats, "Most used tags", "numbers counts"),
    t(Tab::Bench, "Run all", "speed test performance"),
];

/// Something found, to go to.
#[derive(Clone, PartialEq)]
struct Hit {
    place: Place,
    part: String,
    title: String,
    at: String,
}

#[derive(Default)]
struct Field {
    text: String,
    /// What was found shows in place of the page: while typing, until one is gone to.
    listing: bool,
    at: usize,
}

struct Going {
    hit: Hit,
    left: u8,
    /// The text it was found by, and since when it is lit.
    lit: Option<(String, Instant)>,
}

#[derive(Default)]
pub struct Find {
    settings: Field,
    tools: Field,
    going: Option<Going>,
}

impl Find {
    fn field(&mut self, window: Window) -> &mut Field {
        match window {
            Window::Settings => &mut self.settings,
            Window::Tools => &mut self.tools,
        }
    }
}

fn page_name(place: Place) -> &'static str {
    match place {
        Place::Settings(p) => P::LISTED
            .iter()
            .find(|l| l.0 == p)
            .map_or("Remove data", |l| l.1),
        Place::Tool(t) => TABS.iter().find(|l| l.0 == t).map_or("", |l| l.1),
    }
}

fn window_of(place: Place) -> Window {
    match place {
        Place::Settings(_) => Window::Settings,
        Place::Tool(_) => Window::Tools,
    }
}

/// How well `query` (lowercase) fits, lower being better: the title starts with it, has it,
/// has its words, or they are only among the other words. Nothing unless every word is there.
fn fit(query: &str, title: &str, other: &str) -> Option<u8> {
    let title = title.to_lowercase();
    let words = || query.split_whitespace();
    if title.starts_with(query) {
        Some(0)
    } else if title.contains(query) {
        Some(1)
    } else if words().all(|w| title.contains(w)) {
        Some(2)
    } else {
        // The other words by how they start: "pace" isn't about the Space key.
        let other = other.to_lowercase();
        let has = |w: &str| title.contains(w) || other.split_whitespace().any(|o| o.starts_with(w));
        words().all(has).then_some(3)
    }
}

/// What `query` finds, the best first and this window's own before the other's. `shortcuts`
/// are the actions' names and their keys.
fn search(query: &str, window: Window, shortcuts: &[(String, String)]) -> Vec<Hit> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(bool, u8, Hit)> = Vec::new();
    let mut add = |place: Place, part: &str, title: &str, at: &str, words: &str| {
        // Tools has the lookup's page too, the same one.
        let place = match place {
            Place::Settings(P::Lookup) if window == Window::Tools => Place::Tool(Tab::Lookup),
            p => p,
        };
        let hit = Hit {
            place,
            part: part.into(),
            title: title.into(),
            at: at.into(),
        };
        let other = format!("{} {part} {words}", page_name(place));
        if let Some(fit) = fit(&query, title, &other) {
            found.push((window_of(place) != window, fit, hit));
        }
    };
    for (p, name) in P::LISTED {
        add(Place::Settings(p), "", name, "", "");
    }
    for (t, name) in TABS {
        if t != Tab::Lookup {
            add(Place::Tool(t), "", name, "", "");
        }
    }
    for x in ENTRIES {
        add(x.page, x.part, x.title, x.at, x.words);
    }
    for (name, keys) in shortcuts {
        add(Place::Settings(P::Shortcuts), "", name, name, keys);
    }
    // Stable, so equals stay in the pages' order.
    found.sort_by_key(|f| (f.0, f.1));
    found.into_iter().map(|f| f.2).collect()
}

fn shortcuts(app: &App) -> Vec<(String, String)> {
    let keys = |a: Action| app.bindings.key(a).unwrap_or_default();
    Action::ALL.iter().map(|&a| (a.label(), keys(a))).collect()
}

/// The box at the top of a window's list of pages.
pub fn field(app: &mut App, ui: &mut egui::Ui, window: Window) {
    let id = egui::Id::unique(match window {
        Window::Settings => "find-in-settings",
        Window::Tools => "find-in-tools",
    });
    // The library's search key, while this window is open and nothing is being typed.
    let wanted = !app.org.typing && app.bindings.pressed(ui.ctx(), Action::FocusSearch);
    let f = app.tools.find.field(window);
    let resp = ui.add(
        egui::TextEdit::singleline(&mut f.text)
            .id(id)
            .hint_text("Search")
            .desired_width(f32::INFINITY),
    );
    if resp.changed() || (resp.gained_focus() && !f.text.is_empty()) {
        f.listing = !f.text.trim().is_empty();
        f.at = 0;
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        *f = Field::default();
    }
    if wanted {
        resp.request_focus();
    }
    crate::keys::KeyTip::key_tip(
        resp.on_hover_text(
            "Finds a setting or tool in Settings and Tools by what it is called or does",
        ),
        &app.bindings,
        Action::FocusSearch,
    );
    ui.add_space(4.0);
}

/// A page was picked from the list: it shows instead of what was found.
pub fn page_picked(app: &mut App, window: Window) {
    app.tools.find.field(window).listing = false;
}

/// What was found, in place of the page. False when nothing is being looked for.
pub fn results(app: &mut App, ui: &mut egui::Ui, window: Window) -> bool {
    let f = app.tools.find.field(window);
    if !f.listing {
        return false;
    }
    let (text, mut on) = (f.text.clone(), f.at);
    let hits = search(&text, window, &shortcuts(app));
    if hits.is_empty() {
        ui.weak("Nothing by that name in Settings or Tools.");
        return true;
    }
    on = on.min(hits.len() - 1);
    let (up, down, enter) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::Enter),
        )
    });
    let moved = up != down;
    if moved && up {
        on = on.saturating_sub(1);
    } else if moved {
        on = (on + 1).min(hits.len() - 1);
    }
    app.tools.find.field(window).at = on;
    let mut go = enter.then(|| hits[on].clone());
    for (i, hit) in hits.iter().enumerate() {
        let in_window = match window_of(hit.place) {
            Window::Settings => "Settings",
            Window::Tools => "Tools",
        };
        let mut path = vec![in_window];
        // A page itself is named by its title.
        if !hit.at.is_empty() {
            path.push(page_name(hit.place));
        }
        if !hit.part.is_empty() && hit.part != page_name(hit.place) {
            path.push(&hit.part);
        }
        let mut job = egui::text::LayoutJob::default();
        let v = ui.visuals();
        let line = |size, color| egui::TextFormat::simple(crate::widgets::font(size), color);
        job.append(&hit.title, 0.0, line(14.0, v.text_color()));
        job.append(
            &format!("\n{}", path.join(" → ")),
            0.0,
            line(12.0, v.weak_text_color()),
        );
        let resp = ui.add(
            egui::Button::selectable(i == on, job)
                .wrap()
                .min_size(egui::vec2(ui.available_width(), 0.0)),
        );
        if i == on && moved {
            resp.scroll_to_me(None);
        }
        if resp.clicked() {
            go = Some(hit.clone());
        }
    }
    if let Some(hit) = go {
        open(app, ui.ctx(), hit, window);
    }
    true
}

fn open(app: &mut App, ctx: &egui::Context, hit: Hit, from: Window) {
    app.tools.find.field(from).listing = false;
    let to = window_of(hit.place);
    if to != from {
        // The page is in the other window: it opens in place of this one.
        app.tools.settings_open = to == Window::Settings;
        app.tools.open = to == Window::Tools;
    }
    app.tools.find.field(to).listing = false;
    match hit.place {
        Place::Settings(p) => app.tools.settings_page = p,
        Place::Tool(t) => app.tools.tab = t,
    }
    ctx.data_mut(|d| {
        d.insert_temp(wanted_part(), hit.part.clone());
    });
    app.tools.find.going = (!hit.at.is_empty()).then_some(Going {
        hit,
        left: LOOK,
        lit: None,
    });
    ctx.request_repaint();
}

fn wanted_part() -> egui::Id {
    egui::Id::unique("find-wanted-part")
}

/// For a part that folds away: open now, when what is being gone to is in it.
pub fn unfold(ui: &egui::Ui, title: &str) -> Option<bool> {
    ui.data(|d| d.get_temp::<String>(wanted_part()))
        .is_some_and(|part| part == title)
        .then_some(true)
}

/// Draw a page, and take the user to what was picked on it, if something was. The page is
/// drawn whole while that is looked for, as what is scrolled away isn't painted otherwise;
/// what falls outside is cut off again before anything reaches the screen.
pub fn page(
    app: &mut App,
    ui: &mut egui::Ui,
    here: Place,
    body: impl FnOnce(&mut App, &mut egui::Ui),
) {
    let Some(mut going) = app.tools.find.going.take_if(|g| g.hit.place == here) else {
        // Another page of its window was turned to meanwhile.
        let elsewhere = |g: &mut Going| window_of(g.hit.place) == window_of(here);
        app.tools.find.going.take_if(elsewhere);
        return body(app, ui);
    };
    let (ctx, layer, seen) = (ui.ctx().clone(), ui.layer_id(), ui.clip_rect());
    let behind = ui.painter().add(egui::Shape::Noop);
    let from = behind.0 + 1;
    if going.lit.is_none() {
        ui.set_clip_rect(egui::Rect::from_x_y_ranges(
            seen.x_range(),
            egui::Rangef::EVERYTHING,
        ));
    }
    body(app, ui);
    ui.set_clip_rect(seen);
    if going.lit.is_none() {
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            for i in from..list.next_idx().0 {
                list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                    s.clip_rect = s.clip_rect.intersect(seen);
                });
            }
        });
    }
    let place_of = |text: &str| {
        ctx.graphics(|g| {
            let shapes = g.get(layer)?.all_entries().skip(from);
            let mut near = None;
            for (words, rect) in shapes.filter_map(|s| text_of(&s.shape)) {
                if words == text {
                    return Some(rect);
                }
                if near.is_none() && words.starts_with(text) {
                    near = Some(rect);
                }
            }
            near
        })
    };
    let done = |ctx: &egui::Context| ctx.data_mut(|d| d.remove::<String>(wanted_part()));
    if going.lit.is_none() {
        going.left -= 1;
        // Not there now (what it belongs to is switched off): the part it is in, at least.
        let part = (going.left == 0).then_some(&going.hit.part);
        let found = [Some(&going.hit.at), part]
            .into_iter()
            .flatten()
            .filter(|t| !t.is_empty())
            .find_map(|t| Some((t.clone(), place_of(t)?)));
        match found {
            Some((text, rect)) => {
                ui.scroll_to_rect(rect, Some(egui::Align::Center));
                going.lit = Some((text, Instant::now()));
                done(&ctx);
            }
            None if going.left == 0 => return done(&ctx),
            None => {}
        }
    }
    if let Some((text, since)) = &going.lit {
        let gone = since.elapsed().as_secs_f32() / LIT.as_secs_f32();
        if gone >= 1.0 {
            ctx.request_repaint();
            return;
        }
        if let Some(rect) = place_of(text) {
            let color = Color32::from_rgb(255, 205, 60).gamma_multiply(0.55 * (1.0 - gone * gone));
            let lit = egui::Shape::rect_filled(rect.expand2(egui::vec2(6.0, 3.0)), 4.0, color);
            ui.painter().set(behind, lit);
        }
    }
    ctx.request_repaint();
    app.tools.find.going = Some(going);
}

fn text_of(shape: &egui::Shape) -> Option<(&str, egui::Rect)> {
    match shape {
        egui::Shape::Text(t) => Some((t.galley.text(), t.visual_bounding_rect())),
        egui::Shape::Vec(v) => v.iter().find_map(text_of),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(query: &str, window: Window) -> Vec<String> {
        let keys = [("Search".to_string(), "Ctrl+F".to_string())];
        let found = search(query, window, &keys);
        found.into_iter().map(|h| h.title).collect()
    }

    #[test]
    fn finds_by_name_first_then_by_other_words() {
        let s = |q| titles(q, Window::Settings);
        assert_eq!(s("  BLUR ")[0], "Blur thumbnails");
        // The page by that name, before what is on it.
        assert_eq!(s("downloads")[0], "Downloads");
        // Words in any order, and words that aren't on the page at all.
        assert!(s("backups folder").contains(&"Save backups to".to_string()));
        assert_eq!(s("gpu"), ["Graphics card"]);
        assert!(s("osd").contains(&"On-screen info".to_string()));
        // A shortcut by its key.
        assert_eq!(s("ctrl+f"), ["Search"]);
        assert!(titles("pace", Window::Settings).contains(&"One search every".to_string()));
        assert!(fit("pace", "Add to the selection", "Shortcuts Space").is_none());
        assert!(s("zzzz").is_empty());
        assert!(s("   ").is_empty());
    }

    #[test]
    fn a_windows_own_pages_come_first() {
        assert_eq!(titles("undo", Window::Tools)[0], "Undo");
        let found = search("backup", Window::Tools, &[]);
        assert!(found[0].place == Place::Tool(Tab::Backup));
        let found = search("backup", Window::Settings, &[]);
        assert!(found[0].place == Place::Settings(P::Tools));
        // The lookup's page is in both: the one in this window.
        let found = search("sign-in", Window::Tools, &[]);
        assert!(found[0].place == Place::Tool(Tab::Lookup));
        let found = search("sign-in", Window::Settings, &[]);
        assert!(found[0].place == Place::Settings(P::Lookup));
    }

    /// The code that draws the pages.
    const SOURCES: [&str; 15] = [
        include_str!("tools.rs"),
        include_str!("downloads_ui.rs"),
        include_str!("newer_ui.rs"),
        include_str!("lookup_ui.rs"),
        include_str!("dupes_ui.rs"),
        include_str!("companion_ui.rs"),
        include_str!("notify.rs"),
        include_str!("listview.rs"),
        include_str!("whatsnew.rs"),
        include_str!("updates.rs"),
        include_str!("ai_ui.rs"),
        include_str!("keys.rs"),
        include_str!("stats_ui.rs"),
        include_str!("place.rs"),
        include_str!("groups_ui.rs"),
    ];

    #[test]
    fn everything_listed_is_on_a_page() {
        for x in ENTRIES {
            for text in [x.at, x.part].iter().filter(|t| !t.is_empty()) {
                let quoted = format!("\"{text}");
                assert!(
                    SOURCES.iter().any(|s| s.contains(&quoted)),
                    "{} looks for {text:?}, which no page says",
                    x.title
                );
            }
        }
    }

    /// The text of the function `name` in `source`.
    fn body<'a>(source: &'a str, name: &str) -> &'a str {
        let from = source
            .find(&format!("fn {name}("))
            .unwrap_or_else(|| panic!("no fn {name}"));
        let len = source[from..].replace('\r', "\n").find("\n}\n");
        let len = len.or_else(|| source[from..].find("\n}")).unwrap();
        &source[from..from + len]
    }

    /// The first text given to each `call(` in `code`.
    fn labels<'a>(code: &'a str, call: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        code.split(call).skip(1).filter_map(|rest| {
            let start = rest.find('"')? + 1;
            // Its own text, not one further on.
            let own = !rest[..start].contains(';') && start < 160;
            own.then(|| rest[start..].split('"').next()).flatten()
        })
    }

    #[test]
    fn every_heading_and_checkbox_of_settings_can_be_found() {
        let [tools, downloads, newer, lookup, dupes, companion, notify, listview, ..] = SOURCES;
        let pages = [
            (tools, "general_settings"),
            (tools, "library_settings"),
            (tools, "reader_settings"),
            (tools, "tools_settings"),
            (tools, "data_settings"),
            (downloads, "settings_body"),
            (newer, "settings"),
            (lookup, "tab"),
            (lookup, "search_scope"),
            (lookup, "follow_reader_setting"),
            (lookup, "resume_after_ban_setting"),
            (lookup, "update_check_setting"),
            (dupes, "prefer_settings"),
            (dupes, "auto_versions_toggle"),
            (dupes, "renamed_files_toggle"),
            (dupes, "full_res_toggle"),
            (companion, "settings"),
            (notify, "settings"),
            (notify, "close_setting"),
            (listview, "title_parts_settings"),
        ];
        let mut missing = Vec::new();
        for (source, name) in pages {
            let code = body(source, name);
            for call in [".checkbox(", "section(app, ui, ", "settings_part(ui, "] {
                for label in labels(code, call) {
                    if titles(label, Window::Settings).is_empty()
                        && !ENTRIES.iter().any(|x| x.part == label)
                    {
                        missing.push(format!("{name}: {label}"));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "add to ENTRIES: {missing:#?}");
    }
}
