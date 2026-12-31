use super::*;
use std::ffi::OsStr;
use std::slice::from_ref;
use std::sync::atomic::{AtomicU32, Ordering};

/// A fresh folder under the temp dir, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("lark-settings-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn p(path: &str) -> PathBuf {
    PathBuf::from(path)
}

fn non_utf8() -> PathBuf {
    PathBuf::from(OsStr::from_bytes(b"/home/u/caf\xe9"))
}

#[test]
fn save_and_load_round_trip() {
    let s = Scratch::new();
    let file = s.0.join("lark/settings.json");
    assert_eq!(Settings::load(&file), Ok(None));

    let mut settings = Settings {
        remember_views: true,
        ..Settings::default()
    };
    settings.choose_scheme(Scheme::Kde("Nord".into()));
    settings.choose_scheme(Scheme::Kde("BreezeDark".into()));
    settings.toggle_favorite(&p("/home/u/Music"));
    settings.toggle_favorite(&non_utf8());
    settings.set_view(&p("/home/u/Pictures"), View::Columns);
    settings.set_view(&non_utf8(), View::List);
    settings.toggle_tag(&[p("/home/u/a.pdf"), non_utf8()], Tag::Urgent);
    settings.default_view = View::List;
    settings.listing.show_hidden = true;
    settings.listing.folders_first = false;
    settings.sort = Sort {
        key: SortKey::Modified,
        ascending: false,
    };
    settings.step_icon_size(3);
    settings.tab_panes = true;
    settings.translucent_window = false;
    settings.step_sidebar_width(-1);
    settings.show_storage = false;
    settings.scrolling = Scrolling {
        trackpad_speed: 150,
        momentum: false,
        wheel_lines: Some(5),
        smooth_wheel: false,
    };
    settings.set_shown("menu.rename", true, false);
    settings.set_shown("toolbar.views", false, true);
    settings.save_search(SavedSearch {
        label: "Big PDFs".into(),
        dir: non_utf8(),
        criteria: Criteria {
            kind: super::super::search::Kind::Pdf,
            min_size: "5 MB".into(),
            tags: [Tag::Work].into(),
            ..Criteria::default()
        },
    });
    settings.save(&file).unwrap();
    settings.scheme = Scheme::KdeGlobals;
    settings.save(&file).unwrap();

    assert_eq!(Settings::load(&file), Ok(Some(settings.clone())));
    let names: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().collect();
    assert_eq!(names.len(), 1, "no temp file left behind");
    let json = fs::read_to_string(&file).unwrap();
    assert!(json.contains("\"/home/u/Pictures\"") && json.contains("\"columns\""));
    assert!(json.contains("233"), "non-UTF-8 byte saved raw: {json}");
    assert!(json.contains("\"modified\"") && json.contains("\"icon_size\": 84"));
    assert!(json.contains("\"kde_globals\"") && !json.contains("\"dark\""));
    assert!(json.contains("\"sidebar_width\": 200") && json.contains("\"BreezeDark\""));
    assert!(json.contains("\"menu.rename\": false"));
}

#[test]
fn columns_save_per_folder_only_when_views_do() {
    use super::super::list_columns::Column;
    let s = Scratch::new();
    let file = s.0.join("settings.json");
    let mut settings = Settings::default();
    let mut wide = settings.columns(&p("/a")).clone();
    wide.resize(Column::Kind, 300., 300.);
    settings.set_columns(&p("/a"), wide.clone());
    assert_eq!(settings.columns(&p("/b")), &wide, "global while views are");

    settings.remember_views = true;
    let mut owner = wide.clone();
    owner.toggle(Column::Owner);
    settings.set_columns(&p("/a"), owner.clone());
    assert_eq!(settings.columns(&p("/a")), &owner);
    assert_eq!(settings.columns(&p("/b")), &wide, "others keep the global");

    settings.set_shortcut("new-folder", vec!["ctrl-alt-n".into()], &["ctrl-shift-n"]);
    settings.reopen_desks = false;
    settings.save(&file).unwrap();
    let loaded = Settings::load(&file).unwrap().unwrap();
    assert_eq!(loaded, settings);
    assert_eq!(loaded.columns(&p("/a")), &owner);
    assert_eq!(loaded.shortcuts()["new-folder"], ["ctrl-alt-n"]);

    settings.moved(&[(p("/a"), p("/c"))]);
    assert_eq!(settings.columns(&p("/c")), &owner, "follows a rename");
    settings.set_shortcut("new-folder", vec!["ctrl-shift-n".into()], &["ctrl-shift-n"]);
    assert!(settings.shortcuts().is_empty(), "defaults are forgotten");
}

#[test]
fn controls_keep_only_changes() {
    let mut settings = Settings::default();
    assert!(settings.shows("menu.copy", true) && !settings.shows("toolbar.views", false));
    settings.set_shown("toolbar.views", false, true);
    settings.set_shown("menu.copy", true, false);
    assert!(settings.shows("toolbar.views", false) && !settings.shows("menu.copy", true));
    settings.set_shown("menu.copy", true, true);
    assert_eq!(settings.controls.len(), 1, "default choices are forgotten");
}

#[test]
fn corrupt_file_is_reported_and_kept() {
    let s = Scratch::new();
    let file = s.0.join("settings.json");
    fs::write(&file, "{ not json").unwrap();
    assert!(Settings::load(&file).is_err());
    assert!(Settings::default().save(&file).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");
}

#[test]
fn missing_fields_default() {
    let s = Scratch::new();
    let file = s.0.join("settings.json");
    fs::write(&file, r#"{"dark": false}"#).unwrap();
    let settings = Settings::load(&file).unwrap().unwrap();
    assert_eq!(settings.scheme, Scheme::Daylight, "old dark flag migrates");
    assert_eq!(settings.view(&p("/any")), View::Icons);
    assert_eq!(settings.favorites(), &[] as &[PathBuf]);
    assert!(settings.listing.folders_first);
    let prefs = (
        settings.listing.show_hidden,
        settings.sort,
        settings.icon_size,
        settings.tab_panes,
        settings.translucent_window,
    );
    assert_eq!(prefs, (false, Sort::default(), 72, false, true));
    let sidebar = (
        settings.sidebar_width,
        settings.show_tags,
        settings.show_drives,
        settings.show_storage,
        settings.show_app_actions,
    );
    assert_eq!(sidebar, (208, true, true, true, true));
    assert_eq!(
        settings.scrolling,
        Scrolling {
            trackpad_speed: 100,
            momentum: true,
            wheel_lines: None,
            smooth_wheel: true,
        }
    );
    assert!(!settings.remember_views && settings.recent_kde().is_empty());
}

#[test]
fn older_translucency_keys_load_as_window_glass() {
    let s = Scratch::new();
    let file = s.0.join("settings.json");
    for key in ["translucent_sidebar", "translucent_window"] {
        fs::write(&file, format!(r#"{{"{key}":false}}"#)).unwrap();
        let mut settings = Settings::load(&file).unwrap().unwrap();
        assert!(settings.translucent_window, "{key}");

        settings.translucent_window = false;
        settings.save(&file).unwrap();
        let json = fs::read_to_string(&file).unwrap();
        assert!(json.contains(r#""window_glass": false"#));
        assert!(!json.contains(key));
        assert!(!Settings::load(&file).unwrap().unwrap().translucent_window);
    }
}

#[test]
fn kde_scheme_round_trips() {
    let s = Scratch::new();
    let file = s.0.join("settings.json");
    fs::write(&file, r#"{"scheme": {"kde": "Nord"}, "dark": true}"#).unwrap();
    let settings = Settings::load(&file).unwrap().unwrap();
    assert_eq!(
        settings.scheme,
        Scheme::Kde("Nord".into()),
        "scheme wins over dark"
    );
}

#[test]
fn views_are_global_unless_remembered() {
    let mut settings = Settings {
        remember_views: true,
        ..Settings::default()
    };
    settings.set_view(&p("/a"), View::Columns);
    settings.remember_views = false;
    assert!(settings.has_view(&p("/b")));
    settings.set_view(&p("/b"), View::List);
    assert_eq!(settings.view(&p("/a")), View::List, "global view wins");
    assert_eq!(settings.default_view, View::List);
    settings.remember_views = true;
    assert_eq!(settings.view(&p("/a")), View::Columns, "saved map kept");
    assert!(!settings.has_view(&p("/b")));
}

#[test]
fn recent_kde_schemes_move_to_front() {
    let mut settings = Settings::default();
    for id in ["A", "B", "C", "D", "E", "F", "B"] {
        settings.choose_scheme(Scheme::Kde(id.into()));
    }
    settings.choose_scheme(Scheme::Graphite);
    assert_eq!(settings.recent_kde(), ["B", "F", "E", "D", "C"]);
    assert_eq!(settings.scheme, Scheme::Graphite);
}

#[test]
fn sidebar_width_stays_in_range() {
    let s = Scratch::new();
    let file = s.0.join("settings.json");
    fs::write(&file, r#"{"sidebar_width": 12}"#).unwrap();
    let mut settings = Settings::load(&file).unwrap().unwrap();
    assert_eq!(settings.sidebar_width, *SIDEBAR_WIDTHS.start());
    assert!(!settings.step_sidebar_width(-1));
    assert!(settings.step_sidebar_width(100));
    assert_eq!(settings.sidebar_width, *SIDEBAR_WIDTHS.end());
}

#[test]
fn default_view_applies_to_unsaved_folders() {
    let mut settings = Settings {
        remember_views: true,
        ..Settings::default()
    };
    settings.set_view(&p("/a"), View::Columns);
    settings.default_view = View::List;
    assert_eq!(settings.view(&p("/a")), View::Columns);
    assert_eq!(settings.view(&p("/b")), View::List);
}

#[test]
fn icon_size_stays_in_range() {
    let s = Scratch::new();
    let file = s.0.join("settings.json");
    fs::write(&file, r#"{"icon_size": 9000}"#).unwrap();
    let mut settings = Settings::load(&file).unwrap().unwrap();
    assert_eq!(settings.icon_size, *ICON_SIZES.end());
    assert!(!settings.step_icon_size(1));
    assert!(settings.step_icon_size(-100));
    assert_eq!(settings.icon_size, *ICON_SIZES.start());
}

#[test]
fn favorites_toggle() {
    let mut settings = Settings::default();
    assert!(settings.toggle_favorite(&p("/a")));
    assert!(settings.toggle_favorite(&p("/b")));
    assert!(!settings.toggle_favorite(&p("/a")));
    assert_eq!(settings.favorites(), &[p("/b")]);
}

#[test]
fn pin_inserts_new_folders_in_place_and_never_duplicates() {
    let mut settings = Settings::default();
    assert_eq!(settings.pin_favorites(&[p("/a"), p("/a")], None), 1);
    assert_eq!(settings.pin_favorites(&[p("/c")], Some(&p("/gone"))), 1);
    assert_eq!(
        settings.pin_favorites(&[p("/b"), p("/c"), p("/d")], Some(&p("/c"))),
        2
    );
    assert_eq!(settings.favorites(), &[p("/a"), p("/b"), p("/d"), p("/c")]);
    assert_eq!(settings.pin_favorites(&[p("/a")], None), 0, "no unpin");
    assert_eq!(settings.favorites().len(), 4);
}

#[test]
fn tags_toggle_together_and_query_across_folders() {
    let mut settings = Settings::default();
    let (a, b) = (p("/x/a"), p("/y/b"));
    settings.toggle_tag(from_ref(&a), Tag::Work);
    assert!(
        settings.toggle_tag(&[a.clone(), b.clone()], Tag::Work),
        "mixed adds"
    );
    assert_eq!(settings.tagged(Tag::Work).collect::<Vec<_>>(), [&*a, &*b]);
    settings.toggle_tag(from_ref(&b), Tag::Ideas);
    assert_eq!(
        settings.tags(&b).collect::<Vec<_>>(),
        [Tag::Ideas, Tag::Work]
    );

    assert!(
        !settings.toggle_tag(&[a.clone(), b.clone()], Tag::Work),
        "all remove"
    );
    assert!(!settings.has_tag(&a, Tag::Work));
    assert_eq!(settings.tags.len(), 1, "empty tag sets dropped");
    assert_eq!(settings.tagged(Tag::Ideas).collect::<Vec<_>>(), [&*b]);
}

#[test]
fn moves_carry_descendants_only() {
    let mut settings = Settings {
        remember_views: true,
        ..Settings::default()
    };
    for path in ["/h/a", "/h/a/sub/f.txt", "/h/ab", "/h/b"] {
        settings.toggle_tag(&[p(path)], Tag::Print);
        settings.set_view(&p(path), View::List);
    }
    settings.toggle_favorite(&p("/h/a/sub"));
    settings.toggle_favorite(&p("/h/b/sub"));
    settings.set_view(&p("/h/b"), View::Columns);

    settings.moved(&[(p("/h/a"), p("/h/b"))]);

    let tagged: Vec<_> = settings.tagged(Tag::Print).collect();
    assert_eq!(
        tagged,
        [
            Path::new("/h/ab"),
            Path::new("/h/b"),
            Path::new("/h/b/sub/f.txt")
        ]
    );
    assert_eq!(
        settings.view(&p("/h/b")),
        View::List,
        "moved entry replaces stale one"
    );
    assert_eq!(settings.view(&p("/h/a")), View::Icons);
    assert_eq!(settings.favorites(), &[p("/h/b/sub")]);

    settings.moved(&[(p("/h/b/sub/f.txt"), non_utf8())]);
    assert!(settings.has_tag(&non_utf8(), Tag::Print));
}

#[test]
fn swaps_keep_both_items_settings() {
    let mut settings = Settings {
        remember_views: true,
        ..Settings::default()
    };
    settings.toggle_tag(&[p("/h/a")], Tag::Print);
    settings.toggle_tag(&[p("/h/a/f.txt")], Tag::Work);
    settings.toggle_tag(&[p("/h/b")], Tag::Ideas);
    settings.set_view(&p("/h/a"), View::List);
    settings.set_view(&p("/h/b"), View::Columns);
    settings.toggle_favorite(&p("/h/b"));

    settings.moved(&[(p("/h/a"), p("/h/b")), (p("/h/b"), p("/h/a"))]);

    assert!(settings.has_tag(&p("/h/b"), Tag::Print));
    assert!(settings.has_tag(&p("/h/b/f.txt"), Tag::Work));
    assert!(settings.has_tag(&p("/h/a"), Tag::Ideas));
    assert_eq!(settings.tags.len(), 3);
    assert_eq!(settings.view(&p("/h/b")), View::List);
    assert_eq!(settings.view(&p("/h/a")), View::Columns);
    assert_eq!(settings.favorites(), &[p("/h/a")]);
}

#[test]
fn tags_keep_their_colors() {
    let colors: Vec<_> = Tag::ALL.iter().map(|t| (t.name(), t.color())).collect();
    assert_eq!(
        colors,
        [
            ("Urgent", 0xe5484d),
            ("Print", 0xf59e0b),
            ("Ideas", 0xe2c03a),
            ("Portfolio", 0x30a46c),
            ("Work", 0x2f7fd8),
            ("Personal", 0x8e4ec6),
        ]
    );
    assert!(config_file().unwrap().ends_with("lark/settings.json"));
}
