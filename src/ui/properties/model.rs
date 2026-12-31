//! Portable Properties logic: permission bits, how a selection agrees on
//! them, and the change one click makes. No filesystem access here.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Who a permission bit applies to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Owner,
    Group,
    Others,
}

impl Class {
    pub const ALL: [Class; 3] = [Class::Owner, Class::Group, Class::Others];

    pub fn label(self) -> &'static str {
        match self {
            Class::Owner => "Owner",
            Class::Group => "Group",
            Class::Others => "Others",
        }
    }

    /// Read, write and execute bits for this class.
    pub fn bits(self) -> [u32; 3] {
        let shift = match self {
            Class::Owner => 6,
            Class::Group => 3,
            Class::Others => 0,
        };
        [0o4 << shift, 0o2 << shift, 0o1 << shift]
    }
}

pub const ACCESS: [&str; 3] = ["Read", "Write", "Execute"];

/// Set user ID, set group ID and sticky, with their labels.
pub const SPECIAL: [(u32, &str); 3] = [
    (0o4000, "Set user ID"),
    (0o2000, "Set group ID"),
    (0o1000, "Sticky"),
];

/// The permission bits `chmod` can change.
pub const MODE_MASK: u32 = 0o7777;

/// Whether every item in a selection has a bit, none has it, or some do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Agree {
    All,
    None,
    Some,
}

impl Agree {
    pub fn of(modes: &[u32], bit: u32) -> Agree {
        let on = modes.iter().filter(|&&m| m & bit != 0).count();
        match on {
            0 => Agree::None,
            n if n == modes.len() => Agree::All,
            _ => Agree::Some,
        }
    }
}

/// Bits to set and bits to clear, applied to each item's current mode so a
/// change to one bit leaves the others as they are on disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModeChange {
    pub set: u32,
    pub clear: u32,
}

impl ModeChange {
    /// What clicking `bit` does: clears it when every item has it, otherwise
    /// gives it to all of them.
    pub fn toggle(modes: &[u32], bit: u32) -> ModeChange {
        if Agree::of(modes, bit) == Agree::All {
            ModeChange { set: 0, clear: bit }
        } else {
            ModeChange { set: bit, clear: 0 }
        }
    }

    pub fn apply(self, mode: u32) -> u32 {
        (mode & MODE_MASK & !self.clear) | (self.set & MODE_MASK)
    }
}

/// "rwxr-x---", with s, S, t and T for the special bits as `ls` shows them.
pub fn symbolic(mode: u32) -> String {
    let mut out = String::with_capacity(9);
    for (class, (special, mark)) in
        Class::ALL
            .iter()
            .zip([(0o4000, 's'), (0o2000, 's'), (0o1000, 't')])
    {
        let [r, w, x] = class.bits();
        out.push(if mode & r != 0 { 'r' } else { '-' });
        out.push(if mode & w != 0 { 'w' } else { '-' });
        out.push(match (mode & x != 0, mode & special != 0) {
            (true, true) => mark,
            (false, true) => mark.to_ascii_uppercase(),
            (true, false) => 'x',
            (false, false) => '-',
        });
    }
    out
}

/// "0754".
pub fn octal(mode: u32) -> String {
    format!("{:04o}", mode & MODE_MASK)
}

/// The one value every item shares, or `None` when they differ.
pub fn shared<T: PartialEq + Clone>(values: impl IntoIterator<Item = T>) -> Option<T> {
    let mut values = values.into_iter();
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

/// Running totals for a size count, written by the worker and read by the
/// window while the count runs.
#[derive(Default, Debug)]
pub struct Usage {
    pub bytes: AtomicU64,
    pub files: AtomicU64,
    pub folders: AtomicU64,
    /// Folders or items that couldn't be read.
    pub skipped: AtomicU64,
    pub done: AtomicBool,
    pub cancel: AtomicBool,
}

impl Usage {
    pub fn add(&self, field: &AtomicU64, n: u64) {
        field.fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(field: &AtomicU64) -> u64 {
        field.load(Ordering::Relaxed)
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    pub fn finish(&self) {
        self.done.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agreement_counts_items_with_the_bit() {
        assert_eq!(Agree::of(&[0o644, 0o600], 0o400), Agree::All);
        assert_eq!(Agree::of(&[0o644, 0o600], 0o044), Agree::Some);
        assert_eq!(Agree::of(&[0o600, 0o700], 0o001), Agree::None);
    }

    #[test]
    fn toggling_a_mixed_bit_sets_it_everywhere_and_keeps_the_rest() {
        let modes = [0o644, 0o600];
        let change = ModeChange::toggle(&modes, 0o040);
        assert_eq!(
            change,
            ModeChange {
                set: 0o040,
                clear: 0
            }
        );
        assert_eq!(change.apply(0o600), 0o640);
        assert_eq!(change.apply(0o100644), 0o644, "file type bits are dropped");
        let change = ModeChange::toggle(&[0o640, 0o640], 0o040);
        assert_eq!(change.apply(0o4750), 0o4710);
    }

    #[test]
    fn symbolic_matches_ls() {
        assert_eq!(symbolic(0o754), "rwxr-xr--");
        assert_eq!(symbolic(0o4755), "rwsr-xr-x");
        assert_eq!(symbolic(0o2644), "rw-r-Sr--");
        assert_eq!(symbolic(0o1777), "rwxrwxrwt");
        assert_eq!(octal(0o100644), "0644");
    }

    #[test]
    fn shared_needs_every_value_equal() {
        assert_eq!(shared([1, 1, 1]), Some(1));
        assert_eq!(shared([1, 2]), None);
        assert_eq!(shared(Vec::<u8>::new()), None);
    }
}
