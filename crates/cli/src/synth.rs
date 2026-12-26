//! Synthetic library generator: N galleries of about M generated images.
//!
//! Layout: `<out>/library` and `<out>/inbox`. Names follow the common
//! `[circle (artist)] title (parody) [language]` convention, with some
//! truncated or missing parts, like a real collection. Every page is a real
//! decodable JPEG from a small pool of generated templates, padded with a
//! few trailing bytes so file sizes (and so fingerprints) are unique.

use anyhow::{Context, Result};
use rayon::prelude::*;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub struct GenOptions {
    pub out: PathBuf,
    pub galleries: usize,
    pub pages: usize,
    pub width: u32,
    pub height: u32,
    pub inbox_pct: u32,
    pub archive_pct: u32,
    pub nested_pct: u32,
    pub seed: u64,
    /// Make the second page of every folder gallery a small animated GIF.
    pub anim: bool,
}

const WORDS: &[&str] = &[
    "summer", "night", "garden", "silver", "moon", "story", "secret", "little", "dream", "after",
    "school", "rain", "winter", "letter", "memory", "ocean", "first", "last", "golden", "quiet",
    "river", "city", "star", "paper", "glass", "mirror", "shadow", "echo", "spring", "autumn",
    "flower", "stone", "cloud", "ember", "velvet", "crimson", "lantern", "harbor", "signal",
    "orbit", "meadow", "thunder", "island", "feather", "copper", "violet", "midnight", "morning",
    "holiday", "festival", "diary", "promise", "wonder", "journey", "window", "bridge", "castle",
    "forest",
];
const NAMES: &[&str] = &[
    "akane", "haru", "mizu", "sora", "kaze", "yuki", "tsuki", "hoshi", "kumo", "nami", "tora",
    "kitsune", "ringo", "momo", "sakura", "ume", "take", "matsu", "ishi", "kawa", "yama", "umi",
    "hana", "kiri", "asa", "yoru",
];
const PARODIES: &[&str] = &[
    "original",
    "star chronicle",
    "blue archive",
    "moon saga",
    "iron fleet",
    "idol stage",
    "fate line",
];
const LANGS: &[&str] = &["english", "japanese", "chinese", "korean", "spanish"];

fn pick<'a>(rng: &mut fastrand::Rng, list: &[&'a str]) -> &'a str {
    list[rng.usize(..list.len())]
}

fn gallery_name(rng: &mut fastrand::Rng) -> String {
    let title: Vec<&str> = (0..rng.usize(2..7)).map(|_| pick(rng, WORDS)).collect();
    let mut title = title.join(" ");
    if let Some(c) = title.get_mut(0..1) {
        c.make_ascii_uppercase();
    }
    let mut s = String::new();
    match rng.u32(..10) {
        0 => {}
        1 | 2 => s.push_str(&format!("[{}] ", pick(rng, NAMES))),
        _ => s.push_str(&format!(
            "[{} {} ({})] ",
            pick(rng, NAMES),
            pick(rng, WORDS),
            pick(rng, NAMES)
        )),
    }
    s.push_str(&title);
    if rng.u32(..10) < 7 {
        s.push_str(&format!(" ({})", pick(rng, PARODIES)));
    }
    if rng.u32(..10) < 8 {
        s.push_str(&format!(" [{}]", pick(rng, LANGS)));
    }
    // Some names were cut off by the download, leaving unbalanced brackets.
    if rng.u32(..20) == 0 && s.len() > 24 {
        s.truncate(rng.usize(16..s.len() - 2));
        s = s.trim_end().to_string();
    }
    s
}

/// A cheap, distinct, decodable picture: gradient, stripes and discs.
fn template(rng: &mut fastrand::Rng, w: u32, h: u32) -> Result<Vec<u8>> {
    let (r0, g0, b0) = (rng.u8(..) as f32, rng.u8(..) as f32, rng.u8(..) as f32);
    let (r1, g1, b1) = (rng.u8(..) as f32, rng.u8(..) as f32, rng.u8(..) as f32);
    let stripe = rng.u32(8..64).max(1);
    let discs: Vec<(f32, f32, f32, [u8; 3])> = (0..6)
        .map(|_| {
            (
                rng.f32() * w as f32,
                rng.f32() * h as f32,
                (0.05 + rng.f32() * 0.2) * w.min(h) as f32,
                [rng.u8(..), rng.u8(..), rng.u8(..)],
            )
        })
        .collect();
    let mut raw = vec![0u8; (w * h * 3) as usize];
    for y in 0..h {
        let t = y as f32 / h as f32;
        for x in 0..w {
            let s = if ((x + y) / stripe).is_multiple_of(2) {
                1.0
            } else {
                0.85
            };
            let mut px = [
                ((r0 + (r1 - r0) * t) * s) as u8,
                ((g0 + (g1 - g0) * t) * s) as u8,
                ((b0 + (b1 - b0) * (x as f32 / w as f32)) * s) as u8,
            ];
            for (cx, cy, rad, col) in &discs {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                if dx * dx + dy * dy < rad * rad {
                    px = *col;
                }
            }
            let i = ((y * w + x) * 3) as usize;
            raw[i..i + 3].copy_from_slice(&px);
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82)
        .encode(&raw, w, h, image::ExtendedColorType::Rgb8)
        .context("encoding template")?;
    Ok(out)
}

/// A short looping animation: a disc crossing a colored field.
fn animated_gif() -> Result<Vec<u8>> {
    let (w, h) = (320u32, 450u32);
    let mut out = Vec::new();
    {
        let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10);
        enc.set_repeat(image::codecs::gif::Repeat::Infinite)?;
        for f in 0..8u32 {
            let cx = (f * w / 8 + 20) as f32;
            let img = image::RgbaImage::from_fn(w, h, |x, y| {
                let (dx, dy) = (x as f32 - cx, y as f32 - h as f32 / 2.0);
                if dx * dx + dy * dy < 55.0 * 55.0 {
                    image::Rgba([250, 220, 60, 255])
                } else {
                    image::Rgba([30, (60 + y / 4) as u8, (120 + f * 12) as u8, 255])
                }
            });
            enc.encode_frame(image::Frame::from_parts(
                img,
                0,
                0,
                image::Delay::from_numer_denom_ms(120, 1),
            ))?;
        }
    }
    Ok(out)
}

struct Plan {
    dir: PathBuf,
    name: String,
    archive: bool,
    pages: usize,
    seed: u64,
}

pub fn generate(o: &GenOptions) -> Result<(usize, u64)> {
    let mut rng = fastrand::Rng::with_seed(o.seed);
    let templates: Vec<Vec<u8>> = (0..48)
        .map(|_| template(&mut rng, o.width, o.height))
        .collect::<Result<_>>()?;
    let gif = if o.anim { Some(animated_gif()?) } else { None };
    let library = o.out.join("library");
    let inbox = o.out.join("inbox");
    std::fs::create_dir_all(&library)?;
    std::fs::create_dir_all(&inbox)?;

    let mut used = HashSet::new();
    let mut plans = Vec::with_capacity(o.galleries);
    for i in 0..o.galleries {
        let mut name = gallery_name(&mut rng);
        if !used.insert(name.to_lowercase()) {
            name = format!("{name} {i}");
            used.insert(name.to_lowercase());
        }
        let base = if rng.u32(..100) < o.inbox_pct {
            &inbox
        } else {
            &library
        };
        let dir = if rng.u32(..100) < o.nested_pct {
            base.join(pick(&mut rng, NAMES))
        } else {
            base.clone()
        };
        let lo = (o.pages / 2).max(1);
        let hi = (o.pages * 3 / 2).max(lo + 1);
        plans.push(Plan {
            dir,
            name,
            archive: rng.u32(..100) < o.archive_pct,
            pages: rng.usize(lo..hi),
            seed: rng.u64(..),
        });
    }

    let bytes = AtomicU64::new(0);
    plans.par_iter().try_for_each(|p| -> Result<()> {
        let mut rng = fastrand::Rng::with_seed(p.seed);
        let mut written = 0u64;
        let page = |rng: &mut fastrand::Rng| -> (usize, usize) {
            (rng.usize(..templates.len()), rng.usize(..2048))
        };
        const PAD: [u8; 2048] = [0; 2048];
        if p.archive {
            std::fs::create_dir_all(&p.dir)?;
            let file = std::fs::File::create(p.dir.join(format!("{}.cbz", p.name)))?;
            let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for n in 1..=p.pages {
                let (t, pad) = page(&mut rng);
                zip.start_file(format!("{n:03}.jpg"), opts)?;
                zip.write_all(&templates[t])?;
                zip.write_all(&PAD[..pad])?;
                written += (templates[t].len() + pad) as u64;
            }
            zip.finish()?;
        } else {
            let dir = p.dir.join(&p.name);
            std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
            for n in 1..=p.pages {
                let (t, pad) = page(&mut rng);
                if let (2, Some(gif)) = (n, &gif) {
                    std::fs::write(dir.join("002.gif"), gif)?;
                    written += gif.len() as u64;
                    continue;
                }
                let mut f = std::fs::File::create(dir.join(format!("{n:03}.jpg")))?;
                f.write_all(&templates[t])?;
                f.write_all(&PAD[..pad])?;
                written += (templates[t].len() + pad) as u64;
            }
        }
        bytes.fetch_add(written, Ordering::Relaxed);
        Ok(())
    })?;
    Ok((plans.len(), bytes.load(Ordering::Relaxed)))
}

pub fn exists(out: &Path) -> bool {
    out.join("library").is_dir()
}
