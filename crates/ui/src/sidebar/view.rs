//! Rendering for the [`Sidebar`]: pinned and other remotes, then what's mounted.

use super::*;

impl Sidebar {
    /// `flags` = (pinned, mounted, selected, focused) — packed to keep the arg
    /// count in check. `rail`: the icon-only row of a narrow window.
    fn remote_row(
        &self,
        ix: usize,
        remote: RemoteInfo,
        flags: (bool, bool, bool, bool),
        slots: (RemoteSlot, RemoteSlot),
        rail: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (pinned, mounted, selected, focused) = flags;
        let menu_name = remote.name.clone();
        let icon = svg().path(remote_icon(&remote.kind)).size(rem(15.0)).flex_shrink_0().text_color(rgb(FG_MUTED));
        let row = if rail {
            h_flex()
                .id(("rail-remote", ix))
                .relative()
                .flex_shrink_0()
                .w(rem(32.0))
                .h(rem(30.0))
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |el| el.bg(rgba(SELECT)))
                .when(!selected, |el| el.hover(|s| s.bg(rgba(OVERLAY))))
                .child(icon)
                .when(mounted, |el| {
                    // Ringed in the sidebar colour so it reads against the icon.
                    el.child(
                        div()
                            .absolute()
                            .right(px(3.0))
                            .bottom(px(3.0))
                            .size(px(10.0))
                            .rounded_full()
                            .border_2()
                            .border_color(rgb(INSET))
                            .bg(rgb(SUCCESS)),
                    )
                })
        } else {
            nav_item(ix, remote.name.clone(), selected, focused)
                .h(rem(26.0))
                .py(px(0.0))
                .child(icon)
                .child(div().flex_grow(1.0).min_w(px(0.0)).truncate().text_color(rgb(FG)).child(remote.name.clone()))
                .when(is_wrapper(&remote.kind), |r| {
                    r.child(div().flex_shrink_0().text_xs().text_color(rgb(FG_SUBTLE)).child(remote.kind.clone()))
                })
                .when(mounted, |r| r.child(status_dot(SUCCESS).id("dot").tip("Mounted")))
        };
        let tip = format!("{} · {}", remote.name, remote.kind);
        // The rail shows no names, so its tooltips come without the hover delay.
        let row = if rail { row.tip_now(tip) } else { row.tip(tip) };
        let row = row
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                // Secondary-click (Cmd/Ctrl) opens the remote in a new tab. Deferred
                // so it runs after this Sidebar update completes — opening a remote
                // calls back into the sidebar, which would otherwise re-enter it.
                if ev.modifiers().secondary(cx) {
                    let weak = this.workspace.clone();
                    window.defer(cx, move |window, cx| {
                        weak.update(cx, |ws, cx| ws.open_remote_ix_in_new_tab(ix, window, cx)).ok();
                    });
                } else {
                    this.focus_explorer(window, cx);
                    cx.emit(SidebarEvent::Open(ix));
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                    cx.emit(SidebarEvent::Menu(menu_name.clone(), ev.position));
                }),
            );

        // Entries and Finder files dropped on a remote land in its root; a drag
        // dwelling on it opens it (spring-loaded).
        let dst = remote.name.clone();
        let row = row
            .on_folder_hover(
                dst.clone(),
                String::new(),
                cx.listener(move |this, over: &bool, _, cx| {
                    if *over {
                        this.spring_hover(ix, cx);
                    } else if this.spring.is_pending(&ix) {
                        this.spring_clear();
                    }
                }),
            )
            .folder_drop(
                dst,
                String::new(),
                SELECT_MUTED,
                cx.listener(|this, drop: &FolderDrop, _, cx| {
                    this.spring_clear();
                    cx.emit(SidebarEvent::Drop(drop.clone()));
                }),
            );

        // Remotes drag to reorder pins, pin (into the pinned run) or unpin (out
        // of it). While dragging, each row's halves are drop zones whose edge
        // line marks where it lands.
        let name = remote.name.clone();
        let (above, below) = slots;
        row.relative()
            .on_drag(DraggedRemote { name, pinned }, |d, offset, _, app| {
                let name = d.name.clone();
                app.new(move |_| DragLabel::new(name, offset))
            })
            .when(cx.has_active_drag(), |row| {
                row.child(self.slot_zone(("slot-above", ix), above, false, cx)).child(self.slot_zone(
                    ("slot-below", ix),
                    below,
                    true,
                    cx,
                ))
            })
    }

    /// Half of a row (the lower one if `below`) taking a dragged remote into `slot`.
    fn slot_zone(
        &self,
        id: (&'static str, usize),
        slot: RemoteSlot,
        below: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let shown = slot.clone();
        div()
            .id(id)
            .absolute()
            .left_0()
            .right_0()
            .h(relative(0.5))
            .map(|z| if below { z.bottom_0() } else { z.top_0() })
            .drag_over::<DraggedRemote>(move |s, d: &DraggedRemote, _, _| {
                if !shown.takes(d) {
                    return s;
                }
                let s = s.border_color(rgb(ACCENT_TEXT));
                if below { s.border_b_2() } else { s.border_t_2() }
            })
            .on_drop(cx.listener(move |_, d: &DraggedRemote, _, cx| {
                if slot.takes(d) {
                    cx.emit(SidebarEvent::Place { name: d.name.clone(), slot: slot.clone() });
                }
            }))
    }
}

/// Backends layered on another remote; they share a generic icon, so the row
/// names the kind.
fn is_wrapper(kind: &str) -> bool {
    matches!(kind, "crypt" | "alias" | "union" | "combine" | "chunker" | "hasher" | "compress" | "cache")
}

fn section_label(text: &'static str) -> impl IntoElement {
    div().text_xs().text_color(rgb(FG_SUBTLE)).child(text)
}

impl Sidebar {
    /// Mounted remotes, plus those mounting or failed, with where they appear
    /// on disk or what they're doing. A click opens the folder.
    fn mounted_section(&self, rows: Vec<(String, Option<MountStatus>)>, cx: &mut Context<Self>) -> Div {
        let unmount_all = icon_button("unmount-all", "icons/eject.svg", "Unmount all").on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.workspace.update(cx, |ws, cx| ws.unmount_all(cx)).ok();
            },
        ));
        let any_mounted = rows.iter().any(|(_, s)| !matches!(s, Some(MountStatus::Failed(_))));
        v_flex()
            .flex_shrink_0()
            .px(rem(6.0))
            .py(rem(6.0))
            .border_t_1()
            .border_color(rgb(SEPARATOR))
            .child(
                h_flex()
                    .h(rem(22.0))
                    .pl(rem(6.0))
                    .pb(rem(2.0))
                    .justify_between()
                    .child(section_label("Mounted"))
                    .when(any_mounted, |el| el.child(unmount_all)),
            )
            .children(rows.into_iter().map(|(name, status)| self.mount_row(name, status, cx)).collect::<Vec<_>>())
    }

    fn mount_row(&self, name: String, status: Option<MountStatus>, cx: &mut Context<Self>) -> Stateful<Div> {
        let group = SharedString::from(format!("mount-{name}"));
        let busy = matches!(status, Some(MountStatus::Mounting | MountStatus::Unmounting));
        let failed = matches!(status, Some(MountStatus::Failed(_)));
        let reason = match &status {
            Some(MountStatus::Failed(why)) => Some(why.clone()),
            _ => None,
        };
        let (line, color): (String, u32) = match &status {
            None => (crate::mount_options::mount_path(&name), FG_SUBTLE),
            Some(MountStatus::Mounting) => ("Mounting\u{2026}".into(), FG_SUBTLE),
            Some(MountStatus::Unmounting) => ("Unmounting\u{2026}".into(), FG_SUBTLE),
            Some(MountStatus::Uploading(n)) => (format!("Uploading {}", plural(*n, "file")), ACCENT_TEXT),
            Some(MountStatus::Failed(_)) => ("Couldn\u{2019}t mount".into(), DANGER),
        };
        let marker = if busy {
            spinner(SharedString::from(format!("mount-spin-{name}")), px(10.0), FG_MUTED).into_any_element()
        } else {
            status_dot(if failed { DANGER } else { SUCCESS }).mt(rem(2.0)).into_any_element()
        };
        let action = if failed {
            let (retry, dismiss) = (name.clone(), name.clone());
            h_flex()
                .child(
                    icon_button(SharedString::from(format!("retry-{name}")), "icons/rotate_ccw.svg", "Retry").on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let remote = retry.clone();
                            this.workspace.update(cx, |ws, cx| ws.set_mount(remote, true, cx)).ok();
                        }),
                    ),
                )
                .child(icon_button(SharedString::from(format!("dismiss-{name}")), "icons/x.svg", "Dismiss").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.workspace.update(cx, |ws, cx| ws.dismiss_mount_failure(&dismiss, cx)).ok();
                    }),
                ))
                .into_any_element()
        } else if busy {
            div().into_any_element()
        } else {
            let eject = name.clone();
            div()
                .invisible()
                .group_hover(group.clone(), |s| s.visible())
                .child(icon_button(SharedString::from(format!("eject-{name}")), "icons/eject.svg", "Unmount").on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let remote = eject.clone();
                        this.workspace.update(cx, |ws, cx| ws.set_mount(remote, false, cx)).ok();
                    }),
                ))
                .into_any_element()
        };
        let (open, menu) = (name.clone(), name.clone());
        h_flex()
            .id(SharedString::from(format!("mounted-{name}")))
            .group(group)
            .gap(rem(8.0))
            .pl(rem(6.0))
            .pr(rem(2.0))
            .py(rem(3.0))
            .rounded_md()
            .hover(|s| s.bg(rgba(OVERLAY)))
            .when(!failed && !busy, |el| {
                el.cursor_pointer().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.workspace.update(cx, |ws, cx| ws.reveal_mount(&open, cx)).ok();
                }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                    cx.emit(SidebarEvent::MountMenu(menu.clone(), ev.position));
                }),
            )
            .child(h_flex().w(rem(10.0)).flex_shrink_0().justify_center().child(marker))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_xs()
                    .child(div().truncate().text_color(rgb(FG)).child(name.clone()))
                    .child(
                        div()
                            .id(SharedString::from(format!("mount-line-{name}")))
                            .truncate()
                            .text_color(rgb(color))
                            .child(line)
                            .when_some(reason, |el, why| el.tip(why)),
                    ),
            )
            .child(action)
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (ordered, pinned_count, open, mounted, rail, mount_rows) = self
            .workspace
            .upgrade()
            .map(|ws| {
                let ws = ws.read(cx);
                (
                    ws.ordered_remotes(),
                    ws.pinned_count(),
                    ws.has_open_remote(cx),
                    ws.mounted_set(),
                    ws.sidebar_rail(window),
                    ws.mount_rows(),
                )
            })
            .unwrap_or_default();
        let count = ordered.len();
        let focused = self.focus.is_focused(window);
        let rows: Vec<AnyElement> = ordered
            .iter()
            .enumerate()
            .map(|(ix, remote)| {
                // Marks the open remote; with none open, still the keyboard cursor while focused.
                let selected = (open || focused) && ix == self.remote_sel;
                let flags = (ix < pinned_count, mounted.contains(&remote.name), selected, focused);
                // Where a remote dropped on this row's upper/lower half lands.
                let slots = if ix < pinned_count {
                    let next = ordered.get(ix + 1).filter(|_| ix + 1 < pinned_count);
                    (
                        RemoteSlot::PinBefore(remote.name.clone()),
                        next.map_or(RemoteSlot::PinLast, |r| RemoteSlot::PinBefore(r.name.clone())),
                    )
                } else {
                    (RemoteSlot::Unpin, RemoteSlot::Unpin)
                };
                let row = self.remote_row(ix, remote.clone(), flags, slots, rail, cx);
                if rail && pinned_count > 0 && ix == pinned_count {
                    v_flex()
                        .items_center()
                        .child(div().w(rem(28.0)).h(px(1.0)).my(rem(4.0)).bg(rgb(SEPARATOR)))
                        .child(row)
                        .into_any_element()
                } else if pinned_count > 0 && ix == pinned_count {
                    v_flex()
                        .child(
                            h_flex().h(rem(30.0)).items_end().pl(rem(8.0)).pb(rem(6.0)).child(section_label("Remotes")),
                        )
                        .child(row)
                        .into_any_element()
                } else {
                    row.into_any_element()
                }
            })
            .collect();
        let add = icon_button("add-remote", "icons/plus.svg", "Add remote")
            .when(rail, |b| b.tooltip_show_delay(std::time::Duration::ZERO))
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SidebarEvent::Add)));
        let base = v_flex()
            .key_context("Sidebar")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::open))
            .size_full();
        if rail {
            return base
                .items_center()
                .pt(rem(6.0))
                .child(
                    v_flex()
                        .id("remotes")
                        .flex_1()
                        .min_h(px(0.0))
                        .items_center()
                        .gap(px(2.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.remote_scroll)
                        .children(rows),
                )
                .child(div().flex_shrink_0().py(rem(8.0)).child(add))
                .into_any_element();
        }
        base.child(
            h_flex()
                .w_full()
                .flex_shrink_0()
                .h(px(PANE_HEADER_H))
                .pl_3()
                .pr(rem(6.0))
                .justify_between()
                .items_center()
                .child(section_label(if pinned_count > 0 { "Pinned" } else { "Remotes" }))
                .child(add),
        )
        .map(|el| {
            if count == 0 {
                el.child(
                    div()
                        .mx(rem(8.0))
                        .my(rem(4.0))
                        .p(rem(12.0))
                        .rounded(rem(8.0))
                        .border_1()
                        .border_dashed()
                        .border_color(rgb(BORDER_STRONG))
                        .text_xs()
                        .text_color(rgb(FG_MUTED))
                        .child("No remotes yet. Each storage account you add shows up here."),
                )
                .child(div().flex_1())
            } else {
                el.child(
                    v_flex()
                        .id("remotes")
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .track_scroll(&self.remote_scroll)
                        .px(rem(6.0))
                        .gap(px(1.0))
                        .children(rows),
                )
            }
        })
        .when(!mount_rows.is_empty(), |el| el.child(self.mounted_section(mount_rows, cx)))
        .into_any_element()
    }
}
