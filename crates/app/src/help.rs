//! The Help window, in the manner of older Windows programs: contents on the
//! left, the topic on the right, a search, and Back. F1 opens it on the topic
//! for what is on screen, and a small "?" beside a section opens its topic.
//!
//! The text is `assets/help.md`, built into the program. It uses a small part of
//! Markdown: `# Title {#id}` starts a topic, `## Heading` a section, `- ` a
//! bullet, `**bold**` and `` `code` `` inline, and a line starting `See also:`
//! holds links written `[text](#id)`.

use crate::App;
use eframe::egui::{self, text::LayoutJob, FontId, RichText, TextFormat};
use std::sync::OnceLock;

const TEXT: &str = include_str!("../assets/help.md");

enum Block {
    Heading(String),
    Para(String),
    Bullet(String),
    SeeAlso(Vec<(String, String)>),
}

struct Topic {
    id: String,
    title: String,
    blocks: Vec<Block>,
    /// Everything in the topic, lowercased, for searching.
    haystack: String,
}

fn topics() -> &'static [Topic] {
    static TOPICS: OnceLock<Vec<Topic>> = OnceLock::new();
    TOPICS.get_or_init(|| parse(TEXT))
}

fn parse(text: &str) -> Vec<Topic> {
    let mut out: Vec<Topic> = Vec::new();
    // The paragraph or bullet being gathered (lines are joined until a blank line).
    let mut open: Option<Block> = None;
    fn close(out: &mut [Topic], open: &mut Option<Block>) {
        if let (Some(b), Some(t)) = (open.take(), out.last_mut()) {
            t.blocks.push(b);
        }
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = line.strip_prefix("# ") {
            close(&mut out, &mut open);
            let (title, id) = match rest.rsplit_once("{#") {
                Some((t, id)) => (
                    t.trim().to_string(),
                    id.trim_end_matches('}').trim().to_string(),
                ),
                None => (
                    rest.trim().to_string(),
                    rest.trim().to_lowercase().replace(' ', "-"),
                ),
            };
            out.push(Topic {
                id,
                title,
                blocks: Vec::new(),
                haystack: String::new(),
            });
        } else if let Some(rest) = line.strip_prefix("## ") {
            close(&mut out, &mut open);
            if let Some(t) = out.last_mut() {
                t.blocks.push(Block::Heading(rest.trim().to_string()));
            }
        } else if let Some(rest) = trimmed.strip_prefix("See also:") {
            close(&mut out, &mut open);
            let links = rest
                .split(')')
                .filter_map(|part| {
                    let (text, id) = part.split_once("](#")?;
                    Some((
                        text.trim().trim_start_matches('[').to_string(),
                        id.trim().to_string(),
                    ))
                })
                .collect();
            if let Some(t) = out.last_mut() {
                t.blocks.push(Block::SeeAlso(links));
            }
        } else if let Some(rest) = trimmed.strip_prefix("- ") {
            close(&mut out, &mut open);
            open = Some(Block::Bullet(rest.to_string()));
        } else if trimmed.is_empty() {
            close(&mut out, &mut open);
        } else {
            match &mut open {
                Some(Block::Para(p)) | Some(Block::Bullet(p)) => {
                    p.push(' ');
                    p.push_str(trimmed);
                }
                _ => open = Some(Block::Para(trimmed.to_string())),
            }
        }
    }
    close(&mut out, &mut open);
    for t in &mut out {
        // Links inside the text read as bold words, and join the topic's See also.
        let mut inline: Vec<(String, String)> = Vec::new();
        for b in &mut t.blocks {
            if let Block::Para(p) | Block::Bullet(p) = b {
                *p = take_links(p, &mut inline);
            }
        }
        let listed: Vec<String> = t
            .blocks
            .iter()
            .flat_map(|b| {
                if let Block::SeeAlso(l) = b {
                    l.iter().map(|x| x.1.clone()).collect()
                } else {
                    Vec::new()
                }
            })
            .collect();
        inline.retain(|(_, id)| !listed.contains(id) && *id != t.id);
        let mut seen = Vec::new();
        inline.retain(|(_, id)| {
            if seen.contains(id) {
                false
            } else {
                seen.push(id.clone());
                true
            }
        });
        if !inline.is_empty() {
            match t.blocks.iter_mut().rev().find_map(|b| {
                if let Block::SeeAlso(l) = b {
                    Some(l)
                } else {
                    None
                }
            }) {
                Some(l) => l.extend(inline),
                None => t.blocks.push(Block::SeeAlso(inline)),
            }
        }
        let mut all = t.title.clone();
        for b in &t.blocks {
            all.push('\n');
            match b {
                Block::Heading(s) | Block::Para(s) | Block::Bullet(s) => all.push_str(s),
                Block::SeeAlso(links) => links.iter().for_each(|(text, _)| all.push_str(text)),
            }
        }
        t.haystack = all.replace("**", "").replace('`', "").to_lowercase();
    }
    out
}

/// `[text](#id)` becomes `**text**`; the links are gathered in `found`.
fn take_links(text: &str, found: &mut Vec<(String, String)>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let Some((inside, after)) = rest[start + 1..].split_once("](#") else {
            break;
        };
        let Some((id, tail)) = after.split_once(')') else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push_str(&format!("**{inside}**"));
        found.push((inside.to_string(), id.to_string()));
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn topic(id: &str) -> Option<&'static Topic> {
    topics().iter().find(|t| t.id == id)
}

/// A topic's title, or "Help" for an unknown one.
pub fn title(id: &str) -> &'static str {
    topic(id).map_or("Help", |t| t.title.as_str())
}

/// The window's state.
pub struct HelpUi {
    pub open: bool,
    topic: String,
    history: Vec<String>,
    search: String,
    /// A section to scroll to, once it is drawn.
    jump: Option<String>,
    /// The icon, for the About page (loaded when first shown).
    icon: Option<egui::TextureHandle>,
}

impl Default for HelpUi {
    fn default() -> Self {
        HelpUi {
            open: false,
            topic: "welcome".into(),
            history: Vec::new(),
            search: String::new(),
            jump: None,
            icon: None,
        }
    }
}

/// The About page's id: not a topic of help.md, drawn by `about`.
pub const ABOUT: &str = "about";
const LICENSE: &str = include_str!("../../../LICENSE");
/// The libraries and fonts built in, with their notices (made by scripts/third-party.py).
const THIRD_PARTY: &str = include_str!("../../../THIRD-PARTY-LICENSES.txt");

/// The About page: the icon, the version, where the source is, the license, and those of
/// what it is built with.
fn about(help: &mut HelpUi, ui: &mut egui::Ui) {
    let icon = help.icon.get_or_insert_with(|| {
        let img = image::load_from_memory_with_format(
            include_bytes!("../assets/icon-256.png"),
            image::ImageFormat::Png,
        )
        .map(|i| i.to_rgba8())
        .unwrap_or_default();
        let size = [img.width() as usize, img.height() as usize];
        ui.ctx().load_texture(
            "about-icon",
            egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()),
            egui::TextureOptions::LINEAR,
        )
    });
    let version = env!("CARGO_PKG_VERSION");
    ui.horizontal(|ui| {
        ui.add(egui::Image::new(&*icon).fit_to_exact_size(egui::vec2(96.0, 96.0)));
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.add_space(14.0);
            ui.label(RichText::new("PandEH").size(26.0).strong());
            ui.label(RichText::new(format!("Version {version}")).size(15.0));
            ui.weak("A gallery manager and reader for downloaded E-Hentai galleries.");
        });
    });
    ui.add_space(12.0);
    egui::Grid::new("about-facts")
        .num_columns(2)
        .spacing([16.0, 6.0])
        .show(ui, |ui| {
            ui.label("Source code");
            let url = env!("CARGO_PKG_REPOSITORY");
            ui.hyperlink_to(url, url);
            ui.end_row();
            ui.label("License");
            ui.label("MIT (below)");
            ui.end_row();
            ui.label("Built for");
            ui.label(format!(
                "{} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ));
            ui.end_row();
        });
    ui.add_space(6.0);
    if ui
        .button("Copy version")
        .on_hover_text("For a bug report: the version and the system it runs on")
        .clicked()
    {
        let gpu = crate::gpu::chosen().unwrap_or("graphics card not known");
        ui.ctx().copy_text(format!(
            "PandEH {version} ({} {}), {gpu}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    }

    ui.add_space(12.0);
    ui.label(RichText::new("License").size(16.0).strong());
    ui.add_space(2.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(LICENSE.trim()).monospace().size(12.0)).wrap());
    });
    ui.add_space(12.0);
    ui.label(RichText::new("Third-party software").size(16.0).strong());
    ui.add_space(2.0);
    ui.label("PandEH is built with the work of many others: egui, wgpu, SQLite, image, libwebp, jxl-oxide, ureq, rustls and more. All of it, with its copyright notices and licenses:");
    ui.add_space(2.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        // Thousands of lines: only those in view are drawn.
        static LINES: std::sync::LazyLock<Vec<&str>> =
            std::sync::LazyLock::new(|| THIRD_PARTY.lines().collect());
        let font = egui::FontId::monospace(12.0);
        let row = ui.fonts_mut(|f| f.row_height(&font));
        egui::ScrollArea::both()
            .id_salt("about-third-party")
            .max_height(320.0)
            .auto_shrink([false, true])
            .show_rows(ui, row, LINES.len(), |ui, rows| {
                for line in &LINES[rows] {
                    ui.add(egui::Label::new(RichText::new(*line).font(font.clone())).extend());
                }
            });
    });
}

impl HelpUi {
    fn go(&mut self, id: &str) {
        if self.topic != id {
            self.history
                .push(std::mem::replace(&mut self.topic, id.to_string()));
        }
        self.jump = None;
    }
}

impl App {
    /// Open Help on a topic (by its `{#id}`).
    pub fn open_help(&mut self, id: &str) {
        self.help.open = true;
        if topic(id).is_some() || id == ABOUT || id == crate::whatsnew::PAGE {
            self.help.go(id);
        }
    }

    /// F1: Help on the topic for what is on screen.
    pub fn help_here(&mut self) {
        let id = if self.help.open {
            // Pressed again: close it, as F1 toggles.
            self.help.open = false;
            return;
        } else if self.reader.is_some() && !(self.reader_window && self.in_main_window()) {
            "reader"
        } else if self.lookup.open {
            "lookup-view"
        } else if self.downloads.open {
            "downloads"
        } else if self.doubles.open && self.doubles.tab == crate::dupes_ui::DupeTab::Galleries {
            "dupes"
        } else if self.doubles.open && self.doubles.tab == crate::dupes_ui::DupeTab::Versions {
            "versions"
        } else if self.doubles.open && self.doubles.tab == crate::dupes_ui::DupeTab::Groups {
            "groups"
        } else if self.ai.open {
            "ai"
        } else if self.doubles.open {
            "doubles"
        } else if self.tools.settings_open {
            "settings"
        } else if self.tools.open {
            "tools"
        } else {
            "library"
        };
        self.open_help(id);
    }
}

/// A small "?" that opens a Help topic.
pub fn link(app: &mut App, ui: &mut egui::Ui, id: &str) {
    let title = topic(id).map_or("Help", |t| t.title.as_str());
    if ui
        .small_button("?")
        .on_hover_text(format!("Help: {title}"))
        .clicked()
    {
        app.open_help(id);
    }
}

/// Inline **bold** and `code`, wrapped to the width available.
pub fn rich(ui: &egui::Ui, text: &str, size: f32) -> LayoutJob {
    let normal = ui.visuals().text_color();
    let strong = ui.visuals().strong_text_color();
    let code_bg = ui.visuals().code_bg_color;
    let mut job = LayoutJob::default();
    job.wrap.max_width = ui.available_width();
    let (mut bold, mut code) = (false, false);
    let mut rest = text;
    loop {
        let next = [
            rest.find("**").map(|i| (i, 2)),
            rest.find('`').map(|i| (i, 1)),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|(i, _)| *i);
        let (end, marker) = next.unwrap_or((rest.len(), 0));
        if end > 0 {
            let format = if code {
                TextFormat {
                    font_id: FontId::monospace(size - 1.0),
                    color: normal,
                    background: code_bg,
                    ..Default::default()
                }
            } else {
                TextFormat {
                    font_id: crate::widgets::font(size),
                    color: if bold { strong } else { normal },
                    ..Default::default()
                }
            };
            job.append(&rest[..end], 0.0, format);
        }
        if marker == 0 {
            break;
        }
        if marker == 2 && !code {
            bold = !bold;
        } else if marker == 1 {
            code = !code;
        } else {
            // "**" inside code is text.
            job.append(
                "**",
                0.0,
                TextFormat {
                    font_id: FontId::monospace(size - 1.0),
                    color: normal,
                    background: code_bg,
                    ..Default::default()
                },
            );
        }
        rest = &rest[end + marker..];
    }
    job
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if app.bindings.pressed(ctx, crate::keys::Action::Help) {
        app.help_here();
    }
    if !app.help.open {
        return;
    }
    let mut open = true;
    let mut go: Option<String> = None;
    // The changelog's "Show this after an update" box, saved after the window.
    let mut save: Option<bool> = None;
    let screen = ctx.content_rect().size();
    egui::Window::new(format!("Help — PandEH {}", env!("CARGO_PKG_VERSION")))
        .id(egui::Id::unique("help-window"))
        .open(&mut open)
        .default_size([900.0, 640.0])
        .max_width(screen.x - 40.0)
        .max_height(screen.y - 40.0)
        .show(ctx, |ui| {
            let help = &mut app.help;
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!help.history.is_empty(), egui::Button::new("◀ Back"))
                    .clicked()
                {
                    if let Some(prev) = help.history.pop() {
                        help.topic = prev;
                        help.jump = None;
                    }
                }
                if ui.button("Contents").clicked() {
                    help.search.clear();
                    go = Some("welcome".into());
                }
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut help.search)
                        .hint_text("Search help")
                        .desired_width(240.0),
                );
                if !help.search.is_empty() && ui.small_button("✖").clicked() {
                    help.search.clear();
                }
                ui.separator();
                if ui
                    .selectable_label(help.topic == ABOUT, "About")
                    .on_hover_text("Version, source code and license")
                    .clicked()
                {
                    go = Some(ABOUT.into());
                }
            });
            ui.separator();

            // The About page is none of the topics: none is highlighted then.
            let current = if help.topic == ABOUT || help.topic == crate::whatsnew::PAGE {
                None
            } else {
                topic(&help.topic).or_else(|| topics().first())
            };
            egui::Panel::left("help-contents")
                .resizable(true)
                .default_size(230.0)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let words: Vec<String> = help
                                .search
                                .to_lowercase()
                                .split_whitespace()
                                .map(String::from)
                                .collect();
                            if words.is_empty() {
                                for t in topics() {
                                    let here = current.is_some_and(|c| c.id == t.id);
                                    if ui
                                        .selectable_label(here, RichText::new(&t.title).strong())
                                        .clicked()
                                    {
                                        go = Some(t.id.clone());
                                    }
                                    if here {
                                        for b in &t.blocks {
                                            if let Block::Heading(h) = b {
                                                ui.horizontal(|ui| {
                                                    ui.add_space(14.0);
                                                    if ui
                                                        .selectable_label(
                                                            false,
                                                            RichText::new(h).size(12.5),
                                                        )
                                                        .clicked()
                                                    {
                                                        help.jump = Some(h.clone());
                                                    }
                                                });
                                            }
                                        }
                                    }
                                }
                                ui.separator();
                                if ui
                                    .selectable_label(
                                        help.topic == ABOUT,
                                        RichText::new("About PandEH").strong(),
                                    )
                                    .clicked()
                                {
                                    go = Some(ABOUT.into());
                                }
                                if ui
                                    .selectable_label(
                                        help.topic == crate::whatsnew::PAGE,
                                        RichText::new("Changelog").strong(),
                                    )
                                    .clicked()
                                {
                                    go = Some(crate::whatsnew::PAGE.into());
                                }
                            } else {
                                let found: Vec<&Topic> = topics()
                                    .iter()
                                    .filter(|t| {
                                        words.iter().all(|w| t.haystack.contains(w.as_str()))
                                    })
                                    .collect();
                                ui.weak(match found.len() {
                                    0 => "No topic has all of those words.".to_string(),
                                    1 => "1 topic:".to_string(),
                                    n => format!("{n} topics:"),
                                });
                                for t in found {
                                    let here = current.is_some_and(|c| c.id == t.id);
                                    if ui.selectable_label(here, &t.title).clicked() {
                                        go = Some(t.id.clone());
                                    }
                                }
                            }
                        });
                });

            egui::CentralPanel::default().show(ui, |ui| {
                if help.topic == ABOUT {
                    egui::ScrollArea::vertical()
                        .id_salt("help-about")
                        .auto_shrink([false, false])
                        .show(ui, |ui| about(help, ui));
                    return;
                }
                if help.topic == crate::whatsnew::PAGE {
                    egui::ScrollArea::vertical()
                        .id_salt("help-changelog")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            crate::whatsnew::page(&mut app.whats_new, &mut save, ui)
                        });
                    return;
                }
                let Some(t) = current else { return };
                // Each topic opens at its top.
                egui::ScrollArea::vertical()
                    .id_salt(("help-topic", &t.id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.label(RichText::new(&t.title).size(22.0).strong());
                        ui.add_space(6.0);
                        for b in &t.blocks {
                            match b {
                                Block::Heading(h) => {
                                    ui.add_space(8.0);
                                    let r = ui.label(RichText::new(h).size(16.0).strong());
                                    if help.jump.as_deref() == Some(h.as_str()) {
                                        r.scroll_to_me(Some(egui::Align::TOP));
                                        help.jump = None;
                                    }
                                    ui.add_space(2.0);
                                }
                                Block::Para(p) => {
                                    ui.add(egui::Label::new(rich(ui, p, 14.0)).wrap());
                                    ui.add_space(6.0);
                                }
                                Block::Bullet(p) => {
                                    ui.horizontal_top(|ui| {
                                        ui.add_space(8.0);
                                        ui.label(RichText::new("•").size(14.0));
                                        ui.add(egui::Label::new(rich(ui, p, 14.0)).wrap());
                                    });
                                    ui.add_space(2.0);
                                }
                                Block::SeeAlso(links) => {
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new("See also:")
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                        for (text, id) in links {
                                            if ui.link(text).clicked() {
                                                go = Some(id.clone());
                                            }
                                        }
                                    });
                                }
                            }
                        }
                        ui.add_space(12.0);
                    });
            });
        });
    if let Some(id) = go {
        app.help.go(&id);
    }
    if let Some(on) = save {
        app.save_setting(crate::whatsnew::SHOW_SETTING, (on as u8).to_string());
    }
    if !open {
        app.help.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not up to date: run scripts/third-party.py.
    #[test]
    fn the_third_party_list_is_of_the_libraries_in_use() {
        let lock = include_str!("../../../Cargo.lock").replace("\r\n", "\n");
        let list = THIRD_PARTY.split_once("\nLIBRARIES\n").unwrap().1;
        let mut n = 0;
        for line in list.lines().skip(1).take_while(|l| !l.is_empty()) {
            let mut w = line.split_whitespace();
            let (name, version) = (w.next().unwrap(), w.next().unwrap());
            let entry = format!("name = \"{name}\"\nversion = \"{version}\"\n");
            assert!(
                lock.contains(&entry),
                "{name} {version} is not in Cargo.lock"
            );
            n += 1;
        }
        assert!(n > 200, "{n} libraries");
        // What the program names itself is in it.
        for name in include_str!("../../core/Cargo.toml")
            .lines()
            .chain(include_str!("../../lookup/Cargo.toml").lines())
            .take_while(|l| !l.starts_with("[dev-"))
            .filter_map(|l| l.split_once([' ', '.']).map(|(n, _)| n))
            .filter(|n| lock.contains(&format!("name = \"{n}\"\n")) && !n.starts_with("pandeh"))
        {
            assert!(list.contains(&format!("\n{name} ")), "{name} is not listed");
        }
    }

    #[test]
    fn every_topic_parses_and_every_link_leads_somewhere() {
        let all = topics();
        assert!(all.len() >= 15, "{} topics", all.len());
        let ids: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
        for t in all {
            assert!(!t.title.is_empty() && !t.blocks.is_empty(), "{}", t.id);
            for b in &t.blocks {
                if let Block::SeeAlso(links) = b {
                    assert!(!links.is_empty(), "{}: empty See also", t.id);
                    for (text, id) in links {
                        assert!(
                            ids.contains(&id.as_str()),
                            "{}: link {text} to missing #{id}",
                            t.id
                        );
                    }
                }
                if let Block::Para(p) | Block::Bullet(p) = b {
                    assert_eq!(
                        p.matches("**").count() % 2,
                        0,
                        "{}: unbalanced ** in {p}",
                        t.id
                    );
                    assert_eq!(
                        p.matches('`').count() % 2,
                        0,
                        "{}: unbalanced ` in {p}",
                        t.id
                    );
                    assert!(!p.contains("](#"), "{}: a link left in {p}", t.id);
                }
            }
        }
        // F1's context topics and the ? links used in the program all exist.
        for id in [
            "welcome",
            "library",
            "reader",
            "lookup-view",
            "downloads",
            "settings",
            "tools",
            "lookup",
            "renaming",
            "companion",
            "search",
            "tags",
            "privacy",
            "formats",
        ] {
            assert!(ids.contains(&id), "missing #{id}");
        }
    }
}
