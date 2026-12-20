//! Thumbnails as textures: asked for from the worker pool of
//! [`crate::thumbs`] for the items on screen, kept in a size-capped LRU
//! cache, and forgotten when the live updates say a file changed.

use crate::thumbs::{Lru, ThumbKey, ThumbPool, ThumbRequest, Want};
use eframe::egui::{self, TextureHandle};
use std::collections::HashSet;

/// Texture memory kept for thumbnails.
const CACHE_BYTES: usize = 256 << 20;
/// Bytes counted for "this file has no thumbnail".
const EMPTY_BYTES: usize = 64;

pub struct ThumbTextures {
    pool: ThumbPool,
    cache: Lru<ThumbKey, Option<TextureHandle>>,
    /// Asked for and not delivered yet.
    asked: HashSet<ThumbKey>,
    /// Wanted this frame, most wanted first.
    wanted: Vec<ThumbRequest>,
    wanted_keys: HashSet<ThumbKey>,
    /// What the pool was last told.
    sent: Vec<ThumbKey>,
}

/// The answer for one item.
pub enum Thumb {
    Ready(TextureHandle),
    /// Windows has no picture for it: draw the icon.
    None,
    /// Being made; possibly with a picture of another size meanwhile.
    Pending(Option<TextureHandle>),
}

impl ThumbTextures {
    pub fn new(demo: bool, ctx: egui::Context) -> ThumbTextures {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get() / 2)
            .unwrap_or(2)
            .clamp(2, 4);
        ThumbTextures {
            pool: ThumbPool::new(threads, demo, Box::new(move || ctx.request_repaint())),
            cache: Lru::new(CACHE_BYTES),
            asked: HashSet::new(),
            wanted: Vec::new(),
            wanted_keys: HashSet::new(),
            sent: Vec::new(),
        }
    }

    /// Thumbnails still being made for the view.
    pub fn pending(&self) -> usize {
        self.asked.len()
    }

    /// The picture for an item, asking for it when it is not there.
    pub fn get(&mut self, req: ThumbRequest) -> Thumb {
        if let Some(t) = self.cache.get(&req.key) {
            return match t {
                Some(tex) => Thumb::Ready(tex.clone()),
                None => Thumb::None,
            };
        }
        // Meanwhile, any size already at hand (a zoom crossed a step).
        let mut other = None;
        for px in [32, 48, 64, 96, 128, 192, 256, 384, 512, 768] {
            if px == req.key.px {
                continue;
            }
            let k = ThumbKey {
                px,
                ..req.key.clone()
            };
            if let Some(Some(tex)) = self.cache.peek(&k) {
                other = Some(tex.clone());
                if px > req.key.px {
                    break;
                }
            }
        }
        if self.wanted_keys.insert(req.key.clone()) {
            self.wanted.push(req);
        }
        Thumb::Pending(other)
    }

    /// Ends a frame: the pool is told what is wanted now (what scrolled
    /// away is dropped from its queue).
    pub fn end_frame(&mut self) {
        let keys: Vec<ThumbKey> = self.wanted.iter().map(|r| r.key.clone()).collect();
        if keys != self.sent {
            for k in &keys {
                self.asked.insert(k.clone());
            }
            self.asked.retain(|k| self.wanted_keys.contains(k));
            self.pool.set_wanted(std::mem::take(&mut self.wanted));
            self.sent = keys;
        } else {
            self.wanted.clear();
        }
        self.wanted_keys.clear();
    }

    /// Takes the finished pictures.
    pub fn drain(&mut self, ctx: &egui::Context) {
        for (key, image) in self.pool.take_done() {
            self.asked.remove(&key);
            let (tex, bytes) = match image {
                Some(img) if img.width > 0 && img.height > 0 => {
                    let bytes = img.bytes();
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [img.width as usize, img.height as usize],
                        &img.rgba,
                    );
                    let tex = ctx.load_texture(
                        format!("thumb:{}:{}", key.px, key.path),
                        color,
                        egui::TextureOptions::LINEAR,
                    );
                    (Some(tex), bytes)
                }
                _ => (None, EMPTY_BYTES),
            };
            self.cache.insert(key, tex, bytes);
        }
        // The list asked for changed meanwhile: ask again next frame.
        if !self.asked.is_empty() {
            self.sent.retain(|k| self.asked.contains(k));
        }
    }

    /// A file changed: its pictures are made again.
    pub fn invalidate(&mut self, path: &str) {
        self.cache
            .remove_where(|k| k.path.eq_ignore_ascii_case(path));
        self.sent.clear();
    }

    /// Forgets every picture (many files changed, or the setting changed).
    pub fn clear(&mut self) {
        self.cache.clear();
        self.sent.clear();
        self.asked.clear();
    }
}

/// The request for one result row at `px` physical pixels.
pub fn request_for(
    row: &crate::engine::Row,
    px: u32,
    thumbnails: bool,
    demo: bool,
) -> ThumbRequest {
    let path = row.full_path();
    let want = if thumbnails {
        Want::ThumbnailOrIcon
    } else {
        Want::Icon
    };
    let demo_kind = if demo && thumbnails && !row.is_dir {
        match super::icons::kind_of(&row.ext, false) {
            super::icons::Kind::Picture => Some(0),
            super::icons::Kind::Video => Some(1),
            _ => None,
        }
    } else {
        None
    };
    ThumbRequest {
        key: ThumbKey {
            path,
            px,
            want,
            stamp: row.mtime as u64 ^ (row.size << 32),
        },
        ext: row.ext.clone(),
        is_dir: row.is_dir,
        demo_kind,
    }
}
