/// `dir`'s path as rspace writes remote paths: `/`-separated. Canonical, since
/// macOS temp dirs sit behind the `/var` → `/private/var` symlink, which rclone's
/// local backend doesn't follow.
pub fn remote_path(dir: &tempfile::TempDir) -> String {
    let path = dir.path().canonicalize().unwrap().to_string_lossy().into_owned();
    if cfg!(windows) { path.trim_start_matches(r"\\?\").replace('\\', "/") } else { path }
}
