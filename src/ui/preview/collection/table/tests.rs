use super::*;
use std::io::Write;

use lark::archive::Progress;

fn names(table: &Table) -> Vec<&str> {
    table.rows.iter().map(|r| r.cells[0].as_str()).collect()
}

#[test]
fn records_handle_quotes_blank_lines_and_crlf() {
    let text = "a,b\r\n\"x, y\",\"say \"\"hi\"\"\"\n\n\"two\nlines\",3";
    assert_eq!(
        records(text, ','),
        [
            vec!["a", "b"],
            vec!["x, y", "say \"hi\""],
            vec!["two lines", "3"]
        ]
    );
    assert_eq!(records("a\tb\n", '\t'), [vec!["a", "b"]]);
}

#[test]
fn csv_sorts_numbers_by_value_and_flips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.csv");
    fs::write(&path, "name,n\nb,10\na,9\nc\n").unwrap();
    let mut t = table(&path).unwrap();
    assert_eq!(t.columns.len(), 2);
    assert_eq!(names(&t), ["b", "a", "c"]);
    assert_eq!(t.rows[2].cells, ["c", ""]);
    t.sort_by(1);
    assert_eq!(names(&t), ["a", "b", "c"]);
    t.sort_by(1);
    assert_eq!(t.sort, Some((1, true)));
    assert_eq!(names(&t), ["c", "b", "a"]);
}

#[test]
fn folder_hides_dotfiles_keeps_folders_first_and_never_opens_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("zeta")).unwrap();
    fs::write(root.join("alpha.txt"), "12345").unwrap();
    fs::write(root.join(".secret"), "").unwrap();
    std::os::unix::fs::symlink(root.join("zeta"), root.join("link")).unwrap();

    let t = folder(root, ListingOptions::default()).unwrap();
    assert_eq!(names(&t), ["zeta", "alpha.txt", "link"]);
    assert_eq!(
        t.rows[0].mark,
        Mark::Folder(Place::Folder(root.join("zeta")))
    );
    assert_eq!(t.rows[2].mark, Mark::Link);
    let options = ListingOptions {
        show_hidden: true,
        folders_first: false,
    };
    let mut mixed = folder(root, options).unwrap();
    assert_eq!(names(&mixed), [".secret", "alpha.txt", "link", "zeta"]);
    mixed.sort_by(0);
    assert_eq!(names(&mixed), ["zeta", "link", "alpha.txt", ".secret"]);

    let place = Place::Folder(root.join("zeta"));
    assert_eq!(place.up(root), Some(Place::Folder(root.into())));
    assert_eq!(Place::Folder(root.into()).up(root), None);
}

#[test]
fn archive_descends_and_climbs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for name in [
        "top.txt",
        "docs/inner/deep.txt",
        "docs/.hidden",
        "docs/b.txt",
    ] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(b"data").unwrap();
    }
    zip.finish().unwrap();

    let root = Place::root(&path, false);
    let (top, items) = load(
        &path,
        &root,
        None,
        ListingOptions::default(),
        &Progress::default(),
    )
    .unwrap();
    assert_eq!(names(&top), ["docs", "top.txt"]);
    let Mark::Folder(docs) = top.rows[0].mark.clone() else {
        panic!("docs is a folder")
    };
    let (inside, items) = load(
        &path,
        &docs,
        items,
        ListingOptions::default(),
        &Progress::default(),
    )
    .unwrap();
    assert_eq!(names(&inside), ["inner", "b.txt"]);
    let options = ListingOptions {
        folders_first: false,
        ..Default::default()
    };
    let (mixed, _) = load(&path, &docs, items, options, &Progress::default()).unwrap();
    assert_eq!(names(&mixed), ["b.txt", "inner"]);
    assert_eq!(docs.label(&path), "a.zip/docs");
    assert_eq!(docs.up(&path), Some(root));
}
