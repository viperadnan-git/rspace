//! The Tasks dialog as a first-class entity (like [`Explorer`]/[`Sidebar`]): it
//! owns the job-list rendering, the multi-selection, and keyboard focus. Side
//! effects — retry/cancel/remove, reveal, confirm dialogs, visibility — stay on the
//! [`Workspace`]; this reaches them through the weak handle. It reads the shared
//! [`Jobs`] entity and re-renders when it changes.

use gpui::{Entity, FontWeight, ScrollHandle, WeakEntity};

use super::*;
use crate::panels::bw_label;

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

/// A row of the Tasks list: a group label, or the job at an index of `Jobs::items`.
enum TaskRow {
    Label(&'static str),
    Job { ix: usize, last: bool },
}

/// Rows built beyond each edge of the view, so a fast scroll never shows a gap.
const TASK_OVERDRAW: usize = 4;
/// How far a row's highlight reaches past its text.
const ROW_BLEED: f32 = 12.0;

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

    /// Job ids in render order, for shift-range and select-all.
    fn ordered_ids(&self, cx: &App) -> Vec<usize> {
        let items = self.jobs.read(cx).items();
        grouped(items).into_iter().flatten().map(|ix| items[ix].id).collect()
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

    fn target_chip(&self, el_id: &'static str, target: JobTarget, cx: &mut Context<Self>) -> Stateful<Div> {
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

    /// One task: name over route on the left; what it did, or is doing, on the
    /// right. `last` in its group drops the separator.
    fn job_row(&self, job: &Job, narrow: bool, last: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = job.id;
        let selected = self.sel.contains(&id);
        let running = !job.done;
        let failed = job.failed();
        let pct = job.progress().share();
        let icon: AnyElement = if running {
            progress_ring(pct, 16.0).into_any_element()
        } else if job.cancelled {
            glyph("icons/ban.svg", 16.0, FG_SUBTLE).into_any_element()
        } else if failed {
            glyph("icons/circle_alert.svg", 16.0, DANGER).into_any_element()
        } else {
            glyph("icons/circle_check.svg", 16.0, SUCCESS).into_any_element()
        };

        let line2: AnyElement = match &job.error {
            Some(error) => failure(job, error).into_any_element(),
            None => {
                let files = if running && job.total_transfers > 1 {
                    format!(", {} of {}", job.transfers, plural(job.total_transfers, "file"))
                } else {
                    String::new()
                };
                div().truncate().child(format!("{}{files}", route(job.kind.label(), &job.targets))).into_any_element()
            }
        };

        let quiet = |text: String| div().flex_shrink_0().text_color(rgb(FG_MUTED)).child(text).into_any_element();
        let right: Option<AnyElement> = if failed {
            None
        } else if let Some(share) = pct.filter(|_| running) {
            Some(meter(job, share, narrow).into_any_element())
        } else if running {
            Some(quiet(unsized_work(job)))
        } else {
            let (what, took) = outcome(job);
            Some(
                h_flex()
                    .flex_shrink_0()
                    .gap(rem(6.0))
                    .text_color(rgb(FG_MUTED))
                    .child(what)
                    .child(div().text_color(rgb(FG_SUBTLE)).child(took))
                    .into_any_element(),
            )
        };

        let target = job.targets.last().cloned();
        let action: Option<AnyElement> = if running {
            let cancel = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.workspace.update(cx, |ws, cx| ws.request_cancel_tasks(&[id], cx)).ok();
            });
            Some(icon_button("cancel", "icons/x.svg", "Cancel").on_click(cancel).into_any_element())
        } else if failed {
            let retry = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.workspace.update(cx, |ws, cx| ws.retry_job(id, cx)).ok();
            });
            let button = Button::new("retry", "Try again", ButtonStyle::Secondary).size(ControlSize::Small);
            Some(button.on_click(retry).into_any_element())
        } else {
            target.clone().map(|t| {
                let tip = if t.is_local() { crate::SHOW_IN_FILE_MANAGER } else { "Show in rspace" };
                let reveal = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let t = t.clone();
                    this.workspace.update(cx, |ws, cx| ws.reveal_target(t, window, cx)).ok();
                });
                icon_button("reveal", "icons/folder_open.svg", tip).on_click(reveal).into_any_element()
            })
        };

        h_flex()
            .id(("job", id))
            .relative()
            .flex_shrink_0()
            .h(rem(TASK_ROW_H))
            // The highlight reaches past the text, which keeps the dialog's margin.
            .mx(rem(-ROW_BLEED))
            .px(rem(ROW_BLEED))
            .gap(rem(12.0))
            .rounded_md()
            .text_xs()
            .text_color(rgb(FG_SUBTLE))
            .map(|el| if selected { el.bg(rgba(SELECT)) } else { el.hover(|s| s.bg(rgba(OVERLAY))) })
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
            .when(!last, |el| {
                let line = div().absolute().bottom_0().left(rem(ROW_BLEED)).right(rem(ROW_BLEED));
                el.child(line.h(px(1.0)).bg(rgb(SEPARATOR)))
            })
            .child(icon)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(rem(3.0))
                    .line_height(rem(16.0))
                    .child(
                        h_flex()
                            .min_w(px(0.0))
                            .text_size(rem(13.0))
                            .line_height(rem(18.0))
                            .text_color(rgb(FG))
                            .children(target.map(|t| self.target_chip("name", t, cx))),
                    )
                    .child(line2),
            )
            .children(right)
            .child(
                h_flex()
                    .min_w(rem(22.0))
                    .flex_shrink_0()
                    .justify_end()
                    // Inner controls swallow the left press so they don't also change selection.
                    .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
                    .children(action),
            )
            .into_any_element()
    }

    fn header(&self, pad: f32, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_shrink_0()
            .h(rem(52.0))
            .pl(rem(pad))
            .pr(rem(12.0))
            .gap(rem(8.0))
            .child(div().flex_1().child(dialog_title("Tasks")))
            .when(self.jobs.read(cx).has_finished(), |el| {
                let clear = cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.workspace.update(cx, |ws, cx| ws.clear_finished(cx)).ok();
                });
                let button = Button::new("clear-finished", "Clear finished", ButtonStyle::Ghost);
                el.child(button.size(ControlSize::Small).tight().on_click(clear))
            })
            .child(icon_button("tasks-close", "icons/x.svg", "Close tasks").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.workspace.update(cx, |ws, cx| ws.set_screen(None, cx)).ok();
                },
            )))
    }

    /// Every running task added up, on a strip that is itself the progress bar.
    /// `None` when nothing runs.
    fn strip(&self, pad: f32, narrow: bool, cx: &App) -> Option<impl IntoElement> {
        let all = self.jobs.read(cx).progress();
        if all.count == 0 {
            return None;
        }
        let share = all.share();
        let rate = all.rate();
        let left = if rate.is_none() && share.is_none() { Some("Starting\u{2026}".to_string()) } else { all.left() };
        let limit = self.workspace.upgrade().and_then(|ws| ws.read(cx).store.get().bwlimit.clone());
        let wash = gpui::linear_gradient(
            90.0,
            gpui::linear_color_stop(rgba(PROGRESS_WASH), 0.0),
            gpui::linear_color_stop(rgba(PROGRESS_WASH_EDGE), 1.0),
        );
        Some(
            div()
                .relative()
                .flex_shrink_0()
                .h(rem(44.0))
                .overflow_hidden()
                .bg(rgb(INSET))
                .border_t_1()
                .border_b_1()
                .border_color(rgb(SEPARATOR))
                .when_some(share.filter(|s| *s > 0.0), |el, share| {
                    let fill = div().absolute().top_0().left_0().h_full().w(relative(share));
                    el.child(fill.bg(wash).border_r_2().border_color(rgb(ACCENT_TEXT)))
                })
                .child(
                    h_flex()
                        .relative()
                        .size_full()
                        .px(rem(pad))
                        .gap(rem(12.0))
                        .text_xs()
                        .text_color(rgb(FG_MUTED))
                        .whitespace_nowrap()
                        .when_some(share, |el, share| {
                            let percent = div().min_w(rem(38.0)).text_size(rem(16.0)).child(percent(share));
                            el.child(percent.font_weight(FontWeight::SEMIBOLD).text_color(rgb(FG)))
                        })
                        .child(
                            div()
                                .text_size(rem(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(FG))
                                .child(format!("{} running", all.count)),
                        )
                        .when(share.is_some() && !narrow, |el| el.child(amount(all.bytes, all.total)))
                        .child(div().flex_1())
                        .when_some(limit.filter(|_| !narrow), |el, rate| {
                            el.child(div().text_color(rgb(FG)).child(format!("Limited to {}", bw_label(&rate))))
                        })
                        .children(rate)
                        .children(left.map(|left| div().text_color(rgb(FG)).child(left))),
                ),
        )
    }
}

impl Render for TasksPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Self-heal the selection: drop ids whose jobs are gone (cleared/retried).
        let live: HashSet<usize> = self.jobs.read(cx).items().iter().map(|j| j.id).collect();
        self.sel.retain(|id| live.contains(id));

        let narrow = f32::from(window.viewport_size().width) < TASKS_WIDE_MIN;
        let pad = if narrow { 20.0 } else { 32.0 };

        let items = self.jobs.read(cx).items();
        let mut rows = Vec::with_capacity(items.len() + 3);
        for (title, ixs) in ["Running", "Failed", "Finished"].into_iter().zip(grouped(items)) {
            if let Some(last) = ixs.last().copied() {
                rows.push(TaskRow::Label(title));
                rows.extend(ixs.into_iter().map(|ix| TaskRow::Job { ix, last: ix == last }));
            }
        }
        // Rows have fixed heights, so only those in view (plus overdraw) are built;
        // spacers stand in for the rest. Every frame would otherwise build the whole
        // history (up to hundreds of rows).
        let rem_size = window.rem_size();
        let height = |row: &TaskRow| match row {
            TaskRow::Label(_) => rem(TASK_LABEL_H).to_pixels(rem_size),
            TaskRow::Job { .. } => rem(TASK_ROW_H).to_pixels(rem_size),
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
        let built: Vec<AnyElement> = rows[first..last]
            .iter()
            .map(|row| match row {
                TaskRow::Label(title) => group_label(title).into_any_element(),
                TaskRow::Job { ix, last } => {
                    // Cloned because building a row needs `cx` mutably.
                    let job = self.jobs.read(cx).items()[*ix].clone();
                    self.job_row(&job, narrow, *last, cx)
                }
            })
            .collect();
        let body = if rows.is_empty() {
            empty().into_any_element()
        } else {
            v_flex()
                .id("tasks")
                .flex_1()
                .min_h(px(0.0))
                .px(rem(pad))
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
        modal_card("tasks-card", "Tasks", &self.focus, cx)
            .track_focus(&self.focus)
            // "modal" keeps the explorer's shortcuts (delete, rename) off the list behind.
            .key_context("modal Tasks")
            .on_action(cx.listener(Self::select_all))
            .p_0()
            .w(rem(880.0))
            .h(rem(560.0))
            .max_w(relative(0.94))
            .max_h(relative(0.9))
            .overflow_hidden()
            .font_features(tabular_nums())
            .child(self.header(pad, cx))
            .children(self.strip(pad, narrow, cx))
            .child(body)
    }
}

/// Indices into `items` by group: running, failed, finished; newest first in each.
fn grouped(items: &[Job]) -> [Vec<usize>; 3] {
    let mut groups = [const { Vec::new() }; 3];
    for (ix, job) in items.iter().enumerate().rev() {
        let group = match (job.done, job.failed()) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => 2,
        };
        groups[group].push(ix);
    }
    groups
}

fn group_label(title: &'static str) -> impl IntoElement {
    h_flex()
        .h(rem(TASK_LABEL_H))
        .flex_shrink_0()
        .items_end()
        .pb(rem(6.0))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(FG_SUBTLE))
        .child(title)
}

fn empty() -> impl IntoElement {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(rem(4.0))
        // Centered on the dialog, not on what the header leaves.
        .pb(rem(52.0))
        .child(svg().path("icons/tasks.svg").size(rem(20.0)).mb(rem(8.0)).text_color(rgb(FG_SUBTLE)))
        .child(div().text_size(rem(13.0)).font_weight(FontWeight::MEDIUM).child("No tasks"))
        .child(
            div()
                .text_xs()
                .text_color(rgb(FG_MUTED))
                .child("Copies, moves, downloads and deletes show up here while they run."),
        )
}

fn amount(bytes: u64, total: u64) -> String {
    format!("{} of {}", human_size(bytes as i64), human_size(total as i64))
}

/// How many files failed, then the end of rclone's message: it leads with paths
/// and ends with the cause. Full text and failing files on hover.
fn failure(job: &Job, error: &str) -> impl IntoElement {
    let n = job.failed_files.len();
    let mut tip = error.to_string();
    for f in job.failed_files.iter().filter(|f| f.name != error) {
        tip.push_str(&format!("\n{}: {}", f.name, f.error));
    }
    h_flex()
        .id("error")
        .min_w(px(0.0))
        .gap(rem(4.0))
        .text_color(rgb(DANGER))
        .tip(tip)
        .when(n > 1, |el| el.child(div().flex_shrink_0().child(format!("{n} files failed."))))
        .child(
            div().min_w(px(0.0)).overflow_hidden().whitespace_nowrap().text_ellipsis_start().child(error.to_string()),
        )
}

/// A running job's bar and percentage, over its amount, speed and time left.
fn meter(job: &Job, share: f32, narrow: bool) -> impl IntoElement {
    let progress = job.progress();
    v_flex()
        .w(rem(if narrow { 150.0 } else { 270.0 }))
        .flex_shrink_0()
        .gap(rem(3.0))
        .line_height(rem(16.0))
        .whitespace_nowrap()
        .child(
            h_flex()
                .h(rem(18.0))
                .gap(rem(10.0))
                .child(div().flex_1().child(progress_bar(share, 4.0)))
                .child(div().min_w(rem(28.0)).text_right().text_color(rgb(FG)).child(percent(share))),
        )
        .child(
            h_flex()
                .h(rem(16.0))
                .gap(rem(10.0))
                .when(!narrow, |el| {
                    el.child(amount(job.bytes, job.total)).children(progress.rate()).child(div().flex_1())
                })
                .children(progress.left().map(|left| div().text_color(rgb(FG_MUTED)).child(left))),
        )
}

/// What a running job has done while rclone reports no size for it.
fn unsized_work(job: &Job) -> String {
    match (job.bytes, job.removed) {
        (0, 0) => "Starting\u{2026}".into(),
        (0, removed) => format!("{removed} removed"),
        (bytes, _) => match job.progress().rate() {
            Some(rate) => format!("{}, {rate}", human_size(bytes as i64)),
            None => human_size(bytes as i64),
        },
    }
}

/// What a finished job did, and how long it took.
fn outcome(job: &Job) -> (String, String) {
    let time = human_duration(job.elapsed_ms);
    if job.cancelled {
        let what =
            job.progress().share().map_or("Cancelled".into(), |share| format!("Cancelled at {}", percent(share)));
        return (what, format!("after {time}"));
    }
    let what = match (job.total, job.total_transfers) {
        (1.., n) if n > 1 => format!("{}, {}", plural(n, "file"), human_size(job.total as i64)),
        (1.., _) => human_size(job.total as i64),
        _ if job.removed > 0 => format!("{} removed", job.removed),
        // rclone counts nothing when it moves a whole folder in one server-side
        // step, or when a copy finds nothing to send.
        (0, 0) => match job.kind {
            JobKind::Op(Operation::Move) => "Moved in place".into(),
            JobKind::Op(Operation::Copy) | JobKind::Sync(SyncMode::Copy) => "Nothing to copy".into(),
            _ => String::new(),
        },
        _ => String::new(),
    };
    let took = if what.is_empty() { format!("Took {time}") } else { format!("in {time}") };
    (what, took)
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
