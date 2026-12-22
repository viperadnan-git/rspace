//! The transfer queue: a [`Jobs`] entity owning tracked rclone jobs, their
//! submission, polling, and lifecycle. File operations live on [`Workspace`]
//! and enqueue here via [`Jobs::spawn_job`]. Jobs are in-memory only — closing
//! the app drops them with the daemon.

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;

use gpui::EventEmitter;
use rspace_rclone_rc::{JobStatus, Stats, Transfer};

use super::*;
use crate::mount_options::tilde;

/// A navigable endpoint of a job (a source or destination): shown by name,
/// clicked to reveal it — in the explorer, or for a local one (a download's
/// destination) in the OS file manager.
#[derive(Clone)]
pub(crate) struct JobTarget {
    pub(crate) name: SharedString,
    /// Empty for a local path.
    pub(crate) remote: String,
    pub(crate) path: String,
    pub(crate) is_dir: bool,
}

impl JobTarget {
    pub(crate) fn new(name: impl Into<SharedString>, remote: String, path: String, is_dir: bool) -> Self {
        Self { name: name.into(), remote, path, is_dir }
    }

    /// An item on this computer; `path` is absolute.
    pub(crate) fn local(name: impl Into<SharedString>, path: String, is_dir: bool) -> Self {
        Self::new(name, String::new(), path, is_dir)
    }

    pub(crate) fn is_local(&self) -> bool {
        self.remote.is_empty()
    }

    /// Where it lives, for a route: the remote, or a local item's folder name.
    pub(crate) fn place(&self) -> String {
        if self.is_local() {
            let parent = std::path::Path::new(&self.path).parent();
            parent.and_then(|p| p.file_name()).map_or_else(|| self.path.clone(), |n| n.to_string_lossy().into_owned())
        } else {
            self.remote.clone()
        }
    }

    /// Copyable location: `remote:path`, or the local path.
    pub(crate) fn location(&self) -> String {
        if self.is_local() { self.path.clone() } else { format!("{}:{}", self.remote, self.path) }
    }

    /// [`Self::location`] for reading: a local path has its home folder shortened.
    pub(crate) fn shown(&self) -> String {
        if self.is_local() { tilde(std::path::Path::new(&self.path)) } else { self.location() }
    }

    /// The folder it's in, as [`Self::shown`].
    pub(crate) fn shown_parent(&self) -> String {
        if self.is_local() {
            std::path::Path::new(&self.path).parent().map_or_else(|| self.path.clone(), tilde)
        } else {
            format!("{}:{}", self.remote, parent_of(&self.path))
        }
    }
}

/// What a job does.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum JobKind {
    Op(Operation),
    /// The split view's sync of its two folders.
    Sync(SyncMode),
    Upload,
    Download,
}

impl JobKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Op(op) => op.label(),
            Self::Sync(mode) => mode.label(),
            Self::Upload => "Upload",
            Self::Download => "Download",
        }
    }
}

/// A re-runnable job submission: takes the stats group, returns the rclone job
/// id. `Rc` so a finished/failed [`Job`] stays `Clone` and can be retried.
pub(crate) type JobRun = Rc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<u64, ServiceError>>>>>;

/// A tracked rclone job (download/copy/…). State mirrors rclone's job + stats.
#[derive(Clone)]
pub(crate) struct Job {
    pub(crate) id: usize,
    /// Shared by the tasks started together, by one drop, paste, delete…
    pub(crate) action: usize,
    pub(crate) group: String,
    pub(crate) jobid: Option<u64>,
    pub(crate) kind: JobKind,
    pub(crate) targets: Vec<JobTarget>,
    pub(crate) done: bool,
    /// User-stopped: shown as a neutral "Cancelled", not a failure.
    pub(crate) cancelled: bool,
    pub(crate) error: Option<String>,
    /// Files that failed (from `core/transferred`, read when the job fails).
    pub(crate) failed_files: Rc<[Transfer]>,
    /// The daemon instance running it (from its first status), to tell it from
    /// a same-numbered job after a daemon restart.
    execute_id: Option<String>,
    pub(crate) bytes: u64,
    pub(crate) total: u64,
    pub(crate) speed: f64,
    pub(crate) transfers: u64,
    pub(crate) total_transfers: u64,
    /// Files + directories removed, for ops that transfer no bytes.
    pub(crate) removed: u64,
    /// Refresh the open listing when this job succeeds (paste changed a remote).
    pub(crate) reload_on_done: bool,
    /// Elapsed from rclone: live `core/stats.elapsedTime`, then `job/status.duration`.
    pub(crate) elapsed_ms: u64,
    /// Equivalent rclone CLI command, for the task menu's "Copy command".
    pub(crate) command: String,
    /// Re-runs the operation; used by the failed-row retry button.
    pub(crate) run: JobRun,
}

impl Job {
    pub(crate) fn failed(&self) -> bool {
        self.done && self.error.is_some()
    }

    pub(crate) fn progress(&self) -> Progress {
        Progress::default().add(self.bytes, self.total, self.speed)
    }

    /// Its row in a dialog that would stop it.
    pub(crate) fn well_row(&self) -> WellRow {
        WellRow::Progress { name: self.label().into(), share: self.progress().share().unwrap_or(0.0) }
    }

    /// Plain-text summary for dialogs and logs: `Copy report.pdf to nas`, or
    /// `Rename a.txt → b.txt` when the name changes.
    pub(crate) fn label(&self) -> String {
        let verb = self.kind.label();
        match self.targets.as_slice() {
            [src, dst] if src.name == dst.name => format!("{verb} {} to {}", src.name, dst.place()),
            targets => {
                let names: Vec<&str> = targets.iter().map(|t| t.name.as_ref()).collect();
                format!("{verb} {}", names.join(" \u{2192} "))
            }
        }
    }

    /// `(remote, dir)` listings this job may have changed: each target's parent
    /// (where it appears/disappears) plus the target itself when it's a directory
    /// (its contents change — paste/sync into it). Deduped.
    fn affected_dirs(&self) -> Vec<(String, String)> {
        let mut dirs: Vec<(String, String)> = Vec::new();
        let mut push = |remote: &str, dir: String| {
            let key = (remote.to_string(), dir);
            if !dirs.contains(&key) {
                dirs.push(key);
            }
        };
        for t in self.targets.iter().filter(|t| !t.is_local()) {
            push(&t.remote, rspace_rclone_rc::split_parent(&t.path).0);
            if t.is_dir {
                push(&t.remote, t.path.clone());
            }
        }
        dirs
    }
}

/// One job, or the running ones added up. A job without a size yet counts only towards `count`
/// and `speed`, so it can't skew the share or the time left.
#[derive(Default)]
pub(crate) struct Progress {
    pub(crate) count: usize,
    pub(crate) speed: f64,
    pub(crate) bytes: u64,
    pub(crate) total: u64,
    sized_speed: f64,
}

impl Progress {
    fn add(mut self, bytes: u64, total: u64, speed: f64) -> Self {
        self.count += 1;
        self.speed += speed;
        if total > 0 {
            self.bytes += bytes;
            self.total += total;
            self.sized_speed += speed;
        }
        self
    }

    pub(crate) fn share(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.bytes as f32 / self.total as f32).clamp(0.0, 1.0))
    }

    /// "4.2 MB/s", once anything moves.
    pub(crate) fn rate(&self) -> Option<String> {
        (self.speed > 0.0).then(|| format!("{}/s", human_size(self.speed as i64)))
    }

    pub(crate) fn left(&self) -> Option<String> {
        (self.sized_speed > 0.0 && self.total > self.bytes)
            .then(|| eta((self.total - self.bytes) as f64 / self.sized_speed))
    }
}

pub(crate) enum JobsEvent {
    /// A successful mutating job: these `(remote, dir)` listings may have changed,
    /// so any view showing one should refetch (and others drop their stale cache).
    Invalidate(Vec<(String, String)>),
    /// A job succeeded or failed (not one the user cancelled).
    Finished(Box<Job>),
}

#[derive(Default)]
struct Actions {
    last: usize,
    open: bool,
}

impl gpui::Global for Actions {}

/// The number of the user action being handled: one for everything queued in
/// the same gpui update.
fn current_action(cx: &mut App) -> usize {
    let actions = cx.default_global::<Actions>();
    if !actions.open {
        actions.open = true;
        actions.last += 1;
        cx.defer(|cx| cx.global_mut::<Actions>().open = false);
    }
    cx.global::<Actions>().last
}

pub(crate) struct Jobs {
    service: Service,
    items: Vec<Job>,
    seq: usize,
    /// Jobs started so far that change files.
    writes: usize,
    /// A remote is being renamed: tasks fail at once rather than start on a name
    /// about to go.
    renaming: bool,
}

impl EventEmitter<JobsEvent> for Jobs {}

impl Jobs {
    pub(crate) fn new(service: Service) -> Self {
        Self { service, items: Vec::new(), seq: 0, writes: 0, renaming: false }
    }

    pub(crate) fn items(&self) -> &[Job] {
        &self.items
    }

    pub(crate) fn renaming(&self) -> bool {
        self.renaming
    }

    pub(crate) fn set_renaming(&mut self, renaming: bool) {
        self.renaming = renaming;
    }

    /// Drop the finished tasks on `remote`, whose name now means another remote or
    /// none: trying one again would run it there.
    pub(crate) fn forget_remote(&mut self, remote: &str, cx: &mut Context<Self>) {
        self.items.retain(|j| !j.done || j.targets.iter().all(|t| t.is_local() || t.remote != remote));
        cx.notify();
    }

    pub(crate) fn has_finished(&self) -> bool {
        self.items.iter().any(|j| j.done)
    }

    pub(crate) fn failed_count(&self) -> usize {
        self.items.iter().filter(|j| j.failed()).count()
    }

    /// Marks the files as they are now, for telling later whether rspace has
    /// changed them since. `None` while a job is changing them.
    pub(crate) fn settled_writes(&self) -> Option<usize> {
        (!self.items.iter().any(|j| !j.done && j.reload_on_done)).then_some(self.writes)
    }

    pub(crate) fn running_count(&self) -> usize {
        self.items.iter().filter(|j| !j.done).count()
    }

    /// The running jobs added up.
    pub(crate) fn progress(&self) -> Progress {
        let running = self.items.iter().filter(|j| !j.done);
        running.fold(Progress::default(), |p, j| p.add(j.bytes, j.total, j.speed))
    }

    /// Poll rclone every second for the state and progress of active jobs. A
    /// finished job's record lives here (bounded by `trim_history`), not in the
    /// daemon, which expires finished jobs after a minute.
    pub(crate) fn start_polling(&self, cx: &mut Context<Self>) {
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(active) = this.update(cx, |this, _| this.active_jobs()) else {
                    return;
                };
                // Every job's status and stats in flight at once, not one round trip after another.
                let polls: Vec<_> = active
                    .into_iter()
                    .map(|(id, jobid, group)| {
                        let (a, b) = (service.clone(), service.clone());
                        let status = cx.background_spawn(async move { a.job_status(jobid).await });
                        let stats = cx.background_spawn(async move { b.stats(group).await.ok() });
                        (id, status, stats)
                    })
                    .collect();
                for (id, status, stats) in polls {
                    let (status, stats) = (status.await, stats.await);
                    if this.update(cx, |this, cx| this.apply_poll(id, status, stats, cx)).is_err() {
                        return;
                    }
                }
            }
        })
        .detach();
    }

    /// `(id, rclone job id, stats group)` of each submitted, unfinished job.
    fn active_jobs(&self) -> Vec<(usize, u64, String)> {
        self.items.iter().filter(|j| !j.done).filter_map(|j| Some((j.id, j.jobid?, j.group.clone()))).collect()
    }

    fn apply_poll(
        &mut self,
        id: usize,
        status: Result<JobStatus, ServiceError>,
        stats: Option<Stats>,
        cx: &mut Context<Self>,
    ) {
        let Some(j) = self.items.iter_mut().find(|j| j.id == id) else {
            return;
        };
        if j.done {
            return; // cancelled while this poll was in flight
        }
        // The job died with its daemon (restart or crash): gone from the new one,
        // or its id now names an unrelated job of a different daemon instance.
        let lost = match &status {
            Err(e) => e.is_job_not_found(),
            Ok(st) => j.execute_id.as_ref().is_some_and(|e| *e != st.execute_id),
        };
        if lost {
            let msg = "Stopped: the rclone daemon restarted".to_string();
            tracing::warn!(job = %j.label(), "job lost with its daemon");
            j.done = true;
            j.error = Some(msg);
            let job = Box::new(j.clone());
            cx.emit(JobsEvent::Finished(job));
            cx.notify();
            return;
        }
        if let Some(s) = &stats {
            j.bytes = s.bytes;
            j.total = s.total_bytes;
            j.speed = s.speed;
            j.transfers = s.transfers;
            j.total_transfers = s.total_transfers;
            j.removed = s.deletes + s.deleted_dirs;
            j.elapsed_ms = (s.elapsed_time * 1000.0) as u64;
        }
        // Any other error is transient: keep the job and try again next tick.
        let Ok(st) = status else {
            cx.notify();
            return;
        };
        j.execute_id.get_or_insert(st.execute_id);
        if !st.finished {
            cx.notify();
            return;
        }
        j.done = true;
        if st.duration > 0.0 {
            j.elapsed_ms = (st.duration * 1000.0) as u64;
        }
        let invalidate = if st.success && j.reload_on_done { j.affected_dirs() } else { Vec::new() };
        if st.success {
            tracing::debug!(job = %j.label(), elapsed_ms = j.elapsed_ms, "job done");
        } else {
            let msg = if st.error.is_empty() { "failed".to_string() } else { st.error };
            tracing::warn!(job = %j.label(), command = %j.command, elapsed_ms = j.elapsed_ms, error = %msg, "job failed");
            j.error = Some(msg);
        }
        let group = j.group.clone();
        let job = Box::new(j.clone());
        cx.emit(JobsEvent::Finished(job));
        if !invalidate.is_empty() {
            cx.emit(JobsEvent::Invalidate(invalidate));
        }
        // Its numbers are now on the row; read which files failed (if any), then
        // free the group in rcd.
        let (service, failed) = (self.service.clone(), !st.success);
        cx.spawn(async move |this, cx| {
            if failed && let Ok(files) = service.failed_transfers(group.clone()).await {
                this.update(cx, |this, cx| {
                    if let Some(j) = this.items.iter_mut().find(|j| j.id == id) {
                        j.failed_files = files.into();
                        cx.notify();
                    }
                })
                .ok();
            }
            service.stats_delete(group).await.ok();
        })
        .detach();
        cx.notify();
    }

    /// Push a tracked job. `run` is `Fn` (not `FnOnce`) so a failed job can be
    /// retried; it must clone its captures per call.
    pub(crate) fn spawn_job<F, Fut>(
        &mut self,
        kind: JobKind,
        targets: Vec<JobTarget>,
        command: String,
        reload_on_done: bool,
        cx: &mut Context<Self>,
        run: F,
    ) where
        F: Fn(String) -> Fut + 'static,
        Fut: Future<Output = Result<u64, ServiceError>> + 'static,
    {
        let run: JobRun = Rc::new(move |group| Box::pin(run(group)));
        self.enqueue(kind, targets, command, reload_on_done, run, cx);
    }

    /// Re-run a failed/cancelled job: drop the old row, enqueue a fresh one.
    pub(crate) fn retry(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(job) = self.items.iter().find(|j| j.id == id) else {
            return;
        };
        let (kind, targets, command, reload, run) =
            (job.kind, job.targets.clone(), job.command.clone(), job.reload_on_done, job.run.clone());
        self.items.retain(|j| j.id != id);
        self.enqueue(kind, targets, command, reload, run, cx);
        cx.notify();
    }

    fn enqueue(
        &mut self,
        kind: JobKind,
        targets: Vec<JobTarget>,
        command: String,
        reload_on_done: bool,
        run: JobRun,
        cx: &mut Context<Self>,
    ) {
        let action = current_action(cx);
        let id = self.seq;
        self.seq += 1;
        self.writes += usize::from(reload_on_done);
        let group = format!("rspace/{id}");
        tracing::info!(%group, command = %command, "job enqueued");
        self.items.push(Job {
            id,
            action,
            group: group.clone(),
            jobid: None,
            kind,
            targets,
            done: false,
            cancelled: false,
            error: None,
            failed_files: Rc::default(),
            execute_id: None,
            bytes: 0,
            total: 0,
            speed: 0.0,
            transfers: 0,
            total_transfers: 0,
            removed: 0,
            reload_on_done,
            elapsed_ms: 0,
            command,
            run: run.clone(),
        });
        self.trim_history();
        let renaming = self.renaming;
        cx.spawn(async move |this, cx| {
            let result = if renaming {
                let message = "A remote is being renamed. Try again when that\u{2019}s done.".into();
                Err(ServiceError::Rc(rspace_rclone_rc::RcError::Status { status: 409, message }))
            } else {
                run(group).await
            };
            this.update(cx, |this, cx| this.on_job_submitted(id, result, cx)).ok();
        })
        .detach();
    }

    fn on_job_submitted(&mut self, id: usize, result: Result<u64, ServiceError>, cx: &mut Context<Self>) {
        // A job that fails to start never reaches the poll loop, so settle it here.
        if let Some(j) = self.items.iter_mut().find(|j| j.id == id) {
            match result {
                Ok(jobid) => j.jobid = Some(jobid),
                Err(e) => {
                    let err = e.to_string();
                    tracing::warn!(command = %j.command, error = %err, "job submit failed");
                    j.done = true;
                    j.error = Some(err);
                    cx.emit(JobsEvent::Finished(Box::new(j.clone())));
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn clear_job(&mut self, id: usize, cx: &mut Context<Self>) {
        self.items.retain(|j| j.id != id);
        cx.notify();
    }

    /// Bound the finished-job history (oldest dropped first) so the task list and
    /// its memory stay O(1) over a long session. Active jobs are never dropped.
    fn trim_history(&mut self) {
        const MAX_FINISHED: usize = 200;
        let finished = self.items.iter().filter(|j| j.done).count();
        let mut over = finished.saturating_sub(MAX_FINISHED);
        if over > 0 {
            self.items.retain(|j| {
                if j.done && over > 0 {
                    over -= 1;
                    false
                } else {
                    true
                }
            });
        }
    }

    /// Remove the finished jobs and hand them back, for [`Self::restore`].
    pub(crate) fn clear_finished(&mut self, cx: &mut Context<Self>) -> Vec<Job> {
        cx.notify();
        self.items.extract_if(.., |j| j.done).collect()
    }

    /// Put cleared jobs back where they were.
    pub(crate) fn restore(&mut self, jobs: Vec<Job>, cx: &mut Context<Self>) {
        self.items.extend(jobs);
        self.items.sort_by_key(|j| j.id);
        cx.notify();
    }

    pub(crate) fn cancel(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some((jobid, group)) =
            self.items.iter().find(|j| j.id == id).and_then(|j| Some((j.jobid?, j.group.clone())))
        else {
            return;
        };
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let _ = service.job_stop(jobid).await;
            let _ = service.stats_delete(group).await;
            this.update(cx, |this, cx| {
                if let Some(j) = this.items.iter_mut().find(|j| j.id == id) {
                    j.done = true;
                    j.cancelled = true;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn an_action_spans_one_update(cx: &mut gpui::TestAppContext) {
        let drop = cx.update(|cx| [current_action(cx), current_action(cx)]);
        assert_eq!(drop[0], drop[1]);
        assert_ne!(cx.update(current_action), drop[0]);
    }

    #[test]
    fn progress_leaves_unsized_jobs_out_of_share_and_time() {
        let p = Progress::default().add(25, 100, 5.0).add(900, 0, 40.0);
        assert_eq!((p.count, p.share(), p.left().as_deref()), (2, Some(0.25), Some("15s left")));
        assert_eq!(p.speed, 45.0);
        let p = Progress::default().add(900, 0, 40.0);
        assert_eq!((p.share(), p.left()), (None, None));
    }
}
