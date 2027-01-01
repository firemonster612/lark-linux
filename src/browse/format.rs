//! Labels for sizes, dates and long names.

use chrono::{DateTime, Local};
use std::path::Path;
use std::time::SystemTime;

pub use lark::format::{size, BYTES_PER_KB};

pub fn items(n: usize) -> String {
    if n == 1 {
        "1 item".into()
    } else {
        format!("{n} items")
    }
}

/// The last part of `path`, or all of it when it has none, as for "/".
pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// "Today, 16:20", "Yesterday, 09:12" or "Dec 3, 2026".
pub fn date(time: SystemTime) -> String {
    date_from(time, Local::now(), false)
}

/// Like `date`, with the time on older dates too: "Dec 3, 2026, 08:05".
pub fn date_time(time: SystemTime) -> String {
    date_from(time, Local::now(), true)
}

fn date_from(time: SystemTime, now: DateTime<Local>, with_time: bool) -> String {
    let t: DateTime<Local> = time.into();
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 => format!("Today, {}", t.format("%H:%M")),
        1 => format!("Yesterday, {}", t.format("%H:%M")),
        _ if with_time => t.format("%b %-d, %Y, %H:%M").to_string(),
        _ => t.format("%b %-d, %Y").to_string(),
    }
}

/// Shortens `name` to about `max` characters by cutting the middle of the
/// stem, so the extension and the end of the stem stay readable.
pub fn shorten(name: &str, max: usize) -> String {
    let count = name.chars().count();
    if count <= max || max < 8 {
        return name.to_string();
    }
    let ext_len = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 8 => name[i..].chars().count(),
        _ => 0,
    };
    let tail = ext_len + 3.min(count - ext_len);
    let head = max.saturating_sub(tail + 1).max(1);
    let chars: Vec<char> = name.chars().collect();
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[count - tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn sizes_use_decimal_units() {
        assert_eq!(size(28), "28 bytes");
        assert_eq!(size(1_240_000), "1.2 MB");
        assert_eq!(size(412_000_000), "412 MB");
        assert_eq!(size(214_600_000_000), "215 GB");
    }

    #[test]
    fn dates_are_relative_near_today() {
        let now = Local.with_ymd_and_hms(2026, 12, 14, 16, 20, 0).unwrap();
        let at = |d, h| SystemTime::from(Local.with_ymd_and_hms(2026, 12, d, h, 5, 0).unwrap());
        assert_eq!(date_from(at(14, 9), now, false), "Today, 09:05");
        assert_eq!(date_from(at(13, 23), now, false), "Yesterday, 23:05");
        assert_eq!(date_from(at(3, 8), now, false), "Dec 3, 2026");
        assert_eq!(date_from(at(3, 8), now, true), "Dec 3, 2026, 08:05");
    }

    #[test]
    fn shortening_keeps_the_extension() {
        assert_eq!(shorten("short.jpg", 20), "short.jpg");
        let s = shorten("Screenshot 2026-12-09 at 10.42.png", 20);
        assert_eq!(s, "Screenshot 2….42.png");
        assert_eq!(s.chars().count(), 20);
        assert_eq!(
            shorten("a-very-long-name-without-extension", 12),
            "a-very-l…ion"
        );
    }
}
