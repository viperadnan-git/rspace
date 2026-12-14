//! The Tasks panel as a first-class entity (like [`Explorer`]/[`Sidebar`]): it
//! owns the job-list rendering, the multi-selection, and keyboard focus. Side
//! effects — retry/cancel/remove, reveal, confirm dialogs, dock — stay on the
//! [`Workspace`]; this reaches them through the weak handle. It reads the shared
//! [`Jobs`] entity and re-renders when it changes.

use gpui::{Entity, PathBuilder, ScrollHandle, WeakEntity, canvas};

use super::*;

pub(crate) struct TasksPane {
    workspace: WeakEntity<Workspace>,
    jobs: Entity<Jobs>,
    focus: FocusHandle,
    /// Multi-selection by job id; pruned against live jobs each render.
    sel: Selection<usize>,
    /// The list's scroll; its offset picks the rows to build.
    scroll: ScrollHandle,
    _obs: gpui::Subscription,
}

/// A row of the Tasks list: a section label, or the job at an index of `Jobs::items`.
enum TaskRow {
    Label(&'static str),
    Job(usize),
}

/// Rows built beyond each edge of the view, so a fast scroll never shows a gap.
const TASK_OVERDRAW: usize = 4;

impl Focusable for TasksPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TasksPane {
    pub(crate) fn new(workspace: WeakEntity<Workspace>, jobs: Entity<Jobs>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&jobs, |_, _, cx| cx.notify());
        Self {
            workspace,
            jobs,
            focus: cx.focus_handle(),
            sel: Selection::new(),
            scroll: ScrollHandle::new(),
            _obs: obs,
        }
    }

    // --- selection ------------------------------------------------------------

    /// Job ids in render order (running, then finished; newest first in each),
    /// for shift-range and select-all.
    fn ordered_ids(&self, cx: &App) -> Vec<usize> {
        let (running, finished): (Vec<&Job>, Vec<&Job>) =
            self.jobs.read(cx).items().iter().rev().partition(|j| !j.done);
        running.into_iter().chain(finished).map(|j| j.id).collect()
    }

    fn select_only(&mut self, id: usize, cx: &mut Context<Self>) {
        self.sel.select_only(id);
        cx.notify();
    }

    fn toggle(&mut self, id: usize, cx: &mut Context<Self>) {
        self.sel.toggle(id);
        cx.notify();
    }

    fn range_to(&mut self, id: usize, cx: &mut Context<Self>) {
        let order = self.ordered_ids(cx);
        self.sel.range_to(&order, id);
        cx.notify();
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.sel.is_empty() {
            self.sel.clear();
            cx.notify();
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let order = self.ordered_ids(cx);
        self.sel.all(&order);
        cx.notify();
    }

    // --- rendering ------------------------------------------------------------

    fn target_chip(&self, el_id: SharedString, target: JobTarget, cx: &mut Context<Self>) -> Stateful<Div> {
        let full_path = target.location();
        let label = target.name.clone();
        // The negative margin keeps the text on the route line's edge; the padding is only the hover pill.
        div()
            .id(el_id)
            .min_w(px(0.0))
            .ml(px(-4.0))
            .px_1()
            .rounded_md()
            .overflow_hidden()
            .whitespace_nowrap()
            // Middle, so a long file name keeps its extension.
            .text_ellipsis_middle()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(OVERLAY)))
            .tip(full_path)
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                let target = target.clone();
                this.workspace.update(cx, |ws, cx| ws.reveal_target(target, window, cx)).ok();
            }))
            .child(label)
    }

    /// One task: a fixed-height row of aligned columns — status, name over route,
    /// progress, amount, rate, action. `narrow` folds amount and rate into the
    /// progress column.
    fn job_row(&self, job: &Job, selected: bool, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = job.id;
        let key = SharedString::from(format!("job-{id}"));
        let (bytes, total) = (job.bytes, job.total);
        let pct = (total > 0).then(|| (bytes as f64 / total as f64).clamp(0.0, 1.0) as f32);
        let time = human_duration(job.elapsed_ms);
        let size = |b: u64| human_size(b as i64);
        let status = if job.cancelled {
            TaskStatus::Cancelled
        } else if let Some(err) = &job.error {
            TaskStatus::Failed(err.clone().into())
        } else if job.done {
            TaskStatus::Done
        } else {
            TaskStatus::Running
        };

        let icon: AnyElement = match &status {
            TaskStatus::Running => progress_ring(pct).into_any_element(),
            TaskStatus::Done => status_icon("icons/circle_check.svg", SUCCESS),
            TaskStatus::Failed(_) => status_icon("icons/circle_alert.svg", DANGER),
            TaskStatus::Cancelled => status_icon("icons/ban.svg", FG_SUBTLE),
        };

        // Line 2: the route, or for a failure the end of rclone's message — it
        // leads with paths and ends with the cause. Full text and failing files on hover.
        let files = if !job.done && job.total_transfers > 1 {
            format!(" \u{b7} {} of {} files", job.transfers, job.total_transfers)
        } else {
            String::new()
        };
        let line2: AnyElement = match &status {
            TaskStatus::Failed(msg) => {
                let mut tip = msg.to_string();
                for f in job.failed_files.iter().filter(|f| f.name.as_str() != msg.as_str()) {
                    tip.push_str(&format!("\n{}: {}", f.name, f.error));
                }
                div()
                    .id(SharedString::from(format!("{key}-err")))
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_start()
                    .text_color(rgb(DANGER))
                    .tip(tip)
                    .child(msg.clone())
                    .into_any_element()
            }
            _ => div()
                .min_w(px(0.0))
                .truncate()
                .text_color(rgb(FG_SUBTLE))
                .child(format!("{}{files}", route(&job.verb, &job.targets)))
                .into_any_element(),
        };

        // The status word (when there's no bar) and its colour, then the amount and
        // rate columns, each a (top, bottom) pair.
        let left = (job.speed > 0.0 && total > bytes).then(|| eta((total - bytes) as f64 / job.speed));
        let speed = if job.speed > 0.0 { format!("{}/s", size(job.speed as u64)) } else { String::new() };
        let none = || (String::new(), String::new());
        let ((word, word_color), amount, rate) = match &status {
            TaskStatus::Running if pct.is_some() => {
                ((String::new(), FG), (size(bytes), format!("of {}", size(total))), (speed, left.unwrap_or_default()))
            }
            TaskStatus::Running if bytes == 0 && job.removed > 0 => {
                ((format!("{} removed", job.removed), FG_MUTED), none(), none())
            }
            TaskStatus::Running if bytes == 0 => (("Starting\u{2026}".into(), FG_SUBTLE), none(), none()),
            TaskStatus::Running => ((size(bytes), FG_MUTED), none(), (speed, String::new())),
            TaskStatus::Done => {
                let n = job.total_transfers;
                let amount = if total > 0 {
                    (size(total), if n > 1 { format!("{n} files") } else { String::new() })
                } else if job.removed > 0 {
                    (format!("{} removed", job.removed), String::new())
                } else {
                    // rclone counts nothing when it moves a whole folder in one
                    // server-side step, or when a copy finds nothing to send.
                    match job.verb.as_ref() {
                        "Move" if job.total_transfers == 0 => ("Moved in place".into(), String::new()),
                        "Copy" if job.total_transfers == 0 => ("Nothing to copy".into(), String::new()),
                        _ => none(),
                    }
                };
                ((String::new(), FG_SUBTLE), amount, (String::new(), format!("took {time}")))
            }
            TaskStatus::Cancelled => {
                let word = pct.map_or("Cancelled".into(), |p| format!("Cancelled at {}%", (p * 100.0).round() as u32));
                let amount = if total > 0 { (size(bytes), format!("of {}", size(total))) } else { none() };
                ((word, FG_MUTED), amount, (String::new(), format!("after {time}")))
            }
            TaskStatus::Failed(_) => {
                let n = job.failed_files.len();
                ((if n > 1 { format!("{n} failed") } else { "Failed".into() }, DANGER), none(), none())
            }
        };

        let progress = match (matches!(status, TaskStatus::Running), pct) {
            (true, Some(p)) => h_flex()
                .w_full()
                .gap(rem(8.0))
                .child(
                    div()
                        .flex_1()
                        .h(rem(4.0))
                        .rounded_full()
                        .bg(rgb(SEPARATOR_ELEVATED))
                        .child(div().h_full().w(relative(p)).rounded_full().bg(rgb(ACCENT_TEXT))),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .min_w(rem(32.0))
                        .text_right()
                        .text_color(rgb(FG))
                        .child(format!("{}%", (p * 100.0).round() as u32)),
                )
                .into_any_element(),
            _ => div().truncate().text_color(rgb(word_color)).child(word).into_any_element(),
        };
        let pair = |w: f32, (top, bottom): (String, String)| {
            v_flex()
                .w(rem(w))
                .flex_shrink_0()
                .gap(px(2.0))
                .items_end()
                .child(div().text_color(rgb(FG_MUTED)).child(top))
                .child(div().text_color(rgb(FG_SUBTLE)).child(bottom))
        };
        // Narrow: the rate (running) or amount (finished) moves under the progress.
        let folded = {
            let parts = if matches!(status, TaskStatus::Running) {
                [rate.0.clone(), rate.1.clone()]
            } else {
                [amount.0.clone(), rate.1.clone()]
            };
            parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" \u{b7} ")
        };

        let action = |suffix: &str, icon: &'static str, tip: &'static str| {
            icon_button(SharedString::from(format!("{suffix}-{id}")), icon, tip)
        };
        let target = job.targets.last().cloned();
        let actions = h_flex()
            .w(rem(48.0))
            .flex_shrink_0()
            .justify_end()
            // Inner controls swallow the left press so they don't also change selection.
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()))
            .map(|el| match &status {
                TaskStatus::Running => el.child(action("cancel", "icons/x.svg", "Cancel").on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.workspace.update(cx, |ws, cx| ws.request_cancel_job(id, cx)).ok();
                    },
                ))),
                TaskStatus::Failed(_) => el.child(action("retry", "icons/rotate_ccw.svg", "Retry").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.workspace.update(cx, |ws, cx| ws.retry_job(id, cx)).ok();
                    }),
                )),
                _ => el.when_some(target.clone(), |el, t| {
                    let tip = if t.is_local() { crate::SHOW_IN_FILE_MANAGER } else { "Show in rspace" };
                    el.child(action("reveal", "icons/folder_open.svg", tip).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            let t = t.clone();
                            this.workspace.update(cx, |ws, cx| ws.reveal_target(t, window, cx)).ok();
                        },
                    )))
                }),
            });

        let failed = matches!(status, TaskStatus::Failed(_));
        h_flex()
            .id(key.clone())
            .w_full()
            .h(rem(TASK_ROW_H))
            .border_b_1()
            .border_color(rgb(SEPARATOR))
            .flex_shrink_0()
            .pl(rem(12.0))
            .pr(rem(8.0))
            .gap(rem(16.0))
            .items_center()
            .text_xs()
            // Tight leading, inherited by every column, so both lines sit evenly
            // between the separators.
            .line_height(relative(1.2))
            .font_features(tabular_nums())
            .map(|el| {
                if selected {
                    el.bg(rgba(SELECT))
                } else if failed {
                    el.bg(rgba(DANGER_SOFT))
                } else {
                    el.hover(|s| s.bg(rgba(OVERLAY)))
                }
            })
            // Stop propagation so the list's empty-space handler doesn't clear selection.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.focus.focus(window, cx);
                    let m = e.modifiers;
                    if m.secondary(cx) {
                        this.toggle(id, cx);
                    } else if m.shift {
                        this.range_to(id, cx);
                    } else {
                        this.select_only(id, cx);
                    }
                }),
            )
            // Finder-style: right-click selects the row first if it wasn't already selected.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !this.sel.contains(&id) {
                        this.sel.select_only(id);
                    }
                    // The selection is a HashSet; sort for a stable order.
                    // Job ids are monotonic, so this is submission order.
                    let mut ids: Vec<usize> = this.sel.iter().copied().collect();
                    ids.sort_unstable();
                    let pos = e.position;
                    this.workspace.update(cx, |ws, cx| ws.open_task_menu(ids, pos, cx)).ok();
                    cx.notify();
                }),
            )
            .child(h_flex().w(rem(16.0)).flex_shrink_0().justify_center().child(icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(
                        h_flex().min_w(px(0.0)).text_sm().text_color(rgb(FG)).children(
                            target.map(|t| self.target_chip(SharedString::from(format!("{key}-name")), t, cx)),
                        ),
                    )
                    .child(line2),
            )
            .child(
                v_flex()
                    .w(rem(168.0))
                    .flex_shrink_0()
                    .gap(px(2.0))
                    .child(progress)
                    .when(narrow && !folded.is_empty(), |el| {
                        el.child(div().truncate().text_color(rgb(FG_SUBTLE)).child(folded))
                    }),
            )
            .when(!narrow, |el| el.child(pair(104.0, amount)).child(pair(92.0, rate)))
            .child(actions)
            .into_any_element()
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let jobs = self.jobs.read(cx);
        let running: Vec<&Job> = jobs.items().iter().filter(|j| !j.done).collect();
        let speed: f64 = running.iter().map(|j| j.speed).sum();
        let remaining: u64 = running.iter().map(|j| j.total.saturating_sub(j.bytes)).sum();
        let summary = match running.len() {
            0 => String::new(),
            n if speed > 0.0 && remaining > 0 => {
                format!("{n} running, {}/s, about {}", human_size(speed as i64), eta(remaining as f64 / speed))
            }
            n => format!("{n} running"),
        };
        let has_finished = jobs.has_finished();
        h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(PANE_HEADER_H))
            .gap(rem(12.0))
            .items_center()
            .pl(rem(12.0))
            .pr(rem(8.0))
            .border_b_1()
            .border_color(rgb(SEPARATOR))
            .text_xs()
            .child(div().text_color(rgb(FG_MUTED)).font_weight(gpui::FontWeight::MEDIUM).child("Tasks"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .font_features(tabular_nums())
                    .text_color(rgb(FG_SUBTLE))
                    .child(summary),
            )
            .when(has_finished, |el| {
                el.child(icon_button("clear-finished", "icons/trash.svg", "Clear finished").on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.workspace.update(cx, |ws, cx| ws.request_clear_finished(cx)).ok();
                    },
                )))
            })
            .child(icon_button("tasks-close", "icons/x.svg", "Close").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.workspace.update(cx, |ws, cx| ws.show_tasks(false, cx)).ok();
                },
            )))
    }
}

impl Render for TasksPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Self-heal the selection: drop ids whose jobs are gone (cleared/retried).
        let live: HashSet<usize> = self.jobs.read(cx).items().iter().map(|j| j.id).collect();
        self.sel.retain(|id| live.contains(id));

        // Combined progress of the running tasks, drawn on the dock's top edge.
        let share = self.jobs.read(cx).progress();
        let narrow =
            self.workspace.upgrade().is_some_and(|ws| f32::from(ws.read(cx).center_width(window, cx)) < TASKS_WIDE_MIN);

        // Newest first, running above finished, each under its own label.
        let items = self.jobs.read(cx).items();
        let (running, finished): (Vec<usize>, Vec<usize>) = (0..items.len()).rev().partition(|&i| !items[i].done);
        let empty = items.is_empty();
        let mut rows = Vec::with_capacity(items.len() + 2);
        for (title, ixs) in [("Running", running), ("Finished", finished)] {
            if !ixs.is_empty() {
                rows.push(TaskRow::Label(title));
                rows.extend(ixs.into_iter().map(TaskRow::Job));
            }
        }
        // Rows have fixed heights, so only those in view (plus overdraw) are built;
        // spacers stand in for the rest. Every frame would otherwise build the whole
        // history (up to hundreds of rows).
        let rem_size = window.rem_size();
        let height = |row: &TaskRow| match row {
            TaskRow::Label(_) => rem(TASK_LABEL_H).to_pixels(rem_size),
            TaskRow::Job(_) => rem(TASK_ROW_H).to_pixels(rem_size),
        };
        let view = self.scroll.bounds().size.height;
        let view = if view > px(0.0) { view } else { window.viewport_size().height };
        // gpui clamps an overshooting wheel offset only at prepaint; clamp here too
        // or a big jump renders one blank frame.
        let total: Pixels = rows.iter().map(height).sum();
        let top = (-self.scroll.offset().y).clamp(px(0.0), (total - view).max(px(0.0)));
        let mut y = px(0.0);
        let (mut first, mut last) = (rows.len(), 0);
        for (i, row) in rows.iter().enumerate() {
            let h = height(row);
            if y + h > top && y < top + view {
                first = first.min(i);
                last = i + 1;
            }
            y += h;
        }
        let first = first.min(last).saturating_sub(TASK_OVERDRAW);
        let last = (last + TASK_OVERDRAW).min(rows.len());
        let above: Pixels = rows[..first].iter().map(height).sum();
        let below: Pixels = rows[last..].iter().map(height).sum();
        let shown = &rows[first..last];
        // Clone just the jobs in view: building a row needs `cx` mutably.
        let mut jobs = shown
            .iter()
            .filter_map(|row| match row {
                TaskRow::Job(i) => Some(items[*i].clone()),
                TaskRow::Label(_) => None,
            })
            .collect::<Vec<Job>>()
            .into_iter();
        let label = |text: &'static str| {
            h_flex()
                .h(rem(TASK_LABEL_H))
                .flex_shrink_0()
                .items_end()
                .px(rem(12.0))
                .pb(rem(6.0))
                .text_xs()
                .border_b_1()
                .border_color(rgb(SEPARATOR))
                .text_color(rgb(FG_SUBTLE))
                .child(text)
                .into_any_element()
        };
        let mut built: Vec<AnyElement> = Vec::with_capacity(shown.len());
        for row in shown {
            built.push(match row {
                TaskRow::Label(title) => label(title),
                TaskRow::Job(_) => {
                    let job = jobs.next().expect("one clone per job row");
                    self.job_row(&job, self.sel.contains(&job.id), narrow, cx)
                }
            });
        }
        let body = if empty {
            centered("No tasks", FG_SUBTLE).into_any_element()
        } else {
            v_flex()
                .id("tasks")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                // Row handlers stop propagation, so this only sees empty space.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        this.focus.focus(window, cx);
                        this.clear(cx);
                    }),
                )
                .child(div().flex_shrink_0().h(above))
                .children(built)
                .child(div().flex_shrink_0().h(below))
                .into_any_element()
        };
        v_flex()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .track_focus(&self.focus)
            .key_context("Tasks")
            .on_action(cx.listener(Self::select_all))
            .child(self.header(cx))
            .child(body)
            .when_some(share, |el, share| {
                el.child(
                    div().absolute().top(px(-1.0)).left(px(0.0)).h(px(2.0)).w(relative(share)).bg(rgb(ACCENT_TEXT)),
                )
            })
    }
}

enum TaskStatus {
    Running,
    Done,
    Cancelled,
    Failed(SharedString),
}

fn status_icon(path: &'static str, color: u32) -> AnyElement {
    svg().path(path).size(rem(16.0)).flex_shrink_0().text_color(rgb(color)).into_any_element()
}

/// A 16px ring that fills clockwise with `frac`; a short grey arc before rclone
/// reports a size.
fn progress_ring(frac: Option<f32>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let side = f32::from(bounds.size.width.min(bounds.size.height));
            let (r, stroke) = (side * 6.5 / 16.0, side * 2.0 / 16.0);
            let c = bounds.center();
            let at = |turn: f32| {
                let a = turn * std::f32::consts::TAU;
                point(c.x + px(r * a.sin()), c.y - px(r * a.cos()))
            };
            let radii = point(px(r), px(r));
            let mut arc = |from: f32, to: f32, color: u32| {
                let mut b = PathBuilder::stroke(px(stroke));
                b.move_to(at(from));
                // Two halves, so a full turn is still two well-defined arcs.
                let mid = from + (to - from) / 2.0;
                b.arc_to(radii, px(0.0), false, true, at(mid));
                b.arc_to(radii, px(0.0), false, true, at(to));
                if let Ok(path) = b.build() {
                    window.paint_path(path, rgb(color));
                }
            };
            arc(0.0, 0.999, SEPARATOR_ELEVATED);
            match frac {
                Some(f) if f > 0.0 => arc(0.0, f.min(0.999), ACCENT_TEXT),
                Some(_) => {}
                None => arc(0.0, 0.25, FG_SUBTLE),
            }
        },
    )
    .size(rem(16.0))
    .flex_shrink_0()
}

/// Coarse time remaining; seconds only near the end.
fn eta(secs: f64) -> String {
    let s = secs.ceil() as u64;
    match s {
        0..60 => format!("{s}s left"),
        60..3600 => format!("{} min left", s.div_ceil(60)),
        _ => format!("{}h {}m left", s / 3600, s % 3600 / 60),
    }
}

/// "Copy gdrive → nas" across remotes, "Delete in nas" within one.
fn route(verb: &str, targets: &[JobTarget]) -> String {
    match targets {
        [src, dst, ..] if src.remote != dst.remote => format!("{verb} {} \u{2192} {}", src.place(), dst.place()),
        [t, ..] => format!("{verb} in {}", t.remote),
        [] => verb.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eta_is_coarse() {
        assert_eq!(eta(4.2), "5s left");
        assert_eq!(eta(61.0), "2 min left");
        assert_eq!(eta(3600.0 * 2.0 + 300.0), "2h 5m left");
    }

    #[test]
    fn route_names_both_remotes_only_across_remotes() {
        let t = |remote: &str| JobTarget::new("a", remote.into(), "a".into(), false);
        assert_eq!(route("Copy", &[t("gdrive"), t("nas")]), "Copy gdrive \u{2192} nas");
        assert_eq!(route("Move", &[t("nas"), t("nas")]), "Move in nas");
        assert_eq!(route("Delete", &[t("nas")]), "Delete in nas");
    }

    #[test]
    fn download_routes_to_its_local_folder() {
        let src = JobTarget::new("a.jpg", "gdrive".into(), "photos/a.jpg".into(), false);
        let dst = JobTarget::local("a.jpg", "/Users/me/Downloads/a.jpg".into(), false);
        assert_eq!(route("Download", &[src, dst.clone()]), "Download gdrive \u{2192} Downloads");
        assert_eq!(dst.location(), "/Users/me/Downloads/a.jpg");
    }
}
