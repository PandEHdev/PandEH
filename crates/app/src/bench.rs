//! `--bench-grid <seconds>`: drives the library grid automatically and
//! reports launch time, frame times while scrolling the whole library, and
//! blank tiles after a brief pause.

use crate::App;
use eframe::egui;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const PAUSE: Duration = Duration::from_millis(250);
const PAUSE_STOPS: usize = 8;

enum Phase {
    /// Wait for the first screen's covers.
    Settle,
    Scroll {
        started: Instant,
    },
    Pause {
        stop: usize,
        since: Instant,
    },
}

pub struct GridBench {
    secs: f32,
    /// Started from Tools → Benchmark: the report goes there, and the app stays open.
    in_app: bool,
    phase: Phase,
    launch: Option<Duration>,
    first_screen_complete: Option<Duration>,
    last_frame: Option<Instant>,
    intervals: Vec<f32>,
    cpu: Vec<f32>,
    blank_frames: usize,
    scroll_frames: usize,
    pause_blank: Vec<usize>,
    rng: fastrand::Rng,
}

fn pct(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f32 * p) as usize]
}

impl GridBench {
    /// From Tools → Benchmark: the library is already open, so there is no launch to time.
    pub fn in_app(secs: f32) -> Self {
        GridBench {
            in_app: true,
            ..Self::new(secs)
        }
    }

    pub fn new(secs: f32) -> Self {
        GridBench {
            secs,
            in_app: false,
            phase: Phase::Settle,
            launch: None,
            first_screen_complete: None,
            last_frame: None,
            intervals: Vec::new(),
            cpu: Vec::new(),
            blank_frames: 0,
            scroll_frames: 0,
            pause_blank: Vec::new(),
            rng: fastrand::Rng::with_seed(42),
        }
    }

    /// Advance one frame. Returns false when finished.
    pub fn step(&mut self, app: &mut App, ctx: &egui::Context, frame_start: Instant) -> bool {
        ctx.request_repaint();
        // The first frame has been submitted once the second one starts.
        if app.frame == 2 {
            self.launch = Some(frame_start.duration_since(app.started));
        }
        let stats = app.grid_stats;
        let max_scroll = (stats.content_height - stats.viewport_height).max(0.0);
        match self.phase {
            Phase::Settle => {
                if app.frame > 2 && stats.visible > 0 && stats.blank == 0 {
                    self.first_screen_complete = Some(app.started.elapsed());
                    self.phase = Phase::Scroll {
                        started: Instant::now(),
                    };
                    self.last_frame = None;
                }
            }
            Phase::Scroll { started } => {
                if let Some(last) = self.last_frame {
                    self.intervals
                        .push(frame_start.duration_since(last).as_secs_f32() * 1000.0);
                }
                self.cpu.push(frame_start.elapsed().as_secs_f32() * 1000.0);
                self.scroll_frames += 1;
                self.blank_frames += (stats.blank > 0) as usize;
                let t = started.elapsed().as_secs_f32() / self.secs;
                if t >= 1.0 {
                    self.phase = Phase::Pause {
                        stop: 0,
                        since: Instant::now(),
                    };
                    app.scroll_to = Some(self.rng.f32() * max_scroll);
                } else {
                    // Sweep the entire library top to bottom at constant speed.
                    app.scroll_to = Some(t * max_scroll);
                }
            }
            Phase::Pause { stop, since } => {
                if since.elapsed() >= PAUSE {
                    self.pause_blank.push(stats.blank);
                    if stop + 1 >= PAUSE_STOPS {
                        self.finish(app, ctx, max_scroll);
                        return false;
                    }
                    self.phase = Phase::Pause {
                        stop: stop + 1,
                        since: Instant::now(),
                    };
                    app.scroll_to = Some(self.rng.f32() * max_scroll);
                }
            }
        }
        self.last_frame = Some(frame_start);
        true
    }

    fn finish(&mut self, app: &mut App, ctx: &egui::Context, max_scroll: f32) {
        self.intervals.sort_by(|a, b| a.total_cmp(b));
        self.cpu.sort_by(|a, b| a.total_cmp(b));
        let n = self.intervals.len().max(1) as f32;
        let avg = self.intervals.iter().sum::<f32>() / n;
        let slow = self.intervals.iter().filter(|&&ms| ms > 25.0).count();
        let mut out = String::new();
        let _ = writeln!(out, "## Grid benchmark");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "{} galleries; swept {:.0} px in {:.0} s ({:.0} px/s); {} frames.",
            app.ids.len(),
            max_scroll,
            self.secs,
            max_scroll / self.secs,
            self.scroll_frames
        );
        let _ = writeln!(out);
        let _ = writeln!(out, "| Measure | Target | Result |");
        let _ = writeln!(out, "| --- | --- | --- |");
        if !self.in_app {
            let launch = self.launch.unwrap_or_default().as_secs_f32() * 1000.0;
            let _ = writeln!(
                out,
                "| Launch to grid (first frame submitted) | under 1000 ms | {launch:.0} ms {} |",
                if launch < 1000.0 { "PASS" } else { "FAIL" }
            );
            let _ = writeln!(
                out,
                "| Launch to first screen of covers shown | — | {:.0} ms |",
                self.first_screen_complete.unwrap_or_default().as_secs_f32() * 1000.0
            );
        }
        let _ = writeln!(out, "| Frame interval while scrolling: average | 16.7 ms (60 fps) | {avg:.1} ms ({:.0} fps) |", 1000.0 / avg.max(0.001));
        let _ = writeln!(
            out,
            "| Frame interval: median / 99th percentile / worst | — | {:.1} / {:.1} / {:.1} ms |",
            pct(&self.intervals, 0.5),
            pct(&self.intervals, 0.99),
            pct(&self.intervals, 1.0)
        );
        let _ = writeln!(
            out,
            "| Frames slower than 25 ms | 0 | {slow} of {} {} |",
            self.intervals.len(),
            if slow == 0 { "PASS" } else { "" }
        );
        let _ = writeln!(out, "| UI work per frame: median / 99th percentile / worst | under 16 ms | {:.2} / {:.2} / {:.2} ms |", pct(&self.cpu, 0.5), pct(&self.cpu, 0.99), pct(&self.cpu, 1.0));
        let _ = writeln!(
            out,
            "| Frames with a blank tile during the sweep | — | {} of {} |",
            self.blank_frames, self.scroll_frames
        );
        let worst = self.pause_blank.iter().copied().max().unwrap_or(0);
        let _ = writeln!(out, "| Blank tiles {} ms after jumping to a random spot ({} jumps) | 0 | worst {worst} {} |", PAUSE.as_millis(), self.pause_blank.len(), if worst == 0 { "PASS" } else { "FAIL" });
        let _ = std::fs::write(pandeh_core::paths::data_dir().join("bench-grid.md"), &out);
        if self.in_app {
            app.bench_done(crate::tools::BenchKind::Grid, out);
        } else {
            print!("{out}");
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
