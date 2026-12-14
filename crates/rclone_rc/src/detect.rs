use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

pub const INSTALL_URL: &str = "https://rclone.org/install/";

/// Oldest supported rclone: `config/oauthstop` (1.75.0) and the long-running
/// `rcd` memory-leak fixes (1.75.1).
pub const MIN_VERSION: (u32, u32, u32) = (1, 75, 1);

/// Why rclone `version` (as it prints it) is rejected for being below [`MIN_VERSION`].
pub fn too_old(version: &str) -> String {
    let (major, minor, patch) = MIN_VERSION;
    format!("{version} is too old; rspace needs v{major}.{minor}.{patch} or newer")
}

const BIN: &str = if cfg!(windows) { "rclone.exe" } else { "rclone" };

#[derive(Debug, Clone)]
pub struct Rclone {
    pub path: PathBuf,
    pub version: String,
}

impl Rclone {
    /// At least [`MIN_VERSION`]. An unparseable version (custom build) passes:
    /// refusing a working binary on a guess would be worse.
    pub fn is_supported(&self) -> bool {
        parse_version(&self.version).is_none_or(|v| v >= MIN_VERSION)
    }
}

/// `(major, minor, patch)` from `rclone version`'s first line, e.g.
/// `rclone v1.76.1`, `rclone v1.77.0-beta.9001.abc`, `rclone v1.60.1-DEV`.
fn parse_version(line: &str) -> Option<(u32, u32, u32)> {
    let v = line.split_whitespace().find_map(|w| w.strip_prefix('v'))?;
    let core = v.split(|c: char| !(c.is_ascii_digit() || c == '.')).next()?;
    let mut parts = core.split('.').map(str::parse::<u32>);
    Some((parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?))
}

#[derive(Debug, Error)]
#[error("rclone not found; install it from {INSTALL_URL}")]
pub struct NotFound;

/// Locate the rclone binary: `PATH` first, then well-known install locations.
///
/// A GUI app launched from Finder/Dock inherits a minimal `PATH`, so the
/// fallback locations matter even when rclone is on the user's shell `PATH`.
pub fn detect() -> Result<Rclone, NotFound> {
    // A candidate counts only if it runs: an unexecutable file on PATH must
    // not mask a working binary further down. Likewise an outdated one is used
    // only when nothing supported exists (so the UI can say it's too old).
    let mut outdated = None;
    for found in candidates().filter_map(|path| version(&path).map(|version| Rclone { path, version })) {
        if found.is_supported() {
            return Ok(found);
        }
        outdated.get_or_insert(found);
    }
    outdated.ok_or(NotFound)
}

/// Validate a user-supplied rclone path (e.g. from settings): returns its
/// version, or `None` when it isn't a working rclone binary.
pub fn from_path(path: impl Into<PathBuf>) -> Option<Rclone> {
    let path = path.into();
    let version = version(&path)?;
    Some(Rclone { path, version })
}

/// A user-chosen binary: a working, supported rclone, or why it isn't one.
pub fn check_path(path: &str) -> Result<Rclone, String> {
    match from_path(path) {
        None => Err(format!("No working rclone at \u{201c}{path}\u{201d}")),
        Some(found) if !found.is_supported() => Err(too_old(&found.version)),
        Some(found) => Ok(found),
    }
}

/// Every plausible rclone, `PATH` first then the well-known install dirs. All
/// of them, not just the first: `detect` runs each until one answers `version`.
fn candidates() -> impl Iterator<Item = PathBuf> {
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join(BIN));
    on_path.chain(known_locations()).filter(|c| c.is_file())
}

fn known_locations() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "macos") {
        dirs.push("/opt/homebrew/bin".into()); // Apple-silicon Homebrew
        dirs.push("/usr/local/bin".into()); // Intel Homebrew
    }
    if cfg!(unix) {
        dirs.push("/usr/bin".into());
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(Path::new(&home).join(".local/bin"));
        }
    }
    if cfg!(windows)
        && let Some(local) = std::env::var_os("LOCALAPPDATA")
    {
        dirs.push(Path::new(&local).join("Microsoft\\WinGet\\Links"));
    }
    dirs.into_iter().map(|d| d.join(BIN)).collect()
}

fn version(path: &Path) -> Option<String> {
    let output = Command::new(path).arg("version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout).lines().next().map(|l| l.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_release_beta_and_dev_versions() {
        assert_eq!(parse_version("rclone v1.76.1"), Some((1, 76, 1)));
        assert_eq!(parse_version("rclone v1.77.0-beta.9001.abc1234"), Some((1, 77, 0)));
        assert_eq!(parse_version("rclone v1.60.1-DEV"), Some((1, 60, 1)));
        assert_eq!(parse_version("rclone custom"), None);
    }

    #[test]
    fn minimum_version_gate() {
        let at = |v: &str| Rclone { path: PathBuf::new(), version: v.into() }.is_supported();
        assert!(at("rclone v1.75.1"));
        assert!(at("rclone v1.76.0"));
        assert!(!at("rclone v1.75.0"));
        assert!(!at("rclone v1.60.1-DEV"));
        assert!(at("rclone custom"));
    }

    #[test]
    fn binary_name_matches_platform() {
        if cfg!(windows) {
            assert_eq!(BIN, "rclone.exe");
        } else {
            assert_eq!(BIN, "rclone");
        }
    }
}
