//! GPU textures for the photo editor's magnifiers and labels. One that a
//! render didn't use is retired.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;

use gpui::{App, RenderImage};
use image::RgbaImage;

use crate::ui::preview::retired::Retired;

/// Long side of a texture. GPU atlases accept this much.
pub const TEXTURE_PX: u32 = 4096;

pub struct Atlas<K> {
    /// Each texture, and whether the current render used it.
    live: HashMap<K, (Arc<RenderImage>, bool)>,
    retired: Retired,
}

impl<K: Hash + Eq> Default for Atlas<K> {
    fn default() -> Self {
        Atlas {
            live: HashMap::new(),
            retired: Retired::default(),
        }
    }
}

impl<K: Hash + Eq> Atlas<K> {
    /// Starts a render and returns the textures to drop from the window.
    pub fn next_render(&mut self) -> impl Iterator<Item = Arc<RenderImage>> + '_ {
        self.live.retain(|_, (image, used)| {
            if !*used {
                self.retired.push(image.clone());
            }
            std::mem::take(used)
        });
        self.retired.next_render()
    }

    /// The texture for `key`, made by `make` when missing, marked as used
    /// by this render.
    pub fn get(
        &mut self,
        key: K,
        make: impl FnOnce() -> Option<Arc<RenderImage>>,
    ) -> Option<Arc<RenderImage>> {
        if let Some((image, used)) = self.live.get_mut(&key) {
            *used = true;
            return Some(image.clone());
        }
        let image = make()?;
        self.live.insert(key, (image.clone(), true));
        Some(image)
    }

    pub fn retire(&mut self, image: Arc<RenderImage>) {
        self.retired.push(image);
    }

    /// Frees everything after the photo closed, with the `picture` itself.
    pub fn release(&mut self, picture: Option<Arc<RenderImage>>, cx: &mut App) {
        let live = self.live.drain().map(|(_, (image, _))| image);
        self.retired.release(live.chain(picture), cx);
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
    fn textures_are_reused_until_a_render_skips_them() {
        let mut atlas = Atlas::default();
        assert_eq!(atlas.next_render().count(), 0);
        let first = atlas.get("a", pixel).unwrap();
        assert_eq!(atlas.next_render().count(), 0);
        let again = atlas.get("a", || panic!("cached")).unwrap();
        assert!(Arc::ptr_eq(&again, &first));
        // Render 3 skips it, so render 4 retires it and render 6 drops it.
        for _ in 3..=5 {
            assert_eq!(atlas.next_render().count(), 0);
        }
        assert!(atlas.next_render().eq([first]));
        assert!(!Arc::ptr_eq(&atlas.get("a", pixel).unwrap(), &again));
    }

    #[test]
    fn large_and_empty_images_get_bounded_or_no_textures() {
        let big = RgbaImage::new(TEXTURE_PX * 2, 100);
        assert_eq!(screen_copy(&big).dimensions(), (TEXTURE_PX, 50));
        assert!(texture(RgbaImage::new(0, 0)).is_none());
    }
}
