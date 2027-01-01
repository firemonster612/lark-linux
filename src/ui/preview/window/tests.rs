use gpui::{point, TestAppContext, VisualTestContext};

use super::*;
use crate::ui::test_window;

const AREA: (f32, f32) = (900., 640.);

#[test]
fn pictures_fill_the_room_between_the_strip_and_the_caption() {
    let wide = fitted(room(AREA, 0.), 16. / 9., 0.);
    assert_eq!((wide.x, wide.width), (INSET, 876.));
    assert_eq!(wide.height, 492.75);
    // As much over it as under it, strip and caption aside.
    assert_eq!(wide.y - STRIP, AREA.1 - CAPTION - (wide.y + wide.height));
    let tall = fitted(room(AREA, 0.), 0.5, 0.);
    assert_eq!((tall.y, tall.height), (STRIP, 556.));
    assert_eq!(fitted(room(AREA, TOOLS), 0.5, 0.).y, STRIP + TOOLS);
}

#[test]
fn a_video_keeps_its_aspect_above_its_bar() {
    for aspect in [0.5, 1., 16. / 9., 3.] {
        let room = room(AREA, 0.);
        let frame = fitted(room, aspect, BAR_H);
        let seen = frame.width / (frame.height - BAR_H);
        assert!((seen - aspect).abs() < 0.001, "{aspect}: {seen}");
        assert!(frame.height <= room.height + 0.01 && frame.width <= room.width);
    }
}

#[test]
fn clicking_next_gives_the_viewer_the_keys_so_delete_keeps_the_file() {
    if !test_window::alone("ui::preview::window::tests::clicking_next_gives_the_viewer_the_keys_so_delete_keeps_the_file") {
        return;
    }
    let names = ["a.txt", "b.txt", "c.txt"];
    let dir = test_window::folder(&names);
    let files = names.map(|name| dir.join(name));
    let here = || files.iter().filter(|file| file.exists()).count();
    let mut app = TestAppContext::single();
    let (browser, folder) = test_window::open(&mut app, dir);
    browser.update(folder, |browser, cx| browser.toggle_preview(cx));
    folder.run_until_parked();
    let handle = folder.update(|window, cx| {
        let mut all = cx.windows().into_iter();
        all.find(|other| *other != window.window_handle()).unwrap()
    });
    let preview = &mut VisualTestContext::from_window(handle, folder);
    assert_eq!(preview.window_title().as_deref(), Some("a.txt"));

    let size = preview.update(|window, _| window.viewport_size());
    let next = point(size.width - px(INSET), size.height - px(CAPTION / 2.));
    preview.simulate_click(next, Default::default());
    assert_eq!(preview.window_title().as_deref(), Some("b.txt"));
    preview.simulate_keystrokes("delete");
    assert_eq!(here(), 3, "Delete reached the folder");

    // Escape hands the keys back, and then Delete means the file.
    preview.simulate_keystrokes("escape delete");
    assert_eq!(here(), 2);
    assert!(!files[1].exists());
}
