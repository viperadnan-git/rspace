//! Mount / unmount lifecycle, per-remote status and mount config.

use super::*;

/// What a remote's mount is doing, when that is more than "mounted and idle"
/// (or "not mounted"). Shown under the sidebar's Mounted heading and in the tray.
#[derive(Clone, PartialEq)]
pub(crate) enum MountStatus {
    Mounting,
    Unmounting,
    /// Mounted, with this many files queued or uploading (`vfs/stats`).
    Uploading(u64),
    /// Not mounted though it should be: a mount, remount or restart failed,
    /// for this reason (rclone's, when it gave one).
    Failed(String),
}

/// A failed mount op as a short sentence about the remote, and the longer
/// reason rclone gave, if any.
pub(crate) struct MountFailure {
    pub(crate) summary: String,
    pub(crate) detail: Option<String>,
}

impl MountFailure {
    fn of(e: &ServiceError) -> Self {
        match e {
            ServiceError::Mount(m) => Self::from_mount(m),
            e => Self { summary: e.to_string(), detail: None },
        }
    }

    fn from_mount(e: &MountError) -> Self {
        Self { summary: e.to_string(), detail: e.detail() }
    }

    /// The most specific reason: rclone's, else the summary.
    fn reason(&self) -> String {
        self.detail.clone().unwrap_or_else(|| self.summary.clone())
    }

    fn toast(&self) -> ToastBody {
        ToastBody::Message {
            message: self.summary.clone().into(),
            detail: self.detail.clone().map(Into::into),
            danger: true,
            action: None,
        }
    }
}

/// How often mounted remotes' pending uploads are read.
const UPLOADS_POLL: Duration = Duration::from_secs(3);

/// Called with a mount op's outcome, after the mounted set is updated.
type MountDone = Box<dyn FnOnce(&mut Workspace, Result<(), MountFailure>, &mut Context<Workspace>)>;

impl Workspace {
    /// Mount `remote` if unmounted, else unmount it.
    pub(crate) fn toggle_mount(&mut self, remote: String, cx: &mut Context<Self>) {
        let mounting = !self.mounted.contains(&remote);
        self.set_mount(remote, mounting, cx);
    }

    /// Mount (no-install NFS on macOS) or unmount `remote`; a pending toast
    /// tracks the result.
    pub(crate) fn set_mount(&mut self, remote: String, mounting: bool, cx: &mut Context<Self>) {
        let verb = if mounting { "Mounting" } else { "Unmounting" };
        let pending = self.toast_pending(format!("{verb} {remote}\u{2026}"), cx);
        let ok_msg = format!("{remote} {}", if mounting { "mounted" } else { "unmounted" });
        self.run_mount(
            remote,
            mounting,
            false,
            Box::new(move |this, result, cx| {
                let body = match result {
                    Ok(()) => ToastBody::message(ok_msg, false),
                    Err(e) => e.toast(),
                };
                this.resolve_toast(pending, body, true, cx);
            }),
            cx,
        );
    }

    /// Unmount every mounted remote; only failures are reported.
    pub(crate) fn unmount_all(&mut self, cx: &mut Context<Self>) {
        let mut remotes: Vec<String> = self.mounted.iter().cloned().collect();
        remotes.sort();
        for remote in remotes {
            self.run_mount(
                remote,
                false,
                false,
                Box::new(|this, result, cx| {
                    if let Err(e) = result {
                        this.toasts.update(cx, |t, cx| t.toast_body(e.toast(), false, cx));
                    }
                }),
                cx,
            );
        }
    }

    /// Mount, unmount or (`remount`) unmount-then-mount `remote` with its
    /// config, showing its status meanwhile. Afterwards the mounted set is
    /// re-read from the service: a failed remount may have left it unmounted.
    fn run_mount(&mut self, remote: String, mounting: bool, remount: bool, done: MountDone, cx: &mut Context<Self>) {
        let Some(mountpoint) = mountpoint(&remote) else {
            let failure = MountFailure { summary: "Cannot determine a mount location".into(), detail: None };
            done(self, Err(failure), cx);
            return;
        };
        let status = if mounting && !remount { MountStatus::Mounting } else { MountStatus::Unmounting };
        self.set_mount_status(&remote, Some(status), cx);
        let config = self.mount_config_for(&remote);
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let result = async {
                if !mounting || remount {
                    // A busy mount stays up, and mounting it again would be a no-op.
                    service.unmount_remote(remote.clone()).await?;
                }
                if mounting {
                    service.mount_remote(remote.clone(), mountpoint, config).await?;
                }
                Ok::<(), ServiceError>(())
            }
            .await
            .map_err(|e| MountFailure::of(&e));
            let mounted = service.is_mounted(&remote).await;
            this.update(cx, |this, cx| {
                if mounted {
                    this.mounted.insert(remote.clone());
                } else {
                    this.mounted.remove(&remote);
                }
                let status = match &result {
                    Err(e) if mounting && !mounted => Some(MountStatus::Failed(e.reason())),
                    _ => None,
                };
                this.set_mount_status(&remote, status, cx);
                done(this, result, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn mount_status(&self, remote: &str) -> Option<&MountStatus> {
        self.mount_status.get(remote)
    }

    /// Set (or clear) `remote`'s status, and mirror mounts to the Dock and tray.
    fn set_mount_status(&mut self, remote: &str, status: Option<MountStatus>, cx: &mut Context<Self>) {
        match status {
            Some(s) => self.mount_status.insert(remote.to_string(), s),
            None => self.mount_status.remove(remote),
        };
        self.mounts_changed(cx);
    }

    /// Forget a failed mount (the sidebar row goes away).
    pub(crate) fn dismiss_mount_failure(&mut self, remote: &str, cx: &mut Context<Self>) {
        if matches!(self.mount_status.get(remote), Some(MountStatus::Failed(_))) {
            self.set_mount_status(remote, None, cx);
        }
    }

    /// Remotes shown under Mounted, in sidebar order: mounted ones plus those
    /// mounting or failed.
    pub(crate) fn mount_rows(&self) -> Vec<(String, Option<MountStatus>)> {
        self.ordered_remotes()
            .into_iter()
            .filter(|r| self.mounted.contains(&r.name) || self.mount_status.contains_key(&r.name))
            .map(|r| {
                let status = self.mount_status.get(&r.name).cloned();
                (r.name, status)
            })
            .collect()
    }

    /// Read pending uploads of mounted remotes every few seconds, for their
    /// status lines. Idle (no calls) while nothing is mounted.
    pub(crate) fn poll_mount_uploads(&self, cx: &mut Context<Self>) {
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(UPLOADS_POLL).await;
                let Ok(any) = this.update(cx, |this, _| !this.mounted.is_empty()) else {
                    return;
                };
                if !any {
                    continue;
                }
                let pending: HashMap<String, u64> = service.pending_uploads().await.into_iter().collect();
                let Ok(()) = this.update(cx, |this, cx| this.apply_uploads(&pending, cx)) else {
                    return;
                };
            }
        })
        .detach();
    }

    fn apply_uploads(&mut self, pending: &HashMap<String, u64>, cx: &mut Context<Self>) {
        let mut changed = false;
        for remote in self.mounted.clone() {
            let next = match (self.mount_status.get(&remote), pending.get(&remote)) {
                (Some(MountStatus::Mounting | MountStatus::Unmounting | MountStatus::Failed(_)), _) => continue,
                (_, Some(&n)) => Some(MountStatus::Uploading(n)),
                (_, None) => None,
            };
            if self.mount_status.get(&remote) != next.as_ref() {
                match next {
                    Some(s) => self.mount_status.insert(remote, s),
                    None => self.mount_status.remove(&remote),
                };
                changed = true;
            }
        }
        if changed {
            self.mounts_changed(cx);
        }
    }

    /// Mount the remotes marked to mount at startup, once, when the remote list
    /// first arrives (after an unlock, for an encrypted config). Remotes no
    /// longer in the config are skipped.
    pub(crate) fn mount_at_startup(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.startup_mounts_done, true) {
            return;
        }
        for remote in self.store.get().mount_at_startup.clone() {
            if self.remotes.iter().any(|r| r.name == remote) && !self.mounted.contains(&remote) {
                self.set_mount(remote, true, cx);
            }
        }
    }

    pub(crate) fn mounts_at_startup(&self, remote: &str) -> bool {
        self.store.get().mount_at_startup.iter().any(|r| r == remote)
    }

    pub(crate) fn set_mount_at_startup(&mut self, remote: &str, on: bool, cx: &mut Context<Self>) {
        self.store.update(|s| {
            s.mount_at_startup.retain(|r| r != remote);
            if on {
                s.mount_at_startup.push(remote.to_string());
            }
        });
        cx.notify();
    }

    pub(crate) fn copy_mount_path(&mut self, remote: &str, cx: &mut Context<Self>) {
        if let Some(mountpoint) = mountpoint(remote) {
            self.copy_to_clipboard(mountpoint.display().to_string(), cx);
        }
    }

    /// `remote`'s own options, else the defaults from Settings › Mounts.
    pub(crate) fn mount_config_for(&self, remote: &str) -> MountConfig {
        self.mount_configs.get(remote).cloned().unwrap_or_else(|| self.store.get().mount_defaults.clone())
    }

    /// Persist `config` for `remote`. A mounted remote is remounted so the
    /// options apply; `done` gets the outcome (Ok at once when not mounted).
    pub(crate) fn apply_mount_config(
        &mut self,
        remote: String,
        config: MountConfig,
        done: MountDone,
        cx: &mut Context<Self>,
    ) {
        if let Ok(json) = serde_json::to_string(&config) {
            self.app.db.save_mount_config(&remote, &json);
        }
        self.mount_configs.insert(remote.clone(), config);
        if self.mounted.contains(&remote) {
            self.run_mount(remote, true, true, done, cx);
        } else {
            done(self, Ok(()), cx);
        }
        cx.notify();
    }

    /// Mark `failed` (remote, why) as failed after a daemon restart could not
    /// mount them again.
    pub(crate) fn mounts_lost(&mut self, failed: Vec<(String, MountError)>, cx: &mut Context<Self>) {
        if failed.is_empty() {
            return;
        }
        for (remote, e) in failed {
            let failure = MountFailure::from_mount(&e);
            self.mounted.remove(&remote);
            self.toasts.update(cx, |t, cx| t.toast_body(failure.toast(), true, cx));
            self.mount_status.insert(remote, MountStatus::Failed(failure.reason()));
        }
        self.mounts_changed(cx);
    }

    pub(crate) fn reveal_mount(&self, remote: &str, cx: &mut Context<Self>) {
        if let Some(mountpoint) = mountpoint(remote) {
            cx.open_with_system(&mountpoint);
        }
    }
}
