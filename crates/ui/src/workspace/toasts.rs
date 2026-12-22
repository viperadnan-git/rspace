//! Toasts raised by the workspace, and the wording of finished tasks.

use super::os_notifications::task_tag;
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
    /// Show `body`, here and to the OS if it says so (see [`ToastBody::away`]);
    /// the id lets [`Self::resolve_toast`] replace it later.
    pub(crate) fn toast(&mut self, body: ToastBody, cx: &mut Context<Self>) -> usize {
        self.tell_os(&body, cx);
        self.toasts.update(cx, |t, cx| t.push(body, cx))
    }

    pub(crate) fn resolve_toast(&mut self, id: usize, body: ToastBody, cx: &mut Context<Self>) -> usize {
        self.tell_os(&body, cx);
        self.toasts.update(cx, |t, cx| t.resolve(id, body, cx))
    }

    fn tell_os(&mut self, body: &ToastBody, cx: &App) {
        if let Some((tag, title, text)) = body.os_text() {
            self.notify_os(tag, title, text, cx);
        }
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
        self.tally(job, outcome.clone());
        if job.failed() {
            self.task_failed(job.action, cx);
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

    fn tally(&mut self, job: &Job, outcome: Outcome) {
        let tally = self.tallies.entry(job.action).or_insert_with(|| Tally::new(outcome.clone()));
        tally.add(job.id, outcome, job.error.as_deref());
    }

    /// Post the actions with no task left running.
    pub(crate) fn settle_actions(&mut self, cx: &mut Context<Self>) {
        // Runs on every job update. Newest first: those are the ones still running.
        let jobs = self.jobs.read(cx).items();
        let running = |action| jobs.iter().rev().any(|j| !j.done && j.action == action);
        let settled: Vec<_> = self.tallies.extract_if(|action, _| !running(*action)).collect();
        for (action, tally) in settled {
            let (title, detail) = tally.summary();
            self.notify_os(task_tag(action), title, detail.unwrap_or_default(), cx);
        }
    }

    /// One toast for all the failures of an action.
    fn task_failed(&mut self, action: usize, cx: &mut Context<Self>) {
        let Some(tally) = self.tallies.get_mut(&action) else { return };
        let (ids, shown) = (tally.failed.clone(), tally.toast);
        let (title, detail) = tally.failure();
        let retry = Self::toast_action(cx, move |this, cx| this.retry_selected_tasks(&ids, cx));
        let details = Self::toast_action(cx, |this, cx| this.set_screen(Some(Screen::Tasks), cx));
        let mut body = ToastBody::failed(title).action("Try again", retry).action("Details", details);
        if let Some(detail) = detail {
            body = body.detail(detail);
        }
        let toast = match shown {
            Some(id) => self.resolve_toast(id, body, cx),
            None => self.toast(body, cx),
        };
        if let Some(tally) = self.tallies.get_mut(&action) {
            tally.toast = Some(toast);
        }
    }

    fn task_done(&mut self, job: &Job, outcome: Outcome, cx: &mut Context<Self>) {
        let Outcome { past, name, detail, .. } = outcome;
        let earlier = self
            .finished
            .take()
            .filter(|f| f.past == past && f.detail == detail && self.toasts.read(cx).contains(f.toast));
        let count = earlier.as_ref().map_or(1, |f| f.count + 1);
        let title = format!("{past} {}", name_or_count(count, &name, "item"));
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
            Some(f) => self.resolve_toast(f.toast, body, cx),
            None => self.toast(body, cx),
        };
        self.finished = Some(Finished { toast, past, detail, count });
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

/// How the tasks of one action went so far.
pub(crate) struct Tally {
    /// The first one's, with `detail` only while all share it, and neutral verbs
    /// once they differ (a retry of several).
    first: Outcome,
    /// What to count them as.
    noun: &'static str,
    total: usize,
    /// Ids of the failed ones.
    failed: Vec<usize>,
    failed_name: String,
    /// Why they failed, if all for one reason.
    error: Option<String>,
    /// The toast listing the failures.
    toast: Option<usize>,
}

impl Tally {
    fn new(first: Outcome) -> Self {
        Self { first, noun: "item", total: 0, failed: Vec::new(), failed_name: String::new(), error: None, toast: None }
    }

    fn add(&mut self, id: usize, outcome: Outcome, error: Option<&str>) {
        self.total += 1;
        if self.first.detail != outcome.detail {
            self.first.detail = None;
        }
        if self.first.past != outcome.past {
            (self.first.past, self.first.base, self.noun) = ("Finished", "finish", "task");
        }
        let Some(error) = error else { return };
        if self.failed.is_empty() {
            self.error = Some(error.to_string());
            self.failed_name = outcome.name;
        } else if self.error.as_deref() != Some(error) {
            self.error = None;
        }
        self.failed.push(id);
    }

    /// The failures: what couldn't be done, and why or where.
    fn failure(&self) -> (String, Option<String>) {
        let what = name_or_count(self.failed.len() as u64, &self.failed_name, self.noun);
        (
            format!("Couldn\u{2019}t {} {what}", self.first.base),
            self.error.clone().or_else(|| self.first.detail.clone()),
        )
    }

    /// The whole action, once done.
    fn summary(&self) -> (String, Option<String>) {
        let (total, failed) = (self.total, self.failed.len());
        match failed {
            0 => {
                let what = name_or_count(total as u64, &self.first.name, self.noun);
                (format!("{} {what}", self.first.past), self.first.detail.clone())
            }
            _ if failed == total => self.failure(),
            _ => (
                format!("Couldn\u{2019}t {} {failed} of {}", self.first.base, plural(total as u64, self.noun)),
                self.failure().1,
            ),
        }
    }
}

/// The one thing's `name`, else how many.
fn name_or_count(n: u64, name: &str, noun: &str) -> String {
    if n == 1 { name.to_string() } else { plural(n, noun) }
}

/// How a finished task reads: "Copied report.pdf", "To nas:backup".
#[derive(Clone)]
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

    fn copied(name: &str, dir: &str) -> Outcome {
        let at = |path: String| JobTarget::new(name.to_string(), "nas".into(), path, false);
        Outcome::new(JobKind::Op(Operation::Copy), &[at(format!("src/{name}")), at(format!("{dir}/{name}"))])
    }

    fn tally(tasks: &[(&str, &str, Option<&str>)]) -> Tally {
        let mut tally = Tally::new(copied(tasks[0].0, tasks[0].1));
        for (id, (name, dir, error)) in tasks.iter().enumerate() {
            tally.add(id, copied(name, dir), *error);
        }
        tally
    }

    #[test]
    fn summary_covers_the_whole_action() {
        let case = |tasks: &[(&str, &str, Option<&str>)], title: &str, body: Option<&str>| {
            let (t, b) = tally(tasks).summary();
            assert_eq!((t.as_str(), b.as_deref()), (title, body));
        };
        case(&[("a", "x", None)], "Copied a", Some("To nas:x"));
        case(&[("a", "x", Some("full"))], "Couldn\u{2019}t copy a", Some("full"));
        case(&[("a", "x", None), ("b", "x", None)], "Copied 2 items", Some("To nas:x"));
        case(&[("a", "x", None), ("b", "y", None)], "Copied 2 items", None);
        case(&[("a", "x", None), ("b", "x", Some("full"))], "Couldn\u{2019}t copy 1 of 2 items", Some("full"));
        case(&[("a", "x", Some("full")), ("b", "x", Some("gone"))], "Couldn\u{2019}t copy 2 items", Some("To nas:x"));
    }

    #[test]
    fn tasks_of_different_kinds_share_no_verb() {
        let delete = || Outcome::new(JobKind::Op(Operation::Delete), &[at("b", "x/b")]);
        let mut done = tally(&[("a", "x", None)]);
        done.add(1, delete(), None);
        assert_eq!(done.summary(), ("Finished 2 tasks".into(), None));
        let mut failed = tally(&[("a", "x", Some("full"))]);
        failed.add(1, delete(), Some("gone"));
        assert_eq!(failed.summary(), ("Couldn\u{2019}t finish 2 tasks".into(), None));
    }

    #[test]
    fn failure_names_the_one_that_failed() {
        let one = tally(&[("a", "x", None), ("b", "x", Some("full"))]);
        assert_eq!(one.failure(), ("Couldn\u{2019}t copy b".into(), Some("full".into())));
        assert_eq!(one.failed, [1]);
    }
}
