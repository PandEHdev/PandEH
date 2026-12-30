//! What the program is doing: a log of what happened (kept in memory for the
//! activity window and appended to a file for later debugging) and the
//! operations running right now (for the status bar). Usable from any thread.
//! Nothing secret goes in here: no cookies, no passwords.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    /// Number of this entry since the program started (for "anything new?").
    pub seq: u64,
    pub at_ms: i64,
    pub level: Level,
    /// The part of the program: "scan", "lookup", "tools", …
    pub source: &'static str,
    pub text: String,
}

/// Entries kept in memory.
const KEEP: usize = 2000;
/// The log file is started afresh (the old one kept as .old) beyond this size.
const FILE_MAX: u64 = 4 << 20;

static ENTRIES: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
static SEQ: AtomicU64 = AtomicU64::new(0);
static FILE: Mutex<Option<(PathBuf, std::fs::File)>> = Mutex::new(None);

/// Running operations: (id, source, what it is doing now).
/// (number, source, text, whether the program does it by itself).
static RUNNING: Mutex<Vec<(u64, &'static str, String, bool)>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// The operation this thread is running, for `progress`.
    static CURRENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// What this thread is at work on, for a crash to name.
    static AT_WORK_ON: std::cell::RefCell<Work> = const { std::cell::RefCell::new(Work::Nothing) };
}

enum Work {
    Nothing,
    Gallery(i64),
    File(String),
}

/// Until dropped, a crash on this thread says what it was working on (see `on_gallery`).
#[must_use = "it is forgotten once this is dropped"]
pub struct WorkingOn(Work);

/// This thread now works on a gallery. A crash says where in the code it happened, but not
/// which title or picture set it off; with this the log names the gallery, by its number.
pub fn on_gallery(id: i64) -> WorkingOn {
    work_on(Work::Gallery(id))
}

/// The same for a file or folder that has no number yet (one being scanned in).
pub fn on_file(path: &str) -> WorkingOn {
    work_on(Work::File(path.to_string()))
}

fn work_on(new: Work) -> WorkingOn {
    WorkingOn(AT_WORK_ON.with(|w| w.replace(new)))
}

impl Drop for WorkingOn {
    fn drop(&mut self) {
        let before = std::mem::replace(&mut self.0, Work::Nothing);
        let _ = AT_WORK_ON.try_with(|w| w.replace(before));
    }
}

fn working_on() -> Option<String> {
    AT_WORK_ON
        .try_with(|w| match &*w.try_borrow().ok()? {
            Work::Nothing => None,
            Work::Gallery(id) => Some(format!("It was working on gallery #{id}")),
            Work::File(path) => Some(format!("It was working on {}", path.replace('\n', " "))),
        })
        .ok()?
}

/// Also write the log to `<dir>/pandeh.log`.
pub fn init(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join("pandeh.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > FILE_MAX) {
        let _ = std::fs::rename(&path, dir.join("pandeh.log.old"));
    }
    // Before this session's lines: what the last one ended with.
    // (Just started afresh: the last session is in the .old file.)
    let last = std::fs::read_to_string(&path)
        .ok()
        .filter(|s| s.lines().any(is_start))
        .or_else(|| std::fs::read_to_string(dir.join("pandeh.log.old")).ok());
    *PREVIOUS_CRASH.lock().unwrap_or_else(|e| e.into_inner()) =
        last.as_deref().and_then(crash_in_last_session);
    if let Ok(f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some((path, f));
    }
    info(
        "app",
        format!("PandEH {} started", env!("CARGO_PKG_VERSION")),
    );
}

static PREVIOUS_CRASH: Mutex<Option<String>> = Mutex::new(None);

/// The first crash (panic) the last session logged: "thread 'main' at file:line: message",
/// and on a second line what it was working on, when that is known.
/// Only crashes: a session killed or ended by Windows shutting down leaves nothing to say.
pub fn previous_crash() -> Option<String> {
    PREVIOUS_CRASH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Forget it, once the user has dismissed the notice.
pub fn clear_previous_crash() {
    *PREVIOUS_CRASH.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// A session's first line: "2026-11-25 05:55:18 info  app      PandEH 0.11.13 started".
fn is_start(line: &str) -> bool {
    line.contains(" app      PandEH ") && line.ends_with(" started")
}

fn crash_in_last_session(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().collect();
    // Without a start line there is no telling which session a crash is from.
    let from = lines.iter().rposition(|l| is_start(l))?;
    let panic = |l: &str| Some(l.split_once(" crash    Panic on ")?.1.to_string());
    let (at, crash) = (from..lines.len()).find_map(|i| Some((i, panic(lines[i])?)))?;
    // Written right after it (a message of several lines comes between).
    let on = lines[at + 1..]
        .iter()
        .take(40)
        .take_while(|l| panic(l).is_none())
        .find_map(|l| l.split_once(" crash    It was working on "));
    Some(match on {
        Some((_, what)) => format!("{crash}\nIt was working on {what}"),
        None => crash,
    })
}

/// The last `n` lines of the log file (this session and those before it).
pub fn tail(n: usize) -> String {
    let Some(path) = file_path() else {
        return String::new();
    };
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Write any panic (any thread) to the log, with where it happened and a
/// backtrace, before the default handling. A windowed program has no console,
/// so without this a crash leaves no trace.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed").to_string();
        let msg = p
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let at = p
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_default();
        let bt = std::backtrace::Backtrace::force_capture();
        // Written straight to the file (not via `add`): the in-memory lock may be
        // the thing that is poisoned, and the duplicate filter must not drop it.
        if let Some((_, f)) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = writeln!(
                f,
                "{} error crash    Panic on thread '{name}' at {at}: {msg}",
                stamp(crate::now_ms())
            );
            if let Some(on) = working_on() {
                let _ = writeln!(f, "{} error crash    {on}", stamp(crate::now_ms()));
            }
            let _ = writeln!(f, "{bt}");
            let _ = f.flush();
        }
        default(p);
    }));
}

/// Where the log file is, once `init` has run.
pub fn file_path() -> Option<PathBuf> {
    FILE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|(p, _)| p.clone())
}

/// Keep a copy of a web page PandEH could not read, beside the log, so it
/// can be looked at. Lines carrying the account's API key are left out. Returns
/// where it went (nothing when there is no log folder).
pub fn save_page(name: &str, body: &str) -> Option<PathBuf> {
    let dir = file_path()?.parent()?.to_path_buf();
    let path = dir.join(format!("{name}.html"));
    let kept: String = body
        .lines()
        .filter(|l| !l.contains("apikey") && !l.contains("apiuid"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, kept).ok()?;
    Some(path)
}

pub fn add(level: Level, source: &'static str, text: impl Into<String>) {
    let text: String = text.into();
    // The same line again within a minute (a page re-drawn, a retry) says nothing new.
    {
        let list = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
        let now = crate::now_ms();
        if list
            .iter()
            .rev()
            .take(20)
            .any(|e| e.source == source && e.text == text && now - e.at_ms < 60_000)
        {
            return;
        }
    }
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let at_ms = crate::now_ms();
    if let Some((_, f)) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = writeln!(
            f,
            "{} {:5} {:8} {}",
            stamp(at_ms),
            level.label(),
            source,
            text.replace('\n', " | ")
        );
    }
    let mut list = ENTRIES.lock().unwrap_or_else(|e| e.into_inner());
    if list.len() >= KEEP {
        list.pop_front();
    }
    list.push_back(Entry {
        seq,
        at_ms,
        level,
        source,
        text,
    });
}

pub fn info(source: &'static str, text: impl Into<String>) {
    add(Level::Info, source, text);
}

pub fn warn(source: &'static str, text: impl Into<String>) {
    add(Level::Warn, source, text);
}

pub fn error(source: &'static str, text: impl Into<String>) {
    add(Level::Error, source, text);
}

/// The number of the newest entry (0 before any).
pub fn last_seq() -> u64 {
    SEQ.load(Ordering::Relaxed)
}

/// Entries newer than `seq`, oldest first.
pub fn since(seq: u64) -> Vec<Entry> {
    ENTRIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|e| e.seq > seq)
        .cloned()
        .collect()
}

/// An operation running in the background. It shows in the status bar until
/// dropped; `progress` (from the same thread) updates what it says.
pub struct Activity {
    id: u64,
    previous: u64,
}

/// Start an operation: logged, and listed as running until the guard is dropped.
pub fn begin(source: &'static str, text: impl Into<String>) -> Activity {
    let text = text.into();
    info(source, format!("{text}…"));
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    RUNNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((id, source, text, false));
    let previous = CURRENT.with(|c| c.replace(id));
    Activity { id, previous }
}

impl Activity {
    /// Whether it is one the program does by itself (see `in_background`).
    pub fn is_background(&self) -> bool {
        RUNNING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|r| r.0 == self.id && r.3)
    }

    pub fn set(&self, text: impl Into<String>) {
        set_running(self.id, text.into());
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|r| r.0 != self.id);
        CURRENT.with(|c| c.set(self.previous));
    }
}

fn set_running(id: u64, text: String) {
    if let Some(r) = RUNNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter_mut()
        .find(|r| r.0 == id)
    {
        r.2 = text;
    }
}

/// Update what this thread's current operation says ("Packing 3 of 10: …").
pub fn progress(text: impl Into<String>) {
    let id = CURRENT.with(|c| c.get());
    if id != 0 {
        set_running(id, text.into());
    }
}

/// Whether this thread's current operation is one the program does by itself, which nobody
/// waits for: the status bar then only says that something goes on in the background.
pub fn in_background(on: bool) {
    let id = CURRENT.with(|c| c.get());
    let mut list = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = list.iter_mut().find(|r| r.0 == id) {
        r.3 = on;
    }
}

/// What is running now, as (source, text): what was asked for, and what the program does by
/// itself (see `in_background`).
pub fn running_apart() -> [Vec<(&'static str, String)>; 2] {
    let list = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    [false, true].map(|own| {
        list.iter()
            .filter(|r| r.3 == own)
            .map(|r| (r.1, r.2.clone()))
            .collect()
    })
}

/// What is running now: (source, text), oldest first.
pub fn running() -> Vec<(&'static str, String)> {
    RUNNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|r| (r.1, r.2.clone()))
        .collect()
}

/// "2026-11-13 02:08:41", local time.
pub fn stamp(at_ms: i64) -> String {
    let secs = at_ms.div_euclid(1000) + crate::platform::utc_offset_secs();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to a calendar date.
pub fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

/// The other way round: days since 1970-01-01 of a calendar date.
pub fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = y - (m <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_both_ways() {
        for n in [-800, 0, 59, 60, 11_016, 11_017, 20_000, 20_814] {
            let (y, m, d) = civil(n);
            assert_eq!(days(y, m, d), n);
        }
        assert_eq!(days(2000, 3, 1), 11_017);
    }

    #[test]
    fn a_crash_is_noticed_only_in_the_last_session() {
        let older = "2026-11-17 19:48:00 info  app      PandEH 0.5.0 started\n\
                     2026-11-17 19:48:34 error crash    Panic on thread 'main' at wgpu_core.rs:4036:26: Validation Error\n";
        let clean = "2026-11-18 10:00:00 info  app      PandEH 0.6.0 started\n\
                     2026-11-18 10:00:05 info  browser  Download started\n";
        assert_eq!(crash_in_last_session(&format!("{older}{clean}")), None);
        let crashed = "2026-11-19 09:00:00 info  app      PandEH 0.7.0 started\n\
                       2026-11-19 09:30:00 error crash    Panic on thread 'lookup' at lib.rs:1:1: boom\n   0: backtrace line\n";
        assert_eq!(
            crash_in_last_session(&format!("{older}{clean}{crashed}")).as_deref(),
            Some("thread 'lookup' at lib.rs:1:1: boom")
        );
        // What it was working on comes with it, but not a later crash's.
        let on = "2026-11-19 09:30:00 error crash    It was working on gallery #12\n";
        assert_eq!(
            crash_in_last_session(&format!("{crashed}{on}")).as_deref(),
            Some("thread 'lookup' at lib.rs:1:1: boom\nIt was working on gallery #12")
        );
        let second = "2026-11-19 09:31:00 error crash    Panic on thread 'x' at lib.rs:2:2: b\n";
        assert_eq!(
            crash_in_last_session(&format!("{crashed}{second}{on}")).as_deref(),
            Some("thread 'lookup' at lib.rs:1:1: boom")
        );
        // A log that names no start (another program's, say): an old crash is not news.
        assert_eq!(
            crash_in_last_session(&older.replace("PandEH", "Other")),
            None
        );
    }

    #[test]
    fn a_thread_knows_what_it_works_on() {
        assert_eq!(working_on(), None);
        let outer = on_file("Akane/Paper Lanterns.zip");
        {
            let _inner = on_gallery(12);
            assert_eq!(
                working_on().as_deref(),
                Some("It was working on gallery #12")
            );
        }
        assert_eq!(
            working_on().as_deref(),
            Some("It was working on Akane/Paper Lanterns.zip")
        );
        drop(outer);
        assert_eq!(working_on(), None);
    }

    #[test]
    fn entries_activities_and_dates() {
        let before = last_seq();
        info("test", "one");
        warn("test", "two");
        let new = since(before);
        assert!(
            new.iter().any(|e| e.text == "one")
                && new
                    .iter()
                    .any(|e| e.level == Level::Warn && e.text == "two")
        );
        {
            let act = begin("test", "Doing a thing");
            progress("Doing a thing: 2 of 5");
            let n = last_seq();
            info("test", "repeat me");
            info("test", "repeat me");
            assert_eq!(since(n).iter().filter(|e| e.text == "repeat me").count(), 1);
            assert!(running().iter().any(|r| r.1 == "Doing a thing: 2 of 5"));
            act.set("Almost");
            assert!(running().iter().any(|r| r.1 == "Almost"));
            // By itself, it is told apart; and back.
            let at = |i: usize| running_apart()[i].iter().any(|r| r.1 == "Almost");
            assert!(at(0) && !at(1));
            in_background(true);
            assert!(!at(0) && at(1));
            in_background(false);
            assert!(at(0) && !at(1));
        }
        assert!(!running().iter().any(|r| r.1 == "Almost"));
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_405), (2025, 11, 13));
    }
}
