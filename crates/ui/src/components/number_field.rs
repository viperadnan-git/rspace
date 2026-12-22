//! A compact numeric stepper: `[−] value [+]` with a typeable value, clamped to
//! a range. Emits [`NumberFieldEvent::Changed`]; the owner applies it.

use gpui::{ClickEvent, Entity, EventEmitter, FocusHandle, Focusable};

use super::*;

actions!(number_field, [NumberCommit]);
use crate::text_input::TextInput;

pub(crate) enum NumberFieldEvent {
    Changed(u64),
}

pub(crate) struct NumberField {
    focus_handle: FocusHandle,
    input: Entity<TextInput>,
    value: u64,
    min: u64,
    max: u64,
    step: u64,
    /// Shown inside the field after the value, e.g. "px".
    unit: &'static str,
}

impl EventEmitter<NumberFieldEvent> for NumberField {}

impl Focusable for NumberField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl NumberField {
    pub(crate) fn new(value: u64, min: u64, max: u64, step: u64, unit: &'static str, cx: &mut Context<Self>) -> Self {
        let value = value.clamp(min, max);
        let input = cx.new(|cx| TextInput::new(cx, "").bare().centered());
        input.update(cx, |i, cx| i.set_text(value.to_string(), cx));
        Self { focus_handle: cx.focus_handle(), input, value, min, max, step, unit }
    }

    pub(crate) fn value(&self) -> u64 {
        self.value
    }

    /// The current typed value (falls back to the last committed value), clamped.
    pub(crate) fn typed(&self, cx: &App) -> u64 {
        self.input.read(cx).text().trim().parse::<u64>().unwrap_or(self.value).clamp(self.min, self.max)
    }

    fn set(&mut self, value: u64, cx: &mut Context<Self>) {
        let value = value.clamp(self.min, self.max);
        self.value = value;
        self.input.update(cx, |i, cx| i.set_text(value.to_string(), cx));
        cx.emit(NumberFieldEvent::Changed(value));
        cx.notify();
    }

    /// Set the displayed value without emitting — to mirror external state
    /// (e.g. a value also changed by a keybinding) into the field on open.
    pub(crate) fn set_value(&mut self, value: u64, cx: &mut Context<Self>) {
        let value = value.clamp(self.min, self.max);
        self.value = value;
        self.input.update(cx, |i, cx| i.set_text(value.to_string(), cx));
        cx.notify();
    }

    /// Focus the value, selected so that typing replaces it.
    pub(crate) fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.edit(window, cx));
    }

    pub(crate) fn step_by(&mut self, delta: i64, cx: &mut Context<Self>) {
        let next = (self.typed(cx) as i64 + delta).clamp(self.min as i64, self.max as i64) as u64;
        self.set(next, cx);
    }

    pub(crate) fn commit(&mut self, _: &NumberCommit, _: &mut Window, cx: &mut Context<Self>) {
        let value = self.typed(cx);
        self.set(value, cx);
    }

    fn stepper(&self, id: &'static str, glyph: &'static str, delta: i64, cx: &mut Context<Self>) -> Stateful<Div> {
        h_flex()
            .id(id)
            .w(rem(26.0))
            .h_full()
            .justify_center()
            .items_center()
            .cursor_pointer()
            .text_size(rem(15.0))
            .text_color(rgb(FG_MUTED))
            .hover(|s| s.text_color(rgb(FG)).bg(rgba(OVERLAY)))
            .active(|s| s.bg(rgba(SELECT_HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.step_by(delta, cx)))
            .child(glyph)
    }
}

impl Render for NumberField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        h_flex()
            .key_context("NumberField")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::commit))
            .flex_shrink_0()
            .h(rem(28.0))
            .items_center()
            // Same chrome as `TextInput`: quiet tint, 1px accent edge on focus.
            .rounded_md()
            .bg(rgba(OVERLAY))
            .border_1()
            .border_color(if focused { rgb(ACCENT_TEXT).into() } else { gpui::transparent_black() })
            .when(!focused, |el| el.hover(|s| s.bg(rgba(SELECT))))
            .overflow_hidden()
            .text_size(rem(13.0))
            .child(self.stepper("num-dec", "\u{2212}", -(self.step as i64), cx))
            .child(
                h_flex()
                    .flex_grow(1.0)
                    .h_full()
                    .px(rem(6.0))
                    .gap(rem(3.0))
                    .justify_center()
                    .items_center()
                    // Wide enough for the largest allowed value, so typing never scrolls it.
                    .child(div().w(rem(8.0 * self.max.to_string().len() as f32 + 8.0)).child(self.input.clone()))
                    .child(div().text_xs().text_color(rgb(FG_MUTED)).child(self.unit)),
            )
            .child(self.stepper("num-inc", "+", self.step as i64, cx))
    }
}
