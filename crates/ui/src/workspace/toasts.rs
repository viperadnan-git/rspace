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
        self.tallies.entry(job.action).or_default().add(job.id, outcome.clone(), job.error.as_deref());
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

    /// Post the actions with no task left running.
    pub(crate) fn settle_actions(&mut self, cx: &mut Context<Self>) {
        // Runs on every job update. Newest first: those are the ones still running.
        let jobs = self.jobs.read(cx).items();
        let running = |action| jobs.iter().rev().any(|j| !j.done && j.action == action);
        let settled: Vec<_> = self.tallies.extract_if(|action, _| !running(*action)).collect();
        for (action, tally) in settled {
            let Some((title, detail)) = tally.summary() else { continue };
            self.notify_os(task_tag(action), title, detail.unwrap_or_default(), cx);
        }
    }

    /// One toast for all the failures of an action.
    fn task_failed(&mut self, action: usize, cx: &mut Context<Self>) {
        let Some(tally) = self.tallies.get_mut(&action) else { return };
        let (ids, shown): (Vec<_>, _) = (tally.failed().map(|t| t.id).collect(), tally.toast);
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
#[derive(Default)]
pub(crate) struct Tally {
    tasks: Vec<TaskEnd>,
    /// The toast listing the failures.
    toast: Option<usize>,
}

struct TaskEnd {
    id: usize,
    outcome: Outcome,
    /// Why it failed, if it did.
    error: Option<String>,
}

/// What all of `items` have in common.
fn shared<T: PartialEq>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.all(|i| i == first).then_some(first)
}

impl Tally {
    fn add(&mut self, id: usize, outcome: Outcome, error: Option<&str>) {
        self.tasks.push(TaskEnd { id, outcome, error: error.map(Into::into) });
    }

    /// Leave out `ids`, tried again: they count under their new action.
    pub(crate) fn retried(&mut self, ids: &[usize]) {
        self.tasks.retain(|t| !ids.contains(&t.id));
    }

    fn failed(&self) -> impl Iterator<Item = &TaskEnd> {
        self.tasks.iter().filter(|t| t.error.is_some())
    }

    /// Past and base verb, and what to count the tasks as; neutral once they
    /// differ (a retry of several).
    fn words(&self) -> (&'static str, &'static str, &'static str) {
        match shared(self.tasks.iter().map(|t| (t.outcome.past, t.outcome.base))) {
            Some((past, base)) => (past, base, "item"),
            None => ("Finished", "finish", "task"),
        }
    }

    fn detail(&self) -> Option<String> {
        shared(self.tasks.iter().map(|t| &t.outcome.detail))?.clone()
    }

    /// The failures: what couldn't be done, and why or where.
    fn failure(&self) -> (String, Option<String>) {
        let (_, base, noun) = self.words();
        let name = self.failed().next().map_or("", |t| &t.outcome.name);
        let what = name_or_count(self.failed().count() as u64, name, noun);
        let why = shared(self.failed().map(|t| &t.error)).cloned().flatten();
        (format!("Couldn\u{2019}t {base} {what}"), why.or_else(|| self.detail()))
    }

    /// The whole action, once done; `None` if all of it was tried again.
    fn summary(&self) -> Option<(String, Option<String>)> {
        let (past, base, noun) = self.words();
        let (total, failed) = (self.tasks.len(), self.failed().count());
        let first = self.tasks.first()?;
        Some(match failed {
            0 => (format!("{past} {}", name_or_count(total as u64, &first.outcome.name, noun)), self.detail()),
            _ if failed == total => self.failure(),
            _ => (format!("Couldn\u{2019}t {base} {failed} of {}", plural(total as u64, noun)), self.failure().1),
        })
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
        let mut tally = Tally::default();
        for (id, (name, dir, error)) in tasks.iter().enumerate() {
            tally.add(id, copied(name, dir), *error);
        }
        tally
    }

    #[test]
    fn summary_covers_the_whole_action() {
        let case = |tasks: &[(&str, &str, Option<&str>)], title: &str, body: Option<&str>| {
            let (t, b) = tally(tasks).summary().unwrap();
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
        assert_eq!(done.summary(), Some(("Finished 2 tasks".into(), None)));
        let mut failed = tally(&[("a", "x", Some("full"))]);
        failed.add(1, delete(), Some("gone"));
        assert_eq!(failed.summary(), Some(("Couldn\u{2019}t finish 2 tasks".into(), None)));
    }

    #[test]
    fn failure_names_the_one_that_failed() {
        let one = tally(&[("a", "x", None), ("b", "x", Some("full"))]);
        assert_eq!(one.failure(), ("Couldn\u{2019}t copy b".into(), Some("full".into())));
    }

    #[test]
    fn a_task_tried_again_no_longer_counts() {
        let mut t = tally(&[("a", "x", Some("full")), ("b", "x", None), ("c", "x", Some("gone"))]);
        t.retried(&[0]);
        assert_eq!(t.failure(), ("Couldn\u{2019}t copy c".into(), Some("gone".into())));
        assert_eq!(t.summary().unwrap().0, "Couldn\u{2019}t copy 1 of 2 items");
        t.retried(&[2]);
        assert_eq!(t.summary().unwrap().0, "Copied b");
        t.retried(&[1]);
        assert_eq!(t.summary(), None);
    }
}
