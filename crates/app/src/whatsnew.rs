//! Help → Changelog, and what's new: after an update, Help opens on the
//! changelog with the versions since the one last run marked new. Settings →
//! General → When PandEH starts turns that off.
//!
//! The text is `CHANGELOG.md`, built into the program. Each `## X.Y.Z — Title`
//! starts a version; `- ` (and an indented `  - `) are bullets, and other lines
//! paragraphs, with `**bold**` and `` `code` `` inline as in Help.

use crate::App;
use eframe::egui::{self, RichText};
use pandeh_core::db;
use std::sync::OnceLock;

const TEXT: &str = include_str!("../../../CHANGELOG.md");
/// The version last run (written at every start).
const SEEN_SETTING: &str = "seen_version";
/// "0" turns the window off.
pub const SHOW_SETTING: &str = "whats_new";

pub enum Block {
    Para(String),
    Bullet(String),
    SubBullet(String),
}

pub struct Entry {
    pub version: (u32, u32, u32),
    pub heading: String,
    pub blocks: Vec<Block>,
}

pub use pandeh_lookup::update::parse_version;

pub fn parse(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut open: Option<Block> = None;
    fn close(out: &mut [Entry], open: &mut Option<Block>) {
        if let (Some(b), Some(e)) = (open.take(), out.last_mut()) {
            e.blocks.push(b);
        }
    }
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            close(&mut out, &mut open);
            let number = rest.split_whitespace().next().unwrap_or("");
            if let Some(version) = parse_version(number) {
                out.push(Entry {
                    version,
                    heading: rest.trim().to_string(),
                    blocks: Vec::new(),
                });
            }
            continue;
        }
        // The text before the first version (the file's own heading) is not shown.
        if out.is_empty() {
            continue;
        }
        let trimmed = line.trim();
        if let Some(rest) = line.strip_prefix("- ") {
            close(&mut out, &mut open);
            open = Some(Block::Bullet(rest.trim().to_string()));
        } else if line.starts_with(' ') && trimmed.starts_with("- ") {
            close(&mut out, &mut open);
            open = Some(Block::SubBullet(trimmed[2..].trim().to_string()));
        } else if trimmed.is_empty() || trimmed.starts_with('#') {
            close(&mut out, &mut open);
        } else {
            match &mut open {
                Some(Block::Para(p)) | Some(Block::Bullet(p)) | Some(Block::SubBullet(p)) => {
                    p.push(' ');
                    p.push_str(trimmed);
                }
                None => open = Some(Block::Para(trimmed.to_string())),
            }
        }
    }
    close(&mut out, &mut open);
    out
}

fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| parse(TEXT))
}

/// What to show at a start: the entries after `seen` up to `current`, newest
/// first. None when there is nothing new (the same version, or an older one).
pub fn since(all: &[Entry], seen: (u32, u32, u32), current: (u32, u32, u32)) -> Vec<usize> {
    all.iter()
        .enumerate()
        .filter(|(_, e)| e.version > seen && e.version <= current)
        .map(|(i, _)| i)
        .collect()
}

fn current() -> (u32, u32, u32) {
    parse_version(env!("CARGO_PKG_VERSION")).unwrap_or_default()
}

/// The Help page's id: not a topic of help.md, drawn by `page`.
pub const PAGE: &str = "changelog";

#[derive(Default)]
pub struct WhatsNew {
    /// Open Help on the changelog after an update (Settings).
    pub enabled: bool,
    /// The version run before this start, when this start is an update.
    from: Option<String>,
    /// The entries new since then (indexes into the changelog).
    new: Vec<usize>,
}

impl App {
    /// At startup: note this version, and after an update open Help's Changelog.
    pub fn maybe_open_whats_new(&mut self, first_start: bool) {
        self.whats_new.enabled = db::get_setting(&self.conn, SHOW_SETTING).is_none_or(|s| s != "0");
        let now = env!("CARGO_PKG_VERSION");
        let seen = db::get_setting(&self.conn, SEEN_SETTING);
        if seen.as_deref() != Some(now) {
            self.save_setting(SEEN_SETTING, now.to_string());
        }
        if first_start {
            return;
        }
        let new: Vec<usize> = match seen.as_deref().and_then(parse_version) {
            Some(v) => since(entries(), v, current()),
            // A library from before PandEH noted its version: the last version only.
            None if seen.is_none() => entries()
                .iter()
                .position(|e| e.version == current())
                .into_iter()
                .collect(),
            None => Vec::new(),
        };
        if !new.is_empty() {
            self.whats_new.from = seen;
            self.whats_new.new = new;
            if self.whats_new.enabled {
                self.open_help(PAGE);
            }
        }
    }

    /// For screenshots: Help's Changelog as after an update from `from`.
    pub fn open_whats_new_since(&mut self, from: &str) {
        self.whats_new.enabled = true;
        self.whats_new.new = parse_version(from)
            .map(|v| since(entries(), v, current()))
            .unwrap_or_default();
        self.whats_new.from = Some(from.to_string());
        self.open_help(PAGE);
    }
}

/// Settings → General → When PandEH starts.
pub fn setting(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut app.whats_new.enabled, "Show what's new after an update")
            .on_hover_text("The first start of a new version opens Help on the changelog, with the versions since the one you ran before marked new.")
            .changed()
        {
            app.save_setting(SHOW_SETTING, (app.whats_new.enabled as u8).to_string());
        }
        if ui.small_button("Changelog").on_hover_text("Help → Changelog").clicked() {
            app.open_help(PAGE);
        }
    });
}

/// Help → Changelog: every version, newest first; after an update, those since
/// the version run before are marked new.
pub fn page(w: &mut WhatsNew, save: &mut Option<bool>, ui: &mut egui::Ui) {
    ui.label(RichText::new("Changelog").size(22.0).strong());
    ui.add_space(4.0);
    if let Some(from) = w.from.as_deref().filter(|_| !w.new.is_empty()) {
        ui.label(format!(
            "Updated to {} from {from}. The versions marked new came out since.",
            env!("CARGO_PKG_VERSION")
        ));
    } else if !w.new.is_empty() {
        ui.label(format!("Updated to {}.", env!("CARGO_PKG_VERSION")));
    }
    if ui
        .checkbox(&mut w.enabled, "Show this after an update")
        .changed()
    {
        *save = Some(w.enabled);
    }
    ui.add_space(4.0);
    ui.separator();
    for (i, e) in entries().iter().enumerate() {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&e.heading).size(17.0).strong());
            if w.new.contains(&i) {
                ui.label(
                    RichText::new(" New ")
                        .strong()
                        .color(ui.visuals().strong_text_color())
                        .background_color(ui.visuals().selection.bg_fill),
                );
            }
        });
        ui.add_space(4.0);
        draw(ui, &e.blocks);
    }
    ui.add_space(12.0);
}

/// A version's text.
pub fn draw(ui: &mut egui::Ui, blocks: &[Block]) {
    for b in blocks {
        let (indent, text, dot) = match b {
            Block::Para(p) => {
                ui.add(egui::Label::new(crate::help::rich(ui, p, 14.0)).wrap());
                ui.add_space(6.0);
                continue;
            }
            Block::Bullet(p) => (8.0, p, "•"),
            Block::SubBullet(p) => (26.0, p, "◦"),
        };
        ui.horizontal_top(|ui| {
            ui.add_space(indent);
            ui.label(RichText::new(dot).size(14.0));
            ui.add(egui::Label::new(crate::help::rich(ui, text, 14.0)).wrap());
        });
        ui.add_space(3.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# Changelog\n\nIntro text.\n\n## 0.12.1 — Fix\n\n- **One**: a\nsecond line.\n  - nested\n\n## 0.12.0 — Koakuma\n\nA paragraph.\n\n- Two\n\n## 0.11.36 — Old\n\n- Three\n";

    #[test]
    fn versions_and_blocks_are_read() {
        let e = parse(SAMPLE);
        assert_eq!(
            e.iter().map(|e| e.version).collect::<Vec<_>>(),
            vec![(0, 12, 1), (0, 12, 0), (0, 11, 36)]
        );
        assert_eq!(e[0].heading, "0.12.1 — Fix");
        assert!(matches!(&e[0].blocks[0], Block::Bullet(s) if s == "**One**: a second line."));
        assert!(matches!(&e[0].blocks[1], Block::SubBullet(s) if s == "nested"));
        assert!(matches!(&e[1].blocks[0], Block::Para(s) if s == "A paragraph."));
    }

    #[test]
    fn the_changelog_starts_with_this_version() {
        // A later one would never open after an update, nor be marked new.
        assert_eq!(entries()[0].version, current());
        assert!(entries().windows(2).all(|e| e[0].version > e[1].version));
    }

    #[test]
    fn only_the_versions_since_the_last_run_are_shown() {
        let e = parse(SAMPLE);
        assert_eq!(since(&e, (0, 11, 36), (0, 12, 1)), vec![0, 1]);
        assert_eq!(since(&e, (0, 12, 0), (0, 12, 0)), Vec::<usize>::new());
        // Going back to an older version shows nothing.
        assert_eq!(since(&e, (0, 12, 1), (0, 12, 0)), Vec::<usize>::new());
    }

    #[test]
    fn the_built_in_changelog_has_this_version() {
        assert!(
            entries().iter().any(|e| e.version == current()),
            "CHANGELOG.md needs a ## {} entry",
            env!("CARGO_PKG_VERSION")
        );
    }
}
