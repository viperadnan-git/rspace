use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{oneshot, Mutex};

use std::path::PathBuf;

use crate::client::{
    ConfigPaths, ConfigStep, Entry, FsInfo, JobStatus, Provider, RcClient, RemoteInfo, Stats,
};
use crate::daemon::{Daemon, SharedDaemon, SHUTDOWN_TIMEOUT};
use crate::mount::{MountConfig, Mounts, SharedMounts};
use crate::RcError;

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
    #[error("mount: {0}")]
    Mount(String),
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

    fn operation(self) -> Operation {
        match self {
            Self::Copy => Operation::Copy,
            Self::Move => Operation::Move,
        }
    }

    pub fn cli_verb(self, is_dir: bool) -> &'static str {
        self.operation().cli_verb(is_dir)
    }
}

use crate::ops::{basename, fs_split, join, only_file, split_parent, ArgValue, Operation};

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
    mounts: SharedMounts,
    /// Backend capabilities per remote name, fetched with its first listing and
    /// dropped when the remote's config changes.
    fs_info: Arc<RwLock<HashMap<String, Arc<FsInfo>>>>,
}

impl Service {
    /// Take ownership of a started [`Daemon`], exposing it as a restartable
    /// service; mounts launch rclone the same way it does.
    pub fn from_daemon(handle: Handle, daemon: Daemon) -> Self {
        let client = Arc::new(RwLock::new(daemon.client().clone()));
        Self {
            handle,
            client,
            daemon: Arc::new(Mutex::new(daemon)),
            mounts: Arc::new(Mutex::new(Mounts::default())),
            fs_info: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn install_signal_cleanup(&self) {
        #[cfg(any(unix, windows))]
        crate::daemon::install_signal_cleanup(
            &self.handle,
            self.daemon.clone(),
            self.mounts.clone(),
        );
    }

    fn client(&self) -> RcClient {
        self.client.read().unwrap().clone()
    }

    /// Restart the daemon: stop `rcd`, spawn a fresh one (unlocked and
    /// limited as before), and swap in the new client so all service clones use
    /// the new endpoint.
    pub async fn restart_daemon(&self) -> Result<(), ServiceError> {
        let (daemon, client) = (self.daemon.clone(), self.client.clone());
        let (tx, rx) = oneshot::channel();
        self.handle.spawn(async move {
            // Swapped under the lock: a settings change waiting on it must use the new client.
            let mut daemon = daemon.lock().await;
            let sent = match daemon.restart().await {
                Ok(new_client) => {
                    *client.write().unwrap() = new_client;
                    Ok(())
                }
                Err(e) => Err(ServiceError::Daemon(e.to_string())),
            };
            let _ = tx.send(sent);
        });
        rx.await.map_err(|_| ServiceError::Cancelled)?
    }

    /// Bounded like the signal path: a hung unmount (dead NFS server) or a
    /// daemon that won't exit must not stall quit indefinitely.
    pub async fn shutdown(&self) {
        let teardown = async {
            self.mounts.lock().await.unmount_all().await;
            self.daemon.lock().await.shutdown().await;
        };
        if tokio::time::timeout(SHUTDOWN_TIMEOUT, teardown).await.is_err() {
            tracing::warn!("shutdown timed out; exiting anyway");
        }
    }

    /// Mount `remote:` at `mountpoint` with `config`'s VFS/mount flags (no macFUSE, no sudo).
    pub async fn mount_remote(
        &self,
        remote: String,
        mountpoint: PathBuf,
        config: MountConfig,
    ) -> Result<(), ServiceError> {
        let (mounts, daemon) = (self.mounts.clone(), self.daemon.clone());
        let (tx, rx) = oneshot::channel();
        self.handle.spawn(async move {
            let launch = daemon.lock().await.launch.clone();
            let r = mounts
                .lock()
                .await
                .mount(&launch, &remote, &mountpoint, &config)
                .await
                .map_err(|e| ServiceError::Mount(e.to_string()));
            let _ = tx.send(r);
        });
        rx.await.map_err(|_| ServiceError::Cancelled)?
    }

    pub async fn config_paths(&self) -> Result<ConfigPaths, ServiceError> {
        self.run(|c| async move { c.config_paths().await }).await
    }

    pub async fn unmount_remote(&self, remote: String) -> Result<(), ServiceError> {
        let mounts = self.mounts.clone();
        let (tx, rx) = oneshot::channel();
        self.handle.spawn(async move {
            let r = mounts
                .lock()
                .await
                .unmount(&remote)
                .await
                .map_err(|e| ServiceError::Mount(e.to_string()));
            let _ = tx.send(r);
        });
        rx.await.map_err(|_| ServiceError::Cancelled)?
    }


    async fn run<T, Fut>(
        &self,
        call: impl FnOnce(RcClient) -> Fut + Send + 'static,
    ) -> Result<T, ServiceError>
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

    /// Limit all transfers to `rate` (rclone spec, e.g. `"10M"`), or lift the
    /// limit with `None`. Mount processes are separate and unaffected.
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

    pub async fn config_get(
        &self,
        name: String,
    ) -> Result<serde_json::Map<String, serde_json::Value>, ServiceError> {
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
        let name = basename(&path);
        let dest = dest.to_string_lossy().into_owned();
        let (method, params) = if is_dir {
            ("sync/copy", serde_json::json!({ "srcFs": format!("{remote}:{path}"), "dstFs": join(&dest, &name), "createEmptySrcDirs": true }))
        } else {
            // Single file: listing-based copy restricted to exactly this file, so it
            // works on backends whose NewObject can't resolve a path (e.g. torbox).
            let (parent, leaf) = split_parent(&path);
            (
                "sync/copy",
                serde_json::json!({ "srcFs": format!("{remote}:{parent}"), "dstFs": dest, "_filter": { "IncludeRule": [only_file(&leaf)] } }),
            )
        };
        self.submit(method, params, group).await
    }

    /// Build and submit a registry [`Operation`] from resolved `args` — the
    /// single dispatch + validation point shared by the context menu and palette.
    pub async fn run_operation(
        &self,
        op: Operation,
        args: Vec<ArgValue>,
        group: String,
    ) -> Result<u64, ServiceError> {
        let (method, params) = op.build(&args).ok_or(ServiceError::InvalidArgs(op.label()))?;
        self.submit(method, params, group).await
    }

    pub async fn paste(
        &self,
        src_remote: String,
        src_path: String,
        is_dir: bool,
        dst_remote: String,
        dst_dir: String,
        mode: TransferMode,
        group: String,
    ) -> Result<u64, ServiceError> {
        let args = vec![
            ArgValue::Path { remote: src_remote, path: src_path, is_dir },
            ArgValue::Path { remote: dst_remote, path: dst_dir, is_dir: true },
        ];
        self.run_operation(mode.operation(), args, group).await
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
        let name = local_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| local.clone());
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

    pub async fn read_file(
        &self,
        remote: String,
        path: String,
        max_bytes: u64,
    ) -> Result<Vec<u8>, ServiceError> {
        self.run(move |c| async move { c.fetch_object(&remote, &path, max_bytes).await }).await
    }

    /// The file's `hash_type` checksum, computed by the backend.
    pub async fn checksum(&self, remote: &str, path: &str, hash_type: &str) -> Result<String, ServiceError> {
        let mut params = crate::ops::fs_remote(remote, path);
        params["hashType"] = hash_type.into();
        let v = self.query("operations/hashsumfile", params).await?;
        Ok(v["hash"].as_str().unwrap_or_default().to_string())
    }

    /// Copy a single file to the local directory `dir`, keeping its name.
    pub async fn fetch_to(&self, remote: &str, path: &str, dir: &std::path::Path) -> Result<PathBuf, ServiceError> {
        let (src_fs, src) = fs_split(remote, path);
        let name = basename(path);
        let params = serde_json::json!({
            "srcFs": src_fs, "srcRemote": src,
            "dstFs": dir.to_string_lossy(), "dstRemote": name,
        });
        self.query("operations/copyfile", params).await?;
        Ok(dir.join(name))
    }

    pub async fn query(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, ServiceError> {
        self.run(move |c| async move { c.call::<serde_json::Value>(method, &params).await }).await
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
        if mode != crate::sync::SyncMode::Bisync {
            let params = serde_json::json!({
                "srcFs": src_fs, "dstFs": dst_fs, "combined": true, "_config": { "DryRun": true },
            });
            let v = self.query("sync/copy", params).await?;
            if let Some(lines) = v.get("combined").and_then(serde_json::Value::as_array) {
                return Ok(crate::sync::parse_combined(lines));
            }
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
            SyncMode::Copy => ("sync/copy", serde_json::json!({ "srcFs": src_fs, "dstFs": dst_fs, "createEmptySrcDirs": true })),
            SyncMode::Mirror => ("sync/sync", serde_json::json!({ "srcFs": src_fs, "dstFs": dst_fs, "createEmptySrcDirs": true })),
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
        self.run(move |c| async move { c.call_async(method, params, &group).await }).await
    }

    /// Permanently delete `remote:path` as an async job. `is_dir` (from rclone's
    /// own listing) picks `purge` for a directory vs `deletefile` for a file.
    pub async fn delete(
        &self,
        remote: String,
        path: String,
        is_dir: bool,
        group: String,
    ) -> Result<u64, ServiceError> {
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
        let mut result = self
            .run(move |c| async move { c.list_filtered(&fs, &rel, &owned_query).await })
            .await;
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
