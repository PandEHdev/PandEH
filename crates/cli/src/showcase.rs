//! `peh showcase --out DIR`: a small library made for screenshots of the program (the
//! release page, the README). Every gallery, artist, circle and series in it is made
//! up, every page is a generated landscape, and every tag is safe for work. Its index
//! (`DIR/data/library.db`) comes with ratings, favorites, reading progress,
//! collections, a comment and tag highlights, so each view has something to show.

use anyhow::{Context, Result};
use pandeh_core::{collections, db, query, scan, styles, tags};
use rayon::prelude::*;
use std::path::Path;

/// (circle, artist, title, series, language, category, other tags)
type Entry = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);

const GALLERIES: &[Entry] = &[
    (
        "Lantern Works",
        "Mika Sora",
        "Lanterns Over the Harbor",
        "original",
        "English",
        "non-h",
        &["full color", "slice of life", "travel"],
    ),
    (
        "Paper Crane",
        "Haru Kiri",
        "The Quiet Mountain Road",
        "original",
        "English",
        "manga",
        &["landscape", "travel", "full color"],
    ),
    (
        "Blue Hour",
        "Yoru Asa",
        "Letters From the Island",
        "glass harbor",
        "English",
        "non-h",
        &["slice of life", "romance", "full color"],
    ),
    (
        "Kumo Press",
        "Tsuki Nami",
        "Midnight Train to Autumn",
        "original",
        "Japanese",
        "manga",
        &["mystery", "travel"],
    ),
    (
        "Lantern Works",
        "Mika Sora",
        "A Garden in the Clouds",
        "skyward tales",
        "English",
        "doujinshi",
        &["fantasy", "full color", "adventure"],
    ),
    (
        "Starlight Atelier",
        "Hoshi Umi",
        "Counting Stars at the Lake",
        "original",
        "English",
        "artist cg",
        &["landscape", "full color"],
    ),
    (
        "Paper Crane",
        "Haru Kiri",
        "The Lighthouse Keeper's Diary",
        "glass harbor",
        "English",
        "manga",
        &["slice of life", "mystery"],
    ),
    (
        "Kumo Press",
        "Ringo Take",
        "Ember Valley",
        "lantern road",
        "English",
        "doujinshi",
        &["fantasy", "adventure"],
    ),
    (
        "Morning Glass",
        "Kaze Ume",
        "First Snow on Copper Hill",
        "original",
        "English",
        "non-h",
        &["slice of life", "full color", "comedy"],
    ),
    (
        "Blue Hour",
        "Yoru Asa",
        "Harbor Lights, Volume 2",
        "glass harbor",
        "English",
        "manga",
        &["romance", "slice of life"],
    ),
    (
        "Starlight Atelier",
        "Hoshi Umi",
        "Orbit of the Paper Moon",
        "paper moon academy",
        "Japanese",
        "doujinshi",
        &["sci-fi", "school life", "full color"],
    ),
    (
        "Kitsune Studio",
        "Momo Yama",
        "The Fox Who Kept the Bridge",
        "original",
        "English",
        "manga",
        &["fantasy", "comedy"],
    ),
    (
        "Morning Glass",
        "Kaze Ume",
        "Velvet Thunder",
        "skyward tales",
        "English",
        "doujinshi",
        &["adventure", "fantasy", "full color"],
    ),
    (
        "Kumo Press",
        "Tsuki Nami",
        "A Map of Forgotten Rivers",
        "original",
        "English",
        "non-h",
        &["travel", "mystery", "landscape"],
    ),
    (
        "Lantern Works",
        "Sakura Ishi",
        "Festival of Small Lights",
        "lantern road",
        "English",
        "manga",
        &["slice of life", "comedy", "full color"],
    ),
    (
        "Kitsune Studio",
        "Momo Yama",
        "Silver Meadow",
        "original",
        "Chinese",
        "artist cg",
        &["landscape", "full color"],
    ),
    (
        "Paper Crane",
        "Haru Kiri",
        "Signal From the Far Shore",
        "glass harbor",
        "English",
        "manga",
        &["sci-fi", "mystery"],
    ),
    (
        "Starlight Atelier",
        "Kawa Hana",
        "Night Market Sketchbook",
        "original",
        "English",
        "image set",
        &["slice of life", "full color", "travel"],
    ),
    (
        "Blue Hour",
        "Yoru Asa",
        "The Clockmaker's Holiday",
        "paper moon academy",
        "English",
        "doujinshi",
        &["comedy", "school life"],
    ),
    (
        "Morning Glass",
        "Kiri Matsu",
        "Crimson Autumn Walk",
        "original",
        "Japanese",
        "non-h",
        &["landscape", "slice of life"],
    ),
    (
        "Kumo Press",
        "Ringo Take",
        "Castle Beyond the Thunder",
        "lantern road",
        "English",
        "manga",
        &["fantasy", "adventure", "full color"],
    ),
    (
        "Kitsune Studio",
        "Momo Yama",
        "Feathers and Echoes",
        "skyward tales",
        "English",
        "doujinshi",
        &["fantasy", "romance"],
    ),
    (
        "Lantern Works",
        "Mika Sora",
        "Postcards From Violet Bay",
        "glass harbor",
        "English",
        "non-h",
        &["travel", "full color"],
    ),
    (
        "Starlight Atelier",
        "Hoshi Umi",
        "Under the Same Sky",
        "original",
        "Korean",
        "manga",
        &["romance", "slice of life", "full color"],
    ),
];

/// A few of them, read: (index, last page, finished).
const READ: &[(usize, i64, bool)] = &[
    (0, 18, true),
    (1, 9, false),
    (4, 22, true),
    (6, 3, false),
    (9, 14, true),
    (13, 6, false),
    (20, 11, true),
];
const FAVORITES: &[usize] = &[0, 4, 9, 11, 20];
const RATINGS: &[(usize, f64)] = &[
    (0, 5.0),
    (1, 4.0),
    (2, 3.5),
    (4, 5.0),
    (6, 3.0),
    (9, 4.5),
    (11, 4.0),
    (13, 4.5),
    (17, 2.5),
    (20, 5.0),
    (22, 4.0),
];
const COLLECTIONS: &[(&str, &[usize])] = &[
    ("Rainy day reading", &[1, 3, 6, 13, 16]),
    ("Harbor stories", &[0, 2, 6, 9, 16, 22]),
    ("To read next", &[5, 8, 14, 23]),
];
/// Tag highlights: (tag, colour, weight, hidden).
const HIGHLIGHTS: &[(&str, &str, i64, bool)] = &[
    ("other:fantasy", "#7fc97f", 40, false),
    ("other:travel", "#5aa9e6", 30, false),
    ("other:mystery", "#c39bd3", 25, false),
    ("artist:mika sora", "#f0b429", 60, false),
    ("group:starlight atelier", "#f0b429", 50, false),
    ("other:comedy", "#999999", -20, false),
];

fn folder_name(e: &Entry) -> String {
    let (circle, artist, title, series, lang, _, _) = *e;
    format!("[{circle} ({artist})] {title} ({series}) [{lang}]")
}

pub fn build(out: &Path) -> Result<usize> {
    let library = out.join("library");
    let inbox = out.join("inbox");
    std::fs::create_dir_all(&library)?;
    std::fs::create_dir_all(&inbox)?;
    // The last three wait in the inbox, as new downloads do.
    let n = GALLERIES.len();
    let jobs: Vec<(std::path::PathBuf, u64, usize)> = GALLERIES
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let dir = if i + 3 >= n { &inbox } else { &library };
            (dir.join(folder_name(e)), i as u64, 8 + (i * 7) % 19)
        })
        .collect();
    jobs.par_iter()
        .try_for_each(|(dir, seed, pages)| -> Result<()> {
            std::fs::create_dir_all(dir)?;
            for p in 0..*pages {
                let img = scene(*seed, p as u64, 900, 1280);
                img.save(dir.join(format!("{:03}.jpg", p + 1)))
                    .with_context(|| format!("writing {}", dir.display()))?;
            }
            Ok(())
        })?;
    // One gallery saved twice, for the Dupe Checker.
    let twin = &jobs[2].0;
    let copy = library.join(format!("{} (1)", folder_name(&GALLERIES[2])));
    std::fs::create_dir_all(&copy)?;
    for f in std::fs::read_dir(twin)?.flatten() {
        std::fs::copy(f.path(), copy.join(f.file_name()))?;
    }

    let data = out.join("data");
    std::fs::create_dir_all(&data)?;
    let mut conn = db::open(&data.join("library.db"))?;
    db::add_root(
        &conn,
        "Library",
        &library.to_string_lossy(),
        db::RootRole::Library,
    )?;
    db::add_root(
        &conn,
        "Inbox",
        &inbox.to_string_lossy(),
        db::RootRole::Inbox,
    )?;
    let progress = std::sync::Arc::new(scan::ScanProgress::default());
    scan::scan_all(
        &mut conn,
        &scan::ScanOptions {
            io_threads: 4,
            force: true,
            trust_listing: None,
        },
        &progress,
    )?;

    let id_of = |conn: &rusqlite::Connection, i: usize| -> Result<i64> {
        Ok(conn.query_row(
            "SELECT id FROM galleries WHERE folder_name=?1",
            [folder_name(&GALLERIES[i])],
            |r| r.get(0),
        )?)
    };
    let ids: Vec<i64> = (0..n).map(|i| id_of(&conn, i)).collect::<Result<_>>()?;
    // Newest first in the list's order, an hour apart, so the first one (the most filled
    // in) is shown first and selected; the second copy of the twin is the oldest.
    let now = pandeh_core::now_ms();
    conn.execute("UPDATE galleries SET added_at=?1", [now - 90 * 86_400_000])?;
    for (i, id) in ids.iter().enumerate() {
        conn.execute(
            "UPDATE galleries SET added_at=?2 WHERE id=?1",
            rusqlite::params![id, now - i as i64 * 3_600_000],
        )?;
    }
    for (i, e) in GALLERIES.iter().enumerate() {
        tags::add(&conn, ids[i], "category", e.5, tags::SOURCE_IMPORTED)?;
        for t in e.6 {
            tags::add(&conn, ids[i], "other", t, tags::SOURCE_IMPORTED)?;
        }
    }
    let day = query::today();
    for &(i, page, finished) in READ {
        query::set_progress(&conn, ids[i], page, finished, finished, day)?;
    }
    for &i in FAVORITES {
        tags::set_favorite(&conn, ids[i], true)?;
    }
    for &(i, r) in RATINGS {
        tags::set_rating(&conn, ids[i], r)?;
    }
    // Every gallery's average on its (made-up) site page, as a lookup would have read it.
    for (i, id) in ids.iter().enumerate() {
        let avg = 3.2 + ((i * 37) % 18) as f64 * 0.1;
        conn.execute(
            "UPDATE galleries SET site_rating=?2, site_rating_at=?3 WHERE id=?1",
            rusqlite::params![id, avg, now - (i as i64 + 1) * 86_400_000],
        )?;
    }
    for (name, members) in COLLECTIONS {
        let c = collections::create(&conn, name)?;
        collections::add(
            &conn,
            c,
            &members.iter().map(|&i| ids[i]).collect::<Vec<_>>(),
        )?;
    }
    query::set_comment(
        &conn,
        ids[0],
        "The harbor festival chapter is the best part. Lend to Kaze.",
    )?;
    let set = styles::create_tagset(&conn, "Default")?;
    for (tag, color, weight, hidden) in HIGHLIGHTS {
        styles::set_style(&conn, set, tag, color, *weight, *hidden)?;
    }
    db::set_setting(&conn, "details", "1")?;
    // The companion on (its own port, apart from a PandEH already running), as most have it.
    db::set_setting(&conn, "companion_enabled", "1")?;
    db::set_setting(&conn, "companion_port", "47990")?;
    Ok(n + 1)
}

fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// A landscape: sky by time of day, sun or moon, layered hills fading into the
/// distance, sometimes a lake that mirrors it all. `gallery` keeps one time of day and
/// palette per gallery; `page` moves the hills and the sun.
fn scene(gallery: u64, page: u64, w: u32, h: u32) -> image::RgbImage {
    let mut g = fastrand::Rng::with_seed(gallery * 7919 + 17);
    let mut rng = fastrand::Rng::with_seed(gallery * 1_000_003 + page * 7 + 1);
    // (sky top, horizon, sun, land, night)
    let palettes: [([f32; 3], [f32; 3], [f32; 3], [f32; 3], bool); 5] = [
        (
            [38.0, 52.0, 120.0],
            [250.0, 178.0, 130.0],
            [255.0, 226.0, 180.0],
            [52.0, 40.0, 70.0],
            false,
        ),
        (
            [58.0, 128.0, 214.0],
            [196.0, 228.0, 250.0],
            [255.0, 250.0, 225.0],
            [44.0, 92.0, 70.0],
            false,
        ),
        (
            [66.0, 40.0, 112.0],
            [255.0, 128.0, 76.0],
            [255.0, 196.0, 96.0],
            [60.0, 30.0, 52.0],
            false,
        ),
        (
            [8.0, 12.0, 36.0],
            [44.0, 56.0, 100.0],
            [236.0, 236.0, 214.0],
            [14.0, 18.0, 34.0],
            true,
        ),
        (
            [120.0, 170.0, 200.0],
            [236.0, 214.0, 196.0],
            [255.0, 244.0, 220.0],
            [90.0, 96.0, 110.0],
            false,
        ),
    ];
    // Every time of day in turn; a lake in every third gallery.
    let (top, horizon, sun, land, night) = palettes[gallery as usize % palettes.len()];
    let lake = gallery % 3 == 1;
    let horizon_y = h as f32 * (0.50 + g.f32() * 0.12);
    // A lake lies just below the far hills, which it mirrors (the near ones are left out).
    let water_y = horizon_y + h as f32 * 0.13;
    let sun_x = w as f32 * (0.2 + rng.f32() * 0.6);
    let sun_y = horizon_y - h as f32 * (0.08 + rng.f32() * 0.22);
    let sun_r = w as f32 * (0.05 + g.f32() * 0.04);
    // Hill layers, far to near: base height, amplitude, and a few waves each.
    let layers: Vec<(f32, f32, Vec<(f32, f32, f32)>)> = (0..if lake { 2 } else { 4 })
        .map(|l| {
            let base = horizon_y + l as f32 * h as f32 * 0.06;
            let amp = h as f32 * (0.10 - l as f32 * 0.015);
            let waves = (0..3)
                .map(|_| {
                    (
                        0.002 + rng.f32() * 0.01,
                        rng.f32() * std::f32::consts::TAU,
                        0.3 + rng.f32() * 0.7,
                    )
                })
                .collect();
            (base, amp, waves)
        })
        .collect();
    let ridge = |l: usize, x: f32| -> f32 {
        let (base, amp, waves) = &layers[l];
        let s: f32 = waves
            .iter()
            .map(|(f, p, a)| (x * f + p).sin() * a)
            .sum::<f32>()
            / waves.iter().map(|w| w.2).sum::<f32>();
        base - amp * (0.5 + 0.5 * s)
    };
    let stars: Vec<(u32, u32)> = if night {
        (0..260)
            .map(|_| (g.u32(..w), g.u32(..(horizon_y as u32).max(1))))
            .collect()
    } else {
        Vec::new()
    };
    let clouds: Vec<(f32, f32, f32, f32)> = if night {
        Vec::new()
    } else {
        (0..5)
            .map(|_| {
                (
                    rng.f32() * w as f32,
                    rng.f32() * horizon_y * 0.7,
                    w as f32 * (0.12 + rng.f32() * 0.18),
                    h as f32 * (0.015 + rng.f32() * 0.02),
                )
            })
            .collect()
    };
    let sky = |x: f32, y: f32| -> [f32; 3] {
        let mut c = lerp(top, horizon, (y / horizon_y).powf(1.4));
        // The sun's glow, then its disc.
        let d = ((x - sun_x).powi(2) + (y - sun_y).powi(2)).sqrt();
        c = lerp(c, sun, (1.0 - d / (sun_r * 5.0)).max(0.0).powi(2) * 0.55);
        if d < sun_r {
            c = sun;
        }
        for (cx, cy, rx, ry) in &clouds {
            let e = ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2);
            if e < 1.0 {
                c = lerp(
                    c,
                    lerp(horizon, [255.0, 255.0, 255.0], 0.6),
                    (1.0 - e) * 0.7,
                );
            }
        }
        c
    };
    // What is at (x, y) above the water: the nearest hill covering it, else the sky.
    let view = |x: f32, y: f32| -> [f32; 3] {
        for l in (0..layers.len()).rev() {
            if y >= ridge(l, x) {
                // Far hills fade into the horizon's colour.
                let fog = 0.75 - l as f32 * 0.22;
                return lerp(
                    lerp(land, horizon, fog),
                    land,
                    ((y - ridge(l, x)) / (h as f32 * 0.4)).min(0.3),
                );
            }
        }
        sky(x, y)
    };
    let mut img = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (xf, yf) = (x as f32, y as f32);
            let c = if lake && yf >= water_y {
                // Mirrored above the waterline, darker and rippled.
                let ripple = ((yf * 0.9).sin() * 3.0 + (xf * 0.05 + yf * 0.3).sin() * 2.0)
                    * ((yf - water_y) / h as f32 * 4.0).min(1.0);
                let m = view(xf + ripple, (2.0 * water_y - yf).max(0.0));
                lerp(m, [10.0, 20.0, 40.0], 0.2 + (yf - water_y) / h as f32 * 0.6)
            } else {
                view(xf, yf)
            };
            img.put_pixel(x, y, image::Rgb([c[0] as u8, c[1] as u8, c[2] as u8]));
        }
    }
    for (sx, sy) in stars {
        if (sy as f32) < ridge(0, sx as f32) && sy < h {
            let b = 150 + (sx * 31 + sy * 17) % 105;
            img.put_pixel(
                sx,
                sy,
                image::Rgb([b as u8, b as u8, (b as u8).saturating_add(10)]),
            );
        }
    }
    img
}
