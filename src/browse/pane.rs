//! One browsing pane: its folder, history, filter and selection. Holds no UI
//! types, so a second pane or tab is another `Pane`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::Arc;

use super::listing::{Entry, Listing};
use super::natural_order::NameKeys;
use super::search::{Criteria, Scope};
use super::tagged;
use super::view::{ListingOptions, Sort, SortKey};

/// Display options shared by every folder.
#[derive(Clone, Copy, Debug, Default)]
pub struct Display {
    pub listing: ListingOptions,
    pub sort: Sort,
}

/// Indices of `entries` to show in the chosen sort order.
pub fn visible_order(entries: &[Entry], display: Display, filter: &str) -> Vec<usize> {
    let filter = filter.to_lowercase();
    let shown: Vec<usize> = (0..entries.len())
        .filter(|&i| {
            let e = &entries[i];
            (display.listing.show_hidden || !e.is_hidden())
                && (filter.is_empty() || e.name.to_lowercase().contains(&filter))
        })
        .collect();
    let sort = display.sort;
    if sort.key == SortKey::Recent {
        return shown;
    }
    let entry = |at: usize| &entries[shown[at]];
    let all = 0..shown.len();
    // Built once per entry, not in every comparison.
    let names = NameKeys::new(all.clone().map(|at| entry(at).name.as_str()));
    let kinds: Vec<&str> = if sort.key == SortKey::Kind {
        all.clone().map(|at| entry(at).kind()).collect()
    } else {
        Vec::new()
    };
    let mut order: Vec<usize> = all.collect();
    order.sort_by(|&ia, &ib| {
        let (a, b) = (entry(ia), entry(ib));
        if display.listing.folders_first && a.is_dir != b.is_dir {
            return b.is_dir.cmp(&a.is_dir);
        }
        let ord = match sort.key {
            SortKey::Name | SortKey::Recent => Ordering::Equal,
            SortKey::Modified => a.modified.cmp(&b.modified),
            SortKey::Size if display.listing.folders_first && a.is_dir => Ordering::Equal,
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Kind => kinds[ia].cmp(kinds[ib]),
        }
        .then_with(|| names.get(ia).cmp(names.get(ib)));
        if sort.ascending {
            ord
        } else {
            ord.reverse()
        }
    });
    order.into_iter().map(|at| shown[at]).collect()
}

/// The item `counts` of `old` for the folders in `entries` with the same path
/// and modification time.
fn carried_counts(old: &Listing, counts: &[Option<u32>], entries: &[Entry]) -> Vec<Option<u32>> {
    let known: HashMap<_, _> = old
        .entries
        .iter()
        .zip(counts)
        .filter_map(|(e, count)| Some(((&e.path, e.modified?), (*count)?)))
        .collect();
    entries
        .iter()
        .map(|e| known.get(&(&e.path, e.modified?)).copied())
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    Failed(String),
}

/// What to select once a folder's listing arrives.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Nothing,
    First,
    Path(PathBuf),
    /// Several entries, such as pasted items. The first shown one leads.
    Paths(Vec<PathBuf>),
    /// What was selected before a reload.
    Kept(Selection),
}

#[derive(Clone, Debug)]
struct Visit {
    dir: PathBuf,
    lead: Option<PathBuf>,
    scroll_top: usize,
}

/// A value that counts each time it was open to change, so a reader can tell
/// that it is as it was without keeping a copy.
#[derive(Default)]
pub struct Counted<T> {
    value: T,
    changes: u64,
}

impl<T> Counted<T> {
    pub fn changes(this: &Self) -> u64 {
        this.changes
    }
}

impl<T> Deref for Counted<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Counted<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.changes += 1;
        &mut self.value
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    paths: HashSet<PathBuf>,
    lead: Option<PathBuf>,
    anchor: Option<PathBuf>,
}

pub struct Pane {
    pub dir: PathBuf,
    pub status: Status,
    pub listing: Option<Arc<Listing>>,
    /// Item counts of folders, parallel to the listing's entries.
    pub counts: Vec<Option<u32>>,
    /// Listing indices currently shown, in display order.
    pub visible: Vec<usize>,
    /// Listing indices of selected entries.
    pub selected: Counted<HashSet<usize>>,
    pub lead: Option<usize>,
    anchor: Option<usize>,
    pub filter: String,
    pub recent_sort: Option<Sort>,
    /// Dropping the owner cancels the previous recursive read.
    pub home_search: Option<Arc<()>>,
    /// Criteria the pane lists instead of its folder. Dropping it cancels
    /// the scan. `home_search` stays set alongside, so actions treat the
    /// results as coming from many folders.
    pub search: Option<Arc<Criteria>>,
    before_filter: Option<Selection>,
    back: Vec<Visit>,
    forward: Vec<Visit>,
    generation: u64,
    /// Selection and scroll position (a visible index) to apply on load.
    pending: Option<(Pick, usize)>,
}

impl Pane {
    /// A pane on `dir` with nothing loaded yet; `pick` applies once it loads.
    pub fn new(dir: PathBuf, pick: Pick) -> Self {
        Pane {
            dir,
            status: Status::Loading,
            listing: None,
            counts: Vec::new(),
            visible: Vec::new(),
            selected: Counted::default(),
            lead: None,
            anchor: None,
            filter: String::new(),
            recent_sort: None,
            home_search: None,
            search: None,
            before_filter: None,
            back: Vec::new(),
            forward: Vec::new(),
            generation: 0,
            pending: Some((pick, 0)),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Scrolls to visible index `scroll_top` when the first load lands, as
    /// for a pane restored after a restart.
    pub fn scroll_on_load(&mut self, scroll_top: usize) {
        if let Some((_, top)) = &mut self.pending {
            *top = scroll_top;
        }
    }

    /// Opens `dir` as a new visit and returns the load generation.
    /// `scroll_top` is the first visible index in the folder being left.
    pub fn navigate(&mut self, dir: PathBuf, pick: Pick, scroll_top: usize) -> u64 {
        let visit = self.visit(scroll_top);
        self.back.push(visit);
        self.forward.clear();
        self.begin(dir, pick, 0)
    }

    pub fn go_back(&mut self, scroll_top: usize) -> Option<u64> {
        let to = self.back.pop()?;
        let visit = self.visit(scroll_top);
        self.forward.push(visit);
        Some(self.revisit(to))
    }

    pub fn go_forward(&mut self, scroll_top: usize) -> Option<u64> {
        let to = self.forward.pop()?;
        let visit = self.visit(scroll_top);
        self.back.push(visit);
        Some(self.revisit(to))
    }

    /// False at `/` and in a tag location, which has no parent folder.
    pub fn can_go_up(&self) -> bool {
        self.dir.parent().is_some() && !tagged::is_virtual(&self.dir)
    }

    pub fn go_up(&mut self, scroll_top: usize) -> Option<u64> {
        if !self.can_go_up() {
            return None;
        }
        let parent = self.dir.parent()?.to_path_buf();
        let child = self.dir.clone();
        Some(self.navigate(parent, Pick::Path(child), scroll_top))
    }

    /// Reads the folder again, keeping the filter, selection and scroll position.
    /// A folder that hasn't loaded yet keeps those it was going to get.
    pub fn reload(&mut self, scroll_top: usize) -> u64 {
        let (pick, scroll_top) = match self.pending.take() {
            Some(pending) if self.selected.is_empty() => pending,
            _ if self.selected.is_empty() => (Pick::Nothing, scroll_top),
            _ => (Pick::Kept(self.selection()), scroll_top),
        };
        self.reload_selecting(pick, scroll_top)
    }

    /// Reads the folder again, keeping the filter and scroll position, and
    /// selects `pick` once it loads.
    pub fn reload_selecting(&mut self, pick: Pick, scroll_top: usize) -> u64 {
        let filter = std::mem::take(&mut self.filter);
        let before = self.before_filter.take();
        let home = self.home_search.is_some();
        let search = self.search.take();
        let generation = self.begin(self.dir.clone(), pick, scroll_top);
        self.before_filter = before;
        if home {
            self.home_search = Some(Arc::new(()));
        }
        // A fresh owner cancels the scan in progress.
        self.search = search.map(|s| Arc::new(Criteria::clone(&s)));
        self.filter = filter;
        generation
    }

    /// Applies a finished load. Returns the visible index to scroll to, or
    /// `None` when the result is stale.
    pub fn loaded(
        &mut self,
        generation: u64,
        result: Result<Listing, String>,
        display: Display,
    ) -> Option<usize> {
        if generation != self.generation {
            return None;
        }
        let (pick, scroll_top) = self.pending.take().unwrap_or((Pick::Nothing, 0));
        match result {
            Ok(listing) => {
                self.counts = vec![None; listing.entries.len()];
                self.listing = Some(Arc::new(listing));
                self.status = Status::Ready;
                self.refresh(display);
                let paths: HashSet<PathBuf> = match pick {
                    Pick::Nothing => HashSet::new(),
                    Pick::First => self
                        .visible
                        .first()
                        .map(|&ix| self.entry(ix).path.clone())
                        .into_iter()
                        .collect(),
                    Pick::Path(p) => HashSet::from([p]),
                    Pick::Paths(ps) => ps.into_iter().collect(),
                    Pick::Kept(selection) => {
                        self.restore(selection);
                        HashSet::new()
                    }
                };
                let picked: Vec<usize> = self
                    .visible
                    .iter()
                    .copied()
                    .filter(|&ix| paths.contains(&self.entry(ix).path))
                    .collect();
                if let Some(&first) = picked.first() {
                    self.select_only(first);
                    self.selected.extend(picked);
                }
                if self.filter.is_empty() && self.home_search.is_none() {
                    self.restore_before_filter();
                }
            }
            Err(message) => {
                self.status = Status::Failed(message);
                self.pending = Some((pick, scroll_top));
            }
        }
        Some(scroll_top)
    }

    /// Whether some folder shown has no item count yet.
    pub fn misses_counts(&self) -> bool {
        let mut counted = self.entries().iter().zip(&self.counts);
        counted.any(|(e, count)| e.is_dir && count.is_none())
    }

    /// Takes the item `counts` of `listing`, which may have been replaced since.
    pub fn counts_loaded(&mut self, listing: &Listing, counts: &[Option<u32>]) {
        let found = carried_counts(listing, counts, self.entries());
        for (count, found) in self.counts.iter_mut().zip(found) {
            *count = count.or(found);
        }
    }

    /// Swaps in a fresh listing of the same folder, as when it changed on
    /// disk. Keeps the filter, the selection, lead and anchor of entries that
    /// still exist, and the item counts of folders that didn't change.
    pub fn relist(&mut self, listing: Listing, display: Display) {
        let index: HashMap<&PathBuf, usize> = listing
            .entries
            .iter()
            .enumerate()
            .map(|(ix, e)| (&e.path, ix))
            .collect();
        let find = |ix: Option<usize>| ix.and_then(|ix| index.get(&self.entry(ix).path).copied());
        let selected = self
            .selected
            .iter()
            .filter_map(|&ix| find(Some(ix)))
            .collect();
        let (lead, anchor) = (find(self.lead), find(self.anchor));
        (*self.selected, self.lead, self.anchor) = (selected, lead, anchor);
        self.counts = match &self.listing {
            Some(old) => carried_counts(old, &self.counts, &listing.entries),
            None => vec![None; listing.entries.len()],
        };
        self.listing = Some(Arc::new(listing));
        self.refresh(display);
    }

    /// Whether what it lists comes from its folder alone, rather than a search
    /// of many.
    pub fn lists_one_folder(&self) -> bool {
        match &self.search {
            Some(criteria) => criteria.scope == Scope::Folder,
            None => self.home_search.is_none(),
        }
    }

    pub fn sort(&self, fallback: Sort) -> Sort {
        if self.dir == super::recent::location() && self.home_search.is_none() {
            self.recent_sort.unwrap_or(Sort {
                key: SortKey::Recent,
                ascending: false,
            })
        } else {
            fallback
        }
    }

    /// Recomputes the shown entries after a display or filter change.
    pub fn refresh(&mut self, display: Display) {
        let display = Display {
            sort: self.sort(display.sort),
            ..display
        };
        self.visible = visible_order(self.entries(), display, &self.filter);
        let shown: HashSet<usize> = self.visible.iter().copied().collect();
        self.selected.retain(|ix| shown.contains(ix));
        if !self.lead.is_some_and(|ix| self.selected.contains(&ix)) {
            self.lead = self.first_selected();
        }
        if !self.anchor.is_some_and(|ix| shown.contains(&ix)) {
            self.anchor = self.lead;
        }
    }

    pub fn set_filter(&mut self, filter: String, display: Display) {
        if filter == self.filter {
            return;
        }
        if self.filter.is_empty() {
            self.before_filter = Some(self.selection());
        }
        self.filter = filter;
        if self.home_search.is_some() && self.search.is_none() {
            let home = !self.filter.is_empty();
            self.change_scope(home);
            return;
        }
        self.refresh(display);
        if self.filter.is_empty() {
            self.restore_before_filter();
        }
    }

    fn selection(&self) -> Selection {
        let path = |ix: usize| self.entry(ix).path.clone();
        Selection {
            paths: self.selected.iter().map(|&ix| path(ix)).collect(),
            lead: self.lead_path(),
            anchor: self.anchor.map(path),
        }
    }

    fn restore_before_filter(&mut self) {
        if let Some(selection) = self.before_filter.take() {
            self.restore(selection);
        }
    }

    fn restore(&mut self, selection: Selection) {
        let (mut lead, mut anchor) = (None, None);
        let mut selected = HashSet::new();
        let mut first = None;
        for &ix in &self.visible {
            let path = &self.entry(ix).path;
            if selection.paths.contains(path) {
                first.get_or_insert(ix);
                selected.insert(ix);
                if selection.lead.as_ref() == Some(path) {
                    lead = Some(ix);
                }
            }
            if selection.anchor.as_ref() == Some(path) {
                anchor = Some(ix);
            }
        }
        *self.selected = selected;
        self.lead = lead.or(first);
        self.anchor = anchor.or(self.lead);
    }

    pub fn pick_field_file(&mut self, path: &std::path::Path, display: Display) -> bool {
        if self.home_search.is_none() || self.search.is_some() {
            self.set_filter(String::new(), display);
        }
        let Some(pos) = self
            .visible
            .iter()
            .position(|&ix| self.entry(ix).path == path)
        else {
            return false;
        };
        self.move_to(pos, false);
        true
    }

    /// Lists matches for `criteria` from this folder until the next navigation.
    pub fn start_search(&mut self, criteria: Criteria) -> u64 {
        self.search = Some(Arc::new(criteria));
        self.home_search = Some(Arc::new(()));
        self.reload_selecting(Pick::First, 0)
    }

    /// Shows the folder again after a search, without the text typed over it.
    pub fn end_search(&mut self) -> u64 {
        self.search = None;
        self.home_search = None;
        self.filter.clear();
        self.before_filter = None;
        self.reload_selecting(Pick::Nothing, 0)
    }

    /// Switches the filter between this folder and all of Home.
    /// An advanced search keeps its own scope; end it with `end_search`.
    pub fn change_scope(&mut self, home: bool) {
        debug_assert!(
            self.search.is_none(),
            "an advanced search sets its own scope"
        );
        let pick = if self.filter.is_empty() {
            Pick::Nothing
        } else {
            Pick::First
        };
        self.home_search = home.then(|| Arc::new(()));
        self.reload_selecting(pick, 0);
    }

    pub fn entries(&self) -> &[Entry] {
        self.listing.as_deref().map_or(&[], |l| &l.entries)
    }

    pub fn entry(&self, ix: usize) -> &Entry {
        &self.entries()[ix]
    }

    pub fn lead_entry(&self) -> Option<&Entry> {
        self.lead.map(|ix| self.entry(ix))
    }

    /// Position of the lead among the visible entries.
    pub fn lead_position(&self) -> Option<usize> {
        let lead = self.lead?;
        self.visible.iter().position(|&ix| ix == lead)
    }

    /// The selected paths, or while the folder hasn't loaded, those it will
    /// select, so saving the pane then doesn't lose them.
    pub fn lasting_selection(&self) -> Vec<PathBuf> {
        match &self.pending {
            Some((Pick::Path(path), _)) => vec![path.clone()],
            Some((Pick::Paths(paths), _)) => paths.clone(),
            Some((Pick::Kept(selection), _)) => {
                let mut paths: Vec<_> = selection.paths.iter().cloned().collect();
                paths.sort();
                paths
            }
            _ => self.selected_paths(),
        }
    }

    /// The scroll position a folder that hasn't loaded will get.
    pub fn scroll_to_come(&self) -> Option<usize> {
        self.pending.as_ref().map(|&(_, top)| top)
    }

    fn first_selected(&self) -> Option<usize> {
        let mut shown = self.visible.iter().copied();
        shown.find(|ix| self.selected.contains(ix))
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let entries = self.selected_entries().into_iter();
        entries.map(|e| e.path.clone()).collect()
    }

    /// Selected entries in display order.
    pub fn selected_entries(&self) -> Vec<&Entry> {
        self.visible
            .iter()
            .filter(|ix| self.selected.contains(ix))
            .map(|&ix| self.entry(ix))
            .collect()
    }

    /// Mouse press on the entry at visible position `pos`, before it is known
    /// to be a click or a drag. Only a plain press on an unselected entry
    /// selects it, so a drag carries the selection as it was. Gives true when
    /// the selection changed.
    pub fn press(&mut self, pos: usize, toggle: bool, extend: bool) -> bool {
        let Some(&ix) = self.visible.get(pos) else {
            return false;
        };
        if toggle || extend || self.selected.contains(&ix) {
            return false;
        }
        self.select_only(ix);
        true
    }

    /// Entries a drag from `grabbed` carries: the selection when it holds that
    /// entry, else the entry alone.
    pub fn drag_entries(&self, grabbed: &Entry) -> Vec<Entry> {
        let selection = self.selected_entries();
        if selection.iter().any(|e| e.path == grabbed.path) {
            selection.into_iter().cloned().collect()
        } else {
            vec![grabbed.clone()]
        }
    }

    /// Mouse selection of the entry at visible position `pos`.
    pub fn click(&mut self, pos: usize, toggle: bool, extend: bool) {
        let Some(&ix) = self.visible.get(pos) else {
            return;
        };
        if toggle {
            if !self.selected.remove(&ix) {
                self.selected.insert(ix);
            }
            self.anchor = Some(ix);
            self.lead = self
                .selected
                .contains(&ix)
                .then_some(ix)
                .or_else(|| self.first_selected());
        } else if extend {
            self.extend_to(pos);
        } else {
            self.select_only(ix);
        }
    }

    /// Keyboard movement by `delta` visible positions, clamped to the ends.
    pub fn move_by(&mut self, delta: isize, extend: bool) {
        if self.visible.is_empty() {
            return;
        }
        let last = self.visible.len() - 1;
        let pos = match self.lead_position() {
            Some(p) => p.saturating_add_signed(delta).min(last),
            None if delta < 0 => last,
            None => 0,
        };
        self.move_to(pos, extend);
    }

    pub fn move_to(&mut self, pos: usize, extend: bool) {
        let Some(&ix) = self.visible.get(pos) else {
            return;
        };
        if extend {
            self.extend_to(pos);
        } else {
            self.select_only(ix);
        }
    }

    pub fn select_all(&mut self) {
        *self.selected = self.visible.iter().copied().collect();
        if self.lead.is_none() {
            self.lead = self.visible.first().copied();
            self.anchor = self.lead;
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.lead = None;
    }

    fn select_only(&mut self, ix: usize) {
        self.selected.clear();
        self.selected.insert(ix);
        self.lead = Some(ix);
        self.anchor = Some(ix);
    }

    fn extend_to(&mut self, pos: usize) {
        let anchor = self
            .anchor
            .and_then(|a| self.visible.iter().position(|&ix| ix == a))
            .unwrap_or(pos);
        let (lo, hi) = (anchor.min(pos), anchor.max(pos));
        *self.selected = self.visible[lo..=hi].iter().copied().collect();
        self.lead = Some(self.visible[pos]);
        if self.anchor.is_none() {
            self.anchor = self.lead;
        }
    }

    fn lead_path(&self) -> Option<PathBuf> {
        self.lead_entry().map(|e| e.path.clone())
    }

    fn visit(&self, scroll_top: usize) -> Visit {
        Visit {
            dir: self.dir.clone(),
            lead: self.lead_path(),
            scroll_top,
        }
    }

    fn revisit(&mut self, visit: Visit) -> u64 {
        let pick = visit.lead.map_or(Pick::Nothing, Pick::Path);
        self.begin(visit.dir, pick, visit.scroll_top)
    }

    fn begin(&mut self, dir: PathBuf, pick: Pick, scroll_top: usize) -> u64 {
        self.dir = dir;
        self.status = Status::Loading;
        self.listing = None;
        self.counts.clear();
        self.visible.clear();
        self.selected.clear();
        self.lead = None;
        self.anchor = None;
        self.filter.clear();
        self.before_filter = None;
        self.home_search = None;
        self.search = None;
        self.generation += 1;
        self.pending = Some((pick, scroll_top));
        self.generation
    }
}

#[cfg(test)]
mod tests;
