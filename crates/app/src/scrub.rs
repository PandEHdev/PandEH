//! Leaves gallery data out of text that goes into a problem report. Not by looking for
//! titles to take out (the log also names galleries deleted since, search results and
//! searches, none of them known here), but the other way round: only what PandEH
//! itself says is kept, known from the text in its own sources (gathered by build.rs), with
//! small numbers and the sites' names. What isn't recognised is left out.

use std::collections::HashSet;
use std::sync::LazyLock;

/// Stands where something was left out.
pub const GAP: &str = "[…]";

/// Stands for what is filled into a sentence ("{n} galleries").
const FILLED: &str = "\u{1}";

struct Wording {
    /// Every three words in a row.
    threes: HashSet<[&'static str; 3]>,
    /// Every four, for those with a number among them.
    fours: HashSet<[&'static str; 4]>,
    /// The words sentences begin with, up to what is first filled in ("Queued {name}").
    starts: HashSet<Vec<&'static str>>,
}

static WORDING: LazyLock<Wording> = LazyLock::new(|| {
    let mut w = Wording {
        threes: HashSet::new(),
        fours: HashSet::new(),
        starts: HashSet::new(),
    };
    let own = include_str!(concat!(env!("OUT_DIR"), "/wording.txt")).lines();
    for line in own.chain(PANICS.iter().copied()) {
        let words: Vec<&'static str> = filled_in(line)
            .leak()
            .split_whitespace()
            .map(core)
            .filter(|c| !c.is_empty())
            .collect();
        for t in words.windows(3) {
            w.threes.insert([t[0], t[1], t[2]]);
        }
        for t in words.windows(4) {
            w.fours.insert([t[0], t[1], t[2], t[3]]);
        }
        let start: Vec<&str> = words
            .iter()
            .copied()
            .take_while(|c| !c.contains(FILLED))
            .collect();
        if !start.is_empty() && start.len() < 3 && start.len() < words.len() {
            w.starts.insert(start);
        }
    }
    w
});

/// What Rust says when a program error stops it.
const PANICS: &[&str] = &[
    "start byte index {} is not a char boundary; it is inside",
    "end byte index {} is not a char boundary; it is inside",
    "index out of bounds: the len is {} but the index is {}",
    "range start index {} out of range for slice of length {}",
    "range end index {} out of range for slice of length {}",
    "slice index starts at {} but ends at {}",
    "called `Option::unwrap()` on a `None` value",
    "called `Result::unwrap()` on an `Err` value:",
    "attempt to subtract with overflow",
    "attempt to add with overflow",
    "attempt to multiply with overflow",
    "attempt to divide by zero",
    "already mutably borrowed: BorrowError",
    "internal error: entered unreachable code",
];

/// Words that say what happened, kept on their own too.
const PLAIN: &[&str] = &[
    "failed",
    "stopped",
    "stopped at",
    "matched",
    "paused",
    "waiting",
    "HTTP",
    "error",
    "pages",
    "galleries",
    "results",
    "requests",
];

/// What a number before it counts.
const COUNTED: &[&str] = &["pages", "galleries", "results", "requests"];

/// A format string with its `{…}` made FILLED.
fn filled_in(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let Some(end) = rest[i..].find('}') else {
            break;
        };
        out.push_str(FILLED);
        rest = &rest[i + end + 1..];
    }
    out + rest
}

/// A word without the punctuation around it.
fn core(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric() && !FILLED.contains(c))
}

/// Up to four digits ("12", "0.9", "1,024"): a count. More may be a gallery's number.
fn small_number(c: &str) -> bool {
    c.bytes().filter(u8::is_ascii_digit).count() <= 4
        && c.bytes().any(|b| b.is_ascii_digit())
        && c.bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b',')
}

fn site(c: &str) -> bool {
    pandeh_lookup::providers().iter().any(|p| p.name() == c)
}

/// A sentence from the log, its gallery data left out.
pub fn text(s: &str) -> String {
    // A session's first line: which version it was.
    if let Some(version) = s
        .strip_prefix("PandEH ")
        .and_then(|v| v.strip_suffix(" started"))
    {
        if version.len() <= 12 && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return s.to_string();
        }
    }
    let w = &*WORDING;
    let words: Vec<&str> = s.split_whitespace().collect();
    // Punctuation on its own is no word: it goes or stays with what is around it.
    let real: Vec<usize> = (0..words.len())
        .filter(|i| !core(words[*i]).is_empty())
        .collect();
    let said: Vec<&str> = real
        .iter()
        .map(|i| core(words[*i]))
        .map(|c| {
            if small_number(c) || site(c) {
                FILLED
            } else {
                c
            }
        })
        .collect();
    let mut keep = vec![false; words.len()];
    for (n, i) in real.iter().enumerate() {
        // A number or a site only where the program says it: titles have numbers too.
        let next = said.get(n + 1).copied().unwrap_or("");
        let (word, number) = (words[*i], small_number(core(words[*i])));
        keep[*i] = PLAIN.contains(&said[n])
            || (n == 0 && site(core(word)))
            || (number && COUNTED.contains(&next))
            || (number && n > 0 && said[n - 1] == "HTTP")
            || (number && word.starts_with('(') && word.ends_with("%)"));
    }
    // A title's own numbers fit a sentence too easily ("for 9 to"): four words then, two of
    // them the program's, none in a quoted search, and the number not at either end, where a name may be.
    let number: Vec<bool> = real.iter().map(|i| small_number(core(words[*i]))).collect();
    let quoted = |n: usize| words[real[n]].contains(['"', '\'']);
    for (n, t) in said.windows(3).enumerate() {
        if !number[n..n + 3].contains(&true) && w.threes.contains(&[t[0], t[1], t[2]] as &[&str; 3])
        {
            (n..n + 3).for_each(|k| keep[real[k]] = true);
        }
    }
    for (n, t) in said.windows(4).enumerate() {
        let own = t.iter().filter(|c| **c != FILLED).count() >= 2;
        let sure = !number[n] && !number[n + 3] && !(n..n + 4).any(|k| number[k] && quoted(k));
        if own && sure && w.fours.contains(&[t[0], t[1], t[2], t[3]] as &[&str; 4]) {
            (n..n + 4).for_each(|k| keep[real[k]] = true);
        }
    }
    for len in 1..=2.min(said.len()) {
        if w.starts.contains(&said[..len]) {
            (0..len).for_each(|k| keep[real[k]] = true);
        }
    }
    for i in 1..words.len().saturating_sub(1) {
        if core(words[i]).is_empty() {
            keep[i] = keep[i - 1] && keep[i + 1];
        }
    }
    let mut out: Vec<&str> = Vec::new();
    for (word, keep) in words.iter().zip(keep) {
        if keep {
            out.push(word);
        } else if out.last() != Some(&GAP) {
            out.push(GAP);
        }
    }
    out.join(" ")
}

/// A place in the code, "crates\lookup\src\lib.rs:12:5", without the folders it was built in.
fn place(s: &str) -> Option<String> {
    let i = s.find(".rs:")?;
    let numbers = s[i + 4..].trim_end_matches(':');
    if numbers.is_empty() || !numbers.bytes().all(|b| b.is_ascii_digit() || b == b':') {
        return None;
    }
    let mut parts: Vec<&str> = s[..i].rsplit(['\\', '/']).take(3).collect();
    parts.reverse();
    let code = |p: &&str| {
        p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
    };
    parts
        .iter()
        .all(code)
        .then(|| format!("{}.rs:{numbers}", parts.join("/")))
}

/// "thread 'lookup' at crates\…\lib.rs:1:2: what went wrong".
pub fn crash(s: &str) -> String {
    let parsed = || {
        let (thread, rest) = s.strip_prefix("thread '")?.split_once("' at ")?;
        let (at, what) = rest.split_once(": ")?;
        let thread = if thread.len() <= 30
            && thread
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" -_".contains(&b))
        {
            thread
        } else {
            GAP
        };
        Some(format!(
            "thread '{thread}' at {}: {}",
            place(at)?,
            text(what)
        ))
    };
    parsed().unwrap_or_else(|| text(s))
}

/// Lines of the log file: "2026-11-25 05:55:18 info  lookup   …", and a crash's backtrace.
pub fn log(s: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for l in s.lines() {
        let said = match entry(l) {
            Some((head, what)) => match what.strip_prefix("Panic on ") {
                Some(p) if head.contains(" crash ") => format!("{head}Panic on {}", crash(p)),
                _ => format!("{head}{}", text(what)),
            },
            None => backtrace(l).unwrap_or_else(|| GAP.into()),
        };
        if said != GAP || out.last().is_none_or(|o| o != GAP) {
            out.push(said);
        }
    }
    out.join("\n")
}

/// A log line's head (when, how serious, which part) and its text.
fn entry(l: &str) -> Option<(&str, &str)> {
    let stamp = l.get(..20)?;
    if !stamp
        .bytes()
        .all(|b| b.is_ascii_digit() || b" -:".contains(&b))
    {
        return None;
    }
    let head = l.get(..35)?;
    let mut parts = head[20..].split_whitespace();
    let (level, part) = (parts.next()?, parts.next()?);
    let known = ["info", "warn", "error"].contains(&level)
        && part.bytes().all(|b| b.is_ascii_lowercase())
        && parts.next().is_none()
        && head.ends_with(' ');
    known.then(|| (head, &l[35..]))
}

/// "  12: pandeh::main" or "     at src\main.rs:3:4".
fn backtrace(l: &str) -> Option<String> {
    let t = l.trim_start();
    if let Some(at) = t.strip_prefix("at ") {
        return Some(format!("      at {}", place(at)?));
    }
    let (n, name) = t.split_once(": ")?;
    let function = name.is_ascii() && (name.contains("::") || !name.contains(' '));
    (n.bytes().all(|b| b.is_ascii_digit()) && function).then(|| format!("{n:>4}: {name}"))
}

/// A setting as listed in the report: switches, small numbers and choices as they are; what
/// may name a gallery, a folder or a server is only said to be set.
pub fn setting(key: &str, value: &str) -> String {
    let base = key.split_once(':').map_or(key, |k| k.0);
    let choice = pandeh_core::export::carried_setting(key)
        && !["download_dir", "download_template", "rename_template"].contains(&key);
    if value.is_empty() || small_number(value) || (choice && value.len() <= 200) {
        format!(
            "{} = {}",
            if choice { key } else { base },
            value.replace('\n', " ")
        )
    } else {
        format!("{base} = {GAP}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_programs_own_wording_is_kept() {
        let t =
            "(C99) [Invented Circle (Akane)] Paper Lanterns of the North 2 | 紙の灯籠 [English]";
        for s in [
            format!("ExHentai: no match for {t}"),
            format!("ExHentai: matched {t} (97%)"),
            "E-Hentai: no hits for \"akane paper lanterns\"; trying a looser search".to_string(),
            format!("Linked {t} to https://exhentai.org/g/3999999/abcdef0123/"),
            format!("Queued {t}"),
            format!(r"Renamed D:\Library\Akane\{t} to {t}"),
            "Gallery 3999999: favorite category Akane".into(),
        ] {
            let out = text(&s);
            for leak in [
                "Invented", "Circle", "Akane", "akane", "Paper", "paper", "Lanterns", "lanterns",
                "North", "紙", "English", "3999999", "abcdef", "http", "D:", "Library",
            ] {
                assert!(!out.contains(leak), "{leak} in {out}");
            }
        }
        assert_eq!(
            text(&format!("ExHentai: no match for {t}")),
            "ExHentai: no match for […]"
        );
        assert_eq!(text(&format!("Queued {t}")), "Queued […]");
        assert_eq!(
            text(&format!("ExHentai: matched {t} (97%)")),
            "ExHentai: matched […] (97%)"
        );
        assert_eq!(
            text("Koakuma: no match for 9 to 5 2021 05 22"),
            "Koakuma: no match for […]"
        );
        assert_eq!(
            text("Koakuma: no hits for \"9 to 5\" either; trying its longest words \"9 5\""),
            "Koakuma: no hits for […] either; trying its longest words […]"
        );
        assert_eq!(
            text("Koakuma: 40 requests in a row; resting 3 minutes"),
            "Koakuma: 40 requests in a row; resting 3 minutes"
        );
        assert_eq!(
            text("ExHentai: metadata for 25 galleries"),
            "ExHentai: metadata for 25 galleries"
        );
        assert_eq!(text("Something nobody wrote here"), GAP);
        assert_eq!(
            text("Queued Lanterns 5 (image by image)"),
            "Queued […] (image by image)"
        );
        assert_eq!(text("PandEH 0.14.1 started"), "PandEH 0.14.1 started");
        assert_eq!(text(""), "");
    }

    #[test]
    fn a_crash_keeps_where_and_what() {
        let c = r"thread 'lookup' at crates\lookup\src\ehentai.rs:453:25: end byte index 600 is not a char boundary; it is inside 'ゆ' (bytes 598..601 of string)";
        let out = crash(c);
        assert!(out.starts_with("thread 'lookup' at lookup/src/ehentai.rs:453:25: end byte index 600 is not a char boundary; it is inside […]"), "{out}");
        assert!(!out.contains('ゆ'));
        let log_text = format!(
            "2026-12-22 15:00:00 info  lookup   ExHentai: no match for Paper Lanterns\n2026-12-22 15:00:01 error crash    Panic on {c}\n   0: std::backtrace::Backtrace::create\n             at C:\\Users\\Someone\\.cargo\\x\\src\\lib.rs:12:5\nPaper Lanterns\n 紙の灯籠\n   3: Paper Lanterns"
        );
        let out = log(&log_text);
        assert!(
            !out.contains("Paper") && !out.contains('紙') && !out.contains("Someone"),
            "{out}"
        );
        assert!(
            out.contains("2026-12-22 15:00:01 error crash    Panic on thread 'lookup' at")
                && out.contains("Backtrace::create")
                && out.contains("at x/src/lib.rs:12:5"),
            "{out}"
        );
        assert_eq!(out.lines().count(), 5, "{out}");
    }

    #[test]
    fn settings_that_may_name_something_are_only_said_to_be_set() {
        assert_eq!(setting("skip_marked", "1"), "skip_marked = 1");
        assert_eq!(setting("sort", "title"), "sort = title");
        assert_eq!(setting("download_dir", r"D:\Library"), "download_dir = […]");
        assert_eq!(
            setting("ai_instructions_review", "Prefer Akane"),
            "ai_instructions_review = […]"
        );
        assert_eq!(
            setting("newer_for:3999999", "12 1797000000000 1"),
            "newer_for = […]"
        );
    }
}
