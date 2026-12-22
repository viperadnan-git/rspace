//! Actions on the Tasks list: retry, cancel, remove, clear.

use super::*;

impl Workspace {
    // The TasksPane owns the selection and prunes it against live jobs each render,
    // so these executors only need the explicit id list captured at menu open.

    /// Re-enqueue the failed jobs among `ids` (retrying a running/done-ok job would
    /// duplicate it). Retry assigns fresh ids; the old ones prune out on render.
    pub(crate) fn retry_selected_tasks(&mut self, ids: &[usize], cx: &mut Context<Self>) {
        let failed: Vec<usize> = {
            let jobs = self.jobs.read(cx);
            jobs.items().iter().filter(|j| j.failed() && ids.contains(&j.id)).map(|j| j.id).collect()
        };
        self.tallies.values_mut().for_each(|t| t.retried(&failed));
        self.jobs.update(cx, |jobs, cx| {
            for id in &failed {
                jobs.retry(*id, cx);
            }
        });
    }

    /// Remove the finished jobs among `ids`; running ones are left untouched.
    pub(crate) fn remove_selected_tasks(&mut self, ids: &[usize], cx: &mut Context<Self>) {
        let done: Vec<usize> = {
            let jobs = self.jobs.read(cx);
            jobs.items().iter().filter(|j| j.done && ids.contains(&j.id)).map(|j| j.id).collect()
        };
        self.jobs.update(cx, |jobs, cx| {
            for id in &done {
                jobs.clear_job(*id, cx);
            }
        });
    }

    /// Cancel the running jobs among `ids`, behind one confirmation.
    pub(crate) fn request_cancel_tasks(&mut self, ids: &[usize], cx: &mut Context<Self>) {
        let (running, rows): (Vec<usize>, Vec<WellRow>) = {
            let jobs = self.jobs.read(cx).items().iter();
            jobs.filter(|j| !j.done && ids.contains(&j.id)).map(|j| (j.id, j.well_row())).unzip()
        };
        let (title, label) = match running.len() {
            0 => return,
            1 => ("Cancel this task?".to_string(), "Cancel task".to_string()),
            n => (format!("Cancel {n} tasks?"), format!("Cancel {n} tasks")),
        };
        let modal = cx.new(|cx| {
            ConfirmModal::new(title, "Files already copied stay where they are.", label, true, cx)
                .badge("icons/ban.svg", WARNING)
                .well(WellRow::capped(rows))
                .keep("Keep running")
        });
        let cancel = move |this: &mut Self, cx: &mut Context<Self>| {
            this.jobs.update(cx, |jobs, cx| {
                for id in running {
                    jobs.cancel(id, cx);
                }
            });
        };
        self.show_confirm(modal, cancel, cx);
    }

    /// Clear the finished jobs from the list, with a way back.
    pub(crate) fn clear_finished(&mut self, cx: &mut Context<Self>) {
        let cleared = self.jobs.update(cx, |jobs, cx| jobs.clear_finished(cx));
        if cleared.is_empty() {
            return;
        }
        let title = format!("Cleared {}", plural(cleared.len() as u64, "finished task"));
        let undo = Self::toast_action(cx, move |this, cx| {
            this.jobs.update(cx, |jobs, cx| jobs.restore(cleared.clone(), cx));
        });
        self.toast(ToastBody::done(title).action("Undo", undo), cx);
    }
}
