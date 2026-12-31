//! Labels for byte counts.

pub const BYTES_PER_KB: u64 = 1000;

/// Decimal units, as KDE shows them: "980 bytes", "1.2 MB", "41 GB".
pub fn size(bytes: u64) -> String {
    if bytes < BYTES_PER_KB {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64;
    let mut unit = "";
    for u in ["kB", "MB", "GB", "TB"] {
        value /= BYTES_PER_KB as f64;
        unit = u;
        if value < BYTES_PER_KB as f64 {
            break;
        }
    }
    if value < 10.0 {
        format!("{value:.1} {unit}")
    } else {
        format!("{value:.0} {unit}")
    }
}
