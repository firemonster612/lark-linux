pub mod archive;
pub mod format;
pub mod media;
pub mod ops;
pub mod percent;
#[cfg(test)]
mod proptest_config;
/// Extended attribute used by KDE for file tags.
pub const TAG_ATTRIBUTE: &str = "user.xdg.tags";
