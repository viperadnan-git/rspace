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
}

/// A re-runnable job submission: takes the stats group, returns the rclone job
/// id. `Rc` so a finished/failed [`Job`] stays `Clone` and can be retried.
pub(crate) type JobRun = Rc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<u64, ServiceError>>>>>;

/// A tracked rclone job (download/copy/…). State mirrors rclone's job + stats.
#[derive(Clone)]
pub(crate) struct Job {
    pub(crate) id: usize,
    pub(crate) group: String,
    pub(crate) jobid: Option<u64>,
    pub(crate) verb: SharedString,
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

    /// Plain-text summary for toasts and logs: `Copy report.pdf to nas`, or
    /// `Rename a.txt → b.txt` when the name changes.
    pub(crate) fn label(&self) -> String {
        match self.targets.as_slice() {
            [src, dst] if src.name == dst.name => format!("{} {} to {}", self.verb, src.name, dst.place()),
            targets => {
                let names: Vec<&str> = targets.iter().map(|t| t.name.as_ref()).collect();
                format!("{} {}", self.verb, names.join(" \u{2192} "))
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

pub(crate) enum JobsEvent {
    /// A successful mutating job: these `(remote, dir)` listings may have changed,
    /// so any view showing one should refetch (and others drop their stale cache).
    Invalidate(Vec<(String, String)>),
    /// A job finished: notify (success toasts auto-dismiss; failures stay until
    /// dismissed, showing rclone's error).
    /// `dst` is where a transfer's results landed (`remote`, folder), for "Show".
    Finished {
        verb: SharedString,
        label: SharedString,
        ok: bool,
        error: Option<SharedString>,
        /// The destination, for the toast's Show.
        dst: Option<JobTarget>,
    },
}

pub(crate) struct Jobs {
    service: Service,
    items: Vec<Job>,
    seq: usize,
}

impl EventEmitter<JobsEvent> for Jobs {}

impl Jobs {
    pub(crate) fn new(service: Service) -> Self {
        Self { service, items: Vec::new(), seq: 0 }
    }

    pub(crate) fn items(&self) -> &[Job] {
        &self.items
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn has_finished(&self) -> bool {
        self.items.iter().any(|j| j.done)
    }

    pub(crate) fn finished_count(&self) -> usize {
        self.items.iter().filter(|j| j.done).count()
    }

    pub(crate) fn running_count(&self) -> usize {
        self.items.iter().filter(|j| !j.done).count()
    }

    /// Share of bytes done across the running jobs, if any report a size.
    pub(crate) fn progress(&self) -> Option<f32> {
        let running = self.items.iter().filter(|j| !j.done);
        let (bytes, total) = running.fold((0u64, 0u64), |(b, t), j| (b + j.bytes, t + j.total));
        (total > 0).then(|| (bytes as f32 / total as f32).clamp(0.0, 1.0))
    }

    pub(crate) fn label_of(&self, id: usize) -> Option<String> {
        self.items.iter().find(|j| j.id == id).map(|j| j.label())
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
            j.error = Some(msg.clone());
            let (verb, label) = (j.verb.clone(), j.label().into());
            cx.emit(JobsEvent::Finished { verb, label, ok: false, error: Some(msg.into()), dst: None });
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
        let (verb, label, error) = (j.verb.clone(), j.label().into(), j.error.clone().map(Into::into));
        // A transfer's last target is its destination.
        let dst = (j.targets.len() > 1).then(|| j.targets.last().cloned()).flatten();
        let group = j.group.clone();
        cx.emit(JobsEvent::Finished { verb, label, ok: st.success, error, dst });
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
        verb: impl Into<SharedString>,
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
        self.enqueue(verb.into(), targets, command, reload_on_done, run, cx);
    }

    /// Re-run a failed/cancelled job: drop the old row, enqueue a fresh one.
    pub(crate) fn retry(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(job) = self.items.iter().find(|j| j.id == id) else {
            return;
        };
        let (verb, targets, command, reload, run) =
            (job.verb.clone(), job.targets.clone(), job.command.clone(), job.reload_on_done, job.run.clone());
        self.items.retain(|j| j.id != id);
        self.enqueue(verb, targets, command, reload, run, cx);
        cx.notify();
    }

    fn enqueue(
        &mut self,
        verb: SharedString,
        targets: Vec<JobTarget>,
        command: String,
        reload_on_done: bool,
        run: JobRun,
        cx: &mut Context<Self>,
    ) {
        let id = self.seq;
        self.seq += 1;
        let group = format!("rspace/{id}");
        tracing::info!(%group, command = %command, "job enqueued");
        self.items.push(Job {
            id,
            group: group.clone(),
            jobid: None,
            verb,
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
        cx.spawn(async move |this, cx| {
            let result = run(group).await;
            this.update(cx, |this, cx| this.on_job_submitted(id, result, cx)).ok();
        })
        .detach();
    }

    fn on_job_submitted(&mut self, id: usize, result: Result<u64, ServiceError>, cx: &mut Context<Self>) {
        // A job that fails to start never reaches the poll loop, so settle it here.
        let mut failed: Option<(SharedString, SharedString, SharedString)> = None;
        if let Some(j) = self.items.iter_mut().find(|j| j.id == id) {
            match result {
                Ok(jobid) => j.jobid = Some(jobid),
                Err(e) => {
                    let err = e.to_string();
                    tracing::warn!(command = %j.command, error = %err, "job submit failed");
                    j.done = true;
                    j.error = Some(err.clone());
                    failed = Some((j.verb.clone(), j.label().into(), err.into()));
                }
            }
        }
        if let Some((verb, label, err)) = failed {
            cx.emit(JobsEvent::Finished { verb, label, ok: false, error: Some(err), dst: None });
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

    pub(crate) fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.items.retain(|j| !j.done);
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
