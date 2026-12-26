//! Telling the user that long work ended or something needs them (Settings → General →
//! Notifications): the taskbar button flashes, and/or a Windows notification shows, only
//! while PandEH is not in front. Either way the status bar says what it was about,
//! held until the user has been back for a little while. Also the icon in the notification
//! area those notifications come from, which the window can close into (Settings → General →
//! Closing the window).

use crate::App;
use eframe::egui;
use std::time::{Duration, Instant};

#[cfg(windows)]
pub use tray::send as send_command;

/// How long the status bar keeps a notice once the window is in front again.
const HELD: Duration = Duration::from_secs(12);

/// One thing to tell the user.
pub struct Ping {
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
            to_tray: false,
            hidden: false,
            hide_after: None,
            quitting: false,
            notice: None,
            tray: tray::Tray::new(ctx),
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
        self.tray
            .show("PandEH", "Notifications from PandEH look like this.", false)
    }
}

impl App {
    /// Tell the user: the status bar always; the taskbar and a Windows notification as set,
    /// and only while PandEH is not in front.
    pub fn ping(&mut self, ctx: &egui::Context, ping: Ping) {
        pandeh_core::log::info("app", format!("Notice: {}", ping.text));
        let away = ctx.input(|i| i.viewport().focused) != Some(true);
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
        if away
            && self.notify.toast
            && !self.notify.tray.show(ping.title, &ping.body, ping.critical)
        {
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
                self.notify.tray.show("PandEH is still running", "Downloads and the online lookup carry on. Click the icon here to open PandEH; right-click it to quit.", false);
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
    ui.weak("When a download or the online lookup ends, or a site stops it (a ban), while PandEH is not in front. The status bar says what it was about when you come back.");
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
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_LARGE_ICON,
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

        pub fn show(&mut self, title: &str, body: &str, _critical: bool) -> bool {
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

        pub fn show(&mut self, _title: &str, _body: &str, _critical: bool) -> bool {
            false
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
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
