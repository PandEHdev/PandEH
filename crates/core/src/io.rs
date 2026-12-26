//! All reads of library files go through here: a bounded pool caps the
//! number of simultaneous requests to the share, and an optional access log
//! records every file touched (used to verify that browsing never lists or
//! probes anything beyond the pages being shown).

use anyhow::{anyhow, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};

/// Counting semaphore limiting concurrent share requests.
pub struct IoLimiter {
    free: Mutex<usize>,
    cv: Condvar,
}

pub struct IoPermit<'a>(&'a IoLimiter);

impl IoLimiter {
    pub const fn new(limit: usize) -> Self {
        IoLimiter {
            free: Mutex::new(limit),
            cv: Condvar::new(),
        }
    }

    pub fn acquire(&self) -> IoPermit<'_> {
        let mut free = self.free.lock().unwrap();
        while *free == 0 {
            free = self.cv.wait(free).unwrap();
        }
        *free -= 1;
        IoPermit(self)
    }
}

impl Drop for IoPermit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap() += 1;
        self.0.cv.notify_one();
    }
}

/// The share-wide limit: at most 8 requests in flight.
pub static SHARE_IO: IoLimiter = IoLimiter::new(8);

static LOG_ON: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Vec<(&'static str, PathBuf)>> = Mutex::new(Vec::new());

/// Start recording file accesses (clears any previous log).
pub fn start_access_log() {
    LOG.lock().unwrap().clear();
    LOG_ON.store(true, Ordering::Relaxed);
}

/// Stop recording and return (operation, path) for every access.
pub fn take_access_log() -> Vec<(&'static str, PathBuf)> {
    LOG_ON.store(false, Ordering::Relaxed);
    std::mem::take(&mut *LOG.lock().unwrap())
}

pub fn log_access(op: &'static str, path: &Path) {
    if LOG_ON.load(Ordering::Relaxed) {
        LOG.lock().unwrap().push((op, path.to_path_buf()));
    }
}

/// Where a page's bytes live.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PageSource {
    /// Absolute path of the gallery folder or archive.
    pub gallery: PathBuf,
    /// True when `gallery` is a .zip/.cbz.
    pub archive: bool,
    /// File name in the folder, or entry path in the archive.
    pub name: String,
    /// Key in the local disk page cache; `None` means this page is not cached
    /// (the library is on a local drive already).
    pub cache_key: Option<String>,
}

impl PageSource {
    pub fn new(root: &Path, gallery_rel: &str, kind: i64, name: &str) -> Self {
        PageSource {
            gallery: crate::scan::abs_path(root, gallery_rel),
            archive: kind == crate::scan::KIND_ARCHIVE,
            name: name.to_string(),
            cache_key: None,
        }
    }

    /// Serve this page from (and store it in) the local disk page cache.
    pub fn cached(mut self, key: String) -> Self {
        self.cache_key = Some(key);
        self
    }
}

/// Read a whole file by its known path: one direct open, no listing, no probing.
pub fn read_file(path: &Path) -> Result<Vec<u8>> {
    let _permit = SHARE_IO.acquire();
    log_access("open", path);
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
}

/// Benchmark aid: `PANDEH_SIM_LATENCY_MS` adds a delay to every page read,
/// standing in for a slow share.
fn simulated_latency() {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let ms = *MS.get_or_init(|| {
        std::env::var("PANDEH_SIM_LATENCY_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    });
    if ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// Read the still-compressed bytes of one page.
pub fn read_page(src: &PageSource) -> Result<Vec<u8>> {
    if let Some(key) = &src.cache_key {
        if let Some(bytes) = crate::pagecache::get(key) {
            return Ok(bytes);
        }
        let bytes = read_page_from_source(src)?;
        crate::pagecache::put(key, &bytes);
        return Ok(bytes);
    }
    read_page_from_source(src)
}

fn read_page_from_source(src: &PageSource) -> Result<Vec<u8>> {
    simulated_latency();
    if !src.archive {
        return read_file(&src.gallery.join(&src.name));
    }
    let _permit = SHARE_IO.acquire();
    log_access("open", &src.gallery);
    let file = std::fs::File::open(&src.gallery)
        .with_context(|| format!("opening {}", src.gallery.display()))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))?;
    let index = (0..zip.len())
        .find(|&i| {
            zip.name_for_index(i)
                .and_then(|n| n.ok())
                .is_some_and(|n| n.replace('\\', "/") == src.name)
        })
        .ok_or_else(|| anyhow!("{} not found in {}", src.name, src.gallery.display()))?;
    let mut entry = zip.by_index(index)?;
    let size = entry.size();
    read_at_most(&mut entry, size, MAX_PAGE).with_context(|| format!("reading {}", src.name))
}

/// The most one page in an archive may unpack to.
const MAX_PAGE: u64 = 1 << 30;

/// Read an archive's entry whole. `size` is only what the archive says it unpacks to: made
/// up, it must not reserve that much memory, nor may the entry unpack without end.
pub fn read_at_most(entry: &mut impl Read, size: u64, most: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(size.min(64 << 20) as usize);
    entry.take(most + 1).read_to_end(&mut buf)?;
    anyhow::ensure!(
        buf.len() as u64 <= most,
        "it unpacks to more than {} MB",
        most >> 20
    );
    Ok(buf)
}
