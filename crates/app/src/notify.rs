//! Telling the user that long work ended or something needs them (Settings → General →
//! Notifications): the taskbar button flashes, and/or a Windows notification shows, only
//! while PandEH is not in front. Either way the status bar says what it was about,
//! held until the user has been back for a little while. Also the icon in the notification
//! area those notifications come from, which the window can close into (Settings → General →
//! Closing the window).

use crate::App;
use eframe::egui;
use pandeh_lookup::download::{self, Ended};
use std::time::{Duration, Instant};

#[cfg(windows)]
pub use tray::send as send_command;

/// How long the status bar keeps a notice once the window is in front again.
const HELD: Duration = Duration::from_secs(12);

/// The most minutes a run of downloads can wait before its notification.
const QUIET_MAX: u32 = 60;
/// A ban that stops several downloads is said once in this long.
const STOP_AGAIN: Duration = Duration::from_secs(600);

/// What a notification is about: each can be turned off (Settings → General → Notifications).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum About {
    /// Downloads ended (which ones count is settled as they end: `Notify::wants`).
    Downloads,
    /// The online lookup's queue is finished, or it rests for the day.
    Lookup,
    /// A ban, the end of one, or something else to see to.
    NeedsYou,
}

/// Downloads that ended since the last notification about them. They're said together, once
/// nothing has ended for a while: newer versions are queued one at a time, and a fast archive
/// is done before the next one is added, so the list is empty after each.
#[derive(Default)]
pub struct Ends {
    ok: usize,
    failed: usize,
    last: String,
    at: Option<Instant>,
    /// The list was looked at and something still runs: when to look again.
    look: Option<Instant>,
    stopped: Option<Instant>,
}

impl Ends {
    pub fn add(&mut self, ended: &Ended, now: Instant) {
        if ended.ok {
            self.ok += 1;
        } else {
            self.failed += 1;
        }
        self.last.clone_from(&ended.text);
        self.at = Some(now);
        self.look = None;
    }

    /// How long until they can be said, if there are any (zero: now).
    fn left(&self, now: Instant, quiet: Duration) -> Option<Duration> {
        let due = self.look.unwrap_or(self.at? + quiet);
        Some(due.saturating_duration_since(now))
    }

    /// What to say about them, which leaves none.
    fn take(&mut self) -> Ping {
        let (ok, failed) = (self.ok, self.failed);
        let last = std::mem::take(&mut self.last);
        (self.ok, self.failed, self.at, self.look) = (0, 0, None, None);
        let n = |n: usize| match n {
            1 => "1 download".to_string(),
            n => format!("{n} downloads"),
        };
        let (title, body) = match (ok, failed) {
            (ok, 0) => ("Downloads finished", format!("{} finished.", n(ok))),
            (0, failed) => (
                "Downloads failed",
                format!("{} failed (see Downloads).", n(failed)),
            ),
            (ok, failed) => (
                "Downloads finished",
                format!("{} finished, {failed} failed (see Downloads).", n(ok)),
            ),
        };
        Ping {
            about: About::Downloads,
            text: format!("{body} The last: {last}"),
            title,
            body,
            critical: false,
        }
    }

    /// Whether a ban stopping a download is still to be said.
    pub fn stop_is_news(&mut self, now: Instant) -> bool {
        let news = self
            .stopped
            .is_none_or(|at| now.saturating_duration_since(at) >= STOP_AGAIN);
        if news {
            self.stopped = Some(now);
        }
        news
    }
}

/// One thing to tell the user.
pub struct Ping {
    pub about: About,
    /// For the status bar (may name galleries).
    pub text: String,
    /// For a Windows notification, which others may see and Windows keeps in its list:
    /// a title and a line without gallery names.
    pub title: &'static str,
    pub body: String,
    /// A ban or a stop (the window flashes too, a warning notification) rather than work
    /// that finished.
    pub critical: bool,
}

/// What the status bar shows about the last ping.
pub struct Notice {
    pub text: String,
    pub critical: bool,
    /// When the user was first back (the library in front) since it came.
    seen: Option<Instant>,
}

pub struct Notify {
    /// Flash the taskbar button (on unless switched off).
    pub flash: bool,
    /// Show a Windows notification (off unless switched on).
    pub toast: bool,
    /// The Windows notification makes its sound.
    pub sound: bool,
    /// What to notify about: downloads the user added, newer versions PandEH downloads by
    /// itself (off unless switched on: there can be hundreds), the lookup, and bans.
    pub downloads: bool,
    pub newer: bool,
    pub lookup: bool,
    pub needs_you: bool,
    /// Minutes without another download ending before they're said, together.
    pub quiet_mins: u32,
    pub ends: Ends,
    /// Closing the window hides it, PandEH running on in the notification area (off
    /// unless switched on).
    pub to_tray: bool,
    /// The window is hidden in the notification area.
    pub hidden: bool,
    /// Closed to the notification area with the reader in its own window: the reader window
    /// is closed first, and the main window hidden once a frame has gone by without it (the
    /// reader window is drawn in the main window's frames, which stop while it is hidden:
    /// left open, it froze and could not be closed until PandEH was opened again).
    hide_after: Option<u64>,
    /// Quit asked for from the icon's menu: the close that follows is not turned into a hide.
    quitting: bool,
    pub notice: Option<Notice>,
    tray: tray::Tray,
}

impl Notify {
    pub fn new(ctx: egui::Context) -> Self {
        Notify {
            flash: true,
            toast: false,
            sound: true,
            downloads: true,
            newer: false,
            lookup: true,
            needs_you: true,
            quiet_mins: 2,
            ends: Ends::default(),
            to_tray: false,
            hidden: false,
            hide_after: None,
            quitting: false,
            notice: None,
            tray: tray::Tray::new(ctx),
        }
    }

    /// Whether this download's end is one to notify about.
    pub fn wants(&self, ended: &Ended) -> bool {
        if ended.by_itself {
            self.newer
        } else {
            self.downloads
        }
    }

    /// The notice to show now, if any: kept while away, then for `HELD` once back.
    pub fn current(&mut self, in_front: bool) -> Option<&Notice> {
        let n = self.notice.as_mut()?;
        if in_front && n.seen.is_none() {
            n.seen = Some(Instant::now());
        }
        if n.seen.is_some_and(|s| s.elapsed() > HELD) {
            self.notice = None;
        }
        self.notice.as_ref()
    }

    /// A Windows notification, whether or not the window is in front (the settings' test).
    pub fn test(&mut self) -> bool {
        let sound = self.sound;
        self.tray
            .show("PandEH", "Notifications from PandEH look like this.", sound)
    }
}

impl App {
    /// The downloads that ended, said together once it has been quiet for long enough and
    /// none of that kind is still to come.
    pub fn say_downloads_ended(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let quiet = Duration::from_secs(u64::from(self.notify.quiet_mins) * 60);
        let Some(left) = self.notify.ends.left(now, quiet) else {
            return;
        };
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        let more = if self.notify.newer {
            download::unfinished(&self.conn) > 0
        } else {
            download::unfinished_by_hand(&self.conn) > 0
        };
        if more {
            // The next one to end starts the wait afresh; one that is paused or removed doesn't.
            let again = Duration::from_secs(5);
            self.notify.ends.look = Some(now + again);
            ctx.request_repaint_after(again);
            return;
        }
        let ping = self.notify.ends.take();
        self.ping(ctx, ping);
    }

    /// Tell the user: the status bar always; the taskbar and a Windows notification as set,
    /// and only while PandEH is not in front.
    pub fn ping(&mut self, ctx: &egui::Context, ping: Ping) {
        pandeh_core::log::info("app", format!("Notice: {}", ping.text));
        let wanted = match ping.about {
            About::Downloads => true,
            About::Lookup => self.notify.lookup,
            About::NeedsYou => self.notify.needs_you,
        };
        let away = wanted && ctx.input(|i| i.viewport().focused) != Some(true);
        if away && self.notify.flash {
            let kind = if ping.critical {
                egui::UserAttentionType::Critical
            } else {
                egui::UserAttentionType::Informational
            };
            ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::RequestUserAttention(kind),
            );
        }
        let sound = self.notify.sound;
        if away && self.notify.toast && !self.notify.tray.show(ping.title, &ping.body, sound) {
            pandeh_core::log::warn("app", "The Windows notification could not be shown");
        }
        self.notify.notice = Some(Notice {
            text: ping.text,
            critical: ping.critical,
            seen: None,
        });
        ctx.request_repaint();
    }

    pub fn load_notify_settings(&mut self) {
        self.notify.flash =
            pandeh_core::db::get_setting(&self.conn, "notify_flash").is_none_or(|s| s == "1");
        self.notify.toast =
            pandeh_core::db::get_setting(&self.conn, "notify_toast").is_some_and(|s| s == "1");
        self.notify.to_tray =
            pandeh_core::db::get_setting(&self.conn, "close_to_tray").is_some_and(|s| s == "1");
        let get = |key: &str| pandeh_core::db::get_setting(&self.conn, key);
        let on = |key: &str| get(key).is_none_or(|s| s == "1");
        self.notify.sound = on("notify_sound");
        self.notify.downloads = on("notify_downloads");
        self.notify.newer = get("notify_newer").is_some_and(|s| s == "1");
        self.notify.lookup = on("notify_lookup");
        self.notify.needs_you = on("notify_needs_you");
        self.notify.quiet_mins = get("notify_quiet_mins")
            .and_then(|s| s.parse().ok())
            .unwrap_or(2)
            .min(QUIET_MAX);
    }

    /// Closes PandEH for good, even with "Keep running in the notification area" on.
    pub fn quit(&mut self, ctx: &egui::Context) {
        self.notify.quitting = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
    }

    /// Each frame, and while the window is hidden (eframe then runs only the app's logic):
    /// the icon's commands, and closing the window into the notification area.
    pub fn tray_logic(&mut self, ctx: &egui::Context) {
        let root = egui::ViewportId::ROOT;
        tray::LOOKUP_RUNNING.store(
            self.lookup
                .running
                .load(std::sync::atomic::Ordering::Relaxed),
            std::sync::atomic::Ordering::Relaxed,
        );
        match tray::take_command() {
            Some(TrayCommand::Open) => self.show_window(ctx),
            Some(TrayCommand::PauseLookup) => {
                self.stop_lookup();
                self.status = Some("Online lookup paused (from the notification area).".into());
            }
            Some(TrayCommand::Quit) => {
                pandeh_core::log::info("app", "Quit from the notification area");
                self.quit(ctx);
            }
            None => {}
        }
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing && self.notify.to_tray && !self.notify.quitting && self.notify.tray.ensure() {
            ctx.send_viewport_cmd_to(root, egui::ViewportCommand::CancelClose);
            // The reader in its own window goes too, as it would have with the app: closed
            // now, the main window hidden once a frame has dropped its window.
            if self.reader.is_some() && self.reader_window {
                self.close_reader(ctx);
                self.leave_reader_window();
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::from_hash_of("reader-window"),
                    egui::ViewportCommand::Close,
                );
                self.notify.hide_after = Some(self.frame);
                ctx.request_repaint();
            } else {
                ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Visible(false));
                self.notify.hidden = true;
            }
            pandeh_core::log::info(
                "app",
                "Window closed to the notification area; PandEH keeps running",
            );
            // Said once, so it does not look as if PandEH quit.
            if pandeh_core::db::get_setting(&self.conn, "close_to_tray_told").is_none() {
                self.notify.tray.show("PandEH is still running", "Downloads and the online lookup carry on. Click the icon here to open PandEH; right-click it to quit.", true);
                self.save_setting("close_to_tray_told", "1".into());
            }
        }
        if let Some(at) = self.notify.hide_after {
            if self.reader.is_some() {
                // A gallery opened again meanwhile: stay open.
                self.notify.hide_after = None;
            } else if self.frame > at {
                self.notify.hide_after = None;
                ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Visible(false));
                self.notify.hidden = true;
            } else {
                ctx.request_repaint();
            }
        }
        // A gallery opened while hidden (from the browser) in the reader's own window: that
        // window lives on the main window's frames, so the main window comes back too.
        if self.notify.hidden && self.reader.is_some() && self.reader_window {
            self.notify.hidden = false;
            ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Visible(true));
        }
        // Hidden, nothing asks for frames: keep the app's work (events, the lookup's
        // schedule) going.
        if self.notify.hidden {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    /// The main window shown and in front (from the notification area, or the browser).
    pub fn show_window(&mut self, ctx: &egui::Context) {
        let root = egui::ViewportId::ROOT;
        if std::mem::take(&mut self.notify.hidden) {
            ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Visible(true));
        }
        ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Focus);
    }
}

/// Settings → General → Notifications.
pub fn settings(app: &mut App, ui: &mut egui::Ui) {
    ui.weak("Only while PandEH is not in front. The status bar says what it was about when you come back.");
    if ui
        .checkbox(&mut app.notify.flash, "Flash the taskbar button")
        .on_hover_text(
            "Until you come back to PandEH. A ban or a stopped lookup flashes the window too.",
        )
        .changed()
    {
        app.save_setting("notify_flash", (app.notify.flash as u8).to_string());
    }
    ui.horizontal(|ui| {
        if ui
            .checkbox(&mut app.notify.toast, "Show a Windows notification")
            .on_hover_text(
                "In the corner of the screen and in Windows' notification list. It comes from a PandEH icon that sits in the \
                 notification area (by the clock) once the first one is shown, until PandEH closes. Gallery names are left out; \
                 Windows' Do not disturb holds them back.",
            )
            .changed()
        {
            app.save_setting("notify_toast", (app.notify.toast as u8).to_string());
        }
        if app.notify.toast && ui.small_button("Test").on_hover_text("Show one now").clicked() && !app.notify.test() {
            app.status = Some("The Windows notification could not be shown.".into());
        }
    });
    let mut save: Vec<(&str, String)> = Vec::new();
    let n = &mut app.notify;
    let mut tick =
        |ui: &mut egui::Ui, on: &mut bool, key: &'static str, label: &str, hint: &str| {
            if ui.checkbox(on, label).on_hover_text(hint).changed() {
                save.push((key, (*on as u8).to_string()));
            }
        };
    if n.toast {
        ui.indent("notify-sound", |ui| {
            tick(
                ui,
                &mut n.sound,
                "notify_sound",
                "With a sound",
                "Off, it shows without one",
            );
        });
    }
    ui.add_space(4.0);
    ui.label("Notify about");
    tick(
        ui,
        &mut n.downloads,
        "notify_downloads",
        "Downloads you added",
        "When they have finished or failed: one notification for all of them, not one each",
    );
    tick(
        ui,
        &mut n.newer,
        "notify_newer",
        "Newer versions downloaded by themselves",
        "Those from Settings → Downloads → Download newer versions by itself. Off, they come in \
         quietly; the Downloads list and the activity log show them all the same",
    );
    tick(
        ui,
        &mut n.lookup,
        "notify_lookup",
        "The online lookup finishing",
        "When its queue is finished, or it has done what it may for the day",
    );
    tick(
        ui,
        &mut n.needs_you,
        "notify_needs_you",
        "Bans and stops",
        "A site stops the lookup or the downloads, a ban has ended, the lookup failed, or Koakuma's API key needs renewing",
    );
    ui.horizontal(|ui| {
        let any = n.downloads || n.newer;
        ui.add_enabled_ui(any, |ui| {
            ui.label("Wait until no download has ended for");
            let mins = ui
                .add(egui::DragValue::new(&mut n.quiet_mins).range(0..=QUIET_MAX))
                .on_hover_text("Downloads that end one after another are said together, with how many finished and failed. 0: as soon as none is left in the list");
            if mins.changed() {
                save.push(("notify_quiet_mins", n.quiet_mins.to_string()));
            }
            ui.label(if n.quiet_mins == 1 { "minute" } else { "minutes" });
        });
    });
    for (key, value) in save {
        app.save_setting(key, value);
    }
}

/// Settings → General → Closing the window.
pub fn close_setting(app: &mut App, ui: &mut egui::Ui) {
    if !cfg!(windows) {
        return;
    }
    if ui
        .checkbox(&mut app.notify.to_tray, "Keep running in the notification area")
        .on_hover_text(
            "Closing the window hides it; downloads, the online lookup and its schedule carry on. Click PandEH's icon by \
             the clock to open it again; right-click it to pause the lookup or quit.",
        )
        .changed()
    {
        app.save_setting("close_to_tray", (app.notify.to_tray as u8).to_string());
    }
}

/// What the tray icon asked for (clicked, or chosen from its menu).
#[derive(Clone, Copy, PartialEq, Debug)]
// Only the Windows tray icon sends these; elsewhere they are matched but never made.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum TrayCommand {
    Open,
    PauseLookup,
    Quit,
}

#[cfg(windows)]
mod tray {
    use super::TrayCommand;
    use eframe::egui;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
    use std::sync::{mpsc, OnceLock};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_LARGE_ICON, NIIF_NOSOUND,
        NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
        NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
        RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetMenuDefaultItem,
        TrackPopupMenu, HICON, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, MSG, TPM_NONOTIFY,
        TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY,
        WM_NULL, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    /// The icon's messages to its window.
    const CALLBACK: u32 = WM_APP + 1;
    // What they are about (NOTIFYICON_VERSION_4): a click or Enter on the icon, a click on a
    // notification.
    const NIN_SELECT: u32 = 0x400;
    const NIN_KEYSELECT: u32 = 0x401;
    const NIN_BALLOONUSERCLICK: u32 = 0x405;

    /// The last command from the icon (0: none), for the app to take.
    static COMMAND: AtomicU8 = AtomicU8::new(0);
    /// Whether the online lookup runs, for the menu.
    pub static LOOKUP_RUNNING: AtomicBool = AtomicBool::new(false);
    /// Wakes the app when a command comes.
    static WAKE: OnceLock<egui::Context> = OnceLock::new();
    /// Explorer's "the taskbar is back" message (after it restarted): the icon is added again.
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

    fn code(c: TrayCommand) -> u8 {
        match c {
            TrayCommand::Open => 1,
            TrayCommand::PauseLookup => 2,
            TrayCommand::Quit => 3,
        }
    }

    pub fn take_command() -> Option<TrayCommand> {
        match COMMAND.swap(0, Ordering::Relaxed) {
            1 => Some(TrayCommand::Open),
            2 => Some(TrayCommand::PauseLookup),
            3 => Some(TrayCommand::Quit),
            _ => None,
        }
    }

    /// Also for the single-instance thread: a second start asks this one to show itself.
    pub fn send(c: TrayCommand) {
        COMMAND.store(code(c), Ordering::Relaxed);
        if let Some(ctx) = WAKE.get() {
            ctx.request_repaint();
        }
    }

    /// PandEH's icon in the notification area, made the first time it is needed (a
    /// notification, or the window closed to it) and removed when PandEH closes. It has
    /// a hidden window of its own on a thread of its own, for its clicks and its menu, so
    /// nothing of the app's window is changed and its menu never waits on the app.
    pub struct Tray {
        window: Option<isize>,
        failed: bool,
    }

    impl Tray {
        pub fn new(ctx: egui::Context) -> Self {
            let _ = WAKE.set(ctx);
            Tray {
                window: None,
                failed: false,
            }
        }

        /// The icon's window, the icon made first if it is not there yet.
        pub fn ensure(&mut self) -> bool {
            if self.window.is_none() && !self.failed {
                let (tx, rx) = mpsc::channel();
                let spawned = std::thread::Builder::new()
                    .name("tray icon".into())
                    .spawn(move || run(tx));
                self.window = spawned.ok().and_then(|_| rx.recv().ok()).flatten();
                self.failed = self.window.is_none();
                if self.failed {
                    pandeh_core::log::warn(
                        "app",
                        "The icon in the notification area could not be made",
                    );
                }
            }
            self.window.is_some()
        }

        pub fn show(&mut self, title: &str, body: &str, sound: bool) -> bool {
            if !self.ensure() {
                return false;
            }
            let Some(window) = self.window else {
                return false;
            };
            let mut d = data(window);
            d.uFlags = NIF_INFO;
            copy(&mut d.szInfoTitle, title);
            copy(&mut d.szInfo, body);
            // Always the panda: Windows' own warning icon came without PandEH's name or
            // icon. A ban or a stop says so in its title, and the taskbar flashes urgently for it.
            d.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME;
            if !sound {
                d.dwInfoFlags |= NIIF_NOSOUND;
            }
            // SAFETY: the program's icon resource, loaded at the large size NIIF_LARGE_ICON asks for.
            d.hBalloonIcon = unsafe { icon() };
            // SAFETY: a structure filled in here, for the icon made in `run`.
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &d).as_bool() }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            if let Some(window) = self.window {
                // SAFETY: removes the icon made in `run`, then ends its thread.
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &data(window));
                    let _ =
                        PostMessageW(Some(HWND(window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    fn data(window: isize) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(window as *mut _),
            uID: 1,
            ..Default::default()
        }
    }

    /// The icon (again, after Explorer restarted).
    unsafe fn add(window: HWND) -> bool {
        let mut d = data(window.0 as isize);
        d.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        d.uCallbackMessage = CALLBACK;
        d.hIcon = icon();
        copy(&mut d.szTip, "PandEH");
        if !Shell_NotifyIconW(NIM_ADD, &d).as_bool() {
            return false;
        }
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        true
    }

    /// The icon's thread: its window (hidden, top-level so Explorer's broadcasts reach it),
    /// the icon, then the window's messages until PandEH closes.
    fn run(made: mpsc::Sender<Option<isize>>) {
        // SAFETY: a window class and window of this thread's own, used only here.
        unsafe {
            let instance = GetModuleHandleW(None).ok().map(Into::into);
            let class = w!("PandEHTrayIcon");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance.unwrap_or_default(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&wc);
            TASKBAR_CREATED.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            let Ok(window) = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class,
                w!("PandEH"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                instance,
                None,
            ) else {
                let _ = made.send(None);
                return;
            };
            if !add(window) {
                let _ = DestroyWindow(window);
                let _ = made.send(None);
                return;
            }
            let _ = made.send(Some(window.0 as isize));
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe extern "system" fn window_proc(
        window: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            CALLBACK => {
                match lparam.0 as u32 & 0xFFFF {
                    NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => send(TrayCommand::Open),
                    WM_CONTEXTMENU => menu(window),
                    _ => {}
                }
                LRESULT(0)
            }
            // The menu's commands posted from outside (a build script closing PandEH
            // before replacing it): Quit as the menu's own Quit does, so nothing is cut short.
            WM_COMMAND if (wparam.0 & 0xFFFF) as u32 == code(TrayCommand::Quit) as u32 => {
                send(TrayCommand::Quit);
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(window);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                add(window);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, msg, wparam, lparam),
        }
    }

    /// The icon's right-click menu, where the pointer is.
    unsafe fn menu(window: HWND) {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(
            m,
            MF_STRING,
            code(TrayCommand::Open) as usize,
            w!("Open PandEH"),
        );
        if LOOKUP_RUNNING.load(Ordering::Relaxed) {
            let _ = AppendMenuW(
                m,
                MF_STRING,
                code(TrayCommand::PauseLookup) as usize,
                w!("Pause the online lookup"),
            );
        }
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            m,
            MF_STRING,
            code(TrayCommand::Quit) as usize,
            w!("Quit PandEH"),
        );
        let _ = SetMenuDefaultItem(m, code(TrayCommand::Open) as u32, 0);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // In front first, or the menu stays open when clicked away from (as Windows documents).
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            None,
            window,
            None,
        );
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        match chosen.0 {
            1 => send(TrayCommand::Open),
            2 => send(TrayCommand::PauseLookup),
            3 => send(TrayCommand::Quit),
            _ => {}
        }
    }

    /// The program's own icon (build.rs puts it in as resource 1), else Windows' generic one.
    unsafe fn icon() -> HICON {
        let own = GetModuleHandleW(None)
            .ok()
            .and_then(|m| LoadIconW(Some(m.into()), PCWSTR(1 as _)).ok());
        own.or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
            .unwrap_or_default()
    }

    /// Text into a fixed Windows buffer, cut to fit with its terminating zero.
    fn copy(buf: &mut [u16], text: &str) {
        let mut wide: Vec<u16> = text.encode_utf16().take(buf.len() - 1).collect();
        // Not half a character: a lone leading surrogate at the cut is dropped.
        if wide.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
            wide.pop();
        }
        buf[..wide.len()].copy_from_slice(&wide);
        buf[wide.len()] = 0;
    }
}

#[cfg(not(windows))]
mod tray {
    //! Windows only; elsewhere the taskbar flash and status bar remain, and closing quits.
    use super::TrayCommand;
    use eframe::egui;

    pub static LOOKUP_RUNNING: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    pub fn take_command() -> Option<TrayCommand> {
        None
    }

    pub struct Tray;

    impl Tray {
        pub fn new(_ctx: egui::Context) -> Self {
            Tray
        }

        pub fn ensure(&mut self) -> bool {
            false
        }

        pub fn show(&mut self, _title: &str, _body: &str, _sound: bool) -> bool {
            false
        }
    }
}

#[cfg(all(test, windows))]
mod tray_tests {
    /// Shows a real notification (so ignored by default): `cargo test -p pandeh -- --ignored notification`.
    #[test]
    #[ignore]
    fn a_notification_shows_from_the_tray_icon() {
        let mut tray = super::tray::Tray::new(eframe::egui::Context::default());
        assert!(tray.show(
            "PandEH",
            "A test from cargo test: notifications work.",
            false
        ));
        // Long enough to right-click the icon and see its menu.
        std::thread::sleep(std::time::Duration::from_secs(8));
        let _ = super::tray::take_command();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ended(ok: bool, by_itself: bool) -> Ended {
        Ended {
            text: "Downloaded Lantern Street".into(),
            ok,
            saved: None,
            by_itself,
        }
    }

    #[test]
    fn downloads_that_end_one_after_another_are_said_once() {
        let (start, quiet) = (Instant::now(), Duration::from_secs(120));
        let at = |s: u64| start + Duration::from_secs(s);
        let mut ends = Ends::default();
        assert_eq!(ends.left(at(0), quiet), None);
        // One a minute, with nothing left in the list after each.
        for i in 0..10 {
            ends.add(&ended(i != 4, false), at(i * 60));
            assert!(!ends.left(at(i * 60 + 59), quiet).unwrap().is_zero());
        }
        assert_eq!(ends.left(at(9 * 60 + 120), quiet), Some(Duration::ZERO));
        // Something still runs: looked at again later, or once that one ends.
        ends.look = Some(at(700));
        assert_eq!(ends.left(at(690), quiet), Some(Duration::from_secs(10)));
        ends.add(&ended(true, false), at(695));
        assert_eq!(ends.left(at(700), quiet), Some(Duration::from_secs(115)));

        let ping = ends.take();
        assert_eq!(
            ping.body,
            "10 downloads finished, 1 failed (see Downloads)."
        );
        // Windows keeps its notifications in a list: no gallery names there.
        assert!(!ping.body.contains("Lantern") && ping.text.contains("Lantern"));
        assert_eq!(ends.left(at(9999), quiet), None);

        ends.add(&ended(true, false), at(0));
        assert_eq!(ends.left(at(0), Duration::ZERO), Some(Duration::ZERO));
        assert_eq!(ends.take().body, "1 download finished.");
        ends.add(&ended(false, false), at(0));
        assert_eq!(ends.take().title, "Downloads failed");
    }

    #[test]
    fn newer_versions_by_themselves_are_quiet_until_asked_for() {
        let mut n = Notify::new(egui::Context::default());
        assert!(n.wants(&ended(true, false)) && !n.wants(&ended(true, true)));
        (n.downloads, n.newer) = (false, true);
        assert!(!n.wants(&ended(true, false)) && n.wants(&ended(true, true)));
    }

    #[test]
    fn a_ban_that_stops_several_downloads_is_said_once() {
        let (start, mut ends) = (Instant::now(), Ends::default());
        assert!(ends.stop_is_news(start));
        assert!(!ends.stop_is_news(start + Duration::from_secs(5)));
        assert!(ends.stop_is_news(start + STOP_AGAIN));
    }
}
