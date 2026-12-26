//! GPU texture cache for thumbnails, least-recently-used within a byte budget.

use eframe::egui;
use pandeh_core::decode::Rgba;
use pandeh_core::thumbs::ThumbId;
use std::collections::HashMap;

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

impl TexCache {
    pub fn new(budget: usize) -> Self {
        TexCache {
            map: HashMap::new(),
            bytes: 0,
            budget,
        }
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
                bytes: img.bytes(),
            },
        ) {
            self.bytes -= old.bytes;
        }
        self.bytes += img.bytes();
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
