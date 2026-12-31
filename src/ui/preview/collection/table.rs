//! The rows a collection preview shows: a folder, one folder of an archive,
//! or a CSV/TSV file. Everything here blocks, so call it from a worker. Every
//! read is bounded and nothing follows a symlink.

use std::cmp::Ordering;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lark::archive::{self, Item, Kind};

use crate::browse::format;
use crate::browse::view::ListingOptions;

/// Rows past this are left out and the table says so.
pub const MAX_ROWS: usize = 10_000;
const MAX_TABLE_BYTES: u64 = 4 << 20;
const MAX_COLUMNS: usize = 64;
const MAX_CELL_CHARS: usize = 200;
/// Rows measured to size CSV columns.
const MEASURED_ROWS: usize = 200;

/// What the preview is showing.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Folder(PathBuf),
    /// A folder inside the archive, "" for the top.
    Archive(String),
    Table,
}

impl Place {
    /// The place that `path` previews first.
    pub fn root(path: &Path, is_dir: bool) -> Place {
        if is_dir {
            Place::Folder(path.to_path_buf())
        } else if archive::Format::of(path).is_some() {
            Place::Archive(String::new())
        } else {
            Place::Table
        }
    }

    /// One level up, never above the previewed `root`.
    pub fn up(&self, root: &Path) -> Option<Place> {
        match self {
            Place::Folder(dir) if dir != root => dir.parent().map(|p| Place::Folder(p.into())),
            Place::Archive(folder) if !folder.is_empty() => Some(Place::Archive(
                folder.rsplit_once('/').map_or("", |(up, _)| up).into(),
            )),
            _ => None,
        }
    }

    /// Where this is, starting at the previewed item's name.
    pub fn label(&self, root: &Path) -> String {
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        let inner = match self {
            Place::Folder(dir) => dir.strip_prefix(root).unwrap_or(dir).display().to_string(),
            Place::Archive(folder) => folder.clone(),
            Place::Table => String::new(),
        };
        if inner.is_empty() {
            name
        } else {
            format!("{name}/{inner}")
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// A CSV row.
    None,
    File,
    Link,
    Folder(Place),
}

#[derive(Clone, Debug, PartialEq)]
enum Key {
    Num(f64),
    Text(String),
}

impl Key {
    fn text(s: &str) -> Key {
        Key::Text(s.to_lowercase())
    }

    /// A number when the cell reads as one, so numeric columns sort by value.
    fn cell(s: &str) -> Key {
        s.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map_or_else(|| Key::text(s), Key::Num)
    }

    fn cmp(&self, other: &Key) -> Ordering {
        match (self, other) {
            (Key::Num(a), Key::Num(b)) => a.total_cmp(b),
            (Key::Text(a), Key::Text(b)) => a.cmp(b),
            (Key::Num(_), Key::Text(_)) => Ordering::Less,
            (Key::Text(_), Key::Num(_)) => Ordering::Greater,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub cells: Vec<String>,
    keys: Vec<Key>,
    pub mark: Mark,
}

#[derive(Clone, Debug)]
pub struct Column {
    pub title: String,
    /// The narrowest it gets. The first column grows to fill the table.
    pub width: f32,
}

#[derive(Clone, Debug)]
pub struct Table {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// Rows or bytes past the limits were left out.
    pub truncated: bool,
    /// The sorted column and whether it's descending. `None` keeps file order.
    pub sort: Option<(usize, bool)>,
    /// The rows are files and folders, shown with an icon before the name.
    pub listing: Option<ListingOptions>,
}

impl Table {
    /// Sorts by `column`, or flips the order when it's sorted already.
    pub fn sort_by(&mut self, column: usize) {
        let descending = self.sort == Some((column, false));
        self.sort = Some((column, descending));
        self.rows.sort_by(|a, b| {
            if self.listing.is_some_and(|options| options.folders_first) {
                let folder = |r: &Row| matches!(r.mark, Mark::Folder(_));
                let group = folder(b).cmp(&folder(a));
                if !group.is_eq() {
                    return group;
                }
            }
            let order = match (a.keys.get(column), b.keys.get(column)) {
                (Some(x), Some(y)) => x.cmp(y),
                (x, y) => x.is_some().cmp(&y.is_some()),
            };
            if descending {
                order.reverse()
            } else {
                order
            }
        });
    }

    pub fn width(&self) -> f32 {
        self.columns.iter().map(|c| c.width).sum()
    }
}

/// An archive's whole listing, shared between the folders shown from it.
pub type Items = Arc<[Item]>;

/// The rows for `place`. Archive listings are read once and handed back to
/// be reused for later folders of the same archive.
pub fn load(
    path: &Path,
    place: &Place,
    items: Option<Items>,
    options: ListingOptions,
) -> Result<(Table, Option<Items>), String> {
    match place {
        Place::Folder(dir) => Ok((folder(dir, options)?, None)),
        Place::Archive(inside) => {
            let items = match items {
                Some(items) => items,
                None => archive::list(path).map_err(|e| e.to_string())?.into(),
            };
            Ok((archive_folder(&items, inside, options), Some(items)))
        }
        Place::Table => Ok((table(path)?, None)),
    }
}

fn columns(spec: &[(&str, f32)]) -> Vec<Column> {
    spec.iter()
        .map(|&(title, width)| Column {
            title: title.into(),
            width,
        })
        .collect()
}

fn named(rows: Vec<Row>, columns: Vec<Column>, truncated: bool, options: ListingOptions) -> Table {
    let mut table = Table {
        columns,
        rows,
        truncated,
        sort: None,
        listing: Some(options),
    };
    table.sort_by(0);
    table
}

fn folder(dir: &Path, options: ListingOptions) -> Result<Table, String> {
    let read = fs::read_dir(dir).map_err(|e| format!("Couldn't read this folder: {e}."))?;
    let mut rows = Vec::new();
    let mut truncated = false;
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !options.show_hidden && name.starts_with('.') {
            continue;
        }
        if rows.len() == MAX_ROWS {
            truncated = true;
            break;
        }
        // DirEntry::metadata doesn't follow symlinks.
        let Ok(meta) = entry.metadata() else { continue };
        let modified = meta.modified().ok();
        let (mark, size_cell, size) = if meta.is_symlink() {
            (Mark::Link, "Link".into(), Key::Num(-1.))
        } else if meta.is_dir() {
            (
                Mark::Folder(Place::Folder(entry.path())),
                "—".into(),
                Key::Num(if options.folders_first {
                    -1.
                } else {
                    meta.len() as f64
                }),
            )
        } else {
            (
                Mark::File,
                format::size(meta.len()),
                Key::Num(meta.len() as f64),
            )
        };
        let stamp = modified
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0., |d| d.as_secs_f64());
        rows.push(Row {
            keys: vec![Key::text(&name), size, Key::Num(stamp)],
            cells: vec![
                name,
                size_cell,
                modified.map(format::date).unwrap_or_default(),
            ],
            mark,
        });
    }
    let spec = [("Name", 260.), ("Size", 96.), ("Modified", 170.)];
    Ok(named(rows, columns(&spec), truncated, options))
}

fn archive_folder(items: &[Item], inside: &str, options: ListingOptions) -> Table {
    let mut rows = Vec::new();
    let mut truncated = false;
    for item in archive::children(items, inside) {
        let name = item.name().to_string();
        if !options.show_hidden && name.starts_with('.') {
            continue;
        }
        if rows.len() == MAX_ROWS {
            truncated = true;
            break;
        }
        let (mark, size_cell, size) = match item.kind {
            Kind::Folder => (
                Mark::Folder(Place::Archive(item.path)),
                "—".into(),
                item.size as f64,
            ),
            Kind::Link => (Mark::Link, "Link".into(), -1.),
            Kind::File | Kind::Other => (Mark::File, format::size(item.size), item.size as f64),
        };
        rows.push(Row {
            keys: vec![Key::text(&name), Key::Num(size)],
            cells: vec![name, size_cell],
            mark,
        });
    }
    named(
        rows,
        columns(&[("Name", 260.), ("Size", 96.)]),
        truncated,
        options,
    )
}

/// A CSV or TSV file, its first record as the header, in file order.
fn table(path: &Path) -> Result<Table, String> {
    let fail = |e: std::io::Error| format!("Couldn't read this file: {e}.");
    let meta = fs::symlink_metadata(path).map_err(fail)?;
    if !meta.is_file() {
        return Err("This isn't a regular file.".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_TABLE_BYTES).read_to_end(&mut bytes))
        .map_err(fail)?;
    let mut truncated = meta.len() > MAX_TABLE_BYTES;
    let text = String::from_utf8_lossy(&bytes);
    let tsv = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv") || e.eq_ignore_ascii_case("tab"));
    let mut records = records(&text, if tsv { '\t' } else { ',' });
    if truncated {
        // The cut likely split the last record.
        records.pop();
    }
    if records.len() > MAX_ROWS + 1 {
        records.truncate(MAX_ROWS + 1);
        truncated = true;
    }
    let mut records = records.into_iter();
    let header = records.next().unwrap_or_default();
    let rows: Vec<Vec<String>> = records.collect();
    let count = rows
        .iter()
        .map(Vec::len)
        .chain([header.len()])
        .max()
        .unwrap_or(0)
        .min(MAX_COLUMNS);
    let mut widths = vec![0usize; count];
    for record in std::iter::once(&header).chain(rows.iter().take(MEASURED_ROWS)) {
        for (w, cell) in widths.iter_mut().zip(record) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let columns = widths
        .iter()
        .enumerate()
        .map(|(i, &chars)| Column {
            title: header
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("Column {}", i + 1)),
            width: (chars as f32 * 7.5 + 28.).clamp(64., 320.),
        })
        .collect();
    let rows = rows
        .into_iter()
        .map(|mut cells| {
            cells.resize(count, String::new());
            Row {
                keys: cells.iter().map(|c| Key::cell(c)).collect(),
                cells,
                mark: Mark::None,
            }
        })
        .collect();
    Ok(Table {
        columns,
        rows,
        truncated,
        sort: None,
        listing: None,
    })
}

/// Splits delimited text into records. Quoted fields may hold the separator,
/// line breaks and doubled quotes. Blank lines are skipped, and stored cells
/// are cut to one display line.
fn records(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut record = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let finish = |record: &mut Vec<String>, cell: &mut String| {
        let done: String = cell
            .chars()
            .take(MAX_CELL_CHARS)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        record.push(done);
        cell.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            _ if quoted => cell.push(c),
            '\n' => {
                finish(&mut record, &mut cell);
                if record.len() > 1 || !record[0].is_empty() {
                    out.push(std::mem::take(&mut record));
                }
                record.clear();
                if out.len() > MAX_ROWS + 1 {
                    return out;
                }
            }
            '\r' => {}
            _ if c == sep => finish(&mut record, &mut cell),
            _ => cell.push(c),
        }
    }
    if !cell.is_empty() || !record.is_empty() {
        finish(&mut record, &mut cell);
        out.push(record);
    }
    out
}

#[cfg(test)]
mod tests;
