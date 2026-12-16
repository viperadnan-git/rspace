//! Toasts raised by the workspace, and the wording of finished tasks.

use super::*;

/// The toast for the latest finished task, so that more of the same kind add
/// to it instead of stacking up.
pub(crate) struct Finished {
    toast: usize,
    past: &'static str,
    detail: Option<String>,
    count: u64,
}

impl Workspace {
    /// Show `body`; the id lets [`Self::resolve_toast`] replace it later.
    pub(crate) fn toast(&mut self, body: ToastBody, cx: &mut Context<Self>) -> usize {
        self.toasts.update(cx, |t, cx| t.push(body, cx))
    }

    pub(crate) fn resolve_toast(&mut self, id: usize, body: ToastBody, cx: &mut Context<Self>) {
        self.toasts.update(cx, |t, cx| t.resolve(id, body, cx));
    }

    /// A toast button's handler that runs on the workspace.
    pub(crate) fn toast_action(
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let ws = cx.entity().downgrade();
        move |_, cx| {
            ws.update(cx, &run).ok();
        }
    }

    pub(crate) fn on_job_finished(&mut self, job: &Job, cx: &mut Context<Self>) {
        let outcome = Outcome::new(job.kind, &job.targets);
        if job.failed() {
            self.task_failed(job, outcome, cx);
        } else {
            // A completed bisync sets the baseline: the next run reconciles
            // instead of resyncing again.
            if job.kind == JobKind::Sync(SyncMode::Bisync) {
                self.sync.bisync_resync = false;
            }
            self.task_done(job, outcome, cx);
        }
        cx.notify();
    }

    fn task_failed(&mut self, job: &Job, outcome: Outcome, cx: &mut Context<Self>) {
        let id = job.id;
        let title = format!("Couldn\u{2019}t {} {}", outcome.base, outcome.name);
        self.notify_finished(&title, job.error.as_deref(), cx);
        let retry = Self::toast_action(cx, move |this, cx| this.retry_job(id, cx));
        let details = Self::toast_action(cx, |this, cx| this.set_screen(Some(Screen::Tasks), cx));
        let mut body = ToastBody::failed(title).action("Try again", retry).action("Details", details);
        if let Some(error) = &job.error {
            body = body.detail(error.clone());
        }
        self.toast(body, cx);
    }

    fn task_done(&mut self, job: &Job, outcome: Outcome, cx: &mut Context<Self>) {
        let Outcome { past, name, detail, .. } = outcome;
        let earlier = self
            .finished
            .take()
            .filter(|f| f.past == past && f.detail == detail && self.toasts.read(cx).contains(f.toast));
        let count = earlier.as_ref().map_or(1, |f| f.count + 1);
        let title = if count == 1 { format!("{past} {name}") } else { format!("{past} {}", plural(count, "item")) };
        self.notify_finished(&title, detail.as_deref(), cx);
        let mut body = ToastBody::done(title);
        if let Some(detail) = &detail {
            body = body.detail(detail.clone());
        }
        // A transfer's last target is its destination.
        if let [_, dst] = job.targets.as_slice() {
            let dst = dst.clone();
            let show = Self::toast_action(cx, move |this, cx| this.reveal_target_in_explorer(dst.clone(), cx));
            body = body.action("Show", show);
        }
        let toast = match earlier {
            Some(f) => {
                self.resolve_toast(f.toast, body, cx);
                f.toast
            }
            None => self.toast(body, cx),
        };
        self.finished = Some(Finished { toast, past, detail, count });
    }

    /// Post an OS notification for a finished task, but only when the window
    /// isn't frontmost: the toast covers the case where the user is looking.
    /// One shared tag, so a newer finish replaces the last (no stacking).
    fn notify_finished(&self, title: &str, detail: Option<&str>, cx: &mut Context<Self>) {
        if self.window_active {
            return;
        }
        cx.show_system_notification(gpui::SystemNotification {
            tag: "rspace-transfer".into(),
            title: title.to_string().into(),
            body: detail.unwrap_or_default().to_string().into(),
            actions: Vec::new(),
        });
    }

    /// Mounts block `title`; say how many, and offer to unmount them.
    pub(crate) fn toast_unmount_first(&mut self, title: &'static str, cx: &mut Context<Self>) {
        let body = match self.mounted_remotes().len() {
            // Mounting, or failed to mount: nothing to unmount yet.
            0 => ToastBody::notice(title),
            n => {
                let are = if n == 1 { "is" } else { "are" };
                let unmount = Self::toast_action(cx, |this, cx| this.unmount_all(cx));
                ToastBody::notice(title)
                    .detail(format!("{} {are} mounted.", plural(n as u64, "remote")))
                    .action("Unmount all", unmount)
            }
        };
        self.toast(body, cx);
    }
}

/// How a finished task reads: "Copied report.pdf", "To nas:backup".
struct Outcome {
    past: &'static str,
    /// After "Couldn't".
    base: &'static str,
    name: String,
    detail: Option<String>,
}

impl Outcome {
    fn new(kind: JobKind, targets: &[JobTarget]) -> Self {
        let (past, base) = match kind {
            JobKind::Op(Operation::Copy | Operation::CopyUrl) | JobKind::Sync(SyncMode::Copy) => ("Copied", "copy"),
            JobKind::Op(Operation::Move) => ("Moved", "move"),
            JobKind::Op(Operation::Sync) | JobKind::Sync(SyncMode::Mirror) => ("Synced", "sync"),
            JobKind::Sync(SyncMode::Bisync) => ("Bisynced", "bisync"),
            JobKind::Op(Operation::Rename) => ("Renamed", "rename"),
            JobKind::Op(Operation::MakeDir) => ("Created", "create"),
            JobKind::Upload => ("Uploaded", "upload"),
            JobKind::Download => ("Downloaded", "download"),
            JobKind::Op(Operation::Delete) => ("Deleted", "delete"),
            JobKind::Op(Operation::Cleanup) => ("Cleaned up", "clean up"),
            JobKind::Op(Operation::Rmdir) => ("Removed", "remove"),
            JobKind::Op(Operation::Rmdirs) => ("Removed empty folders in", "remove empty folders in"),
            JobKind::Op(Operation::SetTier) => ("Changed the tier of", "change the tier of"),
        };
        let name = match targets {
            [t] if kind == JobKind::Op(Operation::Delete) && t.path.is_empty() => format!("everything on {}", t.remote),
            [t, ..] => t.name.to_string(),
            [] => "a task".to_string(),
        };
        let detail = match (kind, targets) {
            (JobKind::Op(Operation::Rename), [_, dst]) => Some(format!("To {}", dst.name)),
            (JobKind::Sync(SyncMode::Bisync), [_, dst]) => Some(format!("With {}", dst.shown())),
            // These fill the destination itself, as does copying a whole remote.
            (JobKind::Sync(_) | JobKind::Op(Operation::Sync), [_, dst]) => Some(format!("To {}", dst.shown())),
            (_, [src, dst]) if is_root(&src.path) => Some(format!("To {}", dst.shown())),
            (_, [_, dst]) => Some(format!("To {}", dst.shown_parent())),
            (JobKind::Op(Operation::CopyUrl), [t]) => Some(format!("To {}", t.shown())),
            (_, [t]) if !t.path.is_empty() => {
                let preposition = match kind {
                    JobKind::Op(Operation::Delete) => "From",
                    JobKind::Upload => "To",
                    _ => "In",
                };
                Some(format!("{preposition} {}", t.shown_parent()))
            }
            _ => None,
        };
        Self { past, base, name, detail }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str, path: &str) -> JobTarget {
        JobTarget::new(name.to_string(), "nas".into(), path.into(), false)
    }

    #[test]
    fn outcome_names_the_item_and_the_place() {
        use JobKind::{Op, Sync};
        let case = |kind, targets: &[JobTarget], title: &str, detail: Option<&str>| {
            let o = Outcome::new(kind, targets);
            assert_eq!((format!("{} {}", o.past, o.name).as_str(), o.detail.as_deref()), (title, detail));
        };
        case(Op(Operation::Copy), &[at("a", "x/a"), at("a", "y/a")], "Copied a", Some("To nas:y"));
        case(Op(Operation::Copy), &[at("a", "a"), at("a", "a/a")], "Copied a", Some("To nas:a"));
        // A whole remote lands in the folder itself.
        case(Op(Operation::Copy), &[at("nas", ""), at("y", "z/y")], "Copied nas", Some("To nas:z/y"));
        case(Sync(SyncMode::Copy), &[at("p", "x/p"), at("p", "y/p")], "Copied p", Some("To nas:y/p"));
        case(Sync(SyncMode::Mirror), &[at("p", "x/p"), at("p", "y/p")], "Synced p", Some("To nas:y/p"));
        case(Op(Operation::Rename), &[at("a", "x/a"), at("b", "x/b")], "Renamed a", Some("To b"));
        case(Op(Operation::Delete), &[at("a", "x/a")], "Deleted a", Some("From nas:x"));
        case(Op(Operation::Delete), &[at("nas", "")], "Deleted everything on nas", None);
        case(Op(Operation::CopyUrl), &[at("f.zip", "dl")], "Copied f.zip", Some("To nas:dl"));
    }
}
