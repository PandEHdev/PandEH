//! `--bench-reader <galleries>`: opens random galleries, flips through
//! preloaded pages, jumps to the next gallery, and checks the file-access
//! log for anything outside the galleries being read.

use crate::keys::Action;
use crate::reader::Start;
use crate::App;
use eframe::egui;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FLIPS_PER_GALLERY: usize = 6;

enum Phase {
    Open,
    WaitFirst,
    Flip { done: usize, since: Instant },
    FlipCheck { done: usize },
    WaitSwitch,
}

/// Where one first page's time went, in ms from the gallery opening.
#[derive(Clone)]
struct Breakdown {
    total: f32,
    /// Before the file read began (or, when nothing was read, before the decode began).
    wait: f32,
    read: f32,
    /// Decoding and scaling to the view.
    decode: f32,
    /// After decoding until the page was drawn: upload to the graphics card, the frame.
    show: f32,
    bytes: usize,
    dims: (u32, u32),
    format: String,
    archive: bool,
    /// The page was already read or decoded before the gallery opened (preloaded).
    preloaded: bool,
}

pub struct ReaderBench {
    breakdowns: Vec<Breakdown>,
    galleries: usize,
    done: usize,
    phase: Phase,
    first_page: Vec<f32>,
    switch: Vec<f32>,
    flip_ui: Vec<f32>,
    flips_late: usize,
    flips_not_preloaded: usize,
    /// Gallery folders/archives the reader is entitled to touch.
    allowed: HashSet<PathBuf>,
    opened: usize,
    rng: fastrand::Rng,
    started: bool,
    /// Started from Tools → Benchmark: the report goes there, and the app stays open.
    in_app: bool,
}

fn pct(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f32 * p) as usize]
}

impl ReaderBench {
    pub fn new(galleries: usize) -> Self {
        ReaderBench {
            breakdowns: Vec::new(),
            galleries: galleries.max(1),
            done: 0,
            phase: Phase::Open,
            first_page: Vec::new(),
            switch: Vec::new(),
            flip_ui: Vec::new(),
            flips_late: 0,
            flips_not_preloaded: 0,
            allowed: HashSet::new(),
            opened: 0,
            rng: fastrand::Rng::with_seed(99),
            started: false,
            in_app: false,
        }
    }

    /// From Tools → Benchmark.
    pub fn in_app(galleries: usize) -> Self {
        ReaderBench {
            in_app: true,
            ..Self::new(galleries)
        }
    }

    /// The open gallery and the next in the list (its first page is preloaded).
    fn allow(&mut self, app: &mut App, idx: usize) {
        for i in [idx, idx + 1] {
            let Some(&gid) = app.ids.get(i) else { continue };
            let Some(card) = app.card(gid) else { continue };
            let Some(root) = app.roots.get(&card.g.root_id) else {
                continue;
            };
            self.allowed.insert(pandeh_core::scan::abs_path(
                Path::new(&root.path),
                &card.g.path,
            ));
        }
    }

    /// Split the time to the first page into its steps, from the page loader's timestamps.
    fn breakdown(app: &App, total: Duration) -> Option<Breakdown> {
        let r = app.reader.as_ref()?;
        let t = app.loader.timing(&(r.g.id, r.pages.get(r.page)?.idx))?;
        let opened = r.opened;
        let ms = |d: Duration| d.as_secs_f32() * 1000.0;
        let since = |i: Instant| ms(i.saturating_duration_since(opened));
        // Steps that happened before the gallery opened (preloading) took none of this time.
        let read = t.read.filter(|(s, _)| *s >= opened);
        let decode = t.decode.filter(|(s, _)| *s >= opened);
        let total = ms(total);
        let first = read.or(decode).map_or(total, |(s, _)| since(s));
        let read_ms = read.map_or(0.0, |(s, e)| ms(e - s));
        let decode_ms = decode.map_or(0.0, |(s, e)| ms(e - s));
        let show = decode.map_or(total - first, |(_, e)| (total - since(e)).max(0.0));
        Some(Breakdown {
            total,
            wait: first.min(total),
            read: read_ms,
            decode: decode_ms,
            show,
            bytes: t.bytes,
            dims: t.dims,
            format: t.format.map_or("?".to_string(), |f| f.name().to_string()),
            archive: r.g.kind != pandeh_core::scan::KIND_FOLDER,
            preloaded: read.is_none() || decode.is_none(),
        })
    }

    /// Runs at the start of a frame, before the reader draws. Returns false when finished.
    pub fn step(&mut self, app: &mut App, ctx: &egui::Context) -> bool {
        ctx.request_repaint();
        if app.ids.is_empty() {
            if self.in_app {
                app.bench_done(
                    crate::tools::BenchKind::Reader,
                    "The list is empty: there is nothing to open.".into(),
                );
            } else {
                println!("reader benchmark: the library is empty");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return false;
        }
        if !self.started {
            // Let the window finish appearing so start-up does not skew the timings.
            if app.frame < 30 && !self.in_app {
                return true;
            }
            self.started = true;
            pandeh_core::io::start_access_log();
        }
        let (view, overflow) = app.reader_view;
        match self.phase {
            Phase::Open => {
                let idx = self.rng.usize(..app.ids.len());
                self.allow(app, idx);
                if app.open_gallery_at(idx, Start::First) {
                    self.opened += 1;
                    self.phase = Phase::WaitFirst;
                }
            }
            Phase::WaitFirst => {
                let Some(r) = &app.reader else { return true };
                if let Some(d) = r.first_shown {
                    self.first_page.push(d.as_secs_f32() * 1000.0);
                    self.breakdowns.extend(Self::breakdown(app, d));
                    self.phase = Phase::Flip {
                        done: 0,
                        since: Instant::now(),
                    };
                } else if r.opened.elapsed() > Duration::from_secs(10) {
                    println!(
                        "reader benchmark: page did not load: {:?}",
                        app.loader.error(&(r.g.id, r.pages[r.page].idx))
                    );
                    self.phase = Phase::Open;
                }
            }
            Phase::Flip { done, since } => {
                let Some(r) = &app.reader else { return true };
                if done >= FLIPS_PER_GALLERY || r.page + 1 >= r.pages.len() {
                    let idx = r.list_idx;
                    self.allow(app, idx + 1);
                    app.reader_action(ctx, Action::NextGallery, view, overflow);
                    self.opened += 1;
                    self.phase = Phase::WaitSwitch;
                    return true;
                }
                let ready = r.is_ready(app, r.page + 1);
                if ready || since.elapsed() > Duration::from_secs(5) {
                    self.flips_not_preloaded += (!ready) as usize;
                    app.reader_action(ctx, Action::NextPage, view, overflow);
                    self.phase = Phase::FlipCheck { done };
                }
            }
            Phase::FlipCheck { done } => {
                // The previous frame handled the flip: did it draw the new page, and how long did it take?
                let shown = app.reader.as_ref().is_some_and(|r| r.shown_exact);
                self.flip_ui.push(app.last_ui.as_secs_f32() * 1000.0);
                self.flips_late += (!shown) as usize;
                self.phase = Phase::Flip {
                    done: done + 1,
                    since: Instant::now(),
                };
            }
            Phase::WaitSwitch => {
                let Some(r) = &app.reader else { return true };
                if let Some(d) = r.first_shown {
                    self.switch.push(d.as_secs_f32() * 1000.0);
                    self.breakdowns.extend(Self::breakdown(app, d));
                    self.done += 1;
                    if self.done >= self.galleries {
                        self.finish(app, ctx);
                        return false;
                    }
                    self.phase = Phase::Open;
                } else if r.opened.elapsed() > Duration::from_secs(10) {
                    self.phase = Phase::Open;
                }
            }
        }
        true
    }

    /// Where the time to a first page went: each step's median and 95th percentile, and
    /// the slowest pages with what they were.
    fn write_breakdown(&self, out: &mut String) {
        let b = &self.breakdowns;
        if b.is_empty() {
            return;
        }
        let _ = writeln!(out);
        let _ = writeln!(out, "### Where the time to a first page goes");
        let _ = writeln!(out);
        let _ = writeln!(out, "{} first pages (opened and jumped to); {} of them already read or decoded beforehand (preloaded).", b.len(), b.iter().filter(|x| x.preloaded).count());
        let _ = writeln!(out);
        let _ = writeln!(out, "| Step | Median | 95th pct | Worst |");
        let _ = writeln!(out, "| --- | --- | --- | --- |");
        let steps: [(&str, fn(&Breakdown) -> f32); 5] = [
            (
                "Waiting to start (opening, the next frame, a free worker)",
                |x| x.wait,
            ),
            ("Reading the file", |x| x.read),
            ("Decoding and scaling", |x| x.decode),
            ("Upload and drawing", |x| x.show),
            ("Total", |x| x.total),
        ];
        for (name, f) in steps {
            let mut v: Vec<f32> = b.iter().map(f).collect();
            v.sort_by(|a, c| a.total_cmp(c));
            let _ = writeln!(
                out,
                "| {name} | {:.1} ms | {:.1} ms | {:.1} ms |",
                pct(&v, 0.5),
                pct(&v, 0.95),
                pct(&v, 1.0)
            );
        }
        let _ = writeln!(out);
        let _ = writeln!(out, "Slowest first pages:");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "| Total | Wait | Read | Decode | Show | File | Pixels | Format | In |"
        );
        let _ = writeln!(
            out,
            "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
        );
        let mut slow: Vec<&Breakdown> = b.iter().collect();
        slow.sort_by(|a, c| c.total.total_cmp(&a.total));
        for x in slow.iter().take(8) {
            let _ = writeln!(
                out,
                "| {:.0} ms | {:.0} | {:.0} | {:.0} | {:.0} | {:.1} MB | {}×{} ({:.1} MP) | {} | {} |",
                x.total,
                x.wait,
                x.read,
                x.decode,
                x.show,
                x.bytes as f64 / 1_048_576.0,
                x.dims.0,
                x.dims.1,
                x.dims.0 as f64 * x.dims.1 as f64 / 1e6,
                x.format,
                if x.archive { "archive" } else { "folder" }
            );
        }
    }

    fn finish(&mut self, app: &mut App, ctx: &egui::Context) {
        let log = pandeh_core::io::take_access_log();
        let stray: Vec<&PathBuf> = log
            .iter()
            .map(|(_, p)| p)
            .filter(|p| {
                !self.allowed.contains(*p) && !p.parent().is_some_and(|d| self.allowed.contains(d))
            })
            .collect();
        let non_open = log.iter().filter(|(op, _)| *op != "open").count();
        let folders: HashSet<PathBuf> = log
            .iter()
            .filter_map(|(_, p)| p.parent().map(Path::to_path_buf))
            .collect();
        for v in [&mut self.first_page, &mut self.switch, &mut self.flip_ui] {
            v.sort_by(|a, b| a.total_cmp(b));
        }
        let verdict = |ok: bool| if ok { "PASS" } else { "FAIL" };
        let latency = std::env::var("PANDEH_SIM_LATENCY_MS").unwrap_or_else(|_| "0".into());
        let mut out = String::new();
        let _ = writeln!(out, "## Reader benchmark");
        let _ = writeln!(out);
        let _ = writeln!(out, "{} galleries in the list; {} opened; simulated extra latency per file read: {latency} ms.", app.ids.len(), self.opened);
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "| Measure | Target | Median | 95th pct | Worst | Result |"
        );
        let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- |");
        for (name, target, v) in [
            (
                "Open a random gallery, first page visible",
                200.0,
                &self.first_page,
            ),
            (
                "Jump to the next gallery, first page visible",
                150.0,
                &self.switch,
            ),
            (
                "Page flip to a preloaded page (UI work in the flip frame)",
                16.0,
                &self.flip_ui,
            ),
        ] {
            let _ = writeln!(
                out,
                "| {name} | under {target:.0} ms | {:.1} ms | {:.1} ms | {:.1} ms | {} |",
                pct(v, 0.5),
                pct(v, 0.95),
                pct(v, 1.0),
                verdict(pct(v, 0.95) < target)
            );
        }
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "- Flips: {}; new page drawn in the same frame: {}; next page not preloaded within 5 s: {}.",
            self.flip_ui.len(),
            self.flip_ui.len() - self.flips_late,
            self.flips_not_preloaded
        );
        let _ = writeln!(
            out,
            "- File-access log: {} accesses, all direct file opens: {}; {} folders touched for {} galleries opened; accesses outside the open gallery and its preloaded neighbour: {} ({}).",
            log.len(),
            verdict(non_open == 0),
            folders.len(),
            self.opened,
            stray.len(),
            verdict(stray.is_empty())
        );
        for p in stray.iter().take(5) {
            let _ = writeln!(out, "  - stray: {}", p.display());
        }
        self.write_breakdown(&mut out);
        let _ = std::fs::write(pandeh_core::paths::data_dir().join("bench-reader.md"), &out);
        if self.in_app {
            app.close_reader(ctx);
            app.bench_done(crate::tools::BenchKind::Reader, out);
        } else {
            print!("{out}");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
