//! GPU textures for the photo editor's magnifiers and labels. GPUI's atlas
//! frees a texture as soon as an image is dropped, while the GPU may still be
//! drawing the last frames that used it (see `player.rs`). So a texture stays
//! until `KEEP_RENDERS` renders after it was last used.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use gpui::RenderImage;
use image::RgbaImage;

const KEEP_RENDERS: u64 = 3;
/// Long side of a texture. GPU atlases accept this much.
pub const TEXTURE_PX: u32 = 4096;

pub struct Atlas<K> {
    live: HashMap<K, (Arc<RenderImage>, u64)>,
    renders: u64,
}

impl<K: Hash + Eq> Default for Atlas<K> {
    fn default() -> Self {
        Atlas {
            live: HashMap::new(),
            renders: 0,
        }
    }
}

impl<K: Hash + Eq> Atlas<K> {
    /// Starts a render and returns the textures no render has used for
    /// `KEEP_RENDERS` renders, for the caller to drop from the window.
    pub fn next_render(&mut self) -> Vec<Arc<RenderImage>> {
        self.renders += 1;
        let renders = self.renders;
        let mut stale = Vec::new();
        self.live.retain(|_, (image, used)| {
            let keep = renders - *used < KEEP_RENDERS;
            if !keep {
                stale.push(image.clone());
            }
            keep
        });
        stale
    }

    /// The texture for `key`, made by `make` when missing, marked as used
    /// by this render.
    pub fn get(
        &mut self,
        key: K,
        make: impl FnOnce() -> Option<Arc<RenderImage>>,
    ) -> Option<Arc<RenderImage>> {
        let renders = self.renders;
        if let Some((image, used)) = self.live.get_mut(&key) {
            *used = renders;
            return Some(image.clone());
        }
        let image = make()?;
        self.live.insert(key, (image.clone(), renders));
        Some(image)
    }

    pub fn drain(&mut self) -> Vec<Arc<RenderImage>> {
        self.live.drain().map(|(_, (image, _))| image).collect()
    }
}

/// `image` shrunk to fit `TEXTURE_PX`.
pub fn screen_copy(image: &RgbaImage) -> RgbaImage {
    let (w, h) = image.dimensions();
    let long = w.max(h);
    if long <= TEXTURE_PX {
        return image.clone();
    }
    let k = TEXTURE_PX as f32 / long as f32;
    let fit = |s: u32| ((s as f32 * k).round() as u32).max(1);
    image::imageops::thumbnail(image, fit(w), fit(h))
}

/// GPUI draws images from BGRA bytes. Empty images have no texture.
pub fn texture(mut image: RgbaImage) -> Option<Arc<RenderImage>> {
    if image.width() == 0 || image.height() == 0 {
        return None;
    }
    for p in image.pixels_mut() {
        p.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel() -> Option<Arc<RenderImage>> {
        texture(RgbaImage::new(1, 1))
    }

    #[test]
    fn textures_outlive_their_last_use_by_three_renders() {
        let mut atlas = Atlas::default();
        assert!(atlas.next_render().is_empty());
        let first = atlas.get("a", pixel).unwrap();
        // Used again on render 2, so render 5 is the first that may drop it.
        atlas.next_render();
        assert!(Arc::ptr_eq(
            &atlas.get("a", || panic!("cached")).unwrap(),
            &first
        ));
        atlas.next_render();
        assert!(atlas.next_render().is_empty());
        let stale = atlas.next_render();
        assert_eq!(stale.len(), 1);
        assert!(Arc::ptr_eq(&stale[0], &first));
        assert!(atlas.drain().is_empty());
    }

    #[test]
    fn large_and_empty_images_get_bounded_or_no_textures() {
        let big = RgbaImage::new(TEXTURE_PX * 2, 100);
        assert_eq!(screen_copy(&big).dimensions(), (TEXTURE_PX, 50));
        assert!(texture(RgbaImage::new(0, 0)).is_none());
    }
}
