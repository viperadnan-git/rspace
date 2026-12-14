//! `Render` for the text field (box chrome, caret line, clear button).

use super::*;
use crate::widgets::{icon_button, rem};

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        // Same height as a medium `Button`, so a field and its button line up.
        let (_, height, gap, text, glyph) = ControlSize::Medium.metrics();
        // A bare field sits in a row that sets the size (palette, rename): body text.
        let text = if self.bare { rem(14.0) } else { text };
        let line_h = text + rem(5.0);
        let pad_x = rem(8.0);
        let errored = self.error.is_some() && !self.bare;
        // Quiet tint, no outline at rest (like the title-bar search); focus and
        // error add a 1px edge. The border is always there, so nothing shifts.
        let (fill, border): (u32, gpui::Hsla) = if errored {
            (DANGER_SOFT, rgba(DANGER_BORDER).into())
        } else if focused {
            (OVERLAY, rgb(ACCENT_TEXT).into())
        } else {
            (OVERLAY, gpui::transparent_black())
        };
        let show_clear = self.clearable && !self.bare && focused && !self.content.is_empty();
        let show_eye = self.masked && !self.bare;
        let role = if self.masked { gpui::Role::PasswordInput } else { gpui::Role::TextInput };
        div()
            .id("text-input")
            .role(role)
            .aria_placeholder(self.placeholder.clone())
            .when(!self.hides_text(), |el| el.aria_value(self.content.clone()))
            .track_focus(&self.focus_handle)
            .key_context("TextInput")
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_to_home))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_back))
            .on_action(cx.listener(Self::delete_word_forward))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::delete_to_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, w, cx| this.on_mouse_down(ev, w, cx)),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, w, cx| this.on_mouse_move(ev, w, cx)))
            // A tab stop, so forms get keyboard navigation automatically.
            .tab_index(0)
            .tab_stop(true)
            .flex()
            .flex_row()
            .items_center()
            .gap(gap)
            .w_full()
            .text_size(text)
            .line_height(line_h)
            .cursor_text()
            // Box chrome, unless embedded inline (e.g. a list row supplies its own).
            // A min-height keeps the field a stable, vertically-centred box (Zed
            // uses `min_h_8`), independent of the line metrics.
            .when(!self.bare, |el| {
                el.h(height)
                    .pl(pad_x)
                    .pr(if show_eye { rem(3.0) } else { pad_x })
                    .rounded_md()
                    .bg(rgba(fill))
                    .border_1()
                    .border_color(border)
                    .when(!focused && !errored, |el| el.hover(|s| s.bg(rgba(SELECT))))
            })
            .when_some(self.icon.filter(|_| !self.bare), |el, icon| {
                el.child(svg().path(icon).size(glyph).flex_shrink_0().text_color(rgb(FG_SUBTLE)))
            })
            // Clip the single line so long text scrolls within the field rather
            // than overflowing it; the clear button sits outside the clip.
            .child(div().flex_1().min_w(px(0.0)).overflow_hidden().child(TextElement { input: cx.entity() }))
            .when(show_clear, |el| {
                el.child(
                    div()
                        .id("ti-clear")
                        .flex_none()
                        .size(rem(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(rgba(SELECT))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(OVERLAY)))
                        // Don't let the clear click also reposition the caret.
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.clear(window, cx)))
                        .child(svg().path("icons/x.svg").size(rem(10.0)).text_color(rgb(FG_MUTED))),
                )
            })
            .when(show_eye, |el| {
                let (icon, label) =
                    if self.revealed { ("icons/eye_off.svg", "Hide") } else { ("icons/eye.svg", "Show") };
                el.child(
                    icon_button("ti-reveal", icon, label)
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.revealed = !this.revealed;
                            cx.notify();
                        })),
                )
            })
    }
}
