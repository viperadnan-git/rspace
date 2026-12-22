//! Interactive form controls (`RenderOnce` + builder + stored `on_click`, the
//! Zed pattern): buttons, checkboxes, and the settings switch.

use gpui::{
    App, ClickEvent, Context, ElementId, FocusHandle, FontWeight, Rems, SharedString, Window, div, prelude::*, px, rgb,
    rgba, svg,
};

use crate::theme::*;

use super::{Tip, focus_ring, h_flex, rem, spinner, v_flex};

/// `Primary` = accent fill; `Secondary` = muted fill; `Ghost` = transparent
/// (hover only); `Danger` = red.
pub enum ButtonStyle {
    Primary,
    Secondary,
    Ghost,
    /// Quiet but bordered: a secondary action inside a card.
    Outline,
    Danger,
    /// A destructive action that isn't the dialog's main one: red text and outline.
    DangerOutline,
}

/// Shared control scale for buttons and text inputs: one size yields matching
/// dimensions across both, including the icon.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum ControlSize {
    Small,
    #[default]
    Medium,
}

impl ControlSize {
    /// `(px, height, gap, text, icon)` in zoom-aware rems; a field and a button
    /// of one size share a height so they line up in a row.
    pub fn metrics(self) -> (Rems, Rems, Rems, Rems, Rems) {
        match self {
            ControlSize::Small => (rem(10.0), rem(24.0), rem(4.0), rem(12.0), rem(12.0)),
            ControlSize::Medium => (rem(12.0), rem(28.0), rem(6.0), rem(13.0), rem(14.0)),
        }
    }
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Button {
    id: &'static str,
    label: SharedString,
    style: ButtonStyle,
    size: ControlSize,
    icon: Option<&'static str>,
    disabled: bool,
    loading: bool,
    tight: bool,
    tooltip: Option<SharedString>,
    focus: Option<FocusHandle>,
    menu: Option<bool>,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: &'static str, label: impl Into<SharedString>, style: ButtonStyle) -> Self {
        Self {
            id,
            label: label.into(),
            style,
            size: ControlSize::default(),
            icon: None,
            disabled: false,
            loading: false,
            tight: false,
            tooltip: None,
            focus: None,
            menu: None,
            on_click: None,
        }
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    #[allow(dead_code)] // offered alongside `loading`; not every call site disables yet
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Show a spinner in place of the icon and make the button inert (implies
    /// disabled) — for in-flight actions.
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    /// The full-width primary button of a menu; `on` marks the menu's keyboard cursor.
    pub fn in_menu(mut self, on: bool) -> Self {
        self.menu = Some(on);
        self
    }

    /// Narrow side padding, for a ghost button that starts a dialog's footer so
    /// its label lines up with the content above.
    pub fn tight(mut self) -> Self {
        self.tight = true;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Make it keyboard-focusable (Tab order + focus ring).
    pub fn focus(mut self, focus: Option<&FocusHandle>) -> Self {
        self.focus = focus.cloned();
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let inert = self.disabled || self.loading;
        // svg colour doesn't inherit, so match the label colour explicitly.
        let fg = if inert {
            FG_SUBTLE
        } else {
            match self.style {
                ButtonStyle::Primary | ButtonStyle::Danger => ON_ACCENT,
                ButtonStyle::DangerOutline => DANGER,
                ButtonStyle::Ghost => FG_MUTED,
                ButtonStyle::Secondary | ButtonStyle::Outline => FG,
            }
        };
        let (px_h, height, gap, text, icon_sz) = self.size.metrics();
        let base = h_flex()
            .id(self.id)
            .role(gpui::Role::Button)
            .aria_label(self.label.clone())
            .flex_shrink_0()
            .gap(gap)
            .items_center()
            .px(if self.tight { rem(8.0) } else { px_h })
            .h(height)
            .rounded_md()
            .text_size(text)
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(fg))
            .when(self.loading, |b| b.child(spinner(SharedString::from(format!("{}-spin", self.id)), px(13.0), fg)))
            .when_some(self.icon.filter(|_| !self.loading), |b, icon| {
                b.child(svg().path(icon).size(icon_sz).flex_shrink_0().text_color(rgb(fg)))
            })
            .child(self.label)
            .map(|b| match self.on_click.filter(|_| !inert) {
                Some(handler) => b.cursor_pointer().on_click(move |ev, window, cx| handler(ev, window, cx)),
                None => b.when(inert, |b| b.cursor_default()),
            });
        // One muted, non-hovering fill for any disabled style; else the style's fill.
        let base = if inert {
            base.bg(rgba(OVERLAY))
        } else {
            match self.style {
                ButtonStyle::Primary => base.bg(rgb(ACCENT)).hover(|s| s.bg(rgb(ACCENT_HOVER))),
                ButtonStyle::Secondary => base.bg(rgba(SELECT)).hover(|s| s.bg(rgba(SELECT_HOVER))),
                ButtonStyle::Ghost => base.hover(|s| s.bg(rgba(OVERLAY)).text_color(rgb(FG))),
                ButtonStyle::Outline => base.border_1().border_color(rgb(BORDER_STRONG)).hover(|s| s.bg(rgba(OVERLAY))),
                ButtonStyle::Danger => base.bg(rgb(DANGER_SOLID)).hover(|s| s.bg(rgb(DANGER_SOLID_HOVER))),
                ButtonStyle::DangerOutline => {
                    base.border_1().border_color(rgba(DANGER_BORDER)).hover(|s| s.bg(rgba(DANGER_SOFT)))
                }
            }
        };
        let base = base.when_some(self.tooltip, |b, t| b.tip(t)).when_some(self.menu, |b, on| {
            b.w_full().justify_center().when(on, |b| b.bg(rgb(ACCENT_HOVER))).active(|s| s.bg(rgb(ACCENT)))
        });
        match self.focus {
            Some(focus) => focus_ring(base).track_focus(&focus).tab_index(0),
            None => base,
        }
    }
}

/// A checkbox: a box that shows a check when on. Set the handler with `on_click`,
/// like [`Button`].
#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    label: Option<SharedString>,
    description: Option<SharedString>,
    focus: Option<FocusHandle>,
    checked: bool,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl Checkbox {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self { id: id.into(), label: None, description: None, focus: None, checked, tooltip: None, on_click: None }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// A muted line under the label.
    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(text.into());
        self
    }

    /// Make it keyboard-focusable (Tab order + focus ring).
    pub fn focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let checked = self.checked;
        let box_el =
            h_flex().size(rem(15.0)).flex_shrink_0().justify_center().items_center().rounded(rem(4.0)).border_1().map(
                |d| {
                    if checked {
                        d.bg(rgb(ACCENT))
                            .border_color(rgb(ACCENT))
                            .child(svg().path("icons/check.svg").size(rem(11.0)).text_color(rgb(ON_ACCENT)))
                    } else {
                        d.border_color(rgb(BORDER_STRONG))
                    }
                },
            );
        let name = self.label.clone().or(self.tooltip.clone());
        let el =
            h_flex()
                .id(self.id)
                .role(gpui::Role::CheckBox)
                .aria_toggled(checked.into())
                .when_some(name, |el, name| el.aria_label(name))
                .gap(rem(8.0))
                .items_start()
                .cursor_pointer()
                .text_size(rem(13.0))
                .text_color(rgb(FG))
                .when_some(self.on_click, |el, handler| el.on_click(move |ev, window, cx| handler(ev, window, cx)))
                .when_some(self.tooltip, |el, t| el.tip(t))
                // Nudged so the box centres on the label's first line.
                .child(div().mt(px(1.0)).child(box_el))
                .when_some(self.label, |el, label| {
                    el.child(v_flex().gap(px(2.0)).child(label).when_some(self.description, |el, d| {
                        el.child(div().text_xs().text_color(rgb(FG_MUTED)).child(d))
                    }))
                });
        match self.focus {
            Some(focus) => focus_ring(el).track_focus(&focus).tab_index(0),
            None => el,
        }
    }
}

/// A radio dot: filled accent ring around a white centre when on.
pub fn radio(on: bool) -> impl IntoElement {
    div().size(rem(15.0)).flex_shrink_0().rounded_full().map(|d| {
        if on {
            d.border(px(4.5)).border_color(rgb(ACCENT)).bg(rgb(ON_ACCENT))
        } else {
            d.border_1().border_color(rgb(BORDER_STRONG))
        }
    })
}

/// A selectable card: radio, title and an optional description below it.
/// Callers add the click and any trailing child.
pub fn radio_card(
    id: impl Into<ElementId>,
    on: bool,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let desc = desc.into();
    h_flex()
        .id(id)
        .items_start()
        .gap(rem(10.0))
        .px(rem(12.0))
        .py(rem(9.0))
        .rounded(rem(8.0))
        .cursor_pointer()
        .map(|el| if on { el.bg(rgba(SELECT)) } else { el.bg(rgba(OVERLAY)).hover(|s| s.bg(rgba(SELECT))) })
        .child(div().mt(px(2.0)).child(radio(on)))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.0))
                .gap(rem(2.0))
                .child(
                    div()
                        .text_size(rem(13.0))
                        .text_color(rgb(FG))
                        .when(on, |el| el.font_weight(FontWeight::MEDIUM))
                        .child(title.into()),
                )
                .when(!desc.is_empty(), |el| {
                    el.child(div().text_xs().text_color(rgb(if on { FG_MUTED } else { FG_SUBTLE })).child(desc))
                }),
        )
}

/// A compact Zed-style switch: an accent track (inset when off) with a
/// sliding thumb. Focusable (Tab-reachable) when given a handle, toggled by
/// click or Enter/Space (gpui synthesizes the click on key press).
pub fn switch<V: 'static>(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    focus: Option<&FocusHandle>,
    on_toggle: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> gpui::Stateful<gpui::Div> {
    let track = h_flex()
        .id(id)
        .role(gpui::Role::Switch)
        .aria_label(label)
        .aria_toggled(on.into())
        .w(rem(28.0))
        .h(rem(16.0))
        .px(px(2.0))
        .flex_shrink_0()
        .items_center()
        .rounded_full()
        .cursor_pointer()
        .bg(rgb(if on { ACCENT } else { INSET }))
        .border_1()
        .border_color(rgb(if on { ACCENT } else { BORDER_STRONG }))
        .when(on, |el| el.justify_end())
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| on_toggle(this, cx)))
        .child(div().size(rem(12.0)).rounded_full().bg(rgb(if on { ON_ACCENT } else { FG_MUTED })));
    match focus {
        Some(focus) => track.track_focus(focus).tab_index(0).focus_visible(|s| s.border_color(rgb(ACCENT_TEXT))),
        None => track,
    }
}

/// The track that holds [`segment`]s.
pub fn segment_track() -> gpui::Div {
    h_flex().w_full().gap(px(2.0)).p(px(2.0)).rounded(rem(7.0)).bg(rgba(OVERLAY))
}

/// The box of one segment; the caller colors it.
pub fn segment(id: impl Into<ElementId>, name: &'static str) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .role(gpui::Role::RadioButton)
        .aria_label(name)
        .flex_1()
        .h(rem(24.0))
        .justify_center()
        .rounded(rem(5.0))
        .cursor_pointer()
        .text_xs()
}

/// One choice of a few, as equal segments in a track (mode pickers). The
/// chosen segment is a raised neutral chip, never accent.
pub fn segmented<V: 'static, T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    chosen: T,
    on_pick: impl Fn(&mut V, T, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> gpui::Div {
    segment_track().children(options.iter().map(|&(value, label)| {
        let on = value == chosen;
        let pick = on_pick.clone();
        segment(SharedString::from(format!("{id}-{label}")), label)
            .map(|el| {
                if on {
                    el.bg(rgba(SELECT)).text_color(rgb(FG)).font_weight(FontWeight::MEDIUM)
                } else {
                    el.text_color(rgb(FG_MUTED)).hover(|s| s.text_color(rgb(FG)))
                }
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| pick(this, value, cx)))
            .child(label)
    }))
}
