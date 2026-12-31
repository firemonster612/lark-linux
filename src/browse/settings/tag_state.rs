//! Track migration progress and local tag overrides in saved settings.

use super::{tags, BTreeSet, Overrides, Path, PathBuf, Settings, Tag};

impl Settings {
    pub fn observe_tags(&mut self, path: PathBuf, seen: tags::Seen) -> bool {
        let changed = seen.colors.as_ref().is_some_and(|colors| {
            tags::confirm_observed(&path, colors, &mut self.tags, &mut self.tag_fallback)
        });
        if changed && !self.tag_fallback.contains_key(&path) {
            self.finish_migration(&path);
        }
        self.observed_tags.insert(path, seen);
        changed
    }

    pub fn store_tags(&mut self, path: PathBuf, tags: BTreeSet<Tag>, fallback: Overrides) {
        if fallback.is_empty() {
            self.finish_migration(&path);
            self.tag_fallback.remove(&path);
        } else {
            self.tag_fallback.insert(path.clone(), fallback);
        }
        if let Some(seen) = self.observed_tags.get_mut(&path) {
            seen.colors = None;
        }
        if tags.is_empty() {
            self.tags.remove(&path);
        } else {
            self.tags.insert(path, tags);
        }
    }

    /// The saved paths are kept as a search index and for files without xattrs.
    pub fn migrate_tags(&mut self) -> Option<tags::Migration> {
        tags::migrate_legacy(
            &mut self.pending_tags,
            &mut self.tags,
            &mut self.tag_fallback,
        )
    }

    fn finish_migration(&mut self, path: &Path) {
        if let Some(paths) = &mut self.pending_tags {
            paths.remove(path);
        }
    }
}
