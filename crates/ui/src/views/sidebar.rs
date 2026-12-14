//! Sidebar chrome: the fixed-width, resizable column that hosts the [`Sidebar`]
//! pane entity. The remote list itself lives in the sidebar view.

use super::*;

impl Workspace {
    pub(crate) fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .relative()
            .w(self.sidebar_shown_width(window, cx))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(rgb(INSET))
            .border_r_1()
            .border_color(rgb(BORDER))
            .when(!self.sidebar_rail(window), |el| {
                el.child(self.resize_handle("sidebar-resize", ResizeTarget::Sidebar, cx))
            })
            .child(self.sidebar.clone())
    }
}
