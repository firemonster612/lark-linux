use super::*;

fn entry(name: &str, is_dir: bool) -> Entry {
    Entry {
        name: name.into(),
        path: PathBuf::from("/d").join(name),
        is_dir,
        size: name.len() as u64,
        modified: None,
    }
}

fn listing(names: &[&str]) -> Listing {
    Listing {
        entries: names
            .iter()
            .map(|n| entry(n, !n.contains('.') || n.starts_with('.')))
            .collect(),
        free_bytes: None,
    }
}

fn names(p: &Pane) -> Vec<&str> {
    p.visible
        .iter()
        .map(|&ix| p.entry(ix).name.as_str())
        .collect()
}

fn selected(p: &Pane) -> Vec<&str> {
    p.selected_entries()
        .iter()
        .map(|e| e.name.as_str())
        .collect()
}

fn loaded_pane(names: &[&str]) -> Pane {
    let mut p = Pane::new("/d".into(), Pick::Nothing);
    p.loaded(0, Ok(listing(names)), Display::default());
    p
}

#[test]
fn recent_defaults_to_xbel_order_and_uses_its_own_sort_override() {
    let mut pane = loaded_pane(&["z-last-opened", "a-first-opened"]);
    pane.dir = super::super::recent::location();
    pane.refresh(Display::default());
    assert_eq!(pane.visible, [0, 1]);
    pane.recent_sort = Some(Sort::default());
    pane.refresh(Display::default());
    assert_eq!(pane.visible, [1, 0]);
}

#[test]
fn folders_first_hidden_and_filter() {
    let mut p = loaded_pane(&["b.txt", "Zed", "a.txt", ".git", "alpha"]);
    assert_eq!(names(&p), ["alpha", "Zed", "a.txt", "b.txt"]);
    p.refresh(Display {
        listing: ListingOptions {
            show_hidden: true,
            ..Default::default()
        },
        ..Display::default()
    });
    assert_eq!(names(&p), [".git", "alpha", "Zed", "a.txt", "b.txt"]);
    p.set_filter("A".into(), Display::default());
    assert_eq!(names(&p), ["alpha", "a.txt"]);
}

#[test]
fn filter_drops_hidden_selection() {
    let mut p = loaded_pane(&["a.txt", "b.txt"]);
    p.select_all();
    p.set_filter("b".into(), Display::default());
    assert_eq!(selected(&p), ["b.txt"]);
    assert_eq!(p.lead_entry().unwrap().name, "b.txt");
}

#[test]
fn clearing_a_filter_restores_paths_after_a_relist() {
    let mut p = loaded_pane(&["a.txt", "b.txt"]);
    p.move_to(1, false);
    p.set_filter("a".into(), Display::default());
    p.relist(
        listing(&["b.txt", "a.txt"]),
        vec![None; 2],
        Display::default(),
    );
    p.set_filter(String::new(), Display::default());
    assert_eq!(selected(&p), ["b.txt"]);
}

#[test]
fn clearing_a_filter_restores_the_original_lead_and_anchor() {
    let display = Display::default();
    let mut p = loaded_pane(&["gamma.txt", "beta.txt", "alpha.txt"]);
    p.move_to(0, false);
    p.move_to(1, true);
    p.set_filter("gamma".into(), display);
    p.relist(
        listing(&["alpha.txt", "gamma.txt", "beta.txt"]),
        vec![None; 3],
        display,
    );
    p.set_filter(String::new(), display);
    assert_eq!(selected(&p), ["alpha.txt", "beta.txt"]);
    assert_eq!(p.lead_entry().unwrap().name, "beta.txt");
    assert_eq!(p.entry(p.anchor.unwrap()).name, "alpha.txt");
}

#[test]
fn picking_a_file_keeps_everywhere_results_visible() {
    let display = Display::default();
    let mut p = loaded_pane(&["alpha.txt", "beta.txt"]);
    p.filter = "txt".into();
    p.home_search = Some(Arc::new(()));
    let path = PathBuf::from("/d/beta.txt");
    assert!(p.pick_field_file(&path, display));
    assert_eq!(names(&p), ["alpha.txt", "beta.txt"]);
    assert_eq!(p.lead_path(), Some(path));
}

#[test]
fn keyboard_and_mouse_selection() {
    let mut p = loaded_pane(&["a.txt", "b.txt", "c.txt", "d.txt"]);
    p.move_by(1, false);
    assert_eq!(selected(&p), ["a.txt"]);
    p.move_by(2, true);
    assert_eq!(selected(&p), ["a.txt", "b.txt", "c.txt"]);
    p.move_by(10, false);
    assert_eq!(selected(&p), ["d.txt"]);
    p.click(1, true, false);
    assert_eq!(selected(&p), ["b.txt", "d.txt"]);
    p.click(2, false, true);
    assert_eq!(selected(&p), ["b.txt", "c.txt"]);
    p.click(0, false, false);
    assert_eq!(selected(&p), ["a.txt"]);
}

#[test]
fn press_defers_selection_so_drags_carry_what_was_selected() {
    let mut p = loaded_pane(&["a.txt", "b.txt", "c.txt", "d.txt"]);
    p.click(0, false, false);
    p.click(2, false, true);
    let abc = ["/d/a.txt", "/d/b.txt", "/d/c.txt"].map(PathBuf::from);

    assert!(
        !p.press(1, false, false),
        "plain press on a selected entry waits"
    );
    let drag = |p: &Pane, pos: usize| -> Vec<PathBuf> {
        let grabbed = p.entry(p.visible[pos]).clone();
        p.drag_entries(&grabbed)
            .into_iter()
            .map(|e| e.path)
            .collect()
    };
    assert_eq!(drag(&p, 1), abc);
    assert!(!p.press(3, false, true), "Shift press waits for the click");
    assert!(!p.press(3, true, false), "Ctrl press waits for the click");
    assert_eq!(selected(&p), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(drag(&p, 3), [PathBuf::from("/d/d.txt")]);

    p.click(1, false, false);
    assert_eq!(selected(&p), ["b.txt"], "the click then selects");
    assert!(
        p.press(3, false, false),
        "plain press on an unselected entry selects"
    );
    assert_eq!(selected(&p), ["d.txt"]);
}

#[test]
fn history_restores_selection_and_scroll() {
    let mut p = loaded_pane(&["Pictures", "notes.txt"]);
    p.click(0, false, false);
    let g = p.navigate("/d/Pictures".into(), Pick::Nothing, 7);
    p.loaded(g, Ok(listing(&["x.png"])), Display::default());
    assert!(p.can_go_back() && !p.can_go_forward());

    let g = p.go_back(0).unwrap();
    assert_eq!(p.dir, PathBuf::from("/d"));
    let scroll = p.loaded(
        g,
        Ok(listing(&["Pictures", "notes.txt"])),
        Display::default(),
    );
    assert_eq!(scroll, Some(7));
    assert_eq!(selected(&p), ["Pictures"]);

    let g = p.go_forward(7).unwrap();
    assert_eq!(p.dir, PathBuf::from("/d/Pictures"));
    p.loaded(g, Ok(listing(&["x.png"])), Display::default());
    p.go_back(0);
    p.navigate("/elsewhere".into(), Pick::Nothing, 0);
    assert!(!p.can_go_forward());
}

#[test]
fn up_selects_the_folder_left_and_stale_loads_are_ignored() {
    let mut p = Pane::new("/d/Pictures".into(), Pick::Nothing);
    let first = p.go_up(0).unwrap();
    let second = p.navigate("/other".into(), Pick::Nothing, 0);
    assert_eq!(
        p.loaded(first, Ok(listing(&["Pictures"])), Display::default()),
        None
    );
    assert_eq!(p.status, Status::Loading);
    p.go_back(0);
    let g = p.generation();
    assert_ne!(g, second);
    p.loaded(g, Ok(listing(&["Pictures"])), Display::default());
    let mut p2 = Pane::new("/d/Pictures".into(), Pick::Nothing);
    let g = p2.go_up(0).unwrap();
    p2.loaded(g, Ok(listing(&["Pictures", "x.txt"])), Display::default());
    assert_eq!(selected(&p2), ["Pictures"]);
}

#[test]
fn search_survives_reload_and_filter_but_not_navigation() {
    let mut p = loaded_pane(&["a.txt", "b.md"]);
    let before = p.generation();
    p.start_search(Criteria::named("a"));
    assert!(p.generation() > before && p.home_search.is_some());
    let first = Arc::downgrade(p.search.as_ref().unwrap());
    p.reload(0);
    assert_eq!(first.strong_count(), 0, "reload cancels the running scan");
    assert_eq!(p.search.as_deref(), Some(&Criteria::named("a")));
    let g = p.generation();
    p.loaded(g, Ok(listing(&["a.txt", "ab.txt"])), Display::default());
    p.set_filter("ab".into(), Display::default());
    assert_eq!(p.generation(), g, "filtering results never rescans");
    assert_eq!(names(&p), ["ab.txt"]);
    p.navigate("/other".into(), Pick::Nothing, 0);
    assert!(p.search.is_none() && p.home_search.is_none());
    p.go_back(0);
    assert!(p.search.is_none(), "Back shows the folder");
}

#[test]
fn ending_a_search_shows_the_folder_without_leftover_text() {
    let mut p = loaded_pane(&["a.txt", "b.md"]);
    p.start_search(Criteria::named("a"));
    let g = p.generation();
    p.loaded(g, Ok(listing(&["a.txt", "ab.txt"])), Display::default());
    p.set_filter("ab".into(), Display::default());
    p.end_search();
    assert!(p.search.is_none() && p.home_search.is_none() && p.filter.is_empty());
    let g = p.generation();
    p.loaded(g, Ok(listing(&["a.txt", "b.md"])), Display::default());
    assert_eq!(names(&p), ["a.txt", "b.md"]);
    p.reload(0);
    assert!(
        p.search.is_none() && p.home_search.is_none(),
        "reload keeps it ended"
    );
}

#[test]
fn failed_load_keeps_the_message() {
    let mut p = Pane::new("/root".into(), Pick::Nothing);
    p.loaded(0, Err("No permission".into()), Display::default());
    assert_eq!(p.status, Status::Failed("No permission".into()));
}

#[test]
fn reload_before_a_successful_load_still_selects_the_picked_path() {
    let mut p = Pane::new("/d".into(), Pick::Path("/d/b.txt".into()));
    let g = p.reload(0);
    assert_eq!(p.lasting_selection(), [PathBuf::from("/d/b.txt")]);
    p.loaded(g, Err("No permission".into()), Display::default());
    let g = p.reload(0);
    p.loaded(g, Ok(listing(&["a.txt", "b.txt"])), Display::default());
    assert_eq!(selected(&p), ["b.txt"]);
}

#[test]
fn reload_keeps_the_rest_of_a_selection_whose_file_is_gone() {
    let mut p = loaded_pane(&["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);
    p.click(0, false, false);
    p.click(2, true, false);
    p.click(4, true, false);
    p.lead = Some(2);
    let g = p.reload(0);
    let left = listing(&["b.txt", "c.txt", "d.txt", "e.txt"]);
    p.loaded(g, Ok(left), Display::default());
    assert_eq!(selected(&p), ["c.txt", "e.txt"]);
    assert_eq!(p.lead_entry().unwrap().name, "c.txt");
}

#[test]
fn reload_keeps_a_selection_under_a_filter() {
    let mut p = loaded_pane(&["a.txt", "b.txt", "c.txt", "d.md"]);
    p.set_filter("txt".into(), Display::default());
    p.select_all();
    let g = p.reload(0);
    let left = listing(&["b.txt", "c.txt", "d.md"]);
    p.loaded(g, Ok(left), Display::default());
    assert_eq!(selected(&p), ["b.txt", "c.txt"]);
}

#[test]
fn a_new_pick_replaces_the_selection_of_an_unfinished_reload() {
    let mut p = loaded_pane(&["a.txt", "b.txt"]);
    p.click(0, false, false);
    p.reload(0);
    let g = p.reload_selecting(Pick::Paths(vec!["/d/new.txt".into()]), 0);
    let files = listing(&["a.txt", "b.txt", "new.txt"]);
    p.loaded(g, Ok(files), Display::default());
    assert_eq!(selected(&p), ["new.txt"]);
}

#[test]
fn reload_selects_every_picked_path_that_is_shown() {
    let mut p = loaded_pane(&["a.txt", "b.txt", "c.txt", ".hidden"]);
    p.set_filter("t".into(), Display::default());
    let pick = ["c.txt", "a.txt", ".hidden", "gone.txt"].map(|n| PathBuf::from("/d").join(n));
    let g = p.reload_selecting(Pick::Paths(pick.to_vec()), 3);
    let scroll = p.loaded(
        g,
        Ok(listing(&["a.txt", "b.txt", "c.txt", ".hidden"])),
        Display::default(),
    );
    assert_eq!(scroll, Some(3));
    assert_eq!(p.filter, "t");
    assert_eq!(selected(&p), ["a.txt", "c.txt"]);
    assert_eq!(p.lead_entry().unwrap().name, "a.txt");
}

#[test]
fn sorts_by_size_descending_with_folders_first() {
    let mut p = loaded_pane(&["dir", "aaaa.txt", "b.txt"]);
    p.refresh(Display {
        listing: ListingOptions::default(),
        sort: Sort {
            key: SortKey::Size,
            ascending: false,
        },
    });
    assert_eq!(names(&p), ["dir", "aaaa.txt", "b.txt"]);
}

#[test]
fn relist_keeps_filter_and_selection_of_entries_that_remain() {
    let mut p = loaded_pane(&["a.txt", "b.txt", "c.txt", "d.md"]);
    p.set_filter("txt".into(), Display::default());
    p.move_to(1, false);
    p.move_to(2, true);
    let generation = p.generation();

    // b.txt is gone and a new file sorts first, shifting every index.
    let fresh = listing(&["0.txt", "a.txt", "c.txt", "d.md"]);
    p.relist(fresh, vec![None; 4], Display::default());
    assert_eq!(p.generation(), generation);
    assert_eq!(p.filter, "txt");
    assert_eq!(names(&p), ["0.txt", "a.txt", "c.txt"]);
    assert_eq!(selected(&p), ["c.txt"]);
    assert_eq!(p.lead_entry().unwrap().name, "c.txt");
    assert_eq!(p.counts.len(), 4);
}

#[test]
fn mixed_sort_uses_the_same_keys_for_files_and_folders() {
    let mut entries = vec![
        entry("z.mp3", true),
        entry("a.jpg", false),
        entry("m.unknown", false),
    ];
    for (e, value) in entries.iter_mut().zip([2, 1, 3]) {
        e.size = value;
        e.modified = Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(value));
    }
    let mut display = Display::default();
    display.listing.folders_first = false;
    for (key, mut expected) in [
        (SortKey::Name, [1, 2, 0]),
        (SortKey::Size, [1, 0, 2]),
        (SortKey::Modified, [1, 0, 2]),
        (SortKey::Kind, [2, 0, 1]),
    ] {
        display.sort = Sort {
            key,
            ascending: true,
        };
        assert_eq!(visible_order(&entries, display, ""), expected, "{key:?}");
        display.sort.ascending = false;
        expected.reverse();
        assert_eq!(visible_order(&entries, display, ""), expected, "{key:?}");
    }
}
