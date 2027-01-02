//! Characters PandEH's own fonts lack: Japanese and other scripts, full-width forms and
//! CJK punctuation ("／", "：", "？", "「」" …).
//!
//! This provider takes over from eframe's (the same system font lookup inside) and adds:
//! - Full-width forms of ASCII and a few symbols ("／" "：" "？" "＊" "￥" …): a copy of the
//!   font in use (Ubuntu Light, or Hack for monospace) that draws each as its own ASCII glyph
//!   with a little room on either side, so "Fate／Grand Order" matches the text around it
//!   (instead of a Japanese font's character centered in a square) yet can be told from
//!   "Fate/Grand Order" on a close look. (Safe file names use these in place of the
//!   characters Windows forbids.)
//! - The rest of those blocks (「」 、。 half-width katakana …): a Japanese system font. The
//!   system lookup picks fonts by script, and these are punctuation, so it never finds one.
//! - Symbols the system lookup has no font for ("★" "☆" …): Segoe UI Symbol, which it never
//!   offers.
//! - Every font borrowed from the system is moved onto the baseline of the font in use. egui
//!   places a fallback font's glyphs by that font's own ascent and line height, so Japanese
//!   text sat about half a step higher than the Latin text around it.
//!
//! Each font is made or read once, the first time one of its characters is drawn.

use eframe::egui::epaint::text::{FontData, FontInsert, FontPriority, InsertFontFamily};
use eframe::egui::{FallbackRequest, FontFamily, FontProvider};
use skrifa::raw::FontRef;
use skrifa::MetadataProvider;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The full-width form a normal character has, for those the patched copy covers.
fn full_width_of(c: u32) -> Option<u32> {
    match c {
        0x21..=0x7E => Some(c - 0x21 + 0xFF01),
        0xA2 => Some(0xFFE0),
        0xA3 => Some(0xFFE1),
        0xAC => Some(0xFFE2),
        0xAF => Some(0xFFE3),
        0xA6 => Some(0xFFE4),
        0xA5 => Some(0xFFE5),
        0x20A9 => Some(0xFFE6),
        _ => None,
    }
}

/// Characters a Japanese font is best for when the system lookup finds nothing: CJK Symbols
/// and Punctuation, and Halfwidth and Fullwidth Forms.
fn japanese(c: u32) -> bool {
    matches!(c, 0x3000..=0x303F | 0xFF00..=0xFFEF)
}

/// Fonts shipped with Windows 10 and 11 that have those ranges, best first (each face 0).
const JAPANESE: &[&str] = &["YuGothR.ttc", "YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"];

/// And for any other character: symbols.
const SYMBOLS: &[&str] = &["seguisym.ttf", "YuGothR.ttc", "msgothic.ttc"];

/// The font a family starts with (what a fallback is lined up with): (name, bytes).
fn base_of(family: &FontFamily) -> (&'static str, &'static [u8]) {
    match family {
        FontFamily::Monospace => ("Hack", epaint_default_fonts::HACK_REGULAR),
        _ => ("Ubuntu-Light", epaint_default_fonts::UBUNTU_LIGHT),
    }
}

pub struct Fallback {
    /// Fonts installed on the system, found by script (eframe's own lookup).
    system_fonts: egui_system_font_provider::SystemFontProvider,
    /// Patched copies, by the name of the font they were made from.
    patched: Mutex<HashMap<&'static str, Option<Arc<Vec<u8>>>>>,
    /// Fonts read from the system's own folder, by file (None: not there).
    installed: Mutex<HashMap<&'static str, Option<Arc<Vec<u8>>>>>,
}

impl Fallback {
    pub fn new() -> Self {
        Self {
            system_fonts: egui_system_font_provider::SystemFontProvider::new(),
            patched: Default::default(),
            installed: Default::default(),
        }
    }

    fn patched(&self, name: &'static str, base: &[u8]) -> Option<Arc<Vec<u8>>> {
        let mut map = self.patched.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(name)
            .or_insert_with(|| with_full_width(base).map(Arc::new))
            .clone()
    }

    /// The first of the fonts for this character that has it: (file, bytes).
    fn installed(&self, c: u32) -> Option<(&'static str, Arc<Vec<u8>>)> {
        let files = if japanese(c) { JAPANESE } else { SYMBOLS };
        let mut read = self.installed.lock().unwrap_or_else(|e| e.into_inner());
        files.iter().find_map(|file| {
            let bytes = read
                .entry(file)
                .or_insert_with(|| {
                    let windows =
                        std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
                    std::fs::read(PathBuf::from(windows).join("Fonts").join(file))
                        .ok()
                        .map(Arc::new)
                })
                .clone()?;
            let has = FontRef::from_index(&bytes, 0).ok()?.charmap().map(c)?;
            (has != skrifa::GlyphId::NOTDEF).then_some((*file, bytes))
        })
    }
}

impl FontProvider for Fallback {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let c = request.cluster.chars().next()? as u32;
        let (base_name, base) = base_of(request.family);
        let family = || {
            vec![InsertFontFamily {
                family: request.family.clone(),
                priority: FontPriority::Lowest,
            }]
        };
        if matches!(c, 0xFF01..=0xFF5E | 0xFFE0..=0xFFE6) {
            if let Some(bytes) = self.patched(base_name, base) {
                return Some(FontInsert {
                    name: format!("fullwidth:{base_name}"),
                    data: FontData::from_blob(bytes, 0),
                    families: family(),
                });
            }
        }
        let mut insert = match self.system_fonts.font_for(request) {
            Some(found) => found,
            None => {
                let (file, bytes) = self.installed(c)?;
                FontInsert {
                    name: format!("installed:{file}"),
                    data: FontData::from_blob(bytes, 0),
                    families: family(),
                }
            }
        };
        insert.data.tweak.y_offset_factor =
            baseline_shift(base, insert.data.bytes(), insert.data.index).unwrap_or(0.0);
        Some(insert)
    }
}

/// How far down (as a fraction of the font size) to move a fallback font's glyphs so their
/// baseline meets the base font's. egui puts a glyph at its own font's ascent, after centering
/// that font's line height on the base font's: (A_base - A) - (H_base - H) / 2, with A the
/// ascent and H the line height (ascent + descent + line gap), in ems.
fn baseline_shift(base: &[u8], other: &[u8], index: u32) -> Option<f32> {
    let metrics = |font: FontRef| {
        let m = font.metrics(
            skrifa::instance::Size::unscaled(),
            skrifa::instance::LocationRef::default(),
        );
        let em = m.units_per_em as f32;
        (m.ascent / em, (m.ascent - m.descent + m.leading) / em)
    };
    let (a_base, h_base) = metrics(FontRef::new(base).ok()?);
    let (a, h) = metrics(FontRef::from_index(other, index).ok()?);
    Some((a_base - a) - (h_base - h) / 2.0)
}

/// Space added on each side of a full-width form's glyph, in ems: enough to tell "／" from "/"
/// on a close look, not so much that names read oddly.
const FULL_WIDTH_PAD: f32 = 0.08;

/// A copy of a TrueType font that also draws each full-width form (see [`full_width_of`]) as
/// its normal character with a little more space on each side: a new glyph made of the
/// normal one, moved right by the padding, and that much wider on both sides. Everything
/// else is the font's own. None for a font without TrueType outlines.
pub fn with_full_width(base: &[u8]) -> Option<Vec<u8>> {
    let font = FontRef::new(base).ok()?;
    let table = |tag: &[u8; 4]| {
        font.table_data(skrifa::Tag::new(tag))
            .map(|d| d.as_bytes().to_vec())
    };
    let (head, hhea, maxp, hmtx, loca, glyf) = (
        table(b"head")?,
        table(b"hhea")?,
        table(b"maxp")?,
        table(b"hmtx")?,
        table(b"loca")?,
        table(b"glyf")?,
    );
    let u16_at = |d: &[u8], at: usize| u16::from_be_bytes([d[at], d[at + 1]]);
    let i16_at = |d: &[u8], at: usize| i16::from_be_bytes([d[at], d[at + 1]]);
    let u32_at = |d: &[u8], at: usize| u32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    let units_per_em = u16_at(&head, 18) as f32;
    let long_loca = i16_at(&head, 50) == 1;
    let glyphs = u16_at(&maxp, 4) as usize;
    let long_metrics = u16_at(&hhea, 34) as usize;
    let pad = (FULL_WIDTH_PAD * units_per_em).round() as i16;

    // Each glyph's outline data, and its advance and left side bearing.
    let offset = |g: usize| {
        if long_loca {
            u32_at(&loca, g * 4) as usize
        } else {
            u16_at(&loca, g * 2) as usize * 2
        }
    };
    let mut outlines: Vec<Vec<u8>> = (0..glyphs)
        .map(|g| {
            glyf.get(offset(g)..offset(g + 1))
                .unwrap_or_default()
                .to_vec()
        })
        .collect();
    let mut metrics: Vec<(u16, i16)> = (0..glyphs)
        .map(|g| {
            let advance = u16_at(&hmtx, 4 * g.min(long_metrics - 1));
            let lsb = if g < long_metrics {
                i16_at(&hmtx, 4 * g + 2)
            } else {
                i16_at(&hmtx, 4 * long_metrics + 2 * (g - long_metrics))
            };
            (advance, lsb)
        })
        .collect();

    // The character map: everything the font had, plus the full-width forms on new glyphs.
    let mut map: Vec<(u32, u32)> = font
        .charmap()
        .mappings()
        .map(|(c, g)| (c, g.to_u32()))
        .collect();
    let normal: Vec<(u32, u32)> = map
        .iter()
        .filter_map(|&(c, g)| full_width_of(c).map(|f| (f, g)))
        .collect();
    map.retain(|(c, _)| !normal.iter().any(|(f, _)| f == c));
    for (full, g) in normal {
        let g = g as usize;
        let new = outlines.len() as u32;
        // A composite glyph of one component: the normal glyph, moved right by the padding.
        let source = &outlines[g];
        let bbox = if source.len() >= 10 {
            [
                i16_at(source, 2) + pad,
                i16_at(source, 4),
                i16_at(source, 6) + pad,
                i16_at(source, 8),
            ]
        } else {
            [0; 4]
        };
        let mut outline = Vec::new();
        if !source.is_empty() {
            outline.extend((-1i16).to_be_bytes());
            for v in bbox {
                outline.extend(v.to_be_bytes());
            }
            outline.extend(0x0003u16.to_be_bytes()); // ARG_1_AND_2_ARE_WORDS | ARGS_ARE_XY_VALUES
            outline.extend((g as u16).to_be_bytes());
            outline.extend(pad.to_be_bytes());
            outline.extend(0i16.to_be_bytes());
        }
        outlines.push(outline);
        let (advance, lsb) = metrics[g];
        metrics.push((advance + 2 * pad as u16, lsb + pad));
        map.push((full, new));
    }
    if outlines.len() > u16::MAX as usize {
        return None;
    }
    map.sort_unstable();
    map.dedup_by_key(|(c, _)| *c);

    // glyf and loca (long offsets), hmtx with an advance for every glyph.
    let (mut new_glyf, mut new_loca) = (Vec::new(), Vec::new());
    for outline in &outlines {
        new_loca.extend((new_glyf.len() as u32).to_be_bytes());
        new_glyf.extend_from_slice(outline);
        while new_glyf.len() % 4 != 0 {
            new_glyf.push(0);
        }
    }
    new_loca.extend((new_glyf.len() as u32).to_be_bytes());
    let mut new_hmtx = Vec::new();
    for (advance, lsb) in &metrics {
        new_hmtx.extend(advance.to_be_bytes());
        new_hmtx.extend(lsb.to_be_bytes());
    }
    let count = outlines.len() as u16;
    let mut new_head = head.clone();
    new_head[8..12].copy_from_slice(&[0; 4]); // checkSumAdjustment: not kept up
    new_head[50..52].copy_from_slice(&1i16.to_be_bytes());
    let mut new_hhea = hhea.clone();
    new_hhea[34..36].copy_from_slice(&count.to_be_bytes());
    let advance_max = metrics
        .iter()
        .map(|m| m.0)
        .max()
        .unwrap_or(0)
        .max(u16_at(&hhea, 10));
    new_hhea[10..12].copy_from_slice(&advance_max.to_be_bytes());
    let mut new_maxp = maxp.clone();
    new_maxp[4..6].copy_from_slice(&count.to_be_bytes());
    if new_maxp.len() >= 32 {
        // maxComponentElements at least 1, maxComponentDepth one deeper (the new glyphs
        // may point at composite ones).
        let elements = u16_at(&maxp, 28).max(1);
        new_maxp[28..30].copy_from_slice(&elements.to_be_bytes());
        let depth = u16_at(&maxp, 30) + 1;
        new_maxp[30..32].copy_from_slice(&depth.to_be_bytes());
    }
    // post without glyph names (format 3): its name list counted the old glyphs.
    let mut new_post = table(b"post").unwrap_or_default();
    if new_post.len() >= 32 {
        new_post.truncate(32);
        new_post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());
    }

    // A cmap with one subtable, format 12 (Windows, full Unicode): groups of characters
    // that map to consecutive glyphs.
    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for (c, g) in map {
        match groups.last_mut() {
            Some((start, end, start_g)) if *end + 1 == c && *start_g + (c - *start) == g => {
                *end = c
            }
            _ => groups.push((c, c, g)),
        }
    }
    let mut cmap = Vec::new();
    for v in [0u16, 1, 3, 10] {
        cmap.extend(v.to_be_bytes()); // version, one subtable, Windows, full Unicode
    }
    cmap.extend(12u32.to_be_bytes()); // its offset
    cmap.extend(12u16.to_be_bytes()); // format 12
    cmap.extend(0u16.to_be_bytes());
    cmap.extend((16 + 12 * groups.len() as u32).to_be_bytes());
    cmap.extend(0u32.to_be_bytes()); // language
    cmap.extend((groups.len() as u32).to_be_bytes());
    for (start, end, g) in groups {
        for v in [start, end, g] {
            cmap.extend(v.to_be_bytes());
        }
    }

    // The tables laid out again: the changed ones replaced, and the ones tied to the old
    // glyph count (hdmx, VDMX, LTSH) or the old bytes (DSIG) left out.
    let replaced: HashMap<[u8; 4], Vec<u8>> = [
        (*b"cmap", cmap),
        (*b"glyf", new_glyf),
        (*b"loca", new_loca),
        (*b"hmtx", new_hmtx),
        (*b"head", new_head),
        (*b"hhea", new_hhea),
        (*b"maxp", new_maxp),
        (*b"post", new_post),
    ]
    .into_iter()
    .collect();
    let mut tables: Vec<([u8; 4], Vec<u8>)> = font
        .table_directory()
        .table_records()
        .iter()
        .map(|r| r.tag().to_be_bytes())
        .filter(|tag| !matches!(tag, b"hdmx" | b"VDMX" | b"LTSH" | b"DSIG"))
        .filter_map(|tag| {
            replaced
                .get(&tag)
                .cloned()
                .or_else(|| table(&tag))
                .map(|data| (tag, data))
        })
        .collect();
    tables.sort_by_key(|(tag, _)| *tag);
    let n = tables.len() as u16;
    let pow = 1u16 << (15 - n.leading_zeros().min(15));
    let (search, selector) = (pow * 16, pow.trailing_zeros() as u16);
    let mut out = Vec::new();
    out.extend_from_slice(&base[..4]); // the same sfnt version
    for v in [n, search, selector, n * 16 - search] {
        out.extend(v.to_be_bytes());
    }
    let start = 12 + 16 * tables.len();
    let mut body = Vec::new();
    for (tag, data) in &tables {
        out.extend_from_slice(tag);
        out.extend(checksum(data).to_be_bytes());
        out.extend(((start + body.len()) as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }
    out.extend(body);
    Some(out)
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, c| {
        let mut word = [0u8; 4];
        word[..c.len()].copy_from_slice(c);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::instance::{LocationRef, Size};
    use skrifa::raw::TableProvider;

    #[cfg(windows)]
    #[test]
    fn stars_in_titles_have_a_font() {
        let fonts = Fallback::new();
        for c in "★☆♪♡「」、".chars() {
            let (file, _) = fonts.installed(c as u32).unwrap();
            assert_eq!(file == "seguisym.ttf", !japanese(c as u32), "{c}: {file}");
        }
    }

    #[test]
    fn full_width_forms_are_the_normal_glyphs_with_room_around_them() {
        for base in [
            epaint_default_fonts::UBUNTU_LIGHT,
            epaint_default_fonts::HACK_REGULAR,
        ] {
            let patched = with_full_width(base).unwrap();
            let (old, new) = (FontRef::new(base).unwrap(), FontRef::new(&patched).unwrap());
            let (old_map, new_map) = (old.charmap(), new.charmap());
            let (old_widths, new_widths) = (
                old.glyph_metrics(Size::unscaled(), LocationRef::default()),
                new.glyph_metrics(Size::unscaled(), LocationRef::default()),
            );
            let pad = (FULL_WIDTH_PAD * old.head().unwrap().units_per_em() as f32).round();
            let outlines = new.outline_glyphs();
            for (normal, full) in [
                ('/', '／'),
                (':', '：'),
                ('?', '？'),
                ('A', 'Ａ'),
                ('~', '～'),
                ('¥', '￥'),
            ] {
                let g = old_map.map(normal).unwrap();
                let f = new_map.map(full).unwrap();
                assert_ne!(f, g, "{full} has a glyph of its own");
                assert_eq!(new_map.map(normal), Some(g), "{normal} is as it was");
                assert_eq!(
                    new_widths.advance_width(f).unwrap(),
                    old_widths.advance_width(g).unwrap() + 2.0 * pad,
                    "{full}"
                );
                // It draws: the normal outline, moved right by the padding.
                let bounds = |font: &FontRef, gid| {
                    let mut pen = skrifa::outline::pen::ControlBoundsPen::default();
                    font.outline_glyphs()
                        .get(gid)
                        .unwrap()
                        .draw(Size::unscaled(), &mut pen)
                        .unwrap();
                    pen.bounding_box().unwrap()
                };
                let (a, b) = (bounds(&old, g), bounds(&new, f));
                assert_eq!(
                    (b.x_min - a.x_min, b.y_min, b.x_max - a.x_max, b.y_max),
                    (pad, a.y_min, pad, a.y_max),
                    "{full}"
                );
                assert!(outlines.get(f).is_some());
            }
            // Everything the font had is still there, on the same glyphs with the same widths.
            assert!(old_map.mappings().all(|(c, g)| new_map.map(c) == Some(g)));
            assert!(old_map
                .mappings()
                .all(|(_, g)| new_widths.advance_width(g) == old_widths.advance_width(g)));
            assert!(new.maxp().unwrap().num_glyphs() > old.maxp().unwrap().num_glyphs());
        }
    }
}
