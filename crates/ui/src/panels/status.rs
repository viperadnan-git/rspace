//! The bottom status bar: daemon status button + popover, open-remote info,
//! job counts. The daemon health/logic lives in the `DaemonStatus` entity; this
//! renders it with the shared popover/menu helpers (consistent with the menus).

use gpui::{Anchor, anchored};

use super::*;

impl Workspace {
    pub(crate) fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let density = Density::of(window);
        // Small windows and splits drop the labels, keeping icons and numbers.
        let compact = density <= Density::Compact || self.pane_is_narrow(window);
        let info = if self.open_remote(cx).is_some() {
            let exp = self.explorer();
            let exp = exp.read(cx);
            let total = exp.entries().len();
            match exp.selection_len() {
                0 => format!("{total} items"),
                n => {
                    let bytes = exp.selected_bytes();
                    let count = match density {
                        Density::Min | Density::Compact => format!("{n} selected"),
                        _ => format!("{n} of {total} selected"),
                    };
                    if bytes > 0 && density > Density::Min {
                        format!("{count} \u{00b7} {}", human_size(bytes))
                    } else {
                        count
                    }
                }
            }
        } else {
            format!("{} remotes", self.remotes.len())
        };
        h_flex()
            .w_full()
            .flex_shrink_0()
            // Fixed height so job badges appearing/disappearing can't shift the
            // layout; rem-based so it scales with the UI font.
            .h(rem(STATUS_BAR_H))
            .overflow_hidden()
            .justify_between()
            .items_center()
            .gap(rem(8.0))
            .px(rem(6.0))
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(INSET))
            .text_xs()
            .text_color(rgb(FG_MUTED))
            .whitespace_nowrap()
            .child(self.rc_status(compact, cx))
            .child(
                h_flex()
                    .min_w(px(0.0))
                    .gap(rem(8.0))
                    .items_center()
                    .child(div().min_w(px(0.0)).truncate().font_features(tabular_nums()).child(info))
                    .when(self.is_split(), |el| el.child(self.sync_status(cx)))
                    .child(self.tasks_toggle(compact, cx)),
            )
    }

    /// Status-bar sync button (only while split): opens the compare/sync popover
    /// anchored above it. Mirrors the daemon status button.
    fn sync_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.sync_popover_open();
        div()
            .relative()
            .child(
                h_flex()
                    .id("sync-status")
                    .role(gpui::Role::Button)
                    .aria_label("Sync")
                    .aria_expanded(open)
                    .h(rem(22.0))
                    .px(rem(6.0))
                    .gap(rem(6.0))
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(rgb(FG))
                    .bg(rgba(OVERLAY))
                    .hover(|s| s.bg(rgba(SELECT_MUTED)))
                    .child(svg().path("icons/git_compare.svg").size(rem(13.0)).flex_shrink_0().text_color(rgb(FG)))
                    .child("Sync")
                    .when_some(self.compare_counts(), |el, (differ, src_only, dst_only, _)| {
                        let n = differ + src_only + dst_only;
                        el.child(div().font_features(tabular_nums()).text_color(rgb(FG_MUTED)).child(if n == 0 {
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
            )
            .when(open, |el| {
                el.child(popover_above(
                    Anchor::BottomRight,
                    self.popover_surface("sync-popover", vec![self.sync_pane.clone().into_any_element()])
                        .w(rem(360.0))
                        .rounded_sm(),
                ))
            })
    }

    /// Status-bar daemon button: an icon whose color tracks health (red on
    /// error), opening the rcd popover anchored to this button. The tooltip is
    /// suppressed while the popover is open, like Zed's status-bar buttons.
    fn rc_status(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let popover = self.rc_popover();
        let open = popover.is_some();
        let health = self.daemon.read(cx).health().clone();
        let (color, tip): (u32, SharedString) = match &health {
            RcHealth::Up => (FG_MUTED, "rclone rc daemon connected".into()),
            RcHealth::Down(e) => (DANGER, format!("rclone rc daemon unreachable: {e}").into()),
            RcHealth::Restarting => (FG_MUTED, "Restarting rclone daemon…".into()),
            RcHealth::Unknown => (FG_SUBTLE, "Checking rclone daemon…".into()),
        };
        let dot_color = match &health {
            RcHealth::Up => SUCCESS,
            RcHealth::Down(_) => DANGER,
            _ => color,
        };
        let icon: AnyElement = if matches!(health, RcHealth::Restarting) {
            spinner("rc-spin", px(12.0), FG_MUTED).into_any_element()
        } else {
            status_dot(dot_color).size(rem(7.0)).into_any_element()
        };
        div()
            .relative()
            .child(
                h_flex()
                    .id("rc-status")
                    .role(gpui::Role::Button)
                    .aria_label(tip.clone())
                    .aria_expanded(open)
                    .h(rem(22.0))
                    .px(rem(6.0))
                    .items_center()
                    .rounded_md()
                    .cursor_pointer()
                    .when(open, |el| el.bg(rgba(OVERLAY)))
                    .hover(|s| s.bg(rgba(OVERLAY)))
                    .gap(rem(8.0))
                    .child(icon)
                    // `version` already reads "rclone vX.Y", so no prefix.
                    .when(!self.version.is_empty() && !compact, |el| el.child(self.version.clone()))
                    // A limit slows every transfer; keep it visible while on.
                    .when_some(self.store.get().bwlimit.clone(), |el, rate| {
                        el.child(div().text_xs().text_color(rgb(ACCENT_TEXT)).child(bw_label(&rate)))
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
            )
            .when(open, |el| el.child(popover_above(Anchor::BottomLeft, div().w(rem(220.0)).children(popover.clone()))))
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
            RcHealth::Down(_) => (DANGER, "Disconnected"),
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
                    RcHealth::Down(e) => Some(e.clone().into()),
                    _ => None,
                },
            })
            .item("rc-reconnect", "Reconnect", "icons/activity.svg", |this, _, cx| {
                this.daemon.update(cx, |d, cx| d.reconnect(cx));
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

    fn tasks_toggle(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        // Running work as one meter and percentage; failures as a red count. The
        // full breakdown lives in the Tasks panel.
        let jobs = self.jobs.read(cx);
        let running = jobs.running_count();
        let failed = jobs.items().iter().filter(|j| j.failed()).count();
        let share = jobs.progress();
        // A dock toggle like Zed's bottom panel buttons: highlighted while it shows.
        let on = self.tasks_dock.open;
        let color = if on { FG } else { FG_MUTED };
        h_flex()
            .id("tasks-toggle")
            .role(gpui::Role::Button)
            .aria_label("Tasks")
            .aria_toggled(on.into())
            .h(rem(22.0))
            .px(rem(6.0))
            .gap(rem(6.0))
            .rounded_md()
            .cursor_pointer()
            .text_color(rgb(color))
            .when(on, |el| el.bg(rgba(SELECT_MUTED)))
            .hover(|s| s.bg(rgba(OVERLAY)))
            .tip_keyed("Tasks", ToggleTasks)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_tasks(!this.tasks_dock.open, cx)))
            .child(svg().path("icons/tasks.svg").size(rem(13.0)).flex_shrink_0().text_color(rgb(color)))
            .when(!compact, |el| el.child("Tasks"))
            .when(running > 0, |el| {
                let share = share.unwrap_or(0.0);
                el.child(
                    div()
                        .w(rem(40.0))
                        .h(rem(4.0))
                        .flex_shrink_0()
                        .rounded(rem(2.0))
                        .overflow_hidden()
                        .bg(rgb(SEPARATOR))
                        .child(div().h_full().w(relative(share)).bg(rgb(ACCENT_TEXT))),
                )
                .child(
                    div()
                        .font_features(tabular_nums())
                        .text_color(rgb(FG))
                        .child(format!("{}%", (share * 100.0).round() as u32)),
                )
            })
            .when(failed > 0, |el| el.child(notification_badge(failed, DANGER, DANGER_SOFT)))
    }
}

/// A status-bar popover opening upward from its trigger's `corner` side, kept
/// inside the window. The trigger must be `relative()`; the open-menu backdrop
/// handles dismissal.
fn popover_above(corner: Anchor, card: impl IntoElement) -> impl IntoElement {
    let edge = div().absolute().top_0();
    let edge = if corner == Anchor::BottomRight { edge.right_0() } else { edge.left_0() };
    edge.child(
        deferred(anchored().anchor(corner).snap_to_window_with_margin(px(8.0)).child(div().pb_1().child(card)))
            .priority(3),
    )
}
