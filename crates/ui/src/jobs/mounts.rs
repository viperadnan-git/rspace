//! Mount / unmount lifecycle, per-remote status and mount config.

use std::collections::BTreeMap;

use super::*;

/// A remote's mount, from asking for it until it is gone. Shown under the
/// sidebar's Mounted heading and in the tray.
#[derive(Clone, PartialEq)]
pub(crate) enum MountState {
    Mounting,
    /// Mounted, with this many files queued or uploading (`vfs/stats`).
    Mounted(u64),
    /// Mounted, being unmounted or remounted.
    Unmounting,
    /// Not mounted though it should be: a mount, remount or restart failed, or
    /// it went away mid-upload, for this reason (rclone's, when it gave one).
    Failed(String),
}

impl MountState {
    pub(crate) fn is_mounted(&self) -> bool {
        matches!(self, Self::Mounted(_) | Self::Unmounting)
    }

    /// What can be done with a mount in this state, wherever it is listed.
    pub(crate) fn actions(&self) -> &'static [MountAction] {
        use MountAction::*;
        match self {
            Self::Mounted(_) => &[Reveal, CopyPath, Unmount],
            Self::Unmounting => &[Reveal, CopyPath],
            Self::Failed(_) => &[Retry, Dismiss],
            Self::Mounting => &[],
        }
    }
}

/// Something to do with a mount; [`MountState::actions`] says which apply.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum MountAction {
    Reveal,
    CopyPath,
    Unmount,
    Retry,
    Dismiss,
}

impl MountAction {
    const ALL: [Self; 5] = [Self::Reveal, Self::CopyPath, Self::Unmount, Self::Retry, Self::Dismiss];

    /// Stable name, for menus that address items by id (the tray).
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Reveal => "reveal",
            Self::CopyPath => "copy-path",
            Self::Unmount => "unmount",
            Self::Retry => "retry",
            Self::Dismiss => "dismiss",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Reveal => crate::SHOW_IN_FILE_MANAGER,
            Self::CopyPath => "Copy mount path",
            Self::Unmount => "Unmount",
            Self::Retry => "Retry mount",
            Self::Dismiss => "Dismiss",
        }
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Reveal => "icons/folder_open.svg",
            Self::CopyPath => "icons/copy.svg",
            Self::Unmount => "icons/eject.svg",
            Self::Retry => "icons/rotate_ccw.svg",
            Self::Dismiss => "icons/x.svg",
        }
    }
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
        let body = ToastBody::failed(self.summary.clone());
        match &self.detail {
            Some(detail) => body.detail(detail.clone()),
            None => body,
        }
    }
}

/// How often mounts are checked, and their pending uploads read.
const MOUNTS_POLL: Duration = Duration::from_secs(3);

/// Called with a mount op's outcome, after the mounted set is updated.
type MountDone = Box<dyn FnOnce(&mut Workspace, Result<(), MountFailure>, &mut Context<Workspace>)>;

/// Take over the counts `read`; whether any changed. The last count stands for
/// a mount whose uploads couldn't be read.
fn record_uploads(mounts: &mut HashMap<String, MountState>, read: &HashMap<String, u64>) -> bool {
    let mut changed = false;
    for (remote, state) in mounts {
        if let (MountState::Mounted(n), Some(&next)) = (state, read.get(remote)) {
            changed |= std::mem::replace(n, next) != next;
        }
    }
    changed
}

/// The mounts with files to upload, by name: as `read`, else as last counted.
fn with_uploads(mounts: &HashMap<String, MountState>, read: Vec<(String, u64)>) -> Vec<(String, u64)> {
    let mut left: BTreeMap<String, u64> = mounts
        .iter()
        .filter_map(|(remote, state)| match state {
            MountState::Mounted(n) => Some((remote.clone(), *n)),
            _ => None,
        })
        .collect();
    left.extend(read);
    left.into_iter().filter(|(_, n)| *n > 0).collect()
}

impl Workspace {
    /// Mount `remote` if unmounted, else unmount it.
    pub(crate) fn toggle_mount(&mut self, remote: String, cx: &mut Context<Self>) {
        let mounting = !self.is_mounted(&remote);
        self.set_mount(remote, mounting, cx);
    }

    /// Mount (no-install NFS on macOS) or unmount `remote`; a pending toast
    /// tracks the result.
    pub(crate) fn set_mount(&mut self, remote: String, mounting: bool, cx: &mut Context<Self>) {
        let verb = if mounting { "Mounting" } else { "Unmounting" };
        let pending = self.toast(ToastBody::working(format!("{verb} {remote}\u{2026}")), cx);
        let ok_msg = format!("{remote} {}", if mounting { "mounted" } else { "unmounted" });
        let at = mountpoint(&remote);
        self.run_mount(
            remote,
            at,
            if mounting { MountOp::Mount } else { MountOp::Unmount },
            Box::new(move |this, result, cx| {
                let body = match result {
                    Ok(()) => ToastBody::done(ok_msg),
                    Err(e) => e.toast(),
                };
                this.resolve_toast(pending, body, cx);
            }),
            cx,
        );
    }

    /// Unmount every mounted remote; only failures are reported.
    pub(crate) fn unmount_all(&mut self, cx: &mut Context<Self>) {
        for remote in self.mounted_remotes() {
            let at = mountpoint(&remote);
            self.run_mount(
                remote,
                at,
                MountOp::Unmount,
                Box::new(|this, result, cx| {
                    if let Err(e) = result {
                        this.toast(e.toast(), cx);
                    }
                }),
                cx,
            );
        }
    }

    /// Run `op` on `remote` with its config, mounting at `at`, showing its
    /// state meanwhile.
    fn run_mount(&mut self, remote: String, at: Option<PathBuf>, op: MountOp, done: MountDone, cx: &mut Context<Self>) {
        self.withdraw(&mount_tag(&remote), cx);
        let name = remote.clone();
        let done: MountDone = Box::new(move |this, result, cx| {
            if let Err(e) = &result {
                this.notify_os(mount_tag(&name), e.summary.clone(), e.detail.clone().unwrap_or_default(), cx);
            }
            done(this, result, cx);
        });
        let Some(mountpoint) = at else {
            let failure = MountFailure { summary: "Couldn\u{2019}t find a place to mount".into(), detail: None };
            done(self, Err(failure), cx);
            return;
        };
        if self.settings.clearing_cache && op != MountOp::Unmount {
            let summary = "The rclone cache is being cleared. Mount again when that\u{2019}s done.".into();
            done(self, Err(MountFailure { summary, detail: None }), cx);
            return;
        }
        if self.jobs.read(cx).renaming() && op != MountOp::Unmount {
            let summary = "A remote is being renamed. Mount again when that\u{2019}s done.".into();
            done(self, Err(MountFailure { summary, detail: None }), cx);
            return;
        }
        let uploads = match self.mount_state(&remote) {
            Some(MountState::Mounted(n)) => *n,
            _ => 0,
        };
        let state = if op == MountOp::Mount { MountState::Mounting } else { MountState::Unmounting };
        self.set_mount_state(&remote, Some(state), cx);
        let config = self.mount_config_for(&remote);
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let (result, mounted) = service.mount_op(op, remote.clone(), mountpoint, config).await;
            let result = result.map_err(|e| MountFailure::of(&e));
            this.update(cx, |this, cx| {
                let state = match &result {
                    _ if mounted => Some(MountState::Mounted(uploads)),
                    Err(e) if op != MountOp::Unmount => Some(MountState::Failed(e.reason())),
                    _ => None,
                };
                this.set_mount_state(&remote, state, cx);
                done(this, result, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Do `action` to `remote`'s mount, if its state still offers it: menus
    /// outside the window (Dock, tray) can be picked after it changed.
    pub(crate) fn run_mount_action(&mut self, remote: &str, action: MountAction, cx: &mut Context<Self>) {
        if !self.mount_state(remote).is_some_and(|s| s.actions().contains(&action)) {
            return;
        }
        match action {
            MountAction::Reveal => self.reveal_mount(remote, cx),
            MountAction::CopyPath => self.copy_mount_path(remote, cx),
            MountAction::Unmount => self.set_mount(remote.to_string(), false, cx),
            MountAction::Retry => self.set_mount(remote.to_string(), true, cx),
            MountAction::Dismiss => self.set_mount_state(remote, None, cx),
        }
    }

    pub(crate) fn mount_state(&self, remote: &str) -> Option<&MountState> {
        self.mounts.get(remote)
    }

    pub(crate) fn is_mounted(&self, remote: &str) -> bool {
        self.mounts.get(remote).is_some_and(MountState::is_mounted)
    }

    pub(crate) fn any_mounted(&self) -> bool {
        self.mounts.values().any(MountState::is_mounted)
    }

    /// Mounted remotes, by name.
    pub(crate) fn mounted_remotes(&self) -> Vec<String> {
        let mut names: Vec<String> =
            self.mounts.iter().filter(|(_, s)| s.is_mounted()).map(|(name, _)| name.clone()).collect();
        names.sort();
        names
    }

    /// Set (or clear) `remote`'s state, and mirror mounts to the Dock and tray.
    fn set_mount_state(&mut self, remote: &str, state: Option<MountState>, cx: &mut Context<Self>) {
        match state {
            Some(s) => self.mounts.insert(remote.to_string(), s),
            None => self.mounts.remove(remote),
        };
        self.mounts_changed(cx);
    }

    /// Every remote with a mount state, in sidebar order.
    pub(crate) fn mount_rows(&self) -> Vec<(String, MountState)> {
        self.ordered_remotes()
            .into_iter()
            .filter_map(|r| Some((r.name.clone(), self.mounts.get(&r.name)?.clone())))
            .collect()
    }

    /// Every few seconds, notice mounts that went away and read the pending
    /// uploads of the others, for their status lines. Idle (no calls) while nothing is mounted.
    pub(crate) fn poll_mounts(&self, cx: &mut Context<Self>) {
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MOUNTS_POLL).await;
                let Ok(any) = this.update(cx, |this, _| this.any_mounted()) else {
                    return;
                };
                if !any {
                    continue;
                }
                let gone = service.drop_gone_mounts().await;
                let Ok(()) = this.update(cx, |this, cx| this.mounts_gone(&gone, cx)) else {
                    return;
                };
                let Some(pending) = service.pending_uploads().await else {
                    continue;
                };
                let pending: HashMap<String, u64> = pending.into_iter().collect();
                let Ok(()) = this.update(cx, |this, cx| this.apply_uploads(&pending, cx)) else {
                    return;
                };
            }
        })
        .detach();
    }

    fn mounts_gone(&mut self, gone: &[String], cx: &mut Context<Self>) {
        for remote in gone {
            // Any other state is a newer op's.
            let Some(&MountState::Mounted(uploads)) = self.mounts.get(remote) else { continue };
            let title = format!("{remote} was disconnected");
            // Without uploads to lose, likely the user's own doing: ejected in Finder, say.
            if uploads == 0 {
                self.set_mount_state(remote, None, cx);
                self.toast(ToastBody::notice(title), cx);
                continue;
            }
            let were = if uploads == 1 { "was" } else { "were" };
            let why = format!("{} {were} still uploading.", plural(uploads, "file"));
            self.set_mount_state(remote, Some(MountState::Failed(why.clone())), cx);
            let name = remote.clone();
            let again = Self::toast_action(cx, move |this, cx| this.run_mount_action(&name, MountAction::Retry, cx));
            let body = ToastBody::failed(title).detail(why).action("Mount again", again).away(mount_tag(remote));
            self.toast(body, cx);
        }
    }

    fn apply_uploads(&mut self, pending: &HashMap<String, u64>, cx: &mut Context<Self>) {
        if record_uploads(&mut self.mounts, pending) {
            self.mounts_changed(cx);
        }
    }

    /// Files each mount has yet to upload, read now, for those with any.
    pub(crate) fn uploads_left(&self) -> Vec<(String, u64)> {
        with_uploads(&self.mounts, self.app.service.pending_uploads_blocking())
    }

    /// Mount the remotes marked to mount at startup, once, when the remote list
    /// first arrives (after an unlock, for an encrypted config). Remotes no
    /// longer in the config are skipped.
    pub(crate) fn mount_at_startup(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.startup_mounts_done, true) {
            return;
        }
        let remotes: Vec<String> = self.remotes.iter().map(|r| r.name.clone()).collect();
        for remote in remotes {
            if self.mount_at_startup.contains(&remote) && !self.is_mounted(&remote) {
                self.set_mount(remote, true, cx);
            }
        }
    }

    pub(crate) fn mounts_at_startup(&self, remote: &str) -> bool {
        self.mount_at_startup.contains(remote)
    }

    pub(crate) fn set_mount_at_startup(&mut self, remote: &str, on: bool, cx: &mut Context<Self>) {
        self.app.db.set_mount_at_startup(remote, on);
        if on {
            self.mount_at_startup.insert(remote.to_string());
        } else {
            self.mount_at_startup.remove(remote);
        }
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

    /// Persist `config` and the mount folder `path` (`None` = the default) for
    /// `remote`. A mounted remote is remounted so they apply; `done` gets the
    /// outcome (Ok at once when not mounted).
    pub(crate) fn apply_mount_config(
        &mut self,
        remote: String,
        config: MountConfig,
        path: Option<PathBuf>,
        done: MountDone,
        cx: &mut Context<Self>,
    ) {
        if let Ok(json) = serde_json::to_string(&config) {
            self.app.db.save_mount_config(&remote, &json);
        }
        self.mount_configs.insert(remote.clone(), config);
        if !self.is_mounted(&remote) {
            self.set_mount_path(&remote, path);
            done(self, Ok(()), cx);
            cx.notify();
            return;
        }
        let at = path.clone().or_else(|| default_mountpoint(&remote));
        let name = remote.clone();
        self.run_mount(
            remote,
            at,
            MountOp::Remount,
            Box::new(move |this, result, cx| {
                // A busy mount stays where it was; the folder moves with it.
                if result.is_ok() || !this.is_mounted(&name) {
                    this.set_mount_path(&name, path);
                }
                done(this, result, cx);
            }),
            cx,
        );
        cx.notify();
    }

    fn set_mount_path(&self, remote: &str, path: Option<PathBuf>) {
        self.app.db.set_mount_path(remote, path.as_deref().map(|p| p.to_string_lossy()).as_deref());
        rspace_core::set_mount_path(remote, path);
    }

    /// Mark `failed` (remote, why) as failed after a daemon restart could not
    /// mount them again.
    pub(crate) fn mounts_lost(&mut self, failed: Vec<(String, MountError)>, cx: &mut Context<Self>) {
        if failed.is_empty() {
            return;
        }
        for (remote, e) in failed {
            let failure = MountFailure::from_mount(&e);
            self.toast(failure.toast().away(mount_tag(&remote)), cx);
            self.mounts.insert(remote, MountState::Failed(failure.reason()));
        }
        self.mounts_changed(cx);
    }

    pub(crate) fn reveal_mount(&self, remote: &str, cx: &mut Context<Self>) {
        if let Some(mountpoint) = mountpoint(remote) {
            cx.open_with_system(&mountpoint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_uploads_keep_their_last_count() {
        let mut mounts = HashMap::from([
            ("a".to_string(), MountState::Mounted(2)),
            ("b".to_string(), MountState::Mounted(3)),
            ("c".to_string(), MountState::Mounting),
        ]);
        let left = |mounts: &_, read: &[(&str, u64)]| {
            let read = read.iter().map(|(r, n)| (r.to_string(), *n)).collect();
            with_uploads(mounts, read).into_iter().map(|(r, n)| format!("{r}{n}")).collect::<Vec<_>>()
        };
        assert_eq!(left(&mounts, &[]), ["a2", "b3"]);
        assert_eq!(left(&mounts, &[("a", 0)]), ["b3"]);

        assert!(record_uploads(&mut mounts, &HashMap::from([("a".to_string(), 0)])));
        assert!(!record_uploads(&mut mounts, &HashMap::new()));
        assert_eq!(left(&mounts, &[]), ["b3"]);
    }
}
