//! The setup wizard: shown on the first start on a computer with nothing set up yet, and
//! from Tools → Setup wizard. Every step can be skipped, and so can the whole wizard at any
//! point; what a step sets is saved as it is set, exactly as in Settings.

use crate::App;
use eframe::egui::{self, Color32};
use pandeh_core::db;

/// Set once the wizard has been finished or skipped: it then only opens from Tools.
const DONE_SETTING: &str = "setup_done";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Step {
    #[default]
    Welcome,
    Library,
    Lookup,
    SignIn,
    Browser,
    Upscalers,
    Done,
}

impl Step {
    // The browser companion before the lookup and sign-in: once it's installed, the sign-in
    // can come from the browser (Send sign-in to PandEH).
    const ALL: [Step; 7] = [
        Step::Welcome,
        Step::Library,
        Step::Browser,
        Step::Lookup,
        Step::SignIn,
        Step::Upscalers,
        Step::Done,
    ];

    fn title(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Library => "Library folders",
            Step::Lookup => "Online lookup",
            Step::SignIn => "Sign-in",
            Step::Browser => "Browser companion",
            Step::Upscalers => "Upscalers",
            Step::Done => "Done",
        }
    }

    fn index(self) -> usize {
        Step::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    fn next(self) -> Step {
        Step::ALL
            .get(self.index() + 1)
            .copied()
            .unwrap_or(Step::Done)
    }

    fn back(self) -> Step {
        Step::ALL[self.index().saturating_sub(1)]
    }
}

#[derive(Default)]
pub struct Wizard {
    pub open: bool,
    step: Step,
    /// Steps left with Next, and steps skipped (the latest of the two counts).
    passed: Vec<Step>,
    skipped: Vec<Step>,
    /// The download folder when the wizard opened.
    dir_before: String,
    /// Whether downloads followed the library's folder when the wizard opened.
    follow_before: bool,
    importing: bool,
    import_error: Option<String>,
    /// What setting up from an export did, for the last step.
    imported: Option<Vec<String>>,
}

/// What a setup import did, worded for the last step.
pub struct Imported {
    pub lines: Vec<String>,
}

impl App {
    /// The first start on this computer: nothing set up (no library folder) and the wizard
    /// never finished or skipped.
    pub fn maybe_open_wizard(&mut self) {
        if db::get_setting(&self.conn, DONE_SETTING).is_none() && self.roots.is_empty() {
            self.open_wizard();
        }
    }

    pub fn open_wizard(&mut self) {
        self.wizard = Wizard {
            open: true,
            dir_before: self.downloads.dir.clone(),
            follow_before: self.downloads.follow,
            ..Default::default()
        };
    }

    /// For screenshots: open at a step.
    pub fn open_wizard_at(&mut self, step: usize) {
        self.open_wizard();
        self.wizard.step = Step::ALL[step.min(Step::ALL.len() - 1)];
    }

    fn close_wizard(&mut self) {
        self.wizard.open = false;
        self.save_setting(DONE_SETTING, "1".to_string());
    }

    /// Set up from a library export, on the database thread.
    fn import_setup(&mut self, path: std::path::PathBuf) {
        self.wizard.importing = true;
        self.wizard.import_error = None;
        let (tx, ctx) = (self.events_tx.clone(), self.egui_ctx.clone());
        self.worker.run(move |conn| {
            let result = {
                let _running = pandeh_core::log::begin("tools", "Setting up from a library export");
                pandeh_core::export::import_setup_from(conn, &path).map_err(|e| format!("{e:#}"))
            };
            let result = result.map(|r| {
                let mut lines = Vec::new();
                let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
                if r.folders_added > 0 {
                    lines.push(format!("Added {}; the scan has started.", plural(r.folders_added, "library folder", "library folders")));
                }
                for f in &r.folders_missing {
                    lines.push(format!("Not found on this computer: {f}. Add it where it is now, in Library folders."));
                }
                if r.settings > 0 {
                    lines.push(format!("{} taken over; they apply from the next start of PandEH.", plural(r.settings, "setting", "settings")));
                }
                let g = &r.galleries;
                if g.matched > 0 {
                    lines.push(format!("Tags, ratings and progress brought in for {}.", plural(g.matched, "gallery", "galleries")));
                }
                if g.unmatched > 0 {
                    lines.push(format!(
                        "{} not found yet: their data is brought in as the scans find them.",
                        plural(g.unmatched, "gallery", "galleries")
                    ));
                }
                if lines.is_empty() {
                    lines.push("The file held nothing to bring in.".into());
                }
                pandeh_core::log::info("tools", format!("Set up from a library export: {}", lines.join(" ")));
                Imported { lines }
            });
            if let Err(e) = &result {
                pandeh_core::log::warn("tools", format!("Setting up from a library export failed: {e}"));
            }
            let _ = tx.send(crate::Event::SetupImported(result));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
    }

    /// The import finished: folders and galleries come in now, then on to the last step.
    pub fn setup_imported(&mut self, ctx: &egui::Context, result: Result<Imported, String>) {
        self.wizard.importing = false;
        match result {
            Ok(r) => {
                self.reload_roots();
                self.watch_roots(ctx);
                if !self.roots.is_empty() {
                    self.start_scan(ctx, false);
                }
                self.cards.clear();
                self.styles_changed(ctx);
                self.wizard.imported = Some(r.lines);
                // The rest of the steps came with the file.
                for s in [
                    Step::Library,
                    Step::Browser,
                    Step::Lookup,
                    Step::SignIn,
                    Step::Upscalers,
                ] {
                    self.wizard.skipped.retain(|x| *x != s);
                }
                self.wizard.step = Step::Done;
            }
            Err(e) => self.wizard.import_error = Some(e),
        }
    }

    /// Leaving a step: with Next (`keep`) or Skip.
    fn leave_step(&mut self, keep: bool) {
        let step = self.wizard.step;
        if step == Step::Library {
            if keep
                && (self.downloads.dir != self.wizard.dir_before
                    || self.downloads.follow != self.wizard.follow_before)
            {
                self.save_download_settings();
                self.wizard.dir_before = self.downloads.dir.clone();
                self.wizard.follow_before = self.downloads.follow;
            } else if !keep {
                self.downloads.dir = self.wizard.dir_before.clone();
                self.downloads.follow = self.wizard.follow_before;
            }
        }
        if step != Step::Welcome && step != Step::Done {
            self.wizard.passed.retain(|s| *s != step);
            self.wizard.skipped.retain(|s| *s != step);
            if keep {
                self.wizard.passed.push(step);
            } else {
                self.wizard.skipped.push(step);
            }
        }
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.wizard.open {
        return;
    }
    let mut open = true;
    let mut close = false;
    egui::Window::new("Setup wizard")
        .open(&mut open)
        .resizable(true)
        .default_size([820.0, 520.0])
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                // The steps, to go to any of them.
                ui.vertical(|ui| {
                    ui.set_width(170.0);
                    for s in Step::ALL {
                        let mark = if app.wizard.passed.contains(&s) {
                            "✔ "
                        } else if app.wizard.skipped.contains(&s) {
                            "– "
                        } else {
                            "   "
                        };
                        let resp = ui
                            .selectable_label(app.wizard.step == s, format!("{mark}{}", s.title()));
                        let resp = if app.wizard.skipped.contains(&s) {
                            resp.on_hover_text("Skipped")
                        } else {
                            resp
                        };
                        if resp.clicked() && s != app.wizard.step && !app.wizard.importing {
                            app.wizard.step = s;
                        }
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    let body_h = (ui.available_height() - 40.0).max(200.0);
                    egui::ScrollArea::vertical()
                        .max_height(body_h)
                        .auto_shrink([false, false])
                        .show(ui, |ui| step_body(app, ui));
                    ui.separator();
                    close = buttons(app, ui);
                });
            });
        });
    if !open || close {
        app.close_wizard();
    }
}

/// Back, Skip, Next (or Finish), and Skip setup. True when the wizard is to close.
fn buttons(app: &mut App, ui: &mut egui::Ui) -> bool {
    let step = app.wizard.step;
    let busy = app.wizard.importing;
    let mut close = false;
    ui.horizontal(|ui| {
        if step != Step::Welcome && ui.add_enabled(!busy, egui::Button::new("Back")).clicked() {
            app.wizard.step = step.back();
        }
        match step {
            Step::Welcome => {
                if ui.add_enabled(!busy, egui::Button::new("Start")).clicked() {
                    app.wizard.step = step.next();
                }
            }
            Step::Done => {
                if ui.button("Finish").clicked() {
                    close = true;
                }
            }
            _ => {
                if ui.button("Skip").on_hover_text("Leave this step as it was and go on").clicked() {
                    app.leave_step(false);
                    app.wizard.step = step.next();
                }
                if ui.button("Next").clicked() {
                    app.leave_step(true);
                    app.wizard.step = step.next();
                }
            }
        }
        if step != Step::Done {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let tip = "Close the wizard and keep the settings as they are now. It is in Tools → Setup wizard for later";
                if ui.add_enabled(!busy, egui::Button::new("Skip setup")).on_hover_text(tip).clicked() {
                    close = true;
                }
            });
        }
    });
    close
}

fn intro(ui: &mut egui::Ui, title: &str, text: &str) {
    ui.heading(title);
    ui.add(egui::Label::new(egui::RichText::new(text).weak()).wrap());
    ui.add_space(6.0);
}

fn step_body(app: &mut App, ui: &mut egui::Ui) {
    match app.wizard.step {
        Step::Welcome => welcome(app, ui),
        Step::Library => {
            intro(
                ui,
                "Library folders",
                "The folders that hold your galleries: folders of images, or .zip and .cbz archives, side by side or in artist folders. \
                 Tick Inbox for the folder new galleries arrive in: galleries there count as unread.",
            );
            crate::library::roots_body(app, ui);
            ui.separator();
            download_folder(app, ui);
        }
        Step::Lookup => {
            intro(
                ui,
                "Online lookup",
                "Finds each gallery on the sites below and brings in its tags, title and links, a few requests at a time so the sites are not \
                 strained. Matches it is unsure of wait for you to review. Pace, covers and the rest are in Settings → Lookup.",
            );
            crate::lookup_ui::wizard_step(app, ui);
        }
        Step::SignIn => {
            intro(
                ui,
                "Sign-in",
                "ExHentai needs your E-Hentai account; for the other sites it is optional (it lets lookup search your favorites, and \
                 downloads use your account). The values are kept in Windows Credential Manager, never in PandEH's files, and are \
                 sent only to their own site. With the browser companion installed, E-Hentai's and HentaiNexus's can come from the browser \
                 instead: PandEH Script Settings in the site's top bar → Send sign-in to PandEH.",
            );
            crate::lookup_ui::sign_in(app, ui);
            if let Some(msg) = app.tools.message.clone() {
                ui.add_space(4.0);
                ui.label(msg);
            }
        }
        Step::Browser => {
            intro(
                ui,
                "Browser companion",
                "A userscript for Tampermonkey or Violentmonkey: gallery pages show whether the gallery is in your library, and can send it \
                 here to download. Install it from here, then open any gallery page; the line below turns green once the script is set. \
                 It also brings your sign-in over: signed in on E-Hentai or HentaiNexus in the browser, click PandEH Script Settings in the \
                 site's top bar, then Send sign-in to PandEH (E-Hentai's covers ExHentai too), and the Sign-in step is done for that site.",
            );
            crate::companion_ui::settings(app, ui);
            ui.add_space(6.0);
            let s = app.companion.script_state(pandeh_core::now_ms());
            let color = match s.look {
                crate::companion_ui::Look::Armed => Color32::from_rgb(120, 200, 120),
                crate::companion_ui::Look::Off => Color32::GRAY,
                crate::companion_ui::Look::Failed => Color32::from_rgb(240, 120, 100),
                crate::companion_ui::Look::Warn => Color32::from_rgb(230, 180, 90),
            };
            ui.horizontal(|ui| {
                ui.label("Script:");
                ui.colored_label(color, s.text);
            });
            ui.add(egui::Label::new(egui::RichText::new(s.hover).weak()).wrap());
            // The status follows the browser checking in.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        Step::Upscalers => {
            intro(
                ui,
                "Neural upscalers",
                "Optional programs that sharpen small or blurry pages while you read. Each is downloaded from its GitHub release page \
                 (40-50 MB). Which one is used, and when, is in Settings → Reader.",
            );
            crate::tools::upscaler_installs(app, ui);
        }
        Step::Done => done(app, ui),
    }
}

fn welcome(app: &mut App, ui: &mut egui::Ui) {
    intro(
        ui,
        "Welcome to PandEH",
        "A few steps to set things up. Every step can be skipped, and so can all of them with Skip setup: everything here is also in \
         Settings, and this wizard stays in Tools → Setup wizard.",
    );
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("Moving from another computer? Set up from its library export instead (Tools → Backup & export there):");
        let tip = "Takes the library folders, settings, tags, ratings, collections and progress from the file, and skips the rest of the steps. \
                   Sign-ins are not in it.";
        if app.wizard.importing {
            crate::widgets::spinner(ui);
            ui.weak("importing…");
        } else if ui.button("Choose the export file").on_hover_text(tip).clicked() {
            if let Some(path) = crate::dialogs::pick_file("JSON", &["json"]) {
                app.import_setup(path);
            }
        }
    });
    if let Some(e) = &app.wizard.import_error {
        ui.colored_label(
            Color32::from_rgb(240, 120, 100),
            format!("Could not set up from that file: {e}"),
        );
    }
}

/// Where downloads go, asked with the library folders: Automatic (the first inbox, else the
/// first library folder, following them), or another folder.
fn download_folder(app: &mut App, ui: &mut egui::Ui) {
    use crate::downloads_ui::{outside_library, ALTERNATE, AUTOMATIC, OUTSIDE};
    let library = app.library_download_dir();
    if app.downloads.follow {
        app.downloads.dir = library.clone().unwrap_or_default();
    }
    ui.strong("Downloads");
    ui.horizontal(|ui| {
        ui.label("Save downloads to");
        ui.radio_value(&mut app.downloads.follow, true, AUTOMATIC.0)
            .on_hover_text(AUTOMATIC.1);
        ui.radio_value(&mut app.downloads.follow, false, ALTERNATE.0)
            .on_hover_text(ALTERNATE.1);
    });
    if app.downloads.follow {
        match &library {
            Some(dir) => ui.weak(dir.as_str()),
            None => ui.weak("Add a library folder above: downloads go to it (none are taken until there is one)."),
        };
    } else {
        ui.horizontal(|ui| {
            if ui.button("Browse").clicked() {
                if let Some(p) = crate::dialogs::pick_folder() {
                    app.downloads.dir = p.display().to_string();
                }
            }
            ui.add(
                egui::TextEdit::singleline(&mut app.downloads.dir)
                    .hint_text("A folder for downloads")
                    .desired_width(f32::INFINITY),
            );
        });
        if outside_library(&app.roots, &app.downloads.dir) {
            ui.colored_label(crate::lookup_ui::WARN, OUTSIDE);
        } else {
            ui.weak("Best inside a library folder, so the scan finds what is downloaded.");
        }
    }
    ui.weak("The rest is in Settings → Downloads.");
}

fn done(app: &mut App, ui: &mut egui::Ui) {
    intro(ui, "All set", "Everything here can be changed later in Settings, and this wizard is in Tools → Setup wizard.");
    if let Some(lines) = app.wizard.imported.clone() {
        ui.strong("From the export file");
        for l in lines {
            ui.label(format!("• {l}"));
        }
        ui.add_space(6.0);
    }
    crate::updates::setting(app, ui);
    ui.add_space(6.0);
    egui::Grid::new("wizard-summary")
        .num_columns(2)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            let mut roots: Vec<&db::Root> = app.roots.values().collect();
            roots.sort_by_key(|r| r.id);
            ui.label("Library folders");
            if roots.is_empty() {
                ui.weak("none yet (Settings → Library → Library folders)");
            } else {
                ui.label(
                    roots
                        .iter()
                        .map(|r| {
                            if r.role == db::RootRole::Inbox {
                                format!("{} (inbox)", r.name)
                            } else {
                                r.name.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            ui.end_row();
            ui.label("Downloads go to");
            if app.downloads.dir.trim().is_empty() {
                ui.weak("nowhere yet: add a library folder (Settings → Library → Library folders)");
            } else {
                ui.label(&app.downloads.dir);
            }
            ui.end_row();
            ui.label("Online lookup");
            if app.lookup.enabled {
                let sites: Vec<&str> = app
                    .lookup
                    .sites
                    .iter()
                    .filter(|e| e.enabled)
                    .map(|e| e.provider.name())
                    .collect();
                ui.label(if sites.is_empty() {
                    "on, but no site ticked".to_string()
                } else {
                    format!("on: {}", sites.join(", "))
                });
            } else {
                ui.weak("off");
            }
            ui.end_row();
            ui.label("Signed in to");
            let sites: Vec<(&'static str, &'static str)> = app
                .lookup
                .sites
                .iter()
                .map(|e| (e.provider.site(), e.provider.name()))
                .collect();
            let signed: Vec<&str> = sites
                .into_iter()
                .filter(|(site, _)| app.signed_in(site))
                .map(|(_, name)| name)
                .collect();
            if signed.is_empty() {
                ui.weak("no site");
            } else {
                ui.label(signed.join(", "));
            }
            ui.end_row();
            ui.label("Browser companion");
            let s = app.companion.script_state(pandeh_core::now_ms());
            ui.label(if app.companion.enabled {
                format!("on, port {} (script {})", app.companion.port, s.text)
            } else {
                "off".to_string()
            });
            ui.end_row();
            ui.label("Upscalers");
            let found: Vec<&str> = pandeh_core::upscale::Upscaler::ALL
                .into_iter()
                .enumerate()
                .skip(1)
                .filter(|(i, _)| app.upscalers_found[*i])
                .map(|(_, u)| u.label())
                .collect();
            if found.is_empty() {
                ui.weak("none installed");
            } else {
                ui.label(found.join(", "));
            }
            ui.end_row();
            if !app.wizard.skipped.is_empty() {
                ui.label("Skipped");
                let mut skipped = app.wizard.skipped.clone();
                skipped.sort_by_key(|s| s.index());
                ui.weak(
                    skipped
                        .iter()
                        .map(|s| s.title())
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                ui.end_row();
            }
        });
    ui.add_space(8.0);
    if ui.button("Getting started in Help").clicked() {
        app.open_help("getting-started");
    }
}
