//! Window chrome: title bar, pane resize handles, modal overlay.

use super::*;

impl Workspace {
    pub(crate) fn resize_handle(
        &self,
        id: &'static str,
        target: ResizeTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let edge = px(-RESIZE_HANDLE_W / 2.0);
        let handle = div().id(id).absolute().occlude();
        // Sidebar: its right edge; preview dock: its left edge; Tasks dock: its top edge.
        let handle = match target {
            ResizeTarget::Tasks => handle.left(px(0.0)).top(edge).w_full().h(px(RESIZE_HANDLE_W)).cursor_row_resize(),
            ResizeTarget::Dock => handle.top(px(0.0)).left(edge).w(px(RESIZE_HANDLE_W)).h_full().cursor_col_resize(),
            _ => handle.top(px(0.0)).right(edge).w(px(RESIZE_HANDLE_W)).h_full().cursor_col_resize(),
        };
        deferred(
            handle
                .on_drag(DragResize(target), move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| DragResize(target))
                })
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                    if e.click_count() >= 2 {
                        match target {
                            ResizeTarget::Sidebar => this.sidebar.update(cx, |s, cx| s.reset_width(cx)),
                            ResizeTarget::Dock => this.reset_dock_width(cx),
                            ResizeTarget::Tasks => this.set_tasks_height(px(TASKS_H), cx),
                            // The split divider has its own reset (see `pane_divider`).
                            ResizeTarget::PaneSplit => {}
                        }
                    }
                })),
        )
    }

    fn render_brand(&self, show_name: bool, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("brand-home")
            .gap_1p5()
            .px_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(rgba(OVERLAY)))
            .tip("Home")
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.go_home(window, cx)))
            .child(svg().path("logo.svg").size(rem(15.0)).text_color(rgb(FG)))
            .when(show_name, |el| {
                el.child(div().text_sm().font_weight(gpui::FontWeight::BOLD).text_color(rgb(FG)).child("rspace"))
            })
    }

    pub(crate) fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lead = if window.is_fullscreen() { 12.0 } else { TITLE_BAR_LEAD };
        let palette_key = if cfg!(target_os = "macos") { "\u{2318}K" } else { "Ctrl K" };
        // Equal-width sides keep the search field centred on the window.
        let density = Density::of(window);
        let (side, search_w) = match density {
            Density::Wide => (200.0, 420.0),
            Density::Default => (170.0, 320.0),
            Density::Compact => (120.0, 240.0),
            Density::Min => (0.0, 0.0),
        };
        let side = rem(side);
        let icon_only = density == Density::Min;
        h_flex()
            // Floor matches the macOS traffic-light strip; grows with content when zoomed.
            .min_h(px(TITLE_BAR_H))
            .py_1()
            .flex_shrink_0()
            .w_full()
            .pl(px(lead))
            .pr_2()
            .bg(rgb(INSET))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                h_flex()
                    .when(!icon_only, |el| el.w(side))
                    .flex_shrink_0()
                    .child(self.render_brand(density >= Density::Default, cx)),
            )
            .child(h_flex().flex_1().min_w(px(0.0)).justify_center().when(!icon_only, |el| {
                el.child(
                    h_flex()
                        .id("title-search")
                        .w_full()
                        .max_w(rem(search_w))
                        .h(rem(24.0))
                        .pl(rem(8.0))
                        .pr(rem(6.0))
                        .gap(rem(8.0))
                        .rounded_md()
                        // A quiet launcher, not a field: no border, unlike real inputs.
                        .bg(rgba(OVERLAY))
                        .hover(|s| s.bg(rgba(SELECT)))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(rgb(FG_SUBTLE))
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.toggle_palette(&TogglePalette, window, cx)
                        }))
                        .child(
                            svg().path("icons/search.svg").size(rem(13.0)).flex_shrink_0().text_color(rgb(FG_SUBTLE)),
                        )
                        .child(div().flex_1().min_w(px(0.0)).truncate().child("Search files, remotes and commands"))
                        .child(key_binding(palette_key)),
                )
            }))
            .child(
                h_flex()
                    .when(!icon_only, |el| el.w(side))
                    .flex_shrink_0()
                    .justify_end()
                    .gap_1()
                    .when(icon_only, |el| {
                        el.child(
                            icon_button("search-button", "icons/search.svg", "Search")
                                .tip(format!("Search ({palette_key})"))
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.toggle_palette(&TogglePalette, window, cx)
                                })),
                        )
                    })
                    .child(
                        icon_button("keybindings-button", "icons/keyboard.svg", "Keyboard shortcuts")
                            .tip("Keyboard shortcuts")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_keybindings(cx))),
                    )
                    .child(
                        icon_button("settings-button", "icons/settings.svg", "Settings")
                            .tip("Settings")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_settings(cx))),
                    ),
            )
    }

    /// Dim backdrop holding a centered card; clicking outside dismisses. Always
    /// in the deferred overlay layer: inline, other deferred chrome (resize
    /// handles, column dividers) would paint over it.
    pub(crate) fn modal_overlay(
        &self,
        align_top: bool,
        dismiss: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        card: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // Backdrop: occludes (blocks mouse to the content behind) and dismisses on
        // an outside click. The card is a direct child so its sizing resolves
        // against the full-size overlay; it guards inside-clicks via `modal_surface`.
        let overlay = div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .flex()
            .justify_center()
            // Pickers anchor near the top (Zed-style); dialogs center vertically.
            .map(|el| if align_top { el.items_start().pt(px(80.0)) } else { el.items_center() })
            .bg(rgba(SCRIM))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| dismiss(this, cx)))
            .child(card);
        deferred(overlay).priority(3).into_any_element()
    }
}
