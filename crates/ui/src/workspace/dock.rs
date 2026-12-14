//! The two docks, independent of each other: the right dock holds the preview
//! (resizable width), the bottom dock under the panes holds Tasks (resizable
//! height). Each panel's state lives in its own entity; this owns visibility,
//! size and chrome.

use super::*;

impl Workspace {
    /// Show or hide the preview dock. Binds the preview to the active tab when it
    /// appears. Session state: it always starts closed.
    pub(crate) fn show_preview(&mut self, open: bool, cx: &mut Context<Self>) {
        self.dock.open = open;
        if open {
            let explorer = self.explorer();
            self.preview.update(cx, |p, cx| p.set_explorer(explorer, cx));
        }
        cx.notify();
    }

    /// Re-point the preview at the focused tab's explorer; no-op unless the preview
    /// is showing. gpui observation is per-entity, so the subscription must be
    /// re-pointed when the focused explorer changes — called only from
    /// `focused_group_changed`, never ad hoc, so it can't be forgotten.
    pub(crate) fn retarget_preview(&mut self, cx: &mut Context<Self>) {
        if self.dock.open {
            let explorer = self.explorer();
            self.preview.update(cx, |p, cx| p.set_explorer(explorer, cx));
        }
    }

    pub(crate) fn set_dock_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.dock.size != width {
            self.dock.size = width;
            cx.notify();
        }
    }

    pub(crate) fn reset_dock_width(&mut self, cx: &mut Context<Self>) {
        self.set_dock_width(px(PREVIEW_W), cx);
    }

    pub(crate) fn show_tasks(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.tasks_dock.open != open {
            self.tasks_dock.open = open;
            cx.notify();
        }
    }

    pub(crate) fn set_tasks_height(&mut self, height: Pixels, cx: &mut Context<Self>) {
        if self.tasks_dock.size != height {
            self.tasks_dock.size = height;
            cx.notify();
        }
    }

    /// The preview dock, if open: width, resize edge, header, body.
    pub(crate) fn render_dock(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.dock.open.then(|| {
            v_flex()
                .relative()
                .w(self.dock.size)
                .min_h(px(0.0))
                .flex_shrink_0()
                .overflow_hidden()
                .bg(rgb(INSET))
                .border_l_1()
                .border_color(rgb(BORDER))
                .child(self.resize_handle("dock-resize", ResizeTarget::Dock, cx))
                .child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .h(px(PANE_HEADER_H))
                        .justify_between()
                        .items_center()
                        .pl_3()
                        .pr_1()
                        .border_b_1()
                        .border_color(rgb(BORDER))
                        .child(div().text_xs().text_color(rgb(FG_MUTED)).child("Preview"))
                        .child(
                            icon_button("dock-close", "icons/x.svg", "Close")
                                .tip("Close")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show_preview(false, cx))),
                        ),
                )
                // A flex-column body so the preview's `flex_1` content gets vertical space.
                .child(v_flex().flex_1().min_h(px(0.0)).overflow_hidden().child(self.preview()))
        })
    }

    /// The Tasks dock under the panes, if open. The panel draws its own header.
    pub(crate) fn render_tasks_dock(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        self.tasks_dock.open.then(|| {
            v_flex()
                .relative()
                .w_full()
                .h(self.tasks_dock.size)
                .flex_shrink_0()
                .bg(rgb(INSET))
                .border_t_1()
                .border_color(rgb(BORDER))
                .child(self.resize_handle("tasks-resize", ResizeTarget::Tasks, cx))
                .child(self.tasks.clone())
        })
    }
}
