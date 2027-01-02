//! Metadata import: the folder-name convention and sidecar files.
//!
//! Folder names follow `(event) [circle (artist)] title (parody) [language] [extra]`,
//! but real ones are altered or cut off, so the parser takes whatever is
//! intact and never invents a tag from a truncated piece.

use crate::tags;
use anyhow::Result;
use rusqlite::{params, Connection};

/// Sidecar files read when present (compared case-insensitively).
pub const SIDECAR_NAMES: &[&str] = &["info.json", "metadata.json", "comicinfo.xml", "info.txt"];

pub fn is_sidecar(name: &str) -> bool {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    SIDECAR_NAMES.contains(&base.as_str())
}

const LANGUAGES: &[&str] = &[
    "english",
    "japanese",
    "chinese",
    "korean",
    "spanish",
    "french",
    "german",
    "russian",
    "italian",
    "portuguese",
    "thai",
    "vietnamese",
    "polish",
    "indonesian",
    "turkish",
    "arabic",
    "dutch",
    "hungarian",
    "czech",
    "ukrainian",
];
const EXTRAS: &[&str] = &[
    "digital",
    "decensored",
    "uncensored",
    "full color",
    "colorized",
    "incomplete",
    "ongoing",
    "complete",
];

/// Short forms seen in folder names, by language. Codes of three letters or
/// more also count as the first word ("Eng-TL", "Eng Scan"); two-letter ones
/// only on their own ("[EN]"), since they are ordinary words too.
const LANGUAGE_CODES: &[(&str, &[&str])] = &[
    (
        "english",
        &["eng", "en", "engl", "english-tl", "eng-tl", "entl", "en-tl"],
    ),
    ("japanese", &["jp", "jpn", "jap", "ja", "raw"]),
    ("chinese", &["chi", "chn", "cn", "zh", "chs", "cht"]),
    ("korean", &["kor", "kr", "ko"]),
    ("spanish", &["esp", "es", "spa", "español", "espanol"]),
    ("french", &["fr", "fra", "fre", "français", "francais"]),
    ("german", &["ger", "de", "deu", "deutsch"]),
    ("russian", &["rus", "ru", "русский"]),
    ("italian", &["ita", "it", "italiano"]),
    (
        "portuguese",
        &["por", "pt", "pt-br", "ptbr", "português", "portugues"],
    ),
    ("thai", &["th", "tha", "ภาษาไทย"]),
    (
        "vietnamese",
        &["vie", "vi", "viet", "tiếng việt", "tieng viet"],
    ),
    ("polish", &["pol", "pl", "polski"]),
    ("indonesian", &["ind", "indo", "bahasa indonesia"]),
    ("turkish", &["tur", "tr", "türkçe", "turkce"]),
    ("arabic", &["ara", "ar"]),
    ("dutch", &["dut", "nl", "nederlands"]),
    ("hungarian", &["hun", "hu", "magyar"]),
    ("czech", &["cze", "ces", "cz", "čeština"]),
    ("ukrainian", &["ukr", "ua", "uk"]),
];

/// Japanese-language markers: "英訳" (English translation), "中国翻訳",
/// "汉化" (a Chinese scanlation group's name), and so on, anywhere in the group.
const LANGUAGE_MARKERS: &[(&str, &[&str])] = &[
    ("english", &["英訳", "英語"]),
    (
        "chinese",
        &[
            "中国翻訳",
            "中國翻譯",
            "中国翻译",
            "汉化",
            "漢化",
            "中文",
            "中国語",
        ],
    ),
    ("korean", &["韓国翻訳", "韓国語", "한국어"]),
    ("japanese", &["日本語"]),
    ("spanish", &["スペイン翻訳"]),
    ("french", &["フランス翻訳"]),
    ("russian", &["ロシア翻訳"]),
    ("thai", &["タイ翻訳"]),
    ("vietnamese", &["ベトナム翻訳"]),
];

/// Only a language's full name ("English", "English Translated") or a
/// Japanese-language marker: for round brackets, where short codes would
/// catch real parody names ("It").
pub fn full_language_of(group: &str) -> Option<&'static str> {
    let lower = group.trim().to_lowercase();
    LANGUAGES
        .iter()
        .find(|l| {
            lower == **l
                || lower.starts_with(&format!("{l} "))
                || lower.starts_with(&format!("{l}-"))
        })
        .copied()
        .or_else(|| {
            LANGUAGE_MARKERS
                .iter()
                .find(|(_, marks)| marks.iter().any(|m| lower.contains(m)))
                .map(|(lang, _)| *lang)
        })
}

/// The language a bracketed group names, if it names one.
pub fn language_of(group: &str) -> Option<&'static str> {
    let lower = group.trim().to_lowercase();
    if let Some(l) = LANGUAGES.iter().find(|l| {
        lower == **l || lower.starts_with(&format!("{l} ")) || lower.starts_with(&format!("{l}-"))
    }) {
        return Some(l);
    }
    let first = lower.split([' ', '_', '-', '/']).next().unwrap_or("");
    for (lang, codes) in LANGUAGE_CODES {
        if codes
            .iter()
            .any(|c| lower == *c || (c.chars().count() >= 3 && first == *c))
        {
            return Some(lang);
        }
    }
    LANGUAGE_MARKERS
        .iter()
        .find(|(_, marks)| marks.iter().any(|m| lower.contains(m)))
        .map(|(lang, _)| *lang)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub title: Option<String>,
    /// (namespace, name), not yet normalized.
    pub tags: Vec<(String, String)>,
    pub source_url: Option<String>,
}

#[derive(Debug)]
enum Tok {
    Text(String),
    /// A bracketed group: opening character, content, whether it was closed.
    Group(char, String, bool),
}

/// The bracket that closes this one.
fn close_of(open: char) -> char {
    match open {
        '[' => ']',
        '{' => '}',
        _ => ')',
    }
}

/// Where "Circle (Artist)" ends (the index of its ")") at the start of an unclosed "[",
/// when it's there: some text, then a "(…)" with nothing else bracketed before or in it,
/// and more after it.
fn unclosed_circle_end(rest: &[char]) -> Option<usize> {
    let open = rest.iter().position(|c| "([{}])".contains(*c))?;
    if rest[open] != '(' || rest[..open].iter().all(|c| c.is_whitespace()) {
        return None;
    }
    let close = open
        + 1
        + rest[open + 1..]
            .iter()
            .position(|c| "([{}])".contains(*c))?;
    (rest[close] == ')' && close > open + 1 && rest[close + 1..].iter().any(|c| !c.is_whitespace()))
        .then_some(close)
}

fn tokenize(s: &str) -> Vec<Tok> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // {…} groups too: translators and scanlators, as in "[English] {Quillfern} [Digital]".
        if c == '[' || c == '(' || c == '{' {
            let close = close_of(c);
            let mut depth = 0;
            let mut end = None;
            for (j, &d) in chars.iter().enumerate().skip(i) {
                if d == c {
                    depth += 1;
                } else if d == close {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(j);
                        break;
                    }
                }
            }
            if !text.trim().is_empty() {
                out.push(Tok::Text(std::mem::take(&mut text)));
            }
            text.clear();
            match end {
                Some(j) => {
                    out.push(Tok::Group(c, chars[i + 1..j].iter().collect(), true));
                    i = j + 1;
                }
                // "[Circle (Artist) Title [English]": the circle's "]" left out. It ends after
                // the artist's "(…)", if that comes first with nothing bracketed before it.
                None if c == '[' && unclosed_circle_end(&chars[i + 1..]).is_some() => {
                    let j = i + 1 + unclosed_circle_end(&chars[i + 1..]).unwrap_or(0);
                    out.push(Tok::Group(c, chars[i + 1..=j].iter().collect(), true));
                    i = j + 1;
                }
                None => {
                    out.push(Tok::Group(c, chars[i + 1..].iter().collect(), false));
                    break;
                }
            }
        } else {
            text.push(c);
            i += 1;
        }
    }
    if !text.trim().is_empty() {
        out.push(Tok::Text(text));
    }
    out
}

fn names(list: &str) -> impl Iterator<Item = String> + '_ {
    list.split([',', '、'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn strip_archive_ext(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for ext in [".zip", ".cbz"] {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

/// Parse a folder (or archive) name into a title and tags.
/// The namespace of the event a gallery was released at (C105, COMIC1☆24), read from the
/// "(…)" a name starts with. Not one of E-Hentai's: the site keeps it in the title only.
pub const EVENT: &str = "event";

/// The event a name or title starts with ("(C105) [Circle] …" gives "C105").
pub fn event_of(name: &str) -> Option<String> {
    parse_folder_name(name)
        .tags
        .into_iter()
        .find(|t| t.0 == EVENT)
        .map(|t| t.1)
}

/// The event in a linked gallery's title on its site, as an `event:` tag beside the one from
/// the name (the name may never have had it): from the title, else the Japanese title.
/// Kept like the name's, whatever the site's tags do later.
pub fn add_site_event(
    conn: &Connection,
    gallery_id: i64,
    title: &str,
    title_jpn: &str,
) -> Result<bool> {
    let Some(event) = event_of(title).or_else(|| event_of(title_jpn)) else {
        return Ok(false);
    };
    tags::add(conn, gallery_id, EVENT, &event, tags::SOURCE_IMPORTED)?;
    Ok(true)
}

/// Give every gallery whose name, or title on its site, starts with an event that event as a
/// tag (once, for galleries indexed or linked before the tag existed). Returns how many got one.
pub fn add_event_tags(conn: &Connection) -> Result<usize> {
    let rows: Vec<(i64, String, String, String)> = {
        let mut st = conn.prepare(
            "SELECT id, folder_name, site_title, site_title_jpn FROM galleries
              WHERE folder_name LIKE '(%' OR site_title LIKE '(%' OR site_title_jpn LIKE '(%'",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (id, folder, title, title_jpn) in rows {
        let mut got = false;
        if let Some(event) = event_of(&folder) {
            tags::add(conn, id, EVENT, &event, tags::SOURCE_IMPORTED)?;
            got = true;
        }
        got |= add_site_event(conn, id, &title, &title_jpn)?;
        n += got as usize;
    }
    Ok(n)
}

/// Which editions a title, folder name or tag names ("[Decensored]", "(Colorized)",
/// 無修正): each one a separate release from the original and from the others, made by
/// someone else (decensored, colorized) or for another market (uncensored). "Full color"
/// isn't one: many works are in color as released. Whole words only.
pub fn editions_in(text: &str) -> Vec<&'static str> {
    let t = text.to_lowercase();
    let words: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &[&str]| words.iter().any(|x| w.contains(x));
    let mut out = Vec::new();
    if has(&["decensored", "decensor", "decen", "decensorship"])
        || t.contains("去码")
        || t.contains("去碼")
    {
        out.push("decensored");
    }
    // 無修正 is also what Japanese titles call a decensored edition ("[Decensored]" in the
    // English title, "[無修正]" in the Japanese): uncensored only when nothing says decensored.
    let decensored = out.contains(&"decensored");
    if has(&["uncensored", "uncen", "uncensor"])
        || (!decensored
            && (t.contains("無修正")
                || t.contains("无修正")
                || t.contains("無碼")
                || t.contains("无码")))
    {
        out.push("uncensored");
    }
    if has(&[
        "colorized",
        "colourised",
        "colourized",
        "colorised",
        "colored",
        "coloured",
        "colorization",
        "colourisation",
    ]) || t.contains("カラー化")
        || t.contains("彩色化")
        || t.contains("上色")
    {
        out.push("colorized");
    }
    // In one order, to compare.
    out.sort_unstable();
    out
}

pub fn parse_folder_name(folder_name: &str) -> Imported {
    let name = strip_archive_ext(folder_name).trim();
    let toks = tokenize(name);
    let mut tags: Vec<(String, String)> = Vec::new();

    // Leading groups: an optional (event), then [circle (artist)].
    let mut lead = 0;
    while lead < toks.len() && matches!(toks[lead], Tok::Group(..)) {
        lead += 1;
    }
    // Trailing groups: everything bracketed after the last piece of title text.
    let mut trail = toks.len();
    while trail > lead && matches!(toks[trail - 1], Tok::Group(..)) {
        trail -= 1;
    }
    if lead == toks.len() {
        // Nothing but brackets (or a name cut off inside its first bracket): keep the name as the title.
        return Imported {
            title: Some(name.to_string()),
            ..Default::default()
        };
    }

    if let Some(Tok::Group('[', content, true)) = toks[..lead]
        .iter()
        .find(|t| matches!(t, Tok::Group('[', ..)))
    {
        match tokenize(content).as_slice() {
            [Tok::Text(circle), Tok::Group('(', artists, true)] => {
                tags.push(("group".into(), circle.trim().to_string()));
                tags.extend(names(artists).map(|a| ("artist".into(), a)));
            }
            [Tok::Text(artists)] => tags.extend(names(artists).map(|a| ("artist".into(), a))),
            _ => {}
        }
    }

    // The event: a "(…)" first, before the circle and artist ("(C105) [Circle] …"). Kept as a
    // tag of its own, so it stays searchable once the name no longer says it.
    if let Some(Tok::Group('(', content, true)) = toks.first() {
        if !content.trim().is_empty() && !copy_number(content) {
            tags.push((EVENT.into(), content.trim().to_string()));
        }
    }

    // The title keeps any brackets that sit between pieces of text ("Title (Part 2) Extra").
    let mut title = String::new();
    for t in &toks[lead..trail] {
        match t {
            Tok::Text(s) => title.push_str(s),
            Tok::Group(open, content, closed) => {
                title.push(*open);
                title.push_str(content);
                if *closed {
                    title.push(close_of(*open));
                }
            }
        }
    }
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");

    for t in &toks[trail..] {
        match t {
            // "(1)": the number a browser or download tool adds to a name saved twice, not a parody.
            Tok::Group('(', content, true) if copy_number(content) => {}
            // "(English)" is a language in round brackets, not a parody called "english".
            Tok::Group('(', content, true) => match full_language_of(content) {
                Some(lang) => tags.push(("language".into(), lang.to_string())),
                None => tags.extend(names(content).map(|p| ("parody".into(), p))),
            },
            Tok::Group('[', content, true) => {
                let lower = content.trim().to_lowercase();
                if let Some(lang) = language_of(content) {
                    tags.push(("language".into(), lang.to_string()));
                } else if EXTRAS.contains(&lower.as_str()) {
                    tags.push(("other".into(), lower));
                }
            }
            // An unclosed group was cut off: its content cannot be trusted.
            _ => {}
        }
    }
    Imported {
        title: Some(if title.is_empty() {
            name.to_string()
        } else {
            title
        }),
        tags,
        source_url: None,
    }
}

/// The folder name without an archive extension (a safe name for exported copies).
pub fn default_title_stem(folder_name: &str) -> String {
    strip_archive_ext(folder_name).trim().to_string()
}

/// A title typed by hand (F2): one typed as a whole gallery name, "[Circle] Title
/// [English]", is read as a name is, so it keeps its place when sorting by title (by
/// "Title", not under "["). Anything else is kept as typed.
pub fn typed_title(text: &str) -> String {
    let t = text.trim();
    if t.starts_with('[') || t.starts_with('(') {
        if let Some(title) = parse_folder_name(t)
            .title
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return title;
        }
    }
    t.to_string()
}

/// The title a gallery gets when neither a sidecar nor the user supplies one.
pub fn default_title(folder_name: &str) -> String {
    parse_folder_name(folder_name)
        .title
        .unwrap_or_else(|| folder_name.to_string())
}

fn push_tag(out: &mut Imported, default_ns: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    match value.split_once(':') {
        Some((ns, name)) if !ns.trim().is_empty() && !name.trim().is_empty() => out
            .tags
            .push((ns.trim().to_string(), name.trim().to_string())),
        _ => out.tags.push((default_ns.to_string(), value.to_string())),
    }
}

fn json_strings(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::String(s) => names(s).collect(),
        serde_json::Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_json(bytes: &[u8]) -> Imported {
    let mut out = Imported::default();
    let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(bytes)
    else {
        return out;
    };
    for key in ["title", "Title", "gallery_title", "title_en"] {
        if let Some(t) = map
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|t| !t.trim().is_empty())
        {
            out.title = Some(t.trim().to_string());
            break;
        }
    }
    for key in ["url", "gallery_url", "link", "source", "source_url"] {
        if let Some(u) = map
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|u| u.starts_with("http"))
        {
            out.source_url = Some(u.to_string());
            break;
        }
    }
    match map.get("tags") {
        Some(serde_json::Value::Object(by_ns)) => {
            for (ns, list) in by_ns {
                for name in json_strings(list) {
                    out.tags.push((ns.clone(), name));
                }
            }
        }
        Some(v) => {
            for t in json_strings(v) {
                push_tag(&mut out, "", &t);
            }
        }
        None => {}
    }
    for (keys, ns) in [
        (&["artist", "artists"][..], "artist"),
        (&["group", "groups", "circle"][..], "group"),
        (&["parody", "parodies", "series"][..], "parody"),
        (&["character", "characters"][..], "character"),
        (&["language", "languages"][..], "language"),
        (&["category", "type"][..], "category"),
    ] {
        for key in keys {
            if let Some(v) = map.get(*key) {
                for name in json_strings(v) {
                    out.tags.push((ns.to_string(), name));
                }
            }
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Text of the first `<tag>...</tag>` element (ComicInfo.xml is flat).
fn xml_text(xml: &str, tag: &str) -> Option<String> {
    let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    let text = xml_unescape(xml[start..end].trim());
    (!text.is_empty()).then_some(text)
}

fn parse_comicinfo(bytes: &[u8]) -> Imported {
    let xml = String::from_utf8_lossy(bytes);
    let mut out = Imported {
        title: xml_text(&xml, "Title"),
        ..Default::default()
    };
    out.source_url = xml_text(&xml, "Web").filter(|u| u.starts_with("http"));
    for tag in ["Writer", "Penciller"] {
        if let Some(v) = xml_text(&xml, tag) {
            for a in names(&v) {
                if !out.tags.contains(&("artist".to_string(), a.clone())) {
                    out.tags.push(("artist".into(), a));
                }
            }
        }
    }
    for tag in ["Tags", "Genre"] {
        if let Some(v) = xml_text(&xml, tag) {
            for t in names(&v) {
                push_tag(&mut out, "", &t);
            }
        }
    }
    if let Some(v) = xml_text(&xml, "Characters") {
        out.tags.extend(names(&v).map(|c| ("character".into(), c)));
    }
    if let Some(code) = xml_text(&xml, "LanguageISO") {
        let lang = match code.to_ascii_lowercase().as_str() {
            "en" => Some("english"),
            "ja" | "jp" => Some("japanese"),
            "zh" => Some("chinese"),
            "ko" => Some("korean"),
            "es" => Some("spanish"),
            "fr" => Some("french"),
            "de" => Some("german"),
            "ru" => Some("russian"),
            _ => None,
        };
        if let Some(l) = lang {
            out.tags.push(("language".into(), l.into()));
        }
    }
    out
}

/// `info.txt` as written by the E-Hentai Downloader script.
fn parse_info_txt(bytes: &[u8]) -> Imported {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Imported::default();
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if out.title.is_none() && !line.starts_with("http") && !line.starts_with('>') {
            out.title = Some(line.to_string());
        } else if line.starts_with("http") && out.source_url.is_none() {
            out.source_url = Some(line.to_string());
        } else if let Some(rest) = line.strip_prefix('>') {
            if let Some((ns, list)) = rest.split_once(':') {
                out.tags
                    .extend(names(list).map(|n| (ns.trim().to_string(), n)));
            }
        } else if let Some(lang) = line.strip_prefix("Language:") {
            if let Some(first) = lang.split_whitespace().next() {
                out.tags.push(("language".into(), first.to_string()));
            }
        } else if let Some(cat) = line.strip_prefix("Category:") {
            push_tag(&mut out, "category", cat);
        }
    }
    out
}

pub fn parse_sidecar(filename: &str, bytes: &[u8]) -> Imported {
    let base = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(filename)
        .to_ascii_lowercase();
    match base.as_str() {
        "info.json" | "metadata.json" => parse_json(bytes),
        "comicinfo.xml" => parse_comicinfo(bytes),
        "info.txt" => parse_info_txt(bytes),
        _ => Imported::default(),
    }
}

/// Derive metadata for a gallery and store it.
///
/// Tags are added as imported; links that already exist (including ones the
/// user added) are left alone. With `replace`, previously imported tags are
/// dropped first, so the result reflects the current name and sidecars. The
/// title is set unless the user has edited it.
pub fn apply_import(
    conn: &Connection,
    gallery_id: i64,
    folder_name: &str,
    sidecars: &[(String, Vec<u8>)],
    replace: bool,
) -> Result<()> {
    let mut merged = parse_folder_name(folder_name);
    for (name, bytes) in sidecars {
        let side = parse_sidecar(name, bytes);
        // A sidecar carries the original title; the folder name may be altered or cut off.
        if side.title.is_some() {
            merged.title = side.title;
        }
        if side.source_url.is_some() {
            merged.source_url = side.source_url;
        }
        merged.tags.extend(side.tags);
    }
    if replace {
        // Not the event (it stays when the name no longer says it) nor the favorite category (the site's).
        conn.prepare_cached("DELETE FROM gallery_tags WHERE gallery_id=?1 AND source=?2 AND tag_id NOT IN (SELECT id FROM tags WHERE namespace IN (?3, 'favcat'))")?
            .execute(params![gallery_id, tags::SOURCE_IMPORTED, EVENT])?;
    }
    for (ns, name) in &merged.tags {
        tags::add(conn, gallery_id, ns, name, tags::SOURCE_IMPORTED)?;
    }
    if let Some(title) = &merged.title {
        conn.prepare_cached("UPDATE galleries SET display_title=?2 WHERE id=?1 AND title_source=0 AND display_title<>?2")?
            .execute(params![gallery_id, title])?;
    }
    if let Some(url) = &merged.source_url {
        crate::db::add_source(conn, gallery_id, url, "")?;
    }
    Ok(())
}

/// Titles kept whole because the name they came from (the folder's, or the site's title
/// for a linked gallery) left its circle's "]" out: read again, now that such a name
/// parses (see `unclosed_circle_end`). Titles set by hand are left alone. Returns how many.
pub fn fix_unclosed_circles(conn: &Connection) -> Result<usize> {
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, display_title FROM galleries WHERE title_source=0 AND (display_title LIKE '[%' OR display_title LIKE '(%')")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (id, shown) in rows {
        if let Some(title) = parse_folder_name(&shown)
            .title
            .filter(|t| !t.is_empty() && t.len() < shown.trim().len())
        {
            n += conn.execute(
                "UPDATE galleries SET display_title=?2 WHERE id=?1 AND title_source=0",
                params![id, title],
            )?;
        }
    }
    Ok(n)
}

/// Names with a {…} group ("[English] {Quillfern} [Digital]") were read with the group as
/// part of the title, so the language and extras after it were missed. Add what they
/// say now; the title is fixed only for galleries not linked to a site (a linked one
/// shows the site's title). Tags from the lookup and the user are left alone.
pub fn fix_curly_groups(conn: &Connection) -> Result<usize> {
    let rows: Vec<(i64, String, bool)> = {
        let mut st = conn.prepare("SELECT id, folder_name, source_url IS NULL FROM galleries WHERE folder_name LIKE '%{%}%'")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, folder, unlinked) in &rows {
        let parsed = parse_folder_name(folder);
        for (ns, name) in &parsed.tags {
            tags::add(conn, *id, ns, name, tags::SOURCE_IMPORTED)?;
        }
        if let (true, Some(title)) = (*unlinked, &parsed.title) {
            conn.execute(
                "UPDATE galleries SET display_title=?2 WHERE id=?1 AND title_source=0",
                params![id, title],
            )?;
        }
    }
    Ok(rows.len())
}

/// Once a site with namespaced tags (E-Hentai, ExHentai, chaika, Koakuma) has given
/// a gallery its tags, the guesses read from the folder name give way to them: a magazine
/// in round brackets is no parody. Kept: the user's own tags, PandEH's internal: markers,
/// and the folder's language when the site names none (E-Hentai gives a Japanese original
/// no language tag). Sites whose tags mostly have no namespace (HentaiNexus) leave the
/// folder's alone. `gallery` None does every gallery (the one-time cleanup). Returns how
/// many tags went.
pub fn drop_folder_tags_after_match(conn: &Connection, gallery: Option<i64>) -> Result<usize> {
    let n = conn.execute(
        "DELETE FROM gallery_tags WHERE source=?1 AND site='' AND (?2 IS NULL OR gallery_id=?2)
           AND tag_id IN (SELECT id FROM tags WHERE namespace NOT IN (?3, 'event', 'favcat'))
           -- The site gave it namespaced tags.
           AND EXISTS (SELECT 1 FROM gallery_tags s JOIN tags st ON st.id=s.tag_id
                        WHERE s.gallery_id=gallery_tags.gallery_id AND s.source=?1 AND s.site<>''
                          AND st.namespace NOT IN ('', 'uploader', 'category', ?3))
           -- Not the folder's language when the site names none.
           AND NOT (tag_id IN (SELECT id FROM tags WHERE namespace='language')
                    AND NOT EXISTS (SELECT 1 FROM gallery_tags s JOIN tags st ON st.id=s.tag_id
                                     WHERE s.gallery_id=gallery_tags.gallery_id AND s.source=?1 AND s.site<>'' AND st.namespace='language'))",
        params![tags::SOURCE_IMPORTED, gallery, crate::internal::NAMESPACE],
    )?;
    Ok(n)
}

/// "(1)", "(2)" … "(999)": the number added to a name saved a second time.
fn copy_number(content: &str) -> bool {
    let c = content.trim();
    !c.is_empty() && c.len() <= 3 && c.bytes().all(|b| b.is_ascii_digit())
}

/// Undo "(1)" (a name saved twice) having been read as a parody: imported parody tags
/// that are only a number go. Tags the user added are left alone. Returns how many went.
pub fn fix_number_parodies(conn: &Connection) -> Result<usize> {
    let n = conn.execute(
        "DELETE FROM gallery_tags WHERE source=?1 AND site='' AND tag_id IN
           (SELECT id FROM tags WHERE namespace='parody' AND length(name) BETWEEN 1 AND 3 AND name NOT GLOB '*[^0-9]*')",
        [tags::SOURCE_IMPORTED],
    )?;
    Ok(n)
}

/// Undo "(English)" having been read as a parody: imported parody tags that
/// name a language become language tags. Tags the user added are left alone.
pub fn fix_language_parodies(conn: &Connection) -> Result<usize> {
    let rows: Vec<(i64, i64, String)> = {
        let mut st = conn.prepare(
            "SELECT gt.gallery_id, t.id, t.name FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE t.namespace='parody' AND gt.source=?1",
        )?;
        let rows = st.query_map([tags::SOURCE_IMPORTED], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (gid, tag_id, name) in rows {
        if let Some(lang) = full_language_of(&name) {
            tags::add(conn, gid, "language", lang, tags::SOURCE_IMPORTED)?;
            conn.execute(
                "DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id=?2",
                params![gid, tag_id],
            )?;
            n += 1;
        }
    }
    Ok(n)
}

/// Give galleries whose folder name names a language, but which have no
/// language tag, that tag. Nothing else changes. Returns how many got one.
pub fn add_missing_languages(conn: &Connection) -> Result<usize> {
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare(
            "SELECT g.id, g.folder_name FROM galleries g WHERE NOT EXISTS
               (SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=g.id AND t.namespace='language')",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (id, folder) in rows {
        let parsed = parse_folder_name(&folder);
        if let Some((_, lang)) = parsed.tags.iter().find(|(ns, _)| ns == "language") {
            tags::add(conn, id, "language", lang, tags::SOURCE_IMPORTED)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Who translated it, as its name says: the bracketed part after the title that is neither the
/// language nor an extra ("[English] [Some TL]", "{Some TL}"), or a Chinese group's name, which
/// says the language too.
pub fn translator_in(name: &str) -> Option<String> {
    let parts = name_parts(name);
    if let Some(l) = &parts.language {
        let marks = LANGUAGE_MARKERS.iter().flat_map(|(_, m)| m.iter());
        // The marks inside it: all of it is only the language ("中国翻訳").
        let left = marks.fold(l.clone(), |s, m| s.replace(m, ""));
        if left != *l && left.chars().filter(|c| c.is_alphanumeric()).count() > 1 {
            return Some(l.clone());
        }
    }
    parts.language.as_ref()?;
    parts.extras.iter().find_map(|e| {
        let inner = e.strip_prefix(['[', '{', '【'])?;
        let inner = inner.trim_end_matches([']', '}', '】']).trim();
        let lower = inner.to_lowercase();
        let extra = EXTRAS.contains(&lower.as_str())
            || lower.starts_with("dl")
            || lower.starts_with("digital")
            || !editions_in(e).is_empty()
            || language_of(inner).is_some();
        (!extra && inner.chars().any(char::is_alphabetic)).then(|| inner.to_string())
    })
}

/// A gallery name taken apart: `(Event) [Circle (Artist)] Title (Parody) [Language] [Extra]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameParts {
    pub event: Option<String>,
    pub circle: Option<String>,
    /// As written (comma-separated names kept together).
    pub artist: Option<String>,
    pub title: String,
    pub parody: Option<String>,
    pub language: Option<String>,
    /// Other trailing groups as written, brackets included: "[Digital]", "[Some TL]".
    pub extras: Vec<String>,
}

/// Take a gallery name apart. A leading "(…)" is the event; "[Circle (Artist)]"
/// or "[Artist]" the makers; trailing "(…)" the parody; trailing "[…]" the
/// language (when it names one) and extras.
pub fn name_parts(name: &str) -> NameParts {
    let name = strip_archive_ext(name).trim();
    let toks = tokenize(name);
    let mut parts = NameParts::default();
    let mut lead = 0;
    while lead < toks.len() && matches!(toks[lead], Tok::Group(..)) {
        lead += 1;
    }
    let mut trail = toks.len();
    while trail > lead && matches!(toks[trail - 1], Tok::Group(..)) {
        trail -= 1;
    }
    if lead == toks.len() {
        parts.title = name.to_string();
        return parts;
    }
    for t in &toks[..lead] {
        match t {
            Tok::Group('(', c, true)
                if parts.event.is_none() && parts.circle.is_none() && parts.artist.is_none() =>
            {
                parts.event = Some(c.trim().to_string())
            }
            Tok::Group('[', c, true) if parts.circle.is_none() && parts.artist.is_none() => {
                match tokenize(c).as_slice() {
                    [Tok::Text(circle), Tok::Group('(', artists, true)] => {
                        parts.circle = Some(circle.trim().to_string());
                        parts.artist = Some(artists.trim().to_string());
                    }
                    _ => parts.artist = Some(c.trim().to_string()),
                }
            }
            _ => {}
        }
    }
    let mut title = String::new();
    for t in &toks[lead..trail] {
        match t {
            Tok::Text(s) => title.push_str(s),
            Tok::Group(open, content, closed) => {
                title.push(*open);
                title.push_str(content);
                if *closed {
                    title.push(close_of(*open));
                }
            }
        }
    }
    parts.title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    for t in &toks[trail..] {
        match t {
            // A saved-twice number stays in the name (with the extras), but is no parody.
            Tok::Group('(', c, true) if copy_number(c) => {
                parts.extras.push(format!("({})", c.trim()))
            }
            Tok::Group('(', c, true) if full_language_of(c).is_none() && parts.parody.is_none() => {
                parts.parody = Some(c.trim().to_string())
            }
            Tok::Group(open, c, true) if parts.language.is_none() && language_of(c).is_some() => {
                let _ = open;
                parts.language = Some(c.trim().to_string());
            }
            Tok::Group(open, c, true) => {
                parts
                    .extras
                    .push(format!("{open}{}{}", c.trim(), close_of(*open)))
            }
            _ => {}
        }
    }
    parts
}

/// Which parts of a gallery's name its shown title includes, besides the title
/// itself. Only what is shown changes: folder and file names never do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TitleParts {
    pub event: bool,
    pub circle: bool,
    pub artist: bool,
    pub parody: bool,
    pub language: bool,
    pub extras: bool,
    /// The site's Japanese title in place of the folder name's, when the gallery has one
    /// (the parts above then come from it).
    pub japanese: bool,
}

impl TitleParts {
    /// The title alone.
    pub const NONE: TitleParts = TitleParts {
        event: false,
        circle: false,
        artist: false,
        parody: false,
        language: false,
        extras: false,
        japanese: false,
    };
    /// Everything: the folder name as it is.
    pub const ALL: TitleParts = TitleParts {
        event: true,
        circle: true,
        artist: true,
        parody: true,
        language: true,
        extras: true,
        japanese: false,
    };

    /// (setting name, label) for each part, in name order.
    pub const NAMES: [(&'static str, &'static str); 6] = [
        ("event", "Event (C105)"),
        ("circle", "Circle"),
        ("artist", "Artist"),
        ("parody", "Parody (series)"),
        ("language", "Language [English]"),
        ("extras", "Extras [Digital] [Translator]…"),
    ];
    /// The Japanese title's setting name (not a part of the name, so not in NAMES).
    pub const JAPANESE: &'static str = "japanese";

    pub fn get(&self, name: &str) -> bool {
        match name {
            "event" => self.event,
            "circle" => self.circle,
            "artist" => self.artist,
            "parody" => self.parody,
            "language" => self.language,
            "extras" => self.extras,
            "japanese" => self.japanese,
            _ => false,
        }
    }

    pub fn set(&mut self, name: &str, on: bool) {
        match name {
            "event" => self.event = on,
            "circle" => self.circle = on,
            "artist" => self.artist = on,
            "parody" => self.parody = on,
            "language" => self.language = on,
            "extras" => self.extras = on,
            "japanese" => self.japanese = on,
            _ => {}
        }
    }

    /// "event,artist,…", for the settings.
    pub fn to_setting(self) -> String {
        Self::NAMES
            .iter()
            .map(|(n, _)| *n)
            .chain([Self::JAPANESE])
            .filter(|n| self.get(n))
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn from_setting(s: &str) -> TitleParts {
        let mut p = TitleParts::NONE;
        for name in s.split(',') {
            p.set(name.trim(), true);
        }
        p
    }

    /// Something shown before the title: sorting by title then follows what is shown.
    pub fn leading(self) -> bool {
        self.event || self.circle || self.artist
    }

    /// The shown title, from the folder name and the gallery's title (which the
    /// lookup may have filled in from the site, uncut). Everything shown: the
    /// folder name exactly. Nothing: the title alone.
    pub fn show(self, folder_name: &str, title: &str) -> String {
        let this = TitleParts {
            japanese: false,
            ..self
        };
        if this == Self::ALL {
            return default_title_stem(folder_name);
        }
        if this == Self::NONE {
            return title.to_string();
        }
        self.around(&name_parts(folder_name), title)
    }

    /// The chosen parts of a name put around a title.
    fn around(self, p: &NameParts, title: &str) -> String {
        let mut out: Vec<String> = Vec::new();
        if let Some(e) = p.event.as_ref().filter(|_| self.event) {
            out.push(format!("({e})"));
        }
        let circle = p.circle.as_ref().filter(|_| self.circle);
        let artist = p.artist.as_ref().filter(|_| self.artist);
        match (circle, artist) {
            (Some(c), Some(a)) => out.push(format!("[{c} ({a})]")),
            (Some(m), None) | (None, Some(m)) => out.push(format!("[{m}]")),
            (None, None) => {}
        }
        out.push(if title.trim().is_empty() {
            p.title.clone()
        } else {
            title.trim().to_string()
        });
        if let Some(x) = p.parody.as_ref().filter(|_| self.parody) {
            out.push(format!("({x})"));
        }
        if let Some(l) = p.language.as_ref().filter(|_| self.language) {
            out.push(format!("[{l}]"));
        }
        if self.extras {
            out.extend(p.extras.iter().cloned());
        }
        out.retain(|s| !s.is_empty());
        out.join(" ")
    }

    /// A title set by hand (F2), shown with the chosen parts around it like any other, from
    /// the folder name. One typed with its own brackets in front ("[Circle (Artist)] …") is
    /// shown as it was typed.
    pub fn show_edited(self, folder_name: &str, title: &str) -> String {
        let own = name_parts(title);
        if (TitleParts {
            japanese: false,
            ..self
        }) == Self::NONE
            || own.event.is_some()
            || own.circle.is_some()
            || own.artist.is_some()
        {
            return title.to_string();
        }
        self.around(&name_parts(folder_name), title)
    }

    /// What the library shows for a gallery: its title as [`Self::show_jp`] puts it, or one
    /// set by hand as [`Self::show_edited`] does.
    pub fn shown(self, folder_name: &str, title: &str, edited: bool, title_jpn: &str) -> String {
        if edited {
            self.show_edited(folder_name, title)
        } else {
            self.show_jp(folder_name, title, title_jpn)
        }
    }

    /// As `show`, with the site's Japanese title (`jpn`, the whole site title with its
    /// brackets) shown instead when the Japanese title is chosen and there is one.
    pub fn show_jp(self, folder_name: &str, title: &str, jpn: &str) -> String {
        let jpn = jpn.trim();
        if self.japanese && !jpn.is_empty() {
            let jp_title = parse_folder_name(jpn)
                .title
                .unwrap_or_else(|| jpn.to_string());
            self.show(jpn, &jp_title)
        } else {
            self.show(folder_name, title)
        }
    }
}

/// Put a name together from a template: {event} {circle} {artist} {title} {parody}
/// {language} {extras}, and {original} for the name as it was. Brackets left
/// empty by a missing part go, and so does the space around them; "[{circle}
/// ({artist})]" becomes "[Artist]" without a circle.
pub fn fill_name(template: &str, original: &str) -> String {
    fill_parts(template, &name_parts(original), original)
}

/// Put a name together from a template and parts gathered elsewhere (a gallery's
/// tags, say): as [`fill_name`], with {original} still the name as it was.
pub fn fill_parts(template: &str, p: &NameParts, original: &str) -> String {
    let mut s = template.to_string();
    // "[Circle (Artist)]" without a circle is "[Artist]", as names are written.
    if p.circle.is_none() {
        s = s.replace("[{circle} ({artist})]", "[{artist}]");
    }
    for (key, value) in [
        ("{original}", strip_archive_ext(original).trim().to_string()),
        ("{event}", p.event.clone().unwrap_or_default()),
        ("{circle}", p.circle.clone().unwrap_or_default()),
        ("{artist}", p.artist.clone().unwrap_or_default()),
        ("{title}", p.title.clone()),
        ("{parody}", p.parody.clone().unwrap_or_default()),
        ("{language}", p.language.clone().unwrap_or_default()),
        ("{extras}", p.extras.join(" ")),
    ] {
        s = s.replace(key, &value);
    }
    // Empty brackets, then spaces doubled by what was left out.
    for _ in 0..3 {
        for empty in ["[]", "()", "[ ]", "( )", "[ ()]", "[()]"] {
            s = s.replace(empty, "");
        }
    }
    // "[Circle ()]" with no artist: the space left inside the bracket goes too.
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.replace(" ]", "]")
        .replace(" )", ")")
        .replace("[ ", "[")
        .replace("( ", "(")
}

/// Re-derive titles and imported tags from folder names for every gallery.
/// Uses only the index; user-added tags and edited titles are untouched.
/// Part of the transaction going on, if there is one, else saved in steps (db::in_steps).
pub fn reimport_names(conn: &Connection) -> Result<crate::db::Steps> {
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, folder_name FROM galleries")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    crate::db::in_steps(conn, &rows, |c, (id, folder)| {
        apply_import(c, *id, folder, &[], true).map(|_| ())
    })
}

#[cfg(test)]
mod after_match_tests {
    use super::*;

    #[test]
    fn folder_guesses_give_way_to_a_sites_tags_and_come_back_when_unlinked() {
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO roots(name, path, role) VALUES ('r', '/r', 'library')",
            [],
        )
        .unwrap();
        let folder = "[Circle (Artist)] Title (Comic Magazine 2024-01) [Japanese]";
        for id in [1, 2] {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 1, ?2, 0, ?3, ?3, ?2, 10, 0, 0, 0)",
                params![id, format!("g{id}"), folder],
            )
            .unwrap();
            apply_import(&conn, id, folder, &[], true).unwrap();
            tags::add(&conn, id, "female", "glasses", tags::SOURCE_USER).unwrap();
            crate::internal::set(&conn, id, crate::internal::AUTO_MATCHED, true).unwrap();
        }
        let shown = |id: i64| -> Vec<String> {
            tags::for_gallery(&conn, id)
                .unwrap()
                .iter()
                .map(|t| t.label())
                .collect()
        };
        assert!(
            shown(1).contains(&"parody:comic magazine 2024-01".to_string()),
            "{:?}",
            shown(1)
        );

        // 1: E-Hentai's namespaced tags, no language (a Japanese original).
        tags::add_from_site(&conn, 1, "artist", "artist", "e-hentai").unwrap();
        tags::add_from_site(&conn, 1, "female", "stockings", "e-hentai").unwrap();
        drop_folder_tags_after_match(&conn, Some(1)).unwrap();
        assert_eq!(
            shown(1),
            [
                "artist:artist",
                "female:glasses",
                "female:stockings",
                "internal:auto matched",
                "language:japanese"
            ]
        );
        // 2: only plain tags (HentaiNexus): the folder's stay.
        tags::add_from_site(&conn, 2, "", "vanilla", "hentainexus").unwrap();
        drop_folder_tags_after_match(&conn, Some(2)).unwrap();
        assert!(shown(2).contains(&"parody:comic magazine 2024-01".to_string()));

        // Unlinked: the folder's tags are back.
        crate::db::add_source(&conn, 1, "https://e-hentai.org/g/1/a/", "e-hentai").unwrap();
        crate::db::remove_source(&conn, 1, "https://e-hentai.org/g/1/a/").unwrap();
        assert!(
            shown(1).contains(&"parody:comic magazine 2024-01".to_string())
                && shown(1).contains(&"group:circle".to_string()),
            "{:?}",
            shown(1)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags_of(name: &str) -> Vec<String> {
        parse_folder_name(name)
            .tags
            .into_iter()
            .map(|(ns, n)| format!("{ns}:{n}"))
            .collect()
    }

    fn title_of(name: &str) -> String {
        parse_folder_name(name).title.unwrap()
    }

    #[test]
    fn full_convention() {
        let name = "(C97) [Blue Circle (Akane, Sora)] Summer Night Story (Star Chronicle, Moon Saga) [English] [Digital]";
        assert_eq!(title_of(name), "Summer Night Story");
        assert_eq!(
            tags_of(name),
            [
                "group:Blue Circle",
                "artist:Akane",
                "artist:Sora",
                "event:C97",
                "parody:Star Chronicle",
                "parody:Moon Saga",
                "language:english",
                "other:digital"
            ]
        );
        assert_eq!(
            tags_of("[Akane] Little Garden [Japanese]"),
            ["artist:Akane", "language:japanese"]
        );
        // Short forms and Japanese-language markers.
        for (name, lang) in [
            ("[Akane] Garden [Eng]", "english"),
            ("[Akane] Garden [ENG-TL]", "english"),
            ("[Akane] Garden [EN]", "english"),
            ("[Akane] Garden [Eng Scan]", "english"),
            ("[Akane] Garden [英訳]", "english"),
            ("[Akane] Garden [中国翻訳]", "chinese"),
            ("[Akane] Garden [某某汉化组]", "chinese"),
            ("[Akane] Garden [CN]", "chinese"),
            ("[Akane] Garden [Kor]", "korean"),
            ("[Akane] Garden [韓国翻訳]", "korean"),
            ("[Akane] Garden [ESP]", "spanish"),
            ("[Akane] Garden [Thai ภาษาไทย]", "thai"),
            ("[Akane] Garden [RAW]", "japanese"),
        ] {
            assert!(
                tags_of(name).contains(&format!("language:{lang}")),
                "{name}: {:?}",
                tags_of(name)
            );
        }
        // Taken apart, and put together again by a template.
        let p = name_parts("(C105) [Blue Circle (Akane, Sora)] Little Garden (Moon Saga) [English] [Some TL] [Digital].zip");
        assert_eq!(
            (
                p.event.as_deref(),
                p.circle.as_deref(),
                p.artist.as_deref(),
                p.title.as_str()
            ),
            (
                Some("C105"),
                Some("Blue Circle"),
                Some("Akane, Sora"),
                "Little Garden"
            )
        );
        assert_eq!(
            (p.parody.as_deref(), p.language.as_deref(), p.extras.clone()),
            (
                Some("Moon Saga"),
                Some("English"),
                vec!["[Some TL]".to_string(), "[Digital]".to_string()]
            )
        );
        let n = "(COMIC1☆22) [Blue Circle (Akane)] Little Garden (Moon Saga) [English] [Digital]";
        assert_eq!(
            fill_name("[{artist}] {title} [{language}]", n),
            "[Akane] Little Garden [English]"
        );
        assert_eq!(
            fill_name(
                "[{circle} ({artist})] {title} ({parody}) [{language}] {extras}",
                n
            ),
            "[Blue Circle (Akane)] Little Garden (Moon Saga) [English] [Digital]"
        );
        assert_eq!(fill_name("{original}", n), n);
        // A part that is not there leaves no empty brackets behind.
        assert_eq!(
            fill_name(
                "({event}) [{circle} ({artist})] {title} [{language}]",
                "[Akane] Garden"
            ),
            "[Akane] Garden"
        );
        // Round brackets: a language's full name is a language, anything else a parody (even "It").
        assert_eq!(
            tags_of("[Akane] Garden (English)"),
            ["artist:Akane", "language:english"]
        );
        assert_eq!(
            tags_of("[Akane] Garden (It)"),
            ["artist:Akane", "parody:It"]
        );
        // "(1)": a name saved twice, no parody; it stays in the name with the extras.
        assert_eq!(
            tags_of("[Akane] Garden (Moon Saga) [English] (1)"),
            ["artist:Akane", "parody:Moon Saga", "language:english"]
        );
        assert_eq!(tags_of("[Akane] Garden (2)"), ["artist:Akane"]);
        let p = name_parts("[Akane] Garden (Moon Saga) (1)");
        assert_eq!(
            (p.parody.as_deref(), p.extras.clone()),
            (Some("Moon Saga"), vec!["(1)".to_string()])
        );
        // Two-letter codes only on their own: "It" starting a group is a word, not Italian.
        assert!(!tags_of("[Akane] Garden [It Was Fun]")
            .iter()
            .any(|t| t.starts_with("language:")));
        assert_eq!(title_of("Plain title"), "Plain title");
        assert!(tags_of("Plain title").is_empty());
        assert_eq!(title_of("[Akane] Packed (Original).cbz"), "Packed");
    }

    #[test]
    fn tolerates_truncation_and_odd_brackets() {
        // Cut off inside the trailing groups: keep what is whole, drop the broken piece.
        assert_eq!(
            title_of("[Circle (Artist)] Long Title (Star Chro"),
            "Long Title"
        );
        assert_eq!(
            tags_of("[Circle (Artist)] Long Title (Star Chro"),
            ["group:Circle", "artist:Artist"]
        );
        assert_eq!(
            tags_of("[Artist] Title (Parody) [Engl"),
            ["artist:Artist", "parody:Parody"]
        );
        // Cut off inside the first bracket: no tags, the name itself is the title.
        assert_eq!(title_of("[Circle (Arti"), "[Circle (Arti");
        assert!(tags_of("[Circle (Arti").is_empty());
        // Cut off in the title.
        assert_eq!(title_of("[Artist] A very long tit"), "A very long tit");
        // Brackets inside the title stay; a translator group is not a tag.
        assert_eq!(
            title_of("[Artist] Title (Part 2) Extra [English] [Some Scans]"),
            "Title (Part 2) Extra"
        );
        assert_eq!(
            tags_of("[Artist] Title (Part 2) Extra [English] [Some Scans]"),
            ["artist:Artist", "language:english"]
        );
        assert_eq!(title_of("]weird[ name)"), "]weird");
        assert_eq!(title_of(""), "");
    }

    #[test]
    fn sidecars() {
        let json = br#"{"title":"Original Title","tags":["artist:akane","female:big hat","plain"],"language":"English","url":"https://example.org/g/1/abc/"}"#;
        let i = parse_sidecar("info.json", json);
        assert_eq!(i.title.as_deref(), Some("Original Title"));
        assert_eq!(
            i.source_url.as_deref(),
            Some("https://example.org/g/1/abc/")
        );
        assert!(
            i.tags.contains(&("female".into(), "big hat".into()))
                && i.tags.contains(&("".into(), "plain".into()))
        );
        assert!(i.tags.contains(&("language".into(), "English".into())));

        let by_ns = parse_sidecar(
            "metadata.json",
            br#"{"tags":{"artist":["a","b"],"parody":["p"]}}"#,
        );
        assert_eq!(by_ns.tags.len(), 3);

        let xml = b"<?xml version=\"1.0\"?><ComicInfo><Title>Tom &amp; Jerry</Title><Writer>akane, sora</Writer><Tags>female:hat, misc</Tags><LanguageISO>ja</LanguageISO><Web>https://example.org/x</Web></ComicInfo>";
        let c = parse_sidecar("ComicInfo.xml", xml);
        assert_eq!(c.title.as_deref(), Some("Tom & Jerry"));
        assert!(
            c.tags.contains(&("artist".into(), "sora".into()))
                && c.tags.contains(&("language".into(), "japanese".into()))
        );

        let txt = b"Real Title\nOriginal Title\n\nhttps://example.org/g/5/xyz/\n\nCategory: Doujinshi\nLanguage: English  \n\nTags:\n> artist: akane\n> female: a, b\n";
        let t = parse_sidecar("info.txt", txt);
        assert_eq!(t.title.as_deref(), Some("Real Title"));
        assert_eq!(
            t.source_url.as_deref(),
            Some("https://example.org/g/5/xyz/")
        );
        assert_eq!(t.tags.len(), 5);
        assert_eq!(parse_sidecar("info.json", b"not json"), Imported::default());
    }
}
