//! The bottom status bar: daemon status button + popover, open-remote info,
//! job counts. The daemon health/logic lives in the `DaemonStatus` entity; this
//! renders it with the shared popover/menu helpers (consistent with the menus).

use gpui::Anchor;

use super::*;
use crate::daemon::DownCause;

impl Workspace {
    pub(crate) fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let density = Density::of(window);
        // Small windows and splits drop the labels, keeping icons and numbers.
        let compact = self.sidebar_rail(window);
        let (info, size) = if self.open_remote(cx).is_some() {
            let exp = self.explorer();
            let exp = exp.read(cx);
            let total = exp.entries().len();
            match exp.selection_len() {
                0 => (plural(total as u64, "item"), None),
                n => {
                    let bytes = exp.selected_bytes();
                    let count = match density {
                        Density::Min | Density::Compact => format!("{n} selected"),
                        _ => format!("{n} of {total} selected"),
                    };
                    (count, (bytes > 0 && density > Density::Min).then(|| human_size(bytes)))
                }
            }
        } else {
            (plural(self.remotes.len() as u64, "remote"), None)
        };
        bar()
            .child(self.rc_status(compact, self.sidebar_shown_width(window, cx), cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .px(rem(12.0))
                    .gap(rem(8.0))
                    .child(div().min_w(px(0.0)).truncate().child(info))
                    .children(
                        size.map(|size| {
                            div().flex_shrink_0().whitespace_nowrap().text_color(rgb(FG_SUBTLE)).child(size)
                        }),
                    ),
            )
            .when(self.is_split(), |el| el.child(self.sync_status(cx)))
            .child(self.tasks_toggle(compact, cx))
    }

    /// Status-bar sync button (only while split): opens the compare/sync popover
    /// anchored above it. Mirrors the daemon status button.
    fn sync_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.sync_popover_open();
        let card = open.then(|| {
            self.popover_surface("sync-popover", vec![self.sync_pane.clone().into_any_element()])
                .w(rem(360.0))
                .rounded_sm()
        });
        cell_with_popover(
            status_cell("sync-status")
                .border_l_1()
                .aria_label("Sync")
                .aria_expanded(open)
                .when(open, |el| el.bg(rgba(SELECT_MUTED)))
                .child(glyph("icons/git_compare.svg", 13.0, FG_MUTED))
                .child("Sync")
                .when_some(self.compare_counts(), |el, (differ, src_only, dst_only, _)| {
                    let n = differ + src_only + dst_only;
                    el.child(div().text_color(rgb(FG)).child(if n == 0 {
                        "in sync".to_string()
                    } else {
                        format!("{n} differ")
                    }))
                })
                .when(!open, |el| el.tip("Compare and sync the two panes"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.close_menus();
                    this.menu = Some(ActiveMenu::SyncPopover);
                    cx.notify();
                })),
            Anchor::BottomRight,
            card,
        )
    }

    /// The daemon cell, as wide as the sidebar above it: a health dot and the
    /// version, or what's wrong. Opens the rcd popover; the tooltip is suppressed
    /// while that's open, like Zed's status-bar buttons.
    fn rc_status(&self, compact: bool, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let popover = self.rc_popover();
        let open = popover.is_some();
        let health = self.daemon.read(cx).health().clone();
        let dot = |color: u32| status_dot(color).size(rem(7.0)).into_any_element();
        let (color, icon, label, tip): (u32, AnyElement, SharedString, SharedString) = match &health {
            RcHealth::Up => (
                FG_MUTED,
                dot(SUCCESS),
                self.version.replacen(" v", " ", 1).into(),
                "rclone rc daemon connected".into(),
            ),
            RcHealth::Down(cause, e) => {
                let label = match cause {
                    DownCause::Unreachable => "rclone not responding",
                    DownCause::Stopped | DownCause::RestartFailed => "rclone stopped",
                };
                (DANGER, dot(DANGER), label.into(), format!("rclone rc daemon unreachable: {e}").into())
            }
            RcHealth::Restarting => (
                FG_MUTED,
                spinner("rc-spin", px(12.0), FG_MUTED).into_any_element(),
                "Restarting rclone\u{2026}".into(),
                "Restarting rclone daemon…".into(),
            ),
            RcHealth::Unknown => {
                (FG_SUBTLE, dot(FG_SUBTLE), "Connecting\u{2026}".into(), "Checking rclone daemon…".into())
            }
        };
        cell_with_popover(
            status_cell("rc-status")
                .min_w(width)
                .border_r_1()
                .when(compact, |el| el.justify_center())
                .aria_label(tip.clone())
                .aria_expanded(open)
                .when(open, |el| el.bg(rgba(OVERLAY)))
                .child(icon)
                .when(!compact, |el| el.child(div().text_color(rgb(color)).child(label)))
                // A limit slows every transfer; keep it visible while on.
                .when_some(self.store.get().bwlimit.clone(), |el, rate| {
                    el.child(div().text_color(rgb(ACCENT_TEXT)).child(bw_label(&rate)))
                })
                .when(!open, |el| el.tip(tip))
                // Only reachable while closed — the open backdrop intercepts clicks.
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.close_menus();
                    let spec = this.rc_menu_spec(cx);
                    let (menu, sub) = this.build_menu(spec, cx);
                    this.menu = Some(ActiveMenu::RcPopover { menu, _dismiss: sub });
                    cx.notify();
                })),
            Anchor::BottomLeft,
            open.then(|| div().w(rem(220.0)).children(popover.clone())),
        )
    }

    /// Full-window click-catcher that dismisses the open rcd popover; rendered at
    /// the workspace root, below the popover card.
    pub(crate) fn rc_popover_backdrop(&self, cx: &mut Context<Self>) -> impl IntoElement {
        deferred(div().absolute().top_0().left_0().size_full().occlude().on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.close_menus();
                cx.notify();
            }),
        ))
        .priority(2)
    }

    /// The daemon status + actions, rendered through [`ContextMenu`].
    pub(crate) fn rc_menu_spec(&self, cx: &mut Context<Self>) -> MenuSpec {
        let health = self.daemon.read(cx).health().clone();
        let (dot, status) = match &health {
            RcHealth::Unknown => (FG_SUBTLE, "Connecting\u{2026}"),
            RcHealth::Up => (SUCCESS, "Connected"),
            RcHealth::Down(..) => (DANGER, "Disconnected"),
            RcHealth::Restarting => (FG_MUTED, "Restarting\u{2026}"),
        };
        let logs = self.app.paths.logs_dir().to_string_lossy().into_owned();
        let current = self.store.get().bwlimit.clone();
        let menu = MenuSpec::new()
            .header(MenuHeader {
                dot: Some(dot),
                title: status.into(),
                subtitle: self.version.clone().into(),
                error: match &health {
                    RcHealth::Down(_, e) => Some(e.clone().into()),
                    _ => None,
                },
            })
            // Restarting already in flight: skip a redundant restart.
            .when(!matches!(health, RcHealth::Restarting), |m| {
                m.item("rc-restart", "Restart rclone", "icons/refresh.svg", |this, _, cx| {
                    this.daemon.update(cx, |d, cx| d.restart(false, cx));
                })
            })
            .item("rc-copy-logs", "Copy logs path", "icons/copy.svg", move |this, _, cx| {
                this.copy_to_clipboard(logs.clone(), cx)
            })
            .separator()
            .label("Bandwidth limit");
        let custom = custom_mib(current.as_deref()).and(current.as_deref()).map(bw_label);
        let menu = BANDWIDTH.into_iter().fold(menu, |menu, (rate, label)| {
            menu.radio(label, label, current.as_deref() == rate, move |this, _, cx| {
                this.set_bwlimit(rate.map(Into::into), cx)
            })
        });
        // Set in Settings; listed here only while it is the active limit.
        match custom {
            Some(label) => menu.radio("bw-custom", label, true, |_, _, _| {}),
            None => menu,
        }
    }

    /// The Tasks cell: the running tasks' ring, count, share and time left, then
    /// failures not yet retried or cleared.
    fn tasks_toggle(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let jobs = self.jobs.read(cx);
        let (running, failed) = (jobs.progress(), jobs.failed_count());
        let share = running.share();
        let on = self.screen == Some(Screen::Tasks);
        let color = if on { FG } else { FG_MUTED };
        status_cell("tasks-toggle")
            .border_l_1()
            .aria_label("Tasks")
            .aria_expanded(on)
            .text_color(rgb(color))
            .when(on, |el| el.bg(rgba(SELECT_MUTED)))
            .tip_keyed("Tasks", ToggleTasks)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_tasks(cx)))
            .map(|el| {
                if running.count == 0 {
                    return el.child(glyph("icons/tasks.svg", 13.0, color)).when(!compact, |el| el.child("Tasks"));
                }
                el.child(progress_ring(share, 14.0))
                    .when(!compact || share.is_none(), |el| el.child(format!("{} running", running.count)))
                    .when_some(share, |el, share| el.child(div().text_color(rgb(FG)).child(percent(share))))
                    .when_some(running.left().filter(|_| !compact), |el, left| {
                        el.child(div().text_color(rgb(FG_SUBTLE)).child(left))
                    })
            })
            .when(failed > 0, |el| {
                let label = if compact { failed.to_string() } else { format!("{failed} failed") };
                el.child(
                    h_flex()
                        .gap(rem(5.0))
                        .text_color(rgb(DANGER))
                        .child(glyph("icons/circle_alert.svg", 13.0, DANGER))
                        .child(label),
                )
            })
    }
}

/// The bar itself. Its text styles reach the popovers opened from it, so what
/// only suits a one-line bar belongs on the cells.
fn bar() -> Div {
    h_flex()
        .w_full()
        .flex_shrink_0()
        // Fixed height so job badges appearing/disappearing can't shift the
        // layout; rem-based so it scales with the UI font.
        .h(rem(STATUS_BAR_H))
        .overflow_hidden()
        .border_t_1()
        .border_color(rgb(BORDER))
        .bg(rgb(INSET))
        .text_xs()
        .text_color(rgb(FG_MUTED))
        .font_features(tabular_nums())
}

/// A cell and the popover opened from it, kept apart so the card doesn't take
/// after the cell.
fn cell_with_popover(cell: Stateful<Div>, corner: Anchor, card: Option<impl IntoElement>) -> Div {
    div().relative().h_full().flex_shrink_0().child(cell).children(card.map(|card| popover_above(corner, card)))
}

/// A flush, full-height status bar button; the caller draws the edge towards the count.
fn status_cell(id: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .whitespace_nowrap()
        .role(gpui::Role::Button)
        .h_full()
        .flex_shrink_0()
        .px(rem(12.0))
        .gap(rem(8.0))
        .border_color(rgb(BORDER))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(OVERLAY)))
}

/// A status-bar popover opening upward from its trigger's `corner` side, kept
/// inside the window. The trigger must be `relative()`; the open-menu backdrop
/// handles dismissal.
fn popover_above(corner: Anchor, card: impl IntoElement) -> impl IntoElement {
    let edge = div().absolute().top_0();
    let edge = if corner == Anchor::BottomRight { edge.right_0() } else { edge.left_0() };
    edge.child(popover_layer(corner, None, card))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "rc request: error sending request for url (http://127.0.0.1:50217/rc/noop)";

    struct Bar;

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let cell = |text: &'static str| {
                let cell = status_cell(text).debug_selector(|| "cell".into()).child(text);
                let card = div().w(px(200.0)).child(div().debug_selector(move || text.into()).child(text));
                cell_with_popover(cell, Anchor::BottomLeft, Some(card))
            };
            div().size_full().flex().items_end().child(bar().child(cell("short")).child(cell(LONG)))
        }
    }

    #[gpui::test]
    fn popover_text_wraps(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Bar);
        cx.run_until_parked();
        let card = cx.debug_bounds("short").unwrap();
        assert_eq!(card.left(), px(8.0), "clear of the window's edge");
        let trigger = cx.debug_bounds("cell").unwrap();
        // gpui rounds the popover to whole pixels.
        assert!((card.bottom() - trigger.top()).abs() < px(1.0), "right above its trigger");
        let height = |cx: &mut gpui::VisualTestContext, id| cx.debug_bounds(id).unwrap().size.height;
        assert!(height(cx, LONG) > height(cx, "short"));
    }
}
