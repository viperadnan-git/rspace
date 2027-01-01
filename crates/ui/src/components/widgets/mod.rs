//! Stateless presentation helpers shared across the views.

use std::ops::Range;
use std::time::Duration;

use gpui::{
    Anchor, Animation, AnimationExt as _, AnyView, App, Context, Div, ElementId, Entity, FocusHandle, FontWeight,
    HighlightStyle, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point, Rems, Render, SharedString,
    Stateful, StyledText, Window, anchored, deferred, div, point, prelude::*, px, rems, rgb, rgba, svg,
};

use crate::text_input::TextInput;

use crate::theme::*;

mod controls;
mod format;
mod icons;
mod progress;
mod window_controls;
pub use controls::*;
pub use format::*;
pub use icons::*;
pub use progress::*;
pub use window_controls::*;

/// A length expressed in rems for a px value at the base rem size, so it scales
/// with the UI zoom. Use for content sizing (icons, control heights, widths);
/// keep `px()` for hairlines and the user-resizable pane widths.
pub fn rem(at_base: f32) -> Rems {
    rems(at_base / BASE_REM)
}

pub struct Tooltip {
    text: SharedString,
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w_96()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(ELEVATED))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .text_xs()
            .text_color(rgb(FG))
            .child(self.text.clone())
    }
}

fn tooltip_text(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_window, cx| cx.new(|_| Tooltip { text: text.clone() }).into()
}

/// A text tooltip after the app's hover delay ([`TOOLTIP_DELAY_MS`]).
pub trait Tip: gpui::StatefulInteractiveElement {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        self.tooltip(tooltip_text(text.into())).tooltip_show_delay(std::time::Duration::from_millis(TOOLTIP_DELAY_MS))
    }

    /// `text` plus the keys bound to `action`, read from the keymap when the
    /// tooltip shows, e.g. "Refresh (⌘R)".
    fn tip_keyed(self, text: impl Into<SharedString>, action: impl gpui::Action) -> Self {
        let text = text.into();
        self.tooltip(move |_, cx| {
            let text = match crate::keybindings::action_keys(&action, cx) {
                Some(keys) => format!("{text} ({keys})").into(),
                None => text.clone(),
            };
            cx.new(|_| Tooltip { text }).into()
        })
        .tooltip_show_delay(std::time::Duration::from_millis(TOOLTIP_DELAY_MS))
    }

    /// A text tooltip shown at once, for icon-only controls whose name lives in it.
    fn tip_now(self, text: impl Into<SharedString>) -> Self {
        self.tooltip(tooltip_text(text.into())).tooltip_show_delay(std::time::Duration::ZERO)
    }
}

impl<E: gpui::StatefulInteractiveElement> Tip for E {}

pub fn h_flex() -> Div {
    div().flex().flex_row().items_center()
}

pub fn v_flex() -> Div {
    div().flex().flex_col()
}

/// A selectable row; `label` is its accessible name.
/// Equal-width digits, so sizes and dates line up down a column.
pub fn tabular_nums() -> gpui::FontFeatures {
    gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

pub fn list_item(id: usize, label: impl Into<SharedString>, selected: bool, focused: bool) -> Stateful<Div> {
    let base = h_flex()
        .id(id)
        .role(gpui::Role::ListItem)
        .aria_label(label)
        .aria_selected(selected)
        .w_full()
        .justify_between()
        .gap_2()
        .px_3()
        .py_1()
        .cursor_pointer();
    if selected && focused {
        base.bg(rgba(SELECT))
    } else if selected {
        base.bg(rgba(SELECT_MUTED))
    } else {
        base.hover(|s| s.bg(rgba(OVERLAY)))
    }
}

/// A selectable navigation row; `label` is its accessible name.
pub fn nav_item(id: usize, label: impl Into<SharedString>, selected: bool, focused: bool) -> Stateful<Div> {
    let base = h_flex()
        .id(id)
        .role(gpui::Role::ListItem)
        .aria_label(label)
        .aria_selected(selected)
        .w_full()
        .gap_2()
        .items_center()
        .px(rem(6.0))
        .py_1()
        .rounded_md()
        .cursor_pointer();
    if selected && focused {
        base.bg(rgba(SELECT))
    } else if selected {
        base.bg(rgba(SELECT_MUTED))
    } else {
        base.hover(|s| s.bg(rgba(OVERLAY)))
    }
}

/// A hairline between sections of an elevated surface (modal, card, picker).
pub fn divider() -> impl IntoElement {
    div().h(px(1.0)).w_full().bg(rgb(SEPARATOR_ELEVATED))
}

/// A full-height hairline for separating items along a row.
pub fn v_divider() -> impl IntoElement {
    div().w(px(1.0)).h_full().flex_shrink_0().bg(rgb(BORDER))
}

pub fn section_header(label: impl Into<SharedString>) -> Div {
    div().px_3().py_1().text_xs().text_color(rgb(FG_SUBTLE)).child(label.into())
}

pub fn picker_item(id: usize, selected: bool) -> Stateful<Div> {
    let base = h_flex()
        .id(id)
        .w_full()
        .h(rem(30.0))
        .justify_between()
        .gap(rem(8.0))
        .px(rem(8.0))
        .rounded_md()
        .cursor_pointer();
    if selected { base.bg(rgba(SELECT)) } else { base.hover(|s| s.bg(rgba(OVERLAY))) }
}

/// A single-line label with fuzzy-matched chars (by char index, ascending)
/// emphasized in `hl`; the rest in `base`. One text element so it truncates with
/// an ellipsis when the row is too narrow (grows/shrinks in its flex parent).
pub fn highlighted_label(text: &str, positions: &[usize], base: u32, hl: u32) -> impl IntoElement {
    let mut styled = StyledText::new(text.to_string());
    if !positions.is_empty() {
        let byte_of: Vec<usize> = text.char_indices().map(|(b, _)| b).chain([text.len()]).collect();
        let style =
            HighlightStyle { color: Some(rgb(hl).into()), font_weight: Some(FontWeight::MEDIUM), ..Default::default() };
        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        for &ci in positions {
            if ci + 1 >= byte_of.len() {
                continue;
            }
            let (start, end) = (byte_of[ci], byte_of[ci + 1]);
            match highlights.last_mut() {
                Some((r, _)) if r.end == start => r.end = end,
                _ => highlights.push((start..end, style)),
            }
        }
        styled = styled.with_highlights(highlights);
    }
    div().flex_1().min_w(px(0.0)).truncate().text_color(rgb(base)).child(styled)
}

pub fn key_binding(keys: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .px(px(6.0))
        .h(rem(18.0))
        .flex()
        .items_center()
        .rounded(rem(4.0))
        .bg(rgba(OVERLAY))
        .text_xs()
        .text_color(rgb(FG_MUTED))
        .child(keys.into())
}

/// An icon-only button; `label` is its accessible name (icons have no text).
/// An icon-only button; `label` is its accessible name and its tooltip.
pub fn icon_button(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let label = label.into();
    tinted_icon_button(id, icon, FG_MUTED, label.clone()).tip(label)
}

/// [`icon_button`] whose tooltip also shows the keys bound to `action`.
pub fn icon_button_keyed(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    label: impl Into<SharedString>,
    action: impl gpui::Action,
) -> Stateful<Div> {
    let label = label.into();
    tinted_icon_button(id, icon, FG_MUTED, label.clone()).tip_keyed(label, action)
}

fn tinted_icon_button(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    tint: u32,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .size(rem(22.0))
        .flex_shrink_0()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(rgb(tint))
        .hover(|s| s.bg(rgba(OVERLAY)))
        .child(svg().path(icon).size(rem(14.0)).text_color(rgb(tint)))
}

/// A copy button that acknowledges the copy: a green check while `copied`.
/// Drive it with `Workspace::copy_with_feedback`.
pub fn copy_button(id: impl Into<gpui::ElementId>, copied: bool, label: &'static str) -> Stateful<Div> {
    if copied {
        tinted_icon_button(id, "icons/check.svg", SUCCESS, "Copied").tip("Copied")
    } else {
        tinted_icon_button(id, "icons/copy.svg", FG_MUTED, label).tip(label)
    }
}

/// Base for a modal's content: occludes and swallows the press so a click inside
/// never reaches the dismiss backdrop. The one place this guard lives.
pub fn modal_surface(id: &'static str) -> Stateful<Div> {
    v_flex().id(id).occlude().on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| cx.stop_propagation())
}

/// The two-part shadow under modals: a wide soft drop and a tight contact shadow.
pub fn modal_shadow() -> Vec<gpui::BoxShadow> {
    vec![
        gpui::BoxShadow::new(px(0.0), px(18.0), rgba(SHADOW).into()).blur_radius(px(48.0)),
        gpui::BoxShadow::new(px(0.0), px(2.0), rgba(SHADOW_NEAR).into()).blur_radius(px(6.0)),
    ]
}

/// The floating-surface chrome shared by menus, popovers, the palette and toasts.
pub fn menu_chrome<E: Styled>(el: E) -> E {
    el.rounded_lg().bg(rgb(ELEVATED)).border_1().border_color(rgb(BORDER)).shadow(menu_shadow())
}

/// The strip naming what a dialog affects, edge to edge between its sections.
/// For a direct child of [`modal_card`], whose padding it cancels.
pub fn dialog_band() -> Div {
    v_flex()
        .mx(rem(-DIALOG_PAD))
        .px(rem(DIALOG_PAD))
        .bg(rgb(INSET))
        .border_t_1()
        .border_b_1()
        .border_color(rgb(SEPARATOR))
}

/// A small round status light.
pub fn status_dot(color: u32) -> Div {
    div().size(rem(6.0)).flex_shrink_0().rounded_full().bg(rgb(color))
}

/// Floats `card` with its `corner` at `at`, else where it is laid out, always
/// clear of the window's edges and of [`overlay_top`]. The gutter is part of what is kept inside the
/// window: gpui's own snap margin applies only once the card overflows, so one
/// flush with the edge would stay there.
pub fn popover_layer(
    corner: Anchor,
    at: Option<Point<Pixels>>,
    card: impl IntoElement,
    window: &Window,
) -> impl IntoElement {
    let gutter = px(8.0);
    let top = gutter + overlay_top(window);
    let offset = point(
        if matches!(corner, Anchor::TopRight | Anchor::BottomRight) { gutter } else { -gutter },
        if matches!(corner, Anchor::BottomLeft | Anchor::BottomRight) { gutter } else { -top },
    );
    let layer = anchored().anchor(corner).offset(offset).snap_to_window();
    let layer = match at {
        Some(at) => layer.position(at),
        None => layer,
    };
    deferred(layer.child(div().p(gutter).pt(top).child(card))).priority(3)
}

/// The shadow under menus, the palette and toasts: lighter than a modal's.
pub fn menu_shadow() -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow::new(px(0.0), px(12.0), rgba(SHADOW_MENU).into()).blur_radius(px(32.0))]
}

/// A dialog card named `title` for assistive tech: [`modal_surface`] + chrome,
/// and a click blurs the focused field while keeping focus/shortcuts on the card.
pub fn modal_card<V: 'static>(
    id: &'static str,
    title: impl Into<SharedString>,
    focus: &FocusHandle,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let focus = focus.clone();
    modal_surface(id)
        .role(gpui::Role::Dialog)
        .aria_label(title)
        .p(rem(DIALOG_PAD))
        .rounded(rem(10.0))
        .bg(rgb(CANVAS))
        .border_1()
        .border_color(rgb(BORDER))
        .shadow(modal_shadow())
        .on_mouse_down(MouseButton::Left, cx.listener(move |_, _: &MouseDownEvent, window, cx| focus.focus(window, cx)))
}

const DIALOG_PAD: f32 = 20.0;

/// The tinted icon that heads a dialog: what kind of decision this is.
pub fn dialog_badge(icon: &'static str, color: u32) -> impl IntoElement {
    h_flex()
        .size(rem(36.0))
        .flex_shrink_0()
        .justify_center()
        .rounded(rem(9.0))
        .bg(gpui::Hsla::from(rgb(color)).opacity(0.14))
        .child(svg().path(icon).size(rem(18.0)).text_color(rgb(color)))
}

/// A dialog's heading: optional badge beside the title and an optional line under it.
pub fn dialog_head(
    badge: Option<(&'static str, u32)>,
    title: impl Into<SharedString>,
    subtitle: Option<SharedString>,
) -> Div {
    h_flex()
        .flex_1()
        .min_w(px(0.0))
        .gap(rem(12.0))
        // A lone title centers on the badge; a subtitle may wrap past it.
        .when(subtitle.is_some(), |el| el.items_start())
        .when_some(badge, |el, (icon, color)| el.child(dialog_badge(icon, color)))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.0))
                .gap(rem(4.0))
                .child(dialog_title(title))
                .when_some(subtitle, |el, s| el.child(dialog_text(s))),
        )
}

pub fn dialog_title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(rem(16.0))
        .line_height(rem(21.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(rgb(FG))
        .child(text.into())
}

pub fn dialog_text(text: impl Into<SharedString>) -> impl IntoElement {
    div().text_size(rem(13.0)).line_height(rem(19.0)).text_color(rgb(FG_MUTED)).child(text.into())
}

/// A layer filling its parent (position it `absolute`) that hands its laid-out
/// bounds and the rem size to `entity` at prepaint. `f` returns whether that
/// changed what renders; if so the entity re-renders next frame, since a notify
/// sent mid-draw is dropped with the frame's dirty set.
pub fn measure<T: 'static>(
    entity: gpui::WeakEntity<T>,
    f: impl Fn(&mut T, gpui::Bounds<Pixels>, Pixels) -> bool + 'static,
) -> gpui::Canvas<()> {
    gpui::canvas(
        move |bounds, window, cx| {
            let changed = entity.update(cx, |this, _| f(this, bounds, window.rem_size())).unwrap_or(false);
            if changed {
                let entity = entity.clone();
                window.on_next_frame(move |_, cx| {
                    entity.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        },
        |_, _, _, _| {},
    )
}

/// Focus `handle` once, tracked by `done`: a container takes initial keyboard
/// focus on open without stealing it back from child inputs each frame.
pub fn focus_once(done: &mut bool, handle: &FocusHandle, window: &mut Window, cx: &mut App) {
    if !*done {
        *done = true;
        handle.focus(window, cx);
    }
}

pub fn pick_file_into<V: 'static>(input: Entity<TextInput>, cx: &mut Context<V>) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = rx.await
            && let Some(p) = paths.into_iter().next()
        {
            let text = p.to_string_lossy().into_owned();
            this.update(cx, |_, cx| {
                input.update(cx, |i, cx| i.set_text(text, cx));
                cx.notify();
            })
            .ok();
        }
    })
    .detach();
}

/// Ask for one folder, then run `on_pick` with it.
pub fn pick_dir<V: 'static>(
    cx: &mut Context<V>,
    on_pick: impl FnOnce(&mut V, std::path::PathBuf, &mut Context<V>) + 'static,
) {
    let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = rx.await
            && let Some(dir) = paths.into_iter().next()
        {
            this.update(cx, |this, cx| on_pick(this, dir, cx)).ok();
        }
    })
    .detach();
}

/// Transparent border that turns accent on keyboard focus (Zed-style focus ring).
pub fn focus_ring<E: Styled + InteractiveElement>(el: E) -> E {
    el.border_1().border_color(rgba(0x0000_0000)).focus_visible(|s| s.border_color(rgb(ACCENT_TEXT)))
}

/// One pick among a few short options (mode, bandwidth, example values).
/// Lay several out with a 4px gap; selection is neutral, never accent.
pub fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Stateful<Div> {
    let base = h_flex().id(id).h(rem(24.0)).px(rem(10.0)).rounded_md().cursor_pointer().text_xs().child(label.into());
    if selected {
        base.bg(rgba(SELECT)).text_color(rgb(FG)).font_weight(gpui::FontWeight::MEDIUM)
    } else {
        base.bg(rgba(OVERLAY)).text_color(rgb(FG_MUTED)).hover(|s| s.text_color(rgb(FG)))
    }
}

pub fn nav_button(id: &'static str, icon: &'static str, enabled: bool) -> Stateful<Div> {
    let b = h_flex()
        .id(id)
        .size(rem(24.0))
        .flex_shrink_0()
        .justify_center()
        .rounded_md()
        .child(svg().path(icon).size(rem(15.0)).text_color(rgb(if enabled { FG } else { FG_SUBTLE })));
    if enabled { b.cursor_pointer().hover(|s| s.bg(rgba(OVERLAY))) } else { b }
}

pub fn centered(text: &'static str, color: u32) -> Div {
    v_flex().size_full().justify_center().items_center().text_color(rgb(color)).child(text)
}

pub fn spinner(id: impl Into<gpui::ElementId>, size: Pixels, color: u32) -> impl IntoElement {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    // Tight line height + no shrink: an inline indicator that never grows its row.
    div().text_size(size).line_height(size).flex_shrink_0().text_color(rgb(color)).with_animation(
        id,
        Animation::new(Duration::from_millis(800)).repeat(),
        |el, delta| {
            let i = ((delta * FRAMES.len() as f32) as usize).min(FRAMES.len() - 1);
            el.child(FRAMES[i])
        },
    )
}

pub fn loading_view() -> impl IntoElement {
    v_flex()
        .size_full()
        .justify_center()
        .items_center()
        .gap_3()
        .child(spinner("panel-spinner", px(28.0), ACCENT_TEXT))
        .child(div().text_xs().text_color(rgb(FG_SUBTLE)).child("Loading…"))
}

pub fn clamped_width(value: Option<f32>, default: f32, min: f32, max: f32) -> Pixels {
    px(value.unwrap_or(default).clamp(min, max))
}

/// A field's validation message: alert icon and text in the danger color.
pub fn field_error(e: SharedString) -> Div {
    h_flex()
        .items_start()
        .gap(rem(6.0))
        .text_xs()
        .line_height(rem(16.0))
        .text_color(rgb(DANGER))
        .child(glyph("icons/alert.svg", 12.0, DANGER).mt(rem(2.0)))
        // Bare text in a row never shrinks, so it wouldn't wrap.
        .child(div().flex_1().min_w(px(0.0)).child(e))
}

/// Label, control, then help below it; an error replaces the help so the
/// layout doesn't shift.
pub fn form_field(
    label: &str,
    help: &str,
    required: bool,
    error: Option<SharedString>,
    control: impl IntoElement,
) -> impl IntoElement {
    // A named group: the field's own input carries no label.
    v_flex()
        .id(SharedString::from(format!("field-{label}")))
        .role(gpui::Role::Group)
        .aria_label(label.to_string())
        .gap(rem(6.0))
        .child(
            h_flex()
                .gap(rem(6.0))
                .items_baseline()
                .text_xs()
                .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(FG_MUTED)).child(label.to_string()))
                .when(required, |el| el.child(div().text_color(rgb(FG_SUBTLE)).child("Required"))),
        )
        .child(control)
        .map(|el| match error {
            Some(e) => el.child(field_error(e)),
            None => el.when(!help.is_empty(), |el| {
                el.child(div().text_xs().text_color(rgb(FG_SUBTLE)).child(help.to_string()))
            }),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Popover(Anchor, Point<Pixels>);

    impl Render for Popover {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let card = div().debug_selector(|| "card".into()).size(px(100.0));
            div().size_full().child(popover_layer(self.0, Some(self.1), card, window))
        }
    }

    #[gpui::test]
    fn a_popover_keeps_off_the_window_edges(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Popover(Anchor::TopLeft, Point::default()));
        let (window, top) = cx.update(|window, _| (window.viewport_size(), px(8.0) + overlay_top(window)));
        let mut card = |corner, at| {
            view.update(cx, |view, cx| {
                *view = Popover(corner, at);
                cx.notify();
            });
            cx.run_until_parked();
            cx.debug_bounds("card").unwrap()
        };
        let far = window.width - px(8.0);
        for x in [0.0, 3.0, 8.0].map(px) {
            assert_eq!(card(Anchor::BottomLeft, point(x, px(300.0))).left(), px(8.0));
            assert_eq!(card(Anchor::BottomRight, point(window.width - x, px(300.0))).right(), far);
        }
        assert_eq!(card(Anchor::BottomLeft, point(px(50.0), px(60.0))).top(), top, "below the window buttons");
        assert_eq!(card(Anchor::TopLeft, point(px(50.0), px(2.0))).top(), top);
        let free = card(Anchor::BottomLeft, point(px(50.0), px(300.0)));
        assert_eq!((free.left(), free.bottom()), (px(50.0), px(300.0)), "in line with its trigger");
        let corner = card(Anchor::TopLeft, point(window.width, window.height));
        assert_eq!((corner.right(), corner.bottom()), (far, window.height - px(8.0)));
    }

    #[gpui::test]
    fn a_long_field_error_wraps(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let long = "rc request: error sending request for url (http://127.0.0.1:50217/rc/noop)";
        cx.draw(gpui::point(px(0.0), px(0.0)), gpui::size(px(200.0), px(300.0)), |_, _| {
            let error = |id: &'static str, text: &'static str| {
                div().w_full().debug_selector(move || id.into()).child(field_error(text.into()))
            };
            v_flex().w(px(200.0)).child(error("short", "Required")).child(error("long", long))
        });
        let height = |cx: &mut gpui::VisualTestContext, id| cx.debug_bounds(id).unwrap().size.height;
        assert!(height(cx, "long") > height(cx, "short"));
    }
}
