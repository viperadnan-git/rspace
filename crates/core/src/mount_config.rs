//! How a remote is mounted: rclone VFS options, chosen per remote or as the
//! defaults for remotes not set up yet.

use serde::{Deserialize, Serialize};

/// VFS cache mode (`--vfs-cache-mode`). `Writes` (the default) streams reads
/// while caching writes; `Full` caches reads too; `Off`/`Minimal` cache least.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheMode {
    Off,
    Minimal,
    #[default]
    Writes,
    Full,
}

impl CacheMode {
    pub const ALL: [CacheMode; 4] = [Self::Off, Self::Minimal, Self::Writes, Self::Full];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Minimal => "Minimal",
            Self::Writes => "Writes",
            Self::Full => "Full",
        }
    }

    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Minimal => "minimal",
            Self::Writes => "writes",
            Self::Full => "full",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MountConfig {
    pub cache_mode: CacheMode,
    pub read_only: bool,
    /// `--vfs-cache-max-size` (e.g. "10G"); empty = unlimited.
    pub cache_max_size: String,
    /// `--vfs-cache-max-age` (e.g. "1h"); empty = rclone's default.
    pub cache_max_age: String,
}

/// Why rclone would reject each cache limit (size, age), if it would; empty
/// means unset.
pub fn limit_errors(size: &str, age: &str) -> (Option<&'static str>, Option<&'static str>) {
    let (size, age) = (size.trim(), age.trim());
    (
        (!size.is_empty() && !is_size(size)).then_some("Use a size like 10G or 500M."),
        (!age.is_empty() && !is_duration(age)).then_some("Use a duration like 30m or 12h."),
    )
}

/// Whether rclone reads `s` as a size (`SizeSuffix`): a number with an
/// optional B/K/M/G/T/P/E suffix (`Ki`, `KiB` and `KB` too), or `off`.
pub fn is_size(s: &str) -> bool {
    let s = s.trim();
    if s.eq_ignore_ascii_case("off") {
        return true;
    }
    let num_end = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, suffix) = s.split_at(num_end);
    if num.parse::<f64>().is_err() {
        return false;
    }
    let mut chars = suffix.chars();
    match chars.next() {
        None => true,
        Some(c) if "bBkKmMgGtTpPeE".contains(c) => {
            let rest: String = chars.collect();
            rest.is_empty() || (c != 'b' && c != 'B' && matches!(rest.as_str(), "i" | "iB" | "ib" | "B" | "b"))
        }
        _ => false,
    }
}

/// Whether rclone reads `s` as a duration (`fs.Duration`): plain seconds,
/// `off`, or number+unit runs like `1h30m` (Go's units plus d, w, M, y).
pub fn is_duration(s: &str) -> bool {
    let s = s.trim();
    if s.eq_ignore_ascii_case("off") || (!s.is_empty() && s.parse::<f64>().is_ok()) {
        return true;
    }
    let mut rest = s;
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let num_end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        if rest[..num_end].parse::<f64>().is_err() {
            return false;
        }
        rest = &rest[num_end..];
        let Some(unit) = ["ns", "us", "µs", "ms", "s", "m", "h", "d", "w", "M", "y"]
            .into_iter()
            .filter(|u| rest.starts_with(u))
            .max_by_key(|u| u.len())
        else {
            return false;
        };
        rest = &rest[unit.len()..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_rclone_accepts() {
        for ok in ["10G", "500M", "1.5G", "100", "2Ki", "2KiB", "3MB", "off", " 4g "] {
            assert!(is_size(ok), "{ok}");
        }
        for bad in ["", "10 GB", "G", "ten", "5X", "5Gb!", "1..2G", "Bi"] {
            assert!(!is_size(bad), "{bad}");
        }
    }

    #[test]
    fn durations_rclone_accepts() {
        for ok in ["1h", "30m", "1h30m", "2d", "1w", "90", "1.5h", "300ms", "off", "1M"] {
            assert!(is_duration(ok), "{ok}");
        }
        for bad in ["", "12 hours", "h", "1x", "1h 30m", "-"] {
            assert!(!is_duration(bad), "{bad}");
        }
    }
}
