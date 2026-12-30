//! Anonymizes text that goes into a problem report: what names a gallery is replaced with a
//! label, the same one every time, so a report still says which lines are about the same thing.
//! A gallery of the library is named by its number in PandEH ("[gallery #12]"), which says
//! nothing to anyone else, but finds it here (`id:12` in the search box).
//!
//! What needs a label is not found by looking for titles (the log also names galleries
//! deleted since, search results and searches, none of them known here), but the other way
//! round: only what PandEH itself says is kept, known from the text in its own sources
//! (gathered by build.rs), with small numbers and the sites' names. The rest gets a label.

use pandeh_core::rusqlite::{self, Connection};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

/// Stands where something is left out altogether.
pub const GAP: &str = "[…]";

/// Stands for what is filled into a sentence ("{n} galleries").
const FILLED: &str = "\u{1}";

struct Wording {
    /// Every three words in a row.
    threes: HashSet<[&'static str; 3]>,
    /// Every four, for those with a number among them.
    fours: HashSet<[&'static str; 4]>,
    /// Every six: enough of the program's words to be sure of the numbers at their ends.
    sixes: HashSet<[&'static str; 6]>,
    /// The words sentences begin with, up to what is first filled in ("Queued {name}").
    starts: HashSet<Vec<&'static str>>,
}

static WORDING: LazyLock<Wording> = LazyLock::new(|| {
    let mut w = Wording {
        threes: HashSet::new(),
        fours: HashSet::new(),
        sixes: HashSet::new(),
        starts: HashSet::new(),
    };
    let own = include_str!(concat!(env!("OUT_DIR"), "/wording.txt")).lines();
    for line in own.chain(PANICS.iter().chain(WINDOWS).copied()) {
        let words: Vec<&'static str> = filled_in(line)
            .leak()
            .split_whitespace()
            .map(core)
            .filter(|c| !c.is_empty())
            // As in what is compared with it: a site named is any site.
            .map(|c| if site(c) { FILLED } else { c })
            .collect();
        for t in words.windows(3) {
            w.threes.insert([t[0], t[1], t[2]]);
        }
        for t in words.windows(4) {
            w.fours.insert([t[0], t[1], t[2], t[3]]);
        }
        for t in words.windows(6) {
            w.sixes.insert([t[0], t[1], t[2], t[3], t[4], t[5]]);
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

/// What Windows says when a file could not be read or written: what went wrong, and no names.
const WINDOWS: &[&str] = &[
    "The system cannot find the file specified. (os error",
    "The system cannot find the path specified. (os error",
    "Access is denied. (os error",
    "The process cannot access the file because it is being used by another process. (os error",
    "There is not enough space on the disk. (os error",
    "The filename, directory name, or volume label syntax is incorrect. (os error",
    "The network path was not found. (os error",
    "The specified network name is no longer available. (os error",
    "The device is not ready. (os error",
    "Cannot create a file when that file already exists. (os error",
    "The directory is not empty. (os error",
    "The filename or extension is too long. (os error",
    "An unexpected network error occurred. (os error",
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

/// A library's worth of galleries ("24301 galleries"), more than `small_number` allows.
fn count(c: &str) -> bool {
    c.len() <= 6 && !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit())
}

/// A number alone, with its unit or without ("12", "1.3 s"): it names nothing.
fn measure(s: &str) -> bool {
    let mut words = s.split_whitespace().map(core);
    words.next().is_some_and(small_number)
        && words.all(|w| ["s", "ms", "min", "KB", "MB", "GB", "GP"].contains(&w))
}

/// What the program itself puts between words; other marks may come from a title.
fn own_mark(s: &str) -> bool {
    s.chars().all(|c| c.is_ascii() || "…→·—–".contains(c))
}

fn site(c: &str) -> bool {
    pandeh_lookup::providers().iter().any(|p| p.name() == c)
}

/// Every name and link the library knows, with the gallery it belongs to.
#[derive(Default)]
struct Names {
    /// Folder and file names, shown titles and the sites' titles. Several galleries can share one.
    names: HashMap<String, Vec<i64>>,
    /// The first two characters of each, to pass over most places in a line at once.
    heads: HashSet<(char, char)>,
    longest: usize,
    links: HashMap<String, i64>,
    /// E-Hentai's gallery numbers.
    gids: HashMap<String, i64>,
}

fn head(s: &str) -> Option<(char, char)> {
    let mut c = s.chars();
    Some((c.next()?, c.next()?))
}

/// A link without what differs between two ways of writing it.
fn plain_link(url: &str) -> &str {
    let u = url.split(['?', '#']).next().unwrap_or(url);
    let u = u.split_once("://").map_or(u, |x| x.1);
    u.trim_end_matches('/')
}

/// The gallery's number in an E-Hentai or ExHentai link.
fn gid_of(url: &str) -> Option<&str> {
    let gid = url.split_once("hentai.org/g/")?.1.split('/').next()?;
    (!gid.is_empty() && gid.bytes().all(|b| b.is_ascii_digit())).then_some(gid)
}

impl Names {
    fn load(conn: &Connection) -> rusqlite::Result<Names> {
        let mut n = Names::default();
        let mut st = conn.prepare(
            "SELECT id, path, folder_name, display_title, site_title, site_title_jpn FROM galleries",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            for col in 1..6 {
                let name = r.get_ref(col)?.as_str_or_null()?.unwrap_or_default();
                // The folders it lies in are not its name.
                let name = if col == 1 {
                    name.rsplit('/').next().unwrap_or(name)
                } else {
                    name
                };
                n.add(id, name);
            }
        }
        let mut st = conn.prepare("SELECT gallery_id, url FROM gallery_sources")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            n.add_link(r.get(0)?, r.get_ref(1)?.as_str()?);
        }
        Ok(n)
    }

    fn add(&mut self, id: i64, name: &str) {
        // The log writes a line's breaks and spaces as they are, but never around a name.
        let name = name.trim();
        // "A" or "12" is found everywhere.
        if name.chars().count() < 3 || !name.contains(char::is_alphabetic) {
            return;
        }
        self.longest = self.longest.max(name.len());
        self.heads.extend(head(name));
        match self.names.get_mut(name) {
            Some(ids) if ids.contains(&id) => {}
            Some(ids) => ids.push(id),
            None => {
                self.names.insert(name.to_string(), vec![id]);
            }
        }
    }

    fn add_link(&mut self, id: i64, url: &str) {
        self.links.entry(plain_link(url).to_string()).or_insert(id);
        if let Some(gid) = gid_of(url) {
            self.gids.entry(gid.to_string()).or_insert(id);
        }
    }

    /// Where `s` has one of the names, the longest one where several start.
    fn find(&self, s: &str, taken: &[Range<usize>]) -> Vec<(Range<usize>, Stand)> {
        let mut out: Vec<(Range<usize>, Stand)> = Vec::new();
        if self.names.is_empty() {
            return out;
        }
        // Names begin and end where words do.
        let mut before = ' ';
        let (mut starts, mut ends) = (Vec::new(), Vec::new());
        for (i, c) in s.char_indices() {
            if !before.is_alphanumeric() && !c.is_whitespace() {
                starts.push(i);
            }
            if !c.is_alphanumeric() && !before.is_whitespace() {
                ends.push(i);
            }
            before = c;
        }
        ends.push(s.len());
        let mut from = 0;
        for a in starts {
            if a < from
                || taken.iter().any(|t| t.contains(&a))
                || !head(&s[a..]).is_some_and(|h| self.heads.contains(&h))
            {
                continue;
            }
            let last = ends.partition_point(|e| *e <= a + self.longest);
            for &b in ends[..last].iter().rev() {
                if b <= a {
                    break;
                }
                if let Some(ids) = self.names.get(&s[a..b]) {
                    if !taken.iter().any(|t| t.start < b && a < t.end) {
                        out.push((a..b, Stand::Gallery(ids.clone())));
                        from = b;
                        break;
                    }
                }
            }
        }
        out
    }
}

/// What a bracket in the report stands for.
#[derive(Clone, Debug, PartialEq)]
enum Stand {
    /// One of the library's own (or one of several with the same name).
    Gallery(Vec<i64>),
    Link,
}

/// A piece of a sentence: a word, or something that has a bracket stand for it.
struct Part<'a> {
    text: &'a str,
    at: usize,
    /// A space comes before it.
    spaced: bool,
    stand: Option<Stand>,
}

fn split<'a>(s: &'a str, stands: &[(Range<usize>, Stand)]) -> Vec<Part<'a>> {
    let mut parts: Vec<Part> = Vec::new();
    let spaced = |at: usize| s[..at].chars().next_back().is_none_or(char::is_whitespace);
    let words = |from: usize, to: usize, parts: &mut Vec<Part<'a>>| {
        for w in s[from..to].split_whitespace() {
            // Where it is in the sentence: split_whitespace gives parts of the same text.
            let at = w.as_ptr() as usize - s.as_ptr() as usize;
            parts.push(Part {
                text: w,
                at,
                spaced: spaced(at),
                stand: None,
            });
        }
    };
    let mut from = 0;
    for (r, stand) in stands {
        words(from, r.start, &mut parts);
        parts.push(Part {
            text: &s[r.clone()],
            at: r.start,
            spaced: spaced(r.start),
            stand: Some(stand.clone()),
        });
        from = r.end;
    }
    words(from, s.len(), &mut parts);
    parts
}

/// Web addresses in a sentence.
fn links(s: &str) -> Vec<(Range<usize>, Stand)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = s[from..].find("http") {
        let a = from + i;
        let rest = &s[a..];
        if !rest.starts_with("http://") && !rest.starts_with("https://") {
            from = a + 4;
            continue;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches(['"', '\'', ')', '.', ',', ';', ':', ']', '…']);
        out.push((a..a + url.len(), Stand::Link));
        from = a + url.len();
    }
    out
}

/// Which pieces are the program's own wording. In a crash's message numbers are kept too,
/// however long: they say where in a text it went wrong.
fn wording(parts: &[Part], crash: bool) -> Vec<bool> {
    let w = &*WORDING;
    // Punctuation on its own is no word: it goes or stays with what is around it.
    let real: Vec<usize> = (0..parts.len())
        .filter(|i| parts[*i].stand.is_some() || !core(parts[*i].text).is_empty())
        .collect();
    let number: Vec<bool> = real
        .iter()
        .map(|i| {
            let c = core(parts[*i].text);
            parts[*i].stand.is_none()
                && (small_number(c)
                    || (crash && c.len() <= 12 && c.bytes().all(|b| b.is_ascii_digit())))
        })
        .collect();
    let said: Vec<&str> = real
        .iter()
        .zip(&number)
        .map(|(i, number)| {
            let c = core(parts[*i].text);
            if *number || parts[*i].stand.is_some() || site(c) {
                FILLED
            } else {
                c
            }
        })
        .collect();
    let mut keep = vec![false; parts.len()];
    for (n, i) in real.iter().enumerate() {
        // A number or a site only where the program says it: titles have numbers too.
        let next = said.get(n + 1).copied().unwrap_or("");
        let word = parts[*i].text;
        keep[*i] = parts[*i].stand.is_some()
            || PLAIN.contains(&said[n])
            || (n == 0 && site(core(word)))
            || (number[n] && COUNTED.contains(&next))
            || (count(core(word)) && COUNTED.contains(&next))
            || (number[n] && n > 0 && said[n - 1] == "HTTP")
            || (number[n] && n > 1 && said[n - 2..n] == ["os", "error"])
            || (number[n] && word.starts_with('(') && word.ends_with("%)"));
    }
    // A title's own numbers fit a sentence too easily ("for 9 to"): four words then, two of
    // them the program's, none in a quoted search, and the number not at either end, where a name may be.
    let quoted = |n: usize| parts[real[n]].text.contains(['"', '\'']);
    for (n, t) in said.windows(3).enumerate() {
        if !number[n..n + 3].contains(&true) && w.threes.contains(&[t[0], t[1], t[2]] as &[&str; 3])
        {
            (n..n + 3).for_each(|k| keep[real[k]] = true);
        }
    }
    for (n, t) in said.windows(4).enumerate() {
        let own = t.iter().filter(|c| **c != FILLED).count() >= 2;
        let ends = crash || (!number[n] && !number[n + 3]);
        let sure = ends && !(n..n + 4).any(|k| number[k] && quoted(k));
        if own && sure && w.fours.contains(&[t[0], t[1], t[2], t[3]] as &[&str; 4]) {
            (n..n + 4).for_each(|k| keep[real[k]] = true);
        }
    }
    for (n, t) in said.windows(6).enumerate() {
        let own = t.iter().filter(|c| **c != FILLED).count() >= 3;
        let sure = own && !(n..n + 6).any(|k| number[k] && quoted(k));
        if sure
            && w.sixes
                .contains(&[t[0], t[1], t[2], t[3], t[4], t[5]] as &[&str; 6])
        {
            (n..n + 6).for_each(|k| keep[real[k]] = true);
        }
    }
    for len in 1..=2.min(said.len()) {
        if w.starts.contains(&said[..len]) {
            (0..len).for_each(|k| keep[real[k]] = true);
        }
    }
    for i in 0..parts.len() {
        if parts[i].stand.is_none() && core(parts[i].text).is_empty() && own_mark(parts[i].text) {
            let around = (i > 0).then(|| keep[i - 1]);
            // The colon after a name belongs to it, whatever comes next.
            if !parts[i].spaced && around == Some(true) && !parts[i].text.contains(['/', '\\']) {
                keep[i] = true;
                continue;
            }
            let after = parts.get(i + 1).map(|_| keep[i + 1]);
            keep[i] = around.or(after).unwrap_or(false) && after.unwrap_or(true);
        }
    }
    keep
}

/// Whether the name found at `k` is all that is named there. A gallery called "Lanterns" is
/// not the one meant by "Paper Lanterns 2", nor by an artist of that name.
fn whole(parts: &[Part], keep: &[bool], k: usize) -> bool {
    // A folder on the way to another gallery, not one itself.
    let folder = parts.get(k + 1).is_some_and(|p| {
        !p.spaced
            && p.text.starts_with(['/', '\\'])
            && parts
                .get(k + 2)
                .is_some_and(|q| !q.spaced && q.stand.is_some())
    });
    if folder {
        return false;
    }
    let word = |i: &usize| parts[*i].stand.is_some() || !core(parts[*i].text).is_empty();
    let left = (0..k).rev().find(word).is_none_or(|i| {
        // The folders before a file's name.
        keep[i] || (i + 1 == k && !parts[k].spaced && parts[i].text.ends_with(['/', '\\']))
    });
    let right = (k + 1..parts.len()).find(word).is_none_or(|i| {
        let next = &parts[k + 1];
        // A file in it, or "name: what went wrong".
        let ends = !next.spaced && next.text.starts_with(['/', '\\', ':', ';', ',']);
        keep[i] || (ends && parts[k].text.chars().count() >= 8)
    });
    left && right
}

/// Something the report has a label for, other than the library's galleries.
struct Label {
    /// "text 3", "ExHentai link 4".
    name: String,
    /// What it was like, when there is more to say than that it was short and plain.
    like: Option<String>,
}

#[derive(Default)]
struct Labels {
    of: HashMap<String, usize>,
    list: Vec<Label>,
    galleries: BTreeSet<i64>,
}

/// Anonymizes text for one report: the same thing gets the same label throughout.
#[derive(Default)]
pub struct Anonymizer {
    names: Names,
    labels: RefCell<Labels>,
}

impl Anonymizer {
    pub fn new(conn: &Connection) -> Anonymizer {
        Anonymizer {
            // Without the names, galleries are texts like any other.
            names: Names::load(conn).unwrap_or_else(|e| {
                pandeh_core::log::warn("app", format!("The library's names were not read: {e}"));
                Names::default()
            }),
            labels: RefCell::default(),
        }
    }

    /// A sentence from the log, with labels for its gallery data.
    pub fn text(&self, s: &str) -> String {
        self.sentence(s, false)
    }

    fn sentence(&self, s: &str, crash: bool) -> String {
        // A session's first line: which version it was.
        if let Some(version) = s
            .strip_prefix("PandEH ")
            .and_then(|v| v.strip_suffix(" started"))
        {
            if version.len() <= 12 && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                return s.to_string();
            }
        }
        // The graphics card: half of all crashes come from its driver.
        if s.starts_with("Drawing with ") && s.contains("; graphics card setting: ") {
            return s.to_string();
        }
        let mut stands = links(s);
        let taken: Vec<Range<usize>> = stands.iter().map(|x| x.0.clone()).collect();
        stands.extend(self.numbers(s, &stands));
        stands.sort_by_key(|x| x.0.start);
        let mut names = self.names.find(s, &taken);
        if !names.is_empty() {
            // A gallery may be called "gallery": the program's own words stay its own.
            let parts = split(s, &stands);
            let keep = wording(&parts, crash);
            names.retain(|(r, _)| {
                parts
                    .iter()
                    .zip(&keep)
                    .any(|(p, k)| !k && p.at < r.end && r.start < p.at + p.text.len())
            });
        }
        names.retain(|n| {
            !stands
                .iter()
                .any(|t| t.0.start < n.0.end && n.0.start < t.0.end)
        });
        stands.extend(names);
        stands.sort_by_key(|x| x.0.start);
        // Without the names that turned out to be part of something longer, the rest is
        // judged again: they may have been what made a sentence look like the program's.
        let (parts, keep) = loop {
            let parts = split(s, &stands);
            let keep = wording(&parts, crash);
            let wrong: Vec<usize> = (0..parts.len())
                .filter(|k| {
                    matches!(parts[*k].stand, Some(Stand::Gallery(_)))
                        && !parts[*k].text.starts_with('#')
                        && !whole(&parts, &keep, *k)
                })
                .map(|k| parts[k].at)
                .collect();
            if wrong.is_empty() {
                break (parts, keep);
            }
            stands.retain(|x| !wrong.contains(&x.0.start));
        };
        let mut out = String::new();
        let mut put = |spaced: bool, text: &str| {
            if spaced && !out.is_empty() {
                out.push(' ');
            }
            out.push_str(text);
        };
        let mut i = 0;
        while i < parts.len() {
            let p = &parts[i];
            if p.stand.is_some() {
                put(p.spaced, &self.stand(p));
            } else if keep[i] {
                put(p.spaced, p.text);
            } else {
                let mut to = i;
                while to + 1 < parts.len() && parts[to + 1].stand.is_none() && !keep[to + 1] {
                    to += 1;
                }
                let end = parts[to].at + parts[to].text.len();
                put(p.spaced, &self.unknown(&s[p.at..end]));
                i = to;
            }
            i += 1;
        }
        out
    }

    /// PandEH's own numbers ("gallery #12"), and E-Hentai's for galleries of the library.
    fn numbers(&self, s: &str, taken: &[(Range<usize>, Stand)]) -> Vec<(Range<usize>, Stand)> {
        let mut out = Vec::new();
        let mut before = "";
        for w in s.split_whitespace() {
            let at = w.as_ptr() as usize - s.as_ptr() as usize;
            let c = core(w);
            let digits = !c.is_empty() && c.len() <= 9 && c.bytes().all(|b| b.is_ascii_digit());
            let free = !taken
                .iter()
                .any(|t| t.0.start < at + w.len() && at < t.0.end);
            if digits && free {
                let i = at + w.find(c).unwrap_or(0);
                let own = before == "gallery" && w.starts_with('#');
                if let (true, Ok(id)) = (own, c.parse()) {
                    out.push((i - 1..i + c.len(), Stand::Gallery(vec![id])));
                } else if let (true, Some(id)) = (c.len() >= 5, self.names.gids.get(c)) {
                    out.push((i..i + c.len(), Stand::Gallery(vec![*id])));
                }
            }
            before = w;
        }
        out
    }

    fn stand(&self, p: &Part) -> String {
        match &p.stand {
            Some(Stand::Gallery(ids)) => {
                self.labels.borrow_mut().galleries.extend(ids);
                if p.text.starts_with('#') {
                    return p.text.to_string();
                }
                let several: Vec<String> = ids.iter().take(3).map(|i| format!("#{i}")).collect();
                let more = if ids.len() > 3 { " or others" } else { "" };
                format!("[gallery {}{more}]", several.join(" or "))
            }
            _ => {
                let url = plain_link(p.text);
                let known = self
                    .names
                    .links
                    .get(url)
                    .or_else(|| self.names.gids.get(gid_of(p.text)?));
                if let Some(id) = known {
                    self.labels.borrow_mut().galleries.insert(*id);
                    return format!("[link to gallery #{id}]");
                }
                let kind = match pandeh_lookup::recognise(p.text) {
                    Some((site, _)) => format!("{} link", site.name()),
                    None => "link".to_string(),
                };
                self.label(&kind, url, None)
            }
        }
    }

    /// Text nobody knows: titles from a site, searches, tags, folders, other programs' words.
    fn unknown(&self, s: &str) -> String {
        let inner = s.trim_end_matches([':', ';', ',', '.', '…']);
        let after = &s[inner.len()..];
        let (quote, inner) = match inner.strip_prefix('"').and_then(|i| i.strip_suffix('"')) {
            Some(i) if !i.is_empty() => ("\"", i),
            _ => ("", inner),
        };
        if quote.is_empty() && measure(inner) {
            return s.to_string();
        }
        let path = inner.contains('\\') || inner.contains(":/") || inner.matches('/').count() > 1;
        let label = if path {
            self.label("path", inner, Some(path_like(inner)))
        } else {
            self.label("text", inner, like(inner))
        };
        format!("{quote}{label}{quote}{after}")
    }

    fn label(&self, kind: &str, text: &str, like: Option<String>) -> String {
        let mut l = self.labels.borrow_mut();
        let n = match l.of.get(text) {
            Some(n) => *n,
            None => {
                let n = l.list.len();
                l.of.insert(text.to_string(), n);
                l.list.push(Label {
                    name: format!("{kind} {}", n + 1),
                    like,
                });
                n
            }
        };
        format!("[{}]", l.list[n].name)
    }

    /// "thread 'lookup' at crates\…\lib.rs:1:2: what went wrong", and what it was working on.
    pub fn crash(&self, s: &str) -> String {
        let (s, on) = s.split_once('\n').map_or((s, None), |x| (x.0, Some(x.1)));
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
                self.message(what)
            ))
        };
        let mut out = parsed().unwrap_or_else(|| self.text(s));
        if let Some(on) = on {
            out.push('\n');
            out.push_str(&self.text(on));
        }
        out
    }

    /// What a crash says. Cutting a text in the middle of a character names that character
    /// and where it is: one character gives nobody away, and is the thing to know.
    fn message(&self, s: &str) -> String {
        const INSIDE: &str = "it is inside ";
        let parsed = || {
            let (before, rest) = s.split_once(INSIDE)?;
            let (shown, rest) = rest.strip_prefix('\'')?.split_once("' (bytes ")?;
            let code = match shown.strip_prefix("\\u{").and_then(|u| u.strip_suffix('}')) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => {
                    let mut c = shown.chars();
                    let one = c.next()?;
                    c.next().is_none().then_some(one as u32)?
                }
            };
            let (bytes, rest) = rest.split_once(')')?;
            let (from, to) = bytes
                .split_once("..")
                .or_else(|| bytes.split_once(" of ").and_then(|b| b.0.split_once("..")))?;
            // Newer: "(bytes 1..4 of string)"; older: "(bytes 1..4) of `the text`".
            let to = to.split(' ').next()?;
            let (from, to): (usize, usize) = (from.parse().ok()?, to.parse().ok()?);
            let text = rest.strip_prefix(" of `").map(|t| {
                format!(
                    " of {}",
                    self.unknown(t.trim_end_matches("[...]").trim_end_matches('`'))
                )
            });
            Some(format!(
                "{} {INSIDE}'{shown}' (U+{code:04X}, bytes {from}..{to}){}",
                self.sentence(before.trim_end(), true),
                text.unwrap_or_default()
            ))
        };
        parsed().unwrap_or_else(|| self.sentence(s, true))
    }

    /// Lines of the log file: "2026-11-25 05:55:18 info  lookup   …", and a crash's backtrace.
    pub fn log(&self, s: &str) -> String {
        let mut out: Vec<String> = Vec::new();
        for l in s.lines() {
            let said = match entry(l) {
                Some((head, what)) => match what.strip_prefix("Panic on ") {
                    Some(p) if head.contains(" crash ") => {
                        format!("{head}Panic on {}", self.crash(p))
                    }
                    _ => format!("{head}{}", self.text(what)),
                },
                None => backtrace(l).unwrap_or_else(|| GAP.into()),
            };
            if said != GAP || out.last().is_none_or(|o| o != GAP) {
                out.push(said);
            }
        }
        out.join("\n")
    }

    /// What the labels used so far stand for, as far as may be told: how such a name is
    /// made up, not what it says. Nothing when every one of them is short and plain.
    pub fn legend(&self, conn: &Connection) -> Vec<String> {
        let l = self.labels.borrow();
        let mut out: Vec<String> = l
            .galleries
            .iter()
            .filter_map(|id| Some(format!("gallery #{id}: {}", gallery_like(conn, *id)?)))
            .collect();
        out.extend(
            l.list
                .iter()
                .filter_map(|x| Some(format!("{}: {}", x.name, x.like.as_ref()?))),
        );
        out
    }
}

/// How a gallery's names are made up. Nothing for one with only short, plain names.
fn gallery_like(conn: &Connection, id: i64) -> Option<String> {
    let found = conn.query_row(
        "SELECT kind, missing, path, display_title, site_title, site_title_jpn FROM galleries WHERE id=?1",
        [id],
        |r| {
            let text = |i: usize| r.get::<_, Option<String>>(i).map(Option::unwrap_or_default);
            let names = [text(2)?, text(3)?, text(4)?, text(5)?];
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, names))
        },
    );
    let Ok((kind, missing, names)) = found else {
        return Some("no longer in the library".into());
    };
    let mut said: Vec<String> = Vec::new();
    for (what, name) in ["path", "title", "site title", "Japanese title"]
        .iter()
        .zip(&names)
    {
        if let Some(like) = like(name) {
            said.push(format!("{what} {like}"));
        }
    }
    if missing != 0 {
        said.push("its files are gone".into());
    }
    if said.is_empty() {
        return None;
    }
    let kind = if kind == pandeh_core::scan::KIND_FOLDER {
        "folder"
    } else {
        "archive"
    };
    Some(format!("{kind}; {}", said.join("; ")))
}

fn path_like(s: &str) -> String {
    let place = if s.starts_with("\\\\") || s.starts_with("//") {
        "network share, "
    } else {
        ""
    };
    let deep = s.split(['/', '\\']).filter(|p| !p.is_empty()).count();
    let like = like(s).map(|l| format!(", {l}")).unwrap_or_default();
    format!("{place}{deep} parts{like}")
}

/// What a name is like: about how long, the scripts in it, and its unusual characters by
/// their numbers. The length is rounded, as an exact one with the scripts could be enough
/// to find the gallery again. Nothing for plain ASCII of an ordinary length.
fn like(s: &str) -> Option<String> {
    let mut scripts: Vec<&str> = Vec::new();
    let mut odd: Vec<char> = Vec::new();
    let mut letters = false;
    for c in s.chars() {
        let (script, unusual) = script(c);
        match script {
            "" => letters |= c.is_ascii_alphabetic(),
            script if !scripts.contains(&script) => scripts.push(script),
            _ => {}
        }
        if unusual && !odd.contains(&c) {
            odd.push(c);
        }
    }
    let n = s.chars().count();
    let ends = s.ends_with(['.', ' ']);
    if scripts.is_empty() && !ends && n <= 200 {
        return None;
    }
    let length = match n {
        0..=9 => "under 10".to_string(),
        n if n > 200 => "over 200".to_string(),
        n => format!("about {}", (n + 5) / 10 * 10),
    };
    if letters {
        scripts.insert(0, "Latin");
    }
    scripts.sort_unstable();
    let mut out = format!("{length} characters");
    if !scripts.is_empty() {
        out.push_str(&format!(" ({})", scripts.join(", ")));
    }
    if ends {
        out.push_str(", ends with a dot or a space");
    }
    if !odd.is_empty() {
        odd.sort_unstable();
        let shown: Vec<String> = odd
            .iter()
            .take(ODD_SHOWN)
            .map(|c| {
                // What cannot be seen would only garble the report.
                let seen = !matches!(script(*c).0, "invisible" | "combining marks");
                if seen {
                    format!("{c} U+{:04X}", *c as u32)
                } else {
                    format!("U+{:04X}", *c as u32)
                }
            })
            .collect();
        let more = if odd.len() > ODD_SHOWN { " …" } else { "" };
        out.push_str(&format!(", with {}{more}", shown.join(" ")));
    }
    Some(out)
}

/// How many of a name's unusual characters are listed.
const ODD_SHOWN: usize = 6;

/// Which kind of character it is ("" for ASCII), and whether it is worth naming on its own.
fn script(c: char) -> (&'static str, bool) {
    match c as u32 {
        0..=0x1F | 0x7F..=0x9F | 0xAD => ("invisible", true),
        0x20..=0x7E => ("", false),
        0xC0..=0x24F if c.is_alphabetic() => ("accented letters", false),
        0x1E00..=0x1EFF => ("accented letters", false),
        0x300..=0x36F | 0x3099 | 0x309A | 0x20D0..=0x20FF => ("combining marks", true),
        0x370..=0x3FF => ("Greek", false),
        0x400..=0x52F => ("Cyrillic", false),
        0x590..=0x8FF => ("right-to-left script", false),
        0xE00..=0xE7F => ("Thai", false),
        0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF => {
            ("invisible", true)
        }
        0x2000..=0x205F => ("typographic punctuation", false),
        0x3005 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF => ("kanji", false),
        0xF900..=0xFAFF | 0x20000..=0x3FFFF => ("rare kanji", true),
        0x3040..=0x30FF | 0x31F0..=0x31FF => ("kana", false),
        0xFF66..=0xFF9F => ("half-width kana", false),
        0x3000..=0x303F | 0xFF01..=0xFF65 => ("full-width punctuation", false),
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => ("Hangul", false),
        0x1F000..=0x1FAFF => ("emoji", true),
        _ => ("symbols", true),
    }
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

    fn text(s: &str) -> String {
        Anonymizer::default().text(s)
    }

    const TITLE: &str =
        "(C99) [Invented Circle (Akane)] Paper Lanterns of the North 2 | 紙の灯籠 [English]";

    /// Knows a few galleries.
    fn library() -> Anonymizer {
        let mut names = Names::default();
        names.add(12, TITLE);
        names.add(12, &format!("{TITLE}.zip"));
        names.add(13, "Lanterns");
        names.add(14, "Akane");
        names.add(15, "Twice Told");
        names.add(16, "Twice Told");
        names.add_link(12, "https://exhentai.org/g/3999999/abcdef0123/");
        Anonymizer {
            names,
            labels: RefCell::default(),
        }
    }

    #[test]
    fn only_the_programs_own_wording_is_kept() {
        let t = TITLE;
        for s in [
            format!("ExHentai: no match for {t}"),
            format!("ExHentai: matched {t} (97%)"),
            "E-Hentai: no hits for \"akane paper lanterns\"; trying a looser search".to_string(),
            format!("Linked {t} to https://exhentai.org/g/3999999/abcdef0123/"),
            format!("Queued {t}"),
            format!(r"Renamed D:\Library\Akane\{t} to {t}"),
            "Gallery 3999999: favorite category Akane".into(),
        ] {
            for a in [Anonymizer::default(), library()] {
                let out = a.text(&s);
                for leak in [
                    "Invented", "Circle", "Akane", "akane", "Paper", "paper", "Lanterns",
                    "lanterns", "North", "紙", "English", "3999999", "abcdef", "http", "D:",
                    "Library",
                ] {
                    assert!(!out.contains(leak), "{leak} in {out}");
                }
            }
        }
        assert_eq!(
            text(&format!("ExHentai: no match for {t}")),
            "ExHentai: no match for [text 1]"
        );
        assert_eq!(text(&format!("Queued {t}")), "Queued [text 1]");
        assert_eq!(
            text(&format!("ExHentai: matched {t} (97%)")),
            "ExHentai: matched [text 1] (97%)"
        );
        assert_eq!(
            text("Koakuma: no match for 9 to 5 2021 05 22"),
            "Koakuma: no match for [text 1]"
        );
        assert_eq!(
            text("Koakuma: no hits for \"9 to 5\" either; trying its longest words \"9 5\""),
            "Koakuma: no hits for \"[text 1]\" either; trying its longest words \"[text 2]\""
        );
        assert_eq!(
            text("Koakuma: 40 requests in a row; resting 3 minutes"),
            "Koakuma: 40 requests in a row; resting 3 minutes"
        );
        assert_eq!(
            text("ExHentai: metadata for 25 galleries"),
            "ExHentai: metadata for 25 galleries"
        );
        assert_eq!(text("Something nobody wrote here"), "[text 1]");
        assert_eq!(
            text("Queued Lanterns 5 (image by image)"),
            "Queued [text 1] (image by image)"
        );
        assert_eq!(text("PandEH 0.14.1 started"), "PandEH 0.14.1 started");
        assert_eq!(text(""), "");
        let card = "Drawing with Some Card 9 (DiscreteGpu); graphics card setting: auto";
        assert_eq!(text(card), card);
    }

    #[test]
    fn the_same_thing_has_the_same_label() {
        let a = Anonymizer::default();
        assert_eq!(a.text("Queued Paper Boats"), "Queued [text 1]");
        assert_eq!(
            a.text("ExHentai: no match for Stone Boats"),
            "ExHentai: no match for [text 2]"
        );
        assert_eq!(
            a.text("ExHentai: matched Paper Boats (97%)"),
            "ExHentai: matched [text 1] (97%)"
        );
        // Searched for with quotes around it, and at the start of a sentence with a colon.
        assert_eq!(
            a.text("E-Hentai: no hits for \"Paper Boats\"; trying a looser search"),
            "E-Hentai: no hits for \"[text 1]\"; trying a looser search"
        );
    }

    #[test]
    fn galleries_go_by_their_number() {
        let a = library();
        let t = TITLE;
        assert_eq!(
            a.text(&format!("ExHentai: no match for {t}")),
            "ExHentai: no match for [gallery #12]"
        );
        assert_eq!(
            a.text(&format!("Queued {t} (image by image)")),
            "Queued [gallery #12] (image by image)"
        );
        // By its file, with the folder it is in, and what went wrong after it.
        assert_eq!(
            a.text(&format!(
                r"D:\Library\{t}.zip: Access is denied. (os error 5)"
            )),
            "[path 1][gallery #12]: Access is denied. (os error 5)"
        );
        assert_eq!(
            a.text(&format!(
                "Page order of {t}: something of another program's"
            )),
            "Page order of [gallery #12]: [text 2]"
        );
        assert_eq!(
            a.text(&format!(
                "Linked {t} to https://e-hentai.org/g/3999999/abcdef0123/?p=1"
            )),
            "Linked [gallery #12] to [link to gallery #12]"
        );
        assert_eq!(
            a.text("ExHentai: no match for Twice Told"),
            "ExHentai: no match for [gallery #15 or #16]"
        );
        // Part of another title, or an artist called the same: not that gallery.
        for s in [
            "Paper Lanterns",
            "Lanterns 2",
            "Akane",
            "[Akane] Lanterns 2",
        ] {
            let out = a.text(&format!("Something about {s} here"));
            assert!(
                !out.contains("gallery") && out.starts_with("[text "),
                "{out}"
            );
        }
        // One called as the program's own words are.
        let mut a = library();
        a.names.add(17, "gallery");
        assert_eq!(
            a.text("Koakuma keeps nothing from E-Hentai gallery 3999999"),
            "Koakuma keeps nothing from E-Hentai gallery [gallery #12]"
        );
        assert_eq!(
            a.text("Scan done in 1.1 s: 24301 galleries seen, 1 new, 0 updated, 0 moved, 0 gone from disk, 0 back"),
            "Scan done in 1.1 s: 24301 galleries seen, 1 new, 0 updated, 0 moved, 0 gone from disk, 0 back"
        );
        // PandEH's own number as it is; a site's only as the gallery's.
        assert_eq!(
            a.text("The delete queue's timer could not delete gallery #24639: Access is denied. (os error 5)"),
            "The delete queue's timer could not delete gallery #24639: Access is denied. (os error 5)"
        );
        assert!(!a
            .text("Koakuma keeps nothing from E-Hentai gallery 3999999")
            .contains("3999999"));
        assert!(!a
            .text("Koakuma keeps nothing from E-Hentai gallery 3888888")
            .contains("3888888"));
        assert!(a.labels.borrow().galleries.contains(&24639));
    }

    #[test]
    fn names_are_described_without_being_told() {
        assert_eq!(like("Paper Lanterns [English]"), None);
        assert_eq!(
            like("Paper Lanterns \u{2665} 紙の灯籠\u{200b}").as_deref(),
            Some("about 20 characters (Latin, invisible, kana, kanji, symbols), with U+200B ♥ U+2665")
        );
        assert_eq!(
            like("Paper Lanterns.").as_deref(),
            Some("about 20 characters (Latin), ends with a dot or a space")
        );
        assert_eq!(
            like(&"a".repeat(250)).as_deref(),
            Some("over 200 characters (Latin)")
        );
        assert_eq!(path_like(r"\\nas\share\Akane\"), "network share, 3 parts");
    }

    #[test]
    fn the_library_and_its_legend() {
        let conn = pandeh_core::db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO roots(id, path, name) VALUES (1, 'D:/Library', 'Library');
             INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
               VALUES (7, 1, 'Akane/Paper Boats.zip', 1, 'Paper Boats', 'Paper Boats', 'f', 1, 1, 1, 1),
                      (8, 1, 'Akane/灯籠 \u{2665}', 0, '灯籠 \u{2665}', '灯籠 \u{2665}', 'g', 1, 1, 1, 1);
             INSERT INTO gallery_sources(gallery_id, url) VALUES (7, 'https://e-hentai.org/g/3999999/abcdef0123/');",
        )
        .unwrap();
        let a = Anonymizer::new(&conn);
        assert_eq!(
            a.text("ExHentai: no match for 灯籠 \u{2665}"),
            "ExHentai: no match for [gallery #8]"
        );
        assert_eq!(a.text("Queued Paper Boats"), "Queued [gallery #7]");
        assert_eq!(a.text("Queued Stone Boats"), "Queued [text 1]");
        assert_eq!(a.text("Compared gallery #99 with https://exhentai.org/g/3999999/abcdef0123/: 1 identical, 2 by name, 3 only here, 4 only there"),
            "Compared gallery #99 with [link to gallery #7]: 1 identical, 2 by name, 3 only here, 4 only there");
        assert_eq!(
            a.legend(&conn),
            [
                "gallery #8: folder; path about 10 characters (Latin, kanji, symbols), with ♥ U+2665; title under 10 characters (kanji, symbols), with ♥ U+2665",
                "gallery #99: no longer in the library",
            ]
        );
    }

    #[test]
    fn a_crash_keeps_where_and_what() {
        let c = r"thread 'lookup' at crates\lookup\src\ehentai.rs:453:25: end byte index 600 is not a char boundary; it is inside 'ゆ' (bytes 598..601 of string)";
        let a = library();
        let out = a.crash(c);
        assert_eq!(out, "thread 'lookup' at lookup/src/ehentai.rs:453:25: end byte index 600 is not a char boundary; it is inside 'ゆ' (U+3086, bytes 598..601)");
        // Older Rust, with the text; one that cannot be seen; far into a page.
        let older = r"thread 'scan' at src\a.rs:1:2: byte index 123456 is not a char boundary; it is inside '\u{200b}' (bytes 123455..123458) of `Paper Lanterns`";
        assert_eq!(a.crash(older), "thread 'scan' at src/a.rs:1:2: byte index 123456 is not a char boundary; it is inside '\\u{200b}' (U+200B, bytes 123455..123458) of [text 1]");
        assert_eq!(
            a.crash(r"thread 'main' at src\a.rs:1:2: index out of bounds: the len is 31234 but the index is 31234"),
            "thread 'main' at src/a.rs:1:2: index out of bounds: the len is 31234 but the index is 31234"
        );
        // Not the shape it should have: nothing of it gets out.
        let odd = a.crash(
            r"thread 'x' at src\a.rs:1:2: it is inside 'Paper Lanterns' (bytes 1..2 of string)",
        );
        assert!(!odd.contains("Paper") && !odd.contains("Lanterns"), "{odd}");
        // What it was working on comes along.
        let on = a.crash(&format!("{c}\nIt was working on gallery #12"));
        assert!(on.ends_with("\nIt was working on gallery #12"), "{on}");
        let on = a.crash(&format!("{c}\nIt was working on Akane/{TITLE}.zip"));
        assert!(
            on.ends_with("\nIt was working on [text 3][gallery #12]"),
            "{on}"
        );

        let log_text = format!(
            "2026-12-22 15:00:00 info  lookup   ExHentai: no match for Paper Lanterns\n2026-12-22 15:00:01 error crash    Panic on {c}\n   0: std::backtrace::Backtrace::create\n             at C:\\Users\\Someone\\.cargo\\x\\src\\lib.rs:12:5\nPaper Lanterns\n 紙の灯籠\n   3: Paper Lanterns"
        );
        let out = a.log(&log_text);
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
