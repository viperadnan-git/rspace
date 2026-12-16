//! A confirmation modal entity that emits a choice; the accept action lives in
//! the opener's subscription, keeping the modal presentational.

use gpui::{EventEmitter, FocusHandle, Focusable};

use super::well::{WellRow, well};
use super::*;

actions!(confirm, [ConfirmAccept]);

pub(crate) enum ConfirmEvent {
    Accepted,
    /// The quiet button on the left ([`ConfirmModal::set_aside`]).
    Aside,
    Dismissed,
}

/// What a field's text means so far.
#[derive(Debug, PartialEq)]
pub(crate) enum FieldCheck {
    Ok,
    /// Not there yet, and nothing to complain about.
    Incomplete,
    Invalid(&'static str),
}

struct ConfirmField {
    label: SharedString,
    help: &'static str,
    input: Entity<TextInput>,
    check: Box<dyn Fn(&str) -> FieldCheck>,
    /// It guards the action (typed name), so it follows what is affected.
    guard: bool,
}

pub(crate) struct ConfirmModal {
    focus_handle: FocusHandle,
    title: SharedString,
    message: SharedString,
    confirm_label: SharedString,
    danger: bool,
    badge: Option<(&'static str, u32)>,
    rows: Vec<WellRow>,
    /// Label of the dismiss button; a custom one ("Keep running") is a real
    /// choice, so it gets a secondary button instead of a ghost one.
    keep: Option<SharedString>,
    focused: bool,
    /// An alternative to going ahead, at the left of the footer.
    aside: Option<SharedString>,
    /// Accept stays disabled until its text checks out.
    field: Option<ConfirmField>,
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
            rows: Vec::new(),
            keep: None,
            focused: false,
            aside: None,
            field: None,
            _input_sub: None,
        }
    }

    /// A tinted icon beside the title.
    pub(crate) fn badge(mut self, icon: &'static str, color: u32) -> Self {
        self.badge = Some((icon, color));
        self
    }

    /// What the action affects.
    pub(crate) fn well(mut self, rows: Vec<WellRow>) -> Self {
        self.rows = rows;
        self
    }

    /// Offer an alternative beside the footer's buttons; it emits [`ConfirmEvent::Aside`].
    pub(crate) fn set_aside(&mut self, label: impl Into<SharedString>) {
        self.aside = Some(label.into());
    }

    pub(crate) fn keep(mut self, label: impl Into<SharedString>) -> Self {
        self.keep = Some(label.into());
        self
    }

    /// Ask for text in `input`, which the opener keeps to read on accept.
    pub(crate) fn field(
        mut self,
        label: impl Into<SharedString>,
        help: &'static str,
        input: Entity<TextInput>,
        check: impl Fn(&str) -> FieldCheck + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        // Re-render as they type so the accept button unlocks.
        self._input_sub = Some(cx.observe(&input, |_, _, cx| cx.notify()));
        self.field = Some(ConfirmField { label: label.into(), help, input, check: Box::new(check), guard: false });
        self
    }

    /// Gate accept behind typing `text` verbatim, for an irreversible
    /// whole-remote action, where one stray Return would erase everything.
    pub(crate) fn require_text(
        self,
        text: impl Into<SharedString>,
        help: &'static str,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = text.into();
        let input = cx.new(|cx| TextInput::new(cx, text.clone()));
        let label = format!("Type {text} to confirm");
        let check = move |typed: &str| if typed == text.as_ref() { FieldCheck::Ok } else { FieldCheck::Incomplete };
        let mut this = self.field(label, help, input, check, cx);
        if let Some(field) = &mut this.field {
            field.guard = true;
        }
        this
    }

    fn check(&self, cx: &App) -> FieldCheck {
        self.field.as_ref().map_or(FieldCheck::Ok, |f| (f.check)(f.input.read(cx).text().trim()))
    }

    fn can_accept(&self, cx: &App) -> bool {
        self.check(cx) == FieldCheck::Ok
    }

    fn accept(&mut self, _: &ConfirmAccept, _: &mut Window, cx: &mut Context<Self>) {
        if self.can_accept(cx) {
            cx.emit(ConfirmEvent::Accepted);
        }
    }
}

impl Render for ConfirmModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.field.as_ref().map_or(self.focus_handle.clone(), |f| f.input.read(cx).focus_handle(cx));
        focus_once(&mut self.focused, &focus, window, cx);
        let accept_style = if self.danger { ButtonStyle::Danger } else { ButtonStyle::Primary };
        let check = self.check(cx);
        let can_accept = check == FieldCheck::Ok;
        let error = match check {
            FieldCheck::Invalid(why) => Some(why.into()),
            _ => None,
        };
        let guard = self.field.as_ref().is_some_and(|f| f.guard);
        let mut field =
            self.field.as_ref().map(|f| form_field(&f.label, f.help, false, error, f.input.clone()).into_any_element());
        let (keep_label, keep_style) = match &self.keep {
            Some(label) => (label.clone(), ButtonStyle::Secondary),
            None => ("Cancel".into(), ButtonStyle::Ghost),
        };
        let before = if guard { None } else { field.take() };
        modal_card("confirm-card", self.title.clone(), &self.focus_handle, cx)
            .key_context("modal Confirm")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::accept))
            .w(rem(380.0))
            .gap(rem(16.0))
            .child(dialog_head(self.badge, self.title.clone(), Some(self.message.clone())))
            .children(before)
            .when(!self.rows.is_empty(), |el| el.child(well(&self.rows)))
            .children(field)
            .child(
                h_flex()
                    .w_full()
                    .gap(rem(8.0))
                    .when_some(self.aside.clone(), |el, label| {
                        el.child(
                            Button::new("confirm-aside", label, ButtonStyle::Ghost)
                                .tight()
                                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(ConfirmEvent::Aside))),
                        )
                    })
                    .child(div().flex_1())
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
