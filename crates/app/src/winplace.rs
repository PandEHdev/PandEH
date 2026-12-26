//! Where a window was, to open it there again: the main window and the reader's own window.
//!
//! A place is kept in points (as egui gives and takes it), with the display scale it was
//! taken at, and whether the window was maximized (then the place is the one it goes back to
//! when un-maximized). A remembered place is used only when it can be: not a minimized
//! window's (Windows reports those at -32000 with no size), and only when its title bar
//! would be on a monitor connected now, so a window last seen on a monitor since unplugged
//! (or beyond a lowered resolution) opens in the default place instead of off screen.

use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// x, y, width, height of the window's contents, in points.
    pub rect: [f32; 4],
    /// Pixels per point when it was taken.
    pub scale: f32,
    pub maximized: bool,
}

impl Place {
    pub fn parse(s: &str) -> Option<Place> {
        let v: Vec<f32> = s.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        match v.as_slice() {
            // The reader window's older form: the place alone.
            [x, y, w, h] => Some(Place {
                rect: [*x, *y, *w, *h],
                scale: 1.0,
                maximized: false,
            }),
            [x, y, w, h, scale, max] => Some(Place {
                rect: [*x, *y, *w, *h],
                scale: if *scale > 0.0 { *scale } else { 1.0 },
                maximized: *max != 0.0,
            }),
            _ => None,
        }
    }

    pub fn format(&self) -> String {
        let [x, y, w, h] = self.rect;
        format!("{x},{y},{w},{h},{},{}", self.scale, self.maximized as u8)
    }

    /// The place, if it is one a window can open at: sane numbers, a usable size, and
    /// (on Windows) its title bar on a monitor connected now.
    pub fn usable(self) -> Option<Place> {
        let r = crate::reader::sane_window_rect(self.rect)?;
        on_screen(r, self.scale).then_some(Place { rect: r, ..self })
    }
}

/// The place of the window `ctx` belongs to now, or None while it is minimized (that place
/// is unusable). `before` is kept as the place to go back to while it is maximized.
pub fn current(ctx: &egui::Context, before: Option<Place>) -> Option<Place> {
    ctx.input(|i| {
        let v = i.viewport();
        if v.minimized == Some(true) {
            return None;
        }
        let scale = i.pixels_per_point;
        if v.maximized == Some(true) {
            // Maximized: remember that, and the place it had before.
            return Some(match before {
                Some(b) => Place {
                    maximized: true,
                    ..b
                },
                None => {
                    let o = v.outer_rect?;
                    let inner = v.inner_rect?;
                    Place {
                        rect: [o.min.x, o.min.y, inner.width(), inner.height()],
                        scale,
                        maximized: true,
                    }
                }
            });
        }
        let o = v.outer_rect?;
        let inner = v.inner_rect?;
        let rect =
            crate::reader::sane_window_rect([o.min.x, o.min.y, inner.width(), inner.height()])?;
        Some(Place {
            rect,
            scale,
            maximized: false,
        })
    })
}

/// The title bar of a window at `rect` (points, at `scale` pixels per point) is on some
/// monitor connected now: a point near its left end or its middle is, so it can be grabbed.
#[cfg(windows)]
fn on_screen(rect: [f32; 4], scale: f32) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONULL};
    let [x, y, w, _] = rect.map(|v| v * scale);
    let points = [
        (x + 60.0 * scale, y + 12.0 * scale),
        (x + w / 2.0, y + 12.0 * scale),
    ];
    points.iter().any(|&(px, py)| {
        // SAFETY: MonitorFromPoint only reads the point; a null handle means no monitor there.
        let m = unsafe {
            MonitorFromPoint(
                POINT {
                    x: px as i32,
                    y: py as i32,
                },
                MONITOR_DEFAULTTONULL,
            )
        };
        !m.is_invalid()
    })
}

#[cfg(not(windows))]
fn on_screen(_rect: [f32; 4], _scale: f32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_read_back_and_unusable_ones_dropped() {
        let p = Place {
            rect: [100.0, 80.0, 1200.0, 800.0],
            scale: 1.5,
            maximized: true,
        };
        assert_eq!(Place::parse(&p.format()), Some(p));
        // The reader window's older form.
        assert_eq!(
            Place::parse("10,20,900,1100"),
            Some(Place {
                rect: [10.0, 20.0, 900.0, 1100.0],
                scale: 1.0,
                maximized: false
            })
        );
        assert_eq!(Place::parse("garbage"), None);
        // A minimized window's place, and a window with no size, are never used.
        assert_eq!(
            Place {
                rect: [-32000.0, -32000.0, 160.0, 28.0],
                scale: 1.0,
                maximized: false
            }
            .usable(),
            None
        );
        assert_eq!(
            Place {
                rect: [100.0, 100.0, 0.0, 0.0],
                scale: 1.0,
                maximized: false
            }
            .usable(),
            None
        );
        // Far beyond any monitor (one since unplugged, say): not used.
        if cfg!(windows) {
            assert_eq!(
                Place {
                    rect: [20_000.0, 15_000.0, 900.0, 700.0],
                    scale: 1.0,
                    maximized: false
                }
                .usable(),
                None
            );
        }
    }
}
