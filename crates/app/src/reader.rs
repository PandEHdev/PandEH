//! The reader: single-page, double-page and continuous-scroll modes with
//! preloading, fit modes, zoom/pan, animated images, a page thumbnail strip
//! and keyboard-first navigation. Opening or switching galleries issues only
//! direct opens of already-indexed page files.

use crate::keys::{Action, Scope};
use crate::App;
use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind};
use pandeh_core::io::PageSource;
use pandeh_core::pages::{fit_size_in, DecodeKey, Fit, Page, PageKey, Variant, Want};
use pandeh_core::query::{GalleryRow, PageRow};
use pandeh_core::thumbs::ThumbRequest;
use pandeh_core::upscale::Upscaler;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const READ_AHEAD_PAGES: usize = 20;
const READ_AHEAD_BYTES: i64 = 100 << 20;
const PRELOAD_NEXT: usize = 3;
/// Height-to-width ratio assumed for pages whose size is not known yet.
const DEFAULT_ASPECT: f32 = 1.42;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Mode {
    Single,
    Double,
    Continuous,
}

pub fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::Single => "single",
        Mode::Double => "double",
        Mode::Continuous => "continuous",
    }
}

pub fn mode_from_name(s: &str) -> Mode {
    match s {
        "double" => Mode::Double,
        "continuous" => Mode::Continuous,
        _ => Mode::Single,
    }
}

/// Where to start when opening a gallery.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Resume,
    First,
    Last,
}

/// A page on the GPU: one texture, or every frame of an animation.
#[derive(Clone)]
struct Tex {
    frames: Vec<egui::TextureHandle>,
    /// Each frame's delay in milliseconds, as written in the file.
    delays_ms: Vec<u32>,
    orig: (u32, u32),
    format: Option<pandeh_core::formats::Format>,
    /// The decoded page while frames are still being uploaded.
    pending: Option<Arc<Page>>,
}

/// An animated page's playback: where it is (seconds into the animation, at its own speed),
/// whether it plays, and the page it belongs to (another page starts over).
#[derive(Clone, Copy, Debug)]
pub struct AnimClock {
    pub t: f64,
    pub playing: bool,
    last: Option<f64>,
    page: usize,
}

impl Default for AnimClock {
    fn default() -> Self {
        AnimClock {
            t: 0.0,
            playing: true,
            last: None,
            page: usize::MAX,
        }
    }
}

impl Tex {
    fn animated(&self) -> bool {
        self.frames.len() > 1 && self.pending.is_none()
    }

    /// Seconds each uploaded frame is shown, by the timing chosen (see shown_delay_ms).
    fn delays(&self, browser_timing: bool) -> Vec<f32> {
        self.delays_ms[..self.frames.len().min(self.delays_ms.len())]
            .iter()
            .map(|ms| pandeh_core::decode::shown_delay_ms(*ms, browser_timing) as f32 / 1000.0)
            .collect()
    }

    /// The frame shown `t` seconds into the animation (looping), and how long it has left.
    fn frame_at(&self, t: f64, browser_timing: bool) -> (usize, f32) {
        let delays = self.delays(browser_timing);
        let total: f32 = delays.iter().sum();
        if delays.is_empty() || total <= 0.0 {
            return (0, 0.0);
        }
        let mut t = (t.rem_euclid(total as f64)) as f32;
        for (i, d) in delays.iter().enumerate() {
            if t < *d {
                return (i, d - t);
            }
            t -= d;
        }
        (delays.len() - 1, 0.0)
    }

    /// Where frame `i` starts, in seconds into the animation.
    fn frame_start(&self, i: usize, browser_timing: bool) -> f64 {
        self.delays(browser_timing)
            .iter()
            .take(i)
            .map(|d| *d as f64)
            .sum()
    }

    /// The texture to show at playback `clock` (played at `speed`), and how long until it
    /// changes in real seconds (none while paused).
    fn at(
        &self,
        clock: AnimClock,
        speed: f32,
        browser_timing: bool,
    ) -> (egui::TextureId, Option<f32>) {
        if !self.animated() {
            return (self.frames[0].id(), self.pending.as_ref().map(|_| 0.02));
        }
        let (i, left) = self.frame_at(clock.t, browser_timing);
        (
            self.frames[i].id(),
            clock.playing.then(|| (left / speed.max(0.01)).max(0.005)),
        )
    }
}

pub struct Reader {
    /// Position in the library's current result list.
    pub list_idx: usize,
    pub g: GalleryRow,
    pub pages: Vec<PageRow>,
    sources: Vec<Arc<PageSource>>,
    /// Known page dimensions (from the index, or learned as pages load).
    dims: Vec<Option<(u32, u32)>>,
    /// Current page: the first page of the spread, or the page at the top in continuous mode.
    pub page: usize,
    pub zoom: f32,
    /// Scroll offset within an oversized page or spread, in points.
    pan: egui::Vec2,
    /// Continuous mode: how far `page` is scrolled past the top of the view, in points.
    cont_off: f32,
    /// Continuous mode: scrolling requested by an action, applied at the next layout.
    cont_scroll: f32,
    at_end: bool,
    at_start: bool,
    /// Pages on screen (last frame), ascending.
    visible: Vec<usize>,
    textures: HashMap<DecodeKey, Tex>,
    /// The view size (physical pixels) pages are being fitted to.
    view: (u32, u32),
    /// What of the window's height (physical pixels) the bars and strip take, when `view`
    /// was set: fit width keeps it in mind (fit_size_in).
    chrome: u32,
    /// The strip in "near the bottom" mode is showing (the pointer came near the bottom
    /// and has stayed over it).
    strip_shown: bool,
    view_candidate: ((u32, u32), Instant),
    planned: Option<(usize, Variant, bool, Vec<usize>)>,
    /// What the upscaler's read-ahead was started for (the rendition pages are shown at).
    pub(crate) upscale_ahead: Option<Variant>,
    /// Continuous mode: narrow pages are enlarged to the column width.
    cont_fill: bool,
    /// Displayed size relative to the file's pixels (1.0 = 100%).
    shown_scale: f32,
    plan_keys: Vec<DecodeKey>,
    /// First page of the next gallery in the list, preloaded near the end.
    peek: Option<Want>,
    wheel: f32,
    goto: Option<String>,
    strip_centered: Option<usize>,
    /// Stopped at the last page (pause at the end): that page, and whether every key and
    /// button has been let go since, so the next press (not a held key) opens the next one.
    /// (Also at the first page going back: then `forward` is false.)
    end_stop: Option<(usize, bool, bool)>,
    /// The page the OSD was last shown for, and since when (the brief OSD fades after).
    osd_since: (usize, Instant),
    /// All pages shown as thumbnails instead of the page.
    pub grid: bool,
    /// The page the thumbnail grid last scrolled to.
    grid_shown: Option<usize>,
    saved_page: usize,
    pub opened: Instant,
    /// Time from opening until the first page was on screen.
    pub first_shown: Option<Duration>,
    /// Every visible page was drawn at its exact rendition this frame.
    pub shown_exact: bool,
    /// The animated page's playback (speed and timing are the app's settings).
    pub anim: AnimClock,
    /// The gallery's chapters (Koakuma's chapter marks), in page order; none for most.
    pub chapters: Vec<pandeh_core::chapters::Chapter>,
}

impl Reader {
    /// The current page's animation, once all its frames are on the GPU.
    fn current_animation(&self) -> Option<&Tex> {
        let key = (self.g.id, self.pages.get(self.page)?.idx);
        self.textures
            .iter()
            .filter(|(k, _)| k.0 == key)
            .map(|(_, t)| t)
            .find(|t| t.animated())
    }

    /// Whether the current page is animated, as soon as it is decoded (its frames may still
    /// be going up): the animation bar stays put while a new size is prepared.
    pub fn current_is_animated(&self) -> bool {
        let Some(p) = self.pages.get(self.page) else {
            return false;
        };
        let key = (self.g.id, p.idx);
        self.textures
            .iter()
            .any(|(k, t)| k.0 == key && t.delays_ms.len() > 1)
    }

    /// The current page's animation as (frame shown, frames, its delay as written in ms, as
    /// shown in ms, one loop in seconds), by the timing chosen.
    pub fn animation_state(&self, browser_timing: bool) -> Option<(usize, usize, u32, u32, f32)> {
        let tex = self.current_animation()?;
        let (i, _) = tex.frame_at(self.anim.t, browser_timing);
        let written = tex.delays_ms.get(i).copied().unwrap_or(0);
        let total: f32 = tex.delays(browser_timing).iter().sum();
        Some((
            i,
            tex.frames.len(),
            written,
            pandeh_core::decode::shown_delay_ms(written, browser_timing),
            total,
        ))
    }

    /// Pause on the frame `by` away from the one shown (wrapping around).
    pub fn step_frame(&mut self, by: i64, browser_timing: bool) {
        let Some(tex) = self.current_animation() else {
            return;
        };
        let n = tex.frames.len() as i64;
        let (i, _) = tex.frame_at(self.anim.t, browser_timing);
        let to = (i as i64 + by).rem_euclid(n) as usize;
        let start = tex.frame_start(to, browser_timing);
        self.anim.playing = false;
        self.anim.t = start + 1e-4;
    }

    /// Show frame `i` (the seek slider).
    pub fn seek_frame(&mut self, i: usize, browser_timing: bool) {
        let Some(tex) = self.current_animation() else {
            return;
        };
        let start = tex.frame_start(i.min(tex.frames.len() - 1), browser_timing);
        self.anim.t = start + 1e-4;
    }

    fn want(&self, i: usize) -> Want {
        Want {
            key: (self.g.id, self.pages[i].idx),
            source: self.sources[i].clone(),
        }
    }

    fn key(&self, i: usize) -> PageKey {
        (self.g.id, self.pages[i].idx)
    }

    /// The rendition pages are decoded to in the current mode.
    fn variant(&self, app: &App) -> Variant {
        let (filter, upscaler, scaled) = (app.filter, app.upscaler, app.scaled_decode);
        match app.mode {
            Mode::Single => Variant::Fitted {
                view: self.view,
                fit: app.fit,
                filter,
                upscaler,
                scaled,
                chrome: self.chrome,
            },
            Mode::Double => Variant::Fitted {
                view: ((self.view.0 / 2).max(1), self.view.1),
                fit: app.fit,
                filter,
                upscaler,
                scaled,
                chrome: self.chrome,
            },
            // The column fills the width when the fit mode enlarges pages; otherwise narrow pages keep their size.
            Mode::Continuous if cont_fill(app.fit) => Variant::Fitted {
                view: self.view,
                fit: Fit::Width,
                filter,
                upscaler,
                scaled,
                chrome: 0,
            },
            Mode::Continuous => Variant::Fitted {
                view: (self.view.0, 1 << 24),
                fit: Fit::Screen,
                filter,
                upscaler,
                scaled,
                chrome: 0,
            },
        }
    }

    /// True when the page's exact rendition is uploaded and ready to draw.
    pub fn is_ready(&self, app: &App, i: usize) -> bool {
        i < self.pages.len()
            && self
                .textures
                .contains_key(&(self.key(i), self.variant(app)))
    }

    /// Videos count as one page each; they are played by the system player.
    fn is_video(&self, i: usize) -> bool {
        pandeh_core::scan::classify(&self.pages[i].filename) == pandeh_core::scan::FileKind::Video
    }

    fn wide(&self, i: usize) -> bool {
        self.dims[i].is_some_and(|(w, h)| w > h)
    }

    /// Double-page pairing: the cover stands alone, then (1,2), (3,4)…; a
    /// landscape page (a ready-made spread) is always shown by itself.
    fn spread(&self, page: usize) -> (usize, Option<usize>) {
        if page == 0 || self.wide(page) {
            return (page, None);
        }
        let first = if page % 2 == 1 { page } else { page - 1 };
        if self.wide(first) {
            return (page, None);
        }
        let second = first + 1;
        if second < self.pages.len() && !self.wide(second) {
            (first, Some(second))
        } else {
            (first, None)
        }
    }

    /// Upscale the whole gallery in the background, from the current page on, once per
    /// gallery and rendition (the reader's own requests still go first).
    fn plan_upscale_ahead(&mut self, app: &App, v: Variant) {
        let wanted = match v {
            Variant::Fitted { upscaler, .. }
                if upscaler != Upscaler::None && !app.tools.upscale_visible_only =>
            {
                Some(v)
            }
            _ => None,
        };
        if wanted == self.upscale_ahead {
            return;
        }
        self.upscale_ahead = wanted;
        let Some(Variant::Fitted {
            view,
            fit,
            upscaler,
            chrome,
            ..
        }) = wanted
        else {
            pandeh_core::upscale::stop_ahead();
            return;
        };
        let n = self.pages.len();
        let order: Vec<Arc<PageSource>> = (self.page..n)
            .chain(0..self.page.min(n))
            .filter(|&i| !self.is_video(i))
            .map(|i| self.sources[i].clone())
            .collect();
        pandeh_core::upscale::ahead(upscaler, order, move |w, h| {
            pandeh_core::pages::enlarged(w, h, view, fit, chrome)
        });
    }

    /// Tell the loader what to decode and read ahead. Replaces the previous plan,
    /// which is what cancels work for pages already flipped past.
    fn plan(&mut self, app: &App) {
        let zoomed = self.zoom > 1.0 && app.mode == Mode::Single;
        let state = (self.page, self.variant(app), zoomed, self.visible.clone());
        if self.planned.as_ref() == Some(&state) {
            return;
        }
        self.planned = Some(state);
        let n = self.pages.len();
        let v = self.variant(app);
        self.plan_upscale_ahead(app, v);
        let first = *self.visible.first().unwrap_or(&self.page);
        let last = *self.visible.last().unwrap_or(&self.page);
        let mut decode: Vec<(Want, Variant)> =
            self.visible.iter().map(|&i| (self.want(i), v)).collect();
        // Pages not on screen yet: prepared plain when upscaling is limited to what is shown.
        let v = match v {
            Variant::Fitted {
                view,
                fit,
                filter,
                scaled,
                chrome,
                ..
            } if app.tools.upscale_visible_only => Variant::Fitted {
                view,
                fit,
                filter,
                upscaler: Upscaler::None,
                scaled,
                chrome,
            },
            v => v,
        };
        if zoomed {
            decode.push((self.want(self.page), Variant::Full));
        }
        let ahead = if app.mode == Mode::Double {
            PRELOAD_NEXT + 1
        } else {
            PRELOAD_NEXT
        };
        for i in last + 1..(last + 1 + ahead).min(n) {
            decode.push((self.want(i), v));
        }
        let behind = if app.mode == Mode::Double { 2 } else { 1 };
        for i in (first.saturating_sub(behind)..first).rev() {
            decode.push((self.want(i), v));
        }
        if last + ahead >= n {
            if let Some(p) = &self.peek {
                decode.push((p.clone(), v));
            }
        }
        let mut raw = Vec::new();
        let mut bytes = 0;
        for i in last + 1..n {
            if raw.len() >= READ_AHEAD_PAGES || bytes >= READ_AHEAD_BYTES {
                break;
            }
            bytes += self.pages[i].size_bytes;
            raw.push(self.want(i));
        }
        if last + 1 + raw.len() >= n {
            if let Some(p) = &self.peek {
                raw.push(p.clone());
            }
        }
        // Videos are never decoded as images.
        let videos: Vec<PageKey> = (0..n)
            .filter(|&i| self.is_video(i))
            .map(|i| self.key(i))
            .collect();
        decode.retain(|(w, _)| !videos.contains(&w.key));
        raw.retain(|w| !videos.contains(&w.key));
        self.plan_keys = decode.iter().map(|(w, v)| (w.key, *v)).collect();
        app.loader.set_plan(decode, raw);
    }

    /// Upload decoded pages from the plan as textures; drop the ones no longer needed.
    fn sync_textures(&mut self, app: &App, ctx: &egui::Context) {
        let v = self.variant(app);
        let nearest = app.filter == pandeh_core::decode::Filter::Nearest;
        let visible: Vec<PageKey> = self.visible.iter().map(|&i| self.key(i)).collect();
        // Keep a stale rendition of a visible page until its exact one arrives (for an
        // animation, until all its frames are up).
        let stale_ok: Vec<PageKey> = visible
            .iter()
            .copied()
            .filter(|k| {
                self.textures
                    .get(&(*k, v))
                    .is_none_or(|t| t.pending.is_some())
            })
            .collect();
        let keys = &self.plan_keys;
        self.textures
            .retain(|k, _| keys.contains(k) || stale_ok.contains(&k.0));
        let mut uploads = 0;
        for k in self.plan_keys.clone() {
            if let Some(tex) = self.textures.get_mut(&k) {
                // Animation frames go up a few per frame.
                if let Some(page) = tex.pending.clone() {
                    let anim = page.anim.as_ref().unwrap();
                    for _ in 0..4 {
                        let i = tex.frames.len();
                        if i >= anim.frames.len() {
                            tex.pending = None;
                            break;
                        }
                        tex.frames.push(crate::textures::upload_with(
                            ctx,
                            format!("page-{}-{}-{i}", k.0 .0, k.0 .1),
                            &anim.frames[i],
                            nearest,
                        ));
                    }
                    ctx.request_repaint();
                }
                continue;
            }
            if k.1 == Variant::Full && self.zoom <= 1.0 {
                continue;
            }
            if let Some(page) = app.loader.get(&k) {
                let first = crate::textures::upload_with(
                    ctx,
                    format!("page-{}-{}", k.0 .0, k.0 .1),
                    &page.img,
                    nearest,
                );
                let (delays, pending) = match &page.anim {
                    Some(a) => (a.delays_ms.clone(), Some(page.clone())),
                    None => (Vec::new(), None),
                };
                if let Some(i) = self.pages.iter().position(|p| (self.g.id, p.idx) == k.0) {
                    self.dims[i] = Some(page.orig);
                }
                self.textures.insert(
                    k,
                    Tex {
                        frames: vec![first],
                        delays_ms: delays,
                        orig: page.orig,
                        format: page.format,
                        pending,
                    },
                );
                uploads += 1;
                // Visible pages upload immediately; spread the rest over frames.
                if !visible.contains(&k.0) && uploads >= 2 {
                    ctx.request_repaint();
                    break;
                }
            }
        }
    }

    /// The best texture for a page: the exact rendition, else any (shown stretched).
    fn texture(&self, app: &App, i: usize) -> Option<(&Tex, bool)> {
        let k = self.key(i);
        let full = (k, Variant::Full);
        if self.zoom > 1.0 && self.textures.contains_key(&full) {
            return self.textures.get(&full).map(|t| (t, true));
        }
        if let Some(t) = self.textures.get(&(k, self.variant(app))) {
            // An animation still uploading its frames at this size: keep playing a finished
            // copy (another size) meanwhile rather than standing on the first frame.
            if t.pending.is_some() {
                if let Some(done) = self
                    .textures
                    .iter()
                    .find(|(key, t)| key.0 == k && t.animated())
                    .map(|(_, t)| t)
                {
                    return Some((done, false));
                }
            }
            return Some((t, true));
        }
        self.textures
            .iter()
            .find(|(key, _)| key.0 == k)
            .map(|(_, t)| (t, false))
    }

    /// Height in points of page `i` in the continuous column of width `col` points.
    fn cont_height(&self, i: usize, col: f32, ppp: f32) -> f32 {
        match self.dims[i] {
            Some((w, h)) => {
                let shown_w = if self.cont_fill {
                    col
                } else {
                    col.min(w as f32 / ppp)
                };
                (shown_w * h as f32 / w.max(1) as f32).max(1.0)
            }
            None => col * DEFAULT_ASPECT,
        }
    }
}

impl App {
    pub fn open_gallery(&mut self, idx: usize) {
        self.open_gallery_at(idx, Start::Resume);
    }

    /// Open the gallery at `idx` of the current list. Reads only the index.
    /// Upscaled pages live on disk only while their gallery is open.
    pub fn discard_upscaled(&self) {
        std::thread::spawn(|| match pandeh_core::upscale::keep() {
            pandeh_core::upscale::Keep::Limit => pandeh_core::upscale::trim_cache(),
            _ => {
                pandeh_core::upscale::clear_cache();
            }
        });
    }

    /// Open a gallery by its id from the first page, even when the list shown now
    /// leaves it out (a search, another view): it is put at the end of the list
    /// until the list is next refreshed, which closing the reader does.
    pub fn read_gallery(&mut self, gid: i64) -> bool {
        let idx = match self.ids.iter().position(|g| *g == gid) {
            Some(i) => i,
            // Another copy of a group: in the place of the one listed, so next and previous
            // go on from there.
            None if self.stand_in(gid).is_some() => self.stand_in(gid).unwrap_or_default(),
            None => {
                self.ids.push(gid);
                // Just downloaded, say, and not listed yet: gone to when it is.
                self.reveal_gid = Some(gid);
                self.ids.len() - 1
            }
        };
        self.open_gallery_at(idx, Start::First)
    }

    /// These galleries' files changed (a rescan rewrote their page lists): drop what is
    /// held in memory for them by page number, and reload the open gallery's pages if
    /// it is one of them. Call before the list is refreshed, while `ids` still holds it.
    pub fn forget_pages(&mut self, ids: &[i64]) {
        if ids.is_empty() {
            return;
        }
        self.tex.forget_galleries(ids);
        self.loader.forget_galleries(ids);
        self.failed.retain(|k| !ids.contains(&k.0));
        let Some(r) = &mut self.reader else { return };
        r.textures.retain(|k, _| !ids.contains(&k.0 .0));
        r.peek = r.peek.take().filter(|w| !ids.contains(&w.key.0));
        if ids.contains(&r.g.id) {
            let (idx, page) = (r.list_idx, r.page);
            if self.open_gallery_at(idx, Start::First) {
                if let Some(r) = &mut self.reader {
                    r.page = page.min(r.pages.len() - 1);
                    r.visible = vec![r.page];
                }
            }
        }
    }

    /// Details → Refresh: forget the gallery's thumbnails and cached pages, in memory
    /// and on disk, and rescan, for files changed outside the program.
    pub fn refresh_gallery(&mut self, ctx: &egui::Context, gid: i64) {
        if let Some(card) = self.card(gid) {
            let (dir, fp) = (self.thumbs.dir().to_path_buf(), card.g.fingerprint.clone());
            std::thread::spawn(move || {
                pandeh_core::thumbs::remove_gallery_files(&dir, &fp);
                pandeh_core::pagecache::forget(&fp);
            });
        }
        if let Err(e) = pandeh_core::scan::look_again(&self.conn, gid) {
            self.status = Some(format!("Could not refresh the gallery: {e:#}"));
        }
        self.forget_pages(&[gid]);
        self.cards.remove(&gid);
        if self.scan.is_some() {
            self.downloads.rescan = true;
        } else {
            self.start_scan(ctx, false);
        }
    }

    pub fn open_gallery_at(&mut self, idx: usize, start: Start) -> bool {
        let Some(&gid) = self.ids.get(idx) else {
            return false;
        };
        if let Some(old) = self.reader.as_ref().map(|r| r.g.id).filter(|id| *id != gid) {
            self.discard_upscaled();
            self.tools.move_pending.push(old);
        }
        let opened = Instant::now();
        let Some(card) = self.card(gid) else {
            return false;
        };
        let Some(root) = self.roots.get(&card.g.root_id).map(|r| r.path.clone()) else {
            return false;
        };
        let Ok(pages) = pandeh_core::query::pages(&self.conn, gid) else {
            return false;
        };
        if pages.is_empty() {
            return false;
        }
        let root = Path::new(&root);
        let cache = self.cacheable.contains(&card.g.root_id);
        let sources = pages
            .iter()
            .map(|p| {
                let src = PageSource::new(root, &card.g.path, card.g.kind, &p.filename);
                Arc::new(if cache {
                    src.cached(pandeh_core::pagecache::key(
                        &card.g.fingerprint,
                        p.idx,
                        p.size_bytes,
                        p.mtime,
                    ))
                } else {
                    src
                })
            })
            .collect();
        let dims = pages
            .iter()
            .map(|p| p.width.zip(p.height).map(|(w, h)| (w as u32, h as u32)))
            .collect();
        let last = pages.len() - 1;
        let page = match start {
            Start::First => 0,
            Start::Last => last,
            // A finished gallery starts over.
            Start::Resume if card.g.finished && card.g.last_page as usize >= last => 0,
            Start::Resume => (card.g.last_page.max(0) as usize).min(last),
        };
        let peek = self
            .step_from(idx, true)
            .and_then(|i| self.peek_first_page(i));
        let prev = self.reader.take();
        self.selected = Some(idx);
        // The library follows to it, centered (seen beside the reader in its own window; shuffle
        // picks one anywhere in the list).
        self.reveal = Some(idx);
        self.reveal_center = true;
        self.multi.clear();
        self.loader.clear_errors();
        let mut reader = Reader {
            list_idx: idx,
            g: card.g.clone(),
            pages,
            sources,
            dims,
            page,
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            cont_off: 0.0,
            cont_scroll: 0.0,
            at_end: false,
            at_start: false,
            visible: vec![page],
            // Keep the previous gallery's textures: the preloaded first page is among them.
            textures: prev
                .as_ref()
                .map(|r| r.textures.clone())
                .unwrap_or_default(),
            view: prev.as_ref().map_or((0, 0), |r| r.view),
            chrome: prev.as_ref().map_or(0, |r| r.chrome),
            strip_shown: false,
            view_candidate: prev.as_ref().map_or(((0, 0), opened), |r| r.view_candidate),
            planned: None,
            upscale_ahead: None,
            cont_fill: false,
            shown_scale: 0.0,
            plan_keys: Vec::new(),
            peek,
            wheel: 0.0,
            goto: None,
            strip_centered: None,
            end_stop: None,
            osd_since: (usize::MAX, Instant::now()),
            grid: false,
            grid_shown: None,
            saved_page: usize::MAX,
            opened,
            first_shown: None,
            shown_exact: false,
            anim: AnimClock::default(),
            chapters: pandeh_core::chapters::get(&self.conn, card.g.id).unwrap_or_default(),
        };
        if self.mode == Mode::Double {
            reader.page = reader.spread(page).0;
            reader.visible = vec![reader.page];
        }
        self.reader = Some(reader);
        self.focus_reader = self.reader_window;
        // Opened some other way than from the playlist (playlist_play sets it again after).
        self.playlist.playing = None;
        self.save_progress();
        true
    }

    /// The first page of the gallery at `idx`, from the index only.
    /// Whether galleries marked for deletion are passed over now: not in a search for them.
    pub fn skips_marked(&self) -> bool {
        use pandeh_core::search::{parse, Term};
        let asked = |(not, t): &(bool, Term)| {
            !not && *t == Term::Marker(pandeh_core::status::Marker::MarkedForDeletion)
        };
        self.skip_marked && !parse(&self.spec.query).iter().any(asked)
    }

    /// The gallery after (or before) `idx` in the list, past those marked for deletion and
    /// those hidden (shown grayed out in the library; a search for them goes through them).
    fn step_from(&self, idx: usize, forward: bool) -> Option<usize> {
        let (marked, hidden) = (self.skips_marked(), !self.spec.asks_for_hidden());
        let skip = |id: i64| {
            (marked && self.tools.queued_ids.contains(&id))
                || (hidden && self.tools.hidden_ids.contains(&id))
        };
        step_index(&self.ids, idx, forward, |id| {
            skip(id) && (forward || !self.marked_reading.contains(&id))
        })
    }

    /// Put a copy of a gallery group in the list in place of the one that stands for the
    /// group there, until the list is next read: its place, or None when none is listed.
    fn stand_in(&mut self, gid: i64) -> Option<usize> {
        let ids = self.groups.of(gid)?.ids();
        let at = self.ids.iter().position(|id| ids.contains(id))?;
        self.ids[at] = gid;
        if let Some(row) = self.rows.get_mut(at) {
            row.id = gid;
        }
        Some(at)
    }

    /// The list was read again while a gallery is open: the reader follows it to its new
    /// place. One hidden while open is put back where it was until the reader is closed, so
    /// next and previous go on from there.
    pub(crate) fn keep_open_listed(
        &mut self,
        old: &[i64],
        old_rows: &[pandeh_core::query::ListRow],
    ) {
        let Some(r) = self.reader.as_mut() else {
            return;
        };
        let gid = r.g.id;
        if let Some(at) = self.ids.iter().position(|id| *id == gid) {
            r.list_idx = at;
            return;
        }
        if let Some(at) = self.stand_in(gid) {
            if let Some(r) = self.reader.as_mut() {
                r.list_idx = at;
            }
            return;
        }
        let Some(r) = self.reader.as_mut() else {
            return;
        };
        if !self.tools.hidden_ids.contains(&gid) || old.get(r.list_idx) != Some(&gid) {
            return;
        }
        let Some(row) = old_rows.iter().find(|row| row.id == gid) else {
            return;
        };
        let at = (r.list_idx + 1..old.len())
            .find_map(|i| self.ids.iter().position(|id| *id == old[i]))
            .unwrap_or(self.ids.len());
        self.ids.insert(at, gid);
        self.rows.insert(at, *row);
        r.list_idx = at;
    }

    fn peek_first_page(&mut self, idx: usize) -> Option<Want> {
        let gid = *self.ids.get(idx)?;
        let card = self.card(gid)?;
        let root = self.roots.get(&card.g.root_id)?.path.clone();
        let first = pandeh_core::query::pages(&self.conn, gid)
            .ok()?
            .into_iter()
            .next()?;
        let mut src = PageSource::new(Path::new(&root), &card.g.path, card.g.kind, &first.filename);
        if self.cacheable.contains(&card.g.root_id) {
            src = src.cached(pandeh_core::pagecache::key(
                &card.g.fingerprint,
                first.idx,
                first.size_bytes,
                first.mtime,
            ));
        }
        Some(Want {
            key: (gid, first.idx),
            source: Arc::new(src),
        })
    }

    fn save_progress(&mut self) {
        let Some(r) = &mut self.reader else { return };
        if r.saved_page == r.page {
            return;
        }
        r.saved_page = r.page;
        // In double-page mode the second page of the last spread also ends the gallery.
        let last_seen = r
            .visible
            .iter()
            .copied()
            .max()
            .unwrap_or(r.page)
            .max(r.page);
        let (gid, page, finished) = (r.g.id, r.page as i64, last_seen + 1 >= r.pages.len());
        if self.counted_for != Some(gid) {
            self.counted_for = Some(gid);
            self.counted_read = false;
        }
        let count_read = finished && !std::mem::replace(&mut self.counted_read, true);
        // Update what the library shows at once; the database write follows in the background.
        let now = pandeh_core::now_ms();
        self.patch_gallery(gid, |g| {
            g.last_page = page;
            g.last_read_at = Some(now);
            g.finished |= finished;
        });
        self.worker.run(move |conn| {
            let _ = pandeh_core::query::set_progress(
                conn,
                gid,
                page,
                finished,
                count_read,
                pandeh_core::query::today(),
            );
        });
    }

    /// The upscaling settings changed: start the read-ahead again under them.
    pub fn restart_upscale_ahead(&mut self) {
        pandeh_core::upscale::stop_ahead();
        if let Some(r) = self.reader.as_mut() {
            r.upscale_ahead = None;
            r.planned = None;
        }
    }

    pub fn close_reader(&mut self, ctx: &egui::Context) {
        pandeh_core::upscale::stop_ahead();
        self.discard_upscaled();
        let closed = self.reader.as_ref().map(|r| r.g.id);
        self.marked_reading.clear();
        if let Some(r) = self.reader.take() {
            self.selected = Some(r.list_idx);
            self.anchor = Some(r.list_idx);
            // Centered in the list once it is loaded again (reading may have moved it).
            self.reveal_gid = Some(r.g.id);
        }
        // Reading changes what the status filters and "last read" order should show.
        self.refresh_list(ctx);
        self.loader.set_plan(Vec::new(), Vec::new());
        // Moving waits until the reader is closed, so the list does not shift under it.
        for gid in std::mem::take(&mut self.tools.move_pending)
            .into_iter()
            .chain(closed)
        {
            self.move_if_finished(ctx, gid);
        }
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    pub fn go_to_page(&mut self, page: usize) {
        let mode = self.mode;
        if let Some(r) = &mut self.reader {
            let mut page = page.min(r.pages.len() - 1);
            if mode == Mode::Double {
                page = r.spread(page).0;
            }
            r.cont_off = 0.0;
            if page != r.page {
                r.page = page;
                r.pan = egui::Vec2::ZERO;
                r.visible = vec![page];
                self.save_progress();
            }
        }
    }

    fn next_gallery(&mut self, ctx: &egui::Context, start: Start) {
        // Reading from the playlist: its next one.
        if self.playlist_step(true) {
            return;
        }
        if self.org.shuffle {
            self.random_gallery(ctx);
        } else if let Some(idx) = self.reader.as_ref().map(|r| r.list_idx) {
            if let Some(next) = self.step_from(idx, true) {
                self.open_gallery_at(next, start);
            }
        }
    }

    pub fn set_fit(&mut self, fit: Fit) {
        self.fit = fit;
        self.save_setting("fit_mode", fit.id().to_string());
        if let Some(r) = &mut self.reader {
            r.zoom = 1.0;
            r.pan = egui::Vec2::ZERO;
        }
    }

    /// Download and unpack an upscaler program, in the background.
    pub fn install_upscaler(&mut self, ctx: &egui::Context, u: Upscaler) {
        let Some(download) = u.download() else { return };
        if self.installing.is_some() {
            return;
        }
        self.installing = Some(u);
        self.status = None;
        let (tx, ctx) = (self.events_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<std::path::PathBuf> {
                let http = pandeh_lookup::net::Http::default();
                pandeh_core::upscale::install_zip(u, &http.get_bytes(download.url)?)
            })();
            let msg = match result {
                Ok(_) => format!("{} is installed. Choose it in the scaling menu.", u.label()),
                Err(e) => format!("Could not install {}: {e:#}", u.label()),
            };
            let _ = tx.send(crate::Event::UpscalerInstalled(msg));
            ctx.request_repaint();
        });
    }

    /// Which neural upscaler programs are installed.
    pub fn find_upscalers(&mut self) {
        for (i, u) in Upscaler::ALL.into_iter().enumerate() {
            self.upscalers_found[i] =
                u == Upscaler::None || pandeh_core::upscale::find(u).is_some();
        }
        if !self.upscalers_found[Upscaler::ALL
            .iter()
            .position(|u| *u == self.upscaler)
            .unwrap_or(0)]
        {
            self.upscaler = Upscaler::None;
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.save_setting("mode", mode_name(mode).to_string());
        if let Some(r) = &mut self.reader {
            r.zoom = 1.0;
            r.pan = egui::Vec2::ZERO;
            r.cont_off = 0.0;
            r.page = if mode == Mode::Double {
                r.spread(r.page).0
            } else {
                r.page
            };
            r.visible = vec![r.page];
        }
    }

    /// Apply a reader action. Public so the benchmark can drive the reader.
    pub fn reader_action(
        &mut self,
        ctx: &egui::Context,
        action: Action,
        view_pts: egui::Vec2,
        overflow: egui::Vec2,
    ) {
        let mode = self.mode;
        let before = self
            .reader
            .as_ref()
            .and_then(|r| self.step_from(r.list_idx, false));
        let Some(r) = &mut self.reader else { return };
        let (page, n) = (r.page, r.pages.len());
        let last_visible = r.visible.iter().copied().max().unwrap_or(page).max(page);
        let browser_timing = self.anim_browser_timing;
        let pause = self.pause_at_end;
        match action {
            Action::AnimPlayPause => r.anim.playing = !r.anim.playing,
            Action::AnimPrevFrame => r.step_frame(-1, browser_timing),
            Action::AnimNextFrame => r.step_frame(1, browser_timing),
            Action::NextPage if mode == Mode::Continuous => {
                if r.at_end {
                    if hold_at_edge(r, pause, page, true) {
                        return;
                    }
                    self.next_gallery(ctx, Start::First);
                } else {
                    r.cont_scroll += view_pts.y * 0.9;
                }
            }
            Action::PrevPage
                if mode == Mode::Continuous && r.at_start && self.playlist.playing.is_some() =>
            {
                if !hold_at_edge(r, pause, page, false) {
                    self.playlist_step(false);
                }
            }
            Action::PrevPage if mode == Mode::Continuous => {
                if let Some(prev) = before.filter(|_| r.at_start && !self.org.shuffle) {
                    if hold_at_edge(r, pause, page, false) {
                        return;
                    }
                    self.open_gallery_at(prev, Start::Last);
                } else {
                    r.cont_scroll -= view_pts.y * 0.9;
                }
            }
            Action::ScrollDown if mode == Mode::Continuous => r.cont_scroll += view_pts.y * 0.2,
            Action::ScrollUp if mode == Mode::Continuous => r.cont_scroll -= view_pts.y * 0.2,
            Action::NextPage => {
                if last_visible + 1 < n {
                    self.go_to_page(last_visible + 1);
                } else {
                    if hold_at_edge(r, pause, page, true) {
                        return;
                    }
                    self.next_gallery(ctx, Start::First);
                }
            }
            Action::PrevPage => {
                // At the first page with somewhere to go back to: stop there first.
                let somewhere =
                    self.playlist.playing.is_some() || self.org.shuffle || before.is_some();
                if page > 0 {
                    self.go_to_page(page - 1);
                } else if somewhere && hold_at_edge(r, pause, page, false) {
                } else if self.playlist.playing.is_some() {
                    self.playlist_step(false);
                } else if self.org.shuffle {
                    self.shuffle_back();
                } else if let Some(prev) = before {
                    self.open_gallery_at(prev, Start::Last);
                }
            }
            Action::ScrollDown => {
                if overflow.y > 0.0 && r.pan.y < overflow.y - 0.5 {
                    r.pan.y = (r.pan.y + view_pts.y * 0.25).min(overflow.y);
                } else {
                    self.reader_action(ctx, Action::NextPage, view_pts, overflow);
                }
            }
            Action::ScrollUp => {
                if overflow.y > 0.0 && r.pan.y > 0.5 {
                    r.pan.y = (r.pan.y - view_pts.y * 0.25).max(0.0);
                } else {
                    self.reader_action(ctx, Action::PrevPage, view_pts, overflow);
                }
            }
            Action::SkipForward => self.go_to_page((page + self.skip_pages.max(1)).min(n - 1)),
            Action::SkipBack => self.go_to_page(page.saturating_sub(self.skip_pages.max(1))),
            // Wraps round, so pressing it again moves on to the next copy of the pages.
            Action::JumpHalf if n >= 2 => self.go_to_page((page + n / 2) % n),
            Action::JumpThird if n >= 3 => self.go_to_page((page + n / 3) % n),
            Action::JumpHalf | Action::JumpThird => {}
            Action::FirstPage => self.go_to_page(0),
            Action::LastPage => self.go_to_page(n - 1),
            // Past a spread's first page, a chapter starting on its second page is next.
            Action::NextChapter => {
                if let Some(p) = pandeh_core::chapters::next_start(&r.chapters, page) {
                    self.go_to_page(p);
                }
            }
            Action::PrevChapter => {
                if let Some(p) = pandeh_core::chapters::prev_start(&r.chapters, page) {
                    self.go_to_page(p);
                }
            }
            Action::NextGallery => self.next_gallery(ctx, Start::Resume),
            Action::PrevGallery if self.playlist.playing.is_some() => {
                self.playlist_step(false);
            }
            Action::PrevGallery => {
                if self.org.shuffle {
                    self.shuffle_back();
                } else if let Some(prev) = before {
                    self.open_gallery_at(prev, Start::Resume);
                }
            }
            Action::RandomGallery => self.random_gallery(ctx),
            Action::ToggleFavorite => {
                let gid = r.g.id;
                self.toggle_favorite(gid);
            }
            Action::TogglePlaylist => {
                let gid = r.g.id;
                self.playlist_toggle(gid);
            }
            Action::Rate(n) => {
                let gid = r.g.id;
                self.set_rating(gid, n as f64);
            }
            Action::QuickTag => self.org.quick_tag = Some(String::new()),
            Action::ToggleShuffle => self.toggle_shuffle(),
            Action::ToggleFullscreen => {
                self.fullscreen = !self.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            Action::Back => {
                if self.slideshow.is_some() {
                    self.slideshow = None;
                } else if self.fullscreen {
                    self.fullscreen = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                } else {
                    self.close_reader(ctx);
                }
            }
            Action::ZoomIn => r.zoom = (r.zoom * 1.25).min(16.0),
            Action::ZoomOut => r.zoom = (r.zoom / 1.25).max(0.1),
            Action::FitScreen | Action::FitWidth | Action::FitHeight | Action::OriginalSize => {
                if let Some(f) = Fit::ALL
                    .into_iter()
                    .find(|f| fit_action(*f) == Some(action))
                {
                    self.set_fit(f);
                }
            }
            Action::SinglePage => self.set_mode(Mode::Single),
            Action::DoublePage => self.set_mode(if mode == Mode::Double {
                Mode::Single
            } else {
                Mode::Double
            }),
            Action::Continuous => self.set_mode(if mode == Mode::Continuous {
                Mode::Single
            } else {
                Mode::Continuous
            }),
            Action::ToggleRtl => {
                self.rtl = !self.rtl;
                self.save_setting("rtl", (self.rtl as u8).to_string());
            }
            Action::PageStrip => {
                self.strip = !self.strip;
                self.save_setting("strip", (self.strip as u8).to_string());
            }
            Action::GoToPage => r.goto = Some(String::new()),
            Action::PageGrid => {
                r.grid = !r.grid;
                r.grid_shown = None;
            }
            Action::Shortcuts => self.shortcuts.open = !self.shortcuts.open,
            // Handled for every view in help::window.
            Action::Help => {}
            Action::MarkDelete => self.mark_for_deletion(ctx),
            Action::HideGallery => self.toggle_hidden(ctx),
            Action::Tools => self.tools.open = !self.tools.open,
            Action::Panic => self.panic_hide(ctx),
            Action::ToggleBlur => self.toggle_blur(),
            Action::Slideshow => self.toggle_slideshow(),
            Action::ToggleUnread => self.toggle_unread(ctx),
            Action::OpenFolder => {
                if let Some(gid) = self.reader.as_ref().map(|r| r.g.id) {
                    self.open_folder(gid);
                }
            }
            Action::FullNames => self.toggle_title_parts(ctx),
            Action::Undo => self.undo_last(ctx),
            // Library-only actions do nothing here.
            Action::OpenSelected
            | Action::FocusSearch
            | Action::GroupGalleries
            | Action::ToggleDetails
            | Action::ToggleSidebar
            | Action::OpenLookup
            | Action::OpenDownloads
            | Action::OpenDupeChecker
            | Action::OpenSettings
            | Action::Rescan
            | Action::TagManager
            | Action::SelectAll
            | Action::ToggleSelect
            | Action::CycleView
            | Action::EditTitle => {}
        }
    }
}

impl App {
    /// Show a gallery in the file manager: its folder opened, or its archive selected.
    pub fn open_folder(&mut self, gid: i64) {
        let Some(path) = self.gallery_path(gid) else {
            return;
        };
        let Some(card) = self.card(gid) else { return };
        if !path.exists() {
            self.status = Some(format!("Not reachable right now: {}", path.display()));
            return;
        }
        if card.g.kind == pandeh_core::scan::KIND_ARCHIVE {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new("explorer.exe")
                    .raw_arg(format!("/select,\"{}\"", path.display()))
                    .spawn();
            }
            #[cfg(not(windows))]
            open_external(path.parent().unwrap_or(&path));
        } else {
            #[cfg(windows)]
            let _ = std::process::Command::new("explorer.exe")
                .arg(&path)
                .spawn();
            #[cfg(not(windows))]
            open_external(&path);
        }
    }

    /// Where a gallery is on disk, written the way this system writes paths.
    pub fn gallery_path(&mut self, gid: i64) -> Option<std::path::PathBuf> {
        let card = self.card(gid)?;
        let root = self.roots.get(&card.g.root_id)?;
        let path = pandeh_core::scan::abs_path(Path::new(&root.path), &card.g.path);
        // Explorer does not accept forward slashes, however the library folder was typed.
        #[cfg(windows)]
        let path = std::path::PathBuf::from(path.to_string_lossy().replace('/', "\\"));
        Some(path)
    }

    /// Right-click menu of a gallery in the library.
    pub fn gallery_menu(&mut self, resp: &egui::Response, idx: usize) {
        let Some(&gid) = self.ids.get(idx) else {
            return;
        };
        let mut act = 0;
        let mut update_way = None;
        let labels = [
            (1, "Read", Some(Action::OpenSelected)),
            (2, "Open folder", Some(Action::OpenFolder)),
            (3, "Copy path", None),
            (4, "Details", Some(Action::ToggleDetails)),
        ];
        // The tools act on the selection when this gallery is part of it, otherwise on this gallery alone.
        let scope: Vec<i64> = if self.multi.contains(&gid) {
            self.multi.iter().copied().collect()
        } else {
            vec![gid]
        };
        let conn = &self.conn;
        resp.context_menu(|ui| {
            for (n, label, action) in &labels {
                let n = *n;
                let resp = ui.button(*label);
                let resp = match action { Some(a) => crate::keys::KeyTip::key_tip(resp, &self.bindings, *a), None => resp };
                if resp.clicked() {
                    act = n;
                    ui.close();
                }
            }
            // Back to the first page next time (only for those opened partway).
            let list = scope.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            let partway: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM galleries WHERE id IN ({list}) AND last_page>0"), [], |r| r.get(0)).unwrap_or(0);
            if ui
                .add_enabled(partway > 0, egui::Button::new("Reset page progress"))
                .on_hover_text("Opens at the first page next time. Whether it is finished, and its read count, stay as they are.")
                .clicked()
            {
                act = 6;
                ui.close();
            }
            ui.separator();
            let what = if scope.len() == 1 { "this gallery".to_string() } else { format!("the {} selected", scope.len()) };
            ui.weak(format!("Tools for {what}"));
            // Which of them are folders and which archives decides between pack and unpack.
            let list = scope.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            let (folders, archives): (i64, i64) = conn
                .query_row(&format!("SELECT COALESCE(SUM(kind=0), 0), COALESCE(SUM(kind<>0), 0) FROM galleries WHERE id IN ({list})"), [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap_or((0, 0));
            // Pack folders, unpack archives; a selection of both asks which (Tools → Pack / unpack's window).
            let galleries = |n: i64| if n == 1 { "gallery".to_string() } else { format!("{n} galleries") };
            let pack_entry: (i32, String, bool, &str) = match (folders, archives) {
                (f, 0) => (12, format!("Pack {}", galleries(f)), f > 0, "Into one archive each (.cbz or .zip, as Tools → Pack / unpack says), verified before the folder goes to the holding area"),
                (0, a) => (13, format!("Unpack {}", galleries(a)), true, "Into a folder each, verified before the archive goes to the holding area"),
                (f, a) => (18, format!("Pack / unpack ({f} folders, {a} archives)"), true, "Asks whether to pack the folders, unpack the archives, or both"),
            };
            // The workflow's order first: look up, then duplicates and newer versions, then doubled pages.
            let tools: Vec<(i32, String, bool, &str)> = vec![
                (16, "Look up online".into(), true, "Queues them for the online metadata lookup and starts it"),
                (10, "Duplicate galleries".into(), true, "Galleries anywhere in the library with the same files (names and sizes) or a look-alike cover, and newer versions of these (Dupe Checker)"),
                (17, "Doubled pages".into(), true, "Pages in a gallery more than once: checks these now, lists them with any copies, and says why one is not listed (Dupe Checker → Doubled pages)"),
                (11, "Check file extensions".into(), true, "Reads the first bytes of each page to find files with the wrong extension"),
                pack_entry,
                (14, "Export copies with metadata".into(), true, "Copies with ComicInfo.xml and info.json to a folder you choose; the originals are not touched"),
                (15, "Export tags and progress".into(), true, "A JSON file with the tags, favorites, ratings and progress of these galleries"),
            ];
            for (n, label, enabled, hint) in tools {
                if ui.add_enabled(enabled, egui::Button::new(label)).on_hover_text(hint).clicked() {
                    act = n;
                    ui.close();
                }
            }
            // Last, apart from the rest, against slips.
            ui.separator();
            let (updates, updates_on) = self.updates_label(&scope);
            let updates = if scope.len() == 1 { updates.to_string() } else { format!("{updates} for {} galleries", scope.len()) };
            if ui.button(updates).on_hover_text(crate::tools::UPDATES_TIP).clicked() {
                act = if updates_on { 20 } else { 19 };
                ui.close();
            }
            if !updates_on {
                let menu = ui.menu_button("How to update", |ui| self.update_way_menu(ui, &scope));
                menu.response.on_hover_text(crate::tools::UPDATE_WAY_TIP);
                if let Some(Some(way)) = menu.inner {
                    update_way = Some(way);
                    ui.close();
                }
            }
            let all_hidden = scope.iter().all(|id| self.tools.hidden_ids.contains(id));
            let hide = if all_hidden { "Unhide" } else { "Hide" };
            if scope.len() > 1 {
                let resp = ui.button(format!("Group {} galleries", scope.len())).on_hover_text(crate::groups_ui::TOGETHER_TIP);
                if crate::keys::KeyTip::key_tip(resp, &self.bindings, Action::GroupGalleries).clicked() {
                    act = 22;
                    ui.close();
                }
            }
            if scope.iter().any(|id| self.groups.of(*id).is_some()) && ui.button("Ungroup").on_hover_text(crate::groups_ui::UNGROUP_TIP).clicked() {
                act = 23;
                ui.close();
            }
            let hide = if scope.len() == 1 { hide.to_string() } else { format!("{hide} {} galleries", scope.len()) };
            let resp = ui
                .button(hide)
                .on_hover_text("Hidden galleries are left out of the library and the Dupe Checker, and passed over while reading. Nothing is moved or deleted; View → Show hidden galleries shows them grayed out");
            if crate::keys::KeyTip::key_tip(resp, &self.bindings, Action::HideGallery).clicked() {
                act = if all_hidden { 8 } else { 7 };
                ui.close();
            }
            let del = if scope.len() == 1 { "Delete".to_string() } else { format!("Delete {} galleries", scope.len()) };
            if ui.button(egui::RichText::new(del).color(egui::Color32::from_rgb(240, 120, 100))).on_hover_text("Removes it from disk and from the library, after asking: to the Recycle Bin, or on a network share as Tools → Delete queue says").clicked() {
                act = 5;
                ui.close();
            }
        });
        let ctx = resp.ctx.clone();
        if update_way.is_some() {
            act = 21;
        }
        match act {
            1 => self.open_gallery(idx),
            2 => self.open_folder(gid),
            3 => {
                if let Some(path) = self.gallery_path(gid) {
                    resp.ctx.copy_text(path.display().to_string());
                }
            }
            4 => {
                self.selected = Some(idx);
                self.org.show_details = true;
            }
            10 => {
                self.check_dupes(&ctx, Some(scope));
            }
            17 => self.check_doubles(scope),
            6 => self.reset_page(&ctx, scope),
            5 => self.ask_delete(scope),
            7 | 8 => self.hide_ids(&ctx, scope, act == 7),
            22 => self.group_galleries(&ctx, vec![scope], None),
            23 => self.ungroup(&ctx, scope),
            19 | 20 => self.set_updates(&ctx, scope, act == 20),
            21 => self.set_update_way(&ctx, scope, update_way.flatten()),
            11 => {
                self.check_extensions(&ctx, Some(scope));
                self.open_tool(crate::tools::Tab::Problems);
            }
            12 | 13 => {
                self.pack_ids(&ctx, scope, act == 12);
                self.open_tool(crate::tools::Tab::Pack);
            }
            // Folders and archives together: asked which (crate::tools::pack_choice_window).
            18 => self.tools.pack_choice = Some(scope),
            14 | 15 => {
                if act == 14 {
                    self.export_copies(&ctx, scope);
                } else {
                    self.export_data(&ctx, Some(scope));
                }
                // Progress and the result show in the Tools window.
                if self.tools.busy {
                    self.open_tool(crate::tools::Tab::Backup);
                }
            }
            16 => self.lookup_ids(&ctx, scope),
            _ => {}
        }
    }
}

/// Open a file with the operating system's default application (kept off its recent-files list).
pub(crate) fn open_external(path: &Path) {
    crate::dialogs::open_external(path)
}

/// Whether continuous mode enlarges narrow pages to the column width.
fn cont_fill(fit: Fit) -> bool {
    !matches!(fit, Fit::Original | Fit::Screen)
}

impl Reader {
    /// Where the open gallery lives on disk.
    pub fn location(&self) -> String {
        self.sources
            .first()
            .map(|s| s.gallery.display().to_string())
            .unwrap_or_default()
    }
}

const UV: Rect = Rect {
    min: egui::pos2(0.0, 0.0),
    max: egui::pos2(1.0, 1.0),
};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let _on = app
        .reader
        .as_ref()
        .map(|r| pandeh_core::log::on_gallery(r.g.id));
    let ctx = ui.ctx().clone();
    // Opened again at the start (Remember your place), in fullscreen as it was.
    if std::mem::take(&mut app.place.fullscreen) && !app.fullscreen {
        app.fullscreen = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
    }
    if !app.fullscreen {
        menu_bar(app, ui);
        status_bar(app, ui);
        anim_bar(app, ui);
    }
    if app.reader.as_ref().is_some_and(|r| r.grid) {
        page_grid(app, ui);
        return;
    }
    if app.strip && !app.strip_hover {
        page_strip(app, ui, None);
    }
    let mut view_rect = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Color32::from_gray(12)))
        .show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            view_rect = Some(rect);
            let ppp = ctx.pixels_per_point();
            let view_px = (
                (rect.width() * ppp).round().max(1.0) as u32,
                (rect.height() * ppp).round().max(1.0) as u32,
            );
            let chrome_px =
                ((ctx.content_rect().height() * ppp).round() as u32).saturating_sub(view_px.1);
            let time = ui.input(|i| i.time);
            let Some(mut r) = app.reader.take() else {
                return;
            };
            // The animation's own clock: runs at the chosen speed while playing, and starts over
            // (playing) on another page.
            if r.anim.page != r.page {
                r.anim = AnimClock {
                    page: r.page,
                    ..AnimClock::default()
                };
            }
            if let (true, Some(last)) = (r.anim.playing, r.anim.last) {
                r.anim.t += (time - last).max(0.0) * app.anim_speed as f64;
            }
            r.anim.last = Some(time);
            let clock = r.anim;

            // Follow window resizes once the size settles, so a drag does not re-decode every frame.
            if view_px != r.view {
                if r.view == (0, 0) {
                    r.view = view_px;
                } else if r.view_candidate.0 != view_px {
                    r.view_candidate = (view_px, Instant::now());
                    ctx.request_repaint_after(Duration::from_millis(130));
                } else if r.view_candidate.1.elapsed() >= Duration::from_millis(120) {
                    r.view = view_px;
                } else {
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
            }
            if r.view == view_px {
                r.chrome = chrome_px;
            }

            let painter = ui.painter_at(rect);
            let mut overflow = egui::Vec2::ZERO;
            let mut next_frame: Option<f32> = None;
            let mut drew_any = false;
            r.shown_exact = true;

            if app.mode == Mode::Continuous {
                // A column of pages; `page` + `cont_off` say what is at the top of the view.
                let col = rect.width() * r.zoom.clamp(0.2, 1.0);
                r.cont_fill = cont_fill(app.fit);
                let n = r.pages.len();
                r.cont_off += std::mem::take(&mut r.cont_scroll);
                while r.cont_off < 0.0 && r.page > 0 {
                    r.page -= 1;
                    r.cont_off += r.cont_height(r.page, col, ppp);
                }
                while r.page + 1 < n && r.cont_off >= r.cont_height(r.page, col, ppp) {
                    r.cont_off -= r.cont_height(r.page, col, ppp);
                    r.page += 1;
                }
                r.cont_off = r.cont_off.max(0.0);
                r.at_start = r.page == 0 && r.cont_off <= 0.5;
                // Do not scroll past the bottom of the last page.
                let mut below = 0.0;
                let mut reached_last = false;
                for i in r.page..n {
                    below += r.cont_height(i, col, ppp);
                    reached_last = i + 1 == n;
                    if below - r.cont_off > rect.height() + 1.0 {
                        break;
                    }
                }
                r.at_end = reached_last && below - r.cont_off <= rect.height() + 1.0;
                if r.at_end {
                    r.cont_off = r.cont_off.min((below - rect.height()).max(0.0));
                }
                let mut y = rect.top() - r.cont_off;
                let mut visible = Vec::new();
                let mut i = r.page;
                while i < n && y < rect.bottom() {
                    let h = r.cont_height(i, col, ppp);
                    let w = match r.dims[i] {
                        Some((pw, _)) if !r.cont_fill => col.min(pw as f32 / ppp),
                        _ => col,
                    };
                    if i == r.page {
                        r.shown_scale = r.dims[i].map_or(0.0, |(pw, _)| w * ppp / pw.max(1) as f32);
                    }
                    let min = egui::pos2(
                        ((rect.center().x - w / 2.0) * ppp).round() / ppp,
                        (y * ppp).round() / ppp,
                    );
                    let page_rect = Rect::from_min_size(min, egui::vec2(w, h));
                    visible.push(i);
                    match r.texture(app, i) {
                        Some((tex, exact)) => {
                            let (id, next) = tex.at(clock, app.anim_speed, app.anim_browser_timing);
                            painter.image(id, page_rect, UV, Color32::WHITE);
                            next_frame = next_frame.into_iter().chain(next).reduce(f32::min);
                            r.shown_exact &= exact;
                            drew_any = true;
                        }
                        None => {
                            painter.rect_filled(page_rect.shrink(2.0), 0.0, Color32::from_gray(22));
                            r.shown_exact = false;
                        }
                    }
                    y += h;
                    i += 1;
                }
                r.visible = visible;
            } else {
                // One page, or a spread of two side by side.
                let pages: Vec<usize> = match app.mode {
                    Mode::Double => {
                        let (a, b) = r.spread(r.page);
                        let mut v = vec![a];
                        v.extend(b);
                        if app.rtl {
                            v.reverse();
                        }
                        v
                    }
                    _ => vec![r.page],
                };
                let cell_px = if app.mode == Mode::Double {
                    ((view_px.0 / 2).max(1), view_px.1)
                } else {
                    view_px
                };
                // Size of each page on screen; a page that is not loaded yet takes no room.
                let sizes: Vec<Option<egui::Vec2>> = pages
                    .iter()
                    .map(|&i| {
                        r.texture(app, i).map(|(tex, _)| {
                            let (w, h) =
                                fit_size_in(tex.orig.0, tex.orig.1, cell_px, app.fit, r.chrome);
                            egui::vec2(w as f32, h as f32) / ppp * r.zoom
                        })
                    })
                    .collect();
                let total = egui::vec2(
                    sizes.iter().flatten().map(|s| s.x).sum(),
                    sizes.iter().flatten().map(|s| s.y).fold(0.0, f32::max),
                );
                r.shown_scale = pages
                    .iter()
                    .zip(&sizes)
                    .find_map(|(&i, s)| Some(s.as_ref()?.x * ppp / r.dims[i]?.0.max(1) as f32))
                    .unwrap_or(0.0);
                overflow = (total - rect.size()).max(egui::Vec2::ZERO);
                r.pan = r.pan.clamp(egui::Vec2::ZERO, overflow);
                let mut x = if overflow.x > 0.0 {
                    rect.min.x - r.pan.x
                } else {
                    rect.center().x - total.x / 2.0
                };
                for (&i, size) in pages.iter().zip(&sizes) {
                    let Some(size) = size else {
                        r.shown_exact = false;
                        continue;
                    };
                    let y = if overflow.y > 0.0 {
                        rect.min.y - r.pan.y
                    } else {
                        rect.center().y - size.y / 2.0
                    };
                    // Snap to the pixel grid so a fitted page maps 1:1 onto the screen.
                    let min = egui::pos2((x * ppp).round() / ppp, (y * ppp).round() / ppp);
                    let (tex, exact) = r.texture(app, i).unwrap();
                    let (id, next) = tex.at(clock, app.anim_speed, app.anim_browser_timing);
                    painter.image(id, Rect::from_min_size(min, *size), UV, Color32::WHITE);
                    next_frame = next_frame.into_iter().chain(next).reduce(f32::min);
                    r.shown_exact &= exact;
                    drew_any = true;
                    x += size.x;
                }
                let mut sorted = pages.clone();
                sorted.sort_unstable();
                r.visible = sorted;
            }

            if let Some(wait) = next_frame {
                ctx.request_repaint_after(Duration::from_secs_f32(wait.max(0.005)));
            }
            if r.shown_exact && drew_any && r.first_shown.is_none() {
                r.first_shown = Some(r.opened.elapsed());
            }
            if !drew_any {
                r.shown_exact = false;
                let cur = r.key(r.page);
                let video = r.is_video(r.page);
                let msg = match app.loader.error(&cur) {
                    _ if video && r.g.kind == pandeh_core::scan::KIND_ARCHIVE => {
                        "Video page\nUnpack this gallery to play it".to_string()
                    }
                    _ if video => format!(
                        "Video: {}\nPress Enter to play it in the system player",
                        r.pages[r.page].filename
                    ),
                    Some(e) if app.offline.contains(&r.g.root_id) => {
                        format!("Library offline\n{e}")
                    }
                    Some(e) => format!("Cannot show this page\n{e}"),
                    None => String::new(),
                };
                if msg.is_empty() {
                    // Only show a spinner if loading is taking noticeably long.
                    if r.opened.elapsed() > Duration::from_millis(250) {
                        ui.put(
                            Rect::from_center_size(rect.center(), egui::vec2(32.0, 32.0)),
                            crate::widgets::Spinner::new(),
                        );
                    }
                    ctx.request_repaint_after(Duration::from_millis(50));
                } else {
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        msg,
                        crate::widgets::font(15.0),
                        Color32::from_gray(190),
                    );
                }
            }
            // Stopped at the start or end: wait for every key to be let go, and say so.
            let message = match r.end_stop {
                Some((p, ..)) if p != r.page => {
                    r.end_stop = None;
                    None
                }
                Some((p, released, forward)) => {
                    if !released && ui.input(|i| i.keys_down.is_empty() && !i.pointer.any_down()) {
                        r.end_stop = Some((p, true, forward));
                    }
                    ctx.request_repaint_after(Duration::from_millis(50));
                    Some(if forward {
                        "End of the gallery: press again for the next one"
                    } else {
                        "Start of the gallery: press again for the previous one"
                    })
                }
                None => None,
            };
            let osd_on = app.osd.corner.is_some() && (app.fullscreen || app.osd.windowed);
            if osd_on {
                // Brief: from the gallery's opening or the last page turn, then faded out
                // (shown in full while it has something to say).
                if r.osd_since.0 != r.page {
                    r.osd_since = (r.page, Instant::now());
                }
                let alpha = if app.osd.brief && message.is_none() {
                    let t = r.osd_since.1.elapsed().as_secs_f32();
                    if t < OSD_STAYS + OSD_FADES {
                        ctx.request_repaint_after(Duration::from_millis(if t < OSD_STAYS {
                            ((OSD_STAYS - t) * 1000.0) as u64 + 1
                        } else {
                            30
                        }));
                    }
                    (1.0 - (t - OSD_STAYS) / OSD_FADES).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                if message.is_some() {
                    // Faded back in from here when the stop is over.
                    r.osd_since = (r.page, Instant::now());
                }
                paint_osd(app, &r, &painter, rect, alpha, message);
            } else if let Some(text) = message {
                osd_message(&painter, rect, text);
            }
            if app.fullscreen && !osd_on {
                let label = format!("{} / {}", r.page + 1, r.pages.len());
                painter.text(
                    rect.right_bottom() - egui::vec2(10.0, 8.0),
                    Align2::RIGHT_BOTTOM,
                    label,
                    crate::widgets::font(12.0),
                    Color32::from_white_alpha(90),
                );
            }

            r.plan(app);
            r.sync_textures(app, &ctx);

            // Mouse: clicks turn pages, drag to pan, wheel to flip or scroll. Only on the page
            // itself: the bars and menus around it keep their own clicks.
            let resp = ui.interact(
                rect,
                egui::Id::unique("reader-page"),
                Sense::click_and_drag(),
            );
            let mut actions: Vec<Action> = Vec::new();
            let continuous = app.mode == Mode::Continuous;
            if resp.dragged() {
                if continuous {
                    r.cont_scroll -= resp.drag_delta().y;
                } else {
                    r.pan = (r.pan - resp.drag_delta()).clamp(egui::Vec2::ZERO, overflow);
                }
            }
            if app.click_turns {
                // Left click back, right click forward, anywhere on the page. (No double-click
                // fullscreen here: its first click would already have turned back; Enter does it.)
                if resp.clicked() {
                    actions.push(Action::PrevPage);
                }
                if resp.secondary_clicked() {
                    actions.push(Action::NextPage);
                }
            } else if resp.double_clicked() {
                actions.push(Action::ToggleFullscreen);
            } else if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let mut t = (pos.x - rect.min.x) / rect.width();
                    // Right-to-left: the left side is "forward".
                    if app.rtl && !continuous {
                        t = 1.0 - t;
                    }
                    if t < 0.33 {
                        actions.push(Action::PrevPage);
                    } else if t > 0.67 {
                        actions.push(Action::NextPage);
                    }
                }
            }
            if !app.click_turns && resp.secondary_clicked() {
                actions.push(Action::Back);
            }
            let (wheel, zoom, ctrl) =
                ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.modifiers.command));
            if zoom != 1.0 {
                r.zoom = (r.zoom * zoom).clamp(0.1, 16.0);
            } else if wheel != 0.0 && !ctrl && resp.contains_pointer() {
                if continuous {
                    r.cont_scroll -= wheel;
                } else if overflow.y > 0.0
                    && ((wheel < 0.0 && r.pan.y < overflow.y - 0.5)
                        || (wheel > 0.0 && r.pan.y > 0.5))
                {
                    r.pan.y = (r.pan.y - wheel).clamp(0.0, overflow.y);
                    r.wheel = 0.0;
                } else {
                    r.wheel += wheel;
                    if r.wheel.abs() >= 30.0 {
                        actions.push(if r.wheel < 0.0 {
                            Action::NextPage
                        } else {
                            Action::PrevPage
                        });
                        r.wheel = 0.0;
                    }
                }
            }
            if r.cont_scroll != 0.0 {
                ctx.request_repaint();
            }

            // Keyboard, unless a text box has it.
            let mut goto_target: Option<usize> = None;
            if let Some(text) = &mut r.goto {
                let mut close = false;
                let mut open = true;
                egui::Window::new("Go to page")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                    .show(&ctx, |ui| {
                        ui.horizontal(|ui| {
                            let edit = ui.add(
                                egui::TextEdit::singleline(text)
                                    .desired_width(70.0)
                                    .hint_text("page"),
                            );
                            edit.request_focus();
                            ui.label(format!("of {}", r.pages.len()));
                        });
                        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            goto_target = text
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .map(|p| p.saturating_sub(1));
                            close = true;
                        }
                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            close = true;
                        }
                    });
                if close || !open {
                    r.goto = None;
                }
            } else if app.org.quick_tag.is_none() && !app.shortcuts.open {
                actions.extend(app.bindings.triggered(&ctx, Scope::Reader));
            }
            // On a video page, Enter plays it instead of toggling fullscreen.
            if r.is_video(r.page)
                && r.g.kind != pandeh_core::scan::KIND_ARCHIVE
                && actions.contains(&Action::ToggleFullscreen)
            {
                actions.retain(|a| *a != Action::ToggleFullscreen);
                open_external(&r.sources[r.page].gallery.join(&r.sources[r.page].name));
            }
            // Slideshow: turn the page when its time comes.
            if let Some(next) = app.slideshow {
                let now = Instant::now();
                if now >= next {
                    actions.push(Action::NextPage);
                    app.slideshow =
                        Some(now + Duration::from_secs_f32(app.tools.slideshow_secs.max(0.5)));
                }
                ctx.request_repaint_after(app.slideshow.unwrap().saturating_duration_since(now));
            }

            let view_pts = rect.size();
            app.reader = Some(r);
            if let Some(p) = goto_target {
                app.go_to_page(p);
            }
            for a in actions {
                app.reader_action(&ctx, a, view_pts, overflow);
                ctx.request_repaint();
            }
            // Continuous scrolling changes the current page without an action.
            app.save_progress();
            app.reader_view = (view_pts, overflow);
            progress_bar(app, ui, rect);
        });
    if let (true, true, Some(view)) = (app.strip, app.strip_hover, view_rect) {
        hover_strip(app, ui, view);
    }

    // Damaged or mislabeled files noticed while decoding go to the Problems list.
    let found = app.loader.take_problems();
    if !found.is_empty() {
        app.tools_invalidate();
        app.worker.run(move |conn| {
            for ((gid, idx), kind, detail) in found {
                let _ = pandeh_core::problems::record(conn, gid, idx, kind, &detail);
            }
        });
    }

    // Lazily discovered page dimensions go into the index.
    let sizes = app.loader.take_sizes();
    if !sizes.is_empty() {
        app.worker.run(move |conn| {
            for ((gid, idx), (w, h)) in sizes {
                let _ = pandeh_core::query::set_page_size(conn, gid, idx, w, h);
            }
        });
    }
}

fn kb(bytes: i64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1 << 20) as f64)
    } else {
        format!("{} KB", (bytes + 512) / 1024)
    }
}

/// Bottom bar: page number, file info, and menus for fit, scaling and reading mode.
fn menu_item(
    ui: &mut egui::Ui,
    keys: &crate::keys::Bindings,
    on: bool,
    label: &str,
    action: Action,
    act: &mut Option<Action>,
) {
    if crate::keys::KeyTip::key_tip(ui.selectable_label(on, label), keys, action).clicked() {
        *act = Some(action);
        ui.close();
    }
}

/// The key action that selects a fit mode, for the fit modes that have one.
fn fit_action(f: Fit) -> Option<Action> {
    match f {
        Fit::ScreenAll => Some(Action::FitScreen),
        Fit::Width => Some(Action::FitWidth),
        Fit::Height => Some(Action::FitHeight),
        Fit::Original => Some(Action::OriginalSize),
        _ => None,
    }
}

/// One line of menus along the top of the windowed reader.
fn menu_bar(app: &mut App, ui: &mut egui::Ui) {
    let Some(r) = &app.reader else { return };
    let (favorite, unread) = (r.g.favorite, !r.g.finished && r.g.last_read_at.is_none());
    let (chapters, current_chapter) = (
        r.chapters.clone(),
        pandeh_core::chapters::at(&r.chapters, r.page),
    );
    let mut jump: Option<usize> = None;
    let mut act: Option<Action> = None;
    let mut set_fit: Option<Fit> = None;
    let mut set_filter: Option<pandeh_core::decode::Filter> = None;
    let mut set_upscaler: Option<Upscaler> = None;
    let mut set_bar: Option<ProgressBar> = None;
    let mut details = false;
    let mut own_window = false;
    egui::Panel::top("reader_menu").show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.button("Library").on_hover_text(app.bindings.with_key("Back to library", Action::Back)).clicked() {
                act = Some(Action::Back);
            }
            if ui
                .selectable_label(app.reader_window, "Own window")
                .on_hover_text("Read in a window of its own, to put on another monitor while the library stays in the main window (Settings → Reader); click again to read in the main window")
                .clicked()
            {
                own_window = true;
            }
            ui.menu_button("View", |ui| {
                for f in Fit::ALL {
                    let resp = ui.selectable_label(app.fit == f, f.label());
                    let resp = match fit_action(f) { Some(a) => crate::keys::KeyTip::key_tip(resp, &app.bindings, a), None => resp };
                    if resp.clicked() {
                        set_fit = Some(f);
                        ui.close();
                    }
                }
                ui.separator();
                menu_item(ui, &app.bindings, app.mode == Mode::Single, "Single page", Action::SinglePage, &mut act);
                menu_item(ui, &app.bindings, app.mode == Mode::Double, "Double page", Action::DoublePage, &mut act);
                menu_item(ui, &app.bindings, app.mode == Mode::Continuous, "Continuous scroll", Action::Continuous, &mut act);
                ui.separator();
                menu_item(ui, &app.bindings, app.rtl, "Right to left", Action::ToggleRtl, &mut act);
                menu_item(ui, &app.bindings, app.strip, "Page thumbnail strip", Action::PageStrip, &mut act);
                menu_item(ui, &app.bindings, app.reader.as_ref().is_some_and(|r| r.grid), "All pages as thumbnails", Action::PageGrid, &mut act);
                menu_item(ui, &app.bindings, app.slideshow.is_some(), "Slideshow", Action::Slideshow, &mut act);
                ui.menu_button("Progress bar", |ui| {
                    for b in ProgressBar::ALL {
                        if ui.selectable_label(app.progress_bar == b, b.label()).clicked() {
                            set_bar = Some(b);
                            ui.close();
                        }
                    }
                });
                menu_item(ui, &app.bindings, false, "Fullscreen", Action::ToggleFullscreen, &mut act);
                ui.separator();
                menu_item(ui, &app.bindings, false, "Zoom in", Action::ZoomIn, &mut act);
                menu_item(ui, &app.bindings, false, "Zoom out", Action::ZoomOut, &mut act);
            });
            ui.menu_button("Scaling", |ui| {
                for f in pandeh_core::decode::Filter::ALL {
                    if ui.selectable_label(app.filter == f, f.label()).clicked() {
                        set_filter = Some(f);
                        ui.close();
                    }
                }
                ui.separator();
                for (i, u) in Upscaler::ALL.into_iter().enumerate() {
                    let installed = i == 0 || app.upscalers_found[i];
                    let label = if installed { u.label().to_string() } else { format!("{} (install in Settings)", u.label()) };
                    if ui.add_enabled(installed, egui::Button::selectable(app.upscaler == u, label)).clicked() {
                        set_upscaler = Some(u);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Go", |ui| {
                menu_item(ui, &app.bindings, false, "Go to page", Action::GoToPage, &mut act);
                menu_item(ui, &app.bindings, false, "First page", Action::FirstPage, &mut act);
                menu_item(ui, &app.bindings, false, "Last page", Action::LastPage, &mut act);
                if !chapters.is_empty() {
                    ui.separator();
                    menu_item(ui, &app.bindings, false, "Next chapter", Action::NextChapter, &mut act);
                    menu_item(ui, &app.bindings, false, "Previous chapter", Action::PrevChapter, &mut act);
                    chapter_list(ui, &chapters, current_chapter, &mut jump);
                }
                ui.separator();
                menu_item(ui, &app.bindings, false, "Next gallery", Action::NextGallery, &mut act);
                menu_item(ui, &app.bindings, false, "Previous gallery", Action::PrevGallery, &mut act);
                menu_item(ui, &app.bindings, false, "Random gallery", Action::RandomGallery, &mut act);
            });
            ui.menu_button("Gallery", |ui| {
                menu_item(ui, &app.bindings, favorite, "Favorite", Action::ToggleFavorite, &mut act);
                menu_item(ui, &app.bindings, false, if unread { "Mark read" } else { "Mark unread" }, Action::ToggleUnread, &mut act);
                menu_item(ui, &app.bindings, false, "Add a tag", Action::QuickTag, &mut act);
                menu_item(ui, &app.bindings, false, "Open folder", Action::OpenFolder, &mut act);
                ui.separator();
                let hidden = app.reader.as_ref().is_some_and(|r| app.tools.hidden_ids.contains(&r.g.id));
                menu_item(ui, &app.bindings, false, if hidden { "Unhide" } else { "Hide" }, Action::HideGallery, &mut act);
                menu_item(ui, &app.bindings, false, "Mark for deletion", Action::MarkDelete, &mut act);
            });
            if ui.button("Tools").on_hover_text(app.bindings.with_key("Tools", Action::Tools)).clicked() {
                act = Some(Action::Tools);
            }
            if ui.button("Settings").clicked() {
                details = true;
            }
            if ui.button("Help").on_hover_text(app.bindings.with_key("Help", Action::Help)).clicked() {
                app.open_help("reader");
            }
        });
    });
    let ctx = ui.ctx().clone();
    if own_window {
        let on = !app.reader_window;
        app.set_reader_window(on);
    }
    if details {
        app.tools.settings_open = !app.tools.settings_open;
    }
    if let Some(b) = set_bar {
        app.set_progress_bar(b);
    }
    if let Some(f) = set_fit {
        app.set_fit(f);
    }
    if let Some(f) = set_filter {
        app.filter = f;
        app.save_setting("scale_filter", f.id().to_string());
    }
    if let Some(u) = set_upscaler {
        app.upscaler = u;
        app.save_setting("upscaler", u.id().to_string());
    }
    if let Some(p) = jump {
        app.go_to_page(p);
    }
    if let Some(a) = act {
        let (view, overflow) = app.reader_view;
        app.reader_action(&ctx, a, view, overflow);
    }
}

/// The gallery's chapters to pick from, the one being read marked; `jump` gets the first
/// page (from 0) of the one clicked.
fn chapter_list(
    ui: &mut egui::Ui,
    chapters: &[pandeh_core::chapters::Chapter],
    current: Option<usize>,
    jump: &mut Option<usize>,
) {
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .show(ui, |ui| {
            for (i, c) in chapters.iter().enumerate() {
                let title = if c.title.is_empty() {
                    format!("Chapter {}", i + 1)
                } else {
                    c.title.clone()
                };
                if ui
                    .selectable_label(
                        current == Some(i),
                        format!("{title}  ·  {}-{}", c.first, c.last),
                    )
                    .clicked()
                {
                    *jump = Some((c.first - 1).max(0) as usize);
                    ui.close();
                }
            }
        });
}

fn status_bar(app: &mut App, ui: &mut egui::Ui) {
    let Some(r) = &app.reader else { return };
    let page = &r.pages[r.page];
    let shown = match r.visible.as_slice() {
        [a, .., b] if app.mode == Mode::Double => format!("{}-{}", a + 1, b + 1),
        _ => (r.page + 1).to_string(),
    };
    let total = r.pages.len();
    // Basic file info for the current page.
    // A long file name is shortened in the middle (its start and extension kept), so the
    // buttons after it stay on screen in a narrow window; the whole name is on hover.
    let file_name = page
        .filename
        .rsplit('/')
        .next()
        .unwrap_or(&page.filename)
        .to_string();
    let mut info = vec![short_name(&file_name, 40)];
    if let Some((w, h)) = r.dims[r.page] {
        info.push(format!("{w}×{h}"));
    }
    info.push(kb(page.size_bytes));
    let cur = r.key(r.page);
    if let Some(f) = r
        .textures
        .iter()
        .find(|(k, _)| k.0 == cur)
        .and_then(|(_, t)| t.format)
    {
        info.push(f.name().to_string());
    }
    if r.shown_scale > 0.0 {
        info.push(format!("{:.0}%", r.shown_scale * 100.0));
    }
    let title = app.shown_title(&r.g);
    let flags = (
        r.g.favorite,
        r.g.rating,
        app.tools.queued_ids.contains(&r.g.id),
        app.tools.hidden_ids.contains(&r.g.id),
    );
    let (chapters, current_chapter) = (
        r.chapters.clone(),
        pandeh_core::chapters::at(&r.chapters, r.page),
    );
    let mut jump: Option<usize> = None;

    let mut goto = false;
    let mut set_fit: Option<Fit> = None;
    let mut set_filter: Option<pandeh_core::decode::Filter> = None;
    let mut set_upscaler: Option<Upscaler> = None;
    let mut set_mode: Option<Mode> = None;
    let mut toggle: Option<Action> = None;
    let mut install: Option<Upscaler> = None;
    let status = app.status.clone();
    let mut clear_status = false;
    egui::Panel::bottom("reader_status").show(ui, |ui| {
        ui.horizontal(|ui| {
            let number = egui::Label::new(egui::RichText::new(format!("{shown} / {total}")).strong()).sense(Sense::click());
            goto = ui.add(number).on_hover_text(app.bindings.with_key("Go to page", Action::GoToPage)).clicked();
            ui.separator();
            // The chapter being read (Koakuma's chapter marks), and the others to pick from.
            if !chapters.is_empty() {
                let name = match current_chapter {
                    Some(i) if !chapters[i].title.is_empty() => short_name(&chapters[i].title, 32),
                    Some(i) => format!("Chapter {}", i + 1),
                    None => "Chapters".to_string(),
                };
                let keys: Vec<String> = [Action::PrevChapter, Action::NextChapter].into_iter().filter_map(|a| app.bindings.key(a)).collect();
                ui.menu_button(name, |ui| {
                    if !keys.is_empty() {
                        ui.weak(format!("Previous / next chapter: {}", keys.join(" / ")));
                        ui.separator();
                    }
                    chapter_list(ui, &chapters, current_chapter, &mut jump);
                });
                ui.separator();
            }
            let info_label = ui.label(info.join(" · "));
            if file_name.chars().count() > 40 {
                info_label.on_hover_text(&file_name);
            }
            ui.separator();

            ui.menu_button(app.fit.label(), |ui| {
                for f in Fit::ALL {
                    let resp = ui.selectable_label(app.fit == f, f.label());
                    let resp = match fit_action(f) { Some(a) => crate::keys::KeyTip::key_tip(resp, &app.bindings, a), None => resp };
                    if resp.clicked() {
                        set_fit = Some(f);
                        ui.close();
                    }
                }
                let zoom: Vec<String> = [Action::ZoomIn, Action::ZoomOut].into_iter().filter_map(|a| app.bindings.key(a)).collect();
                if !zoom.is_empty() {
                    ui.separator();
                    ui.weak(format!("Zoom: {}", zoom.join(" / ")));
                }
            });
            let scaling = if app.upscaler == Upscaler::None { app.filter.label().to_string() } else { format!("{} + {}", app.upscaler.label(), app.filter.label()) };
            ui.menu_button(scaling, |ui| {
                ui.weak("Resampling filter");
                for f in pandeh_core::decode::Filter::ALL {
                    if ui.selectable_label(app.filter == f, f.label()).clicked() {
                        set_filter = Some(f);
                        ui.close();
                    }
                }
                ui.separator();
                ui.weak("Neural upscaling, used when a page is enlarged");
                for (i, u) in Upscaler::ALL.into_iter().enumerate() {
                    let installed = u == Upscaler::None || app.upscalers_found[i];
                    ui.horizontal(|ui| {
                        if ui.add_enabled(installed, egui::Button::selectable(app.upscaler == u, u.label())).clicked() {
                            set_upscaler = Some(u);
                            ui.close();
                        }
                        if !installed {
                            if app.installing == Some(u) {
                                crate::widgets::spinner(ui);
                                ui.weak("downloading…");
                            } else if ui.add_enabled(app.installing.is_none(), egui::Button::new("Install")).on_hover_text("Downloads this program from its GitHub release page and unpacks it into the app data folder").clicked() {
                                install = Some(u);
                            }
                        }
                    });
                }
            });
            let mode = match app.mode {
                Mode::Single => "Single page",
                Mode::Double => "Double page",
                Mode::Continuous => "Continuous",
            };
            ui.menu_button(mode, |ui| {
                for (m, label, a) in [(Mode::Single, "Single page", Action::SinglePage), (Mode::Double, "Double page", Action::DoublePage), (Mode::Continuous, "Continuous scroll", Action::Continuous)] {
                    if crate::keys::KeyTip::key_tip(ui.selectable_label(app.mode == m, label), &app.bindings, a).clicked() {
                        set_mode = Some(m);
                        ui.close();
                    }
                }
                ui.separator();
                for (on, label, a) in [
                    (app.rtl, "Right to left", Action::ToggleRtl),
                    (app.strip, "Page thumbnail strip", Action::PageStrip),
                    (app.reader.as_ref().is_some_and(|r| r.grid), "All pages as thumbnails", Action::PageGrid),
                    (app.slideshow.is_some(), "Slideshow", Action::Slideshow),
                    (app.fullscreen, "Fullscreen", Action::ToggleFullscreen),
                ] {
                    if crate::keys::KeyTip::key_tip(ui.selectable_label(on, label), &app.bindings, a).clicked() {
                        toggle = Some(a);
                        ui.close();
                    }
                }
            });

            if app.org.shuffle {
                ui.label("shuffle");
            }
            if app.slideshow.is_some() {
                ui.label("slideshow");
            }
            if let Some(u) = app.installing {
                crate::widgets::spinner(ui);
                ui.label(format!("Installing {}…", u.label()));
            } else if let Some(msg) = &status {
                clear_status = crate::activity::clear_button(ui);
                // One line, leaving room for the page's flags after it.
                let room = (ui.available_width() - 260.0).max(120.0);
                if crate::activity::one_line(ui, egui::RichText::new(msg).weak(), room) {
                    app.activity.open = !app.activity.open;
                }
            }
            if flags.2 {
                ui.colored_label(Color32::from_rgb(240, 120, 100), "marked for deletion");
            }
            if flags.3 {
                ui.weak("hidden");
            }
            if flags.0 || flags.1 > 0.0 {
                let mut parts = Vec::new();
                if flags.0 {
                    parts.push("favorite".to_string());
                }
                if flags.1 > 0.0 {
                    parts.push(format!("rated {}/5", pandeh_core::tags::rating_text(flags.1)));
                }
                ui.colored_label(crate::organize::GOLD, parts.join(" · "));
            }
            ui.separator();
            ui.add(egui::Label::new(title).truncate());
        });
    });

    let ctx = ui.ctx().clone();
    if let Some(p) = jump {
        app.go_to_page(p);
    }
    if clear_status {
        app.clear_message();
    }
    if goto {
        if let Some(r) = &mut app.reader {
            r.goto = Some(String::new());
        }
    }
    if let Some(f) = set_fit {
        app.set_fit(f);
    }
    if let Some(f) = set_filter {
        app.filter = f;
        app.save_setting("scale_filter", f.id().to_string());
    }
    if let Some(u) = set_upscaler {
        app.upscaler = u;
        app.save_setting("upscaler", u.id().to_string());
    }
    if let Some(m) = set_mode {
        app.set_mode(m);
    }
    if let Some(u) = install {
        app.install_upscaler(&ctx, u);
    }
    if let Some(a) = toggle {
        let (view, overflow) = app.reader_view;
        app.reader_action(&ctx, a, view, overflow);
    }
}

/// Thumbnails of every page along the bottom; click to jump, right-click to set the cover.
/// One page's thumbnail fitted into `rect`, asked for (nearest to `current` first) when not made yet.
fn paint_page_thumb(app: &mut App, painter: &egui::Painter, rect: Rect, i: usize, current: usize) {
    let Some(r) = app.reader.as_ref() else { return };
    let page = &r.pages[i];
    let id = (r.g.id, page.idx);
    match app.tex.get(&id, app.frame) {
        Some((tex, size)) => {
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            painter.image(
                tex,
                Rect::from_center_size(rect.center(), size * scale),
                UV,
                Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(rect, 2.0, Color32::from_gray(28));
            if !app.failed.contains(&id) {
                app.thumbs.request(ThumbRequest {
                    id,
                    fingerprint: r.g.fingerprint.clone(),
                    size: page.size_bytes,
                    mtime: page.mtime,
                    source: (*r.sources[i]).clone(),
                    order: i.abs_diff(current) as u32,
                });
            }
        }
    }
}

/// Every page as a thumbnail, with its number and file name, filling the reader:
/// click one to read on from there. Esc, Enter or the same key closes it at the
/// current page; the page keys still turn pages.
fn page_grid(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    // The library's tile size: the same slider (and Ctrl + wheel) sizes the pages here.
    let zoom = ui.input(|i| i.zoom_delta());
    if zoom != 1.0 {
        app.tile_w = (app.tile_w * zoom).clamp(110.0, 420.0);
        app.save_setting("tile_w", format!("{:.0}", app.tile_w));
    }
    egui::Panel::top("page_grid_bar").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Tile size");
            let slider =
                ui.add(egui::Slider::new(&mut app.tile_w, 110.0..=420.0).show_value(false));
            if slider.drag_stopped() || (slider.changed() && !slider.dragged()) {
                app.save_setting("tile_w", format!("{:.0}", app.tile_w));
            }
            ui.separator();
        });
    });
    let cell_w = app.tile_w.round();
    let thumb_h = (cell_w - 8.0) * 1.333;
    let cell_h = thumb_h + 44.0;
    let mut actions: Vec<Action> = Vec::new();
    if app.org.quick_tag.is_none() && !app.shortcuts.open {
        actions.extend(app.bindings.triggered(&ctx, Scope::Reader));
    }
    let mut jump: Option<usize> = None;
    let mut close = false;
    let mut view = egui::Vec2::ZERO;
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(Color32::from_gray(12))
                .inner_margin(8.0),
        )
        .show(ui, |ui| {
            view = ui.available_size();
            let Some(r) = app.reader.as_mut() else { return };
            let (n, gid, current) = (r.pages.len(), r.g.id, r.page);
            let cols = ((ui.available_width() / cell_w).floor() as usize).max(1);
            let rows = n.div_ceil(cols);
            // Opened, or the page turned: bring the current page into view.
            let follow = r.grid_shown != Some(current);
            r.grid_shown = Some(current);
            let mut area = egui::ScrollArea::vertical()
                .id_salt(("page-grid", gid))
                .auto_shrink([false, false]);
            if follow {
                let y = (current / cols) as f32 * cell_h - (ui.available_height() - cell_h) / 2.0;
                area = area.vertical_scroll_offset(y.max(0.0));
            }
            area.show_viewport(ui, |ui, viewport| {
                let origin = ui.max_rect().min;
                ui.set_width(cols as f32 * cell_w);
                ui.set_height(rows as f32 * cell_h);
                let first_row = (viewport.min.y / cell_h).floor().max(0.0) as usize;
                let last_row = ((viewport.max.y / cell_h).ceil() as usize + 1).min(rows);
                for i in (first_row * cols)..(last_row * cols).min(n) {
                    let (row, col) = (i / cols, i % cols);
                    let cell = Rect::from_min_size(
                        origin + egui::vec2(col as f32 * cell_w, row as f32 * cell_h),
                        egui::vec2(cell_w - 8.0, cell_h - 6.0),
                    );
                    let resp =
                        ui.interact(cell, egui::Id::unique(("grid", gid, i)), Sense::click());
                    let painter = ui.painter_at(cell);
                    let thumb = Rect::from_min_size(cell.min, egui::vec2(cell.width(), thumb_h));
                    paint_page_thumb(app, &painter, thumb, i, current);
                    let Some(r) = app.reader.as_ref() else { return };
                    if i == current {
                        painter.rect_stroke(
                            thumb,
                            2.0,
                            Stroke::new(2.5, ui.visuals().selection.stroke.color),
                            StrokeKind::Inside,
                        );
                    } else if resp.hovered() {
                        painter.rect_stroke(
                            thumb,
                            2.0,
                            Stroke::new(1.0, Color32::GRAY),
                            StrokeKind::Inside,
                        );
                    }
                    let strong = if i == current {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().text_color()
                    };
                    painter.text(
                        egui::pos2(cell.center().x, thumb.max.y + 3.0),
                        Align2::CENTER_TOP,
                        (i + 1).to_string(),
                        crate::widgets::font(12.5),
                        strong,
                    );
                    // The file name, as the site shows it on hover: what tells two copies apart.
                    let name = &r.pages[i].filename;
                    let short = name.rsplit(['/', '\\']).next().unwrap_or(name);
                    let galley = painter.layout(
                        short.to_string(),
                        crate::widgets::font(10.5),
                        ui.visuals().weak_text_color(),
                        cell.width(),
                    );
                    let line = egui::pos2(
                        cell.center().x - galley.size().x.min(cell.width()) / 2.0,
                        thumb.max.y + 18.0,
                    );
                    painter.with_clip_rect(cell).galley(
                        line,
                        galley,
                        ui.visuals().weak_text_color(),
                    );
                    if resp.clicked() {
                        jump = Some(i);
                    }
                    resp.on_hover_text(format!("Page {}: {name}", i + 1));
                }
            });
        });
    for a in actions {
        match a {
            Action::PageGrid | Action::Back | Action::ToggleFullscreen => close = true,
            a => app.reader_action(&ctx, a, view, egui::Vec2::ZERO),
        }
        ctx.request_repaint();
    }
    if let Some(i) = jump {
        close = true;
        app.go_to_page(i);
    }
    if close {
        if let Some(r) = app.reader.as_mut() {
            r.grid = false;
            r.grid_shown = None;
        }
    }
    app.save_progress();
}

/// The strip in "near the bottom" mode: over the bottom of the page (above the progress
/// bar) while the pointer is near the bottom or on the strip, taking no room otherwise.
fn hover_strip(app: &mut App, ui: &mut egui::Ui, view: Rect) {
    const STRIP_H: f32 = 126.0;
    let Some(r) = app.reader.as_mut() else { return };
    let bar = if app.progress_bar == ProgressBar::Off {
        0.0
    } else {
        32.0
    };
    let strip = Rect::from_min_max(
        egui::pos2(view.min.x, view.max.y - bar - STRIP_H),
        egui::pos2(view.max.x, view.max.y - bar),
    );
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let near = pointer.is_some_and(|p| view.contains(p) && view.max.y - p.y <= BAR_REACH);
    let over = r.strip_shown
        && pointer.is_some_and(|p| {
            p.x >= view.min.x && p.x <= view.max.x && p.y >= strip.min.y && p.y <= view.max.y
        });
    r.strip_shown = near || over;
    if r.strip_shown {
        page_strip(app, ui, Some(strip));
    } else if let Some(r) = app.reader.as_mut() {
        // Shown again: centered on the page then.
        r.strip_centered = None;
    }
}

fn page_strip(app: &mut App, ui: &mut egui::Ui, over: Option<Rect>) {
    const CELL_W: f32 = 74.0;
    const THUMB_H: f32 = 96.0;
    let Some(r) = app.reader.as_mut() else { return };
    let n = r.pages.len();
    let (gid, current) = (r.g.id, r.page);
    let follow = r.strip_centered != Some(current);
    r.strip_centered = Some(current);
    let mut jump: Option<usize> = None;
    let mut cover: Option<usize> = None;
    let body = |ui: &mut egui::Ui| {
        let mut area = egui::ScrollArea::horizontal()
            .id_salt("strip")
            .auto_shrink([false, false]);
        if follow {
            // Keep the current page in the middle of the strip, but no further than either end:
            // asked to scroll past the end, the strip went there and sprang back each page.
            let x = current as f32 * CELL_W - (ui.available_width() - CELL_W) / 2.0;
            let max = (n as f32 * CELL_W - ui.available_width()).max(0.0);
            area = area.horizontal_scroll_offset(x.clamp(0.0, max));
        }
        area.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            ui.set_width(n as f32 * CELL_W);
            ui.set_height(THUMB_H + 14.0);
            let first = (viewport.min.x / CELL_W).floor().max(0.0) as usize;
            let last = ((viewport.max.x / CELL_W).ceil() as usize + 2).min(n);
            for i in first..last {
                let cell = Rect::from_min_size(
                    origin + egui::vec2(i as f32 * CELL_W, 0.0),
                    egui::vec2(CELL_W - 4.0, THUMB_H + 14.0),
                );
                let resp = ui.interact(cell, egui::Id::unique(("strip", gid, i)), Sense::click());
                let painter = ui.painter_at(cell);
                let thumb_rect = Rect::from_min_size(cell.min, egui::vec2(cell.width(), THUMB_H));
                paint_page_thumb(app, &painter, thumb_rect, i, current);
                let Some(r) = app.reader.as_ref() else { return };
                let on_screen = r.visible.contains(&i);
                if on_screen {
                    painter.rect_stroke(
                        thumb_rect,
                        2.0,
                        Stroke::new(2.0, ui.visuals().selection.stroke.color),
                        StrokeKind::Inside,
                    );
                } else if resp.hovered() {
                    painter.rect_stroke(
                        thumb_rect,
                        2.0,
                        Stroke::new(1.0, Color32::GRAY),
                        StrokeKind::Inside,
                    );
                }
                let color = if on_screen {
                    ui.visuals().strong_text_color()
                } else {
                    ui.visuals().weak_text_color()
                };
                painter.text(
                    egui::pos2(cell.center().x, cell.max.y),
                    Align2::CENTER_BOTTOM,
                    (i + 1).to_string(),
                    crate::widgets::font(10.5),
                    color,
                );
                if resp.clicked() {
                    jump = Some(i);
                }
                resp.context_menu(|ui| {
                    if ui.button("Use as the gallery's cover").clicked() {
                        cover = Some(i);
                        ui.close();
                    }
                });
            }
        });
    };
    match over {
        None => {
            egui::Panel::bottom("page_strip")
                .exact_size(THUMB_H + 30.0)
                .show(ui, body);
        }
        // Over the page: its own layer, with the panel's look.
        Some(rect) => {
            egui::Area::new(egui::Id::unique("page_strip_over"))
                .fixed_pos(rect.min)
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    ui.painter().rect_filled(
                        rect,
                        0.0,
                        ui.visuals().panel_fill.gamma_multiply(0.94),
                    );
                    let inner = rect.shrink2(egui::vec2(8.0, 6.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), body);
                });
        }
    }
    if let Some(i) = jump {
        app.go_to_page(i);
    }
    if let (Some(i), Some(r)) = (cover, app.reader.as_mut()) {
        let page = r.pages[i].idx;
        r.g.cover_page = page;
        app.cards.remove(&gid);
        app.worker.run(move |conn| {
            let summary = format!(
                "Cover set to page {}: {}",
                page + 1,
                pandeh_core::history::what(conn, &[gid])
            );
            let _ = pandeh_core::history::change(conn, "cover", &summary, &[gid], |c| {
                pandeh_core::query::set_cover(c, gid, page)
            });
        });
    }
}

/// The on-screen display (Settings → Reader): where, what and how.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Osd {
    /// None: off. Some(false): top left; Some(true): top right.
    pub corner: Option<bool>,
    pub pages: bool,
    pub file: bool,
    pub title: bool,
    pub path: bool,
    pub size: bool,
    /// A rounded box with large text, a line each (as a video player's OSD); or one line
    /// of outlined text on a dark strip, the folder and file joined into one path (as an image viewer's).
    pub boxed: bool,
    /// Shown for a few seconds after a gallery opens or a page turns, then faded out.
    pub brief: bool,
    /// In a window too, not only in fullscreen.
    pub windowed: bool,
    /// Text size, in points.
    pub text: f32,
    /// The line's color: 0 white, 1 green, 2 yellow.
    pub color: u8,
    /// The opacity of the box, or of the strip behind the line, 0 (none: the text alone) to 1, and its text's (0.2 to 1).
    pub back: f32,
    pub fore: f32,
}

impl Default for Osd {
    fn default() -> Self {
        Osd {
            corner: None,
            pages: true,
            file: true,
            title: false,
            path: false,
            size: false,
            boxed: true,
            brief: false,
            windowed: false,
            text: 20.0,
            color: 0,
            back: 0.8,
            fore: 1.0,
        }
    }
}

impl Osd {
    pub const COLORS: [(&'static str, Color32); 3] = [
        ("White", Color32::from_gray(235)),
        ("Green", Color32::from_rgb(90, 255, 90)),
        ("Yellow", Color32::from_rgb(255, 225, 80)),
    ];

    /// Kept as "<off|left|right>;<letters>;<box|line>;<brief>;<windowed>;<size>;<color>;<back>;<fore>"
    /// (letters: p pages, f file, t title, d folder path, s size); older ones have the
    /// first two only.
    pub fn parse(s: &str) -> Osd {
        let d = Osd::default();
        let f: Vec<&str> = s.split(';').collect();
        let corner = match f[0] {
            "left" => Some(false),
            "right" => Some(true),
            _ => None,
        };
        let items = f.get(1).copied().unwrap_or("pf");
        let has = |c| items.contains(c);
        Osd {
            corner,
            pages: has('p'),
            file: has('f'),
            title: has('t'),
            path: has('d'),
            size: has('s'),
            boxed: f.get(2).is_none_or(|v| *v != "line"),
            brief: f.get(3).is_some_and(|v| *v == "1"),
            windowed: f.get(4).is_some_and(|v| *v == "1"),
            text: f
                .get(5)
                .and_then(|v| v.parse().ok())
                .filter(|t: &f32| (8.0..=48.0).contains(t))
                .unwrap_or(d.text),
            color: f
                .get(6)
                .and_then(|v| v.parse().ok())
                .filter(|c: &u8| (*c as usize) < Self::COLORS.len())
                .unwrap_or(0),
            back: f
                .get(7)
                .and_then(|v| v.parse().ok())
                .filter(|v: &f32| (0.0..=1.0).contains(v))
                .unwrap_or(d.back),
            fore: f
                .get(8)
                .and_then(|v| v.parse().ok())
                .filter(|v: &f32| (0.2..=1.0).contains(v))
                .unwrap_or(d.fore),
        }
    }

    pub fn to_setting(self) -> String {
        let corner = match self.corner {
            None => "off",
            Some(false) => "left",
            Some(true) => "right",
        };
        let mut items = String::new();
        for (on, c) in [
            (self.pages, 'p'),
            (self.file, 'f'),
            (self.title, 't'),
            (self.path, 'd'),
            (self.size, 's'),
        ] {
            if on {
                items.push(c);
            }
        }
        format!(
            "{corner};{items};{};{};{};{};{};{};{}",
            if self.boxed { "box" } else { "line" },
            self.brief as u8,
            self.windowed as u8,
            self.text,
            self.color,
            self.back,
            self.fore
        )
    }
}

/// How long a brief OSD stays, then fades.
const OSD_STAYS: f32 = 2.5;
const OSD_FADES: f32 = 0.5;

/// A message box in the OSD's look (the box style), at the top in the middle: "End of the gallery".
/// A message when the on-screen info is off: a box at the top in the middle.
fn osd_message(painter: &egui::Painter, view: Rect, text: &str) {
    let color = Color32::from_rgb(200, 225, 245);
    let galley = painter.layout_no_wrap(text.to_string(), crate::widgets::font(16.0), color);
    let back = Rect::from_min_size(
        egui::pos2(
            view.center().x - galley.size().x / 2.0 - 14.0,
            view.min.y + 14.0,
        ),
        galley.size() + egui::vec2(28.0, 12.0),
    );
    osd_box(painter, back, 0.8);
    painter.galley(back.min + egui::vec2(14.0, 6.0), galley, color);
}

/// In `new`, the first gallery that came after place `at` in `old`, else the last before it.
pub(crate) fn next_listed(old: &[i64], at: usize, new: &[i64]) -> Option<usize> {
    let places: std::collections::HashMap<i64, usize> =
        new.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    (at + 1..old.len())
        .chain((0..at.min(old.len())).rev())
        .find_map(|i| places.get(&old[i]).copied())
}

/// The index after (or before) `idx` in `ids` whose gallery isn't to be skipped.
fn step_index(ids: &[i64], idx: usize, forward: bool, skip: impl Fn(i64) -> bool) -> Option<usize> {
    if forward {
        (idx + 1..ids.len()).find(|i| !skip(ids[*i]))
    } else {
        (0..idx.min(ids.len())).rev().find(|i| !skip(ids[*i]))
    }
}

/// Stop at a gallery's first or last page (Stop at the end of a gallery): true while the
/// stop holds, until every key was let go and it is pressed again.
fn hold_at_edge(r: &mut Reader, pause: bool, page: usize, forward: bool) -> bool {
    if !pause {
        return false;
    }
    if r.end_stop == Some((page, true, forward)) {
        r.end_stop = None;
        return false;
    }
    if !matches!(r.end_stop, Some((p, _, f)) if p == page && f == forward) {
        r.end_stop = Some((page, false, forward));
    }
    true
}

/// The box style's back: steel blue, rounded, with a light edge; `alpha` its opacity.
fn osd_box(painter: &egui::Painter, rect: Rect, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    painter.rect(
        rect,
        8.0,
        Color32::from_rgba_unmultiplied(55, 95, 125, (255.0 * alpha.min(1.0)) as u8),
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(170, 205, 230, (190.0 * alpha.min(1.0)) as u8),
        ),
        StrokeKind::Inside,
    );
}

/// The on-screen display in a top corner. `alpha`: 1 shown, less while fading out.
/// `message` (stopped at the end) goes with it: a line of its own in the box, after the
/// rest on the text line.
fn paint_osd(
    app: &App,
    r: &Reader,
    painter: &egui::Painter,
    view: Rect,
    alpha: f32,
    message: Option<&str>,
) {
    let osd = app.osd;
    let Some(right) = osd.corner else { return };
    let page = &r.pages[r.page];
    let file = page
        .filename
        .rsplit('/')
        .next()
        .unwrap_or(&page.filename)
        .to_string();
    let shown = match r.visible.as_slice() {
        [a, .., b] if app.mode == Mode::Double && a != b => format!("{}-{}", a + 1, b + 1),
        _ => (r.page + 1).to_string(),
    };
    let chapter = pandeh_core::chapters::at(&r.chapters, r.page)
        .and_then(|i| r.chapters.get(i))
        .map(|c| c.title.clone())
        .filter(|t| !t.is_empty());
    let mut facts = Vec::new();
    if let Some((w, h)) = r.dims[r.page] {
        facts.push(format!("{w}×{h}"));
    }
    facts.push(kb(page.size_bytes));
    if r.shown_scale > 0.0 {
        facts.push(format!("{:.0}%", r.shown_scale * 100.0));
    }
    // The folder with this system's separators throughout (roots are kept with "/").
    let folder = r.location().replace('/', std::path::MAIN_SEPARATOR_STR);
    let mut lines: Vec<String> = Vec::new();
    if osd.boxed {
        if osd.title {
            lines.push(app.shown_title(&r.g));
        }
        if osd.path {
            lines.push(folder.clone());
        }
        if osd.file {
            lines.push(file);
        }
        if osd.pages {
            lines.push(match chapter {
                Some(c) => format!("{shown} / {}  ·  {c}", r.pages.len()),
                None => format!("{shown} / {}", r.pages.len()),
            });
        }
        if osd.size {
            lines.push(facts.join("  ·  "));
        }
        lines.extend(message.map(str::to_string));
    } else {
        // One line: P:\folder\gallery\001.png [1/33], as an image viewer has it.
        let mut parts = Vec::new();
        if osd.title {
            parts.push(app.shown_title(&r.g));
        }
        match (osd.path, osd.file) {
            (true, true) => parts.push(format!(
                "{folder}{}{}",
                std::path::MAIN_SEPARATOR,
                page.filename.replace('/', std::path::MAIN_SEPARATOR_STR)
            )),
            (true, false) => parts.push(folder.clone()),
            (false, true) => parts.push(file),
            _ => {}
        }
        if osd.pages {
            parts.push(format!("[{shown}/{}]", r.pages.len()));
        }
        if osd.size {
            parts.push(format!("({})", facts.join(", ")));
        }
        if let Some(m) = message {
            parts.push(format!("— {m}"));
        }
        if !parts.is_empty() {
            lines.push(parts.join(" "));
        }
    }
    if lines.is_empty() || alpha <= 0.0 {
        return;
    }
    let fade = |c: Color32| c.gamma_multiply(alpha);
    let font = crate::widgets::font(osd.text);
    let max_w = (view.width() - 24.0).max(120.0);
    if osd.boxed {
        let color = fade(Color32::from_rgb(200, 225, 245)).gamma_multiply(osd.fore);
        let galleys: Vec<_> = lines
            .into_iter()
            .map(|l| painter.layout(l, font.clone(), color, max_w - 28.0))
            .collect();
        let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
        let h: f32 =
            galleys.iter().map(|g| g.size().y).sum::<f32>() + 2.0 * (galleys.len() - 1) as f32;
        let size = egui::vec2(w + 28.0, h + 12.0);
        let min = if right {
            egui::pos2(view.max.x - 12.0 - size.x, view.min.y + 12.0)
        } else {
            view.min + egui::vec2(12.0, 12.0)
        };
        let back = Rect::from_min_size(min, size);
        osd_box(painter, back, alpha * osd.back);
        // With little or no box, the text is outlined to read on any page.
        let outline = (osd.back < 0.5)
            .then(|| fade(Color32::BLACK).gamma_multiply(osd.fore * (1.0 - osd.back * 2.0)));
        let mut y = back.min.y + 6.0;
        for g in galleys {
            let x = if right {
                back.max.x - 14.0 - g.size().x
            } else {
                back.min.x + 14.0
            };
            let gh = g.size().y;
            if let Some(o) = outline {
                let text = g.text().to_string();
                for d in [
                    egui::vec2(-1.0, 0.0),
                    egui::vec2(1.0, 0.0),
                    egui::vec2(0.0, -1.0),
                    egui::vec2(0.0, 1.0),
                ] {
                    painter.galley(
                        egui::pos2(x, y) + d,
                        painter.layout(text.clone(), font.clone(), o, max_w - 28.0),
                        o,
                    );
                }
            }
            painter.galley(egui::pos2(x, y), g, color);
            y += gh + 2.0;
        }
    } else {
        // Plain text on a dark strip: an outline alone is lost in a page of fine detail, small
        // text above all. It is outlined as well, for a faint strip or none.
        let color = fade(Osd::COLORS[osd.color as usize].1).gamma_multiply(osd.fore);
        let shadow = fade(Color32::BLACK).gamma_multiply(osd.fore);
        let line = lines.remove(0);
        let galley = painter.layout(line.clone(), font.clone(), color, max_w);
        let at = if right {
            egui::pos2(view.max.x - 6.0 - galley.size().x, view.min.y + 4.0)
        } else {
            view.min + egui::vec2(6.0, 4.0)
        };
        painter.rect_filled(
            Rect::from_min_size(at, galley.size()).expand2(egui::vec2(4.0, 2.0)),
            3.0,
            fade(Color32::BLACK).gamma_multiply(osd.back),
        );
        for d in [
            egui::vec2(-1.0, 0.0),
            egui::vec2(1.0, 0.0),
            egui::vec2(0.0, -1.0),
            egui::vec2(0.0, 1.0),
            egui::vec2(1.0, 1.0),
        ] {
            painter.galley(
                at + d,
                painter.layout(line.clone(), font.clone(), shadow, max_w),
                shadow,
            );
        }
        painter.galley(at, galley, color);
    }
}

/// When the page progress bar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressBar {
    Off,
    /// While the pointer is near the bottom edge.
    Hover,
    Always,
}

impl ProgressBar {
    pub const ALL: [ProgressBar; 3] = [ProgressBar::Off, ProgressBar::Hover, ProgressBar::Always];

    pub fn label(self) -> &'static str {
        match self {
            ProgressBar::Off => "Off",
            ProgressBar::Hover => "When the pointer is near the bottom",
            ProgressBar::Always => "Always",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            ProgressBar::Off => "off",
            ProgressBar::Hover => "hover",
            ProgressBar::Always => "always",
        }
    }

    pub fn from_id(s: &str) -> ProgressBar {
        ProgressBar::ALL
            .into_iter()
            .find(|b| b.id() == s)
            .unwrap_or(ProgressBar::Hover)
    }
}

impl App {
    pub fn set_progress_bar(&mut self, b: ProgressBar) {
        self.progress_bar = b;
        self.save_setting("progress_bar", b.id().to_string());
    }
}

/// Distance from the bottom edge, in points, at which the bar appears in hover mode.
const BAR_REACH: f32 = 56.0;

/// A bar along the bottom of the page area, one segment per page: filled up to
/// where the reader is, mirrored for right-to-left reading. Hovering shows the
/// page under the pointer; a click or a drag goes there. The page count at its
/// end opens the go-to-page box.
fn progress_bar(app: &mut App, ui: &mut egui::Ui, view: Rect) {
    if app.progress_bar == ProgressBar::Off {
        return;
    }
    let Some(r) = &app.reader else { return };
    let total = r.pages.len();
    if total < 2 {
        return;
    }
    let (page, last_shown) = (r.page, r.visible.iter().copied().max().unwrap_or(r.page));
    let id = egui::Id::unique("reader-progress");
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let dragging = ui.ctx().is_being_dragged(id);
    let near =
        dragging || pointer.is_some_and(|p| view.contains(p) && view.max.y - p.y <= BAR_REACH);
    if app.progress_bar == ProgressBar::Hover && !near {
        return;
    }

    // Thin when out of the way, taller when the pointer is on it.
    let h = if near { 14.0 } else { 5.0 };
    let label_w = if near { 86.0 } else { 0.0 };
    let pad = if near { 10.0 } else { 0.0 };
    let bar = Rect::from_min_max(
        egui::pos2(view.min.x + pad, view.max.y - h - pad),
        egui::pos2(view.max.x - pad - label_w, view.max.y - pad),
    );
    let painter = ui.painter_at(view);
    if near {
        let back = Rect::from_min_max(egui::pos2(view.min.x, bar.min.y - 8.0), view.max);
        painter.rect_filled(back, 0.0, Color32::from_black_alpha(150));
    }
    let rtl = app.rtl;
    // Page i's span along the bar, left to right (right to left when reading that way).
    let seg = bar.width() / total as f32;
    let span = |i: usize| {
        let x = if rtl {
            bar.max.x - (i + 1) as f32 * seg
        } else {
            bar.min.x + i as f32 * seg
        };
        Rect::from_min_max(egui::pos2(x, bar.min.y), egui::pos2(x + seg, bar.max.y))
    };
    let resp = ui.interact(
        bar.expand2(egui::vec2(0.0, 6.0)),
        id,
        Sense::click_and_drag(),
    );
    let at = |x: f32| {
        let f = ((x - bar.min.x) / bar.width()).clamp(0.0, 0.9999);
        let i = (f * total as f32) as usize;
        if rtl {
            total - 1 - i
        } else {
            i
        }
    };
    let hovered = resp
        .hover_pos()
        .or(if dragging { pointer } else { None })
        .map(|p| at(p.x));

    painter.rect_filled(bar, 2.0, Color32::from_gray(55));
    let read = Color32::from_rgb(90, 150, 230);
    // The read part, as one block so it stays smooth with thousands of pages.
    let (a, b) = (span(0), span(last_shown));
    painter.rect_filled(
        Rect::from_min_max(
            egui::pos2(a.min.x.min(b.min.x), bar.min.y),
            egui::pos2(a.max.x.max(b.max.x), bar.max.y),
        ),
        2.0,
        read.gamma_multiply(0.75),
    );
    for i in page..=last_shown {
        painter.rect_filled(span(i), 0.0, read);
    }
    // Page boundaries, where there is room to see them.
    if near && seg >= 4.0 {
        for i in 1..total {
            let x = if rtl {
                bar.max.x - i as f32 * seg
            } else {
                bar.min.x + i as f32 * seg
            };
            painter.line_segment(
                [egui::pos2(x, bar.min.y), egui::pos2(x, bar.max.y)],
                Stroke::new(1.0, Color32::from_black_alpha(140)),
            );
        }
    }
    if let Some(i) = hovered {
        painter.rect_filled(span(i), 0.0, Color32::from_white_alpha(110));
        let p = pointer.unwrap_or(bar.center());
        let text = format!("{}", i + 1);
        let galley = painter.layout_no_wrap(text, crate::widgets::font(13.0), Color32::WHITE);
        let tip = Rect::from_center_size(
            egui::pos2(
                p.x.clamp(view.min.x + 20.0, view.max.x - 20.0),
                bar.min.y - 18.0,
            ),
            galley.size() + egui::vec2(12.0, 6.0),
        );
        painter.rect_filled(tip, 4.0, Color32::from_black_alpha(220));
        painter.galley(tip.min + egui::vec2(6.0, 3.0), galley, Color32::WHITE);
    }

    let mut target = None;
    if resp.clicked() || resp.dragged() {
        target = hovered;
    }
    let mut goto = false;
    if near {
        let label = Rect::from_min_max(
            egui::pos2(bar.max.x + 8.0, bar.min.y - 4.0),
            egui::pos2(view.max.x - pad, bar.max.y + 4.0),
        );
        let lresp = ui
            .interact(label, id.with("count"), Sense::click())
            .on_hover_text(app.bindings.with_key("Go to page", Action::GoToPage));
        let fill = if lresp.hovered() {
            Color32::from_gray(70)
        } else {
            Color32::from_gray(40)
        };
        painter.rect_filled(label, 4.0, fill);
        painter.text(
            label.center(),
            Align2::CENTER_CENTER,
            format!("{} / {total}", page + 1),
            crate::widgets::font(13.0),
            Color32::WHITE,
        );
        goto = lresp.clicked();
        // Keep it showing while the pointer is around.
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    if let Some(i) = target.filter(|i| *i != page) {
        app.go_to_page(i);
    }
    if goto {
        if let Some(r) = &mut app.reader {
            r.goto = Some(String::new());
        }
    }
}

/// A remembered reader-window place, or None when it can't be used: a minimized
/// window reports a zero size (and Windows parks it at -32000), and opening a
/// zero-sized window makes the graphics surface unusable, which crashed the app.
pub fn sane_window_rect(r: [f32; 4]) -> Option<[f32; 4]> {
    let finite = r.iter().all(|v| v.is_finite());
    let sized = r[2] >= 320.0 && r[3] >= 240.0 && r[2] <= 16_384.0 && r[3] <= 16_384.0;
    let placed = r[0] > -16_000.0 && r[1] > -16_000.0 && r[0] < 32_000.0 && r[1] < 32_000.0;
    (finite && sized && placed).then_some(r)
}

impl App {
    /// The reader in a window of its own (Settings → Reader, or the reader's Window button),
    /// which can go to another monitor while the library stays in the main window. Closing
    /// it closes the gallery. Where it was is remembered.
    pub fn show_reader_window(&mut self, ctx: &egui::Context) {
        // Where it was, when that is on a monitor connected now (else the default place).
        let scale = ctx.pixels_per_point();
        let remembered = self
            .reader_window_rect
            .and_then(|rect| {
                crate::winplace::Place {
                    rect,
                    scale,
                    maximized: false,
                }
                .usable()
            })
            .map(|p| p.rect);
        let start = *self
            .reader_window_start
            .get_or_insert(remembered.unwrap_or([120.0, 80.0, 900.0, 1100.0]));
        let icon = self.icon.get_or_insert_with(crate::window_icon).clone();
        let title = match &self.reader {
            Some(r) => format!(
                "{} — {} / {} — PandEH",
                self.shown_title(&r.g),
                r.page + 1,
                r.pages.len()
            ),
            None => return,
        };
        let builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_icon(icon)
            .with_position([start[0], start[1]])
            .with_inner_size([start[2], start[3]])
            .with_min_inner_size([320.0, 240.0]);
        let id = egui::ViewportId::from_hash_of("reader-window");
        // A gallery opened from the library (double-click, Enter, the companion): the reader
        // window comes to the front, so its keys work at once.
        if std::mem::take(&mut self.focus_reader) {
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        }
        ctx.show_viewport_immediate(id, builder, |ui, _class| {
            let vctx = ui.ctx().clone();
            show(self, ui);
            crate::organize::quick_tag(self, &vctx);
            // Remember where it is, for next time (not while minimized: that place is unusable).
            let rect = vctx.input(|i| {
                let v = i.viewport();
                if v.minimized == Some(true) {
                    return None;
                }
                v.outer_rect.zip(v.inner_rect).and_then(|(o, inner)| {
                    sane_window_rect([o.min.x, o.min.y, inner.width(), inner.height()])
                })
            });
            if let Some(rect) = rect.filter(|r| Some(*r) != self.reader_window_rect) {
                self.reader_window_rect = Some(rect);
            }
            if vctx.input(|i| i.viewport().close_requested()) {
                self.close_reader(&vctx);
            }
        });
        // Closed (by its close box, Esc, or the back key): keep where it was.
        if self.reader.is_none() {
            self.leave_reader_window();
        }
    }

    /// The reader window closed: save where it was, and open fresh next time.
    pub fn leave_reader_window(&mut self) {
        if let Some(r) = self.reader_window_rect {
            self.save_setting(
                "reader_window_rect",
                format!("{},{},{},{}", r[0], r[1], r[2], r[3]),
            );
        }
        self.reader_window_start = None;
    }

    /// Reader in its own window, or in the main one: switched while a gallery is open too.
    pub fn set_reader_window(&mut self, on: bool) {
        if on == self.reader_window {
            return;
        }
        if !on {
            self.leave_reader_window();
        }
        self.reader_window = on;
        self.save_setting("reader_window", (on as u8).to_string());
    }

    /// Whether the main window (the library) is the one being drawn or handling keys, while
    /// the reader has a window of its own: then keys there act on the library, not the reader.
    pub fn in_main_window(&self) -> bool {
        self.egui_ctx
            .as_ref()
            .is_none_or(|c| c.viewport_id() == egui::ViewportId::ROOT)
    }
}

/// Below the menu bar on an animated page (GIF, WebP): play or pause, a frame back or
/// on, seek to a frame, the speed, the frame's delay and the loop's length, and whether
/// short delays play as browsers play them or as written in the file. It stays for as long
/// as the page is shown, also while its frames are prepared at a new size (its controls
/// wait meanwhile), so the page below it keeps one size.
fn anim_bar(app: &mut App, ui: &mut egui::Ui) {
    let browser = app.anim_browser_timing;
    if !app.reader.as_ref().is_some_and(|r| r.current_is_animated()) {
        return;
    }
    let state = app.reader.as_ref().and_then(|r| r.animation_state(browser));
    let ready = state.is_some();
    let (frame, n, written, shown_ms, loop_s) = state.unwrap_or((0, 1, 0, 0, 0.0));
    let playing = app.reader.as_ref().is_some_and(|r| r.anim.playing);
    let (mut act, mut seek, mut speed, mut timing) = (None, None, app.anim_speed, browser);
    let mut save_speed = false;
    let hint = |label: &str, a: Action| app.bindings.with_key(label, a);
    let (play_hint, prev_hint, next_hint) = (
        hint("Play / pause", Action::AnimPlayPause),
        hint("Previous frame", Action::AnimPrevFrame),
        hint("Next frame", Action::AnimNextFrame),
    );
    egui::Panel::top("reader_anim").show(ui, |ui| {
        ui.add_enabled_ui(ready, |ui| ui.horizontal_wrapped(|ui| {
            if ui.button("‹ frame").on_hover_text(&prev_hint).clicked() {
                act = Some(Action::AnimPrevFrame);
            }
            if ui.button(if playing { "Pause" } else { "Play" }).on_hover_text(&play_hint).clicked() {
                act = Some(Action::AnimPlayPause);
            }
            if ui.button("frame ›").on_hover_text(&next_hint).clicked() {
                act = Some(Action::AnimNextFrame);
            }
            let mut f = frame;
            let resp = ui.add(egui::Slider::new(&mut f, 0..=n - 1).custom_formatter(move |v, _| format!("{} / {n}", v as usize + 1)).text("frame"));
            if resp.changed() {
                seek = Some(f);
            }
            ui.separator();
            let resp = ui.add(egui::Slider::new(&mut speed, 0.1..=4.0).logarithmic(true).custom_formatter(|v, _| format!("{v:.2}×")).text("speed"));
            save_speed = resp.drag_stopped() || (resp.changed() && !resp.dragged());
            if ui.small_button("1×").on_hover_text("Back to the speed written in the file").clicked() {
                speed = 1.0;
                save_speed = true;
            }
            ui.separator();
            // A fixed width: the text changes every frame, and a bar that re-wrapped would
            // resize the page under it (and make it be prepared again at the new size).
            let info = if ready {
                let file_says = if written != shown_ms { format!(" (file: {written} ms)") } else { String::new() };
                format!("frame {shown_ms} ms{file_says} · loop {:.2} s", loop_s / speed.max(0.01))
            } else {
                "preparing frames".to_string()
            };
            let h = ui.spacing().interact_size.y;
            ui.add_sized([250.0, h], egui::Label::new(egui::RichText::new(info).weak()).truncate());
            egui::ComboBox::from_id_salt("anim-timing")
                .selected_text(if timing { "Browser timing" } else { "As written" })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut timing, true, "Browser timing")
                        .on_hover_text("As web browsers play GIFs: a frame delay under 20 ms (0 or 10 ms, common in GIFs) is shown for 100 ms");
                    ui.selectable_value(&mut timing, false, "As written").on_hover_text("Every frame for the delay written in the file (at least 10 ms): the speed the GIF was made at");
                })
                .response
                .on_hover_text("Programs play short GIF frame delays differently, which is why one GIF can run at different speeds in different programs");
        }));
    });
    if speed != app.anim_speed {
        app.anim_speed = speed;
    }
    if save_speed {
        app.save_setting("anim_speed", format!("{:.3}", app.anim_speed));
    }
    if timing != app.anim_browser_timing {
        app.anim_browser_timing = timing;
        app.save_setting("anim_browser_timing", (timing as u8).to_string());
    }
    if let Some(i) = seek {
        if let Some(r) = app.reader.as_mut() {
            r.seek_frame(i, timing);
        }
    }
    if let Some(a) = act {
        let ctx = ui.ctx().clone();
        app.reader_action(&ctx, a, egui::Vec2::ZERO, egui::Vec2::ZERO);
    }
}

/// `name` at most `max` characters: longer ones keep their start and their extension, with
/// "…" between.
fn short_name(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max {
        return name.to_string();
    }
    let ext = name
        .rfind('.')
        .map(|i| name[i..].chars().count())
        .filter(|n| *n <= 8)
        .unwrap_or(0);
    let head = max.saturating_sub(ext + 1);
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - ext..]);
    out
}

#[cfg(test)]
mod short_name_tests {
    #[test]
    fn long_names_keep_their_start_and_extension() {
        assert_eq!(super::short_name("001.jpg", 40), "001.jpg");
        let long = format!("{}.webp", "a".repeat(80));
        let short = super::short_name(&long, 40);
        assert_eq!(short.chars().count(), 40);
        assert!(
            short.starts_with("aaaa") && short.ends_with("….webp"),
            "{short}"
        );
        assert_eq!(super::short_name(&"b".repeat(60), 40).chars().count(), 40);
    }
}

#[cfg(test)]
mod osd_tests {
    use super::Osd;

    #[test]
    fn the_osd_setting_round_trips_and_defaults_off() {
        assert_eq!(Osd::default().corner, None);
        let o = Osd {
            corner: Some(true),
            pages: true,
            file: false,
            title: true,
            path: true,
            size: false,
            boxed: false,
            brief: true,
            windowed: true,
            text: 14.0,
            color: 1,
            back: 0.35,
            fore: 0.6,
        };
        assert_eq!(Osd::parse(&o.to_setting()), o);
        // Kept by the first version: corner and lines, the rest as by default.
        assert_eq!(
            Osd::parse("right;pt"),
            Osd {
                corner: Some(true),
                file: false,
                title: true,
                ..Osd::default()
            }
        );
        assert_eq!(Osd::parse("left;").corner, Some(false));
        assert!(!Osd::parse("left;").pages);
        assert_eq!(
            Osd::parse("junk"),
            Osd {
                corner: None,
                ..Osd::default()
            }
        );
    }
}

#[cfg(test)]
mod step_tests {
    use super::{next_listed, step_index};

    #[test]
    fn a_gallery_gone_from_the_list_hands_over_to_the_next() {
        let old = [10, 11, 12, 13];
        assert_eq!(next_listed(&old, 1, &[10, 12, 13]), Some(1));
        assert_eq!(next_listed(&old, 1, &[13, 10]), Some(0));
        // The last one gone: the one before it; nothing left: none.
        assert_eq!(next_listed(&old, 3, &[10, 11, 12]), Some(2));
        assert_eq!(next_listed(&old, 0, &[]), None);
    }

    #[test]
    fn stepping_passes_over_what_is_skipped() {
        let ids = [10, 11, 12, 13];
        let marked = |id: i64| id == 11 || id == 12;
        assert_eq!(step_index(&ids, 0, true, marked), Some(3));
        assert_eq!(step_index(&ids, 3, false, marked), Some(0));
        assert_eq!(step_index(&ids, 0, true, |_| false), Some(1));
        // From a marked one, opened by hand; and with nothing left either way.
        assert_eq!(
            (
                step_index(&ids, 1, true, marked),
                step_index(&ids, 1, false, marked)
            ),
            (Some(3), Some(0))
        );
        assert_eq!(
            (
                step_index(&ids, 3, true, marked),
                step_index(&ids, 0, false, marked)
            ),
            (None, None)
        );
        assert_eq!(step_index(&ids[..3], 0, true, marked), None);
        assert_eq!(step_index(&[], 0, true, marked), None);
    }
}
