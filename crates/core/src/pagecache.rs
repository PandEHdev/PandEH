//! Optional local disk cache of page files (still compressed), with a size
//! cap and least-recently-used eviction. Reopening a recently read gallery
//! then never touches the share, and a collection or the inbox can be
//! prefetched into it in the background.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

pub struct PageCache {
    dir: PathBuf,
    cap: AtomicU64,
    bytes: AtomicU64,
    evicting: Mutex<()>,
}

static CACHE: OnceLock<PageCache> = OnceLock::new();

/// Turn the cache on. `cap_bytes` 0 disables storing (existing files are still served).
pub fn init(dir: PathBuf, cap_bytes: u64) {
    let cache = CACHE.get_or_init(|| PageCache {
        dir,
        cap: AtomicU64::new(cap_bytes),
        bytes: AtomicU64::new(0),
        evicting: Mutex::new(()),
    });
    cache.cap.store(cap_bytes, Ordering::Relaxed);
    // Measure what is already there, off the calling thread.
    std::thread::spawn(|| {
        if let Some(c) = CACHE.get() {
            c.bytes
                .store(c.files().iter().map(|f| f.1).sum(), Ordering::Relaxed);
            c.evict_if_needed();
        }
    });
}

pub fn set_cap(cap_bytes: u64) {
    if let Some(c) = CACHE.get() {
        c.cap.store(cap_bytes, Ordering::Relaxed);
        c.evict_if_needed();
    }
}

/// (bytes used, cap)
pub fn usage() -> (u64, u64) {
    CACHE.get().map_or((0, 0), |c| {
        (
            c.bytes.load(Ordering::Relaxed),
            c.cap.load(Ordering::Relaxed),
        )
    })
}

/// Cache key for a page: changes whenever the source file does.
pub fn key(fingerprint: &str, page: i64, size: i64, mtime: i64) -> String {
    let mut h = blake3::Hasher::new();
    h.update(&size.to_le_bytes());
    h.update(&mtime.to_le_bytes());
    format!(
        "{fingerprint}-{page}-{}",
        &h.finalize().to_hex().as_str()[..10]
    )
}

impl PageCache {
    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(key.get(..2).unwrap_or("00")).join(key)
    }

    /// Every cached file: (path, size, last used).
    fn files(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let mut out = Vec::new();
        for shard in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            for f in std::fs::read_dir(shard.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                if let Ok(md) = f.metadata() {
                    out.push((
                        f.path(),
                        md.len(),
                        md.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    ));
                }
            }
        }
        out
    }

    fn evict_if_needed(&self) {
        let cap = self.cap.load(Ordering::Relaxed);
        if self.bytes.load(Ordering::Relaxed) <= cap {
            return;
        }
        let Ok(_guard) = self.evicting.try_lock() else {
            return;
        };
        let mut files = self.files();
        files.sort_by_key(|f| f.2);
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        // Free down to 90% so eviction does not run on every write.
        let target = cap / 10 * 9;
        for (path, size, _) in files {
            if total <= target {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total -= size;
            }
        }
        self.bytes.store(total, Ordering::Relaxed);
    }
}

pub fn contains(key: &str) -> bool {
    CACHE.get().is_some_and(|c| c.path(key).exists())
}

pub fn get(key: &str) -> Option<Vec<u8>> {
    let c = CACHE.get()?;
    let path = c.path(key);
    let bytes = std::fs::read(&path).ok()?;
    // Mark as recently used.
    if let Ok(f) = std::fs::File::options().write(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(bytes)
}

pub fn put(key: &str, bytes: &[u8]) {
    let Some(c) = CACHE.get() else { return };
    if c.cap.load(Ordering::Relaxed) == 0 {
        return;
    }
    let path = c.path(key);
    if path.exists() {
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("tmp{:x}", std::process::id()));
    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
        c.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        c.evict_if_needed();
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Progress of a background prefetch.
#[derive(Default)]
pub struct Prefetch {
    pub total: AtomicUsize,
    pub done: AtomicUsize,
    pub failed: AtomicUsize,
    pub cancel: AtomicBool,
    pub running: AtomicBool,
}

/// Download pages into the cache. Pages already cached are skipped.
pub fn prefetch(sources: Vec<crate::io::PageSource>, progress: &Prefetch) {
    progress.total.store(sources.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    progress.failed.store(0, Ordering::Relaxed);
    progress.running.store(true, Ordering::Relaxed);
    for src in sources {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let cached = src.cache_key.as_deref().is_some_and(contains);
        if !cached && crate::io::read_page(&src).is_err() {
            progress.failed.fetch_add(1, Ordering::Relaxed);
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    progress.running.store(false, Ordering::Relaxed);
}

/// Delete everything in the cache.
pub fn clear() {
    if let Some(c) = CACHE.get() {
        for (path, _, _) in c.files() {
            let _ = std::fs::remove_file(path);
        }
        c.bytes.store(0, Ordering::Relaxed);
    }
}

/// Drop one gallery's cached pages (by its fingerprint).
pub fn forget(fingerprint: &str) {
    if let Some(c) = CACHE.get() {
        let freed = crate::thumbs::remove_gallery_files(&c.dir, fingerprint);
        let _ = c
            .bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
                Some(b.saturating_sub(freed))
            });
    }
}

pub fn dir() -> Option<&'static Path> {
    CACHE.get().map(|c| c.dir.as_path())
}
