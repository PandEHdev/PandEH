//! GPU texture cache for thumbnails, least-recently-used within a byte budget.

use eframe::egui;
use pandeh_core::decode::Rgba;
use pandeh_core::thumbs::ThumbId;
use std::collections::HashMap;
use std::sync::Arc;

struct Entry {
    tex: egui::TextureHandle,
    used: u64,
    bytes: usize,
}

pub struct TexCache {
    map: HashMap<ThumbId, Entry>,
    bytes: usize,
    budget: usize,
}

/// What a picture takes up on the graphics card: 64 KB at a time there, and another 64 KB for
/// what egui keeps with each one. A tiny thumbnail costs five times its pixels.
fn on_card(pixels: usize) -> usize {
    const STEP: usize = 64 << 10;
    pixels.next_multiple_of(STEP) + STEP
}

pub fn upload(ctx: &egui::Context, name: String, img: &Rgba) -> egui::TextureHandle {
    upload_with(ctx, name, img, false)
}

/// Upload a texture; `nearest` keeps hard pixel edges when the GPU scales it.
pub fn upload_with(
    ctx: &egui::Context,
    name: String,
    img: &Rgba,
    nearest: bool,
) -> egui::TextureHandle {
    let image =
        egui::ColorImage::from_rgba_unmultiplied([img.w as usize, img.h as usize], &img.data);
    ctx.load_texture(
        name,
        image,
        if nearest {
            egui::TextureOptions::NEAREST
        } else {
            egui::TextureOptions::LINEAR
        },
    )
}

/// The lookup's covers, fetched from the sites: pictures within a budget, least recently
/// shown first to go. What was downloaded is kept beside them (a tenth of the size), so a
/// cover let go is made again from that, not asked of the site again.
#[derive(Default)]
pub struct Covers {
    map: HashMap<String, Cover>,
    used: u64,
}

struct Cover {
    /// None while it is loading, when it could not be had, and once let go.
    tex: Option<egui::TextureHandle>,
    file: Option<Arc<Vec<u8>>>,
    loading: bool,
    used: u64,
}

/// What `Covers::want` leaves to do for a cover.
pub enum Need {
    Nothing,
    Download,
    Decode(Arc<Vec<u8>>),
}

const COVER_PICTURES: usize = 64 << 20;
const COVER_FILES: usize = 32 << 20;

impl Covers {
    /// The cover, if it was ever asked for: its picture, or None while there is none to show.
    pub fn get(&self, url: &str) -> Option<Option<&egui::TextureHandle>> {
        self.map.get(url).map(|c| c.tex.as_ref())
    }

    /// Asks for a cover to be shown, each frame it is. One that failed is not tried again.
    pub fn want(&mut self, url: &str) -> Need {
        self.used += 1;
        let Some(c) = self.map.get_mut(url) else {
            let c = Cover {
                tex: None,
                file: None,
                loading: true,
                used: self.used,
            };
            self.map.insert(url.to_string(), c);
            return Need::Download;
        };
        c.used = self.used;
        match &c.file {
            Some(file) if c.tex.is_none() && !c.loading => {
                c.loading = true;
                Need::Decode(file.clone())
            }
            _ => Need::Nothing,
        }
    }

    /// A cover came in (or could not be had: no picture).
    pub fn insert(
        &mut self,
        url: String,
        tex: Option<egui::TextureHandle>,
        file: Option<Arc<Vec<u8>>>,
    ) {
        self.used += 1;
        // A file no picture came out of would be decoded over and over.
        let file = file.filter(|_| tex.is_some());
        let c = Cover {
            tex,
            file,
            loading: false,
            used: self.used,
        };
        self.map.insert(url, c);
        self.trim(COVER_PICTURES, COVER_FILES);
    }

    fn trim(&mut self, pictures: usize, files: usize) {
        let picture = |c: &Cover| c.tex.as_ref().map_or(0, |t| on_card(t.byte_size()));
        let file = |c: &Cover| c.file.as_ref().map_or(0, |f| f.len());
        let mut left: (usize, usize) = self
            .map
            .values()
            .fold((0, 0), |n, c| (n.0 + picture(c), n.1 + file(c)));
        if left.0 <= pictures && left.1 <= files {
            return;
        }
        let mut order: Vec<(u64, String)> =
            self.map.iter().map(|(k, c)| (c.used, k.clone())).collect();
        order.sort_unstable();
        order.pop(); // never the one that just came in
        for (_, url) in order {
            let Some(c) = self.map.get_mut(&url) else {
                continue;
            };
            // Still loading, or one that failed, which stays noted.
            if c.tex.is_none() && c.file.is_none() {
                continue;
            }
            if left.0 > pictures {
                left.0 -= picture(c);
                c.tex = None;
            }
            if left.1 > files {
                left.1 -= file(c);
                c.file = None;
            }
            // Nothing left of it: as if never asked for.
            if c.tex.is_none() && c.file.is_none() && !c.loading {
                self.map.remove(&url);
            }
            if left.0 <= pictures && left.1 <= files {
                break;
            }
        }
    }
}

impl TexCache {
    pub fn new(budget: usize) -> Self {
        TexCache {
            map: HashMap::new(),
            bytes: 0,
            budget,
        }
    }

    /// Bytes taken on the graphics card.
    pub fn held(&self) -> usize {
        self.bytes
    }

    pub fn contains(&self, id: &ThumbId) -> bool {
        self.map.contains_key(id)
    }

    /// The texture and its pixel size, marking it used this frame.
    pub fn get(&mut self, id: &ThumbId, frame: u64) -> Option<(egui::TextureId, egui::Vec2)> {
        let e = self.map.get_mut(id)?;
        e.used = frame;
        Some((e.tex.id(), e.tex.size_vec2()))
    }

    pub fn insert(&mut self, ctx: &egui::Context, id: ThumbId, img: &Rgba, frame: u64) {
        let tex = upload(ctx, format!("thumb-{}-{}", id.0, id.1), img);
        if let Some(old) = self.map.insert(
            id,
            Entry {
                tex,
                used: frame,
                bytes: on_card(img.bytes()),
            },
        ) {
            self.bytes -= old.bytes;
        }
        self.bytes += on_card(img.bytes());
        if self.bytes > self.budget {
            self.evict(frame);
        }
    }

    fn evict(&mut self, frame: u64) {
        let mut order: Vec<(u64, ThumbId)> = self.map.iter().map(|(k, e)| (e.used, *k)).collect();
        order.sort_unstable();
        // Free down to 80% so eviction does not run on every insert.
        let target = self.budget / 5 * 4;
        for (used, id) in order {
            if self.bytes <= target || used + 2 >= frame {
                break;
            }
            if let Some(e) = self.map.remove(&id) {
                self.bytes -= e.bytes;
            }
        }
    }

    /// Drop the thumbnails of these galleries (their pages changed).
    pub fn forget_galleries(&mut self, ids: &[i64]) {
        let bytes = &mut self.bytes;
        self.map.retain(|k, e| {
            let gone = ids.contains(&k.0);
            if gone {
                *bytes -= e.bytes;
            }
            !gone
        });
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40 by 40 pixels: 6400 bytes.
    fn picture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
        let img = Rgba {
            w: 40,
            h: 40,
            data: vec![255; 6400],
        };
        Some(upload(ctx, "cover".into(), &img))
    }

    fn file() -> Option<Arc<Vec<u8>>> {
        Some(Arc::new(vec![1; 100]))
    }

    #[test]
    fn small_pictures_count_as_what_they_take() {
        assert_eq!(on_card(6400), 128 << 10);
        assert_eq!(on_card(64 << 10), 128 << 10);
        assert_eq!(on_card(283 * 400 * 4), 512 << 10);
    }

    #[test]
    fn a_cover_let_go_is_made_again_without_asking_the_site() {
        let ctx = egui::Context::default();
        let mut covers = Covers::default();
        for url in ["a", "b", "c"] {
            assert!(matches!(covers.want(url), Need::Download));
            assert!(matches!(covers.want(url), Need::Nothing), "only once");
            covers.insert(url.into(), picture(&ctx), file());
        }
        covers.want("a"); // shown again, so "b" is the oldest
        covers.trim(2 * on_card(6400), 1000);
        assert!(matches!(covers.get("a"), Some(Some(_))));
        assert!(matches!(covers.get("b"), Some(None)));
        assert!(matches!(covers.get("c"), Some(Some(_))));
        assert!(matches!(covers.want("b"), Need::Decode(_)));
        assert!(matches!(covers.want("b"), Need::Nothing), "only once");
    }

    #[test]
    fn covers_past_both_limits_are_forgotten_but_failed_ones_stay_noted() {
        let ctx = egui::Context::default();
        let mut covers = Covers::default();
        covers.want("gone from the site");
        covers.insert("gone from the site".into(), None, file());
        for url in ["a", "b", "c"] {
            covers.insert(url.into(), picture(&ctx), file());
        }
        covers.want("slow"); // still loading
        covers.trim(on_card(6400), 100);
        assert!(covers.get("a").is_none() && covers.get("b").is_none());
        assert!(matches!(covers.want("gone from the site"), Need::Nothing));
        assert!(matches!(covers.want("slow"), Need::Nothing));
        assert!(matches!(covers.want("a"), Need::Download));
    }
}
