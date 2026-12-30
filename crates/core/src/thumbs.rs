//! Thumbnail cache: WebP files on local disk, generated on a background
//! priority queue.
//!
//! The cache key is fingerprint + page index + source size and mtime, so a
//! changed source simply maps to a new file. Tiles on screen are re-requested
//! every frame, which keeps them at the front of the queue; requests that
//! stop being refreshed (scrolled away) are dropped before any work starts.

use crate::decode::{self, Rgba};
use crate::io::PageSource;
use anyhow::Result;
use crossbeam_channel as chan;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

/// Long edge of a thumbnail, in pixels.
pub const THUMB_EDGE: u32 = 400;
const WEBP_QUALITY: f32 = 78.0;

/// (gallery id, page index).
pub type ThumbId = (i64, i64);

#[derive(Clone, Debug)]
pub struct ThumbRequest {
    pub id: ThumbId,
    pub fingerprint: String,
    pub size: i64,
    pub mtime: i64,
    pub source: PageSource,
    /// Lower sorts first among requests of the same frame (reading order on screen).
    pub order: u32,
}

pub struct ThumbResult {
    pub id: ThumbId,
    /// `None` when the source could not be read or decoded.
    pub image: Option<Rgba>,
    /// Original dimensions, known when the thumbnail was generated just now.
    pub orig: Option<(u32, u32)>,
    pub background: bool,
}

/// Cache file for a thumbnail: `<dir>/<aa>/<fingerprint>-<page>-<size/mtime hash>.webp`.
pub fn thumb_path(dir: &Path, fingerprint: &str, page: i64, size: i64, mtime: i64) -> PathBuf {
    let mut h = blake3::Hasher::new();
    h.update(&size.to_le_bytes());
    h.update(&mtime.to_le_bytes());
    let tag = h.finalize().to_hex();
    let shard = fingerprint.get(..2).unwrap_or("00");
    dir.join(shard)
        .join(format!("{fingerprint}-{page}-{}.webp", &tag.as_str()[..10]))
}

/// Delete every file of one gallery from a cache laid out by fingerprint
/// (`<dir>/<aa>/<fingerprint>-…`, as here and in the page cache). Returns the bytes freed.
pub fn remove_gallery_files(dir: &Path, fingerprint: &str) -> u64 {
    let Some(shard) = fingerprint.get(..2) else {
        return 0;
    };
    let prefix = format!("{fingerprint}-");
    let mut freed = 0;
    for f in std::fs::read_dir(dir.join(shard))
        .into_iter()
        .flatten()
        .flatten()
    {
        if f.file_name().to_string_lossy().starts_with(&prefix) {
            let len = f.metadata().map_or(0, |m| m.len());
            if std::fs::remove_file(f.path()).is_ok() {
                freed += len;
            }
        }
    }
    freed
}

struct Pending {
    req: ThumbRequest,
    stamp: u64,
}

#[derive(Default)]
struct State {
    tick: u64,
    pending: HashMap<ThumbId, Pending>,
    inflight: HashSet<ThumbId>,
    background: VecDeque<ThumbRequest>,
    shutdown: bool,
}

struct Shared {
    dir: PathBuf,
    state: Mutex<State>,
    cv: Condvar,
    results: chan::Sender<ThumbResult>,
    notify: Box<dyn Fn() + Send + Sync>,
}

pub struct ThumbService {
    shared: Arc<Shared>,
    pub results: chan::Receiver<ThumbResult>,
}

impl ThumbService {
    /// `notify` is called (from worker threads) whenever a result is ready.
    pub fn new(dir: PathBuf, threads: usize, notify: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, rx) = chan::unbounded();
        let shared = Arc::new(Shared {
            dir,
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            results: tx,
            notify: Box::new(notify),
        });
        for i in 0..threads.max(1) {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name(format!("thumb-{i}"))
                .spawn(move || worker(shared))
                .expect("spawning thumbnail worker");
        }
        ThumbService {
            shared,
            results: rx,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.shared.dir
    }

    /// Call once per UI frame, before requesting that frame's visible tiles.
    pub fn tick(&self) {
        self.shared.state.lock().unwrap().tick += 1;
    }

    /// Ask for a thumbnail that is on screen now. Cheap to repeat every frame.
    pub fn request(&self, req: ThumbRequest) {
        let mut st = self.shared.state.lock().unwrap();
        if st.inflight.contains(&req.id) {
            return;
        }
        let stamp = st.tick;
        st.pending.insert(req.id, Pending { req, stamp });
        drop(st);
        self.shared.cv.notify_one();
    }

    /// Queue low-priority generation (covers for the whole library). Runs
    /// only while nothing on screen is waiting.
    pub fn enqueue_background(&self, reqs: impl IntoIterator<Item = ThumbRequest>) {
        let mut st = self.shared.state.lock().unwrap();
        st.background.extend(reqs);
        drop(st);
        self.shared.cv.notify_all();
    }

    pub fn background_len(&self) -> usize {
        self.shared.state.lock().unwrap().background.len()
    }

    pub fn clear_background(&self) {
        self.shared.state.lock().unwrap().background.clear();
    }

    /// True when a thumbnail for this key is already on disk.
    pub fn is_cached(&self, fingerprint: &str, page: i64, size: i64, mtime: i64) -> bool {
        thumb_path(&self.shared.dir, fingerprint, page, size, mtime).exists()
    }
}

impl Drop for ThumbService {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().shutdown = true;
        self.shared.cv.notify_all();
    }
}

fn next_job(shared: &Shared) -> Option<(ThumbRequest, bool)> {
    let mut st = shared.state.lock().unwrap();
    loop {
        if st.shutdown {
            return None;
        }
        // Requests not refreshed for a frame were scrolled away: cancel them.
        let tick = st.tick;
        st.pending.retain(|_, p| p.stamp + 1 >= tick);
        let best = st
            .pending
            .values()
            .max_by(|a, b| a.stamp.cmp(&b.stamp).then(b.req.order.cmp(&a.req.order)))
            .map(|p| p.req.id);
        if let Some(id) = best {
            let p = st.pending.remove(&id).unwrap();
            st.inflight.insert(id);
            return Some((p.req, false));
        }
        if let Some(req) = st.background.pop_front() {
            if st.inflight.insert(req.id) {
                return Some((req, true));
            }
            continue;
        }
        st = shared.cv.wait(st).unwrap();
    }
}

fn worker(shared: Arc<Shared>) {
    while let Some((req, background)) = next_job(&shared) {
        let _on = crate::log::on_gallery(req.id.0);
        let path = thumb_path(&shared.dir, &req.fingerprint, req.id.1, req.size, req.mtime);
        let outcome = load_or_generate(&path, &req, background);
        shared.state.lock().unwrap().inflight.remove(&req.id);
        let (image, orig) = match outcome {
            Ok((image, orig)) => (image, orig),
            Err(_) => (None, None),
        };
        // Background results carry no pixels unless generation failed, so only failures and sizes travel.
        let failed = image.is_none() && !path.exists();
        let image = if background { None } else { image };
        if !background || orig.is_some() || failed {
            let _ = shared.results.send(ThumbResult {
                id: req.id,
                image,
                orig,
                background,
            });
            if !background {
                (shared.notify)();
            }
        }
    }
}

fn load_or_generate(
    path: &Path,
    req: &ThumbRequest,
    background: bool,
) -> Result<(Option<Rgba>, Option<(u32, u32)>)> {
    if let Ok(bytes) = std::fs::read(path) {
        if background {
            return Ok((None, None));
        }
        if let Ok(img) = decode::decode_webp(&bytes) {
            return Ok((Some(img), None));
        }
    }
    let bytes = crate::io::read_page(&req.source)?;
    let (thumb, orig) = decode::decode_fit(&bytes, THUMB_EDGE, THUMB_EDGE)?;
    let encoded = decode::encode_webp(&thumb, WEBP_QUALITY);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Write under a temporary name so a crash never leaves a truncated thumbnail.
    let tmp = path.with_extension(format!(
        "tmp{:x}",
        std::process::id() as u64 ^ req.id.0 as u64
    ));
    std::fs::write(&tmp, &encoded)?;
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok((Some(thumb), Some(orig)))
}
