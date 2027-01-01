//! Name order: ignoring case, with digit runs ordered by value, so "file 9"
//! sorts before "file 10".

/// Sort keys for many names, each built once. Comparing two keys as bytes
/// orders their names.
#[derive(Default)]
pub struct NameKeys {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

/// Before each further character of a lowercase form longer than one. No
/// UTF-8 starts with it, so "İ" (i and a dot) sorts after "i" with anything
/// behind it.
const LONGER: u8 = 0xFF;

impl NameKeys {
    pub fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let mut keys = Self::default();
        for name in names {
            keys.push(name);
            keys.ends.push(keys.bytes.len());
        }
        keys
    }

    pub fn get(&self, ix: usize) -> &[u8] {
        let start = ix.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.bytes[start..self.ends[ix]]
    }

    fn push(&mut self, mut name: &str) {
        while let Some(c) = name.chars().next() {
            if c.is_ascii_digit() {
                let (number, rest) = split_number(name);
                // A digit's place among other characters, then the value: more
                // digits are more, and as many compare as text.
                self.bytes.push(b'0');
                match u8::try_from(number.len()) {
                    Ok(len) if len < u8::MAX => self.bytes.push(len),
                    _ => {
                        self.bytes.push(u8::MAX);
                        let len = number.len() as u64;
                        self.bytes.extend(len.to_be_bytes());
                    }
                }
                self.bytes.extend(number.as_bytes());
                name = rest;
                continue;
            }
            if c.is_ascii() {
                self.bytes.push(c.to_ascii_lowercase() as u8);
            } else {
                for (i, lower) in c.to_lowercase().enumerate() {
                    if i > 0 {
                        self.bytes.push(LONGER);
                    }
                    self.bytes.extend(lower.encode_utf8(&mut [0; 4]).as_bytes());
                }
            }
            name = &name[c.len_utf8()..];
        }
    }
}

/// The digits `s` starts with, without leading zeros, and the rest of it.
fn split_number(s: &str) -> (&str, &str) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (number, rest) = s.split_at(end);
    (number.trim_start_matches('0'), rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::cmp::Ordering;

    /// The order stated character by character, which the keys must give.
    fn natural_cmp(a: &str, b: &str) -> Ordering {
        let (mut a, mut b) = (a, b);
        loop {
            match (a.chars().next(), b.chars().next()) {
                (None, None) => return Ordering::Equal,
                (None, Some(_)) => return Ordering::Less,
                (Some(_), None) => return Ordering::Greater,
                (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                    let ((na, rest_a), (nb, rest_b)) = (split_number(a), split_number(b));
                    let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                    if ord != Ordering::Equal {
                        return ord;
                    }
                    (a, b) = (rest_a, rest_b);
                }
                (Some(x), Some(y)) => {
                    let ord = x.to_lowercase().cmp(y.to_lowercase());
                    if ord != Ordering::Equal {
                        return ord;
                    }
                    (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
                }
            }
        }
    }

    fn key_cmp(a: &str, b: &str) -> Ordering {
        let keys = NameKeys::new([a, b].into_iter());
        keys.get(0).cmp(keys.get(1))
    }

    #[test]
    fn orders_numbers_by_value() {
        let mut names = vec!["file 10", "File 9", "file 1", "alpha", "file 09b"];
        names.sort_by(|a, b| key_cmp(a, b));
        assert_eq!(names, ["alpha", "file 1", "File 9", "file 09b", "file 10"]);
    }

    #[test]
    fn long_numbers_keep_their_order() {
        let number = |digits: usize| "1".repeat(digits);
        for (a, b) in [(253, 254), (254, 255), (255, 256), (256, 600)] {
            assert_eq!(key_cmp(&number(a), &number(b)), Ordering::Less);
            assert_eq!(key_cmp(&number(b), &number(b)), Ordering::Equal);
        }
    }

    /// Names likely to agree for a while: digits, zeros, both cases, and
    /// characters whose lowercase is longer, shorter or shared.
    fn name() -> impl Strategy<Value = String> {
        let likely = prop::sample::select(
            "0019aAiIİ\u{307}kKKßẞſsςΣσ .-_/:ж\u{ffff}😀"
                .chars()
                .collect::<Vec<_>>(),
        );
        let char = prop_oneof![8 => likely, 1 => any::<char>()];
        prop::collection::vec(char, 0..8).prop_map(String::from_iter)
    }

    #[test]
    fn keys_order_names_as_comparing_them_does() {
        proptest!(crate::proptest_config::config(20_000), |(a in name(), b in name(), shared in name())| {
            prop_assert_eq!(key_cmp(&a, &b), natural_cmp(&a, &b), "{:?} {:?}", a, b);
            let (a, b) = (shared.clone() + &a, shared + &b);
            prop_assert_eq!(key_cmp(&a, &b), natural_cmp(&a, &b), "{:?} {:?}", a, b);
        });
    }
}
