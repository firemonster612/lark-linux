//! Saving settings while other windows save theirs. What this window changed
//! since it last read or wrote the file goes into the file as it stands, down
//! to single favorites, searches and folders.

use serde_json::{Map, Value};

type Keys = Map<String, Value>;

/// The settings whose entries are separate choices. Any other object, such as
/// the sort, is one choice and is kept whole.
const MAPS: [&str; 3] = ["controls", "scrolling", "shortcuts"];

/// `mine` laid over `theirs`, the file as it stands, where it differs from
/// `base`, what this window last read or wrote.
pub(super) fn merge(base: &Keys, mine: &Keys, theirs: &Keys) -> Keys {
    merge_keys(base, mine, theirs, |key, base, mine, theirs| {
        match (mine, theirs) {
            (Some(Value::Array(mine)), Some(Value::Array(theirs))) => {
                let base = base.and_then(Value::as_array);
                let base = base.map_or(&[][..], Vec::as_slice);
                Some(Value::Array(merge_entries(base, mine, theirs)))
            }
            (Some(Value::Object(mine)), Some(Value::Object(theirs))) if MAPS.contains(&key) => {
                let none = Keys::new();
                let base = base.and_then(Value::as_object).unwrap_or(&none);
                Some(Value::Object(merge_keys(
                    base,
                    mine,
                    theirs,
                    |_, base, mine, theirs| pick(base, mine, theirs),
                )))
            }
            _ => pick(base, mine, theirs),
        }
    })
}

/// This window's value if it changed it, otherwise the file's.
fn pick(base: Option<&Value>, mine: Option<&Value>, theirs: Option<&Value>) -> Option<Value> {
    if mine == base { theirs } else { mine }.cloned()
}

fn merge_keys(
    base: &Keys,
    mine: &Keys,
    theirs: &Keys,
    value: impl Fn(&str, Option<&Value>, Option<&Value>, Option<&Value>) -> Option<Value>,
) -> Keys {
    let added = theirs.keys().filter(|key| !mine.contains_key(*key));
    mine.keys()
        .chain(added)
        .filter_map(|key| {
            let value = value(key, base.get(key), mine.get(key), theirs.get(key))?;
            Some((key.clone(), value))
        })
        .collect()
}

/// In the order of a list this window changed, then what only `theirs` has.
fn merge_entries(base: &[Value], mine: &[Value], theirs: &[Value]) -> Vec<Value> {
    if mine == base {
        return theirs.to_vec();
    }
    let by_name = |list| -> Vec<(String, Value)> {
        let list: &[Value] = list;
        list.iter()
            .map(|v| (name(v).to_string(), v.clone()))
            .collect()
    };
    let [base, mine, theirs] = [base, mine, theirs].map(|list| {
        let named = by_name(list);
        (named.iter().cloned().collect::<Keys>(), named)
    });
    let added = theirs
        .1
        .iter()
        .filter(|(name, _)| !mine.0.contains_key(name));
    mine.1
        .iter()
        .chain(added)
        .filter_map(|(name, _)| pick(base.0.get(name), mine.0.get(name), theirs.0.get(name)))
        .collect()
}

/// What tells an entry from the others in its list: the folder of a (folder,
/// value) pair, the label of a search, otherwise the entry itself. A path
/// that isn't UTF-8 is a list of numbers, not a pair.
fn name(entry: &Value) -> &Value {
    match entry {
        Value::Array(pair) if pair.len() == 2 && !pair[0].is_number() => &pair[0],
        Value::Object(search) => search.get("label").unwrap_or(entry),
        _ => entry,
    }
}
