use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rspace_core::MountConfig;
use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::{Mutex, RwLock, RwLockWriteGuard};

use crate::client::{RcClient, RcError};

/// rclone's mount implementation (`mount/types`). macOS uses the built-in NFS
/// server (no macFUSE); elsewhere rclone's default: FUSE on Linux, WinFsp on
/// Windows.
#[cfg(target_os = "macos")]
const MOUNT_TYPE: Option<&str> = Some("nfsmount");
#[cfg(not(target_os = "macos"))]
const MOUNT_TYPE: Option<&str> = None;

/// Bound on a graceful unmount; past it the mount is assumed wedged (a dead
/// server) and, where the caller allows, forced. Under `SHUTDOWN_TIMEOUT`, so
/// quit still gets to force.
const UNMOUNT_TIMEOUT: Duration = Duration::from_secs(3);

/// The `vfsOpt` of `mount/mount`; rclone parses sizes and durations from the
/// same strings as the CLI flags.
fn vfs_opt(config: &MountConfig) -> Value {
    let mut opt = json!({ "CacheMode": config.cache_mode.as_arg(), "ReadOnly": config.read_only });
    if !config.cache_max_size.is_empty() {
        opt["CacheMaxSize"] = config.cache_max_size.clone().into();
    }
    if !config.cache_max_age.is_empty() {
        opt["CacheMaxAge"] = config.cache_max_age.clone().into();
    }
    opt
}

#[derive(Debug, Error)]
/// A failed mount or unmount. Each reads as one short sentence about the
/// remote; rclone's own wording, when there is any, is [`MountError::detail`].
pub enum MountError {
    #[error("Couldn\u{2019}t mount {remote}")]
    Mount { remote: String, source: RcError },
    #[error("Couldn\u{2019}t unmount {remote}")]
    Unmount { remote: String, source: RcError },
    #[error("{0} is in use. Close files open in it, then try again.")]
    Busy(String),
    #[error("Unmounting {0} timed out")]
    Timeout(String),
    #[error("{0} isn\u{2019}t mounted")]
    NotMounted(String),
}

impl MountError {
    /// rclone's reason, for a failure rclone reported.
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Mount { source, .. } | Self::Unmount { source, .. } => Some(source.to_string().trim().to_string()),
            _ => None,
        }
    }
}

struct ActiveMount {
    /// The path asked for, which a remount reuses.
    requested: PathBuf,
    /// Where rclone mounted it (its `mount/unmount` key): `requested`, or the
    /// drive letter `*` resolved to on Windows.
    served: PathBuf,
    config: MountConfig,
}

/// The daemon's mounts (`mount/mount`), keyed by remote name. They live inside
/// `rcd`: its unlocked config, bandwidth limit and `vfs/*` calls apply, and they
/// end with it, so [`Mounts::release_all`] must run before it stops.
///
/// Ops on one remote run in turn, on different remotes at once. Each holds
/// `gate` shared; replacing or stopping the daemon holds it exclusively.
#[derive(Default)]
pub struct Mounts {
    gate: RwLock<()>,
    active: std::sync::Mutex<HashMap<String, ActiveMount>>,
    turns: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// What to do with a remote's mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountOp {
    Mount,
    Unmount,
    /// Unmount, then mount with new options; a busy mount stays as it was.
    Remount,
}

impl Mounts {
    /// Run `op` on `remote` (`mountpoint` and `config` are for mounting);
    /// returns its result and whether `remote` is mounted after it.
    pub(crate) async fn run(
        &self,
        client: &std::sync::RwLock<RcClient>,
        op: MountOp,
        remote: &str,
        mountpoint: &Path,
        config: &MountConfig,
    ) -> (Result<(), MountError>, bool) {
        let _gate = self.gate.read().await;
        let turn = self.turns.lock().unwrap().entry(remote.to_string()).or_default().clone();
        let _turn = turn.lock().await;
        // Read under the gate: a restart swaps it while holding the gate.
        let client = client.read().unwrap().clone();
        let result = async {
            if op != MountOp::Mount {
                self.unmount(&client, remote).await?;
            }
            if op != MountOp::Unmount {
                self.mount(&client, remote, mountpoint, config).await?;
            }
            Ok(())
        }
        .await;
        (result, self.is_mounted(remote))
    }

    /// Hold off every op, while the daemon is replaced or stopped.
    pub(crate) async fn exclusive(&self) -> RwLockWriteGuard<'_, ()> {
        self.gate.write().await
    }

    /// Whether the gate is free; false while the daemon is replaced or stopped.
    pub(crate) fn idle(&self) -> bool {
        self.gate.try_read().is_ok()
    }

    /// Mount `remote:` at `mountpoint` (Windows: the next free drive letter).
    /// No-op while it is mounted; an entry whose mount went away (ejected in
    /// Finder) is mounted afresh.
    async fn mount(
        &self,
        client: &RcClient,
        remote: &str,
        mountpoint: &Path,
        config: &MountConfig,
    ) -> Result<(), MountError> {
        let served = self.active.lock().unwrap().get(remote).map(|m| m.served.clone());
        if let Some(served) = served {
            if tokio::task::spawn_blocking(move || is_mount(&served)).await.unwrap_or(false) {
                return Ok(());
            }
            self.active.lock().unwrap().remove(remote);
        }
        let owned = owns(remote, mountpoint);
        if owned {
            let _ = std::fs::create_dir_all(mountpoint);
        }
        let target = if cfg!(target_os = "windows") { "*".into() } else { mountpoint.to_string_lossy() };
        let mut params = json!({ "fs": format!("{remote}:"), "mountPoint": target, "vfsOpt": vfs_opt(config) });
        if let Some(kind) = MOUNT_TYPE {
            params["mountType"] = kind.into();
        }
        #[derive(Deserialize)]
        struct Mounted {
            #[serde(rename = "mountPoint")]
            mount_point: PathBuf,
        }
        let served = match client.call_backend::<Mounted>("mount/mount", &params).await {
            Ok(m) => m.mount_point,
            Err(source) => {
                if owned {
                    remove_mountpoint(mountpoint);
                }
                return Err(MountError::Mount { remote: remote.to_string(), source });
            }
        };
        tracing::info!(remote, served = %served.display(), "mounted");
        self.active.lock().unwrap().insert(
            remote.to_string(),
            ActiveMount { requested: mountpoint.to_path_buf(), served, config: config.clone() },
        );
        Ok(())
    }

    /// Unmount `remote`, never forced: a busy mount fails and stays mounted.
    async fn unmount(&self, client: &RcClient, remote: &str) -> Result<(), MountError> {
        let served = self.active.lock().unwrap().get(remote).map(|m| m.served.clone());
        let served = served.ok_or_else(|| MountError::NotMounted(remote.to_string()))?;
        match tokio::time::timeout(UNMOUNT_TIMEOUT, release(client, remote, &served)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(MountError::Timeout(remote.to_string())),
        }
        tracing::info!(remote, "unmounted");
        self.forget(remote).await;
        Ok(())
    }

    /// Unmount everything at once, forcing what won't go, ahead of the daemon
    /// stopping: a mount it served would be left dead, hanging whatever
    /// touches it. Call under [`Mounts::exclusive`]. The entries are kept for
    /// [`Mounts::remount_all`].
    pub(crate) async fn release_all(&self, client: &RcClient) {
        let mut tasks = tokio::task::JoinSet::new();
        for (remote, m) in self.active.lock().unwrap().iter() {
            let (client, remote, served, requested) =
                (client.clone(), remote.clone(), m.served.clone(), m.requested.clone());
            let owned = owns(&remote, &requested);
            tasks.spawn(async move {
                let graceful = tokio::time::timeout(UNMOUNT_TIMEOUT, release(&client, &remote, &served)).await;
                if !matches!(graceful, Ok(Ok(()))) {
                    tracing::warn!(remote, "graceful unmount failed; forcing");
                    let _ = tokio::task::spawn_blocking(move || force_unmount(&served)).await;
                }
                if owned {
                    let _ = tokio::task::spawn_blocking(move || remove_mountpoint(&requested)).await;
                }
            });
        }
        tasks.join_all().await;
    }

    /// Mount again what [`Mounts::release_all`] took down, on a new daemon;
    /// returns the remotes that failed, with why. Call under
    /// [`Mounts::exclusive`].
    pub(crate) async fn remount_all(&self, client: &RcClient) -> Vec<(String, MountError)> {
        let mut failed = Vec::new();
        let released = std::mem::take(&mut *self.active.lock().unwrap());
        for (remote, m) in released {
            if let Err(e) = self.mount(client, &remote, &m.requested, &m.config).await {
                tracing::warn!(remote, error = %e, "remount failed");
                failed.push((remote, e));
            }
        }
        failed
    }

    /// Forget mounts that went away unasked: ejected in Finder, or an unmount
    /// that finished after its timeout. Returns their remotes. One being
    /// mounted or unmounted is left to that op, and a crash's to the restart,
    /// which mounts them again.
    pub(crate) async fn drop_gone(&self, client: &RcClient) -> Vec<String> {
        let Ok(_gate) = self.gate.try_read() else { return Vec::new() };
        let mut gone = Vec::new();
        for remote in self.remotes() {
            let turn = self.turns.lock().unwrap().entry(remote.clone()).or_default().clone();
            let Ok(_turn) = turn.try_lock() else { continue };
            let Some(served) = self.served(&remote) else { continue };
            if tokio::task::spawn_blocking(move || is_mount(&served)).await.unwrap_or(true) {
                continue;
            }
            // Asked after the check: a daemon still up didn't take the mount with it.
            if client.noop().await.is_err() {
                break;
            }
            tracing::info!(remote, "mount went away");
            self.forget(&remote).await;
            gone.push(remote);
        }
        gone
    }

    /// Drop the entry of `remote`, now unmounted, and the folder rspace made
    /// for it. Call in its turn.
    async fn forget(&self, remote: &str) {
        let m = self.active.lock().unwrap().remove(remote).expect("held by this remote's turn");
        if owns(remote, &m.requested) {
            let _ = tokio::task::spawn_blocking(move || remove_mountpoint(&m.requested)).await;
        }
    }

    pub(crate) fn is_mounted(&self, remote: &str) -> bool {
        self.active.lock().unwrap().contains_key(remote)
    }

    pub(crate) fn remotes(&self) -> Vec<String> {
        self.active.lock().unwrap().keys().cloned().collect()
    }

    /// Where `remote` is mounted, while it is.
    pub(crate) fn served(&self, remote: &str) -> Option<PathBuf> {
        self.active.lock().unwrap().get(remote).map(|m| m.served.clone())
    }
}

/// Files `remote`'s mount has yet to upload (`vfs/stats`): queued or in flight.
pub(crate) async fn pending_uploads(client: &RcClient, remote: &str) -> Result<u64, RcError> {
    let stats: Value = client.call("vfs/stats", &json!({ "fs": format!("{remote}:") })).await?;
    let cache = &stats["diskCache"];
    Ok(cache["uploadsQueued"].as_u64().unwrap_or(0) + cache["uploadsInProgress"].as_u64().unwrap_or(0))
}

/// Re-read `dirs` (paths in `remote`, "" its root) in its mount, so changes
/// made through the backend show without waiting out `--dir-cache-time`.
pub(crate) async fn refresh(client: &RcClient, remote: &str, dirs: &[String]) -> Result<(), RcError> {
    let fs = format!("{remote}:");
    // rclone addresses the root only by passing no `dir` keys.
    if dirs.iter().any(|d| d.is_empty()) {
        client.call::<Value>("vfs/refresh", &json!({ "fs": fs })).await?;
    }
    let mut params = json!({ "fs": fs });
    for (i, dir) in dirs.iter().filter(|d| !d.is_empty()).enumerate() {
        params[format!("dir{i}")] = dir.clone().into();
    }
    if params.as_object().is_some_and(|p| p.len() > 1) {
        client.call::<Value>("vfs/refresh", &params).await?;
    }
    Ok(())
}

/// Show `dirs` (paths in `remote`, "" its root) afresh in the mount at
/// `served`, after a [`refresh`]. macOS's NFS client re-reads a folder, and
/// forgets names it found missing, only when the folder's mtime moves; rclone
/// reports the backend's, which cloud remotes (Google Drive, S3) leave as is
/// when a child is added. So the mtime is set through the mount, as rclone
/// does itself for changes made there; rclone keeps a folder's mtime in memory
/// only, so nothing is written to the remote.
#[cfg(target_os = "macos")]
pub(crate) fn touch_dirs(served: &Path, dirs: &[String]) {
    let now = std::time::SystemTime::now();
    for dir in dirs {
        let path = served.join(dir);
        if let Err(e) = std::fs::File::open(&path).and_then(|f| f.set_modified(now)) {
            tracing::debug!(path = %path.display(), error = %e, "touching refreshed folder failed");
        }
    }
}

/// FUSE and WinFsp don't cache folders by their mtime.
#[cfg(not(target_os = "macos"))]
pub(crate) fn touch_dirs(_served: &Path, _dirs: &[String]) {}

/// Gracefully unmount one served mount.
///
/// macOS: rclone's own `mount/unmount` runs `diskutil umount force`, which hangs
/// on its NFS mounts (1.76.1), holding rclone's mount lock. A plain `umount`
/// is instant and rclone sees it, dropping the mount itself, so rclone is never
/// asked. A forced unmount would go unseen; it is left to [`force_unmount`].
#[cfg(target_os = "macos")]
async fn release(_client: &RcClient, remote: &str, served: &Path) -> Result<(), MountError> {
    let (remote, path) = (remote.to_string(), served.to_path_buf());
    tokio::task::spawn_blocking(move || {
        if !is_mount(&path) {
            return Ok(());
        }
        run_quiet("umount", &[path.as_os_str()]);
        if is_mount(&path) { Err(MountError::Busy(remote)) } else { Ok(()) }
    })
    .await
    .unwrap_or(Ok(()))
}

/// Elsewhere rclone unmounts its own (`fusermount -u`, WinFsp); "mount not
/// found" means it already saw the mount go.
#[cfg(not(target_os = "macos"))]
async fn release(client: &RcClient, remote: &str, served: &Path) -> Result<(), MountError> {
    let params = json!({ "mountPoint": served.to_string_lossy() });
    match client.call::<Value>("mount/unmount", &params).await {
        Ok(_) => Ok(()),
        Err(RcError::Status { message, .. }) if message == "mount not found" => Ok(()),
        Err(source) => Err(MountError::Unmount { remote: remote.to_string(), source }),
    }
}

/// Whether `mountpoint` is `remote`'s default folder, which rspace makes and
/// removes; a folder the user chose is theirs. Never on Windows (drive letters).
fn owns(remote: &str, mountpoint: &Path) -> bool {
    !cfg!(target_os = "windows") && rspace_core::default_mountpoint(remote).as_deref() == Some(mountpoint)
}

/// Remove the now-idle mountpoint, and the mount root if it was the last one,
/// so an unmounted remote leaves no stray folder. Bails if it is still a mount
/// (its contents are the remote — never to be touched); otherwise clears the
/// `.DS_Store` Finder leaves behind and removes the empty dir. Only for a
/// folder rspace made: one the user chose stays.
fn remove_mountpoint(mountpoint: &Path) {
    if is_mount(mountpoint) {
        return;
    }
    let _ = std::fs::remove_file(mountpoint.join(".DS_Store"));
    let _ = std::fs::remove_dir(mountpoint);
    if let Some(parent) = mountpoint.parent() {
        let _ = std::fs::remove_file(parent.join(".DS_Store"));
        let _ = std::fs::remove_dir(parent);
    }
}

/// Clear mounts left by a crashed run, before its orphaned daemon is reaped:
/// a plain unmount first (the orphan still serves, so rclone lets go and exits
/// without its hanging `diskutil`), forced if busy or dead. The mount table
/// plus the known locations (the root, folders chosen per remote) are the
/// source of truth.
pub fn reap_orphans(mount_root: &Path, custom: &[PathBuf]) {
    let table = mount_table();
    let ours = parse_under(&table, mount_root);
    let chosen = custom.iter().map(|p| resolved(p)).filter(|p| parse_under(&table, p).contains(p));
    for (mp, owned) in ours.into_iter().map(|p| (p, true)).chain(chosen.map(|p| (p, false))) {
        tracing::warn!(mountpoint = %mp.display(), "reaping mount left by a previous run");
        #[cfg(target_os = "macos")]
        run_quiet("umount", &[mp.as_os_str()]);
        if is_mount(&mp) {
            force_unmount(&mp);
        }
        if is_mount(&mp) {
            // macOS unmounts by path only; with the folder gone it can't.
            tracing::error!(mountpoint = %mp.display(), "stale mount can't be removed; a restart clears it");
            continue;
        }
        if owned {
            remove_mountpoint(&mp);
        }
    }
}

/// The `mount` command's output; empty if it can't run.
#[cfg(unix)]
fn mount_table() -> String {
    std::process::Command::new("mount")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(not(unix))]
fn mount_table() -> String {
    String::new()
}

/// The mountpoints in `table` under `root`.
fn parse_under(table: &str, root: &Path) -> Vec<PathBuf> {
    let root = root.to_string_lossy();
    table.lines().filter_map(|line| parse_mountpoint(line, &root)).collect()
}

/// The mountpoint under `root` in a `mount` line: `<src> on <mountpoint> (opts)`
/// (macOS) or `<src> on <mountpoint> type <fs> (opts)` (Linux).
///
/// Anchored on `root` and trimmed from the end: rclone permits spaces in remote
/// names, so the first ` on ` / ` type ` is not reliably a field boundary.
fn parse_mountpoint(line: &str, root: &str) -> Option<PathBuf> {
    let rest = &line[line.find(root)?..];
    // Options always trail in parens; nothing before them is ours.
    let rest = rest.rfind(" (").map_or(rest, |i| &rest[..i]).trim_end();
    // Linux appends `type <fs>`; an fs type is a single token, so a ` type `
    // followed by more words is part of the remote's name, not the suffix.
    let mountpoint = match rest.rfind(" type ") {
        Some(i) if !rest[i + " type ".len()..].contains(' ') => &rest[..i],
        _ => rest,
    };
    Some(PathBuf::from(mountpoint))
}

/// Whether the mount table lists `mountpoint`. Never `stat`s it: on a dead
/// mount (its server gone) that fails, and reading the failure as "not a
/// mount" deleted the folder under it, orphaning the mount for good. Only the
/// parent, a local folder, is resolved, to match the table's real paths.
/// An unreadable table (a real one lists `/`) counts as mounted, the safe side.
#[cfg(unix)]
fn is_mount(mountpoint: &Path) -> bool {
    let path = resolved(mountpoint);
    let table = mount_table();
    table.is_empty() || parse_under(&table, &path).contains(&path)
}

/// `path` with its parent resolved (`/tmp` is `/private/tmp` on macOS), as the
/// mount table lists it; `path` itself is never `stat`ed.
fn resolved(path: &Path) -> PathBuf {
    match (path.parent().and_then(|p| p.canonicalize().ok()), path.file_name()) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

/// Windows mounts a drive letter, which exists exactly while mounted.
#[cfg(not(unix))]
fn is_mount(mountpoint: &Path) -> bool {
    mountpoint.exists()
}

/// Detach a busy or dead mount. macOS: `umount -f` (no hang on a dead server).
#[cfg(target_os = "macos")]
fn force_unmount(mountpoint: &Path) {
    run_quiet("umount", &["-f".as_ref(), mountpoint.as_os_str()]);
}

/// Linux: lazy (`-z`), so a busy mount detaches once free.
#[cfg(target_os = "linux")]
fn force_unmount(mountpoint: &Path) {
    run_quiet("fusermount", &["-uz".as_ref(), mountpoint.as_os_str()]);
}

/// Run an unmount tool, ignoring its output; callers check the mount table.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_quiet(program: &str, args: &[&std::ffi::OsStr]) {
    let _ = std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Windows: the daemon exiting releases the drive letter (WinFsp).
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn force_unmount(_mountpoint: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn parses_mountpoints_with_spaces_in_the_remote_name() {
        let root = "/Users/u/rspace";
        let mac = |l| parse_mountpoint(l, root);
        assert_eq!(mac("srv on /Users/u/rspace/docs (nfs, nodev)").unwrap(), PathBuf::from("/Users/u/rspace/docs"));
        // ` type ` and ` on ` are legal inside an rclone remote name.
        assert_eq!(
            mac("srv on /Users/u/rspace/my type of docs (nfs, nodev)").unwrap(),
            PathBuf::from("/Users/u/rspace/my type of docs")
        );
        assert_eq!(mac("srv on /Users/u/rspace/add on (nfs)").unwrap(), PathBuf::from("/Users/u/rspace/add on"));
        // Linux appends `type <fs>`, a single token, which is stripped.
        assert_eq!(
            mac("srv on /Users/u/rspace/my type of docs type nfs4 (rw)").unwrap(),
            PathBuf::from("/Users/u/rspace/my type of docs")
        );
        // Mounts outside the root are not ours.
        assert!(mac("/dev/disk1 on / (apfs, local)").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn plain_dir_is_not_a_mount() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_mount(dir.path()));
    }

    #[test]
    fn vfs_opt_omits_unset_limits() {
        let mut config = MountConfig { read_only: true, ..Default::default() };
        assert_eq!(vfs_opt(&config), json!({ "CacheMode": "writes", "ReadOnly": true }));
        config.cache_max_size = "10G".into();
        config.cache_max_age = "2h".into();
        assert_eq!(vfs_opt(&config)["CacheMaxSize"], "10G");
        assert_eq!(vfs_opt(&config)["CacheMaxAge"], "2h");
    }
}
