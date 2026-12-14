//! Transient corner notifications. Three shapes share one stack: plain
//! messages (errors/confirmations), a `Pending` spinner that stays until
//! resolved (the promise-toast lifecycle for async ops), and a rich `Info`
//! card (icon + title + labelled rows) for read-only info-op results.
//!
//! Owns its own stack and dismiss timers as a self-contained layer (Zed's
//! `ToastLayer`); the workspace holds it as `Entity<Toasts>` and delegates.

use std::time::Duration;

use gpui::{ClickEvent, FontWeight, relative};

use super::*;

/// How long a resolved/plain toast stays before auto-dismissing.
const TOAST_TTL: Duration = Duration::from_secs(6);
/// Info results linger longer — there's more to read.
const INFO_TTL: Duration = Duration::from_secs(10);

struct Toast {
    id: usize,
    body: ToastBody,
}

/// A toast's content. `Pending` has no TTL until [`Toasts::resolve`] swaps in a
/// result.
pub(crate) enum ToastBody {
    Message {
        message: SharedString,
        /// A quieter second line (e.g. rclone's reason for a failure).
        detail: Option<SharedString>,
        danger: bool,
        action: Option<ToastAction>,
    },
    Pending {
        label: SharedString,
    },
    /// General info result laid out in three tiers: a `title` label (optionally
    /// icon-prefixed) → a `value` subject (e.g. the full `remote:path`) → a quiet
    /// `detail` line of metrics. Each info op composes its own.
    Info {
        icon: Option<&'static str>,
        title: SharedString,
        value: Option<SharedString>,
        detail: Option<SharedString>,
    },
}

type ToastRun = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// A text button on a toast (Show, Details); clicking also dismisses it.
#[derive(Clone)]
pub(crate) struct ToastAction {
    pub(crate) label: SharedString,
    pub(crate) run: ToastRun,
}

impl ToastBody {
    pub(crate) fn message(message: impl Into<SharedString>, danger: bool) -> Self {
        Self::Message { message: message.into(), detail: None, danger, action: None }
    }
}

pub(crate) struct Toasts {
    items: Vec<Toast>,
    seq: usize,
    /// Dismiss timers pause while the window is unfocused (Sonner-style), so a
    /// toast can't expire while the user isn't looking.
    window_active: bool,
}

impl Toasts {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |this, window, _| {
            this.window_active = window.is_window_active();
        })
        .detach();
        Self { items: Vec::new(), seq: 0, window_active: true }
    }

    /// Show a transient message; auto-dismisses after [`TOAST_TTL`].
    pub(crate) fn toast(&mut self, message: impl Into<SharedString>, danger: bool, cx: &mut Context<Self>) {
        self.push(ToastBody::message(message, danger), Some(TOAST_TTL), cx);
    }

    /// Show a message that stays until the user dismisses it (no auto-dismiss).
    pub(crate) fn toast_sticky(&mut self, message: impl Into<SharedString>, danger: bool, cx: &mut Context<Self>) {
        self.push(ToastBody::message(message, danger), None, cx);
    }

    /// A message with a second line and/or an action; errors stay until dismissed.
    pub(crate) fn toast_body(&mut self, body: ToastBody, cx: &mut Context<Self>) {
        let sticky = matches!(body, ToastBody::Message { danger: true, .. });
        self.push(body, (!sticky).then_some(TOAST_TTL), cx);
    }

    /// Show a spinner toast that stays until [`Self::resolve`]; returns its id so
    /// the caller can resolve it when its async work completes.
    pub(crate) fn toast_pending(&mut self, label: impl Into<SharedString>, cx: &mut Context<Self>) -> usize {
        self.push(ToastBody::Pending { label: label.into() }, None, cx)
    }

    /// Replace a pending toast's content with its result. When `auto_dismiss`,
    /// it fades after a TTL; otherwise it stays until the user dismisses it.
    /// Falls back to a fresh toast if the pending one was dismissed.
    pub(crate) fn resolve(&mut self, id: usize, body: ToastBody, auto_dismiss: bool, cx: &mut Context<Self>) {
        let ttl = auto_dismiss.then_some(if matches!(body, ToastBody::Info { .. }) { INFO_TTL } else { TOAST_TTL });
        match self.items.iter_mut().find(|t| t.id == id) {
            Some(t) => t.body = body,
            None => {
                self.push(body, ttl, cx);
                return;
            }
        }
        if let Some(ttl) = ttl {
            self.schedule_dismiss(id, ttl, cx);
        }
        cx.notify();
    }

    fn push(&mut self, body: ToastBody, ttl: Option<Duration>, cx: &mut Context<Self>) -> usize {
        let id = self.seq;
        self.seq += 1;
        self.items.push(Toast { id, body });
        if let Some(ttl) = ttl {
            self.schedule_dismiss(id, ttl, cx);
        }
        cx.notify();
        id
    }

    fn schedule_dismiss(&self, id: usize, ttl: Duration, cx: &mut Context<Self>) {
        // Poll in small ticks and accumulate active time until it reaches the TTL.
        cx.spawn(async move |this, cx| {
            let tick = Duration::from_millis(200);
            let mut active_elapsed = Duration::ZERO;
            while active_elapsed < ttl {
                cx.background_executor().timer(tick).await;
                let Ok((present, active)) =
                    this.update(cx, |this, _| (this.items.iter().any(|t| t.id == id), this.window_active))
                else {
                    return;
                };
                if !present {
                    return; // dismissed manually or replaced
                }
                if active {
                    active_elapsed += tick;
                }
            }
            this.update(cx, |this, cx| this.dismiss(id, cx)).ok();
        })
        .detach();
    }

    fn dismiss(&mut self, id: usize, cx: &mut Context<Self>) {
        self.items.retain(|t| t.id != id);
        cx.notify();
    }

    fn card(&self, toast: &Toast, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = toast.id;
        let card = h_flex()
            .id(("toast", id))
            .w(rem(360.0))
            .pl(rem(12.0))
            .pr(rem(10.0))
            .py(rem(10.0))
            .gap(rem(10.0))
            .items_center()
            .rounded_lg()
            .bg(rgb(ELEVATED))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow(menu_shadow())
            .text_sm()
            .text_color(rgb(FG));
        let dismiss = icon_button(("toast-x", id), "icons/x.svg", "Dismiss")
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss(id, cx)));
        let text_button = |label: SharedString, color: u32| {
            div()
                .id(("toast-action", id))
                .flex_shrink_0()
                .px(rem(4.0))
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(color))
                .hover(|s| s.bg(rgba(OVERLAY)))
                .child(label)
        };
        match &toast.body {
            ToastBody::Pending { label } => card
                .child(spinner(("toast-spin", id), px(14.0), FG_MUTED))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(relative(1.))
                        .text_color(rgb(FG_MUTED))
                        .child(label.clone()),
                )
                .into_any_element(),
            ToastBody::Message { message, detail, danger, action } => card
                .when(detail.is_some(), |c| c.items_start())
                .child(
                    svg()
                        .path(if *danger { "icons/alert.svg" } else { "icons/check.svg" })
                        .size(rem(15.0))
                        .flex_shrink_0()
                        .when(detail.is_some(), |s| s.mt(px(2.0)))
                        .text_color(rgb(if *danger { DANGER } else { SUCCESS })),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(div().line_height(relative(1.3)).child(message.clone()))
                        .when_some(detail.clone(), |el, d| {
                            let line = div().text_xs().text_color(rgb(FG_MUTED));
                            // rclone errors lead with paths and end with the cause: keep
                            // one line from the end; the full text is in the Tasks dock.
                            let line = if *danger {
                                line.overflow_hidden().whitespace_nowrap().text_ellipsis_start()
                            } else {
                                line
                            };
                            el.child(line.child(d))
                        }),
                )
                .when_some(action.clone(), |el, action| {
                    el.child(text_button(action.label.clone(), ACCENT_TEXT).on_click(cx.listener(
                        move |this, _: &ClickEvent, window, cx| {
                            (action.run)(window, cx);
                            this.dismiss(id, cx);
                        },
                    )))
                })
                .child(dismiss)
                .into_any_element(),
            ToastBody::Info { icon, title, value, detail } => card
                .items_start()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap_1()
                        // Label row — what kind of result this is (optional leading icon).
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                // Cap-center nudge: the title line box centers on its em center,
                                // above the cap center (ascent padding; gpui has no leading-trim).
                                .children((*icon).map(|i| {
                                    svg().path(i).size(rem(15.0)).flex_shrink_0().mt(px(1.0)).text_color(rgb(FG_MUTED))
                                }))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .line_height(relative(1.))
                                        .child(title.clone()),
                                ),
                        )
                        // Subject — the full path (wraps; the identifying line).
                        .children(value.clone().map(|v| div().line_height(relative(1.3)).text_color(rgb(FG)).child(v)))
                        // Metrics — quiet supporting numbers.
                        .children(detail.clone().map(|d| div().text_xs().text_color(rgb(FG_MUTED)).child(d))),
                )
                .child(dismiss)
                .into_any_element(),
        }
    }
}

impl Render for Toasts {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Deferred above the modal overlays (priority 3) so toasts surface on top
        // of Settings/confirm dialogs rather than behind them.
        deferred(
            div()
                .absolute()
                .bottom_4()
                .right_4()
                .child(v_flex().gap_2().items_end().children(self.items.iter().map(|t| self.card(t, cx)))),
        )
        .priority(4)
    }
}
