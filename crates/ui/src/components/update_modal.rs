//! Update-available dialog (Skip / Later / Install). The opener's subscription
//! runs the choice, like [`super::confirm`].

use gpui::{EventEmitter, FocusHandle, Focusable};

use super::*;

pub(crate) enum UpdateChoice {
    Install,
    Later,
    Skip,
}

pub(crate) struct UpdateModal {
    focus_handle: FocusHandle,
    version: SharedString,
    notes: Option<SharedString>,
    focused: bool,
}

impl EventEmitter<UpdateChoice> for UpdateModal {}

impl Focusable for UpdateModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl UpdateModal {
    pub(crate) fn new(version: impl Into<SharedString>, notes: Option<SharedString>, cx: &mut Context<Self>) -> Self {
        Self { focus_handle: cx.focus_handle(), version: version.into(), notes, focused: false }
    }
}

impl Render for UpdateModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        focus_once(&mut self.focused, &self.focus_handle, window, cx);
        let title = format!("rspace {} is ready", self.version);
        modal_card("update-card", title.clone(), &self.focus_handle, cx)
            .key_context("modal Update")
            .track_focus(&self.focus_handle)
            .w(rem(400.0))
            .gap(rem(16.0))
            .child(
                h_flex()
                    .items_start()
                    .gap(rem(12.0))
                    .child(dialog_head(
                        Some(("icons/download.svg", ACCENT_TEXT)),
                        title,
                        Some(format!("You have {}.", env!("CARGO_PKG_VERSION")).into()),
                    ))
                    .child(
                        icon_button("update-close", "icons/x.svg", "Close")
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(UpdateChoice::Later))),
                    ),
            )
            .when_some(self.notes.clone(), |el, notes| {
                el.child(
                    div()
                        .id("update-notes")
                        .h(rem(120.0))
                        .overflow_y_scroll()
                        .px(rem(12.0))
                        .py(rem(10.0))
                        .rounded_md()
                        .bg(rgb(CANVAS))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .text_xs()
                        .line_height(rem(19.0))
                        .text_color(rgb(FG_MUTED))
                        .child(notes),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .pt(rem(4.0))
                    .gap(rem(8.0))
                    .child(
                        Button::new("update-skip", "Skip this version", ButtonStyle::Ghost)
                            .tight()
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(UpdateChoice::Skip))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("update-later", "Later", ButtonStyle::Secondary)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(UpdateChoice::Later))),
                    )
                    .child(
                        Button::new("update-install", "Install", ButtonStyle::Primary)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(UpdateChoice::Install))),
                    ),
            )
    }
}
