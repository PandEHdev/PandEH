//! Settings for the browser companion, and keeping its listener running.

use crate::{App, Event};
use eframe::egui;
use pandeh_lookup::companion;

#[derive(Default)]
pub struct CompanionUi {
    pub enabled: bool,
    /// Mark the galleries you have on the sites' listing pages (read by the server per request).
    pub marks: bool,
    pub port: u16,
    pub key: String,
    pub server: Option<companion::Server>,
    /// Why it is not listening, if it should be.
    error: Option<String>,
    /// Installed browsers (name, program), found when first needed.
    browsers: Option<Vec<(String, String)>>,
    /// The browser links open in (its program), or None for the system's default.
    pub link_browser: Option<String>,
    /// "New key" clicked once, waiting for the second click.
    confirm_new_key: bool,
    /// Torrent downloads being checked (in the background: reading every piece back takes a while).
    matching: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl App {
    /// Torrents handed to the torrent client: link their downloads once complete, checked
    /// piece by piece on a thread of its own (the files may be on a network share).
    fn match_torrents(&mut self) {
        use std::sync::atomic::Ordering;
        if self.companion.matching.swap(true, Ordering::SeqCst) {
            return;
        }
        let (tx, ctx, db_path, matching) = (
            self.events_tx.clone(),
            self.egui_ctx.clone(),
            self.db_path.clone(),
            self.companion.matching.clone(),
        );
        std::thread::spawn(move || {
            let n = match pandeh_core::db::open(&db_path).and_then(|conn| {
                pandeh_lookup::torrents::match_downloads(
                    &conn,
                    Some(&pandeh_lookup::torrents::feed_dir()),
                    pandeh_core::now_ms(),
                )
            }) {
                Ok(n) => n,
                Err(e) => {
                    pandeh_core::log::warn(
                        "browser",
                        format!("Linking torrent downloads failed: {e:#}"),
                    );
                    0
                }
            };
            matching.store(false, Ordering::SeqCst);
            if n > 0 {
                let _ = tx.send(Event::TorrentsLinked(n));
                if let Some(c) = &ctx {
                    c.request_repaint();
                }
            }
        });
    }

    pub fn torrents_linked(&mut self, n: usize) {
        self.status = Some(format!(
            "Linked {n} torrent download{} sent from the browser",
            if n == 1 { "" } else { "s" }
        ));
        self.cards.clear();
        self.tags_changed_all();
    }

    pub fn load_companion(&mut self) {
        let get = |k: &str| pandeh_core::db::get_setting(&self.conn, k);
        self.companion.enabled = get("companion_enabled").is_some_and(|s| s == "1");
        self.companion.marks = get(companion::MARKS_SETTING).is_none_or(|s| s != "0");
        self.companion.link_browser = get("link_browser").filter(|b| !b.trim().is_empty());
        self.companion.port = get("companion_port")
            .and_then(|s| s.parse().ok())
            .unwrap_or(companion::DEFAULT_PORT);
        self.companion.key = get("companion_key")
            .filter(|k| k.len() >= 16)
            .unwrap_or_default();
        if self.companion.key.is_empty() {
            self.companion.key = companion::new_key();
            self.save_setting("companion_key", self.companion.key.clone());
        }
        self.restart_companion();
    }

    /// Start (or stop) listening to match the settings.
    pub fn restart_companion(&mut self) {
        self.companion.server = None;
        self.companion.error = None;
        if !self.companion.enabled {
            return;
        }
        let tx = self.events_tx.clone();
        let ctx = self.egui_ctx.clone();
        let (tx2, ctx2) = (tx.clone(), ctx.clone());
        let open = move |id: i64, focus: bool| {
            let _ = tx2.send(Event::OpenFromBrowser(id, focus));
            if let Some(ctx) = &ctx2 {
                ctx.request_repaint();
            }
        };
        match companion::serve(
            self.db_path.clone(),
            self.companion.port,
            self.companion.key.clone(),
            move |msg| {
                let _ = tx.send(Event::Message(msg));
                let _ = tx.send(Event::DataChanged);
                if let Some(ctx) = &ctx {
                    ctx.request_repaint();
                }
            },
            open,
        ) {
            Ok(s) => self.companion.server = Some(s),
            Err(e) => {
                let msg = format!("Could not listen on port {}: {e}", self.companion.port);
                pandeh_core::log::error("browser", msg.clone());
                self.companion.error = Some(msg);
            }
        }
    }

    fn install_link(&self) -> String {
        format!(
            "http://127.0.0.1:{}/pandeh.user.js?key={}",
            self.companion.port, self.companion.key
        )
    }

    /// After a scan: link downloads whose gallery page was sent from the browser.
    pub fn link_waiting_downloads(&mut self) {
        self.match_torrents();
        match companion::match_pending(&self.conn, pandeh_core::now_ms()) {
            Ok(n) if n > 0 => {
                self.status = Some(format!(
                    "Linked {n} new download{} sent from the browser",
                    if n == 1 { "" } else { "s" }
                ));
                self.cards.clear();
                self.tags_changed_all();
                // Older copies of newer versions may have been marked for deletion.
                self.refresh_queued();
            }
            Ok(_) => {}
            Err(e) => pandeh_core::log::warn(
                "browser",
                format!("Linking waiting downloads failed: {e:#}"),
            ),
        }
    }
}

/// The userscript manager suggested, an open source one: its own site has it for every browser.
const VIOLENTMONKEY: &str = "https://violentmonkey.github.io/";

/// The section in Settings.
pub fn settings(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.strong("Browser companion");
        crate::help::link(app, ui, "companion");
    });
    let mut restart = false;
    ui.horizontal(|ui| {
        if ui.checkbox(&mut app.companion.enabled, "Listen for the browser companion").changed() {
            app.save_setting("companion_enabled", (app.companion.enabled as u8).to_string());
            restart = true;
        }
        ui.label("on port");
        let mut port = app.companion.port as i64;
        if ui.add(egui::DragValue::new(&mut port).range(1024..=65535)).changed() {
            app.companion.port = port as u16;
            app.save_setting("companion_port", app.companion.port.to_string());
            restart = true;
        }
        let tip = "A free port picked at random, for when another program uses this one. The installed script stops working until it is installed again from here";
        if ui.button("Random port").on_hover_text(tip).clicked() {
            if let Some(p) = free_port(app.companion.port) {
                app.companion.port = p;
                app.save_setting("companion_port", p.to_string());
                restart = true;
            }
        }
    });
    if ui
        .checkbox(&mut app.companion.marks, "Mark the galleries you have on listing pages")
        .on_hover_text(
            "On search results, the front page and other lists of galleries: a green \"In library\" on those linked to a gallery here, \
             an amber \"Likely\" on those with the same title as one here (the copies other sites make of E-Hentai's galleries). \
             Needs the script from version 0.12.1 or later.",
        )
        .changed()
    {
        app.save_setting(companion::MARKS_SETTING, (app.companion.marks as u8).to_string());
    }
    if let Some(e) = &app.companion.error {
        ui.colored_label(egui::Color32::from_rgb(240, 120, 100), e);
    }
    // Shown even while off: installing turns listening on, since the script is served from here.
    // (browser program, or None for the default browser)
    let mut install: Option<Option<String>> = None;
    let mut copy = false;
    if app.companion.error.is_none() {
        ui.horizontal(|ui| {
            // With several browsers installed, the user picks the one with the script manager.
            let browsers = app.companion.browsers.get_or_insert_with(crate::browsers::installed).clone();
            let hint = "Opens the script in the browser, where your userscript manager offers to install it. The port and key are already in it.";
            if browsers.len() > 1 {
                ui.menu_button("Install Userscript", |ui| {
                    for (name, exe) in &browsers {
                        if ui.button(name).clicked() {
                            install = Some(Some(exe.clone()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("The default browser").clicked() {
                        install = Some(None);
                        ui.close();
                    }
                })
                .response
                .on_hover_text(hint);
            } else if ui.button("Install Userscript").on_hover_text(hint).clicked() {
                install = Some(app.companion.link_browser.clone().or_else(|| browsers.first().map(|b| b.1.clone())));
            }
            if ui.button("Copy install link").clicked() {
                copy = true;
            }
            let tip = "The installed script stops working until it is installed again from here";
            if !app.companion.enabled {
                app.companion.confirm_new_key = false;
            } else if app.companion.confirm_new_key {
                // Asked first: a new key breaks the script already installed.
                if ui.button(egui::RichText::new("Make a new key?").color(egui::Color32::from_rgb(240, 120, 100))).on_hover_text(tip).clicked() {
                    app.companion.key = companion::new_key();
                    app.save_setting("companion_key", app.companion.key.clone());
                    app.companion.confirm_new_key = false;
                    restart = true;
                }
                if ui.button("Cancel").clicked() {
                    app.companion.confirm_new_key = false;
                }
            } else if ui.button("New key").on_hover_text(tip).clicked() {
                app.companion.confirm_new_key = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.weak("A userscript manager is required: try");
            ui.hyperlink_to("Violentmonkey", VIOLENTMONKEY)
                .on_hover_text(VIOLENTMONKEY);
            ui.weak("or any other one of your choosing");
        });
    }
    if app.companion.enabled && app.companion.error.is_none() {
        waiting_list(app, ui);
    }
    if (install.is_some() || copy) && !app.companion.enabled {
        app.companion.enabled = true;
        app.save_setting("companion_enabled", "1".to_string());
        restart = true;
    }
    if restart {
        app.restart_companion();
    }
    if app.companion.error.is_none() {
        if let Some(exe) = install {
            crate::browsers::open(&app.install_link(), exe.as_deref());
        }
        if copy {
            ui.ctx().copy_text(app.install_link());
        }
    }
}

/// The browser links open in: hyperlinks, gallery pages, the userscript install.
pub fn links_setting(app: &mut App, ui: &mut egui::Ui) {
    let browsers = app
        .companion
        .browsers
        .get_or_insert_with(crate::browsers::installed)
        .clone();
    let current = app.companion.link_browser.clone();
    let name_of = |exe: &str| {
        browsers
            .iter()
            .find(|b| b.1.eq_ignore_ascii_case(exe))
            .map_or_else(|| exe.to_string(), |b| b.0.clone())
    };
    let shown = current
        .as_deref()
        .map_or_else(|| "The system's default browser".to_string(), name_of);
    let mut chosen: Option<Option<String>> = None;
    ui.horizontal(|ui| {
        ui.label("Open links in");
        egui::ComboBox::from_id_salt("link_browser")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current.is_none(), "The system's default browser")
                    .clicked()
                {
                    chosen = Some(None);
                }
                for (name, exe) in &browsers {
                    if ui
                        .selectable_label(
                            current
                                .as_deref()
                                .is_some_and(|c| c.eq_ignore_ascii_case(exe)),
                            name,
                        )
                        .clicked()
                    {
                        chosen = Some(Some(exe.clone()));
                    }
                }
            });
    });
    if current
        .as_deref()
        .is_some_and(|c| !std::path::Path::new(c).exists())
    {
        ui.colored_label(
            egui::Color32::from_rgb(240, 120, 100),
            "That browser is no longer installed; links open in the default one.",
        );
    }
    if let Some(choice) = chosen {
        app.companion.link_browser = choice;
        app.save_setting(
            "link_browser",
            app.companion.link_browser.clone().unwrap_or_default(),
        );
    }
}

/// Galleries the browser reported (Archive Download, "Send to PandEH") whose
/// download has not turned up in the library yet, with a way to clear them.
/// Torrents handed to the torrent client and not downloaded yet, in the Downloads view.
/// Room at a waiting list's right end for its ✖.
const CROSS_W: f32 = 34.0;

/// One row of a waiting list: its cells, a click opens the gallery's page (in the browser
/// chosen in Settings), and ✖ at the right end. True when ✖ was clicked.
fn link_row(ui: &mut egui::Ui, cells: &[(String, f32, f32, egui::Color32)], url: &str) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::click());
    crate::lookup_ui::paint_row(ui, rect, false, resp.hovered(), cells);
    let resp = resp
        .on_hover_text(url)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
    let at = egui::Rect::from_min_max(egui::pos2(rect.max.x - CROSS_W, rect.min.y), rect.max);
    ui.put(at.shrink(1.0), egui::Button::new("✖").small())
        .on_hover_text("Stop waiting for this one")
        .clicked()
}

pub fn torrents_list(app: &mut App, ui: &mut egui::Ui) {
    let waiting =
        pandeh_lookup::torrents::waiting(&app.conn, pandeh_core::now_ms()).unwrap_or_default();
    if waiting.is_empty() {
        return;
    }
    let mut forget: Option<Option<String>> = None;
    egui::CollapsingHeader::new(format!("{} torrent{} handed to your torrent client, waiting for the download", waiting.len(), if waiting.len() == 1 { "" } else { "s" }))
        .id_salt("torrents_waiting")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("Clear the list").on_hover_text("Stop waiting for all of them (and take them off the feed). Your torrent client is not touched.").clicked() {
                    forget = Some(None);
                }
            });
            use crate::widgets::Col;
            const COLS: [Col; 4] = [
                Col { label: "Sent", width: 130.0, flex: false, sort: Some(false), hide: false },
                Col { label: "Torrent", width: 300.0, flex: true, sort: Some(true), hide: false },
                Col { label: "Size", width: 90.0, flex: false, sort: Some(false), hide: false },
                Col { label: "Note", width: 200.0, flex: false, sort: Some(true), hide: false },
            ];
            let (places, sort) = ui.allocate_ui(egui::vec2((ui.available_width() - CROSS_W).max(200.0), 20.0), |ui| app.list_header(ui, "torrents-waiting", &COLS)).inner;
            let note = |w: &pandeh_lookup::torrents::Waiting| {
                let mut n = Vec::new();
                if w.outdated {
                    n.push("outdated torrent");
                }
                if w.fetched_at > 0 {
                    n.push("taken from the feed");
                }
                n.join(" · ")
            };
            let mut rows: Vec<&pandeh_lookup::torrents::Waiting> = waiting.iter().collect();
            if let Some((col, high_first)) = sort {
                rows.sort_by(|a, b| {
                    let o = match col {
                        0 => a.added_at.cmp(&b.added_at),
                        1 => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                        2 => a.size.cmp(&b.size),
                        _ => note(a).cmp(&note(b)),
                    };
                    if high_first { o.reverse() } else { o }
                });
            }
            let (link, weak) = (ui.visuals().hyperlink_color, ui.visuals().weak_text_color());
            egui::ScrollArea::vertical().id_salt("torrents_waiting_list").max_height(220.0).show(ui, |ui| {
                for w in rows {
                    let cells = [
                        (pandeh_core::log::stamp(w.added_at), places[0].0, places[0].1, weak),
                        (w.name.clone(), places[1].0, places[1].1, link),
                        (format!("{:.1} MiB", w.size as f64 / 1_048_576.0), places[2].0, places[2].1, weak),
                        (note(w), places[3].0, places[3].1, weak),
                    ];
                    if link_row(ui, &cells, &w.gallery_url) {
                        forget = Some(Some(w.hash.clone()));
                    }
                }
            });
        });
    if let Some(which) = forget {
        let n = pandeh_lookup::torrents::forget(
            &app.conn,
            which.as_deref(),
            &pandeh_lookup::torrents::feed_dir(),
        )
        .unwrap_or(0);
        app.status = Some(format!(
            "Stopped waiting for {n} torrent download{}.",
            if n == 1 { "" } else { "s" }
        ));
    }
}

pub fn waiting_list(app: &mut App, ui: &mut egui::Ui) {
    let waiting = companion::waiting(&app.conn).unwrap_or_default();
    if waiting.is_empty() {
        return;
    }
    let mut forget: Option<Option<String>> = None;
    egui::CollapsingHeader::new(format!(
        "{} sent from the browser, waiting for their download",
        waiting.len()
    ))
    .id_salt("companion_waiting")
    .show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui
                .small_button("Clear the list")
                .on_hover_text(
                    "Stop waiting for all of them. Downloads already queued are not touched.",
                )
                .clicked()
            {
                forget = Some(None);
            }
        });
        use crate::widgets::Col;
        const COLS: [Col; 2] = [
            Col {
                label: "Sent",
                width: 130.0,
                flex: false,
                sort: Some(false),
                hide: false,
            },
            Col {
                label: "Gallery",
                width: 300.0,
                flex: true,
                sort: Some(true),
                hide: false,
            },
        ];
        let (places, sort) = ui
            .allocate_ui(
                egui::vec2((ui.available_width() - CROSS_W).max(200.0), 20.0),
                |ui| app.list_header(ui, "companion-waiting", &COLS),
            )
            .inner;
        let shown = |(url, title, _): &(String, String, i64)| {
            if title.is_empty() {
                url.clone()
            } else {
                title.clone()
            }
        };
        let mut rows: Vec<&(String, String, i64)> = waiting.iter().collect();
        if let Some((col, high_first)) = sort {
            rows.sort_by(|a, b| {
                let o = if col == 0 {
                    a.2.cmp(&b.2)
                } else {
                    shown(a).to_lowercase().cmp(&shown(b).to_lowercase())
                };
                if high_first {
                    o.reverse()
                } else {
                    o
                }
            });
        }
        let (link, weak) = (ui.visuals().hyperlink_color, ui.visuals().weak_text_color());
        egui::ScrollArea::vertical()
            .id_salt("companion_waiting_list")
            .max_height(220.0)
            .show(ui, |ui| {
                for row in rows {
                    let cells = [
                        (
                            pandeh_core::log::stamp(row.2),
                            places[0].0,
                            places[0].1,
                            weak,
                        ),
                        (shown(row), places[1].0, places[1].1, link),
                    ];
                    if link_row(ui, &cells, &row.0) {
                        forget = Some(Some(row.0.clone()));
                    }
                }
            });
    });
    if let Some(which) = forget {
        let n = companion::forget_waiting(&app.conn, which.as_deref()).unwrap_or(0);
        app.status = Some(format!(
            "Stopped waiting for {n} gallery page{} sent from the browser.",
            if n == 1 { "" } else { "s" }
        ));
        pandeh_core::log::info("browser", format!("Cleared {n} waiting gallery pages"));
    }
}

impl App {
    /// "Which one is it?" in the browser: the candidate opened with its pages as
    /// thumbnails, to compare with the gallery on the site.
    /// Tagsets exported from E-Hentai's My Tags by the companion: shown in Tag highlights,
    /// ready to import (they replace tagsets of the same name, so that is asked there).
    pub fn mytags_from_browser(&mut self, ctx: &egui::Context) {
        let Some(sets) = companion::take_mytags() else {
            return;
        };
        self.tagstyle.import = Some(Ok(sets));
        self.tagstyle.open = true;
        self.show_window(ctx);
    }

    pub fn open_from_browser(&mut self, ctx: &egui::Context, gid: i64, focus: bool) {
        if self.read_gallery(gid) {
            if let Some(r) = &mut self.reader {
                r.grid = true;
            }
            self.status =
                Some("Opened from the browser to compare: Esc or A goes back to the pages.".into());
        } else {
            self.status =
                Some("The browser asked to open a gallery that could not be opened.".into());
        }
        if focus {
            self.show_window(ctx);
        }
    }
}

/// How the status bar colours the script's state.
#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    /// Listening (green).
    Armed,
    /// Switched off (grey).
    Off,
    /// Meant to listen but can't: the port taken, say (red).
    Failed,
    /// Listening, but the script needs attention: a wrong key (orange).
    Warn,
}

/// What the status bar says about the userscript: whether PandEH is listening for it
/// (it can't see the browser itself), with when it was last heard from on hover.
pub struct ScriptState {
    pub look: Look,
    pub text: &'static str,
    pub hover: String,
}

impl CompanionUi {
    pub fn script_state(&self, now_ms: i64) -> ScriptState {
        let (heard, wrong) = companion::last_heard();
        let ago = |at: i64| {
            let s = ((now_ms - at) / 1000).max(0);
            match s {
                0..=59 => "just now".to_string(),
                60..=3599 => format!("{} min ago", s / 60),
                _ => format!("{} h ago", s / 3600),
            }
        };
        if !self.enabled {
            return ScriptState {
                look: Look::Off,
                text: "offline",
                hover: "The browser companion is off (Settings → Browser companion)".into(),
            };
        }
        if self.server.is_none() {
            let why = self.error.clone().unwrap_or_else(|| "not listening".into());
            return ScriptState {
                look: Look::Failed,
                text: "offline",
                hover: format!(
                    "PandEH can't listen for the userscript on port {}: {why}",
                    self.port
                ),
            };
        }
        if wrong > heard {
            return ScriptState {
                look: Look::Warn,
                text: "wrong key",
                hover: format!("The userscript reached PandEH {} with an old key: reinstall it (Settings → Browser companion → Install Userscript)", ago(wrong)),
            };
        }
        if let Some(seen) =
            companion::script_seen().filter(|s| heard > 0 && companion::script_outdated(s))
        {
            let installed = if seen.is_empty() {
                "an older version".to_string()
            } else {
                format!("version {seen}")
            };
            return ScriptState {
                look: Look::Warn,
                text: "out of date",
                hover: format!(
                    "The userscript that last checked in ({}) is {installed}; this PandEH comes with {}. Reinstall it (Settings → Browser companion → Install Userscript): the port and key stay the same",
                    ago(heard),
                    companion::script_version()
                ),
            };
        }
        let last = if heard > 0 {
            format!("A gallery page last checked in {}.", ago(heard))
        } else {
            "No gallery page has checked in since PandEH started.".into()
        };
        ScriptState {
            look: Look::Armed,
            text: "armed",
            hover: format!("Listening for the userscript on port {}. {last}", self.port),
        }
    }
}

/// A port nothing listens on now, picked at random above the ones programs usually take
/// (and not `now`, the one in use).
fn free_port(now: u16) -> Option<u16> {
    (0..50)
        .map(|_| fastrand::u16(20_000..=60_000))
        .find(|p| *p != now && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
}
