//! Decoded thumbnails of one pane. Each takes up to 150 KB, twice over with
//! its copy on the GPU, so scrolling a long photo folder keeps only those
//! seen last.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    App, AppContext, Context, Entity, ImageCache, ImageCacheError, RenderImage, Resource,
    RetainAllImageCache, Window,
};

/// Thumbnails kept, about 50 MB of pictures. More only while they are all on
/// screen.
const KEEP: usize = 512;

pub(in crate::ui) struct ThumbCache {
    images: Entity<RetainAllImageCache>,
    /// The frame each picture was last drawn in.
    drawn: HashMap<Resource, u64>,
    frame: u64,
}

impl ThumbCache {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let images = RetainAllImageCache::new(cx);
        cx.new(|_| ThumbCache {
            images,
            drawn: HashMap::new(),
            frame: 0,
        })
    }

    /// Call before each frame that draws from the cache. Drops the pictures
    /// drawn longest ago, never those of the last frame.
    pub fn begin_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let excess = self.drawn.len().saturating_sub(KEEP);
        if excess > 0 {
            let mut old: Vec<_> = self
                .drawn
                .iter()
                .filter(|&(_, &frame)| frame < self.frame)
                .map(|(picture, &frame)| (frame, picture.clone()))
                .collect();
            old.sort_by_key(|&(frame, _)| frame);
            old.truncate(excess);
            self.images.update(cx, |images, cx| {
                for (_, picture) in &old {
                    self.drawn.remove(picture);
                    images.remove(picture, window, cx);
                }
            });
        }
        self.frame += 1;
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drawn.clear();
        self.images
            .update(cx, |images, cx| images.clear(window, cx));
    }
}

impl ImageCache for ThumbCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.drawn.insert(resource.clone(), self.frame);
        self.images
            .update(cx, |images, cx| images.load(resource, window, cx))
    }
}
