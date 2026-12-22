//! Transient corner notifications. Every toast is one shape: a status icon,
//! what happened, where or why, then an optional value or meter and actions.
//! A `Working` toast stays until it is resolved into its result in place.
//!
//! Owns its own stack and dismiss timer as a self-contained layer (Zed's
//! `ToastLayer`); the workspace holds it as `Entity<Toasts>` and delegates.

use std::rc::Rc;
use std::time::Duration;

use gpui::{ClickEvent, ClipboardItem, FontWeight};

use super::*;

const TOAST_TTL: Duration = Duration::from_secs(6);
/// For toasts with something to read or click.
const LONG_TTL: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_millis(200);
/// Toasts shown before the older ones fold away.
const MAX_SHOWN: usize = 3;
/// Longest action label that still fits beside the title.
const INLINE_ACTION_LEN: usize = 8;

#[derive(Clone, Copy, PartialEq)]
enum ToastKind {
    Working,
    Done,
    /// Neither a success nor an error.
    Notice,
    Failed,
}

enum ToastDetail {
    Text(SharedString),
    /// A path, kept on one line.
    Location(SharedString),
}

enum ToastValue {
    /// One line, with a button to open it.
    Link(SharedString),
    /// Wraps, so it can be compared by eye.
    Checksum(SharedString),
}

impl ToastValue {
    fn text(&self) -> SharedString {
        match self {
            Self::Link(t) | Self::Checksum(t) => t.clone(),
        }
    }
}

type ToastRun = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
struct ToastAction {
    label: SharedString,
    run: ToastRun,
}

/// What a toast shows; start from a kind ([`Self::done`], …) and add parts.
pub(crate) struct ToastBody {
    kind: ToastKind,
    icon: Option<(&'static str, u32)>,
    title: SharedString,
    detail: Option<ToastDetail>,
    value: Option<ToastValue>,
    /// A filled share (0..=1) and its caption.
    meter: Option<(f32, SharedString)>,
    actions: Vec<ToastAction>,
    sticky: bool,
    /// Tag to also post it to the OS under, if the user is away.
    away: Option<SharedString>,
}

impl ToastBody {
    fn new(kind: ToastKind, title: impl Into<SharedString>) -> Self {
        Self {
            kind,
            icon: None,
            title: title.into(),
            detail: None,
            value: None,
            meter: None,
            actions: Vec::new(),
            sticky: false,
            away: None,
        }
    }

    /// Stays until resolved or dismissed.
    pub(crate) fn working(title: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Working, title)
    }

    pub(crate) fn done(title: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Done, title)
    }

    pub(crate) fn notice(title: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Notice, title)
    }

    /// Stays until dismissed.
    pub(crate) fn failed(title: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Failed, title)
    }

    /// Replace the kind's icon with one for the thing described.
    pub(crate) fn icon(mut self, path: &'static str, color: u32) -> Self {
        self.icon = Some((path, color));
        self
    }

    pub(crate) fn detail(mut self, text: impl Into<SharedString>) -> Self {
        self.detail = Some(ToastDetail::Text(text.into()));
        self
    }

    pub(crate) fn location(mut self, path: impl Into<SharedString>) -> Self {
        self.detail = Some(ToastDetail::Location(path.into()));
        self
    }

    pub(crate) fn link(mut self, url: impl Into<SharedString>) -> Self {
        self.value = Some(ToastValue::Link(url.into()));
        self
    }

    pub(crate) fn checksum(mut self, sum: impl Into<SharedString>) -> Self {
        self.value = Some(ToastValue::Checksum(sum.into()));
        self
    }

    pub(crate) fn meter(mut self, share: f32, caption: impl Into<SharedString>) -> Self {
        self.meter = Some((share, caption.into()));
        self
    }

    /// A button; clicking it also dismisses the toast.
    pub(crate) fn action(
        mut self,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.actions.push(ToastAction { label: label.into(), run: Rc::new(run) });
        self
    }

    /// Keep until dismissed.
    pub(crate) fn sticky(mut self) -> Self {
        self.sticky = true;
        self
    }

    /// Also tell the OS, under `tag`, if the user is away.
    pub(crate) fn away(mut self, tag: impl Into<SharedString>) -> Self {
        self.away = Some(tag.into());
        self
    }

    /// The tag, title and text to tell the OS, if it is to know.
    pub(crate) fn os_text(&self) -> Option<(SharedString, SharedString, SharedString)> {
        Some((self.away.clone()?, self.title.clone(), self.detail_text().cloned().unwrap_or_default()))
    }

    fn detail_text(&self) -> Option<&SharedString> {
        self.detail.as_ref().map(|(ToastDetail::Text(t) | ToastDetail::Location(t))| t)
    }

    /// Whether `newer` makes it pointless: later news under the same tag, or the
    /// same words. Not if it offers something, which may act on other things, nor
    /// while `Working`, for work of its own.
    fn superseded_by(&self, newer: &Self) -> bool {
        if self.away.is_some() && self.away == newer.away {
            return true;
        }
        self.kind != ToastKind::Working
            && self.actions.is_empty()
            && self.value.is_none()
            && self.kind == newer.kind
            && self.title == newer.title
            && self.detail_text() == newer.detail_text()
    }

    fn ttl(&self) -> Option<Duration> {
        match self.kind {
            ToastKind::Working | ToastKind::Failed => None,
            _ if self.sticky => None,
            _ if self.value.is_some() || !self.actions.is_empty() => Some(LONG_TTL),
            _ => Some(TOAST_TTL),
        }
    }
}

struct Toast {
    id: usize,
    body: ToastBody,
    /// Time left on screen; `None` stays.
    left: Option<Duration>,
}

pub(crate) struct Toasts {
    items: Vec<Toast>,
    seq: usize,
    /// Dismiss timers pause while the window is unfocused (Sonner-style), so a
    /// toast can't expire while the user isn't looking.
    window_active: bool,
    /// Likewise while the pointer is over them.
    hovered: bool,
    ticking: bool,
    /// Show the folded, older toasts too.
    expanded: bool,
    /// The toast whose value was just copied again.
    copied: Option<usize>,
}

impl Toasts {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |this, window, _| {
            this.window_active = window.is_window_active();
        })
        .detach();
        Self {
            items: Vec::new(),
            seq: 0,
            window_active: true,
            hovered: false,
            ticking: false,
            expanded: false,
            copied: None,
        }
    }

    /// Show `body`, in place of those it supersedes; the id resolves or
    /// dismisses it later.
    pub(crate) fn push(&mut self, body: ToastBody, cx: &mut Context<Self>) -> usize {
        let id = self.seq;
        self.seq += 1;
        self.items.retain(|t| !t.body.superseded_by(&body));
        self.items.push(Toast { id, left: body.ttl(), body });
        self.tick(cx);
        cx.notify();
        id
    }

    /// Replace a toast in place, with a fresh timer; one already dismissed
    /// comes back as a new toast. Returns the id it now has.
    pub(crate) fn resolve(&mut self, id: usize, body: ToastBody, cx: &mut Context<Self>) -> usize {
        let Some(t) = self.items.iter_mut().find(|t| t.id == id) else {
            return self.push(body, cx);
        };
        t.left = body.ttl();
        t.body = body;
        self.tick(cx);
        cx.notify();
        id
    }

    pub(crate) fn contains(&self, id: usize) -> bool {
        self.items.iter().any(|t| t.id == id)
    }

    pub(crate) fn dismiss(&mut self, id: usize, cx: &mut Context<Self>) {
        self.items.retain(|t| t.id != id);
        self.expanded &= self.items.len() > MAX_SHOWN;
        // With none left, nothing reports the pointer leaving.
        self.hovered &= !self.items.is_empty();
        cx.notify();
    }

    /// Dismiss what was shown under `tag` (see [`ToastBody::away`]).
    pub(crate) fn withdraw(&mut self, tag: &str, cx: &mut Context<Self>) {
        while let Some(t) = self.items.iter().find(|t| t.body.away.as_deref() == Some(tag)) {
            self.dismiss(t.id, cx);
        }
    }

    /// Run the one countdown for the whole stack while any toast can expire.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking || self.items.iter().all(|t| t.left.is_none()) {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            while this
                .update(cx, |this, cx| {
                    if this.window_active && !this.hovered {
                        this.elapse(TICK, cx);
                    }
                    this.ticking = this.items.iter().any(|t| t.left.is_some());
                    this.ticking
                })
                .unwrap_or(false)
            {
                cx.background_executor().timer(TICK).await;
            }
        })
        .detach();
    }

    fn elapse(&mut self, by: Duration, cx: &mut Context<Self>) {
        let mut expired = Vec::new();
        for t in &mut self.items {
            if let Some(left) = &mut t.left {
                *left = left.saturating_sub(by);
                if left.is_zero() {
                    expired.push(t.id);
                }
            }
        }
        for id in expired {
            self.dismiss(id, cx);
        }
    }

    fn copy_again(&mut self, id: usize, text: SharedString, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        self.copied = Some(id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            this.update(cx, |this, cx| {
                if this.copied == Some(id) {
                    this.copied = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn value(&self, id: usize, value: &ToastValue, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let text = value.text();
        let copied = text.clone();
        let copy = copy_button("toast-copy", self.copied == Some(id), "Copy again")
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.copy_again(id, copied.clone(), cx)));
        let shown = div().flex_1().min_w(px(0.0)).child(text.clone());
        let band = h_flex()
            .min_h(rem(30.0))
            .gap(rem(2.0))
            .pl(rem(12.0))
            .pr(rem(10.0))
            .py(rem(4.0))
            // Inside the card's 8px corners, less its border.
            .rounded_b(rem(7.0))
            .bg(rgb(INSET))
            .border_t_1()
            .border_color(rgb(SEPARATOR))
            .font_family(MONO_FONT)
            .text_size(rem(11.5))
            .line_height(rem(17.0));
        match value {
            ToastValue::Link(url) => {
                let url = url.clone();
                band.child(shown.id("toast-link").truncate().tip(text))
                    .child(
                        icon_button("toast-open", "icons/external_link.svg", "Open in browser")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .child(copy)
            }
            ToastValue::Checksum(_) => {
                band.items_start().child(shown.py(rem(6.0))).child(div().my(rem(3.0)).child(copy))
            }
        }
    }

    fn card(&self, toast: &Toast, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (id, body) = (toast.id, &toast.body);
        let failed = body.kind == ToastKind::Failed;
        let icon = |path: &'static str, color: u32| glyph(path, 16.0, color).mt(rem(1.0));
        let lead = match (body.icon, body.kind) {
            (Some((path, color)), _) => icon(path, color).into_any_element(),
            (None, ToastKind::Working) => div().mt(rem(1.0)).child(loader(16.0)).into_any_element(),
            (None, ToastKind::Done) => icon("icons/circle_check.svg", SUCCESS).into_any_element(),
            (None, ToastKind::Notice) => icon("icons/info.svg", FG_MUTED).into_any_element(),
            (None, ToastKind::Failed) => icon("icons/circle_alert.svg", DANGER).into_any_element(),
        };
        let buttons: Vec<_> = body
            .actions
            .iter()
            .enumerate()
            .map(|(i, action)| {
                let run = action.run.clone();
                let toasts = cx.entity().downgrade();
                // The wrapper's id keeps two buttons' ids apart.
                div().id(i).flex_shrink_0().child(
                    Button::new("toast-action", action.label.clone(), ButtonStyle::Secondary)
                        .size(ControlSize::Small)
                        .on_click(move |_, window, cx| {
                            run(window, cx);
                            toasts.update(cx, |this, cx| this.dismiss(id, cx)).ok();
                        }),
                )
            })
            .collect();
        let inline = matches!(body.actions.as_slice(), [a] if a.label.len() <= INLINE_ACTION_LEN);
        let (beside, below) = if inline { (buttons, Vec::new()) } else { (Vec::new(), buttons) };
        // A toast that offers Cancel has no silent way out of the work it tracks.
        let dismissable = body.kind != ToastKind::Working || body.actions.is_empty();
        let row = h_flex()
            .pl(rem(12.0))
            .pr(rem(10.0))
            .py(rem(10.0))
            .gap(rem(10.0))
            .items_start()
            .child(lead)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(rem(2.0))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .when(body.kind == ToastKind::Working, |el| el.text_color(rgb(FG_MUTED)))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(body.title.clone()),
                    )
                    .when_some(body.detail.as_ref(), |el, detail| el.child(detail_line(detail, failed)))
                    .when_some(body.meter.clone(), |el, (share, caption)| {
                        el.child(div().my(rem(4.0)).child(progress_bar(share, 4.0))).child(
                            div()
                                .text_xs()
                                .line_height(rem(17.0))
                                .font_features(tabular_nums())
                                .text_color(rgb(FG_MUTED))
                                .child(caption),
                        )
                    })
                    .when(!below.is_empty(), |el| el.child(h_flex().mt(rem(6.0)).gap(rem(6.0)).children(below))),
            )
            // Pulled up so the taller controls centre on the title's line.
            .children(beside.into_iter().map(|b| b.my(rem(-3.0))))
            .when(dismissable, |el| {
                el.child(
                    icon_button("toast-x", "icons/x.svg", "Dismiss")
                        .my(rem(-2.0))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss(id, cx))),
                )
            });
        toast_chrome(v_flex())
            .id(("toast", id))
            .role(if failed { gpui::Role::Alert } else { gpui::Role::Status })
            .aria_label(body.title.clone())
            .w(rem(360.0))
            .text_size(rem(13.0))
            .line_height(rem(18.0))
            .text_color(rgb(FG))
            .child(row)
            .when_some(body.value.as_ref(), |el, value| el.child(self.value(id, value, cx)))
    }
}

fn toast_chrome(el: Div) -> Div {
    menu_chrome(el).bg(rgb(CANVAS))
}

fn detail_line(detail: &ToastDetail, failed: bool) -> gpui::AnyElement {
    let line = div().id("toast-detail").text_xs().line_height(rem(17.0)).text_color(rgb(FG_MUTED));
    match detail {
        ToastDetail::Location(path) => line
            .font_family(MONO_FONT)
            .text_size(rem(11.5))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_middle()
            .tip(path.clone())
            .child(path.clone()),
        // rclone errors lead with paths and end with the cause.
        ToastDetail::Text(text) if failed => {
            line.line_clamp(2).text_ellipsis_start().tip(text.clone()).child(text.clone())
        }
        ToastDetail::Text(text) => line.line_clamp(2).text_ellipsis().child(text.clone()),
    }
    .into_any_element()
}

impl Render for Toasts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folded = self.items.len().saturating_sub(MAX_SHOWN);
        let skip = if self.expanded { 0 } else { folded };
        // Deferred above the modal overlays (priority 3) so toasts surface on top
        // of Settings/confirm dialogs rather than behind them.
        deferred(
            v_flex()
                .id("toasts")
                // Here, not on the cards: one that occludes hides the pointer from `on_hover`.
                .occlude()
                .on_hover(cx.listener(|this, hovered: &bool, _, _| this.hovered = *hovered))
                .absolute()
                .bottom(rem(STATUS_BAR_H + 16.0))
                .right(rem(16.0))
                .gap(rem(8.0))
                .items_end()
                .when(self.expanded, |el| el.max_h(window.viewport_size().height * 0.75).overflow_y_scroll())
                .when(folded > 0, |el| {
                    let label = if self.expanded { "Show fewer".to_string() } else { format!("{folded} earlier") };
                    el.child(
                        toast_chrome(h_flex())
                            .id("toasts-fold")
                            .role(gpui::Role::Button)
                            .aria_label(label.clone())
                            .flex_shrink_0()
                            .h(rem(24.0))
                            .px(rem(10.0))
                            .text_xs()
                            .text_color(rgb(FG_MUTED))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(FG)))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.expanded = !this.expanded;
                                cx.notify();
                            }))
                            .child(label),
                    )
                })
                .children(self.items.iter().skip(skip).map(|t| div().flex_shrink_0().child(self.card(t, cx)))),
        )
        .priority(4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn superseded_toasts_go(cx: &mut gpui::TestAppContext) {
        let window = cx.add_window(Toasts::new);
        let toasts = window.root(cx).unwrap();
        toasts.update(cx, |t, cx| {
            t.push(ToastBody::done("a").detail("x"), cx);
            t.push(ToastBody::done("a").detail("y"), cx);
            let last = t.push(ToastBody::done("a").detail("x"), cx);
            assert_eq!(t.items.len(), 2);
            assert!(t.contains(last));
            t.push(ToastBody::working("b"), cx);
            t.push(ToastBody::working("b"), cx);
            assert_eq!(t.items.len(), 4, "each stands for its own work");
            t.push(ToastBody::done("c").action("Undo", |_, _| {}), cx);
            t.push(ToastBody::done("c").action("Undo", |_, _| {}), cx);
            assert_eq!(t.items.len(), 6, "each undoes its own");
            t.push(ToastBody::failed("d").action("Retry", |_, _| {}).away("mount:x"), cx);
            t.push(ToastBody::failed("e").action("Retry", |_, _| {}).away("mount:x"), cx);
            assert_eq!(t.items.len(), 7, "later news of the same mount");
            t.withdraw("mount:x", cx);
            assert_eq!(t.items.len(), 6);
        });
    }

    /// They are placed within the window's root.
    struct Host(Entity<Toasts>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().relative().size_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn a_toast_stays_under_the_pointer(cx: &mut gpui::TestAppContext) {
        let (host, cx) = cx.add_window_view(|window, cx| Host(cx.new(|cx| Toasts::new(window, cx))));
        let toasts = host.read_with(cx, |h, _| h.0.clone());
        toasts.update(cx, |t, cx| {
            t.window_active = true;
            t.push(ToastBody::done("a"), cx);
        });
        cx.run_until_parked();
        let on_card = cx.update(|window, _| {
            let (size, rem_size) = (window.viewport_size(), window.rem_size());
            let up = |n: f32| rem(n).to_pixels(rem_size);
            gpui::point(size.width - up(16.0 + 180.0), size.height - up(STATUS_BAR_H + 16.0 + 18.0))
        });
        let wait = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..=2 * TOAST_TTL.as_millis() / TICK.as_millis() {
                cx.executor().advance_clock(TICK);
                cx.run_until_parked();
            }
        };
        cx.simulate_mouse_move(on_card, None, gpui::Modifiers::default());
        wait(cx);
        toasts.update(cx, |t, _| assert_eq!(t.items.len(), 1));
        cx.simulate_mouse_move(gpui::point(px(1.0), px(1.0)), None, gpui::Modifiers::default());
        wait(cx);
        toasts.update(cx, |t, _| assert!(t.items.is_empty()));
    }

    #[test]
    fn only_finished_news_expires() {
        assert_eq!(ToastBody::working("a").ttl(), None);
        assert_eq!(ToastBody::failed("a").action("Try again", |_, _| {}).ttl(), None);
        assert_eq!(ToastBody::done("a").ttl(), Some(TOAST_TTL));
        assert_eq!(ToastBody::done("a").link("https://x").ttl(), Some(LONG_TTL));
        assert_eq!(ToastBody::notice("a").sticky().ttl(), None);
    }
}
