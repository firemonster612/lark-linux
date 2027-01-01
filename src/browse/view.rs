//! How a folder is shown and sorted, apart from the pane that shows it, so
//! settings and search can name them without depending on the pane.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    #[default]
    Icons,
    List,
    Columns,
}

/// Shared by the folder panes and folder and archive previews.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ListingOptions {
    pub show_hidden: bool,
    pub folders_first: bool,
}

impl Default for ListingOptions {
    fn default() -> Self {
        Self {
            show_hidden: false,
            folders_first: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    Name,
    Modified,
    Size,
    Kind,
    Recent,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Sort {
    pub key: SortKey,
    pub ascending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort {
            key: SortKey::Name,
            ascending: true,
        }
    }
}
