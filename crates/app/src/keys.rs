//! Keyboard bindings. The app is keyboard-first; defaults follow IrfanView
//! where it has an equivalent. Bindings are data: every action can be
//! rebound in the shortcuts window, and the result is stored in settings.

use crate::App;
use eframe::egui::{self, Key};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Action {
    // Reader
    NextPage,
    PrevPage,
    /// Skip ahead or back by the number of pages set in Settings → Reader.
    SkipForward,
    SkipBack,
    /// Jump forward by half or a third of the gallery, wrapping round: for galleries that
    /// hold the same pages two or three times (English / Japanese / textless).
    JumpHalf,
    JumpThird,
    /// Scroll within an oversized page; flips the page at its edge.
    ScrollDown,
    ScrollUp,
    FirstPage,
    LastPage,
    /// The start of the next chapter, or back to this one's start (then the one before),
    /// in a gallery with chapters (Koakuma's chapter marks).
    NextChapter,
    PrevChapter,
    NextGallery,
    PrevGallery,
    ToggleFullscreen,
    ZoomIn,
    ZoomOut,
    FitScreen,
    FitWidth,
    FitHeight,
    OriginalSize,
    GoToPage,
    SinglePage,
    DoublePage,
    Continuous,
    ToggleRtl,
    PageStrip,
    /// Every page as thumbnails, to pick one to read from.
    PageGrid,
    // Library
    OpenSelected,
    FocusSearch,
    ToggleDetails,
    /// Collections and saved searches, on the left.
    ToggleSidebar,
    /// The top bar's views and windows.
    OpenLookup,
    OpenDownloads,
    OpenDupeChecker,
    OpenSettings,
    Rescan,
    TagManager,
    SelectAll,
    ToggleSelect,
    EditTitle,
    // Both
    /// Leave fullscreen, clear the selection or search, or go back to the library.
    Back,
    RandomGallery,
    ToggleShuffle,
    ToggleFavorite,
    /// Put the gallery on the temporary playlist, or take it off.
    TogglePlaylist,
    /// Set the rating (0 clears it).
    Rate(u8),
    QuickTag,
    /// The Help window, on the topic for what is on screen.
    Help,
    Shortcuts,
    /// Mark for deletion (reviewed in Tools before anything is removed).
    MarkDelete,
    /// Leave it out of the library and the Dupe Checker, or show it again.
    HideGallery,
    /// Show the selected galleries as one (a gallery group).
    GroupGalleries,
    /// Take back the last change made by hand (Tools → Undo has them all).
    Undo,
    Tools,
    /// Hide the window at once.
    Panic,
    ToggleBlur,
    Slideshow,
    /// An animated page (GIF, WebP): play or pause, and step a frame back or on.
    AnimPlayPause,
    AnimPrevFrame,
    AnimNextFrame,
    /// Switch the library between thumbnail and list styles.
    CycleView,
    /// Show whole folder names instead of short titles.
    FullNames,
    /// Mark read or unread.
    ToggleUnread,
    /// Show the gallery's folder (or archive) in the file manager.
    OpenFolder,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Reader,
    Library,
    Both,
}

impl Action {
    pub const ALL: &'static [Action] = &[
        Action::NextPage,
        Action::PrevPage,
        Action::SkipForward,
        Action::SkipBack,
        Action::JumpHalf,
        Action::JumpThird,
        Action::ScrollDown,
        Action::ScrollUp,
        Action::FirstPage,
        Action::LastPage,
        Action::NextChapter,
        Action::PrevChapter,
        Action::NextGallery,
        Action::PrevGallery,
        Action::RandomGallery,
        Action::ToggleShuffle,
        Action::ToggleFullscreen,
        Action::Back,
        Action::ZoomIn,
        Action::ZoomOut,
        Action::FitScreen,
        Action::FitWidth,
        Action::FitHeight,
        Action::OriginalSize,
        Action::SinglePage,
        Action::DoublePage,
        Action::Continuous,
        Action::ToggleRtl,
        Action::PageStrip,
        Action::PageGrid,
        Action::GoToPage,
        Action::ToggleFavorite,
        Action::TogglePlaylist,
        Action::Rate(0),
        Action::Rate(1),
        Action::Rate(2),
        Action::Rate(3),
        Action::Rate(4),
        Action::Rate(5),
        Action::QuickTag,
        Action::OpenSelected,
        Action::FocusSearch,
        Action::ToggleDetails,
        Action::ToggleSidebar,
        Action::OpenLookup,
        Action::OpenDownloads,
        Action::OpenDupeChecker,
        Action::OpenSettings,
        Action::Rescan,
        Action::TagManager,
        Action::SelectAll,
        Action::ToggleSelect,
        Action::EditTitle,
        Action::Help,
        Action::Shortcuts,
        Action::MarkDelete,
        Action::HideGallery,
        Action::GroupGalleries,
        Action::Undo,
        Action::Tools,
        Action::Panic,
        Action::ToggleBlur,
        Action::Slideshow,
        Action::AnimPlayPause,
        Action::AnimPrevFrame,
        Action::AnimNextFrame,
        Action::CycleView,
        Action::FullNames,
        Action::ToggleUnread,
        Action::OpenFolder,
    ];

    pub fn scope(self) -> Scope {
        use Action::*;
        match self {
            OpenSelected | FocusSearch | ToggleDetails | ToggleSidebar | OpenLookup
            | OpenDownloads | OpenDupeChecker | OpenSettings | Rescan | TagManager | SelectAll
            | ToggleSelect | EditTitle | CycleView | GroupGalleries => Scope::Library,
            Back | RandomGallery | ToggleShuffle | ToggleFavorite | TogglePlaylist | Rate(_)
            | QuickTag | Help | Shortcuts | MarkDelete | HideGallery | Undo | Tools | Panic
            | ToggleBlur | FullNames | ToggleUnread | OpenFolder => Scope::Both,
            _ => Scope::Reader,
        }
    }

    pub fn label(self) -> String {
        use Action::*;
        match self {
            NextPage => "Next page".into(),
            PrevPage => "Previous page".into(),
            SkipForward => "Skip ahead several pages".into(),
            SkipBack => "Skip back several pages".into(),
            JumpHalf => "Jump halfway through".into(),
            JumpThird => "Jump a third through".into(),
            ScrollDown => "Scroll down / next page".into(),
            ScrollUp => "Scroll up / previous page".into(),
            FirstPage => "First page".into(),
            LastPage => "Last page".into(),
            NextChapter => "Next chapter".into(),
            PrevChapter => "Previous chapter / start of this one".into(),
            NextGallery => "Next gallery".into(),
            PrevGallery => "Previous gallery".into(),
            RandomGallery => "Random gallery".into(),
            ToggleShuffle => "Shuffle mode on/off".into(),
            ToggleFullscreen => "Fullscreen".into(),
            Back => "Back / clear".into(),
            ZoomIn => "Zoom in".into(),
            ZoomOut => "Zoom out".into(),
            FitScreen => "Fit to screen".into(),
            FitWidth => "Fit width".into(),
            FitHeight => "Fit height".into(),
            OriginalSize => "Original size".into(),
            SinglePage => "Single page mode".into(),
            DoublePage => "Double page mode".into(),
            Continuous => "Continuous scroll mode".into(),
            ToggleRtl => "Right-to-left on/off".into(),
            PageStrip => "Page thumbnail strip".into(),
            PageGrid => "All pages as thumbnails".into(),
            GoToPage => "Go to page".into(),
            ToggleFavorite => "Favorite on/off".into(),
            TogglePlaylist => "Playlist: add / take off".into(),
            Rate(0) => "Clear rating".into(),
            Rate(n) => format!("Rate {n}"),
            QuickTag => "Add a tag".into(),
            OpenSelected => "Open the selected gallery".into(),
            FocusSearch => "Search".into(),
            ToggleDetails => "Detail panel".into(),
            ToggleSidebar => "Sidebar (collections, saved searches; a view's settings)".into(),
            OpenLookup => "Lookup view".into(),
            OpenDownloads => "Downloads view".into(),
            OpenDupeChecker => "Dupe Checker".into(),
            OpenSettings => "Settings".into(),
            Rescan => "Rescan the library".into(),
            TagManager => "Tag manager".into(),
            SelectAll => "Select all".into(),
            ToggleSelect => "Add/remove from selection".into(),
            EditTitle => "Edit title".into(),
            Help => "Help".into(),
            Shortcuts => "Keyboard shortcuts".into(),
            MarkDelete => "Mark for deletion".into(),
            HideGallery => "Hide / unhide the gallery".into(),
            GroupGalleries => "Group the selected galleries".into(),
            Undo => "Undo the last change".into(),
            Tools => "Tools window".into(),
            Panic => "Hide the window (panic key)".into(),
            ToggleBlur => "Blur thumbnails on/off".into(),
            Slideshow => "Slideshow on/off".into(),
            AnimPlayPause => "Animation: play / pause".into(),
            AnimPrevFrame => "Animation: previous frame".into(),
            AnimNextFrame => "Animation: next frame".into(),
            CycleView => "Next library view style".into(),
            FullNames => "Full names on/off".into(),
            ToggleUnread => "Mark read / unread".into(),
            OpenFolder => "Open folder".into(),
        }
    }

    fn id(self) -> String {
        format!("{self:?}")
    }

    fn from_id(s: &str) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| a.id() == s)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    /// A digit on the number pad specifically. A digit binding without this is the top
    /// row, and also answers to the number pad as long as no number-pad binding claims it.
    pub numpad: bool,
    pub action: Action,
}

/// Whether the digit `key` is being held on the number pad right now. egui reports both
/// sets of digits as the same key, so on Windows the keyboard is asked directly;
/// elsewhere the two cannot be told apart and this is always false.
pub fn numpad_down(key: Key) -> bool {
    let digit = match key {
        Key::Num0 => 0,
        Key::Num1 => 1,
        Key::Num2 => 2,
        Key::Num3 => 3,
        Key::Num4 => 4,
        Key::Num5 => 5,
        Key::Num6 => 6,
        Key::Num7 => 7,
        Key::Num8 => 8,
        Key::Num9 => 9,
        _ => return false,
    };
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetAsyncKeyState(key: i32) -> i16;
        }
        const VK_NUMPAD0: i32 = 0x60;
        unsafe { GetAsyncKeyState(VK_NUMPAD0 + digit) < 0 }
    }
    #[cfg(not(windows))]
    {
        let _ = digit;
        false
    }
}

/// A key as shown on buttons and in the shortcuts window: the symbol itself for punctuation
/// ("," rather than "Comma"); `combo` keeps the names, which is how bindings are saved.
fn shown_key(key: Key) -> String {
    match key {
        Key::Comma => ",".into(),
        Key::Period => ".".into(),
        Key::Plus => "+".into(),
        Key::Minus => "-".into(),
        Key::Equals => "=".into(),
        Key::Slash => "/".into(),
        Key::Backslash => "\\".into(),
        Key::Semicolon => ";".into(),
        Key::OpenBracket => "[".into(),
        Key::CloseBracket => "]".into(),
        Key::Backtick => "`".into(),
        Key::Quote => "'".into(),
        k => k.name().to_string(),
    }
}

impl Binding {
    /// How the binding reads on screen: "Ctrl+,", "Shift+F1", "Numpad 0".
    pub fn shown(&self) -> String {
        format!(
            "{}{}{}{}",
            if self.ctrl { "Ctrl+" } else { "" },
            if self.shift { "Shift+" } else { "" },
            if self.numpad { "Numpad " } else { "" },
            shown_key(self.key)
        )
    }

    pub fn combo(&self) -> String {
        format!(
            "{}{}{}{}",
            if self.ctrl { "Ctrl+" } else { "" },
            if self.shift { "Shift+" } else { "" },
            if self.numpad { "Numpad+" } else { "" },
            self.key.name()
        )
    }

    fn parse(combo: &str, action: Action) -> Option<Binding> {
        let mut b = Binding {
            key: Key::Space,
            ctrl: false,
            shift: false,
            numpad: false,
            action,
        };
        let mut parts = combo.split('+').peekable();
        while let Some(p) = parts.next() {
            match p {
                "Ctrl" if parts.peek().is_some() => b.ctrl = true,
                "Shift" if parts.peek().is_some() => b.shift = true,
                "Numpad" if parts.peek().is_some() => b.numpad = true,
                name => b.key = Key::from_name(name)?,
            }
        }
        Some(b)
    }
}

const fn b(key: Key, action: Action) -> Binding {
    Binding {
        key,
        ctrl: false,
        shift: false,
        numpad: false,
        action,
    }
}

const fn ctrl(key: Key, action: Action) -> Binding {
    Binding {
        key,
        ctrl: true,
        shift: false,
        numpad: false,
        action,
    }
}

const fn ctrl_shift(key: Key, action: Action) -> Binding {
    Binding {
        key,
        ctrl: true,
        shift: true,
        numpad: false,
        action,
    }
}

/// A choice made by its key on the pages that decide something between galleries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    /// 1–9, in the row above the letters or on the number pad: that one, counted from 1.
    Nth(usize),
    /// Q: none of them.
    None,
    /// G: all of them, as one gallery group.
    Together,
}

/// The choice key pressed now. A key held down counts once: the next in the list, which
/// takes the place of one decided, isn't decided by the same press.
pub fn choice(i: &egui::InputState) -> Option<Choice> {
    pressed_once(i, egui::Modifiers::is_none, |key| match digit(key) {
        Some(n) => Some(Choice::Nth(n)),
        None if key == Key::G => Some(Choice::Together),
        None => (key == Key::Q).then_some(Choice::None),
    })
}

/// Ctrl+1–9 pressed now, where the numbers choose between copies: hide that one (or show it
/// again), counted from 1.
pub fn hide_choice(i: &egui::InputState) -> Option<usize> {
    let ctrl = |m: &egui::Modifiers| m.command && !m.shift && !m.alt;
    pressed_once(i, ctrl, digit)
}

fn pressed_once<T>(
    i: &egui::InputState,
    with: impl Fn(&egui::Modifiers) -> bool,
    what: impl Fn(Key) -> Option<T>,
) -> Option<T> {
    i.events.iter().find_map(|e| match e {
        egui::Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } if with(modifiers) => what(*key),
        _ => None,
    })
}

/// 1–9, in the number row or on the number pad.
fn digit(key: Key) -> Option<usize> {
    const DIGITS: [Key; 9] = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ];
    DIGITS.iter().position(|d| *d == key).map(|at| at + 1)
}

/// Quick jump: plain letters in the library jump to galleries, so the library's
/// single-letter shortcuts move to Alt+letter (in the reader both work).
static QUICK_JUMP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn quick_jump() -> bool {
    QUICK_JUMP.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_quick_jump(on: bool) {
    QUICK_JUMP.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn is_letter(key: Key) -> bool {
    let name = key.name();
    name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic())
}

impl Binding {
    /// Moved to Alt+key by quick jump: a plain letter for something the library does.
    pub fn alt_in_library(&self) -> bool {
        quick_jump() && !self.ctrl && is_letter(self.key) && self.action.scope() != Scope::Reader
    }
}

pub struct Bindings(pub Vec<Binding>);

impl Default for Bindings {
    fn default() -> Self {
        use Action::*;
        Bindings(vec![
            b(Key::ArrowRight, NextPage),
            b(Key::Space, NextPage),
            b(Key::ArrowLeft, PrevPage),
            b(Key::Backspace, PrevPage),
            b(Key::PageDown, SkipForward),
            b(Key::PageUp, SkipBack),
            Binding {
                key: Key::PageDown,
                ctrl: false,
                shift: true,
                numpad: false,
                action: JumpHalf,
            },
            Binding {
                key: Key::PageUp,
                ctrl: false,
                shift: true,
                numpad: false,
                action: JumpThird,
            },
            b(Key::ArrowDown, ScrollDown),
            b(Key::ArrowUp, ScrollUp),
            b(Key::Home, FirstPage),
            b(Key::End, LastPage),
            b(Key::CloseBracket, NextChapter),
            b(Key::OpenBracket, PrevChapter),
            ctrl(Key::ArrowRight, NextGallery),
            ctrl(Key::PageDown, NextGallery),
            ctrl(Key::ArrowLeft, PrevGallery),
            ctrl(Key::PageUp, PrevGallery),
            ctrl(Key::M, RandomGallery),
            ctrl_shift(Key::M, ToggleShuffle),
            b(Key::Enter, ToggleFullscreen),
            b(Key::Escape, Back),
            b(Key::Plus, ZoomIn),
            b(Key::Equals, ZoomIn),
            b(Key::Minus, ZoomOut),
            b(Key::F, FitScreen),
            b(Key::W, FitWidth),
            b(Key::H, FitHeight),
            ctrl(Key::H, OriginalSize),
            b(Key::P, SinglePage),
            b(Key::D, DoublePage),
            b(Key::C, Continuous),
            b(Key::R, ToggleRtl),
            b(Key::T, PageStrip),
            b(Key::A, PageGrid),
            b(Key::G, GoToPage),
            b(Key::S, ToggleFavorite),
            b(Key::L, TogglePlaylist),
            b(Key::Num0, Rate(0)),
            b(Key::Num1, Rate(1)),
            b(Key::Num2, Rate(2)),
            b(Key::Num3, Rate(3)),
            b(Key::Num4, Rate(4)),
            b(Key::Num5, Rate(5)),
            ctrl(Key::T, QuickTag),
            b(Key::Enter, OpenSelected),
            ctrl(Key::F, FocusSearch),
            b(Key::Slash, FocusSearch),
            b(Key::I, ToggleDetails),
            Binding {
                key: Key::I,
                ctrl: false,
                shift: true,
                numpad: false,
                action: ToggleSidebar,
            },
            ctrl(Key::L, OpenLookup),
            ctrl(Key::D, OpenDownloads),
            ctrl_shift(Key::D, OpenDupeChecker),
            ctrl(Key::Comma, OpenSettings),
            b(Key::F5, Rescan),
            ctrl_shift(Key::T, TagManager),
            ctrl(Key::A, SelectAll),
            b(Key::Space, ToggleSelect),
            b(Key::F2, EditTitle),
            b(Key::F1, Help),
            Binding {
                key: Key::F1,
                ctrl: false,
                shift: true,
                numpad: false,
                action: Shortcuts,
            },
            b(Key::Delete, MarkDelete),
            Binding {
                key: Key::H,
                ctrl: false,
                shift: true,
                numpad: false,
                action: HideGallery,
            },
            ctrl(Key::G, GroupGalleries),
            ctrl(Key::Z, Undo),
            b(Key::F9, Tools),
            b(Key::V, CycleView),
            b(Key::N, FullNames),
            b(Key::U, ToggleUnread),
            ctrl(Key::E, OpenFolder),
            b(Key::F12, Panic),
            ctrl(Key::B, ToggleBlur),
            Binding {
                key: Key::A,
                ctrl: false,
                shift: true,
                numpad: false,
                action: Slideshow,
            },
            b(Key::K, AnimPlayPause),
            b(Key::Comma, AnimPrevFrame),
            b(Key::Period, AnimNextFrame),
        ])
    }
}

impl Bindings {
    /// Actions for `scope` whose keys were pressed this frame (key repeat included).
    pub fn triggered(&self, ctx: &egui::Context, scope: Scope) -> Vec<Action> {
        ctx.input(|i| {
            self.0
                .iter()
                .filter(|b| b.action.scope() == scope || b.action.scope() == Scope::Both)
                .filter(|b| {
                    i.key_pressed(b.key)
                        && i.modifiers.command == b.ctrl
                        && i.modifiers.shift == b.shift
                })
                .filter(|b| match (b.alt_in_library(), scope) {
                    (true, Scope::Library) => i.modifiers.alt,
                    (true, _) => true,
                    (false, _) => !i.modifiers.alt,
                })
                .filter(|b| {
                    let on_pad = numpad_down(b.key);
                    // A number-pad binding wants the number pad; a plain digit yields the pad to one.
                    b.numpad == on_pad
                        || (!b.numpad
                            && !self.0.iter().any(|o| {
                                o.numpad
                                    && o.key == b.key
                                    && o.ctrl == b.ctrl
                                    && o.shift == b.shift
                                    && overlap(o.action.scope(), scope)
                            }))
                })
                .map(|b| b.action)
                .collect()
        })
    }

    /// Whether a key bound to `action` was pressed this frame, wherever the user is.
    pub fn pressed(&self, ctx: &egui::Context, action: Action) -> bool {
        ctx.input(|i| {
            self.0.iter().filter(|b| b.action == action).any(|b| {
                i.key_pressed(b.key)
                    && i.modifiers.command == b.ctrl
                    && i.modifiers.shift == b.shift
                    && !i.modifiers.alt
            })
        })
    }

    /// One line per binding: `Action=Ctrl+Shift+Key`.
    pub fn serialize(&self) -> String {
        self.0
            .iter()
            .map(|b| format!("{}={}", b.action.id(), b.combo()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn deserialize(text: &str) -> Bindings {
        let list: Vec<Binding> = text
            .lines()
            .filter_map(|line| {
                let (action, combo) = line.split_once('=')?;
                Binding::parse(combo, Action::from_id(action)?)
            })
            .collect();
        if list.is_empty() {
            return Bindings::default();
        }
        let mut out = Bindings(list);
        // F1 used to open the shortcuts; Help takes it now, as in other Windows programs,
        // and the shortcuts move to Shift+F1 (only if they were still on plain F1).
        if !out.0.iter().any(|b| b.action == Action::Help) {
            for b in out.0.iter_mut().filter(|b| {
                b.action == Action::Shortcuts
                    && b.key == Key::F1
                    && !b.ctrl
                    && !b.shift
                    && !b.numpad
            }) {
                b.shift = true;
            }
        }
        // Page Down / Page Up used to turn one page; they skip several now (saved from before
        // the skip actions existed, and still on their old defaults only).
        for (key, old, new) in [
            (Key::PageDown, Action::NextPage, Action::SkipForward),
            (Key::PageUp, Action::PrevPage, Action::SkipBack),
        ] {
            if !out.0.iter().any(|b| b.action == new) {
                for b in out
                    .0
                    .iter_mut()
                    .filter(|b| b.key == key && b.action == old && !b.ctrl && !b.shift && !b.numpad)
                {
                    b.action = new;
                }
            }
        }
        // Actions added in a newer version get their default keys, unless the keys are taken.
        for d in Bindings::default().0 {
            if !out.0.iter().any(|b| b.action == d.action) && !out.conflicts(&d) {
                out.0.push(d);
            }
        }
        out
    }

    fn conflicts(&self, new: &Binding) -> bool {
        self.0.iter().any(|b| {
            b.key == new.key
                && b.ctrl == new.ctrl
                && b.shift == new.shift
                && b.numpad == new.numpad
                && overlap(b.action.scope(), new.action.scope())
        })
    }

    /// Bind a key combination, taking it away from any action it would clash with.
    pub fn bind(&mut self, new: Binding) {
        self.0.retain(|b| {
            !(b.key == new.key
                && b.ctrl == new.ctrl
                && b.shift == new.shift
                && b.numpad == new.numpad
                && overlap(b.action.scope(), new.action.scope()))
        });
        self.0.push(new);
    }

    /// A button or menu label with the action's key after it: `Full names (N)`.
    /// An action's key for a hover text: "Shortcut: Ctrl+E", empty when it has none.
    /// Labels never carry their key; it goes here (KeyTip::key_tip).
    pub fn tip(&self, action: Action) -> String {
        self.key(action)
            .map(|k| format!("Shortcut: {k}"))
            .unwrap_or_default()
    }

    pub fn with_key(&self, label: &str, action: Action) -> String {
        match self.key(action) {
            Some(k) => format!("{label} ({k})"),
            None => label.to_string(),
        }
    }

    /// The action's (first) key as shown to the user, if it has one.
    pub fn key(&self, action: Action) -> Option<String> {
        self.0.iter().find(|b| b.action == action).map(|b| {
            format!(
                "{}{}",
                if b.alt_in_library() { "Alt+" } else { "" },
                b.shown()
            )
        })
    }
}

fn overlap(a: Scope, b: Scope) -> bool {
    a == b || a == Scope::Both || b == Scope::Both
}

impl App {
    pub fn set_quick_jump(&mut self, on: bool) {
        set_quick_jump(on);
        self.save_setting("quick_jump", (on as u8).to_string());
    }
}

#[derive(Default)]
pub struct ShortcutsUi {
    pub open: bool,
    /// Waiting for a key press to bind to this action.
    capturing: Option<Action>,
}

/// The shortcuts window (Shift+F1): the list below in a window of its own.
pub fn shortcuts_window(app: &mut App, ctx: &egui::Context) {
    if !app.shortcuts.open {
        return;
    }
    let mut open = true;
    egui::Window::new("Keyboard shortcuts")
        .open(&mut open)
        .default_size([560.0, 600.0])
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| shortcuts_contents(app, ui));
        });
    if !open {
        app.shortcuts.open = false;
        app.shortcuts.capturing = None;
    }
}

/// Every action, its keys, and rebinding: in the shortcuts window and on Settings → Shortcuts.
pub fn shortcuts_contents(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let mut changed = false;
    // Capture the next key press for the action being rebound.
    if let Some(action) = app.shortcuts.capturing {
        let pressed = ctx.input(|i| {
            Key::ALL
                .iter()
                .copied()
                .find(|k| i.key_pressed(*k))
                .map(|k| (k, i.modifiers.command, i.modifiers.shift))
        });
        if let Some((key, ctrl, shift)) = pressed {
            if key != Key::Escape {
                app.bindings.bind(Binding {
                    key,
                    ctrl,
                    shift,
                    numpad: numpad_down(key),
                    action,
                });
                changed = true;
            }
            app.shortcuts.capturing = None;
        }
    }
    let mut quick = quick_jump();
    if ui.checkbox(&mut quick, "Quick jump: letters jump to galleries in the library; its letter shortcuts move to Alt+letter").changed() {
        app.set_quick_jump(quick);
    }
    ui.horizontal(|ui| {
        if ui.button("Reset all to defaults").clicked() {
            app.bindings = Bindings::default();
            changed = true;
        }
        if let Some(a) = app.shortcuts.capturing {
            ui.colored_label(
                egui::Color32::from_rgb(255, 205, 60),
                format!("Press a key for \"{}\" (Esc cancels)", a.label()),
            );
        }
    });
    ui.separator();
    for (scope, heading) in [
        (Scope::Reader, "Reader"),
        (Scope::Library, "Library"),
        (Scope::Both, "Everywhere"),
    ] {
        ui.add_space(4.0);
        ui.strong(heading);
        egui::Grid::new(heading).num_columns(3).striped(true).min_col_width(170.0).show(ui, |ui| {
            for &action in Action::ALL.iter().filter(|a| a.scope() == scope) {
                ui.label(action.label());
                ui.horizontal(|ui| {
                    let mut remove = None;
                    for (i, b) in app.bindings.0.iter().enumerate().filter(|(_, b)| b.action == action) {
                        let shown = format!("{}{}", if b.alt_in_library() { "Alt+" } else { "" }, b.shown());
                        let hint = if b.alt_in_library() { "Click to remove this key. Quick jump is on: in the library this needs Alt; in the reader the letter alone works too." } else { "Click to remove this key" };
                        if ui.small_button(shown).on_hover_text(hint).clicked() {
                            remove = Some(i);
                        }
                    }
                    if let Some(i) = remove {
                        app.bindings.0.remove(i);
                        changed = true;
                    }
                });
                if ui.small_button("Add key").clicked() {
                    app.shortcuts.capturing = Some(action);
                }
                ui.end_row();
            }
        });
    }
    if changed {
        app.save_setting("bindings", app.bindings.serialize());
    }
}

/// A button, menu item or box with its action's key in the hover text (labels never show it).
pub trait KeyTip {
    fn key_tip(self, keys: &Bindings, action: Action) -> Self;
}

impl KeyTip for egui::Response {
    fn key_tip(self, keys: &Bindings, action: Action) -> Self {
        match keys.key(action) {
            Some(k) => self.on_hover_text(format!("Shortcut: {k}")),
            None => self,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_chooses_a_copy_and_with_ctrl_hides_it() {
        let press = |key: Key, modifiers: egui::Modifiers, repeat: bool| {
            let mut i = egui::InputState::default();
            i.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat,
                modifiers,
            });
            (choice(&i), hide_choice(&i))
        };
        let (none, ctrl) = (egui::Modifiers::NONE, egui::Modifiers::COMMAND);
        assert_eq!(press(Key::Num2, none, false), (Some(Choice::Nth(2)), None));
        assert_eq!(press(Key::Num2, ctrl, false), (None, Some(2)));
        assert_eq!(press(Key::Q, none, false), (Some(Choice::None), None));
        // Ctrl+Q hides nothing, and a key held down counts once.
        assert_eq!(press(Key::Q, ctrl, false), (None, None));
        assert_eq!(press(Key::Num2, ctrl, true), (None, None));
        let more = ctrl | egui::Modifiers::SHIFT;
        assert_eq!(press(Key::Num2, more, false), (None, None));
    }

    #[test]
    fn bindings_round_trip_and_rebind_without_clashes() {
        let d = Bindings::default();
        let back = Bindings::deserialize(&d.serialize());
        assert_eq!(d.0, back.0);

        // Defaults contain no clash within a scope.
        for (i, a) in d.0.iter().enumerate() {
            for b in &d.0[i + 1..] {
                let same = a.key == b.key && a.ctrl == b.ctrl && a.shift == b.shift;
                assert!(
                    !(same && overlap(a.action.scope(), b.action.scope())),
                    "{a:?} clashes with {b:?}"
                );
            }
        }

        // Rebinding Space to "next gallery" takes it from "next page" (reader) but not from the library's toggle.
        let mut m = Bindings::default();
        m.bind(Binding {
            key: Key::Space,
            ctrl: false,
            shift: false,
            numpad: false,
            action: Action::NextGallery,
        });
        assert!(!m
            .0
            .iter()
            .any(|b| b.key == Key::Space && b.action == Action::NextPage));
        assert!(m
            .0
            .iter()
            .any(|b| b.key == Key::Space && b.action == Action::ToggleSelect));
        let back = Bindings::deserialize(&m.serialize());
        assert_eq!(m.0, back.0);
        assert_eq!(Bindings::deserialize("garbage").0, Bindings::default().0);

        // A number-pad digit is its own key: binding it leaves the top-row digit alone.
        let mut m = Bindings::default();
        m.bind(Binding {
            key: Key::Num0,
            ctrl: false,
            shift: false,
            numpad: true,
            action: Action::Back,
        });
        assert!(m
            .0
            .iter()
            .any(|b| b.key == Key::Num0 && !b.numpad && b.action == Action::Rate(0)));
        let back = Bindings::deserialize(&m.serialize());
        assert_eq!(m.0, back.0);
        assert_eq!(m.with_key("Rate", Action::Rate(0)), "Rate (0)");
        assert!(back
            .0
            .iter()
            .any(|b| b.numpad && b.combo() == "Numpad+0" && b.action == Action::Back));
    }

    #[test]
    fn saved_page_keys_move_to_the_skip_actions() {
        // Saved before the skip and jump actions: Page Down / Up turned one page.
        let old = "NextPage=ArrowRight\nNextPage=PageDown\nPrevPage=ArrowLeft\nPrevPage=PageUp\nBack=Escape";
        let b = Bindings::deserialize(old);
        assert_eq!(b.key(Action::SkipForward).as_deref(), Some("PageDown"));
        assert_eq!(b.key(Action::SkipBack).as_deref(), Some("PageUp"));
        assert_eq!(b.key(Action::JumpHalf).as_deref(), Some("Shift+PageDown"));
        assert_eq!(b.key(Action::JumpThird).as_deref(), Some("Shift+PageUp"));
        assert!(!b
            .0
            .iter()
            .any(|x| x.key == Key::PageDown && x.action == Action::NextPage));
        // Page Down moved by hand to another action stays where it was put.
        let b = Bindings::deserialize("NextGallery=PageDown\nNextPage=ArrowRight");
        assert_eq!(b.key(Action::NextGallery).as_deref(), Some("PageDown"));
        assert_eq!(b.key(Action::SkipForward), None);
    }

    #[test]
    fn saved_keys_from_before_help_give_f1_to_help() {
        // Saved by an older version: no Help, and the shortcuts on F1.
        let old: String = Bindings::default()
            .0
            .iter()
            .filter(|b| b.action != Action::Help)
            .map(|b| {
                format!(
                    "{}={}",
                    b.action.id(),
                    if b.action == Action::Shortcuts {
                        "F1".to_string()
                    } else {
                        b.combo()
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let b = Bindings::deserialize(&old);
        assert_eq!(b.key(Action::Help).as_deref(), Some("F1"));
        assert_eq!(b.key(Action::Shortcuts).as_deref(), Some("Shift+F1"));
        // Shortcuts moved by hand to another key stay there, and Help still gets F1 if it is free.
        let b = Bindings::deserialize(&old.replace("Shortcuts=F1", "Shortcuts=Ctrl+K"));
        assert_eq!(
            (
                b.key(Action::Shortcuts).as_deref(),
                b.key(Action::Help).as_deref()
            ),
            (Some("Ctrl+K"), Some("F1"))
        );
    }
}
