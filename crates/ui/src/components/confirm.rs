//! A confirmation modal entity that emits a choice; the accept action lives in
//! the opener's subscription, keeping the modal presentational.

use gpui::{EventEmitter, FocusHandle, Focusable};

use super::*;

actions!(confirm, [ConfirmAccept]);

pub(crate) enum ConfirmEvent {
    Accepted,
    Dismissed,
}

/// One affected thing listed in the dialog: a file to delete, a task to stop.
pub(crate) struct ConfirmItem {
    pub(crate) icon: Option<&'static str>,
    pub(crate) name: SharedString,
    pub(crate) meta: SharedString,
    /// Shown as a thin bar under the row (0..=1).
    pub(crate) progress: Option<f32>,
}

/// Rows listed before "and N more".
const MAX_ITEMS: usize = 5;

pub(crate) struct ConfirmModal {
    focus_handle: FocusHandle,
    title: SharedString,
    message: SharedString,
    confirm_label: SharedString,
    danger: bool,
    badge: Option<(&'static str, u32)>,
    items: Vec<ConfirmItem>,
    /// Label of the dismiss button; a custom one ("Keep running") is a real
    /// choice, so it gets a secondary button instead of a ghost one.
    keep: Option<SharedString>,
    focused: bool,
    /// When set, accept stays disabled until the user types this exact text —
    /// the guard for an irreversible whole-remote action.
    require: Option<SharedString>,
    input: Option<Entity<TextInput>>,
    _input_sub: Option<gpui::Subscription>,
}

impl EventEmitter<ConfirmEvent> for ConfirmModal {}

impl Focusable for ConfirmModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ConfirmModal {
    pub(crate) fn new(
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
        danger: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            title: title.into(),
            message: message.into(),
            confirm_label: confirm_label.into(),
            danger,
            badge: None,
            items: Vec::new(),
            keep: None,
            focused: false,
            require: None,
            input: None,
            _input_sub: None,
        }
    }

    /// A tinted icon above the title.
    pub(crate) fn badge(mut self, icon: &'static str, color: u32) -> Self {
        self.badge = Some((icon, color));
        self
    }

    pub(crate) fn items(mut self, items: Vec<ConfirmItem>) -> Self {
        self.items = items;
        self
    }

    pub(crate) fn keep(mut self, label: impl Into<SharedString>) -> Self {
        self.keep = Some(label.into());
        self
    }

    /// Gate accept behind typing `text` verbatim.
    pub(crate) fn require_text(mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let text = text.into();
        let input = cx.new(|cx| TextInput::new(cx, text.to_string()));
        // Re-render as they type so the accept button unlocks on the match.
        self._input_sub = Some(cx.observe(&input, |_, _, cx| cx.notify()));
        self.input = Some(input);
        self.require = Some(text);
        self
    }

    /// Whether accept is allowed — always, unless a typed confirmation is pending.
    fn can_accept(&self, cx: &App) -> bool {
        match (&self.require, &self.input) {
            (Some(want), Some(input)) => input.read(cx).text().trim() == want.as_ref(),
            _ => true,
        }
    }

    fn accept(&mut self, _: &ConfirmAccept, _: &mut Window, cx: &mut Context<Self>) {
        if self.can_accept(cx) {
            cx.emit(ConfirmEvent::Accepted);
        }
    }
}

fn item_row(item: &ConfirmItem) -> impl IntoElement {
    let row = h_flex()
        .gap(rem(8.0))
        .text_size(rem(13.0))
        .when_some(item.icon, |el, icon| {
            el.child(svg().path(icon).size(rem(14.0)).flex_shrink_0().text_color(rgb(FG_MUTED)))
        })
        .child(div().flex_1().min_w(px(0.0)).truncate().text_color(rgb(FG)).child(item.name.clone()))
        .child(div().flex_shrink_0().text_xs().text_color(rgb(FG_MUTED)).child(item.meta.clone()));
    match item.progress {
        None => v_flex().h(rem(26.0)).px(rem(10.0)).justify_center().child(row),
        Some(p) => v_flex().gap(rem(6.0)).px(rem(10.0)).py(rem(8.0)).child(row).child(
            div()
                .h(px(3.0))
                .rounded(px(2.0))
                .bg(rgba(SELECT))
                .child(div().h_full().w(relative(p.clamp(0.0, 1.0))).rounded(px(2.0)).bg(rgb(ACCENT_TEXT))),
        ),
    }
}

impl Render for ConfirmModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        focus_once(&mut self.focused, &self.focus_handle, window, cx);
        let accept_style = if self.danger { ButtonStyle::Danger } else { ButtonStyle::Primary };
        let can_accept = self.can_accept(cx);
        let (keep_label, keep_style) = match &self.keep {
            Some(label) => (label.clone(), ButtonStyle::Secondary),
            None => ("Cancel".into(), ButtonStyle::Ghost),
        };
        let more = self.items.len().saturating_sub(MAX_ITEMS);
        modal_card("confirm-card", self.title.clone(), &self.focus_handle, cx)
            .key_context("modal Confirm")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::accept))
            .w(rem(380.0))
            .gap(rem(16.0))
            .child(dialog_head(self.badge, self.title.clone(), self.items.is_empty().then(|| self.message.clone())))
            .when(!self.items.is_empty(), |el| {
                el.child(
                    v_flex()
                        .py(rem(4.0))
                        .rounded_md()
                        .bg(rgb(CANVAS))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .children(self.items.iter().take(MAX_ITEMS).map(item_row))
                        .when(more > 0, |el| {
                            el.child(
                                div()
                                    .h(rem(26.0))
                                    .px(rem(10.0))
                                    .flex()
                                    .items_center()
                                    .text_xs()
                                    .text_color(rgb(FG_MUTED))
                                    .child(format!("and {more} more")),
                            )
                        }),
                )
                .child(dialog_text(self.message.clone()))
            })
            .when_some(self.require.clone().zip(self.input.clone()), |el, (want, input)| {
                el.child(form_field(&format!("Type \u{201c}{want}\u{201d} to confirm"), "", false, None, input))
            })
            .child(
                h_flex()
                    .w_full()
                    .pt(rem(4.0))
                    .justify_end()
                    .gap(rem(8.0))
                    .child(
                        Button::new("confirm-cancel", keep_label, keep_style)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ConfirmEvent::Dismissed))),
                    )
                    .child(
                        Button::new("confirm-accept", self.confirm_label.clone(), accept_style)
                            .disabled(!can_accept)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                if this.can_accept(cx) {
                                    cx.emit(ConfirmEvent::Accepted);
                                }
                            })),
                    ),
            )
    }
}
