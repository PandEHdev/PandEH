//! A language model PandEH asks for judgements (Tools → AI check): any server that
//! speaks the OpenAI chat completions API: Ollama, llama.cpp's server, LM Studio, vLLM, or a
//! hosted one with an API key. A model that reads pictures (Qwen2.5-VL, Qwen3-VL, Gemma 3 …)
//! is also shown covers; any other gets the text alone.
//!
//! What it says is kept as a suggestion (`ai_suggestions`) and changes nothing until the
//! user accepts it.

use crate::{Candidate, Review};
use anyhow::{anyhow, bail, Context, Result};
use pandeh_core::rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::Duration;

/// The server's address, up to and including `/v1` ("http://127.0.0.1:11434/v1", Ollama's).
pub const URL_SETTING: &str = "llm_url";
pub const MODEL_SETTING: &str = "llm_model";
/// "0": text only, no pictures.
pub const PICTURES_SETTING: &str = "llm_pictures";
/// "1": let a model that thinks before answering (Qwen3 …) do so: slower, often no better.
pub const THINK_SETTING: &str = "llm_think";
/// Where the API key is kept in the credential store (a hosted server's; a local one needs none).
pub const KEY_SITE: &str = "llm";
pub const DEFAULT_URL: &str = "http://127.0.0.1:11434/v1";

/// "1" / "0": AI check turned on or off by the user (Settings → Tools).
pub const ENABLED_SETTING: &str = "ai_check";

/// Whether AI check is there at all: as the user set it; until then only where it was set
/// up or used before there was a switch for it (a model chosen, or suggestions made).
pub fn enabled(conn: &Connection) -> bool {
    let get = |k: &str| pandeh_core::db::get_setting(conn, k);
    match get(ENABLED_SETTING) {
        Some(on) => on == "1",
        None => {
            get(MODEL_SETTING).is_some_and(|m| !m.trim().is_empty())
                || conn
                    .query_row("SELECT EXISTS(SELECT 1 FROM ai_suggestions)", [], |r| {
                        r.get(0)
                    })
                    .unwrap_or(false)
        }
    }
}

/// Where to ask, and which model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Endpoint {
    pub url: String,
    pub model: String,
    pub key: Option<String>,
    /// Send pictures along (covers).
    pub pictures: bool,
    /// Let a thinking model think first (else asked not to: `reasoning_effort` none).
    pub think: bool,
}

impl Endpoint {
    pub fn from_settings(conn: &Connection) -> Endpoint {
        let get = |k: &str| pandeh_core::db::get_setting(conn, k).filter(|v| !v.trim().is_empty());
        Endpoint {
            url: get(URL_SETTING).unwrap_or_else(|| DEFAULT_URL.into()),
            model: get(MODEL_SETTING).unwrap_or_default(),
            key: crate::net::session(KEY_SITE).filter(|k| !k.trim().is_empty()),
            pictures: get(PICTURES_SETTING).is_none_or(|v| v != "0"),
            think: get(THINK_SETTING).is_some_and(|v| v == "1"),
        }
    }

    fn base(&self) -> String {
        self.url.trim().trim_end_matches('/').to_string()
    }

    /// Whether the server is on this computer (what is sent then never leaves it).
    pub fn local(&self) -> bool {
        let rest = self.url.split("://").nth(1).unwrap_or("");
        let host = rest.split(['/', ':']).next().unwrap_or("");
        let host = if rest.starts_with('[') {
            rest.split(']').next().unwrap_or("").trim_start_matches('[')
        } else {
            host
        };
        matches!(host, "localhost" | "127.0.0.1" | "::1") || host.ends_with(".localhost")
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

/// The models the server offers (`GET /models`).
pub fn models(ep: &Endpoint) -> Result<Vec<String>> {
    let mut req = agent(Duration::from_secs(15)).get(format!("{}/models", ep.base()));
    if let Some(k) = &ep.key {
        req = req.header("Authorization", format!("Bearer {k}"));
    }
    let mut resp = req
        .call()
        .with_context(|| format!("no answer from {}", ep.base()))?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string()?;
    if status != 200 {
        bail!(
            "the server answered HTTP {status}: {}",
            body.chars().take(200).collect::<String>()
        );
    }
    let v: Value = serde_json::from_str(&body).context("the server's model list is not JSON")?;
    let mut list: Vec<String> = v["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .collect();
    list.sort();
    Ok(list)
}

/// Standard base64, for pictures sent inline.
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A picture made small for the model: at most `side` pixels on its longer side, as JPEG.
pub fn picture(bytes: &[u8], side: u32) -> Option<Vec<u8>> {
    let img = pandeh_core::decode::decode(bytes).ok()?;
    let rgba = image::RgbaImage::from_raw(img.w, img.h, img.data)?;
    let small = image::DynamicImage::ImageRgba8(rgba)
        .thumbnail(side, side)
        .to_rgb8();
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&small)
        .ok()?;
    Some(out.into_inner())
}

/// The first JSON object in a model's answer (some wrap it in ``` or add words around it).
pub fn json_in(text: &str) -> Option<Value> {
    // A thinking model's thoughts first, when the server leaves them in the answer.
    let text = match text.rfind("</think>") {
        Some(i) => &text[i + "</think>".len()..],
        None => text,
    };
    if let Ok(v) = serde_json::from_str::<Value>(text.trim()) {
        if v.is_object() {
            return Some(v);
        }
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start)
        .then(|| serde_json::from_str(&text[start..=end]).ok())
        .flatten()
}

/// Ask the model: a system prompt, the question, and pictures (JPEG). Returns the JSON
/// object it answers with.
pub fn ask(ep: &Endpoint, system: &str, text: &str, pictures: &[Vec<u8>]) -> Result<Value> {
    let never = std::sync::atomic::AtomicBool::new(false);
    ask_until(ep, system, text, pictures, &never)
}

/// How fast the model has been answering, over the answers since `reset_speed`: for the
/// AI check's progress line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Speed {
    pub answers: u64,
    /// Tokens written (the server's count when it gives one, else the pieces streamed).
    pub out_tokens: u64,
    /// Seconds spent writing them: from the first piece of each answer to its end.
    pub out_secs: f64,
    /// Tokens of the questions read (text and pictures), when the server counts them.
    pub in_tokens: u64,
    /// Seconds from sending each question to the first piece of its answer.
    pub in_secs: f64,
    /// Answers the model thought before, though asked not to (a model that always thinks).
    pub unasked_thinking: u64,
}

impl Speed {
    /// Tokens written a second.
    pub fn writing(&self) -> Option<f64> {
        (self.out_secs > 0.05 && self.out_tokens > 0)
            .then(|| self.out_tokens as f64 / self.out_secs)
    }
    /// Tokens of the question read a second (only when the server counts them).
    pub fn reading(&self) -> Option<f64> {
        (self.in_secs > 0.05 && self.in_tokens > 0).then(|| self.in_tokens as f64 / self.in_secs)
    }
    /// Seconds before an answer starts, on average.
    pub fn wait(&self) -> Option<f64> {
        (self.answers > 0).then(|| self.in_secs / self.answers as f64)
    }
}

static SPEED: std::sync::Mutex<Speed> = std::sync::Mutex::new(Speed {
    answers: 0,
    out_tokens: 0,
    out_secs: 0.0,
    in_tokens: 0,
    in_secs: 0.0,
    unasked_thinking: 0,
});

pub fn speed() -> Speed {
    *SPEED.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn reset_speed() {
    *SPEED.lock().unwrap_or_else(|e| e.into_inner()) = Speed::default();
}

fn add_speed(out_tokens: u64, out_secs: f64, in_tokens: u64, in_secs: f64) {
    let mut s = SPEED.lock().unwrap_or_else(|e| e.into_inner());
    s.answers += 1;
    s.out_tokens += out_tokens;
    s.out_secs += out_secs;
    s.in_tokens += in_tokens;
    s.in_secs += in_secs;
}

/// The most an answer may run to, in tokens: a PandEH answer is a short JSON object
/// (well under 300), so this only stops a model that runs away (one that thinks although
/// asked not to, Qwen3-VL's thinking variant, was seen writing 26,000 tokens for one).
pub const ANSWER_TOKENS: u64 = 1024;
/// With Let the model think first: room for the thinking too.
pub const THINKING_TOKENS: u64 = 8192;

/// What `ask_until` fails with when `stop` was set.
pub const STOPPED: &str = "stopped";

/// As `ask`, given up as soon as `stop` is set (checked every tenth of a second): the
/// answer is streamed, and the connection dropped at the next piece of it, which tells the
/// server to stop working on it rather than finish an answer no one will read.
pub fn ask_until(
    ep: &Endpoint,
    system: &str,
    text: &str,
    pictures: &[Vec<u8>],
    stop: &std::sync::atomic::AtomicBool,
) -> Result<Value> {
    use std::sync::atomic::{AtomicBool, Ordering};
    if ep.model.trim().is_empty() {
        bail!("no model chosen (Tools → AI check)");
    }
    let mut content = vec![json!({"type": "text", "text": text})];
    for p in pictures {
        content.push(json!({"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{}", base64(p))}}));
    }
    let mut body = json!({
        "model": ep.model,
        "temperature": 0,
        "stream": true,
        // The token counts at the end, for the speed shown.
        "stream_options": {"include_usage": true},
        "messages": [{"role": "system", "content": system}, {"role": "user", "content": content}],
        "response_format": {"type": "json_object"},
    });
    body["max_tokens"] = json!(if ep.think {
        THINKING_TOKENS
    } else {
        ANSWER_TOKENS
    });
    if !ep.think {
        // Thinking first took a minute and a half a question in a trial, and judged worse.
        body["reasoning_effort"] = json!("none");
    }
    // The request in a thread of its own, so a stop needn't wait for the server to answer.
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel();
    {
        let (ep, cancel) = (ep.clone(), cancel.clone());
        std::thread::spawn(move || {
            let _ = tx.send(ask_streamed(&ep, body, &cancel));
        });
    }
    let said = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(r) => break r?,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::SeqCst) {
                    cancel.store(true, Ordering::SeqCst);
                    bail!(STOPPED);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                bail!("the request ended without an answer")
            }
        }
    };
    json_in(&said).ok_or_else(|| {
        anyhow!(
            "the model did not answer with JSON: {}",
            said.chars().take(200).collect::<String>()
        )
    })
}

/// Send the question and read the answer's text: streamed piece by piece (given up when
/// `cancel` is set, which drops the connection), or whole from a server that doesn't stream.
fn ask_streamed(
    ep: &Endpoint,
    mut body: Value,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<String> {
    use std::io::BufRead;
    use std::sync::atomic::Ordering;
    loop {
        let mut req = agent(Duration::from_secs(600))
            .post(format!("{}/chat/completions", ep.base()))
            .header("Content-Type", "application/json");
        if let Some(k) = &ep.key {
            req = req.header("Authorization", format!("Bearer {k}"));
        }
        let sent = std::time::Instant::now();
        let mut resp = req
            .send(body.to_string())
            .with_context(|| format!("no answer from {}", ep.base()))?;
        let status = resp.status().as_u16();
        let streamed = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.contains("event-stream"));
        if status != 200 || !streamed {
            let answer = resp
                .body_mut()
                .with_config()
                .limit(16 << 20)
                .read_to_string()?;
            // A server or model that doesn't take these: asked again without them (the prompt
            // asks for JSON anyway).
            if status == 400 {
                let dropped = [
                    ("stream_options", "stream_options"),
                    ("max_tokens", "max_tokens"),
                    ("reasoning_effort", "reasoning"),
                    ("response_format", "response_format"),
                    ("stream", "stream"),
                ]
                .into_iter()
                .find(|(key, word)| answer.contains(word) && body.get(key).is_some());
                if let Some((key, _)) = dropped {
                    body.as_object_mut().map(|o| o.remove(key));
                    continue;
                }
            }
            if status != 200 {
                bail!(
                    "the server answered HTTP {status}: {}",
                    answer.chars().take(300).collect::<String>()
                );
            }
            let v: Value =
                serde_json::from_str(&answer).context("the server's answer is not JSON")?;
            // Whole at once: the time can't be split between reading and writing.
            if let Some(out) = v["usage"]["completion_tokens"].as_u64() {
                add_speed(out, sent.elapsed().as_secs_f64(), 0, 0.0);
            }
            return v["choices"][0]["message"]["content"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("the server's answer has no message"));
        }
        // Server-sent events: "data: {json}" lines, each with a piece of the answer.
        let reader =
            std::io::BufReader::new(resp.body_mut().with_config().limit(16 << 20).reader());
        let mut said = String::new();
        let (mut first, mut pieces, mut usage) = (None, 0u64, None);
        let (mut thoughts, mut cut) = (0u64, false);
        for line in reader.lines() {
            if cancel.load(Ordering::SeqCst) {
                bail!(STOPPED);
            }
            let line = line?;
            let Some(data) = line.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data == "[DONE]" {
                break;
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                let delta = &v["choices"][0]["delta"];
                // A thinking model's thoughts are written too (counted, not kept).
                let thought = delta["reasoning_content"]
                    .as_str()
                    .or(delta["reasoning"].as_str())
                    .is_some_and(|t| !t.is_empty());
                let piece = delta["content"].as_str().filter(|p| !p.is_empty());
                if thought {
                    thoughts += 1;
                }
                if v["choices"][0]["finish_reason"].as_str() == Some("length") {
                    cut = true;
                }
                if piece.is_some() || thought {
                    first.get_or_insert_with(std::time::Instant::now);
                    pieces += 1;
                }
                if let Some(piece) = piece {
                    said.push_str(piece);
                }
                if v["usage"].is_object() {
                    usage = Some((
                        v["usage"]["completion_tokens"].as_u64(),
                        v["usage"]["prompt_tokens"].as_u64(),
                    ));
                }
            }
        }
        if let Some(first) = first {
            let (out, read) = usage.unwrap_or((None, None));
            add_speed(
                out.unwrap_or(pieces),
                first.elapsed().as_secs_f64(),
                read.unwrap_or(0),
                (first - sent).as_secs_f64(),
            );
        }
        if thoughts > 0 && !ep.think {
            SPEED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .unasked_thinking += 1;
        }
        if cut && json_in(&said).is_none() {
            let limit = if ep.think {
                THINKING_TOKENS
            } else {
                ANSWER_TOKENS
            };
            if thoughts > 0 && !ep.think {
                bail!("the model kept thinking although asked not to, and ran out of room ({limit} tokens) before answering: this model always thinks. Use its instruct (non-thinking) version, or turn on Let the model think first");
            }
            bail!(
                "the answer ran past {limit} tokens without finishing{}",
                if thoughts > 0 {
                    " (the model was still thinking)"
                } else {
                    ""
                }
            );
        }
        return Ok(said);
    }
}

/// A suggestion for a gallery waiting for review.
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub gallery_id: i64,
    pub site: String,
    /// The candidate it picked (link, title), or None: none of them.
    pub choice: Option<(String, String)>,
    pub confidence: f64,
    pub reason: String,
    pub model: String,
    pub at: i64,
    pub state: String,
}

/// The candidates shown to the model, at most this many (by default: Tuning::results).
pub const MAX_CANDIDATES: usize = 6;
/// Of which this many with their covers (by default: Tuning::result_covers).
pub const MAX_COVERS: usize = 3;

/// How much is sent with each question: fewer and smaller pictures make every question
/// quicker, more and larger ones give the model more to go by. Kept in one setting,
/// "cover=448;page=768;inside=1;results=6;covers=3"; anything missing or out of range
/// takes its default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// Covers' longer side, in pixels (the gallery's, the results', the copies').
    pub cover_px: u32,
    /// Duplicate galleries: a page from inside each look-alike copy, to read its language.
    pub inside: bool,
    /// That page's longer side, in pixels (large enough for the speech to be read).
    pub page_px: u32,
    /// Lookup review: search results put to the model.
    pub results: usize,
    /// Of which this many with their covers.
    pub result_covers: usize,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            cover_px: 448,
            inside: true,
            page_px: 768,
            results: MAX_CANDIDATES,
            result_covers: MAX_COVERS,
        }
    }
}

impl Tuning {
    pub const SETTING: &'static str = "llm_tuning";
    pub const COVER_PX: std::ops::RangeInclusive<u32> = 224..=1024;
    pub const PAGE_PX: std::ops::RangeInclusive<u32> = 384..=1536;
    pub const RESULTS: std::ops::RangeInclusive<usize> = 1..=10;

    pub fn parse(text: &str) -> Tuning {
        let mut t = Tuning::default();
        for part in text.split(';') {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "cover" => {
                    t.cover_px = v
                        .parse()
                        .ok()
                        .filter(|n| Self::COVER_PX.contains(n))
                        .unwrap_or(t.cover_px)
                }
                "page" => {
                    t.page_px = v
                        .parse()
                        .ok()
                        .filter(|n| Self::PAGE_PX.contains(n))
                        .unwrap_or(t.page_px)
                }
                "inside" => t.inside = v != "0",
                "results" => {
                    t.results = v
                        .parse()
                        .ok()
                        .filter(|n| Self::RESULTS.contains(n))
                        .unwrap_or(t.results)
                }
                "covers" => {
                    t.result_covers = v
                        .parse()
                        .ok()
                        .filter(|n: &usize| *n <= *Self::RESULTS.end())
                        .unwrap_or(t.result_covers)
                }
                _ => {}
            }
        }
        t.result_covers = t.result_covers.min(t.results);
        t
    }

    pub fn to_setting(&self) -> String {
        format!(
            "cover={};page={};inside={};results={};covers={}",
            self.cover_px, self.page_px, self.inside as u8, self.results, self.result_covers
        )
    }

    pub fn load(conn: &Connection) -> Tuning {
        pandeh_core::db::get_setting(conn, Self::SETTING)
            .map(|v| Tuning::parse(&v))
            .unwrap_or_default()
    }
}

/// The built-in instructions (what the model goes by); the user may write their own.
pub const REVIEW_CRITERIA: &str = "You help sort a personal library of comics (doujinshi, manga, artist CG sets). \
You compare one gallery from the library with search results from a gallery site and decide which result is the same release. \
The same release means: the same work (title, artist or circle), the same part, chapter or volume, the same language and translation, \
and about the same number of pages (a few pages more or less can be covers, credits or ads). \
The library's galleries are the sites' own downloads, so a library gallery with fewer pages than a result of the same work is most likely an older version of it \
(galleries are updated with more pages), or has lost pages since, when its missing page numbers are given: pick that result, it is the same release. \
A series uploaded as it comes out is updated in the same way: a library gallery of \"Ch. 1-5\", or marked ongoing or incomplete, is an older version of a result with the same title, maker and language \
that goes on from the same first chapter (\"Ch. 1-19\", \"Complete\", or no chapters named): pick that result. \
A library gallery with MORE pages than the result is no reason to answer 0 either: pages of another download, or extra pictures, get into a folder. When the title, maker, part, language and edition all fit, \
pick the result and say about 0.7. When some of its pages are said to be repeated, compare the number of different pages. \
Never answer 0 for the page count alone. \
A different chapter or volume (not the same series further along), another language, or a compilation or anthology that only contains the work is NOT the same release. \
A translator's or scanlator's name in brackets, or a tag such as [Digital], on one side only is not enough to make it a different release, \
and neither is a difference of one or two pages. \
EDITIONS ARE SEPARATE RELEASES: a decensored edition (censoring removed by someone else), an uncensored edition (released without censoring, usually for another market), \
and a colorized edition (a black-and-white work colored by someone else) are each a different release from the original and from each other. \
Work out the library gallery's edition from its folder name and file names only, never from the pictures: covers are commonly in color while the pages inside are black and white, \
so a colored cover says nothing about a colorized edition. Pick only a result of the same edition. A library gallery that shows no sign of an edition is the original: a decensored, uncensored or colorized result is not it. \
If the matching edition is not among the results, answer 0, even when the original is. \
A result's edition, when its title or tags show one, is given as \"edition\". \
A result marked \"in the user's favorites\" is one the user saved on the site, and they download what they save: \
of results that fit the title, prefer it, but still check the part, the language and the edition (a favorite can be another edition or chapter). \
A result marked \"found by the cover\" came up in the site's search by this gallery's cover image: a strong sign it is the same work. \
Folder names often carry the event in parentheses, the circle and artist in brackets, and the language or translator in brackets after the title. \
When pictures are given, the first is the library gallery's cover and the others are the covers of the results said to have them: \
use them to tell whether it is the same work, not which edition (a cover is usually in color, whatever the pages are).";
/// How to answer, always added after the instructions (the answer is read by it).
pub const REVIEW_ANSWER: &str = "Answer only with JSON: {\"choice\": <the result's number, or 0 when none of them is the same release>, \"confidence\": <0 to 1, how sure you are of this answer, a choice of 0 included>, \"reason\": \"<one short sentence>\"}";

use crate::editions_in;

/// A candidate's editions, from its title and its site's tags.
fn candidate_editions(c: &Candidate, meta: Option<&crate::Metadata>) -> Vec<&'static str> {
    // As the lookup reads them: the titles, and the tags (but for uncensored).
    let mut e = crate::Bracketed::of(&c.title).editions;
    for x in meta
        .map(|m| crate::Bracketed::of_metadata(m).editions)
        .unwrap_or_default()
    {
        if !e.contains(&x) {
            e.push(x);
        }
    }
    e.sort_unstable();
    e
}

fn tag_list(tags: &[(String, String)], ns: &str) -> String {
    tags.iter()
        .filter(|(n, _)| n == ns)
        .map(|(_, v)| v.as_str())
        .take(4)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A candidate's line for the model.
fn candidate_line(
    n: usize,
    c: &Candidate,
    meta: Option<&crate::Metadata>,
    covered: bool,
) -> String {
    let mut line = format!("{n}. title: {}", c.title);
    if let Some(m) = meta {
        if !m.title_jpn.is_empty() && m.title_jpn != c.title {
            line.push_str(&format!(" | original title: {}", m.title_jpn));
        }
        if m.pages > 0 {
            line.push_str(&format!(" | pages: {}", m.pages));
        }
        if !m.category.is_empty() {
            line.push_str(&format!(" | category: {}", m.category));
        }
        for (ns, label) in [
            ("language", "language"),
            ("artist", "artist"),
            ("group", "circle"),
            ("parody", "parody"),
        ] {
            let t = tag_list(&m.tags, ns);
            if !t.is_empty() {
                line.push_str(&format!(" | {label}: {t}"));
            }
        }
    }
    let e = candidate_editions(c, meta);
    if !e.is_empty() {
        line.push_str(&format!(" | edition: {}", e.join(", ")));
    }
    if c.favorite {
        line.push_str(" | in the user's favorites");
    }
    if c.cover_match {
        line.push_str(" | found by the cover");
    }
    if covered {
        line.push_str(" | cover shown");
    }
    line
}

/// A result whose title (with its maker) scores this is said to have the gallery's own.
const SAME_TITLE: f64 = 0.95;

/// What's known of candidate `i`: its listing's metadata, or the first one's read.
fn meta_of(r: &Review, i: usize) -> Option<&crate::Metadata> {
    r.candidates
        .get(i)
        .and_then(|c| c.listing.as_ref())
        .or(if i == 0 { r.metadata.as_ref() } else { None })
}

/// The question for a gallery waiting for review: its text, and which candidates' covers to
/// send (after the gallery's own) when pictures are on.
pub fn review_question(r: &Review, file_names: &[String], covers: &[bool]) -> String {
    review_question_of(r, file_names, covers, MAX_CANDIDATES)
}

/// As `review_question`, with the first `results` search results.
pub fn review_question_of(
    r: &Review,
    file_names: &[String],
    covers: &[bool],
    results: usize,
) -> String {
    let mut text = format!(
        "Library gallery:\nfolder name: {}\npages: {}\n",
        r.local_title, r.local_pages
    );
    if r.repeated > 0 {
        text.push_str(&format!(
            "of which repeated (a second download in the same folder): {}, so {} different pages\n",
            r.repeated,
            r.local_pages - r.repeated
        ));
    }
    if !file_names.is_empty() {
        text.push_str(&format!(
            "first file names: {}\n",
            file_names
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let e = editions_in(&format!("{} {}", r.local_title, file_names.join(" ")));
    if !e.is_empty() {
        text.push_str(&format!("edition, by its name: {}\n", e.join(", ")));
    }
    if !r.missing.is_empty() {
        let list: Vec<String> = r.missing.iter().take(12).map(|p| p.to_string()).collect();
        text.push_str(&format!(
            "missing page numbers (lost since it was downloaded): {}\n",
            list.join(", ")
        ));
    }
    if !r.versions.is_empty() {
        let list: Vec<String> = r.versions.iter().map(|p| p.to_string()).collect();
        text.push_str(&format!(
            "result 1's versions on the site, newest first, have these page counts: {}\n",
            list.join(", ")
        ));
    }
    text.push_str("\nSearch results:\n");
    for (i, c) in r.candidates.iter().take(results.max(1)).enumerate() {
        text.push_str(&candidate_line(
            i + 1,
            c,
            meta_of(r, i),
            covers.get(i).copied().unwrap_or(false),
        ));
        text.push('\n');
    }
    // Said of the very results, last: smaller models turn these down for the page count,
    // whatever the instructions say.
    let same: Vec<String> = r
        .candidates
        .iter()
        .take(results.max(1))
        .enumerate()
        .filter(|(_, c)| c.score >= SAME_TITLE)
        .map(|(i, _)| (i + 1).to_string())
        .collect();
    if !same.is_empty() {
        text.push_str(&format!(
            "\nBy the program's comparison, these results have the library gallery's own title and maker: {}. Pick the best of them, unless its part, language or edition is another; a different page count is no reason not to.\n",
            same.join(", ")
        ));
    }
    text
}

/// A candidate's cover address, when known.
pub fn cover_url(r: &Review, i: usize) -> Option<String> {
    meta_of(r, i)
        .map(|m| m.thumb.clone())
        .filter(|t| t.starts_with("http"))
}

/// Read the model's answer to a review question into a suggestion.
pub fn review_answer(
    r: &Review,
    answer: &Value,
    model: &str,
    now_ms: i64,
    editions_apart: bool,
) -> Suggestion {
    review_answer_of(r, answer, model, now_ms, editions_apart, MAX_CANDIDATES)
}

/// As `review_answer`, the question having shown the first `results` search results.
pub fn review_answer_of(
    r: &Review,
    answer: &Value,
    model: &str,
    now_ms: i64,
    editions_apart: bool,
    results: usize,
) -> Suggestion {
    let n = answer["choice"]
        .as_i64()
        .or_else(|| {
            answer["choice"]
                .as_str()
                .and_then(|s| s.trim().parse().ok())
        })
        .unwrap_or(0);
    let shown = r.candidates.len().min(results.max(1)) as i64;
    let choice = (n >= 1 && n <= shown)
        .then(|| &r.candidates[(n - 1) as usize])
        .map(|c| (c.url.clone(), c.title.clone()));
    let confidence = answer["confidence"]
        .as_f64()
        .or_else(|| {
            answer["confidence"]
                .as_str()
                .and_then(|s| s.trim().trim_end_matches('%').parse().ok())
        })
        .unwrap_or(0.0);
    // Some models say 85 for 0.85.
    let confidence = if confidence > 1.0 {
        confidence / 100.0
    } else {
        confidence
    }
    .clamp(0.0, 1.0);
    let mut reason: String = answer["reason"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(300)
        .collect();
    let mut confidence = confidence;
    // The model told editions are separate releases, but not always minding it: a pick
    // whose edition differs from the gallery's, by their names, is never sure.
    if let Some(i) = (n >= 1 && n <= shown).then(|| (n - 1) as usize) {
        let mine = editions_in(&r.local_title);
        let theirs = candidate_editions(&r.candidates[i], meta_of(r, i));
        if mine != theirs {
            if editions_apart {
                confidence = confidence.min(EDITION_CAP);
            }
            reason = format!(
                "{} {reason}",
                edition_note(&mine, &theirs, "this gallery", "the result")
            );
        }
        // More pages here than on the site: likely, by the title, but never sure.
        let site = meta_of(r, i).map_or(0, |m| m.pages);
        if site > 0 && r.local_pages - r.repeated > site + FEW_PAGES {
            confidence = confidence.min(MORE_PAGES_CAP);
        }
    }
    Suggestion {
        gallery_id: r.gallery_id,
        site: r.site.clone(),
        choice,
        confidence,
        reason,
        model: model.to_string(),
        at: now_ms,
        state: "new".into(),
    }
}

/// How sure a suggestion can be at most when the editions named differ (below Accept all's
/// lowest setting, so it's always looked at).
pub const EDITION_CAP: f64 = 0.45;

/// How sure a pick can be at most when this copy has more pages than it, beyond a few
/// (`FEW_PAGES`): below where Accept all starts out.
pub const MORE_PAGES_CAP: f64 = 0.8;
const FEW_PAGES: i64 = 3;

fn edition_note(a: &[&str], b: &[&str], a_name: &str, b_name: &str) -> String {
    let say = |e: &[&str]| {
        if e.is_empty() {
            "the original".to_string()
        } else {
            e.join(" and ")
        }
    };
    format!(
        "Edition differs: {a_name} is {}, {b_name} {}.",
        say(a),
        say(b)
    )
}

pub fn save(conn: &Connection, task: &str, s: &Suggestion) -> Result<()> {
    let (url, title) = s.choice.clone().unwrap_or_default();
    conn.execute(
        "INSERT INTO ai_suggestions(gallery_id, task, site, choice_url, choice_title, confidence, reason, model, at, state)
              VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'new')
         ON CONFLICT(gallery_id, task) DO UPDATE SET site=?3, choice_url=?4, choice_title=?5, confidence=?6, reason=?7, model=?8, at=?9, state='new'",
        params![s.gallery_id, task, s.site, url, title, s.confidence, s.reason, s.model, s.at],
    )?;
    Ok(())
}

/// A task's suggestions, newest decisions last: those still waiting (`new`) first, by confidence.
pub fn suggestions(conn: &Connection, task: &str) -> Result<Vec<Suggestion>> {
    let mut st = conn.prepare(
        "SELECT gallery_id, site, choice_url, choice_title, confidence, reason, model, at, state FROM ai_suggestions
          WHERE task=?1 ORDER BY state<>'new', confidence DESC, gallery_id",
    )?;
    let rows = st.query_map([task], |r| {
        let url: String = r.get(2)?;
        let title: String = r.get(3)?;
        Ok(Suggestion {
            gallery_id: r.get(0)?,
            site: r.get(1)?,
            choice: (!url.is_empty()).then_some((url, title)),
            confidence: r.get(4)?,
            reason: r.get(5)?,
            model: r.get(6)?,
            at: r.get(7)?,
            state: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

/// Forget these galleries' suggestions for a task (the duplicates step's by the group's
/// first gallery), so the next run asks the model about them again. Accepted ones stay:
/// what was done with them stays in the statistics. Returns how many went.
pub fn forget(conn: &Connection, task: &str, gallery_ids: &[i64]) -> Result<usize> {
    let mut st = conn.prepare_cached(
        "DELETE FROM ai_suggestions WHERE task=?1 AND gallery_id=?2 AND state<>'accepted'",
    )?;
    let mut n = 0;
    for g in gallery_ids {
        n += st.execute(params![task, g])?;
    }
    Ok(n)
}

/// Forget a task's suggestions waiting for you (and, with `dismissed`, those dismissed),
/// so the next run asks about all of them again. Returns how many went.
pub fn forget_all(conn: &Connection, task: &str, dismissed: bool) -> Result<usize> {
    let states = if dismissed {
        "('new', 'dismissed')"
    } else {
        "('new')"
    };
    Ok(conn.execute(
        &format!("DELETE FROM ai_suggestions WHERE task=?1 AND state IN {states}"),
        [task],
    )?)
}

pub fn set_state(conn: &Connection, gallery_id: i64, task: &str, state: &str) -> Result<()> {
    conn.execute(
        "UPDATE ai_suggestions SET state=?3 WHERE gallery_id=?1 AND task=?2",
        params![gallery_id, task, state],
    )?;
    Ok(())
}

/// The review step's task name.
pub const TASK_REVIEW: &str = "review";

/// When the instructions last changed (ms): suggestions still waiting from before are asked
/// again. (Editions made separate releases; for the review step, more or fewer pages, a series
/// further along, favorites and cover finds explained.)
pub const REVIEW_INSTRUCTIONS_FROM: i64 = 1_797_929_000_000;
pub const INSTRUCTIONS_FROM: i64 = 1_797_610_000_000;
/// The duplicates step's own: languages given, pages from inside shown, the same files said so.
pub const DUPES_INSTRUCTIONS_FROM: i64 = 1_797_681_000_000;

/// The built-in instructions for a step (its task name).
pub fn default_instructions(task: &str) -> &'static str {
    match task {
        TASK_NOT_FOUND => NOT_FOUND_CRITERIA,
        TASK_DUPES => DUPES_CRITERIA,
        _ => REVIEW_CRITERIA,
    }
}

fn answer_format(task: &str) -> &'static str {
    match task {
        TASK_NOT_FOUND => NOT_FOUND_ANSWER,
        TASK_DUPES => DUPES_ANSWER,
        _ => REVIEW_ANSWER,
    }
}

fn instructions_setting(task: &str) -> String {
    format!("ai_instructions_{task}")
}

fn instructions_at_setting(task: &str) -> String {
    format!("ai_instructions_at_{task}")
}

/// A step's instructions as the user has them: their own, or the built-in ones.
pub fn instructions(conn: &Connection, task: &str) -> String {
    pandeh_core::db::get_setting(conn, &instructions_setting(task))
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| default_instructions(task).to_string())
}

/// Whether the user wrote their own instructions for the step.
pub fn instructions_edited(conn: &Connection, task: &str) -> bool {
    instructions(conn, task).trim() != default_instructions(task).trim()
}

/// What the model is told for a step: its instructions, then how to answer (never edited,
/// as the answer is read by it).
pub fn system_for(conn: &Connection, task: &str) -> String {
    format!(
        "{} {}",
        instructions(conn, task).trim(),
        answer_format(task)
    )
}

/// Keep the user's own instructions for a step (empty, or the built-in ones: back to those).
/// A change makes suggestions still waiting from before be asked again; ones accepted or
/// dismissed stay.
pub fn set_instructions(conn: &Connection, task: &str, text: &str, now_ms: i64) -> Result<bool> {
    let text = text.trim();
    let stored = if text == default_instructions(task).trim() {
        ""
    } else {
        text
    };
    if instructions(conn, task).trim()
        == if stored.is_empty() {
            default_instructions(task).trim()
        } else {
            stored
        }
    {
        return Ok(false);
    }
    pandeh_core::db::set_setting(conn, &instructions_setting(task), stored)?;
    pandeh_core::db::set_setting(conn, &instructions_at_setting(task), &now_ms.to_string())?;
    Ok(true)
}

/// Suggestions waiting from before this (ms) were made under other instructions.
pub fn instructions_from(conn: &Connection, task: &str) -> i64 {
    let changed = pandeh_core::db::get_setting(conn, &instructions_at_setting(task))
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    let built_in = match task {
        TASK_DUPES => DUPES_INSTRUCTIONS_FROM,
        TASK_REVIEW => REVIEW_INSTRUCTIONS_FROM,
        _ => INSTRUCTIONS_FROM,
    };
    built_in.max(changed)
}

/// Whether editions are kept apart: a pick of another edition than the gallery's (by their
/// names) is never sure ([`EDITION_CAP`]). On unless switched off, for a library that wants
/// one edition (the uncensored, say) whatever the copy's.
pub const EDITIONS_APART_SETTING: &str = "ai_editions_apart";

pub fn editions_apart(conn: &Connection) -> bool {
    pandeh_core::db::get_setting(conn, EDITIONS_APART_SETTING).is_none_or(|v| v != "0")
}

/// Whether the gallery has a suggestion for the task from this model already (one still
/// waiting from older instructions doesn't count).
pub fn suggested(conn: &Connection, gallery_id: i64, task: &str, model: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM ai_suggestions WHERE gallery_id=?1 AND task=?2 AND model=?3 AND NOT (state='new' AND at<?4)",
            params![gallery_id, task, model, instructions_from(conn, task)],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// A suggestion's state once its gallery left review without it (decided by hand in the
/// Review list, or linked otherwise): kept, to compare with what was decided.
pub const GONE: &str = "gone";

/// Suggestions still waiting whose gallery left review meanwhile: no longer offered, kept
/// for the statistics. Returns how many.
/// Suggestions whose gallery is waiting for review again (an accepted or otherwise decided
/// one taken back with Undo, say) wait for you again too, to be accepted or dismissed anew.
/// Dismissed ones stay dismissed (Ask again brings those back). Returns how many came back.
pub fn revive_reviews(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        &format!(
            "UPDATE ai_suggestions SET state='new' WHERE task='review' AND state IN ('accepted', '{GONE}')
               AND EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=ai_suggestions.gallery_id AND q.site=ai_suggestions.site AND q.state='review')"
        ),
        [],
    )?)
}

pub fn prune_reviews(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        &format!(
            "UPDATE ai_suggestions SET state='{GONE}' WHERE task='review' AND state='new'
               AND NOT EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=ai_suggestions.gallery_id AND q.state='review')"
        ),
        [],
    )?)
}

/// How the model's review suggestions compare with what was decided in the Review list
/// by hand, and with the lookup's own top pick on the same galleries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReviewStats {
    pub made: i64,
    /// Of which: a result picked, none of them.
    pub picked: i64,
    pub none: i64,
    pub waiting: i64,
    pub accepted: i64,
    pub dismissed: i64,
    /// Galleries decided by hand in the Review list after the model's suggestion: the
    /// model's confidence, whether it agreed with you, and whether the lookup's own top
    /// pick was what you chose.
    pub judged: Vec<Judged>,
    /// (model, suggestions made, judged, agreed) for each model.
    pub models: Vec<(String, i64, i64, i64)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Judged {
    pub confidence: f64,
    pub model_right: bool,
    pub lookup_right: bool,
    /// The model said none of them.
    pub model_none: bool,
    /// You said none of them (rejected, skipped, or linked elsewhere).
    pub you_none: bool,
}

impl ReviewStats {
    /// How often the model agreed with you, and the lookup's top pick was what you chose.
    pub fn rates(&self) -> (Option<f64>, Option<f64>) {
        let n = self.judged.len() as f64;
        let rate = |k: usize| (n > 0.0).then(|| k as f64 / n);
        (
            rate(self.judged.iter().filter(|j| j.model_right).count()),
            rate(self.judged.iter().filter(|j| j.lookup_right).count()),
        )
    }
}

pub fn review_stats(conn: &Connection, since: Option<i64>) -> Result<ReviewStats> {
    use pandeh_core::lookup_stats::{ACCEPT, AI};
    let mut s = ReviewStats::default();
    // Each suggestion with the latest verdict on its gallery since it was made (none yet: NULL).
    let mut st = conn.prepare(
        "SELECT a.choice_url<>'', a.choice_title, a.confidence, a.model, a.state,
                v.kind, v.rank, v.remote_title, v.detail
           FROM ai_suggestions a
           LEFT JOIN lookup_events v ON v.id=(SELECT MAX(e.id) FROM lookup_events e WHERE e.gallery_id=a.gallery_id AND e.site=a.site
                                                AND e.kind IN ('accept', 'reject', 'skip', 'elsewhere') AND e.at>=a.at)
          WHERE a.task='review' AND a.at>=?1",
    )?;
    type Row = (
        bool,
        String,
        f64,
        String,
        String,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<String>,
    );
    let rows = st.query_map([since.unwrap_or(0)], |r| {
        Ok((
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
            r.get(6)?,
            r.get(7)?,
            r.get(8)?,
        ))
    })?;
    let mut models: std::collections::BTreeMap<String, (i64, i64, i64)> = Default::default();
    for row in rows {
        let (picked, title, confidence, model, state, kind, rank, remote_title, detail): Row = row?;
        s.made += 1;
        if picked {
            s.picked += 1;
        } else {
            s.none += 1;
        }
        let m = models.entry(model).or_default();
        m.0 += 1;
        match state.as_str() {
            "new" => s.waiting += 1,
            "accepted" => s.accepted += 1,
            "dismissed" => s.dismissed += 1,
            _ => {}
        }
        // Decided by hand (not the model's suggestion accepted): the model against you.
        let Some(kind) = kind.filter(|_| detail.as_deref() != Some(AI)) else {
            continue;
        };
        let you_none = kind != ACCEPT;
        let model_right = if you_none {
            !picked
        } else {
            picked && remote_title.as_deref() == Some(title.as_str())
        };
        s.judged.push(Judged {
            confidence,
            model_right,
            lookup_right: kind == ACCEPT && rank == Some(0),
            model_none: !picked,
            you_none,
        });
        m.1 += 1;
        m.2 += model_right as i64;
    }
    s.models = models
        .into_iter()
        .map(|(k, (a, b, c))| (k, a, b, c))
        .collect();
    Ok(s)
}

// ---- Step 1, when none of the results is it: searches of the model's own ----------------

/// A trial (off unless turned on): when the model says none of the results is the gallery,
/// and none has nearly its title, it writes searches of its own, the lookup makes them, and
/// it judges what they find.
pub const SEARCHES_SETTING: &str = "ai_searches";

pub fn searches_on(conn: &Connection) -> bool {
    pandeh_core::db::get_setting(conn, SEARCHES_SETTING).as_deref() == Some("1")
}

/// What the model is told when asked for searches.
pub fn system_searches() -> String {
    format!("{SEARCHES_CRITERIA} {SEARCHES_ANSWER}")
}

/// The searches written for a gallery, kept as a suggestion of their own (its title: the
/// searches, one a line), so each gallery is searched this way once.
pub const TASK_SEARCHES: &str = "searches";

pub const SEARCHES_CRITERIA: &str = "You help find where a gallery of comics (doujinshi, manga, artist CG sets) from a personal library is on a gallery site (E-Hentai). \
A search for its folder name gave the results shown, and none of them is it. Write other searches that may find it. \
The site finds galleries whose title or tags have ALL the words of a search, in any order, spelled as given, so FEW words are best: two to four, the most telling ones. \
Titles there are usually romanized Japanese, with the English title after it, and the circle and the artist in brackets before it. \
Good searches: the artist or circle with one or two rare title words; the title's rarest words alone; the original Japanese title, or its romanization, when the cover or a name shows it or you are sure of it; \
another common spelling of a name (Shou, Sho, Syou; Tsu, Tu; Chin, Tinn; ou, oo, o); the character's and the series' name for a set of pictures; the handle in the file names. \
Leave out words such as chapter, English, digital, complete, collection, translators, and page counts. Make each search different from the others and from the folder name's own words in full. \
Do not make up titles or names that nothing you are shown suggests. When nothing better than the first search can be made, give no searches.";
pub const SEARCHES_ANSWER: &str = "Answer only with JSON: {\"searches\": [\"<a few words>\", ...]} with at most 3 searches, the likeliest first.";

/// No result nearly has the gallery's title: worth searching further. (Where one has, the
/// search did find it, and other words would only find it again.)
pub fn worth_searching(r: &Review) -> bool {
    !r.candidates.iter().any(|c| c.score >= 0.85)
}

/// Whether the gallery was searched by the model's words already.
pub fn searched(conn: &Connection, gallery_id: i64) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM ai_suggestions WHERE gallery_id=?1 AND task=?2",
            params![gallery_id, TASK_SEARCHES],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

pub fn searches_question(r: &Review, file_names: &[String], cover: bool) -> String {
    let mut q = format!("Folder name: {}\nPages: {}\n", r.local_title, r.local_pages);
    if !file_names.is_empty() {
        q += &format!(
            "First file names: {}\n",
            file_names
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    q += "Results of the first search, none of them it:\n";
    for c in r.candidates.iter().take(MAX_CANDIDATES) {
        q += &format!("- {}\n", c.title);
    }
    if cover {
        q += "The picture is the gallery's cover.\n";
    }
    q
}

/// The searches in the model's answer: those with words in them, each once, at most
/// [`crate::AI_SEARCHES`].
pub fn searches_answer(answer: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for q in answer["searches"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let words = crate::ai_words(q);
        // Numbers alone (a file's id) are in no title.
        if words.iter().any(|w| !w.bytes().all(|b| b.is_ascii_digit()))
            && !out.contains(&words.join(" "))
        {
            out.push(words.join(" "));
        }
    }
    out.truncate(crate::AI_SEARCHES);
    out
}

/// Queue the model's searches for a gallery in review (see `queue_ai_searches`): its
/// suggestion goes, as it is asked about again with what they find. With no searches (or
/// none that can be made) it stays as it was. Noted either way, so it isn't tried again.
pub fn search_further(
    conn: &Connection,
    r: &Review,
    searches: &[String],
    model: &str,
    now_ms: i64,
) -> Result<bool> {
    let queued = crate::queue_ai_searches(conn, r.gallery_id, &r.site, searches, now_ms)?;
    conn.execute(
        "INSERT OR REPLACE INTO ai_suggestions(gallery_id, task, site, choice_url, choice_title, confidence, reason, model, at, state) VALUES (?1, ?2, ?3, ?4, ?5, 0, '', ?6, ?7, 'accepted')",
        params![r.gallery_id, TASK_SEARCHES, r.site, SEARCH, if queued { searches.join("\n") } else { String::new() }, model, now_ms],
    )?;
    if queued {
        conn.execute(
            "DELETE FROM ai_suggestions WHERE gallery_id=?1 AND task=?2",
            params![r.gallery_id, TASK_REVIEW],
        )?;
    }
    Ok(queued)
}

// ---- Step 2: Not found ----------------------------------------------------------------

/// The not-found step's task name. A suggestion's choice is ("search", the name to search
/// by), or none: the model couldn't make a better one.
pub const TASK_NOT_FOUND: &str = "notfound";
/// A not-found suggestion's choice link (its title is the name to search by).
pub const SEARCH: &str = "search";

/// The built-in instructions (what the model goes by); the user may write their own.
pub const NOT_FOUND_CRITERIA: &str = "You help sort a personal library of comics (doujinshi, manga, artist CG sets). \
A gallery's folder name was searched for on gallery sites (E-Hentai and others) and nothing was found. \
Gallery names there follow a convention: (Event) [Circle (Artist)] Title (Parody) [Language] [Translator] [Digital], \
for example: (C105) [Circle Name (Artist Name)] The Title Of The Work (Original) [English] [Some Translators]. \
Write the name this gallery most likely has on such a site, in that convention, so that a search for it finds it. \
Take out what is not part of the work's name: site or uploader watermarks and tags, file-sharing labels, numbers such as (1) or (2) added for copies, \
hashes and ids, dates of downloading, underscores or dots in place of spaces, doubled or broken brackets, and the like. \
Keep the circle, the artist, the title words, the event and the language. Put a circle or artist name where the convention has it when the folder name has it elsewhere. \
The file names, and the cover when shown, can tell the artist, circle or title too; a cover's title may be in Japanese, and you may give the title as written there. \
Keep an edition the folder name shows ([Decensored], [Uncensored], [Colorized]): those are separate galleries on the sites. \
Never add one the name doesn't show: a cover in color is usual, whatever the pages are, so it doesn't make a gallery colorized. \
Do not invent names or words that are nowhere in what you are shown. If the folder name already follows the convention and nothing can be improved, \
or it is too unclear to say, answer an empty name.";
/// How to answer, always added after the instructions (the answer is read by it).
pub const NOT_FOUND_ANSWER: &str = "Answer with JSON only: {\"name\": \"<the name, or empty>\", \"confidence\": <0 to 1, how sure you are this name finds the gallery>, \"reason\": \"<one short sentence>\"}";

/// A gallery none of the lookup's sites found.
#[derive(Clone, Debug, PartialEq)]
pub struct NotFound {
    pub gallery_id: i64,
    pub folder_name: String,
    pub pages: i64,
    /// The sites that found nothing.
    pub sites: Vec<String>,
}

/// Every gallery not found on any site it was searched on (and still without a link).
pub fn not_found(conn: &Connection) -> Result<Vec<NotFound>> {
    let mut st = conn.prepare(
        "SELECT g.id, g.folder_name, g.page_count, group_concat(q.site) FROM lookup_queue q JOIN galleries g ON g.id=q.gallery_id
          WHERE q.state='none' AND g.source_url IS NULL AND g.missing=0
            AND NOT EXISTS (SELECT 1 FROM lookup_queue o WHERE o.gallery_id=q.gallery_id AND o.state IN ('pending', 'review'))
            AND NOT EXISTS (SELECT 1 FROM delete_queue d WHERE d.gallery_id=q.gallery_id)
          GROUP BY g.id ORDER BY g.folder_name COLLATE NOCASE",
    )?;
    let rows = st.query_map([], |r| {
        let sites: String = r.get(3)?;
        Ok(NotFound {
            gallery_id: r.get(0)?,
            folder_name: r.get(1)?,
            pages: r.get(2)?,
            sites: sites.split(',').map(str::to_string).collect(),
        })
    })?;
    Ok(rows.collect::<pandeh_core::rusqlite::Result<_>>()?)
}

pub fn not_found_question(n: &NotFound, files: &[String], cover: bool) -> String {
    let mut q = format!("Folder name: {}\nPages: {}\n", n.folder_name, n.pages);
    if !files.is_empty() {
        q += &format!("First file names: {}\n", files.join(", "));
    }
    let sites: Vec<&str> = n
        .sites
        .iter()
        .map(|s| crate::provider(s).map_or(s.as_str(), |p| p.name()))
        .collect();
    q += &format!("Searched on: {}\n", sites.join(", "));
    if cover {
        q += "The picture is the gallery's cover.\n";
    }
    q
}

pub fn not_found_answer(n: &NotFound, answer: &Value, model: &str, now_ms: i64) -> Suggestion {
    let name: String = answer["name"]
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    // The same name again is no suggestion.
    let same = name.trim().eq_ignore_ascii_case(n.folder_name.trim());
    let choice =
        (!name.is_empty() && !same).then(|| (SEARCH.to_string(), name.chars().take(300).collect()));
    Suggestion {
        gallery_id: n.gallery_id,
        site: n.sites.join(","),
        choice,
        confidence: confidence_of(answer),
        reason: answer["reason"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(300)
            .collect(),
        model: model.to_string(),
        at: now_ms,
        state: "new".into(),
    }
}

/// Not-found suggestions waiting whose gallery is no longer not found (linked, searched
/// again, or waiting for review): no longer offered, kept as `gone`. Returns how many.
pub fn prune_not_found(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        &format!(
            "UPDATE ai_suggestions SET state='{GONE}' WHERE task=?1 AND state='new'
               AND (EXISTS (SELECT 1 FROM galleries g WHERE g.id=ai_suggestions.gallery_id AND (g.source_url IS NOT NULL OR g.missing<>0))
                    OR NOT EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=ai_suggestions.gallery_id AND q.state='none')
                    OR EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=ai_suggestions.gallery_id AND q.state IN ('pending', 'review')))"
        ),
        [TASK_NOT_FOUND],
    )?)
}

/// The name an accepted not-found suggestion gave a gallery to search by, in place of its
/// folder name (the lookup's searches use it while it's there).
pub fn search_name(conn: &Connection, gallery_id: i64) -> Option<String> {
    conn.prepare_cached("SELECT choice_title FROM ai_suggestions WHERE gallery_id=?1 AND task=?2 AND state='accepted' AND choice_url=?3 AND choice_title<>''")
        .and_then(|mut st| st.query_row(params![gallery_id, TASK_NOT_FOUND, SEARCH], |r| r.get(0)).optional())
        .ok()
        .flatten()
}

/// Accept a not-found suggestion: `name` (the model's, or as edited) is kept as the name to
/// search by, and the gallery is searched again on the sites that found nothing. Returns
/// how many searches were queued.
pub fn accept_search(conn: &Connection, gallery_id: i64, name: &str, now_ms: i64) -> Result<usize> {
    conn.execute(
        "UPDATE ai_suggestions SET choice_url=?3, choice_title=?4, state='accepted' WHERE gallery_id=?1 AND task=?2",
        params![gallery_id, TASK_NOT_FOUND, SEARCH, name.trim()],
    )?;
    Ok(conn.execute(
        "UPDATE lookup_queue SET state='pending', remote='', confidence=0, attempts=0, detail='', queued_at=?2, updated_at=?2
          WHERE gallery_id=?1 AND state IN ('none', 'failed')",
        params![gallery_id, now_ms],
    )?)
}

/// What became of the galleries searched again by an accepted name: (searches waiting,
/// to review, matched, still not found).
pub fn search_outcomes(conn: &Connection) -> Result<(i64, i64, i64, i64)> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(st='pending'), 0), COALESCE(SUM(st='review'), 0), COALESCE(SUM(st='done'), 0), COALESCE(SUM(st='none'), 0) FROM (
           SELECT a.gallery_id, CASE WHEN g.source_url IS NOT NULL THEN 'done'
                                     WHEN EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=a.gallery_id AND q.state='pending') THEN 'pending'
                                     WHEN EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=a.gallery_id AND q.state='review') THEN 'review'
                                     ELSE 'none' END AS st
             FROM ai_suggestions a JOIN galleries g ON g.id=a.gallery_id WHERE a.task=?1 AND a.state='accepted')",
        [TASK_NOT_FOUND],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?)
}

// ---- Step 3: Duplicate galleries --------------------------------------------------------

/// The duplicates step's task name. A suggestion is kept under the group's first gallery;
/// its `site` holds the group's galleries ("12,34"), and its choice is ("keep:<id>", that
/// copy's title), or none: not duplicates.
pub const TASK_DUPES: &str = "dupes";

/// The built-in instructions (what the model goes by); the user may write their own.
pub const DUPES_CRITERIA: &str = "You help sort a personal library of comics (doujinshi, manga, artist CG sets). \
A duplicate finder grouped these copies in the library as possibly the same gallery kept twice. Decide whether they are the same release, and if so which one copy to keep. \
The same release: the same work, part, language, translation and edition. Different languages, translations, chapters or volumes, or a compilation and a single part, are NOT duplicates. \
Editions are NOT duplicates either: the original, a decensored edition (censoring removed by someone else), an uncensored edition (released without censoring, usually for another market) \
and a colorized edition (colored by someone else) are separate releases kept side by side; a copy's edition, when its name shows one, is given. \
Go by the names for editions, never the covers: a cover is commonly in color while the pages are black and white, so a colored cover doesn't mean a colorized copy. \
A translation usually has the same cover as the original, so a cover alike says nothing of the language: go by each copy's language when given, and by the pages from inside, whose speech shows it. \
A copy whose language is not stated may well be the Japanese original of a translated copy; keep both unless the inside pages show the same language. \
If they are the same release, keep the best copy: the newest version (a later upload that fixes, completes or updates the gallery), \
then the most complete (all pages, no missing or doubled pages), then the better quality (digital over scanned, larger files at the same page count). \
Facts given: page counts, sizes, file dates (when the copy's files were saved), the site's title and version notes when a copy is linked to a site. \
A copy whose site link is an older version than another copy's is older. When nothing tells versions apart, a later file date usually means a later version. \
The user's ratings, tags and reading progress move to the copy kept, so they don't matter.";
/// How to answer, always added after the instructions (the answer is read by it).
pub const DUPES_ANSWER: &str = "Answer with JSON only: {\"keep\": <the number of the copy to keep, or 0 if they are not duplicates>, \"confidence\": <0 to 1>, \"reason\": \"<one short sentence>\"}";

/// One copy in a duplicate group, as the model is told about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copy {
    pub gallery_id: i64,
    pub folder_name: String,
    pub pages: i64,
    pub size: i64,
    pub archive: bool,
    /// The files' date (ms) and when it was added to the library (ms).
    pub file_date: i64,
    pub added_at: i64,
    pub site_title: String,
    pub site_pages: i64,
    pub linked: bool,
    /// Linked to an older version of a gallery the site has a newer one of.
    pub older_version: bool,
    /// Its language by its tags (None: not stated, or without words).
    pub languages: Option<Vec<String>>,
    /// The site tagged it "already uploaded".
    pub already_uploaded: bool,
}

pub fn copies(conn: &Connection, ids: &[i64]) -> Result<Vec<Copy>> {
    let mut out = Vec::new();
    for &id in ids {
        let c = conn.query_row(
            "SELECT folder_name, page_count, size_bytes, kind<>0, mtime / 1000000, added_at, COALESCE(site_title, ''), COALESCE(site_pages, 0), source_url IS NOT NULL,
                    COALESCE((SELECT c.gid<>c.current_gid FROM gallery_chain c WHERE c.gallery_id=galleries.id AND c.current_gid>0), 0)
               FROM galleries WHERE id=?1",
            [id],
            |r| {
                Ok(Copy {
                    gallery_id: id,
                    folder_name: r.get(0)?,
                    pages: r.get(1)?,
                    size: r.get(2)?,
                    archive: r.get(3)?,
                    file_date: r.get(4)?,
                    added_at: r.get(5)?,
                    site_title: r.get(6)?,
                    site_pages: r.get(7)?,
                    linked: r.get(8)?,
                    older_version: r.get(9)?,
                    languages: None,
                    already_uploaded: false,
                })
            },
        );
        match c {
            Ok(mut c) => {
                c.languages = pandeh_core::dupes::language_of(conn, id)?;
                c.already_uploaded = pandeh_core::dupes::already_uploaded(conn, id)?;
                out.push(c);
            }
            Err(pandeh_core::rusqlite::Error::QueryReturnedNoRows) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(out)
}

/// A date (ms since 1970) as YYYY-MM-DD.
pub fn ymd(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}")
}

/// `pair`: what the site's version history says of two copies, when it says anything
/// ("copy 2 is the newer version").
/// The question for a duplicate group. With `covers` pictures, the copies' covers come
/// first, then `inside` pages from inside them, each in the copies' order.
pub fn dupes_question(
    copies: &[Copy],
    exact: bool,
    reasons: &[String],
    pair: Option<&str>,
    covers: usize,
    inside: usize,
    prefer: &pandeh_core::dupes::Prefer,
) -> String {
    let mut q = format!(
        "The duplicate finder grouped {} copies{}{}.\n\n",
        copies.len(),
        if exact {
            ", with every file the same name and size: their covers and pages are the same pictures, checked by the program, so they are the same release and only which one to keep is left"
        } else {
            ""
        },
        if reasons.is_empty() {
            String::new()
        } else {
            format!(" ({})", reasons.join(", "))
        }
    );
    for (i, c) in copies.iter().enumerate() {
        q += &format!(
            "{}. folder name: {} | pages: {} | size: {:.1} MB | {} | files dated {} | added {}",
            i + 1,
            c.folder_name,
            c.pages,
            c.size as f64 / 1_048_576.0,
            if c.archive { "archive" } else { "folder" },
            ymd(c.file_date),
            ymd(c.added_at)
        );
        if c.linked {
            q += " | linked to the site";
            if !c.site_title.is_empty() {
                q += &format!(" as: {}", c.site_title);
            }
            if c.site_pages > 0 {
                q += &format!(" ({} pages there)", c.site_pages);
            }
            if c.older_version {
                q += " | the site has a newer version of it";
            }
            if c.already_uploaded {
                q += " | the site tagged it already uploaded (it had this gallery before)";
            }
        } else {
            q += " | not linked to a site";
        }
        let e = copy_editions(c);
        q += &format!(
            " | edition: {}",
            if e.is_empty() {
                "the original, by its name".to_string()
            } else {
                e.join(", ")
            }
        );
        q += &match &c.languages {
            Some(l) => format!(" | language: {}", l.join(", ")),
            None => " | language: not stated".to_string(),
        };
        q += "\n";
    }
    if let Some(p) = pair {
        q += &format!("\nThe site's version history: {p}.\n");
    }
    let rules = prefer.describe();
    if !rules.is_empty() {
        q += &format!(
            "\nThe user's rules for which copy to keep, in order: {rules}. Copies of one work that differ only in what these rules decide (another language, another edition) count as duplicates here: keep the copy the rules choose.\n"
        );
        if let Some((best, why)) = preferred_copy(copies, prefer) {
            let n = copies
                .iter()
                .position(|c| c.gallery_id == best)
                .map_or(0, |i| i + 1);
            q += &format!("By those rules, copy {n} is the one to keep ({why}), if these are copies of one work.\n");
        }
    }
    if covers > 0 {
        q += &format!(
            "\nThe first {covers} pictures are the covers of copies 1 to {covers}, in order.\n"
        );
    }
    if inside > 0 {
        q += &format!("Then a page from inside copies 1 to {inside}, in order: read their speech to tell the languages apart.\n");
    }
    q
}

/// The copy the user's rules choose (pandeh_core::dupes::preferred), and why.
fn preferred_copy(copies: &[Copy], prefer: &pandeh_core::dupes::Prefer) -> Option<(i64, String)> {
    let facts: Vec<pandeh_core::dupes::CopyFacts> = copies
        .iter()
        .map(|c| pandeh_core::dupes::CopyFacts {
            id: c.gallery_id,
            languages: c.languages.clone(),
            editions: copy_editions(c),
            already_uploaded: c.already_uploaded,
            pages: c.pages,
            size: c.size,
        })
        .collect();
    pandeh_core::dupes::preferred(&facts, prefer)
}

fn copy_editions(c: &Copy) -> Vec<&'static str> {
    editions_in(&format!("{} {}", c.folder_name, c.site_title))
}

/// Copies whose languages can't be told the same: stated differently, or stated for one and
/// not the other (a raw Japanese copy is seldom tagged; its translation shares the cover).
fn languages_unsure(a: &Copy, b: &Copy) -> Option<String> {
    let say = |c: &Copy| {
        c.languages
            .as_ref()
            .map_or("not stated".to_string(), |l| l.join(", "))
    };
    (a.languages != b.languages).then(|| {
        format!(
            "Language differs or isn't stated: the copy kept is {}, another {}.",
            say(a),
            say(b)
        )
    })
}

pub fn dupes_answer(
    copies: &[Copy],
    exact: bool,
    answer: &Value,
    model: &str,
    now_ms: i64,
    editions_apart: bool,
    prefer: &pandeh_core::dupes::Prefer,
) -> Suggestion {
    let n = answer["keep"]
        .as_i64()
        .or_else(|| answer["keep"].as_str().and_then(|s| s.trim().parse().ok()))
        .unwrap_or(0);
    let keep = (n >= 1 && n as usize <= copies.len()).then(|| &copies[(n - 1) as usize]);
    // Keeping one of copies of different editions (by their names) is never sure.
    let mut confidence = confidence_of(answer);
    let mut reason: String = answer["reason"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(300)
        .collect();
    if let Some(k) = keep {
        if let Some(o) = copies.iter().find(|c| copy_editions(c) != copy_editions(k)) {
            // Unless the user's rules choose between those editions.
            if editions_apart && !prefer.editions_may_differ(&copy_editions(k), &copy_editions(o)) {
                confidence = confidence.min(EDITION_CAP);
            }
            reason = format!(
                "{} {reason}",
                edition_note(
                    &copy_editions(k),
                    &copy_editions(o),
                    "the copy kept",
                    "another"
                )
            );
        }
        // The same files are one release whatever the tags say; look-alikes of languages
        // not known to be the same are never sure.
        // (Unless the user keeps one language over the others and this copy is in it.)
        let kept_language = !prefer.language.is_empty()
            && k.languages
                .as_ref()
                .is_some_and(|l| l.contains(&prefer.language));
        if !exact && !kept_language {
            if let Some(note) = copies.iter().find_map(|c| languages_unsure(k, c)) {
                confidence = confidence.min(EDITION_CAP);
                reason = format!("{note} {reason}");
            }
        }
        // Another copy than the user's rules choose: never sure.
        if let Some((best, why)) = preferred_copy(copies, prefer)
            .filter(|(b, _)| *b != k.gallery_id && !prefer.describe().is_empty())
        {
            let n = copies
                .iter()
                .position(|c| c.gallery_id == best)
                .map_or(0, |i| i + 1);
            confidence = confidence.min(EDITION_CAP);
            reason = format!("Your rules keep copy {n} ({why}). {reason}");
        }
    } else if exact {
        // Not duplicates, of copies with the same files: the model misread something.
        confidence = confidence.min(EDITION_CAP);
        reason = format!("Every file is the same, yet the model says not duplicates. {reason}");
    }
    let mut ids: Vec<i64> = copies.iter().map(|c| c.gallery_id).collect();
    ids.sort_unstable();
    Suggestion {
        gallery_id: ids[0],
        site: ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","),
        choice: keep.map(|c| (format!("keep:{}", c.gallery_id), c.folder_name.clone())),
        confidence,
        reason,
        model: model.to_string(),
        at: now_ms,
        state: "new".into(),
    }
}

/// A duplicates suggestion's group, and the copy it would keep.
pub fn dupes_group(s: &Suggestion) -> (Vec<i64>, Option<i64>) {
    let ids = s
        .site
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    let keep = s
        .choice
        .as_ref()
        .and_then(|(u, _)| u.strip_prefix("keep:"))
        .and_then(|x| x.parse().ok());
    (ids, keep)
}

/// Suggestions waiting whose duplicate group is gone (decided in the Dupe Checker, or the
/// copies changed): no longer offered, kept as `gone`. `groups`: the groups found now.
pub fn prune_dupes(conn: &Connection, groups: &[Vec<i64>]) -> Result<usize> {
    let now: std::collections::HashSet<String> = groups
        .iter()
        .map(|g| {
            let mut g = g.clone();
            g.sort_unstable();
            g.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
        })
        .collect();
    let stale: Vec<i64> = suggestions(conn, TASK_DUPES)?
        .into_iter()
        .filter(|s| s.state == "new" && !now.contains(&s.site))
        .map(|s| s.gallery_id)
        .collect();
    for g in &stale {
        set_state(conn, *g, TASK_DUPES, GONE)?;
    }
    Ok(stale.len())
}

/// A confidence as models give it: 0.85, "85%", or 85.
fn confidence_of(answer: &Value) -> f64 {
    let c = answer["confidence"]
        .as_f64()
        .or_else(|| {
            answer["confidence"]
                .as_str()
                .and_then(|s| s.trim().trim_end_matches('%').parse().ok())
        })
        .unwrap_or(0.0);
    if c > 1.0 { c / 100.0 } else { c }.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_json_in_answers() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            json_in("```json\n{\"choice\": 2}\n```").unwrap()["choice"],
            2
        );
        assert_eq!(
            json_in("Sure: {\"choice\": 0, \"reason\": \"no\"} done").unwrap()["choice"],
            0
        );
        assert!(json_in("no idea").is_none());
        assert_eq!(
            editions_in("[Circle] Title (Original) [English] [Decensored]"),
            vec!["decensored"]
        );
        assert_eq!(
            editions_in("[Circle] Title [Colorized] [Uncensored]"),
            vec!["colorized", "uncensored"]
        );
        assert_eq!(
            editions_in("[Circle] Title [中国翻訳] [無修正]"),
            vec!["uncensored"]
        );
        assert!(editions_in("[Circle] Title [English] [Digital] full color").is_empty());
        assert!(
            editions_in("[Circle] Recolored Dreams").is_empty(),
            "only whole words"
        );
        assert_eq!(
            (ymd(0), ymd(1_766_016_000_000), ymd(951_782_400_000)),
            (
                "1970-01-01".into(),
                "2025-12-18".into(),
                "2000-02-29".into()
            )
        );
        assert_eq!(
            json_in("<think>maybe {\"choice\": 1} or not</think>\n{\"choice\": 3}").unwrap()
                ["choice"],
            3
        );
        let local = |u: &str| {
            Endpoint {
                url: u.into(),
                ..Default::default()
            }
            .local()
        };
        assert!(
            local("http://127.0.0.1:11434/v1")
                && local("http://localhost:1234/v1")
                && local("http://[::1]:8080/v1")
        );
        assert!(!local("https://api.example.invalid/v1") && !local("http://192.0.2.10:11434/v1"));
    }
}
