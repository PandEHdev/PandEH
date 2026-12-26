//! Optional neural upscalers (waifu2x and relatives).
//!
//! These are separate programs, not part of this app: the widely used
//! `*-ncnn-vulkan` command-line builds. If one is found in the `upscalers`
//! folder of the app data directory (or on PATH), the reader can run pages
//! through it before fitting them to the screen. Results are cached on disk,
//! because a page takes seconds, not milliseconds.

use crate::decode::Rgba;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Upscaler {
    None,
    Waifu2x,
    RealEsrgan,
    RealCugan,
}

impl Upscaler {
    pub const ALL: [Upscaler; 4] = [
        Upscaler::None,
        Upscaler::Waifu2x,
        Upscaler::RealEsrgan,
        Upscaler::RealCugan,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Upscaler::None => "Off",
            Upscaler::Waifu2x => "waifu2x",
            Upscaler::RealEsrgan => "Real-ESRGAN (anime)",
            Upscaler::RealCugan => "Real-CUGAN",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Upscaler::None => "none",
            Upscaler::Waifu2x => "waifu2x",
            Upscaler::RealEsrgan => "realesrgan",
            Upscaler::RealCugan => "realcugan",
        }
    }

    pub fn from_id(s: &str) -> Upscaler {
        Upscaler::ALL
            .into_iter()
            .find(|u| u.id() == s)
            .unwrap_or(Upscaler::None)
    }

    /// Executable name, without extension.
    pub fn program(self) -> Option<&'static str> {
        match self {
            Upscaler::None => None,
            Upscaler::Waifu2x => Some("waifu2x-ncnn-vulkan"),
            Upscaler::RealEsrgan => Some("realesrgan-ncnn-vulkan"),
            Upscaler::RealCugan => Some("realcugan-ncnn-vulkan"),
        }
    }
}

/// A program's download: this one file and no other, by its SHA-256.
pub struct Download {
    pub url: &'static str,
    sha256: &'static str,
}

impl Upscaler {
    /// What this upscaler is installed from on this platform. A release's files can be
    /// swapped after the fact and these are programs PandEH runs, so what each must be is
    /// written here. For a newer release, change the address and the checksum together.
    pub fn download(self) -> Option<Download> {
        let [windows, macos, linux] = self.downloads()?;
        Some(if cfg!(windows) {
            windows
        } else if cfg!(target_os = "macos") {
            macos
        } else {
            linux
        })
    }

    /// For Windows, macOS and Linux.
    fn downloads(self) -> Option<[Download; 3]> {
        let of = |url, sha256| Download { url, sha256 };
        Some(match self {
            Upscaler::None => return None,
            Upscaler::Waifu2x => [
                of("https://github.com/nihui/waifu2x-ncnn-vulkan/releases/download/20250915/waifu2x-ncnn-vulkan-20250915-windows.zip", "7425be94b94e4c8f37a1e433ac0e0100c43790e2c37418f4b65d8235adfbdc87"),
                of("https://github.com/nihui/waifu2x-ncnn-vulkan/releases/download/20250915/waifu2x-ncnn-vulkan-20250915-macos.zip", "a5b58b239eb3aa030db5464f6759637fe412d8c07891a4346ea57f708b514d42"),
                of("https://github.com/nihui/waifu2x-ncnn-vulkan/releases/download/20250915/waifu2x-ncnn-vulkan-20250915-linux.zip", "848e0fba55657d34da90b775b8139e9806dc754798b029f95e106ba8850a731f"),
            ],
            // The release that ships the program together with its anime models.
            Upscaler::RealEsrgan => [
                of("https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-windows.zip", "abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d"),
                of("https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-macos.zip", "e0ad05580abfeb25f8d8fb55aaf7bedf552c375b5b4d9bd3c8d59764d2cc333a"),
                of("https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-ubuntu.zip", "e5aa6eb131234b87c0c51f82b89390f5e3e642b7b70f2b9bbe95b6a285a40c96"),
            ],
            Upscaler::RealCugan => [
                of("https://github.com/nihui/realcugan-ncnn-vulkan/releases/download/20220728/realcugan-ncnn-vulkan-20220728-windows.zip", "c6e08d46c11704b1e3a1ada9ddd591cb5005f52f132136c8633ba25def400e01"),
                of("https://github.com/nihui/realcugan-ncnn-vulkan/releases/download/20220728/realcugan-ncnn-vulkan-20220728-macos.zip", "0df908cbb98b480f85897221b96d37b0bdb70f82d81b2c7037fe950dd5c0fa33"),
                of("https://github.com/nihui/realcugan-ncnn-vulkan/releases/download/20220728/realcugan-ncnn-vulkan-20220728-ubuntu.zip", "d745174bd04c0232c89d935b74799311008fda06bea4195f61be5f0f3cc087cb"),
            ],
        })
    }
}

impl Download {
    /// Whether `bytes` are the file expected.
    pub fn check(&self, bytes: &[u8]) -> Result<()> {
        use sha2::Digest;
        let got: String = sha2::Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if got != self.sha256 {
            bail!("the file downloaded is not the one PandEH expects, so nothing was installed (its SHA-256 is {got})");
        }
        Ok(())
    }
}

/// Install a downloaded release archive, once it is found to be the one expected. Returns
/// the program's path. Refused, a copy installed before stays as it was.
pub fn install_zip(u: Upscaler, bytes: &[u8]) -> Result<PathBuf> {
    u.download().context("nothing to install")?.check(bytes)?;
    unpack_zip(u, bytes)
}

/// Unpack a downloaded release archive into the upscalers folder. Returns the program's path.
fn unpack_zip(u: Upscaler, bytes: &[u8]) -> Result<PathBuf> {
    let Some(name) = u.program() else {
        bail!("nothing to install")
    };
    let dest = folder().join(name);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest)?;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        // `enclosed_name` refuses paths that would land outside the destination.
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out = dest.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut file)?;
        #[cfg(unix)]
        if out.file_name().is_some_and(|f| f.to_string_lossy() == name) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755));
        }
    }
    find(u).with_context(|| format!("the download did not contain {name}"))
}

/// Where upscaler programs are looked for first.
pub fn folder() -> PathBuf {
    crate::paths::data_dir().join("upscalers")
}

fn search(dir: &Path, file: &str, depth: u32) -> Option<PathBuf> {
    let direct = dir.join(file);
    if direct.is_file() {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .find_map(|e| search(&e.path(), file, depth - 1))
}

/// The program for an upscaler, if installed: in the `upscalers` folder
/// (up to two levels deep, as the release archives unpack), else on PATH.
pub fn find(u: Upscaler) -> Option<PathBuf> {
    let name = u.program()?;
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    search(&folder(), &file, 2).or_else(|| {
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|p| p.join(&file))
                .find(|p| p.is_file())
        })
    })
}

/// Held while a program runs: clearing the cache waits for it.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// How long upscaled pages stay on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Up to a size limit; the oldest go first.
    Limit,
    /// Until the gallery is closed.
    WhileOpen,
    /// Not at all: every page is upscaled again each time it is shown.
    Never,
}

impl Keep {
    pub const ALL: [Keep; 3] = [Keep::Limit, Keep::WhileOpen, Keep::Never];

    pub fn id(self) -> &'static str {
        match self {
            Keep::Limit => "limit",
            Keep::WhileOpen => "open",
            Keep::Never => "never",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Keep::Limit => "Keep on disk, up to a size limit",
            Keep::WhileOpen => "Keep only while the gallery is open",
            Keep::Never => "Never keep",
        }
    }

    pub fn from_id(s: &str) -> Keep {
        Keep::ALL
            .into_iter()
            .find(|k| k.id() == s)
            .unwrap_or(Keep::Limit)
    }
}

static KEEP: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static LIMIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 30);

pub fn set_policy(keep: Keep, limit_bytes: u64) {
    KEEP.store(
        Keep::ALL.iter().position(|k| *k == keep).unwrap_or(0) as u8,
        std::sync::atomic::Ordering::Relaxed,
    );
    LIMIT.store(limit_bytes, std::sync::atomic::Ordering::Relaxed);
}

pub fn keep() -> Keep {
    Keep::ALL[KEEP.load(std::sync::atomic::Ordering::Relaxed) as usize % 3]
}

/// Bytes of upscaled pages on disk.
pub fn cache_bytes() -> u64 {
    let Ok(files) = std::fs::read_dir(cache_dir()) else {
        return 0;
    };
    files
        .flatten()
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Remove the oldest upscaled pages until the size limit holds.
pub fn trim_cache() {
    let limit = LIMIT.load(std::sync::atomic::Ordering::Relaxed);
    let Ok(files) = std::fs::read_dir(cache_dir()) else {
        return;
    };
    let mut all: Vec<(std::time::SystemTime, u64, PathBuf)> = files
        .flatten()
        .filter_map(|f| {
            let m = f.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), f.path()))
        })
        .collect();
    let mut total: u64 = all.iter().map(|f| f.1).sum();
    all.sort();
    for (_, len, path) in all {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// How long one page may take before the program is stopped (seconds; 0 = no limit).
static TIMEOUT_SECS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(DEFAULT_TIMEOUT_SECS);
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

/// Pages that ran out of time this session: shown with the ordinary filters
/// instead of making the reader wait out the limit again.
static GAVE_UP: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
    std::sync::Mutex::new(None);

/// Set the per-page time limit (0 = no limit). Pages that timed out get another chance.
pub fn set_timeout(secs: u64) {
    TIMEOUT_SECS.store(secs, std::sync::atomic::Ordering::Relaxed);
    *GAVE_UP.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn timeout() -> Option<std::time::Duration> {
    let secs = TIMEOUT_SECS.load(std::sync::atomic::Ordering::Relaxed);
    (secs > 0).then(|| std::time::Duration::from_secs(secs))
}

/// Run `cmd`, stopping it if it is still going after `limit`. Returns its exit
/// status and what it wrote to stderr, or `None` if it was stopped.
pub fn run_with_timeout(
    cmd: &mut std::process::Command,
    limit: Option<std::time::Duration>,
) -> Result<Option<(std::process::ExitStatus, Vec<u8>)>> {
    use std::io::Read;
    use std::process::Stdio;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    // Drained on its own thread so a chatty program never blocks on a full pipe.
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr.as_mut() {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some((status, reader.join().unwrap_or_default())));
        }
        if limit.is_some_and(|l| start.elapsed() >= l) {
            let _ = child.kill();
            let _ = child.wait();
            // Not joined: a helper process it started could still hold the pipe open.
            return Ok(None);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Noise reduction asked of the upscaler (0 off, 1 light, 2 medium, 3 strong).
static DENOISE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);
/// Test-time augmentation: several passes per tile, a little cleaner, about 8x slower.
static TTA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub const DENOISE_LABELS: [&str; 4] = ["Off", "Light", "Medium", "Strong"];

/// Set the noise reduction (0-3) and extra-quality mode. Results made with other
/// settings are not reused (they are stored under other names).
pub fn set_quality(denoise: u8, tta: bool) {
    DENOISE.store(denoise.min(3), std::sync::atomic::Ordering::Relaxed);
    TTA.store(tta, std::sync::atomic::Ordering::Relaxed);
}

fn quality() -> (u8, bool) {
    (
        DENOISE.load(std::sync::atomic::Ordering::Relaxed),
        TTA.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// Whether `u` has a noise-reduction choice (Real-ESRGAN's anime model has none).
pub fn has_denoise(u: Upscaler) -> bool {
    matches!(u, Upscaler::Waifu2x | Upscaler::RealCugan)
}

/// Arguments after `-i <in> -o <out>`: 2x, the anime-oriented model, the chosen noise reduction.
fn args(u: Upscaler, (denoise, tta): (u8, bool)) -> Vec<String> {
    let n = match u {
        Upscaler::None => return Vec::new(),
        // waifu2x: -1 none, 0..3; light (1) was the fixed choice before.
        Upscaler::Waifu2x => ["-1", "1", "2", "3"][denoise as usize % 4],
        Upscaler::RealEsrgan => "realesr-animevideov3",
        // Real-CUGAN: 0 none, -1 "conservative" (the fixed choice before), 1..3.
        Upscaler::RealCugan => ["0", "-1", "1", "3"][denoise as usize % 4],
    };
    // One processing thread: with the default two, a batch run while the app draws on the
    // same card came out all black for some pages, in about half the runs (none in 12 with
    // one). Two threads were no faster anyway on an RTX 4070, nor were other tile sizes.
    let mut a: Vec<String> = ["-s", "2", "-n", n, "-j", "1:1:2"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if tta {
        a.push("-x".into());
    }
    a
}

/// File name of a finished page in the cache. "-2": results from before the
/// transparency fix are never read again; the quality settings are part of the name.
fn out_name(u: Upscaler, source_hash: &str, (denoise, tta): (u8, bool)) -> String {
    let n = if has_denoise(u) {
        format!("-n{denoise}")
    } else {
        String::new()
    };
    let x = if tta { "-x" } else { "" };
    format!("{source_hash}-{}{n}{x}-2.png", u.id())
}

/// The stored result for a `w` x `h` page, if there is one and it is exactly twice the size.
fn read_cached(out: &Path, w: u32, h: u32) -> Option<Rgba> {
    let d = crate::formats::decode(&std::fs::read(out).ok()?).ok()?;
    (d.img.w == w * 2 && d.img.h == h * 2).then_some(d.img)
}

// Pages go through the program in batches: starting it costs about a second (the
// model is loaded and the graphics card set up every time), while a page of a
// typical size takes a tenth of that. One worker runs the batches, the program
// sharing the graphics card with nothing else of ours.

/// How many pages read ahead go through the program together. Small enough that
/// a page asked for meanwhile waits for at most one such batch.
const AHEAD_BATCH: usize = 6;

struct Job {
    hash: String,
    u: Upscaler,
    q: (u8, bool),
    /// The page as an RGB picture, ready for the program.
    input: PathBuf,
    /// Asked for by the reader right now (else read ahead).
    urgent: bool,
    /// The read-ahead it came from (0 for the reader's own requests).
    ahead: u64,
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    /// Pages being upscaled right now.
    running: std::collections::HashSet<String>,
    /// Why a page could not be upscaled, kept so waiting readers can say.
    failed: std::collections::HashMap<String, String>,
    worker: bool,
    /// The current read-ahead; older ones stop.
    ahead: u64,
}

static QUEUE: std::sync::Mutex<Option<Queue>> = std::sync::Mutex::new(None);
static QUEUE_CV: std::sync::Condvar = std::sync::Condvar::new();

fn with_queue<T>(f: impl FnOnce(&mut Queue) -> T) -> T {
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    f(q.get_or_insert_with(Default::default))
}

static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Write `img` (opaque) as the RGB input the programs get. Without the alpha channel:
/// they enlarge alpha through a separate path that leaves garbage in the edge tiles
/// of pages whose size is not a tile multiple.
fn write_input(u: Upscaler, source_hash: &str, img: &Rgba) -> Result<PathBuf> {
    let cache = cache_dir();
    std::fs::create_dir_all(&cache)?;
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let input = cache.join(format!(
        "{source_hash}-{}-in{:x}-{serial}.png",
        u.id(),
        std::process::id()
    ));
    let rgb: Vec<u8> = img
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    image::save_buffer(&input, &rgb, img.w, img.h, image::ExtendedColorType::Rgb8)?;
    Ok(input)
}

fn gave_up(source_hash: &str) -> bool {
    GAVE_UP
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.contains(source_hash))
}

/// Upscale `img` 2x with `u`, reusing the disk cache when the page was done before.
/// How long results stay on disk follows the `Keep` policy.
pub fn run(u: Upscaler, source_hash: &str, img: &Rgba) -> Result<Rgba> {
    if find(u).is_none() {
        bail!("{} is not installed", u.label());
    }
    let q = quality();
    let out = cache_dir().join(out_name(u, source_hash, q));
    let finish = |done: Rgba| {
        match keep() {
            Keep::Never => {
                let _ = std::fs::remove_file(&out);
            }
            Keep::Limit => trim_cache(),
            Keep::WhileOpen => {}
        }
        Ok(done)
    };
    if let Some(done) = read_cached(&out, img.w, img.h) {
        return finish(done);
    }
    if gave_up(source_hash) {
        bail!("{} ran out of time on this page earlier", u.label());
    }
    // Pages with real transparency are left to the ordinary filters (see above).
    if img.data.as_chunks::<4>().0.iter().any(|p| p[3] != 255) {
        bail!("the page has transparency");
    }
    // Queued already (read ahead, or for another view of the same page): move it to the front.
    let queued = with_queue(|qu| {
        qu.failed.remove(source_hash);
        let mut found = qu.running.contains(source_hash);
        for j in qu
            .jobs
            .iter_mut()
            .filter(|j| j.hash == source_hash && j.u == u && j.q == q)
        {
            j.urgent = true;
            found = true;
        }
        found
    });
    if !queued {
        let input = write_input(u, source_hash, img)?;
        // Another request for the page may have queued it while this one wrote its input.
        let pushed = with_queue(|qu| {
            let there = qu.running.contains(source_hash)
                || qu
                    .jobs
                    .iter()
                    .any(|j| j.hash == source_hash && j.u == u && j.q == q);
            if !there {
                qu.jobs.push(Job {
                    hash: source_hash.to_string(),
                    u,
                    q,
                    input: input.clone(),
                    urgent: true,
                    ahead: 0,
                });
            }
            !there
        });
        if pushed {
            start_worker();
        } else {
            let _ = std::fs::remove_file(&input);
        }
    }
    QUEUE_CV.notify_all();
    let mut guard = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let qu = guard.get_or_insert_with(Default::default);
        let waiting = qu.running.contains(source_hash)
            || qu
                .jobs
                .iter()
                .any(|j| j.hash == source_hash && j.u == u && j.q == q);
        if !waiting {
            let failed = qu.failed.get(source_hash).cloned();
            drop(guard);
            if let Some(done) = read_cached(&out, img.w, img.h) {
                return finish(done);
            }
            match failed {
                Some(e) => bail!("{e}"),
                None => bail!("{} produced an unusable picture", u.label()),
            }
        }
        guard = QUEUE_CV.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
}

fn start_worker() {
    let start = with_queue(|qu| !std::mem::replace(&mut qu.worker, true));
    if start {
        let spawned = std::thread::Builder::new()
            .name("upscaler".into())
            .spawn(|| loop {
                // Left by an earlier run that ended mid-batch.
                static SWEPT: std::sync::Once = std::sync::Once::new();
                SWEPT.call_once(|| {
                    let mine = format!("batch{:x}-", std::process::id());
                    for e in std::fs::read_dir(cache_dir())
                        .into_iter()
                        .flatten()
                        .flatten()
                    {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if name.starts_with("batch") && !name.starts_with(&mine) {
                            let _ = std::fs::remove_dir_all(e.path());
                        }
                    }
                });
                let batch = next_batch();
                run_batch(batch);
                QUEUE_CV.notify_all();
            });
        if spawned.is_err() {
            with_queue(|qu| qu.worker = false);
        }
    }
}

/// Wait for work and take the next batch: every page the reader is waiting for, or else
/// a few read-ahead pages, all for the same program and settings.
fn next_batch() -> Vec<Job> {
    let mut guard = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let qu = guard.get_or_insert_with(Default::default);
        if !qu.jobs.is_empty() {
            let urgent = qu.jobs.iter().any(|j| j.urgent);
            let first = qu
                .jobs
                .iter()
                .position(|j| j.urgent || !urgent)
                .unwrap_or(0);
            let (u, q) = (qu.jobs[first].u, qu.jobs[first].q);
            let mut batch = Vec::new();
            let mut i = 0;
            while i < qu.jobs.len() {
                let j = &qu.jobs[i];
                let fits =
                    j.u == u && j.q == q && (j.urgent || (!urgent && batch.len() < AHEAD_BATCH));
                if fits && !batch.iter().any(|b: &Job| b.hash == j.hash) {
                    let j = qu.jobs.remove(i);
                    qu.running.insert(j.hash.clone());
                    batch.push(j);
                } else {
                    i += 1;
                }
            }
            return batch;
        }
        guard = QUEUE_CV.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
}

/// Run the program once over the batch's pages and file each result in the cache.
fn run_batch(batch: Vec<Job>) {
    let Some(first) = batch.first() else { return };
    let (u, q) = (first.u, first.q);
    let fail_all = |batch: &[Job], why: String| {
        with_queue(|qu| {
            for j in batch {
                qu.running.remove(&j.hash);
                qu.failed.insert(j.hash.clone(), why.clone());
            }
        });
    };
    let Some(program) = find(u) else {
        fail_all(&batch, format!("{} is not installed", u.label()));
        for j in &batch {
            let _ = std::fs::remove_file(&j.input);
        }
        return;
    };
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // Absolute: the program runs in its own folder.
    let cache = std::path::absolute(cache_dir()).unwrap_or_else(|_| cache_dir());
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = cache.join(format!("batch{:x}-{serial}", std::process::id()));
    let (indir, outdir) = (dir.join("in"), dir.join("out"));
    let made = std::fs::create_dir_all(&indir).and_then(|_| std::fs::create_dir_all(&outdir));
    if let Err(e) = made {
        fail_all(&batch, format!("could not make a working folder: {e}"));
        return;
    }
    for j in &batch {
        if std::fs::rename(&j.input, indir.join(format!("{}.png", j.hash))).is_err() {
            let _ = std::fs::remove_file(&j.input);
        }
    }
    let mut cmd = std::process::Command::new(&program);
    cmd.arg("-i")
        .arg(&indir)
        .arg("-o")
        .arg(&outdir)
        .args(["-f", "png"])
        .args(args(u, q));
    // The programs find their model files relative to their own folder.
    if let Some(dir) = program.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    // The time limit is per page, so a batch gets that much for each of its pages.
    let limit = timeout().map(|l| l * batch.len() as u32);
    let result = run_with_timeout(&mut cmd, limit);
    let why = match &result {
        Err(e) => Some(format!("starting {}: {e:#}", program.display())),
        Ok(None) => {
            let mut gave = GAVE_UP.lock().unwrap_or_else(|e| e.into_inner());
            let set = gave.get_or_insert_with(Default::default);
            // Pages it finished in time are kept; the rest are not tried again.
            for j in &batch {
                if !outdir.join(format!("{}.png", j.hash)).is_file() {
                    set.insert(j.hash.clone());
                }
            }
            Some(format!(
                "{} took longer than {} s a page and was stopped",
                u.label(),
                timeout().map_or(0, |l| l.as_secs())
            ))
        }
        Ok(Some((status, stderr))) if !status.success() => Some(format!(
            "{} failed: {}",
            u.label(),
            String::from_utf8_lossy(stderr)
                .lines()
                .last()
                .unwrap_or("no output")
        )),
        Ok(Some(_)) => None,
    };
    with_queue(|qu| {
        for j in &batch {
            let made = outdir.join(format!("{}.png", j.hash));
            // Renaming replaces an older result in one step, so a reader never finds none.
            let out = cache.join(out_name(u, &j.hash, q));
            if made.is_file() && std::fs::rename(&made, &out).is_ok() {
                qu.failed.remove(&j.hash);
            } else {
                qu.failed.insert(
                    j.hash.clone(),
                    why.clone()
                        .unwrap_or_else(|| format!("{} made nothing for this page", u.label())),
                );
            }
            qu.running.remove(&j.hash);
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
    if keep() == Keep::Limit {
        trim_cache();
    }
}

/// Read pages ahead and upscale them in batches, in the order given (the reader passes
/// the gallery from the current page on). `enlarged(w, h)` says whether a page of that
/// size is shown bigger than it is, the only case the upscaler is used for. Replaces any
/// earlier read-ahead; pages it queued and not yet started are dropped.
pub fn ahead(
    u: Upscaler,
    sources: Vec<std::sync::Arc<crate::io::PageSource>>,
    enlarged: impl Fn(u32, u32) -> bool + Send + 'static,
) {
    let gen = stop_ahead();
    if u == Upscaler::None || keep() == Keep::Never || find(u).is_none() {
        return;
    }
    let q = quality();
    let current = move || with_queue(|qu| qu.ahead == gen);
    let _ = std::thread::Builder::new()
        .name("upscale-ahead".into())
        .spawn(move || {
            for src in sources {
                // Keep only a couple of batches waiting: the program sets the pace.
                loop {
                    if !current() {
                        return;
                    }
                    let waiting =
                        with_queue(|qu| qu.jobs.iter().filter(|j| j.ahead == gen).count());
                    if waiting < AHEAD_BATCH * 2 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                let Ok(bytes) = crate::io::read_page(&src) else {
                    continue;
                };
                // Animations are never upscaled (see `pages`).
                if matches!(crate::decode::decode_animation(&bytes), Ok(Some(_))) {
                    continue;
                }
                let hash = blake3::hash(&bytes).to_hex();
                let hash = &hash.as_str()[..32];
                if gave_up(hash) || cache_dir().join(out_name(u, hash, q)).is_file() {
                    continue;
                }
                let Ok(d) = crate::formats::decode(&bytes) else {
                    continue;
                };
                if !enlarged(d.img.w, d.img.h)
                    || d.img.data.as_chunks::<4>().0.iter().any(|p| p[3] != 255)
                {
                    continue;
                }
                let busy = with_queue(|qu| {
                    qu.running.contains(hash) || qu.jobs.iter().any(|j| j.hash == hash)
                });
                if busy {
                    continue;
                }
                let Ok(input) = write_input(u, hash, &d.img) else {
                    continue;
                };
                let queued = with_queue(|qu| {
                    if qu.ahead != gen {
                        return false;
                    }
                    qu.jobs.push(Job {
                        hash: hash.to_string(),
                        u,
                        q,
                        input: input.clone(),
                        urgent: false,
                        ahead: gen,
                    });
                    true
                });
                if !queued {
                    let _ = std::fs::remove_file(&input);
                    return;
                }
                start_worker();
                QUEUE_CV.notify_all();
            }
        });
}

/// Stop reading ahead (the gallery was closed or the settings changed). Returns the
/// number the next read-ahead runs under.
pub fn stop_ahead() -> u64 {
    let dropped: Vec<PathBuf> = with_queue(|qu| {
        qu.ahead += 1;
        let (gone, kept): (Vec<Job>, Vec<Job>) = std::mem::take(&mut qu.jobs)
            .into_iter()
            .partition(|j| !j.urgent && j.ahead != 0);
        qu.jobs = kept;
        gone.into_iter().map(|j| j.input).collect()
    });
    for p in dropped {
        let _ = std::fs::remove_file(p);
    }
    with_queue(|qu| qu.ahead)
}

/// Where upscaled pages are kept.
pub fn cache_dir() -> PathBuf {
    crate::paths::data_dir().join("upscaled")
}

/// Delete every stored upscaled page. Returns how many files went. Waits for a
/// running upscaler, so it never pulls files out from under one: call it off the UI thread.
pub fn clear_cache() -> usize {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(files) = std::fs::read_dir(cache_dir()) else {
        return 0;
    };
    files
        .flatten()
        .filter(|f| std::fs::remove_file(f.path()).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn quality_settings_reach_the_program_and_the_cache_name() {
        let a = args(Upscaler::Waifu2x, (1, false));
        assert_eq!(a, ["-s", "2", "-n", "1", "-j", "1:1:2"]);
        assert_eq!(
            args(Upscaler::Waifu2x, (0, true))
                .iter()
                .filter(|s| *s == "-1" || *s == "-x")
                .count(),
            2
        );
        assert_eq!(args(Upscaler::RealCugan, (1, false))[3], "-1");
        // Results made with other settings are never mistaken for these.
        assert_ne!(
            out_name(Upscaler::Waifu2x, "h", (1, false)),
            out_name(Upscaler::Waifu2x, "h", (2, false))
        );
        assert_ne!(
            out_name(Upscaler::Waifu2x, "h", (1, false)),
            out_name(Upscaler::Waifu2x, "h", (1, true))
        );
        // Real-ESRGAN has no noise choice, so it does not split its results by one.
        assert_eq!(
            out_name(Upscaler::RealEsrgan, "h", (1, false)),
            out_name(Upscaler::RealEsrgan, "h", (3, false))
        );
    }

    #[test]
    fn a_program_that_runs_too_long_is_stopped() {
        let sleeper = |secs: u32| {
            if cfg!(windows) {
                let mut c = std::process::Command::new("ping");
                c.args(["-n", &(secs + 1).to_string(), "127.0.0.1"]);
                c
            } else {
                let mut c = std::process::Command::new("sleep");
                c.arg(secs.to_string());
                c
            }
        };
        let start = std::time::Instant::now();
        let out = run_with_timeout(
            &mut sleeper(30),
            Some(std::time::Duration::from_millis(500)),
        )
        .unwrap();
        assert!(out.is_none(), "should have been stopped");
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
        // Within the limit, the exit status comes back.
        let out =
            run_with_timeout(&mut sleeper(0), Some(std::time::Duration::from_secs(20))).unwrap();
        assert!(out.is_some_and(|(status, _)| status.success()));
    }

    #[test]
    fn every_upscaler_is_installed_from_one_known_file() {
        let mut sums = std::collections::HashSet::new();
        for u in Upscaler::ALL {
            let Some(all) = u.downloads() else { continue };
            for (d, words) in all
                .iter()
                .zip([&["windows"][..], &["macos"], &["linux", "ubuntu"]])
            {
                assert!(d.url.starts_with("https://github.com/"), "{}", d.url);
                assert!(!d.url.contains("latest"), "{}", d.url);
                let file = d.url.rsplit('/').next().unwrap();
                assert!(file.starts_with(u.program().unwrap()), "{file}");
                assert!(words.iter().any(|w| file.contains(w)), "{file}");
                let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
                assert!(d.sha256.len() == 64 && d.sha256.bytes().all(hex), "{file}");
                assert!(sums.insert(d.sha256), "{file}: the same checksum twice");
            }
        }
        // SHA-256 of "abc", from the standard.
        let abc = Download {
            url: "",
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        abc.check(b"abc").unwrap();
        assert!(abc.check(b"abd").is_err());
    }

    #[test]
    fn installs_from_a_release_archive_and_ignores_unsafe_paths() {
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("PANDEH_DATA", tmp.path());
        assert!(find(Upscaler::Waifu2x).is_none());

        // Shaped like the real downloads: one top folder holding the program and its models.
        let exe = if cfg!(windows) {
            "waifu2x-ncnn-vulkan.exe"
        } else {
            "waifu2x-ncnn-vulkan"
        };
        let mut bytes = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file(format!("waifu2x-ncnn-vulkan-20250915-windows/{exe}"), opts)
                .unwrap();
            zip.write_all(b"program").unwrap();
            zip.start_file(
                "waifu2x-ncnn-vulkan-20250915-windows/models-cunet/noise1_scale2.0x_model.bin",
                opts,
            )
            .unwrap();
            zip.write_all(b"model").unwrap();
            zip.start_file("../../escaped.txt", opts).unwrap();
            zip.write_all(b"nope").unwrap();
            zip.finish().unwrap();
        }
        let program = unpack_zip(Upscaler::Waifu2x, &bytes).unwrap();
        assert!(program.starts_with(folder()) && program.ends_with(exe));
        assert_eq!(find(Upscaler::Waifu2x), Some(program.clone()));
        assert!(program
            .parent()
            .unwrap()
            .join("models-cunet")
            .join("noise1_scale2.0x_model.bin")
            .is_file());
        assert!(
            !tmp.path().join("escaped.txt").exists()
                && !tmp.path().parent().unwrap().join("escaped.txt").exists()
        );
        // One that is not the file expected is not installed, whatever is in it; the copy
        // from before stays.
        let err = install_zip(Upscaler::Waifu2x, &bytes).unwrap_err();
        assert!(err.to_string().contains("not the one"), "{err:#}");
        assert_eq!(find(Upscaler::Waifu2x), Some(program));
        // An archive without the program is an error, not a silent success.
        assert!(unpack_zip(Upscaler::RealCugan, &bytes).is_err());
        std::env::remove_var("PANDEH_DATA");
    }
}
