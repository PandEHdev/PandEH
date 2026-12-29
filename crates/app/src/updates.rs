//! New versions of PandEH: whether there is one (Settings → General; looked for only when
//! asked, or once a day when that is turned on), and installing it with a click. Nothing is
//! downloaded or replaced without one. See pandeh_lookup::update for how a download is checked.

use crate::{App, Event};
use eframe::egui;
use pandeh_core::db;
use pandeh_lookup::update::{self, Release};
use std::time::{Duration, Instant};

/// "1": look for a new version by itself.
const SETTING: &str = "program_updates";
/// When it was last looked for (ms), so that starting PandEH often doesn't ask often.
const LOOKED_AT: &str = "program_updates_at";
const EVERY_MS: i64 = 24 * 60 * 60 * 1000;

/// Built by the release workflow. Any other build is somebody's own: it is told of releases,
/// but never replaced by one.
const RELEASE_BUILD: bool = option_env!("PANDEH_RELEASE").is_some();

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Looking,
    /// The newest release is this version or an older one.
    Newest,
    Found(Release),
    Getting(Release),
    /// In place; it runs from the next start.
    Installed(Release),
    /// What went wrong, and the release to try again with.
    Failed(String, Option<Release>),
}

#[derive(Default)]
pub struct Updates {
    pub enabled: bool,
    pub state: State,
    /// The window with what's new.
    pub open: bool,
    next: Option<Instant>,
}

/// Whether `release` is newer than the program that runs.
fn newer(release: &Release) -> bool {
    crate::whatsnew::parse_version(env!("CARGO_PKG_VERSION"))
        .is_none_or(|own| release.version > own)
}

fn mb(bytes: u64) -> String {
    format!("{:.0} MB", bytes as f64 / (1u64 << 20) as f64)
}

impl App {
    /// At startup: the setting, and the program an update replaced goes.
    pub fn start_updates(&mut self) {
        self.updates.enabled = db::get_setting(&self.conn, SETTING).is_some_and(|v| v == "1");
        std::thread::spawn(|| {
            // The program before may still be closing.
            std::thread::sleep(Duration::from_secs(5));
            if let Ok(exe) = std::env::current_exe() {
                update::clean_up(&exe);
            }
        });
    }

    /// With the setting on: once a day, a minute after starting at the earliest.
    pub fn maybe_look_for_update(&mut self, ctx: &egui::Context) {
        if !self.updates.enabled
            || !matches!(
                self.updates.state,
                State::Idle | State::Newest | State::Failed(_, None)
            )
        {
            return;
        }
        let next = *self
            .updates
            .next
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(60));
        let now = Instant::now();
        if now < next {
            ctx.request_repaint_after(next - now);
            return;
        }
        let looked: i64 = db::get_setting(&self.conn, LOOKED_AT)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let since = pandeh_core::now_ms() - looked;
        if (0..EVERY_MS).contains(&since) {
            self.updates.next = Some(now + Duration::from_millis((EVERY_MS - since) as u64));
            return;
        }
        self.updates.next = Some(now + Duration::from_millis(EVERY_MS as u64));
        self.look_for_update(ctx, false);
    }

    /// Ask GitHub for the newest release. `asked`: by a click, so the answer is shown.
    pub fn look_for_update(&mut self, ctx: &egui::Context, asked: bool) {
        if matches!(self.updates.state, State::Looking | State::Getting(_)) {
            return;
        }
        self.updates.state = State::Looking;
        self.save_setting(LOOKED_AT, pandeh_core::now_ms().to_string());
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let found = update::latest(&pandeh_lookup::net::Http::https_only());
            let _ = tx.send(Event::JobDone(Box::new(move |app, _| {
                app.updates.state = match found {
                    Ok(Some(r)) if newer(&r) => {
                        pandeh_core::log::info("app", format!("PandEH {} is out", r.name()));
                        app.updates.open |= asked;
                        State::Found(r)
                    }
                    Ok(_) => State::Newest,
                    Err(e) => {
                        pandeh_core::log::warn(
                            "app",
                            format!("Looking for a new version of PandEH failed: {e:#}"),
                        );
                        State::Failed(format!("Could not look for a new version: {e:#}"), None)
                    }
                };
            })));
            ctx.request_repaint();
        });
    }

    /// Download the release, check it and put it in this program's place.
    fn install_update(&mut self, ctx: &egui::Context, release: Release) {
        self.updates.state = State::Getting(release.clone());
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let done = (|| -> anyhow::Result<()> {
                let exe = std::env::current_exe()?;
                let zip = pandeh_lookup::net::Http::https_only().get_bytes(&release.url)?;
                update::install(&release, &zip, &exe)
            })();
            let _ = tx.send(Event::JobDone(Box::new(move |app, _| {
                app.updates.state = match done {
                    Ok(()) => {
                        pandeh_core::log::info(
                            "app",
                            format!("PandEH {} is installed, for the next start", release.name()),
                        );
                        State::Installed(release)
                    }
                    Err(e) => {
                        pandeh_core::log::warn("app", format!("Updating PandEH failed: {e:#}"));
                        State::Failed(format!("Not updated: {e:#}"), Some(release))
                    }
                };
            })));
            ctx.request_repaint();
        });
    }

    /// Close PandEH and open it again.
    pub(crate) fn restart(&mut self, ctx: &egui::Context) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        // --restarted: it waits for this one to close rather than showing it.
        match std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .arg("--restarted")
            .spawn()
        {
            // Really closed, also where closing the window only hides it.
            Ok(_) => self.quit(ctx),
            Err(e) => self.status = Some(format!("Could not start PandEH again: {e}")),
        }
    }
}

/// Settings → General → Updates.
pub fn setting(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if ui
        .checkbox(&mut app.updates.enabled, "Look for new versions of PandEH once a day")
        .on_hover_text("Asks GitHub, where PandEH is published, for the newest release; nothing about you or your library goes along. A new version shows as a button in the top bar. It is downloaded and installed only when you say so. Off: PandEH never looks by itself.")
        .changed()
    {
        app.save_setting(SETTING, (app.updates.enabled as u8).to_string());
        app.updates.next = None;
    }
    ui.horizontal_wrapped(|ui| {
        let busy = matches!(app.updates.state, State::Looking | State::Getting(_));
        if ui
            .add_enabled(!busy, egui::Button::new("Look now"))
            .on_hover_text("Ask GitHub for the newest release now")
            .clicked()
        {
            app.look_for_update(&ctx, true);
        }
        match app.updates.state.clone() {
            State::Idle => {
                ui.weak(format!("This is PandEH {}.", env!("CARGO_PKG_VERSION")));
            }
            State::Looking => {
                crate::widgets::spinner(ui);
                ui.label("Looking…");
            }
            State::Newest => {
                ui.label(format!(
                    "PandEH {} is the newest version.",
                    env!("CARGO_PKG_VERSION")
                ));
            }
            State::Found(r) | State::Getting(r) | State::Installed(r) => {
                ui.label(format!("PandEH {} is out.", r.name()));
                if ui.button("Show").clicked() {
                    app.updates.open = true;
                }
            }
            State::Failed(why, _) => {
                ui.colored_label(ui.visuals().warn_fg_color, why);
            }
        }
    });
}

/// In the top bar, once there is a new version.
pub fn button(app: &mut App, ui: &mut egui::Ui) {
    let (label, tip) = match &app.updates.state {
        State::Found(r) => (
            format!("Update to {}", r.name()),
            "A new version of PandEH: what's new in it, and installing it",
        ),
        State::Getting(_) => ("Updating…".to_string(), "The new version is downloading"),
        State::Installed(_) => (
            "Restart to update".to_string(),
            "The new version is in place, and runs once PandEH starts again",
        ),
        _ => return,
    };
    let text = egui::RichText::new(label).strong();
    if ui.button(text).on_hover_text(tip).clicked() {
        app.updates.open = true;
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.updates.open {
        return;
    }
    let state = app.updates.state.clone();
    let (State::Found(release)
    | State::Getting(release)
    | State::Installed(release)
    | State::Failed(_, Some(release))) = &state
    else {
        app.updates.open = false;
        return;
    };
    let mut open = true;
    let mut install = false;
    let mut restart = false;
    let screen = ctx.content_rect().size();
    egui::Window::new(format!("PandEH {}", release.name()))
        .id(egui::Id::unique("update-window"))
        .open(&mut open)
        .collapsible(false)
        .default_size([620.0, 420.0])
        .max_width(screen.x - 40.0)
        .max_height(screen.y - 40.0)
        .show(ctx, |ui| {
            ui.label(format!(
                "This is PandEH {}. Your library, settings and sign-ins stay as they are. An older version may not open them afterwards: export first (Tools → Backup & export) if you might go back.",
                env!("CARGO_PKG_VERSION")
            ));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                match &state {
                    State::Installed(_) => {
                        // Work that a restart would cut short is finished first.
                        let busy = app.long_job.what().or_else(|| {
                            app.tools
                                .busy
                                .then(|| "A tool is running".to_string())
                        });
                        let b = ui.add_enabled(busy.is_none(), egui::Button::new("Restart now"));
                        if b.on_hover_text("Closes PandEH and opens the new version. Or go on: it is used the next time PandEH starts")
                            .on_disabled_hover_text(format!("{}: wait until it is done", busy.unwrap_or_default()))
                            .clicked()
                        {
                            restart = true;
                        }
                        ui.label("It is installed, and runs from the next start.");
                    }
                    State::Getting(_) => {
                        crate::widgets::spinner(ui);
                        ui.label(format!("Downloading {}…", mb(release.size)));
                    }
                    _ if RELEASE_BUILD => {
                        if ui
                            .button(format!("Download and install ({})", mb(release.size)))
                            .on_hover_text("Downloads the release from GitHub, checks that it is the file listed there (its SHA-256), and puts its pandeh.exe in the place of this one. Nothing else in the folder is touched")
                            .clicked()
                        {
                            install = true;
                        }
                    }
                    _ => {
                        ui.label("This PandEH is a build of your own, not a release, so it isn't replaced from here.");
                    }
                }
                ui.hyperlink_to("The releases on GitHub", update::PAGE);
            });
            if let State::Failed(why, _) = &state {
                ui.colored_label(ui.visuals().warn_fg_color, why);
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let notes = format!("## {}\n{}", release.name(), release.notes);
                    for e in crate::whatsnew::parse(&notes) {
                        crate::whatsnew::draw(ui, &e.blocks);
                    }
                });
        });
    app.updates.open = open;
    if install {
        app.install_update(ctx, release.clone());
    }
    if restart {
        app.restart(ctx);
    }
}
