//! Frees GPU textures once the GPU is done with them. GPUI's atlas destroys a
//! texture as soon as its image is dropped, and the renderer waits for frame
//! N - 1 only after submitting frame N. So an image that leaves the screen
//! stays in the atlas for a few more renders.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, RenderImage};

const KEEP_RENDERS: u64 = 3;
/// On close no more renders come, so wait this long instead.
const RELEASE_DELAY: Duration = Duration::from_millis(250);

/// Images that left the screen, oldest first, each with the last render that
/// may have drawn it.
#[derive(Default)]
pub(super) struct Retired {
    images: VecDeque<(Arc<RenderImage>, u64)>,
    renders: u64,
}

impl Retired {
    pub(super) fn push(&mut self, image: Arc<RenderImage>) {
        self.images.push_back((image, self.renders));
    }

    /// Starts a render and returns the images to drop from the window.
    pub(super) fn next_render(&mut self) -> impl Iterator<Item = Arc<RenderImage>> + '_ {
        self.renders += 1;
        let done = self
            .images
            .partition_point(|(_, last)| last + KEEP_RENDERS <= self.renders);
        self.images.drain(..done).map(|(image, _)| image)
    }

    /// Frees everything after the viewer closed, with the images it still
    /// `shown`.
    pub(super) fn release(
        &mut self,
        shown: impl IntoIterator<Item = Arc<RenderImage>>,
        cx: &mut App,
    ) {
        let retired = self.images.drain(..).map(|(image, _)| image);
        let images: Vec<_> = retired.chain(shown).collect();
        after_last_frame(cx, |cx| {
            images.into_iter().for_each(|i| cx.drop_image(i, None))
        });
    }
}

/// Runs `free` once the GPU is done with the frame on screen.
pub(super) fn after_last_frame(cx: &mut App, free: impl FnOnce(&mut App) + 'static) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(RELEASE_DELAY).await;
        cx.update(free).ok();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_outlive_their_last_frame_by_three_renders() {
        let image = Arc::new(RenderImage::new([image::Frame::new(
            image::RgbaImage::new(1, 1),
        )]));
        let mut retired = Retired::default();
        assert_eq!(retired.next_render().count(), 0);
        retired.push(image.clone());
        assert_eq!(retired.next_render().count(), 0);
        assert_eq!(retired.next_render().count(), 0);
        assert!(retired.next_render().eq([image]));
        assert_eq!(retired.next_render().count(), 0);
    }
}
