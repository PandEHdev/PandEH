//! Background library scanner.
//!
//! Scans only list directories and read sizes/mtimes; they never decode
//! images. A rescan lists the root once and then only folders whose modified
//! time changed (container folders are always listed, since a change inside
//! a child does not touch the parent's mtime). At most `io_threads` requests
//! hit the share at a time.
//!
//! The price: a page overwritten in place, under its own name, changes no
//! folder's modified time, and is not noticed. Checking for it would list every
//! gallery's folder on every rescan. Details -> Refresh does it for one (`look_again`).
//!
//! Identity is the fingerprint: a gallery that vanished from one path and
//! appeared at another (in any root) keeps its row, tags and progress.

use crate::{fingerprint::fingerprint, meta::default_title, natsort::natural_cmp, now_ms};
use anyhow::{anyhow, Result};
use crossbeam_channel as chan;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "gif", "webp", "avif", "bmp", "tif", "tiff", "jxl",
    "heic", "heif", "tga", "ico", "psd",
];
pub const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mkv", "mov"];
pub const ARCHIVE_EXTS: &[&str] = &["zip", "cbz"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Video,
    Archive,
    Other,
}

/// Classify by extension. Used only to decide what counts as a page during
/// scans; decoding always sniffs the real format from the file's first bytes.
pub fn classify(name: &str) -> FileKind {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return FileKind::Other;
    };
    let ext = ext.to_ascii_lowercase();
    let ext = ext.as_str();
    if IMAGE_EXTS.contains(&ext) {
        FileKind::Image
    } else if VIDEO_EXTS.contains(&ext) {
        FileKind::Video
    } else if ARCHIVE_EXTS.contains(&ext) {
        FileKind::Archive
    } else {
        FileKind::Other
    }
}

pub const KIND_FOLDER: i64 = 0;
pub const KIND_ARCHIVE: i64 = 1;

#[derive(Clone, Debug)]
pub struct ScanOptions {
    /// Maximum simultaneous requests to the share.
    pub io_threads: usize,
    /// Ignore stored modified times and list everything.
    pub force: bool,
    /// Take sub-folder modified times straight from the parent's listing
    /// (one round trip per folder of folders). `None` decides per root: yes on
    /// a network share, no on a local volume, where NTFS serves those times
    /// from a lazily updated index and each folder is checked directly instead.
    pub trust_listing: Option<bool>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            io_threads: 8,
            force: false,
            trust_listing: None,
        }
    }
}

/// Live counters the UI can poll while a scan runs.
#[derive(Default)]
pub struct ScanProgress {
    pub running: AtomicBool,
    pub cancel: AtomicBool,
    pub dirs_listed: AtomicU64,
    pub galleries_seen: AtomicU64,
    pub added: AtomicU64,
    pub updated: AtomicU64,
}

#[derive(Clone, Debug, Default)]
pub struct ScanReport {
    pub roots_scanned: u64,
    pub roots_offline: Vec<String>,
    pub dirs_listed: u64,
    pub galleries_seen: u64,
    pub added: u64,
    pub updated: u64,
    pub moved: u64,
    pub missing: u64,
    pub restored: u64,
    pub errors: Vec<String>,
    /// Galleries whose page list was rewritten (changed contents, or moved): anything
    /// kept in memory by (gallery, page number) for them is out of date.
    pub changed: Vec<i64>,
    /// Galleries new in the library.
    pub new: Vec<i64>,
    pub cancelled: bool,
    /// Only the files it was given were looked at (see `scan_files`), not the library.
    pub files_only: bool,
    pub elapsed: Duration,
}

#[derive(Clone, Debug)]
struct PageEntry {
    name: String,
    size: i64,
    mtime: i64,
}

/// A gallery as found on disk.
struct Found {
    root_id: i64,
    rel: String,
    kind: i64,
    mtime: i64,
    size: i64,
    pages: Vec<PageEntry>,
    fp: String,
    /// Sidecar metadata files found beside the pages: (name, content).
    sidecars: Vec<(String, Vec<u8>)>,
}

struct DirListing {
    rel: String,
    mtime: i64,
    subdir_count: i64,
    pages: Vec<PageEntry>,
    sidecars: Vec<(String, Vec<u8>)>,
    unchanged_dirs: Vec<String>,
    unchanged_archives: Vec<String>,
}

enum Job {
    Dir { rel: String, mtime: i64 },
    Archive { rel: String, size: i64, mtime: i64 },
    Stop,
}

enum Msg {
    Dir(DirListing),
    Archive(Found),
    Error { rel: String, err: String },
    Done,
}

struct KnownGal {
    id: i64,
    mtime: i64,
    size: i64,
    kind: i64,
    fp: String,
    missing: bool,
}

/// What the database already knows about one root.
#[derive(Default)]
struct Known {
    dirs: HashMap<String, (i64, i64)>,
    gal: HashMap<String, KnownGal>,
    /// Folder path -> galleries that live directly in it (itself, or archives inside).
    by_dir: HashMap<String, Vec<i64>>,
}

fn load_known(conn: &Connection, root_id: i64) -> Result<Known> {
    let mut k = Known::default();
    let mut st = conn.prepare("SELECT path, mtime, subdirs FROM dirs WHERE root_id=?1")?;
    let mut rows = st.query([root_id])?;
    while let Some(r) = rows.next()? {
        k.dirs.insert(r.get(0)?, (r.get(1)?, r.get(2)?));
    }
    let mut st = conn.prepare("SELECT path, id, mtime, size_bytes, kind, fingerprint, missing FROM galleries WHERE root_id=?1")?;
    let mut rows = st.query([root_id])?;
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        let g = KnownGal {
            id: r.get(1)?,
            mtime: r.get(2)?,
            size: r.get(3)?,
            kind: r.get(4)?,
            fp: r.get(5)?,
            missing: r.get::<_, i64>(6)? != 0,
        };
        let dir = if g.kind == KIND_ARCHIVE {
            parent_of(&path).to_string()
        } else {
            path.clone()
        };
        k.by_dir.entry(dir).or_default().push(g.id);
        k.gal.insert(path, g);
    }
    Ok(k)
}

fn parent_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

fn name_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(_, n)| n).unwrap_or(rel)
}

fn join_rel(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

/// Folder names compare without regard to case on Windows.
fn fold(rel: &str) -> String {
    if cfg!(windows) {
        rel.to_lowercase()
    } else {
        rel.to_string()
    }
}

/// If `inner` is a folder inside `outer`, its path relative to `outer` (folded, '/'-separated).
fn nested_rel(outer: &str, inner: &str) -> Option<String> {
    let norm = |p: &str| fold(p.replace('\\', "/").trim_end_matches('/'));
    let (outer, inner) = (norm(outer), norm(inner));
    let rest = inner.strip_prefix(&outer)?.strip_prefix('/')?;
    (!rest.is_empty()).then(|| rest.to_string())
}

/// Whether `inner` is the folder `outer` or somewhere in it, going by the paths alone (nothing
/// is read from the disk).
pub fn is_inside(outer: &str, inner: &str) -> bool {
    let norm = |p: &str| fold(p.trim().replace('\\', "/").trim_end_matches('/'));
    norm(outer) == norm(inner) || nested_rel(outer.trim(), inner.trim()).is_some()
}

/// The download whose pictures are collected in a folder of this name
/// ("Title.<its number>.images").
fn download_folder(name: &str) -> Option<i64> {
    let (title, id) = name.strip_suffix(".images")?.rsplit_once('.')?;
    (!title.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
        .then(|| id.parse().ok())
        .flatten()
}

/// Whether a change at `path` is only PandEH's own work in a library folder, which no scan
/// would show: a download that isn't finished (it writes every few seconds), a file being
/// written under a temporary name, or the trash. What comes out of it is another path.
pub fn only_temporary(roots: &[PathBuf], path: &Path) -> bool {
    let mut inside = roots
        .iter()
        .filter_map(|r| path.strip_prefix(r).ok())
        .peekable();
    inside.peek().is_some()
        && inside.all(|rel| {
            let unfinished = rel.extension().is_some_and(|e| e == "part");
            unfinished
                || rel.components().any(|c| {
                    let name = c.as_os_str().to_string_lossy();
                    name.starts_with('.') || download_folder(&name).is_some()
                })
        })
}

/// Absolute path of a root-relative, '/'-separated path.
pub fn abs_path(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for c in rel.split('/').filter(|c| !c.is_empty()) {
        p.push(c);
    }
    p
}

/// The latest "date added" (ms) a rescan allows: the folder's (or archive's) date. A rescan
/// only ever moves it earlier: a folder's date rises whenever pages are added, but only goes
/// back when someone sets it back. An unknown date (0 or before 1970) changes nothing.
fn added_floor(f: &Found) -> i64 {
    if f.mtime > 0 {
        now_ms().min(f.mtime / 1_000_000)
    } else {
        i64::MAX
    }
}

fn mtime_ns(t: std::io::Result<SystemTime>) -> i64 {
    match t {
        Ok(t) => match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i64,
            Err(e) => -(e.duration().as_nanos() as i64),
        },
        Err(_) => 0,
    }
}

struct WorkerCtx {
    root_id: i64,
    root_path: PathBuf,
    known: Arc<Known>,
    force: bool,
    trust_listing: bool,
    /// Sub-folders that are library roots themselves: they are scanned as their own root, not as part of this one.
    nested_roots: Arc<HashSet<String>>,
    /// Downloads not finished: the folder one collects its pictures in is not a gallery yet.
    unfinished: Arc<HashSet<i64>>,
    jobs_tx: chan::Sender<Job>,
    jobs_rx: chan::Receiver<Job>,
    out: chan::Sender<Msg>,
    pending: Arc<AtomicUsize>,
    progress: Arc<ScanProgress>,
}

fn worker(ctx: WorkerCtx) {
    for job in ctx.jobs_rx.iter() {
        let cancelled = ctx.progress.cancel.load(Ordering::Relaxed);
        match job {
            Job::Stop => break,
            Job::Dir { rel, mtime } => {
                let _on = crate::log::on_file(&rel);
                if !cancelled {
                    match list_dir(&ctx, &rel, mtime) {
                        Ok(l) => {
                            ctx.progress.dirs_listed.fetch_add(1, Ordering::Relaxed);
                            let _ = ctx.out.send(Msg::Dir(l));
                        }
                        Err(e) => {
                            let _ = ctx.out.send(Msg::Error {
                                rel,
                                err: e.to_string(),
                            });
                        }
                    }
                }
            }
            Job::Archive { rel, size, mtime } => {
                let _on = crate::log::on_file(&rel);
                if !cancelled {
                    match read_archive(&ctx, &rel, size, mtime) {
                        Ok(Some(f)) => {
                            let _ = ctx.out.send(Msg::Archive(f));
                        }
                        Ok(None) => {}
                        Err(e) => {
                            let _ = ctx.out.send(Msg::Error {
                                rel,
                                err: e.to_string(),
                            });
                        }
                    }
                }
            }
        }
        if ctx.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
            let _ = ctx.out.send(Msg::Done);
        }
    }
}

fn enqueue(ctx: &WorkerCtx, job: Job) {
    ctx.pending.fetch_add(1, Ordering::AcqRel);
    let _ = ctx.jobs_tx.send(job);
}

/// Whether a file of this name is shown as a page that is a picture.
pub(crate) fn is_picture(name: &str) -> bool {
    matches!(classify(name), FileKind::Image)
}

/// One directory listing. Sizes and mtimes come with the listing on Windows,
/// so this is a single round trip per folder.
fn list_dir(ctx: &WorkerCtx, rel: &str, mtime: i64) -> Result<DirListing> {
    let abs = abs_path(&ctx.root_path, rel);
    let mut l = DirListing {
        rel: rel.to_string(),
        mtime,
        subdir_count: 0,
        pages: Vec::new(),
        sidecars: Vec::new(),
        unchanged_dirs: Vec::new(),
        unchanged_archives: Vec::new(),
    };
    let mut sidecar_names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(&abs)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if ctx.nested_roots.contains(&fold(&join_rel(rel, &name))) {
                continue;
            }
            l.subdir_count += 1;
            if download_folder(&name).is_some_and(|id| ctx.unfinished.contains(&id)) {
                continue;
            }
            let md = if ctx.trust_listing {
                entry.metadata()?
            } else {
                std::fs::metadata(entry.path())?
            };
            let child_mtime = mtime_ns(md.modified());
            let child = join_rel(rel, &name);
            match ctx.known.dirs.get(&child) {
                Some(&(m, subdirs)) if !ctx.force && m == child_mtime && subdirs == 0 => {
                    l.unchanged_dirs.push(child)
                }
                _ => enqueue(
                    ctx,
                    Job::Dir {
                        rel: child,
                        mtime: child_mtime,
                    },
                ),
            }
            continue;
        }
        match classify(&name) {
            FileKind::Image | FileKind::Video => {
                let md = entry.metadata()?;
                l.pages.push(PageEntry {
                    name,
                    size: md.len() as i64,
                    mtime: mtime_ns(md.modified()),
                });
            }
            FileKind::Archive => {
                let md = entry.metadata()?;
                let (size, m) = (md.len() as i64, mtime_ns(md.modified()));
                let child = join_rel(rel, &name);
                match ctx.known.gal.get(&child) {
                    Some(g)
                        if !ctx.force
                            && g.kind == KIND_ARCHIVE
                            && g.mtime == m
                            && g.size == size =>
                    {
                        l.unchanged_archives.push(child)
                    }
                    _ => enqueue(
                        ctx,
                        Job::Archive {
                            rel: child,
                            size,
                            mtime: m,
                        },
                    ),
                }
            }
            FileKind::Other => {
                if crate::meta::is_sidecar(&name) {
                    sidecar_names.push(name);
                }
            }
        }
    }
    // Metadata files are read only for folders that are galleries.
    if !l.pages.is_empty() {
        for name in sidecar_names {
            if let Ok(bytes) = std::fs::read(abs.join(&name)) {
                if bytes.len() <= 4 << 20 {
                    l.sidecars.push((name, bytes));
                }
            }
        }
    }
    l.pages.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    Ok(l)
}

/// Read an archive's central directory (no extraction).
fn read_archive(ctx: &WorkerCtx, rel: &str, size: i64, mtime: i64) -> Result<Option<Found>> {
    let file = std::fs::File::open(abs_path(&ctx.root_path, rel))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file))?;
    let mut pages = Vec::new();
    let mut sidecar_entries = Vec::new();
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i)?;
        if e.is_dir() {
            continue;
        }
        let name = e.name()?.replace('\\', "/");
        if crate::meta::is_sidecar(&name) && e.size() <= 4 << 20 {
            sidecar_entries.push((i, name.clone()));
        }
        if matches!(classify(&name), FileKind::Image | FileKind::Video)
            && !name_of(&name).starts_with('.')
        {
            pages.push(PageEntry {
                name,
                size: e.size() as i64,
                mtime,
            });
        }
    }
    if pages.is_empty() {
        return Ok(None);
    }
    pages.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    let fp = fingerprint(pages.iter().map(|p| (p.name.as_str(), p.size)));
    let mut sidecars = Vec::new();
    for (i, name) in sidecar_entries {
        let mut buf = Vec::new();
        // The size it claims was checked above; what it unpacks to is limited here.
        let read = zip.by_index(i)?.take((4 << 20) + 1).read_to_end(&mut buf);
        if read.is_ok_and(|n| n <= 4 << 20) {
            sidecars.push((name, buf));
        }
    }
    Ok(Some(Found {
        root_id: ctx.root_id,
        rel: rel.to_string(),
        kind: KIND_ARCHIVE,
        mtime,
        size,
        pages,
        fp,
        sidecars,
    }))
}

struct Writer<'a> {
    conn: &'a Connection,
    progress: &'a ScanProgress,
    report: &'a mut ScanReport,
    /// Gallery ids confirmed present on disk during this scan.
    seen: &'a mut HashSet<i64>,
    /// New paths whose fingerprint matches an existing row: move or duplicate, decided at the end.
    deferred: &'a mut Vec<Found>,
    in_tx: bool,
    tx_ops: usize,
    tx_started: Instant,
}

impl Writer<'_> {
    fn begin(&mut self) -> Result<()> {
        if !self.in_tx {
            self.conn.execute_batch("BEGIN IMMEDIATE")?;
            self.in_tx = true;
            self.tx_ops = 0;
            self.tx_started = Instant::now();
        }
        Ok(())
    }

    fn commit(&mut self) -> Result<()> {
        if self.in_tx {
            self.conn.execute_batch("COMMIT")?;
            self.in_tx = false;
        }
        Ok(())
    }

    /// Commit periodically so the UI sees galleries as they appear.
    fn op(&mut self) -> Result<()> {
        self.begin()?;
        self.tx_ops += 1;
        if self.tx_ops >= 1000 || self.tx_started.elapsed() > Duration::from_millis(500) {
            self.commit()?;
            self.begin()?;
        }
        Ok(())
    }

    fn write_pages(&self, id: i64, pages: &[PageEntry]) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM pages WHERE gallery_id=?1")?
            .execute([id])?;
        let mut st = self
            .conn
            .prepare_cached("INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for (i, p) in pages.iter().enumerate() {
            st.execute(params![id, i as i64, p.name, p.size, p.mtime])?;
        }
        Ok(())
    }

    fn insert(&mut self, f: &Found) -> Result<i64> {
        self.op()?;
        let folder_name = name_of(&f.rel);
        let folder_name = if folder_name.is_empty() {
            self.conn
                .query_row("SELECT name FROM roots WHERE id=?1", [f.root_id], |r| {
                    r.get::<_, String>(0)
                })?
        } else {
            folder_name.to_string()
        };
        // A sensible "date added" for the initial import: the folder's own date.
        let added = now_ms().min(f.mtime / 1_000_000).max(0);
        self.conn
            .prepare_cached(
                "INSERT INTO galleries(root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?
            .execute(params![
                f.root_id,
                f.rel,
                f.kind,
                folder_name,
                default_title(&folder_name),
                f.fp,
                f.pages.len() as i64,
                f.size,
                f.mtime,
                added
            ])?;
        let id = self.conn.last_insert_rowid();
        self.write_pages(id, &f.pages)?;
        crate::meta::apply_import(self.conn, id, &folder_name, &f.sidecars, false)?;
        self.seen.insert(id);
        self.report.new.push(id);
        self.report.added += 1;
        self.progress.added.fetch_add(1, Ordering::Relaxed);
        Ok(id)
    }

    /// Same path, changed contents. A folder whose date was set back (as after a move that
    /// had stamped every folder with the move's date) brings "date added" back with it.
    fn update(&mut self, id: i64, f: &Found) -> Result<()> {
        self.op()?;
        let n = f.pages.len() as i64;
        self.conn
            .prepare_cached(
                "UPDATE galleries SET kind=?2, fingerprint=?3, page_count=?4, size_bytes=?5, mtime=?6, missing=0,
                 cover_page=MIN(cover_page, ?4 - 1), last_page=MIN(last_page, ?4 - 1),
                 added_at=MIN(added_at, ?7) WHERE id=?1",
            )?
            .execute(params![id, f.kind, f.fp, n, f.size, f.mtime, added_floor(f)])?;
        self.write_pages(id, &f.pages)?;
        if !f.sidecars.is_empty() {
            crate::meta::apply_import(self.conn, id, name_of(&f.rel), &f.sidecars, false)?;
        }
        self.report.updated += 1;
        self.report.changed.push(id);
        self.progress.updated.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// The gallery `id` now lives at `f`'s root and path.
    fn relocate(&mut self, id: i64, f: &Found) -> Result<()> {
        self.op()?;
        let new_name = name_of(&f.rel).to_string();
        self.conn
            .prepare_cached(
                "UPDATE galleries SET root_id=?2, path=?3, kind=?4, folder_name=?5, page_count=?6,
                 size_bytes=?7, mtime=?8, missing=0, added_at=MIN(added_at, ?9) WHERE id=?1",
            )?
            .execute(params![
                id,
                f.root_id,
                f.rel,
                f.kind,
                new_name,
                f.pages.len() as i64,
                f.size,
                f.mtime,
                added_floor(f)
            ])?;
        self.write_pages(id, &f.pages)?;
        // The title and name-derived tags follow the rename (unless the user edited the title);
        // tags already present, imported or manual, stay.
        crate::meta::apply_import(self.conn, id, &new_name, &f.sidecars, false)?;
        self.seen.insert(id);
        self.report.moved += 1;
        self.report.changed.push(id);
        Ok(())
    }

    fn mark_seen(&mut self, id: i64, was_missing: bool) -> Result<()> {
        self.seen.insert(id);
        if was_missing {
            self.op()?;
            self.conn
                .execute("UPDATE galleries SET missing=0 WHERE id=?1", [id])?;
            self.report.restored += 1;
        }
        Ok(())
    }

    fn row_at(&self, root_id: i64, rel: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .prepare_cached("SELECT id FROM galleries WHERE root_id=?1 AND path=?2")?
            .query_row(params![root_id, rel], |r| r.get(0))
            .optional()?)
    }

    fn found(&mut self, known: &Known, f: Found) -> Result<()> {
        let _on = crate::log::on_file(&f.rel);
        self.report.galleries_seen += 1;
        self.progress.galleries_seen.fetch_add(1, Ordering::Relaxed);
        if let Some(g) = known.gal.get(&f.rel) {
            if g.fp != f.fp || g.mtime != f.mtime || g.kind != f.kind || g.size != f.size {
                self.update(g.id, &f)?;
            }
            return self.mark_seen(g.id, g.missing);
        }
        // Not here when the scan started, but something may have been moved here since
        // (an inbox gallery moved to the library, a repack): that row is this gallery.
        let moved_in: Option<KnownGal> = self
            .conn
            .prepare_cached("SELECT id, mtime, size_bytes, kind, fingerprint, missing FROM galleries WHERE root_id=?1 AND path=?2")?
            .query_row(params![f.root_id, f.rel], |r| {
                Ok(KnownGal { id: r.get(0)?, mtime: r.get(1)?, size: r.get(2)?, kind: r.get(3)?, fp: r.get(4)?, missing: r.get::<_, i64>(5)? != 0 })
            })
            .optional()?;
        if let Some(g) = moved_in {
            if g.fp != f.fp || g.mtime != f.mtime || g.kind != f.kind || g.size != f.size {
                self.update(g.id, &f)?;
            }
            return self.mark_seen(g.id, g.missing);
        }
        let exists: Option<i64> = self
            .conn
            .prepare_cached("SELECT id FROM galleries WHERE fingerprint=?1 LIMIT 1")?
            .query_row([&f.fp], |r| r.get(0))
            .optional()?;
        if exists.is_some() {
            self.deferred.push(f);
        } else {
            self.insert(&f)?;
        }
        Ok(())
    }
}

/// Have the next scan read this gallery's files again even if its folder's (or archive's)
/// modified time says nothing changed.
pub fn look_again(conn: &Connection, gallery_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM dirs WHERE (root_id, path) IN (SELECT root_id, path FROM galleries WHERE id=?1)",
        [gallery_id],
    )?;
    conn.execute("UPDATE galleries SET mtime=0 WHERE id=?1", [gallery_id])?;
    Ok(())
}

/// The gallery `id` was packed or unpacked and lives at `rel` now, in the same root: its row
/// is brought up to date from the files there, as a scan would, without looking at anything
/// else. So a long run of packing leaves every gallery opening as it goes.
pub fn repacked(conn: &Connection, id: i64, root: &Path, rel: &str) -> Result<()> {
    let root_id = conn.query_row("SELECT root_id FROM galleries WHERE id=?1", [id], |r| {
        r.get(0)
    })?;
    let progress = Arc::new(ScanProgress::default());
    let (f, _) = read_one(root_id, root, rel, &progress)?;
    if f.pages.is_empty() {
        anyhow::bail!("no pages in {rel}");
    }
    let mut report = ScanReport::default();
    let tx = conn.unchecked_transaction()?;
    let mut w = Writer {
        conn: &tx,
        progress: &progress,
        report: &mut report,
        seen: &mut HashSet::new(),
        deferred: &mut Vec::new(),
        // The transaction here is the one around it.
        in_tx: true,
        tx_ops: 0,
        tx_started: Instant::now(),
    };
    // Another row there is of an archive that once was, or of a scan that came just between.
    // It takes the place this one leaves, as gone from disk, so nothing noted on it is lost.
    if let Some(other) = w.row_at(root_id, rel)?.filter(|o| *o != id) {
        let old: String =
            tx.query_row("SELECT path FROM galleries WHERE id=?1", [id], |r| r.get(0))?;
        let between = format!("{rel}/{id}");
        for (gid, path) in [(id, &between), (other, &old)] {
            tx.execute(
                "UPDATE galleries SET path=?2, missing=1 WHERE id=?1",
                params![gid, path],
            )?;
        }
    }
    w.relocate(id, &f)?;
    tx.execute(
        "UPDATE galleries SET fingerprint=?2 WHERE id=?1",
        params![id, f.fp],
    )?;
    tx.commit()?;
    Ok(())
}

/// The gallery at `rel` as it is on disk, read by the scan's own code, and how many folders
/// are in it (none for an archive).
fn read_one(
    root_id: i64,
    root: &Path,
    rel: &str,
    progress: &Arc<ScanProgress>,
) -> Result<(Found, i64)> {
    let md = std::fs::metadata(abs_path(root, rel))?;
    let mtime = mtime_ns(md.modified());
    // Whatever it would queue for later goes nowhere.
    let (jobs_tx, jobs_rx) = chan::unbounded();
    let (out, _out_rx) = chan::unbounded();
    let ctx = WorkerCtx {
        root_id,
        root_path: root.to_path_buf(),
        known: Default::default(),
        force: true,
        trust_listing: crate::platform::is_network_path(root),
        nested_roots: Default::default(),
        unfinished: Default::default(),
        jobs_tx,
        jobs_rx,
        out,
        pending: Default::default(),
        progress: progress.clone(),
    };
    if !md.is_dir() {
        let f = read_archive(&ctx, rel, md.len() as i64, mtime)?
            .ok_or_else(|| anyhow::anyhow!("no pages in {rel}"))?;
        return Ok((f, 0));
    }
    let l = list_dir(&ctx, rel, mtime)?;
    let f = Found {
        root_id,
        rel: l.rel,
        kind: KIND_FOLDER,
        mtime,
        size: l.pages.iter().map(|p| p.size).sum(),
        fp: fingerprint(l.pages.iter().map(|p| (p.name.as_str(), p.size))),
        pages: l.pages,
        sidecars: l.sidecars,
    };
    Ok((f, l.subdir_count))
}

/// Where a file or folder is in the library: its root's number and folder, and its path in
/// there, spelled as on disk. `None` when that can't be told for sure.
fn place_in(roots: &[crate::db::Root], file: &Path) -> Option<(i64, PathBuf, String)> {
    let shown = file.to_string_lossy();
    // An inbox may lie in the library's folder: the innermost one it is in.
    let root = roots
        .iter()
        .filter(|r| nested_rel(&r.path, &shown).is_some())
        .max_by_key(|r| r.path.len())?;
    // Both spelled out in full, as the listing of a whole scan would have them.
    let (top, full) = (Path::new(&root.path), std::fs::canonicalize(file).ok()?);
    let rel = full
        .strip_prefix(std::fs::canonicalize(top).ok()?)
        .ok()?
        .to_str()?
        .replace('\\', "/");
    let seen = !rel.is_empty() && !rel.split('/').any(|p| p.starts_with('.'));
    seen.then(|| (root.id, top.to_path_buf(), rel))
}

/// Take in galleries that were just saved to the library (finished downloads), looking at
/// nothing else: a scan of everything lists every folder of a large library to find the one
/// file that is already known. `None` when only such a scan can tell what they are: one is not
/// (or no longer) where it was saved, holds folders of its own, or has the contents of a
/// gallery already here, which may have moved. What could be taken in has been, then.
pub fn scan_files(
    conn: &Connection,
    files: &[PathBuf],
    progress: &Arc<ScanProgress>,
) -> Result<Option<ScanReport>> {
    let start = Instant::now();
    let result = scan_files_inner(conn, files, progress);
    if result.is_err() && !conn.is_autocommit() {
        let _ = conn.execute_batch("ROLLBACK");
    }
    Ok(result?.map(|mut report| {
        report.elapsed = start.elapsed();
        report
    }))
}

fn scan_files_inner(
    conn: &Connection,
    files: &[PathBuf],
    progress: &Arc<ScanProgress>,
) -> Result<Option<ScanReport>> {
    let roots = crate::db::list_roots(conn)?;
    let mut found: Vec<(Found, i64)> = Vec::new();
    let mut sure = true;
    for file in files {
        let _on = crate::log::on_file(&file.to_string_lossy());
        let one = place_in(&roots, file)
            .and_then(|(id, root, rel)| read_one(id, &root, &rel, progress).ok())
            .filter(|(f, folders)| *folders == 0 && !f.pages.is_empty());
        match one {
            Some(one) => found.push(one),
            None => sure = false,
        }
    }
    let mut report = ScanReport {
        files_only: true,
        ..Default::default()
    };
    let mut deferred = Vec::new();
    let mut w = Writer {
        conn,
        progress,
        report: &mut report,
        seen: &mut HashSet::new(),
        deferred: &mut deferred,
        in_tx: false,
        tx_ops: 0,
        tx_started: Instant::now(),
    };
    for (f, _) in found {
        let folder = (f.kind == KIND_FOLDER).then(|| (f.root_id, f.rel.clone(), f.mtime));
        let undecided = w.deferred.len();
        w.found(&Known::default(), f)?;
        // Noted as the whole scan does, which then passes over the folder: so only once it
        // is taken in.
        if let Some((root_id, rel, mtime)) = folder.filter(|_| w.deferred.len() == undecided) {
            w.op()?;
            conn.prepare_cached(
                "INSERT INTO dirs(root_id, path, mtime, subdirs) VALUES (?1, ?2, ?3, 0)
                 ON CONFLICT(root_id, path) DO UPDATE SET mtime=excluded.mtime, subdirs=0",
            )?
            .execute(params![root_id, rel, mtime])?;
        }
    }
    w.commit()?;
    Ok((sure && deferred.is_empty()).then_some(report))
}

/// Scan every root. Runs on a background thread with its own connection.
pub fn scan_all(
    conn: &mut Connection,
    opts: &ScanOptions,
    progress: &Arc<ScanProgress>,
) -> Result<ScanReport> {
    let start = Instant::now();
    progress.running.store(true, Ordering::Relaxed);
    let result = scan_inner(conn, opts, progress);
    if result.is_err() {
        let _ = conn.execute_batch("ROLLBACK");
    }
    progress.running.store(false, Ordering::Relaxed);
    let mut report = result?;
    report.elapsed = start.elapsed();
    Ok(report)
}

fn scan_inner(
    conn: &Connection,
    opts: &ScanOptions,
    progress: &Arc<ScanProgress>,
) -> Result<ScanReport> {
    let roots = crate::db::list_roots(conn)?;
    let mut report = ScanReport::default();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut deferred: Vec<Found> = Vec::new();
    let mut seen_dirs: HashMap<i64, HashSet<String>> = HashMap::new();
    // Per online root: sub-trees that failed to list. Nothing under them is declared missing.
    let mut online: HashMap<i64, Vec<String>> = HashMap::new();
    // Where each gallery was when its root's scan began: (root, path).
    let mut started_at: HashMap<i64, (i64, String)> = HashMap::new();

    for root in &roots {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let root_path = PathBuf::from(&root.path);
        let root_mtime = match std::fs::metadata(&root_path) {
            Ok(md) if md.is_dir() => mtime_ns(md.modified()),
            _ => {
                report.roots_offline.push(root.name.clone());
                continue;
            }
        };
        let trust_listing = opts
            .trust_listing
            .unwrap_or_else(|| crate::platform::is_network_path(&root_path));
        let nested_roots = Arc::new(
            roots
                .iter()
                .filter(|o| o.id != root.id)
                .filter_map(|o| nested_rel(&root.path, &o.path))
                .collect::<HashSet<String>>(),
        );
        let unfinished: Arc<HashSet<i64>> = Arc::new(
            conn.prepare("SELECT id FROM downloads WHERE state<>'done'")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?,
        );
        let known = Arc::new(load_known(conn, root.id)?);
        started_at.extend(
            known
                .gal
                .iter()
                .map(|(path, g)| (g.id, (root.id, path.clone()))),
        );
        let (jobs_tx, jobs_rx) = chan::unbounded::<Job>();
        let (out_tx, out_rx) = chan::unbounded::<Msg>();
        let pending = Arc::new(AtomicUsize::new(1));
        jobs_tx
            .send(Job::Dir {
                rel: String::new(),
                mtime: root_mtime,
            })
            .ok();
        let threads = opts.io_threads.clamp(1, 64);
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let ctx = WorkerCtx {
                    root_id: root.id,
                    root_path: root_path.clone(),
                    known: known.clone(),
                    force: opts.force,
                    trust_listing,
                    nested_roots: nested_roots.clone(),
                    unfinished: unfinished.clone(),
                    jobs_tx: jobs_tx.clone(),
                    jobs_rx: jobs_rx.clone(),
                    out: out_tx.clone(),
                    pending: pending.clone(),
                    progress: progress.clone(),
                };
                std::thread::spawn(move || worker(ctx))
            })
            .collect();
        drop(out_tx);

        let mut failed: Vec<String> = Vec::new();
        let mut root_failed = false;
        let dirs_seen = seen_dirs.entry(root.id).or_default();
        let mut w = Writer {
            conn,
            progress,
            report: &mut report,
            seen: &mut seen,
            deferred: &mut deferred,
            in_tx: false,
            tx_ops: 0,
            tx_started: Instant::now(),
        };
        let mut result: Result<()> = Ok(());
        loop {
            // Nothing waiting: commit before waiting for the workers. Listing a folder on a
            // network share can take seconds, and the write lock held meanwhile made every
            // write from the interface wait (the program hung until it was let go).
            let msg = match out_rx.try_recv() {
                Ok(m) => m,
                Err(chan::TryRecvError::Disconnected) => break,
                Err(chan::TryRecvError::Empty) => {
                    if let Err(e) = w.commit() {
                        result = Err(e);
                        progress.cancel.store(true, Ordering::Relaxed);
                    }
                    match out_rx.recv() {
                        Ok(m) => m,
                        Err(_) => break,
                    }
                }
            };
            // Workers send results before releasing their job, so `Done` is always the last message.
            if matches!(msg, Msg::Done) {
                break;
            }
            let r: Result<()> = (|| {
                match msg {
                    Msg::Done => {}
                    Msg::Error { rel, err } => {
                        if rel.is_empty() {
                            root_failed = true;
                        }
                        w.report.errors.push(format!(
                            "{}: {}",
                            abs_path(&root_path, &rel).display(),
                            err
                        ));
                        failed.push(rel);
                    }
                    Msg::Archive(f) => w.found(&known, f)?,
                    Msg::Dir(l) => {
                        w.report.dirs_listed += 1;
                        if known.dirs.get(&l.rel) != Some(&(l.mtime, l.subdir_count)) {
                            w.op()?;
                            w.conn
                                .prepare_cached(
                                    "INSERT INTO dirs(root_id, path, mtime, subdirs) VALUES (?1, ?2, ?3, ?4)
                                     ON CONFLICT(root_id, path) DO UPDATE SET mtime=excluded.mtime, subdirs=excluded.subdirs",
                                )?
                                .execute(params![root.id, l.rel, l.mtime, l.subdir_count])?;
                        }
                        for d in l.unchanged_dirs {
                            if let Some(ids) = known.by_dir.get(&d) {
                                for &id in ids {
                                    w.report.galleries_seen += 1;
                                    w.seen.insert(id);
                                }
                            }
                            dirs_seen.insert(d);
                        }
                        for a in &l.unchanged_archives {
                            if let Some(g) = known.gal.get(a) {
                                w.report.galleries_seen += 1;
                                w.mark_seen(g.id, g.missing)?;
                            }
                        }
                        if !l.pages.is_empty() {
                            let fp = fingerprint(l.pages.iter().map(|p| (p.name.as_str(), p.size)));
                            let size = l.pages.iter().map(|p| p.size).sum();
                            let f = Found {
                                root_id: root.id,
                                rel: l.rel.clone(),
                                kind: KIND_FOLDER,
                                mtime: l.mtime,
                                size,
                                pages: l.pages,
                                fp,
                                sidecars: l.sidecars,
                            };
                            w.found(&known, f)?;
                        }
                        dirs_seen.insert(l.rel);
                    }
                }
                Ok(())
            })();
            if let Err(e) = r {
                result = Err(e);
                progress.cancel.store(true, Ordering::Relaxed);
            }
        }
        for _ in 0..threads {
            jobs_tx.send(Job::Stop).ok();
        }
        for h in handles {
            h.join().map_err(|_| anyhow!("scan worker panicked"))?;
        }
        if result.is_err() {
            progress.cancel.store(false, Ordering::Relaxed);
        }
        result?;
        w.commit()?;
        progress
            .galleries_seen
            .store(report.galleries_seen, Ordering::Relaxed);
        if root_failed {
            report.roots_offline.push(root.name.clone());
        } else {
            report.roots_scanned += 1;
            online.insert(root.id, failed);
            conn.execute(
                "UPDATE roots SET last_scan_at=?2 WHERE id=?1",
                params![root.id, now_ms()],
            )?;
        }
    }

    if progress.cancel.load(Ordering::Relaxed) {
        // A partial scan proves nothing about what is gone; keep what was added.
        report.cancelled = true;
        return Ok(report);
    }

    let under_failed = |root_id: i64, path: &str| -> bool {
        online.get(&root_id).is_some_and(|failed| {
            failed.iter().any(|f| {
                path == f
                    || (path.len() > f.len()
                        && path.starts_with(f.as_str())
                        && path.as_bytes()[f.len()] == b'/')
            })
        })
    };

    // Everything in an online root that was not seen has vanished from its path.
    // Only where the scan looked, though: a gallery moved by the app while the scan
    // ran (to a folder that had already been listed) is not where the scan knew it.
    let mut vanished: Vec<(i64, i64, String, bool)> = Vec::new(); // id, root, fingerprint, already missing
    {
        let mut st =
            conn.prepare("SELECT id, root_id, path, fingerprint, missing FROM galleries")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let (id, root_id, path): (i64, i64, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            let missing = r.get::<_, i64>(4)? != 0;
            if seen.contains(&id) {
                continue;
            }
            let where_scanned = started_at
                .get(&id)
                .is_some_and(|(r, p)| *r == root_id && *p == path);
            if missing
                || (where_scanned && online.contains_key(&root_id) && !under_failed(root_id, &path))
            {
                vanished.push((id, root_id, r.get(3)?, missing));
            }
        }
    }
    let mut by_fp: HashMap<String, Vec<i64>> = HashMap::new();
    for (id, _, fp, _) in &vanished {
        by_fp.entry(fp.clone()).or_default().push(*id);
    }

    let mut w = Writer {
        conn,
        progress,
        report: &mut report,
        seen: &mut seen,
        deferred: &mut Vec::new(),
        in_tx: false,
        tx_ops: 0,
        tx_started: Instant::now(),
    };
    // Moves and renames: a new path whose fingerprint matches a vanished gallery takes over its row.
    for f in deferred {
        match by_fp.get_mut(&f.fp).and_then(|ids| ids.pop()) {
            Some(id) => w.relocate(id, &f)?,
            // Packed or moved here by the app while the scan ran: its row says so already.
            None if w.row_at(f.root_id, &f.rel)?.is_some() => {}
            None => {
                w.insert(&f)?;
            }
        }
    }
    for (id, _, _, already_missing) in &vanished {
        if !already_missing && !w.seen.contains(id) {
            w.op()?;
            w.conn
                .execute("UPDATE galleries SET missing=1 WHERE id=?1", [id])?;
            w.report.missing += 1;
        }
    }
    // Forget directories that no longer exist.
    for (root_id, dirs) in &seen_dirs {
        if !online.contains_key(root_id) {
            continue;
        }
        let mut stale = Vec::new();
        {
            let mut st = w.conn.prepare("SELECT path FROM dirs WHERE root_id=?1")?;
            let mut rows = st.query([root_id])?;
            while let Some(r) = rows.next()? {
                let p: String = r.get(0)?;
                if !dirs.contains(&p) && !under_failed(*root_id, &p) {
                    stale.push(p);
                }
            }
        }
        for p in stale {
            w.op()?;
            w.conn.execute(
                "DELETE FROM dirs WHERE root_id=?1 AND path=?2",
                params![root_id, p],
            )?;
        }
    }
    w.commit()?;
    Ok(report)
}
