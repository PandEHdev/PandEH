//! Page loading for the reader: raw read-ahead from the share, decoding on
//! worker threads, and two byte-budgeted LRU caches (compressed and decoded).
//!
//! The reader declares what it wants with [`PageLoader::set_plan`]: an
//! ordered list of pages to decode (current, next few, previous) and a longer
//! list of pages whose compressed bytes should be read ahead. Each new plan
//! replaces the old one, so work for pages the reader has left is never
//! started: fast flipping cannot back the queue up.

use crate::decode::{self, Rgba};
use crate::io::PageSource;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};

/// (gallery id, page index).
pub type PageKey = (i64, i64);

/// How a page is scaled for display. The choices mirror IrfanView's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    /// 1:1 pixels.
    Original,
    /// Whole page visible; small pages keep their size.
    Screen,
    /// Whole page visible; small pages are enlarged to fill the view.
    ScreenAll,
    /// Fill the view exactly, ignoring the aspect ratio.
    Stretch,
    Width,
    Height,
    /// The page's smaller side fills the view; the other overflows and scrolls.
    SmallSide,
}

impl Fit {
    pub const ALL: [Fit; 7] = [
        Fit::Original,
        Fit::Screen,
        Fit::ScreenAll,
        Fit::Stretch,
        Fit::Width,
        Fit::Height,
        Fit::SmallSide,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Fit::Original => "Original size",
            Fit::Screen => "Fit to screen: large pages only",
            Fit::ScreenAll => "Fit to screen: all pages",
            Fit::Stretch => "Stretch to screen",
            Fit::Width => "Fit width",
            Fit::Height => "Fit height",
            Fit::SmallSide => "Fit small side",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Fit::Original => "original",
            Fit::Screen => "screen",
            Fit::ScreenAll => "screen-all",
            Fit::Stretch => "stretch",
            Fit::Width => "width",
            Fit::Height => "height",
            Fit::SmallSide => "small-side",
        }
    }

    pub fn from_id(s: &str) -> Fit {
        Fit::ALL
            .into_iter()
            .find(|f| f.id() == s)
            .unwrap_or(Fit::ScreenAll)
    }
}

/// The size a `w` x `h` page is shown at in a `view` under `fit`.
pub fn fit_size(w: u32, h: u32, view: (u32, u32), fit: Fit) -> (u32, u32) {
    let (vw, vh) = (view.0.max(1) as f64, view.1.max(1) as f64);
    let (sx, sy) = (vw / w.max(1) as f64, vh / h.max(1) as f64);
    let s = match fit {
        Fit::Original => 1.0,
        Fit::Screen => sx.min(sy).min(1.0),
        Fit::ScreenAll => sx.min(sy),
        Fit::Stretch => return (view.0.max(1), view.1.max(1)),
        Fit::Width => sx,
        Fit::Height => sy,
        Fit::SmallSide => sx.max(sy),
    };
    (
        ((w as f64 * s).round() as u32).max(1),
        ((h as f64 * s).round() as u32).max(1),
    )
}

/// `fit_size`, keeping in mind what of the window the reader's bars and strip take
/// (`chrome`, in pixels of height): fitted to the width, a page that would fit the whole
/// window but runs under those is fitted into the room left instead, so nothing turned on
/// hides part of it. Taller pages still run past the bottom, to scroll, as fit width does.
pub fn fit_size_in(w: u32, h: u32, view: (u32, u32), fit: Fit, chrome: u32) -> (u32, u32) {
    let (fw, fh) = fit_size(w, h, view, fit);
    if fit == Fit::Width && fh > view.1 && fh <= view.1.saturating_add(chrome) {
        return fit_size(w, h, view, Fit::ScreenAll);
    }
    (fw, fh)
}

/// Largest texture side and pixel count a fitted page is decoded to. A very
/// tall strip fitted to the width is decoded smaller and stretched by the GPU.
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 48_000_000;

fn decode_size(w: u32, h: u32) -> (u32, u32) {
    let mut s = 1.0f64;
    s = s
        .min(MAX_SIDE as f64 / w as f64)
        .min(MAX_SIDE as f64 / h as f64);
    s = s.min((MAX_PIXELS as f64 / (w as f64 * h as f64)).sqrt());
    if s >= 1.0 {
        (w, h)
    } else {
        (
            ((w as f64 * s) as u32).max(1),
            ((h as f64 * s) as u32).max(1),
        )
    }
}

/// Which rendition of a page: scaled for a view, or full resolution (zooming in).
/// `scaled`: big JPEG and WebP pages are decoded at about the size they are shown (never
/// when the page is enlarged; zooming in asks for `Full`, which is always the whole decode).
/// It is part of the key, so switching it makes the pages decode again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    /// `chrome`: the window's height the reader's bars take (fit_size_in).
    Fitted {
        view: (u32, u32),
        fit: Fit,
        filter: decode::Filter,
        upscaler: crate::upscale::Upscaler,
        scaled: bool,
        chrome: u32,
    },
    Full,
}

pub type DecodeKey = (PageKey, Variant);

pub struct Page {
    /// The image (the first frame of an animation).
    pub img: Rgba,
    /// Dimensions of the source image.
    pub orig: (u32, u32),
    /// All frames and their delays, for animated GIF/WebP.
    pub anim: Option<decode::Animation>,
    /// Only part of the image could be recovered from a damaged file.
    pub damaged: bool,
    /// What the file really is, whatever its extension says.
    pub format: Option<crate::formats::Format>,
}

impl Page {
    fn bytes(&self) -> usize {
        self.img.bytes()
            + self
                .anim
                .as_ref()
                .map_or(0, |a| a.frames.iter().map(Rgba::bytes).sum())
    }
}

/// Whether a `w` x `h` page is shown bigger than it is in `view` under `fit`
/// (the only case a neural upscaler is used for).
pub fn enlarged(w: u32, h: u32, view: (u32, u32), fit: Fit, chrome: u32) -> bool {
    let (fw, fh) = fit_size_in(w, h, view, fit, chrome);
    let (fw, fh) = decode_size(fw, fh);
    fw > w || fh > h
}

/// Shrink `img` to what `variant` shows. `orig` is the source's real size, which `img` may
/// be smaller than when it was decoded at a reduced size.
fn scale(
    mut img: Rgba,
    orig: (u32, u32),
    variant: Variant,
    source_hash: &str,
) -> anyhow::Result<Rgba> {
    match variant {
        Variant::Full => Ok(img),
        Variant::Fitted {
            view,
            fit,
            filter,
            upscaler,
            chrome,
            ..
        } => {
            let (w, h) = fit_size_in(orig.0, orig.1, view, fit, chrome);
            let (w, h) = decode_size(w, h);
            // A neural upscaler only helps when the page is being enlarged. If it is
            // missing or fails, the page is still shown, enlarged by the chosen filter.
            if upscaler != crate::upscale::Upscaler::None
                && !source_hash.is_empty()
                && enlarged(orig.0, orig.1, view, fit, chrome)
            {
                match crate::upscale::run(upscaler, source_hash, &img) {
                    Ok(big) => img = big,
                    Err(e) => crate::log::warn(
                        "upscale",
                        format!(
                            "{}: {e:#}; the page is enlarged by the scaling filter instead",
                            upscaler.label()
                        ),
                    ),
                }
            }
            decode::resize_with(img, w, h, filter)
        }
    }
}

fn decode_page(bytes: &[u8], variant: Variant) -> anyhow::Result<Page> {
    if let Ok(Some(mut anim)) = decode::decode_animation(bytes) {
        let orig = (anim.frames[0].w, anim.frames[0].h);
        anim.frames = anim
            .frames
            .into_iter()
            .map(|f| scale(f, orig, variant, ""))
            .collect::<anyhow::Result<_>>()?;
        return Ok(Page {
            img: anim.frames[0].clone(),
            orig,
            anim: Some(anim),
            damaged: false,
            format: crate::formats::sniff(bytes),
        });
    }
    if let Some((img, orig, format)) = decode_reduced(bytes, variant) {
        return Ok(Page {
            img: scale(img, orig, variant, "")?,
            orig,
            anim: None,
            damaged: false,
            format: Some(format),
        });
    }
    let d = crate::formats::decode(bytes)?;
    let orig = (d.img.w, d.img.h);
    let hash = blake3::hash(bytes).to_hex();
    Ok(Page {
        img: scale(d.img, orig, variant, &hash.as_str()[..32])?,
        orig,
        anim: None,
        damaged: d.damaged,
        format: Some(d.format),
    })
}

/// A big still JPEG or WebP decoded at about the size `variant` shows it, with its real
/// size and format. `None` (decode in full) unless the option is on, the page is shown
/// smaller than it is, and the reduced decode works.
fn decode_reduced(
    bytes: &[u8],
    variant: Variant,
) -> Option<(Rgba, (u32, u32), crate::formats::Format)> {
    let Variant::Fitted {
        view,
        fit,
        scaled: true,
        chrome,
        ..
    } = variant
    else {
        return None;
    };
    let orig = crate::formats::scalable_size(bytes)?;
    if enlarged(orig.0, orig.1, view, fit, chrome) {
        return None;
    }
    let (w, h) = fit_size_in(orig.0, orig.1, view, fit, chrome);
    let target = decode_size(w, h);
    let s = crate::formats::decode_scaled(bytes, orig, target)?;
    Some((s.img, s.orig, crate::formats::sniff(bytes)?))
}

/// When a page was read and decoded, for the reader benchmark's breakdown.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    /// Reading the file (start, end); `None` if the bytes were already held.
    pub read: Option<(std::time::Instant, std::time::Instant)>,
    /// The latest decode and scaling (start, end).
    pub decode: Option<(std::time::Instant, std::time::Instant)>,
    pub bytes: usize,
    /// The picture's own size, and its format.
    pub dims: (u32, u32),
    pub format: Option<crate::formats::Format>,
}

#[derive(Clone)]
pub struct Want {
    pub key: PageKey,
    pub source: Arc<PageSource>,
}

/// Least-recently-used map with a byte budget.
struct Lru<K, V> {
    map: HashMap<K, (V, usize, u64)>,
    bytes: usize,
    budget: usize,
    clock: u64,
}

impl<K: std::hash::Hash + Eq + Clone, V: Clone> Lru<K, V> {
    fn new(budget: usize) -> Self {
        Lru {
            map: HashMap::new(),
            bytes: 0,
            budget,
            clock: 0,
        }
    }

    fn get(&mut self, k: &K) -> Option<V> {
        self.clock += 1;
        let clock = self.clock;
        self.map.get_mut(k).map(|e| {
            e.2 = clock;
            e.0.clone()
        })
    }

    fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    /// Drop every entry `drop` says to.
    fn remove_where(&mut self, drop: impl Fn(&K) -> bool) {
        let bytes = &mut self.bytes;
        self.map.retain(|k, e| {
            let gone = drop(k);
            if gone {
                *bytes -= e.1;
            }
            !gone
        });
    }

    /// Take out every entry `take` says to.
    fn take_where(&mut self, take: impl Fn(&K) -> bool) -> Vec<V> {
        let keys: Vec<K> = self.map.keys().filter(|k| take(k)).cloned().collect();
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            if let Some((v, bytes, _)) = self.map.remove(&k) {
                self.bytes -= bytes;
                out.push(v);
            }
        }
        out
    }

    /// Insert, evicting the least recently used entries not in `keep`.
    fn insert(&mut self, k: K, v: V, bytes: usize, keep: impl Fn(&K) -> bool) {
        self.clock += 1;
        if let Some(old) = self.map.insert(k, (v, bytes, self.clock)) {
            self.bytes -= old.1;
        }
        self.bytes += bytes;
        if self.bytes > self.budget {
            let mut order: Vec<(u64, K)> = self
                .map
                .iter()
                .filter(|(k, _)| !keep(k))
                .map(|(k, e)| (e.2, k.clone()))
                .collect();
            order.sort_unstable_by_key(|e| e.0);
            for (_, k) in order {
                if self.bytes <= self.budget {
                    break;
                }
                if let Some(e) = self.map.remove(&k) {
                    self.bytes -= e.1;
                }
            }
        }
    }
}

struct State {
    decode_plan: Vec<(Want, Variant)>,
    raw_plan: Vec<Want>,
    raw: Lru<PageKey, Arc<Vec<u8>>>,
    decoded: Lru<DecodeKey, Arc<Page>>,
    raw_inflight: HashSet<PageKey>,
    decode_inflight: HashSet<DecodeKey>,
    failed: HashMap<PageKey, String>,
    /// Lazily discovered dimensions, drained by the app into the database.
    sizes: Vec<(PageKey, (u32, u32))>,
    /// Problems noticed while decoding: (page, kind, detail). Drained into the Problems list.
    problems: Vec<(PageKey, &'static str, String)>,
    /// Read and decode times of recent pages (cleared when it grows large).
    timings: HashMap<PageKey, Timing>,
    reads_running: usize,
    shutdown: bool,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
    notify: Box<dyn Fn() + Send + Sync>,
    max_reads: usize,
}

pub struct PageLoader {
    shared: Arc<Shared>,
}

enum Task {
    Read(Want),
    Decode(Want, Variant, Arc<Vec<u8>>),
}

impl PageLoader {
    /// `decoded_budget` and `raw_budget` are in bytes. `notify` is called from
    /// worker threads whenever a page finishes (to request a repaint).
    pub fn new(
        threads: usize,
        decoded_budget: usize,
        raw_budget: usize,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                decode_plan: Vec::new(),
                raw_plan: Vec::new(),
                raw: Lru::new(raw_budget),
                decoded: Lru::new(decoded_budget),
                raw_inflight: HashSet::new(),
                decode_inflight: HashSet::new(),
                failed: HashMap::new(),
                sizes: Vec::new(),
                problems: Vec::new(),
                timings: HashMap::new(),
                reads_running: 0,
                shutdown: false,
            }),
            cv: Condvar::new(),
            notify: Box::new(notify),
            max_reads: 4,
        });
        for i in 0..threads.max(2) {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name(format!("page-{i}"))
                .spawn(move || worker(shared))
                .expect("spawning page worker");
        }
        PageLoader { shared }
    }

    /// Replace the plan. `decode` is in priority order; `raw` is the read-ahead order.
    pub fn set_plan(&self, decode: Vec<(Want, Variant)>, raw: Vec<Want>) {
        let mut st = self.shared.state.lock().unwrap();
        st.decode_plan = decode;
        st.raw_plan = raw;
        drop(st);
        self.shared.cv.notify_all();
    }

    pub fn get(&self, key: &DecodeKey) -> Option<Arc<Page>> {
        self.shared.state.lock().unwrap().decoded.get(key)
    }

    /// Any decoded rendition of the page (shown stretched while the exact one loads).
    pub fn get_any(&self, page: PageKey) -> Option<Arc<Page>> {
        let mut st = self.shared.state.lock().unwrap();
        let key = st.decoded.map.keys().find(|k| k.0 == page).copied()?;
        st.decoded.get(&key)
    }

    pub fn has_raw(&self, page: &PageKey) -> bool {
        self.shared.state.lock().unwrap().raw.contains(page)
    }

    pub fn error(&self, page: &PageKey) -> Option<String> {
        self.shared.state.lock().unwrap().failed.get(page).cloned()
    }

    /// When the page was last read and decoded.
    pub fn timing(&self, page: &PageKey) -> Option<Timing> {
        self.shared.state.lock().unwrap().timings.get(page).copied()
    }

    pub fn take_sizes(&self) -> Vec<(PageKey, (u32, u32))> {
        std::mem::take(&mut self.shared.state.lock().unwrap().sizes)
    }

    pub fn take_problems(&self) -> Vec<(PageKey, &'static str, String)> {
        std::mem::take(&mut self.shared.state.lock().unwrap().problems)
    }

    /// Forget everything held for these galleries: their files changed, so page
    /// numbers may now mean other files.
    pub fn forget_galleries(&self, ids: &[i64]) {
        let mut st = self.shared.state.lock().unwrap();
        st.raw.remove_where(|k| ids.contains(&k.0));
        st.decoded.remove_where(|k| ids.contains(&k.0 .0));
        st.failed.retain(|k, _| !ids.contains(&k.0));
    }

    /// Let go of every page held that the plan does not name: with the reader closed the plan
    /// is empty, so all of them. They are read again when next wanted.
    pub fn release(&self) {
        let mut st = self.shared.state.lock().unwrap();
        let wanted: HashSet<DecodeKey> = st.decode_plan.iter().map(|(w, v)| (w.key, *v)).collect();
        let pages: HashSet<PageKey> = st
            .decode_plan
            .iter()
            .map(|(w, _)| w.key)
            .chain(st.raw_plan.iter().map(|w| w.key))
            .collect();
        let raw = st.raw.take_where(|k| !pages.contains(k));
        let decoded = st.decoded.take_where(|k| !wanted.contains(k));
        drop(st);
        // Giving back hundreds of megabytes takes a moment: not in the window's time.
        if !raw.is_empty() || !decoded.is_empty() {
            std::thread::spawn(move || drop((raw, decoded)));
        }
    }

    /// Bytes of pages held, as read and decoded.
    pub fn held(&self) -> usize {
        let st = self.shared.state.lock().unwrap();
        st.raw.bytes + st.decoded.bytes
    }

    /// Forget failures so pages are retried (e.g. the share came back).
    pub fn clear_errors(&self) {
        self.shared.state.lock().unwrap().failed.clear();
    }
}

impl Drop for PageLoader {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().shutdown = true;
        self.shared.cv.notify_all();
    }
}

fn next_task(shared: &Shared) -> Option<Task> {
    let mut st = shared.state.lock().unwrap();
    loop {
        if st.shutdown {
            return None;
        }
        let mut task = None;
        // Decoding the pages about to be shown comes first.
        for (want, variant) in &st.decode_plan {
            let dk = (want.key, *variant);
            if st.decoded.contains(&dk)
                || st.decode_inflight.contains(&dk)
                || st.failed.contains_key(&want.key)
            {
                continue;
            }
            if let Some(bytes) = st.raw.map.get(&want.key).map(|e| e.0.clone()) {
                task = Some(Task::Decode(want.clone(), *variant, bytes));
                break;
            }
            if !st.raw_inflight.contains(&want.key) {
                task = Some(Task::Read(want.clone()));
                break;
            }
        }
        // Then read ahead, in page order, a few files at a time.
        if task.is_none() && st.reads_running < shared.max_reads {
            task = st
                .raw_plan
                .iter()
                .find(|w| {
                    !st.raw.contains(&w.key)
                        && !st.raw_inflight.contains(&w.key)
                        && !st.failed.contains_key(&w.key)
                })
                .map(|w| Task::Read(w.clone()));
        }
        match task {
            Some(Task::Read(w)) => {
                st.raw_inflight.insert(w.key);
                st.reads_running += 1;
                return Some(Task::Read(w));
            }
            Some(Task::Decode(w, v, b)) => {
                st.decode_inflight.insert((w.key, v));
                st.raw.get(&w.key);
                return Some(Task::Decode(w, v, b));
            }
            None => st = shared.cv.wait(st).unwrap(),
        }
    }
}

fn worker(shared: Arc<Shared>) {
    while let Some(task) = next_task(&shared) {
        match task {
            Task::Read(want) => {
                let _on = crate::log::on_gallery(want.key.0);
                let start = std::time::Instant::now();
                let result = crate::io::read_page(&want.source);
                let end = std::time::Instant::now();
                let mut st = shared.state.lock().unwrap();
                st.raw_inflight.remove(&want.key);
                st.reads_running -= 1;
                match result {
                    Ok(bytes) => {
                        if st.timings.len() > 4096 {
                            st.timings.clear();
                        }
                        st.timings.insert(
                            want.key,
                            Timing {
                                read: Some((start, end)),
                                bytes: bytes.len(),
                                ..Default::default()
                            },
                        );
                        let planned: HashSet<PageKey> =
                            st.decode_plan.iter().map(|(w, _)| w.key).collect();
                        let n = bytes.len();
                        st.raw
                            .insert(want.key, Arc::new(bytes), n, |k| planned.contains(k));
                    }
                    Err(e) => {
                        st.failed.insert(want.key, format!("{e:#}"));
                    }
                }
                drop(st);
                shared.cv.notify_all();
                (shared.notify)();
            }
            Task::Decode(want, variant, bytes) => {
                let _on = crate::log::on_gallery(want.key.0);
                let start = std::time::Instant::now();
                let result = decode_page(&bytes, variant);
                let end = std::time::Instant::now();
                let mut st = shared.state.lock().unwrap();
                let dk = (want.key, variant);
                st.decode_inflight.remove(&dk);
                match result {
                    Ok(page) => {
                        let t = st.timings.entry(want.key).or_default();
                        t.decode = Some((start, end));
                        t.bytes = bytes.len();
                        t.dims = page.orig;
                        t.format = page.format;
                        if page.damaged {
                            st.problems.push((
                                want.key,
                                "damaged",
                                "only part of the image could be read".into(),
                            ));
                        }
                        if let Some(f) = page
                            .format
                            .filter(|f| crate::formats::wrong_extension(&want.source.name, *f))
                        {
                            st.problems.push((
                                want.key,
                                "wrong_extension",
                                f.extensions()[0].to_string(),
                            ));
                        }
                        st.sizes.push((want.key, page.orig));
                        let planned: HashSet<DecodeKey> =
                            st.decode_plan.iter().map(|(w, v)| (w.key, *v)).collect();
                        let n = page.bytes();
                        st.decoded
                            .insert(dk, Arc::new(page), n, |k| planned.contains(k));
                    }
                    Err(e) => {
                        st.problems.push((want.key, "unreadable", format!("{e:#}")));
                        st.failed.insert(want.key, format!("{e:#}"));
                    }
                }
                drop(st);
                shared.cv.notify_all();
                (shared.notify)();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_sizes() {
        assert_eq!(fit_size(1600, 2400, (800, 600), Fit::Screen), (400, 600));
        // Small pages: "large only" leaves them, "all pages" enlarges them, stretch ignores the shape.
        assert_eq!(fit_size(100, 200, (800, 600), Fit::ScreenAll), (300, 600));
        assert_eq!(fit_size(100, 200, (800, 600), Fit::Stretch), (800, 600));
        assert_eq!(fit_size(100, 200, (800, 600), Fit::SmallSide), (800, 1600));
        assert_eq!(fit_size(100, 200, (800, 600), Fit::Width), (800, 1600));
        assert_eq!(decode_size(1600, 80_000), (163, 8192));
        assert_eq!(fit_size(1600, 2400, (800, 600), Fit::Width), (800, 1200));
        assert_eq!(fit_size(1600, 2400, (800, 600), Fit::Height), (400, 600));
        assert_eq!(
            fit_size(1600, 2400, (800, 600), Fit::Original),
            (1600, 2400)
        );
        // Small images are not enlarged by the decoder.
        assert_eq!(fit_size(100, 100, (800, 600), Fit::Screen), (100, 100));
        // Fit width with bars taking 100 of a 1600x2560 window: a 10:16 page fits the window,
        // so it fits in what the bars leave; a longer page still runs past the bottom.
        assert_eq!(
            fit_size_in(1600, 2560, (1600, 2460), Fit::Width, 100),
            (1538, 2460)
        );
        assert_eq!(
            fit_size_in(1600, 4000, (1600, 2460), Fit::Width, 100),
            (1600, 4000)
        );
        assert_eq!(
            fit_size_in(1600, 2560, (1600, 2460), Fit::Width, 0),
            (1600, 2560)
        );
        assert_eq!(
            fit_size_in(1600, 2560, (1600, 2460), Fit::Screen, 100),
            fit_size(1600, 2560, (1600, 2460), Fit::Screen)
        );
    }

    #[test]
    fn lru_evicts_oldest_but_keeps_protected() {
        let mut lru: Lru<u32, u32> = Lru::new(30);
        lru.insert(1, 1, 10, |_| false);
        lru.insert(2, 2, 10, |_| false);
        lru.insert(3, 3, 10, |_| false);
        lru.get(&1);
        lru.insert(4, 4, 10, |_| false);
        assert!(lru.contains(&1) && !lru.contains(&2) && lru.contains(&3) && lru.contains(&4));
        lru.insert(5, 5, 10, |k| *k == 3);
        assert!(lru.contains(&3) && !lru.contains(&1));
    }

    #[test]
    fn forgetting_a_gallery_frees_its_pages_only() {
        let mut lru: Lru<PageKey, u32> = Lru::new(100);
        lru.insert((1, 0), 0, 10, |_| false);
        lru.insert((1, 1), 1, 10, |_| false);
        lru.insert((2, 0), 2, 10, |_| false);
        lru.remove_where(|k| k.0 == 1);
        assert!(!lru.contains(&(1, 0)) && !lru.contains(&(1, 1)) && lru.contains(&(2, 0)));
        assert_eq!(lru.bytes, 10);
    }

    #[test]
    fn releasing_keeps_only_the_pages_planned() {
        let want = |gid: i64, page: i64| Want {
            key: (gid, page),
            source: Arc::new(PageSource {
                gallery: "nowhere".into(),
                archive: false,
                name: "1.png".into(),
                cache_key: None,
            }),
        };
        let loader = PageLoader::new(2, 1000, 1000, || {});
        {
            let mut st = loader.shared.state.lock().unwrap();
            for page in 0..3 {
                st.raw
                    .insert((1, page), Arc::new(vec![0; 10]), 10, |_| false);
            }
        }
        assert_eq!(loader.held(), 30);
        // The reader open and reading ahead: what it asks for stays.
        loader.set_plan(Vec::new(), vec![want(1, 1)]);
        loader.release();
        assert_eq!(loader.held(), 10);
        assert!(loader.has_raw(&(1, 1)) && !loader.has_raw(&(1, 0)));
        // Closed: nothing does.
        loader.set_plan(Vec::new(), Vec::new());
        loader.release();
        assert_eq!(loader.held(), 0);
    }

    #[test]
    fn removing_a_gallerys_cache_files_leaves_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        let shard = tmp.path().join("ab");
        std::fs::create_dir_all(&shard).unwrap();
        for name in ["abc1-0-x.webp", "abc1-1-y.webp", "abc12-0-z.webp"] {
            std::fs::write(shard.join(name), b"1234").unwrap();
        }
        assert_eq!(crate::thumbs::remove_gallery_files(tmp.path(), "abc1"), 8);
        assert!(shard.join("abc12-0-z.webp").exists());
    }
}

#[cfg(test)]
mod scaled_tests {
    use super::*;
    use std::sync::OnceLock;

    /// A photo-like picture: gradients with noise and some stripes.
    fn picture(w: u32, h: u32) -> decode::Rgba {
        let mut data = Vec::with_capacity(w as usize * h as usize * 4);
        let mut r = fastrand::Rng::with_seed(7);
        for y in 0..h {
            for x in 0..w {
                let n = r.u8(..24) as u32;
                let stripe = if (x / 37 + y / 53) % 2 == 0 { 30 } else { 0 };
                data.extend_from_slice(&[
                    ((x * 200 / w) + n) as u8,
                    ((y * 200 / h) + n + stripe) as u8,
                    (90 + n + stripe) as u8,
                    255,
                ]);
            }
        }
        decode::Rgba { w, h, data }
    }

    pub fn jpeg(img: &decode::Rgba, quality: u8) -> Vec<u8> {
        let rgb: Vec<u8> = img
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .encode(&rgb, img.w, img.h, image::ExtendedColorType::Rgb8)
            .unwrap();
        out
    }

    fn big() -> &'static (Vec<u8>, Vec<u8>) {
        static B: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
        B.get_or_init(|| {
            let img = picture(3000, 4200);
            (jpeg(&img, 90), decode::encode_webp(&img, 85.0))
        })
    }

    fn variant(view: (u32, u32), scaled: bool) -> Variant {
        Variant::Fitted {
            view,
            fit: Fit::ScreenAll,
            filter: decode::Filter::Lanczos,
            upscaler: crate::upscale::Upscaler::None,
            scaled,
            chrome: 0,
        }
    }

    #[test]
    fn scaled_pages_have_the_fitted_size_and_the_real_orig() {
        let (j, w) = big();
        let view = (1000, 1400);
        for (name, bytes) in [("jpeg", j), ("webp", w)] {
            let (img, orig, _) = decode_reduced(bytes, variant(view, true))
                .unwrap_or_else(|| panic!("{name}: not reduced"));
            assert_eq!(orig, (3000, 4200), "{name}");
            assert!(
                img.w >= 1000 && img.h >= 1400 && img.w < 3000,
                "{name}: {}x{}",
                img.w,
                img.h
            );
            let page = decode_page(bytes, variant(view, true)).unwrap();
            assert_eq!(
                (page.img.w, page.img.h, page.orig, page.damaged),
                (1000, 1400, (3000, 4200), false),
                "{name}"
            );
            // Close to what the full decode gives (mean absolute difference per channel).
            let full = decode_page(bytes, variant(view, false)).unwrap();
            assert_eq!(
                (full.img.w, full.img.h, full.orig),
                (1000, 1400, (3000, 4200))
            );
            let diff: u64 = page
                .img
                .data
                .iter()
                .zip(&full.img.data)
                .map(|(a, b)| a.abs_diff(*b) as u64)
                .sum();
            assert!(
                diff as f64 / page.img.data.len() as f64 <= 3.0,
                "{name}: {}",
                diff as f64 / page.img.data.len() as f64
            );
        }
    }

    #[test]
    fn option_off_decodes_exactly_as_before() {
        let (j, w) = big();
        for bytes in [j, w] {
            let d = crate::formats::decode(bytes).unwrap();
            let orig = (d.img.w, d.img.h);
            let old = scale(d.img, orig, variant((1000, 1400), false), "").unwrap();
            let page = decode_page(bytes, variant((1000, 1400), false)).unwrap();
            assert!(page.img.data == old.data);
        }
    }

    #[test]
    fn enlarged_and_unreducible_pages_are_decoded_in_full() {
        // Shown bigger than it is: never reduced (this is where the upscaler works).
        let small = picture(600, 800);
        for bytes in [jpeg(&small, 90), decode::encode_webp(&small, 85.0)] {
            assert!(decode_reduced(&bytes, variant((1800, 2400), true)).is_none());
            let page = decode_page(&bytes, variant((1800, 2400), true)).unwrap();
            assert_eq!(
                (page.img.w, page.img.h, page.orig),
                (1800, 2400, (600, 800))
            );
        }
        // Shown only slightly smaller: JPEG cannot reduce by 1/2, so it is a plain decode.
        let (j, _) = big();
        assert!(decode_reduced(j, variant((2500, 3500), true)).is_none());
        // Zooming in asks for the full rendition, which is never reduced.
        let page = decode_page(j, Variant::Full).unwrap();
        assert_eq!((page.img.w, page.img.h), (3000, 4200));
    }

    #[test]
    fn a_cut_off_jpeg_still_opens_damaged() {
        let (j, _) = big();
        let cut = &j[..j.len() * 6 / 10];
        assert!(decode_reduced(cut, variant((1000, 1400), true)).is_none());
        let page = decode_page(cut, variant((1000, 1400), true)).unwrap();
        assert!(page.damaged);
        assert_eq!(
            (page.img.w, page.img.h, page.orig),
            (1000, 1400, (3000, 4200))
        );
    }

    /// Timing: `cargo test --release -p pandeh-core scaled_timing -- --nocapture --ignored`
    #[test]
    #[ignore]
    fn scaled_timing() {
        fn median(mut v: Vec<f64>) -> f64 {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[v.len() / 2]
        }
        fn time(n: usize, mut f: impl FnMut()) -> f64 {
            f();
            median(
                (0..n)
                    .map(|_| {
                        let t = std::time::Instant::now();
                        f();
                        t.elapsed().as_secs_f64() * 1000.0
                    })
                    .collect(),
            )
        }
        let view = (1920, 1080);
        for (w, h) in [(2400, 3400), (4000, 5600)] {
            let img = picture(w, h);
            let jpg = jpeg(&img, 90);
            let wp = decode::encode_webp(&img, 85.0);
            for (name, bytes) in [("jpeg", &jpg), ("webp", &wp)] {
                let off = time(7, || {
                    decode_page(bytes, variant(view, false)).unwrap();
                });
                let on = time(7, || {
                    decode_page(bytes, variant(view, true)).unwrap();
                });
                println!(
                    "{name} {w}x{h} ({} KB) view {view:?}: off {off:.1} ms, on {on:.1} ms",
                    bytes.len() / 1024
                );
            }
            // The full-size WebP decoders compared.
            let image_webp = time(7, || {
                crate::formats::decode(&wp).unwrap();
            });
            let libwebp = time(7, || {
                decode::decode_webp(&wp).unwrap();
            });
            println!(
                "webp {w}x{h} full decode: image-webp {image_webp:.1} ms, libwebp {libwebp:.1} ms"
            );
            let zune = time(7, || {
                crate::formats::decode(&jpg).unwrap();
            });
            println!("jpeg {w}x{h} full decode (zune-jpeg): {zune:.1} ms");
        }
    }
}
