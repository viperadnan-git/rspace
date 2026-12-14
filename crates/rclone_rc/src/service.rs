use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, oneshot};

use std::path::PathBuf;

use crate::RcError;
use crate::client::{ConfigPaths, ConfigStep, Entry, FsInfo, JobStatus, Provider, RcClient, RemoteInfo, Stats};
use crate::daemon::{Daemon, SHUTDOWN_TIMEOUT, SharedDaemon};

/// Bound on one mount's `vfs/stats`, a status not worth a wait.
const UPLOADS_TIMEOUT: Duration = Duration::from_secs(2);
use crate::mount::{MountError, MountOp, Mounts};
use rspace_core::MountConfig;

/// Aborts a spawned task when dropped — used so an unfinished interactive
/// config request is cancelled if the caller drops the future.
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug, Error)]
pub enum ServiceError {
    #[error(transparent)]
    Rc(#[from] RcError),
    #[error("backend task cancelled")]
    Cancelled,
    #[error("daemon restart: {0}")]
    Daemon(String),
    #[error(transparent)]
    Mount(#[from] MountError),
    #[error("invalid arguments for {0}")]
    InvalidArgs(&'static str),
}

impl ServiceError {
    /// The daemon can't read the encrypted rclone config until it is unlocked.
    pub fn is_config_locked(&self) -> bool {
        matches!(self, ServiceError::Rc(RcError::ConfigLocked))
    }

    pub fn is_job_not_found(&self) -> bool {
        matches!(self, ServiceError::Rc(RcError::JobNotFound))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferMode {
    Copy,
    Move,
}

impl TransferMode {
    fn dir_method(self) -> &'static str {
        match self {
            Self::Copy => "sync/copy",
            Self::Move => "sync/move",
        }
    }

    fn file_method(self) -> &'static str {
        match self {
            Self::Copy => "operations/copyfile",
            Self::Move => "operations/movefile",
        }
    }

    pub fn operation(self) -> Operation {
        match self {
            Self::Copy => Operation::Copy,
            Self::Move => Operation::Move,
        }
    }

    pub fn cli_verb(self, is_dir: bool) -> &'static str {
        self.operation().cli_verb(is_dir)
    }
}

use crate::ops::{ArgValue, Operation, basename, fs_split, join, split_parent, transfer};

/// Bridge between the UI executor and the rclone daemon: RC calls run on the
/// tokio runtime, results return over a oneshot the UI awaits. Cloneable.
///
/// Owns the daemon so it can be restarted: the client lives behind a swap-able
/// handle, so when [`restart_daemon`] spawns a fresh `rcd` on a new port every
/// clone of the service picks up the new endpoint automatically.
///
/// [`restart_daemon`]: Service::restart_daemon
#[derive(Clone)]
pub struct Service {
    handle: Handle,
    client: Arc<RwLock<RcClient>>,
    daemon: SharedDaemon,
    /// Lock order: [`Mounts::exclusive`] before `daemon`.
    mounts: Arc<Mounts>,
    /// Backend capabilities per remote name, fetched with its first listing and
    /// dropped when the remote's config changes.
    fs_info: Arc<RwLock<HashMap<String, Arc<FsInfo>>>>,
    /// Whether sync calls can return a `combined` report (rclone 1.76+); read
    /// once from the daemon.
    sync_reports: Arc<tokio::sync::OnceCell<bool>>,
}

impl Service {
    /// Take ownership of a started [`Daemon`], exposing it as a restartable
    /// service.
    pub fn from_daemon(handle: Handle, daemon: Daemon) -> Self {
        let client = Arc::new(RwLock::new(daemon.client().clone()));
        Self {
            handle,
            client,
            daemon: Arc::new(Mutex::new(daemon)),
            mounts: Arc::default(),
            fs_info: Arc::new(RwLock::new(HashMap::new())),
            sync_reports: Arc::default(),
        }
    }

    /// Tear down mounts and the daemon on a termination signal, then exit:
    /// `kill_on_drop` doesn't run when a signal kills the process.
    pub fn install_signal_cleanup(&self) {
        #[cfg(any(unix, windows))]
        {
            let service = self.clone();
            self.handle.spawn(async move {
                crate::daemon::termination_signal().await;
                service.shutdown().await;
                std::process::exit(130);
            });
        }
    }

    fn client(&self) -> RcClient {
        self.client.read().unwrap().clone()
    }

    /// Restart the daemon: stop `rcd`, spawn a fresh one with the same launch
    /// settings, and swap in the new client so all service clones use the new
    /// endpoint. Mounts live in the daemon, so they are taken down first and
    /// mounted again on the new one; returns those that failed, with why. If
    /// the new daemon fails to start they stay listed, for the next restart.
    pub async fn restart_daemon(&self) -> Result<Vec<(String, MountError)>, ServiceError> {
        let (mounts, daemon, client) = (self.mounts.clone(), self.daemon.clone(), self.client.clone());
        let (tx, rx) = oneshot::channel();
        self.handle.spawn(async move {
            // Swapped under the gate: a mount op waiting on it must use the new client.
            let _gate = mounts.exclusive().await;
            let mut daemon = daemon.lock().await;
            mounts.release_all(daemon.client()).await;
            let sent = match daemon.restart().await {
                Ok(new_client) => {
                    *client.write().unwrap() = new_client.clone();
                    drop(daemon);
                    Ok(mounts.remount_all(&new_client).await)
                }
                Err(e) => Err(ServiceError::Daemon(e.to_string())),
            };
            let _ = tx.send(sent);
        });
        rx.await.map_err(|_| ServiceError::Cancelled)?
    }

    /// Whether `rcd` exited on its own; its mounts are dead until
    /// [`Self::restart_daemon`].
    pub async fn daemon_crashed(&self) -> bool {
        let daemon = self.daemon.clone();
        let (tx, rx) = oneshot::channel();
        self.handle.spawn(async move {
            let _ = tx.send(daemon.lock().await.crashed());
        });
        rx.await.unwrap_or(false)
    }

    /// [`Self::shutdown`] from a thread outside the runtime (the UI's quit hook).
    pub fn shutdown_blocking(&self) {
        self.handle.block_on(self.shutdown());
    }

    /// Unmount everything, then stop the daemon; each bounded, so a hung
    /// unmount (dead NFS server) or a daemon that won't exit can't stall quit.
    pub async fn shutdown(&self) {
        let release = async {
            let _gate = self.mounts.exclusive().await;
            self.mounts.release_all(&self.client()).await
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, release).await.is_err() {
            tracing::warn!("unmounting timed out; stopping the daemon anyway");
        }
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, async { self.daemon.lock().await.shutdown().await }).await.is_err() {
            tracing::warn!("shutdown timed out; exiting anyway");
        }
    }

    /// Run `op` on `remote:`, mounting at `mountpoint` with `config`'s VFS
    /// options (no macFUSE, no sudo). Returns the result and whether `remote`
    /// is mounted after it: a failed remount may leave it unmounted.
    pub async fn mount_op(
        &self,
        op: MountOp,
        remote: String,
        mountpoint: PathBuf,
        config: MountConfig,
    ) -> (Result<(), ServiceError>, bool) {
        let this = self.clone();
        let (tx, rx) = oneshot::channel();
        self.handle.spawn(async move {
            let (result, mounted) = this.mounts.run(&this.client, op, &remote, &mountpoint, &config).await;
            let _ = tx.send((result.map_err(ServiceError::Mount), mounted));
        });
        rx.await.unwrap_or((Err(ServiceError::Cancelled), false))
    }

    pub fn is_mounted(&self, remote: &str) -> bool {
        self.mounts.is_mounted(remote)
    }

    pub async fn config_paths(&self) -> Result<ConfigPaths, ServiceError> {
        self.run(|c| async move { c.config_paths().await }).await
    }

    /// Freshen mounted views of `dirs` (remote, path) after rspace changed them
    /// through the backend, which a mount doesn't see. Best effort; absolute
    /// paths lie outside a mount's root and are skipped.
    pub fn refresh_mounts(&self, dirs: &[(String, String)]) {
        let (this, dirs) = (self.clone(), dirs.to_vec());
        self.handle.spawn(async move {
            let mounted = this.mounts.remotes();
            let mut by_remote: HashMap<String, Vec<String>> = HashMap::new();
            for (remote, dir) in dirs {
                if mounted.contains(&remote) && !dir.starts_with('/') {
                    by_remote.entry(remote).or_default().push(dir);
                }
            }
            for (remote, dirs) in by_remote {
                if let Err(e) = crate::mount::refresh(&this.client(), &remote, &dirs).await {
                    tracing::debug!(remote, error = %e, "vfs/refresh failed");
                    continue;
                }
                if let Some(served) = this.mounts.served(&remote) {
                    tokio::task::spawn_blocking(move || crate::mount::touch_dirs(&served, &dirs));
                }
            }
        });
    }

    /// Files each mount has yet to upload (`vfs/stats`), for those with any;
    /// `None` while the daemon is being replaced.
    pub async fn pending_uploads(&self) -> Option<Vec<(String, u64)>> {
        if !self.mounts.idle() {
            return None;
        }
        let client = self.client();
        let mut tasks = tokio::task::JoinSet::new();
        for remote in self.mounts.remotes() {
            let client = client.clone();
            tasks.spawn_on(
                async move {
                    let stats = tokio::time::timeout(UPLOADS_TIMEOUT, crate::mount::pending_uploads(&client, &remote));
                    match stats.await {
                        Ok(Ok(n)) => Some((remote, n)),
                        Ok(Err(e)) => {
                            tracing::warn!(remote, error = %e, "vfs/stats failed");
                            None
                        }
                        Err(_) => None,
                    }
                },
                &self.handle,
            );
        }
        let mut pending: Vec<_> = tasks.join_all().await.into_iter().flatten().filter(|(_, n)| *n > 0).collect();
        pending.sort();
        Some(pending)
    }

    /// [`Self::pending_uploads`] for the quit guard, which must answer at once.
    pub fn pending_uploads_blocking(&self) -> Vec<(String, u64)> {
        self.handle.block_on(self.pending_uploads()).unwrap_or_default()
    }

    async fn run<T, Fut>(&self, call: impl FnOnce(RcClient) -> Fut + Send + 'static) -> Result<T, ServiceError>
    where
        T: Send + 'static,
        Fut: std::future::Future<Output = Result<T, RcError>> + Send,
    {
        let (tx, rx) = oneshot::channel();
        let client = self.client();
        self.handle.spawn(async move {
            let _ = tx.send(call(client).await);
        });
        rx.await.map_err(|_| ServiceError::Cancelled)?.map_err(Into::into)
    }

    /// Like [`run`], but dropping the returned future aborts the request — which
    /// disconnects the client so rclone tears down any pending OAuth callback server.
    async fn run_cancellable<T, Fut>(
        &self,
        call: impl FnOnce(RcClient) -> Fut + Send + 'static,
    ) -> Result<T, ServiceError>
    where
        T: Send + 'static,
        Fut: std::future::Future<Output = Result<T, RcError>> + Send,
    {
        let (tx, rx) = oneshot::channel();
        let client = self.client();
        let task = self.handle.spawn(async move {
            let _ = tx.send(call(client).await);
        });
        let _abort = AbortOnDrop(task.abort_handle());
        rx.await.map_err(|_| ServiceError::Cancelled)?.map_err(Into::into)
    }

    pub async fn ping(&self) -> Result<(), ServiceError> {
        self.run(|c| async move { c.noop().await }).await
    }

    pub async fn remotes(&self) -> Result<Vec<RemoteInfo>, ServiceError> {
        self.run(|c| async move { c.remotes().await }).await
    }

    pub async fn config_delete(&self, name: String) -> Result<(), ServiceError> {
        self.fs_info.write().unwrap().remove(&name);
        self.run(move |c| async move { c.config_delete(&name).await }).await
    }

    /// The remote's backend capabilities, once its first listing has loaded.
    pub fn fs_info(&self, remote: &str) -> Option<Arc<FsInfo>> {
        self.fs_info.read().unwrap().get(remote).cloned()
    }

    /// Stop rclone's local OAuth webserver (best-effort; errors if none running).
    pub async fn config_oauth_stop(&self) -> Result<(), ServiceError> {
        self.run(|c| async move { c.config_oauth_stop().await }).await
    }

    /// Limit all transfers, mounts' included, to `rate` (rclone spec, e.g.
    /// `"10M"`), or lift the limit with `None`.
    pub async fn set_bwlimit(&self, rate: Option<String>) -> Result<(), ServiceError> {
        // Held throughout, so a restart can't launch with the old limit.
        let mut daemon = self.daemon.lock().await;
        let spec = rate.clone().unwrap_or_else(|| "off".into());
        self.run(move |c| async move { c.bwlimit(&spec).await }).await?;
        daemon.bwlimit = rate;
        Ok(())
    }

    /// Unlock an encrypted config with `password`, verified by reading the
    /// remote list (rclone accepts any password at `config/unlock` itself). A
    /// wrong password fails with [`RcError::ConfigLocked`] and is not kept.
    pub async fn unlock_config(&self, password: String) -> Result<(), ServiceError> {
        // Held throughout, so a restart can't launch still locked.
        let mut daemon = self.daemon.lock().await;
        let attempt = password.clone();
        self.run(move |c| async move {
            c.config_unlock(&attempt).await?;
            c.list_remotes().await.map(|_| ())
        })
        .await?;
        daemon.launch.config_pass = Some(password);
        Ok(())
    }

    pub async fn config_oauth_url(&self) -> Result<Option<String>, ServiceError> {
        self.run(|c| async move { c.config_oauth_url().await }).await
    }

    pub async fn config_providers(&self) -> Result<Vec<Provider>, ServiceError> {
        self.run(|c| async move { c.config_providers().await }).await
    }

    pub async fn config_get(&self, name: String) -> Result<serde_json::Map<String, serde_json::Value>, ServiceError> {
        self.run(move |c| async move { c.config_get(&name).await }).await
    }

    pub async fn config_create(
        &self,
        name: String,
        kind: String,
        parameters: serde_json::Value,
        opt: serde_json::Value,
    ) -> Result<ConfigStep, ServiceError> {
        self.fs_info.write().unwrap().remove(&name);
        self.run_cancellable(move |c| async move { c.config_create(&name, &kind, parameters, opt).await }).await
    }

    pub async fn config_update(
        &self,
        name: String,
        parameters: serde_json::Value,
        opt: serde_json::Value,
    ) -> Result<ConfigStep, ServiceError> {
        self.fs_info.write().unwrap().remove(&name);
        self.run_cancellable(move |c| async move { c.config_update(&name, parameters, opt).await }).await
    }

    pub async fn download(
        &self,
        remote: String,
        path: String,
        is_dir: bool,
        dest: std::path::PathBuf,
        group: String,
    ) -> Result<u64, ServiceError> {
        let (method, params) = transfer(false, (&format!("{remote}:"), &path, is_dir), ("", &dest.to_string_lossy()));
        self.submit(method, params, group).await
    }

    /// Build and submit a registry [`Operation`] from resolved `args` — the
    /// single dispatch + validation point shared by the context menu and palette.
    pub async fn run_operation(&self, op: Operation, args: Vec<ArgValue>, group: String) -> Result<u64, ServiceError> {
        let (method, params) = op.build(&args).ok_or(ServiceError::InvalidArgs(op.label()))?;
        self.submit(method, params, group).await
    }

    pub async fn move_to(
        &self,
        remote: String,
        from: String,
        new_name: String,
        is_dir: bool,
        group: String,
    ) -> Result<u64, ServiceError> {
        let args = vec![ArgValue::Path { remote, path: from, is_dir }, ArgValue::Name(new_name)];
        self.run_operation(Operation::Rename, args, group).await
    }

    pub async fn mkdir(&self, remote: String, path: String, group: String) -> Result<u64, ServiceError> {
        let (parent, name) = split_parent(&path);
        let args = vec![ArgValue::Path { remote, path: parent, is_dir: true }, ArgValue::Name(name)];
        self.run_operation(Operation::MakeDir, args, group).await
    }

    pub async fn upload(
        &self,
        local: String,
        remote: String,
        dst_dir: String,
        is_dir: bool,
        group: String,
    ) -> Result<u64, ServiceError> {
        // `local` is a native OS path, so split with `Path`; `split_parent`
        // only knows the '/'-separated remote form.
        let local_path = std::path::Path::new(&local);
        let name = local_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| local.clone());
        let parent = local_path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let (method, params) = if is_dir {
            (
                TransferMode::Copy.dir_method(),
                serde_json::json!({
                    "srcFs": local,
                    "dstFs": format!("{remote}:{}", join(&dst_dir, &name)),
                    "createEmptySrcDirs": true,
                }),
            )
        } else {
            (
                TransferMode::Copy.file_method(),
                serde_json::json!({
                    "srcFs": parent,
                    "srcRemote": &name,
                    "dstFs": format!("{remote}:{dst_dir}"),
                    "dstRemote": &name,
                }),
            )
        };
        self.submit(method, params, group).await
    }

    pub async fn read_file(&self, remote: String, path: String, max_bytes: u64) -> Result<Vec<u8>, ServiceError> {
        self.run(move |c| async move { c.fetch_object(&remote, &path, max_bytes).await }).await
    }

    /// Copy a single file to the local directory `dir`, keeping its name;
    /// waits for it, unlike the tracked [`Service::download`].
    pub async fn fetch_to(&self, remote: &str, path: &str, dir: &std::path::Path) -> Result<PathBuf, ServiceError> {
        let (method, params) = transfer(false, (&format!("{remote}:"), path, false), ("", &dir.to_string_lossy()));
        self.query(method, params).await?;
        Ok(dir.join(basename(path)))
    }

    /// Run a synchronous rc call (an op, check, or dry run) and wait for its
    /// result; never time-bounded, since backend work takes as long as it takes.
    pub async fn query(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, ServiceError> {
        self.run(move |c| async move { c.call_backend::<serde_json::Value>(method, &params).await }).await
    }

    async fn sync_reports(&self) -> Result<bool, ServiceError> {
        let reports = self
            .sync_reports
            .get_or_try_init(|| async { self.run(|c| async move { c.version().await }).await.map(|v| v >= (1, 76, 0)) })
            .await?;
        Ok(*reports)
    }

    /// Compare `src_fs` vs `dst_fs` recursively with rclone's own logic,
    /// returning the per-file diff.
    ///
    /// One-way modes use a dry-run `sync/copy` report: exactly what a sync would
    /// transfer (its report equals `sync/sync`'s, and copy can never delete
    /// should the dry-run flag be lost). Bisync, and rclone < 1.76 (no sync
    /// reports), use `operations/check` (size/hash).
    pub async fn compare(
        &self,
        mode: crate::sync::SyncMode,
        src_fs: String,
        dst_fs: String,
    ) -> Result<Vec<crate::sync::DiffEntry>, ServiceError> {
        if mode != crate::sync::SyncMode::Bisync && self.sync_reports().await? {
            let params = serde_json::json!({
                "srcFs": src_fs, "dstFs": dst_fs, "combined": true, "_config": { "DryRun": true },
            });
            let v = self.query("sync/copy", params).await?;
            let lines = v.get("combined").and_then(serde_json::Value::as_array).ok_or_else(|| {
                ServiceError::Rc(RcError::Status { status: 0, message: "could not read the comparison result".into() })
            })?;
            return Ok(crate::sync::parse_combined(lines));
        }
        let params = serde_json::json!({ "srcFs": src_fs, "dstFs": dst_fs, "match": true });
        let v = self.query("operations/check", params).await?;
        // An empty parse must mean "identical", never "not understood": both
        // read as zero differences, and Mirror deletes on that basis.
        const KEYS: [&str; 5] = ["missingOnDst", "missingOnSrc", "differ", "error", "match"];
        if !KEYS.iter().any(|k| v.get(k).is_some()) {
            return Err(ServiceError::Rc(RcError::Status {
                status: 0,
                message: "could not read the comparison result".into(),
            }));
        }
        Ok(crate::sync::parse_check(&v))
    }

    /// Reconcile `src_fs` → `dst_fs` (or bidirectionally, for bisync) as an async
    /// job. Bisync's first run for a pair needs `resync` to establish a baseline.
    pub async fn run_sync(
        &self,
        mode: crate::sync::SyncMode,
        src_fs: String,
        dst_fs: String,
        resync: bool,
        group: String,
    ) -> Result<u64, ServiceError> {
        use crate::sync::SyncMode;
        let (method, params) = match mode {
            SyncMode::Copy => {
                ("sync/copy", serde_json::json!({ "srcFs": src_fs, "dstFs": dst_fs, "createEmptySrcDirs": true }))
            }
            SyncMode::Mirror => {
                ("sync/sync", serde_json::json!({ "srcFs": src_fs, "dstFs": dst_fs, "createEmptySrcDirs": true }))
            }
            SyncMode::Bisync => {
                ("sync/bisync", serde_json::json!({ "path1": src_fs, "path2": dst_fs, "resync": resync }))
            }
        };
        self.submit(method, params, group).await
    }

    async fn submit(
        &self,
        method: &'static str,
        params: serde_json::Value,
        group: String,
    ) -> Result<u64, ServiceError> {
        tracing::debug!(method, ?params, "submit job");
        // rclone makes a copy's destination only when it writes a file, so an
        // empty folder would vanish; `createEmptySrcDirs` covers only subfolders.
        if method == "sync/copy"
            && params["createEmptySrcDirs"] == true
            && let Some(dst) = params["dstFs"].as_str()
        {
            self.query("operations/mkdir", serde_json::json!({ "fs": dst, "remote": "" })).await?;
        }
        self.run(move |c| async move { c.call_async(method, params, &group).await }).await
    }

    /// Permanently delete `remote:path` as an async job. `is_dir` (from rclone's
    /// own listing) picks `purge` for a directory vs `deletefile` for a file.
    pub async fn delete(&self, remote: String, path: String, is_dir: bool, group: String) -> Result<u64, ServiceError> {
        let args = vec![ArgValue::Path { remote, path, is_dir }];
        self.run_operation(Operation::Delete, args, group).await
    }

    pub async fn job_status(&self, jobid: u64) -> Result<JobStatus, ServiceError> {
        self.run(move |c| async move { c.job_status(jobid).await }).await
    }

    pub async fn stats(&self, group: String) -> Result<Stats, ServiceError> {
        self.run(move |c| async move { c.stats(&group).await }).await
    }

    pub async fn job_stop(&self, jobid: u64) -> Result<(), ServiceError> {
        self.run(move |c| async move { c.job_stop(jobid).await }).await
    }

    /// The files of stats group `group` that failed, with rclone's reason.
    pub async fn failed_transfers(&self, group: String) -> Result<Vec<crate::Transfer>, ServiceError> {
        let mut all = self.run(move |c| async move { c.transferred(&group).await }).await?;
        all.retain(|t| !t.error.is_empty());
        Ok(all)
    }

    pub async fn stats_delete(&self, group: String) -> Result<(), ServiceError> {
        self.run(move |c| async move { c.stats_delete(&group).await }).await
    }

    pub async fn list_dir(&self, remote: &str, path: &str) -> Result<Vec<Entry>, ServiceError> {
        tracing::debug!(remote, path, "list dir start");
        let start = std::time::Instant::now();
        let (fs, rel) = fs_split(remote, path);
        let (cache, name) = (self.fs_info.clone(), remote.to_string());
        let known = cache.read().unwrap().contains_key(remote);
        let mut result = self
            .run(move |c| async move {
                // Capabilities ride along with the first listing of a remote.
                let info = async {
                    if !known && let Ok(info) = c.fsinfo(&fs).await {
                        cache.write().unwrap().insert(name, Arc::new(info));
                    }
                };
                tokio::join!(info, c.list(&fs, &rel)).1
            })
            .await;
        if let Ok(entries) = &mut result {
            reroot(path, entries);
        }
        let ms = start.elapsed().as_millis() as u64;
        match &result {
            Ok(entries) => tracing::debug!(remote, path, count = entries.len(), elapsed_ms = ms, "list dir done"),
            Err(e) => tracing::warn!(remote, path, elapsed_ms = ms, error = %e, "list dir failed"),
        }
        result
    }

    /// rclone bounds files server-side (longest word); client narrows dirs with [`Matcher`].
    pub async fn search(&self, remote: &str, path: &str, query: &str) -> Result<Vec<Entry>, ServiceError> {
        tracing::debug!(remote, path, query, "search start");
        let start = std::time::Instant::now();
        let ((fs, rel), owned_query) = (fs_split(remote, path), query.to_string());
        // Dropped when superseded by another search; rclone stops walking.
        let mut result =
            self.run_cancellable(move |c| async move { c.list_filtered(&fs, &rel, &owned_query).await }).await;
        if let Ok(entries) = &mut result {
            reroot(path, entries);
            let matcher = crate::client::Matcher::new(query);
            entries.retain(|e| matcher.matches(&e.name));
        }
        let ms = start.elapsed().as_millis() as u64;
        match &result {
            Ok(entries) => tracing::debug!(remote, path, count = entries.len(), elapsed_ms = ms, "search done"),
            Err(e) => tracing::warn!(remote, path, elapsed_ms = ms, error = %e, "search failed"),
        }
        result
    }
}

/// rclone returns entry paths relative to the fs; under an absolute path (fs
/// rooted at `/`, see [`fs_split`]) they need their leading `/` back.
fn reroot(path: &str, entries: &mut [Entry]) {
    if path.starts_with('/') {
        for e in entries {
            e.path.insert(0, '/');
        }
    }
}
