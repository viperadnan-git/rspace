//! The one focusable primitive every menu renders through, so keyboard
//! navigation belongs to the component (Zed's `ContextMenu`).
//!
//! Callers describe rows with [`MenuSpec`]; this owns the focus handle, the
//! selected row, and the bindings under the `Menu` key context.

use std::rc::Rc;

use gpui::{DismissEvent, EventEmitter, FocusHandle, Focusable};

use super::*;
use crate::keybindings::binding_label;

actions!(menu, [MenuNext, MenuPrev, MenuConfirm, MenuCancel]);

/// A handler bound to a menu row; runs against the workspace when chosen.
pub(crate) type MenuAction = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub(crate) enum MenuRow {
    Item {
        id: gpui::ElementId,
        label: SharedString,
        /// An icon, `Radio(on)` for one choice of a set, or `Check(on)` for a toggle.
        mark: MenuMark,
        danger: bool,
        /// Shown with the key it's bound to, looked up when the menu renders.
        shortcut: Option<Box<dyn gpui::Action>>,
        action: MenuAction,
    },
    /// A small heading over the rows that follow.
    Label(SharedString),
    Separator,
}

pub(crate) enum MenuMark {
    Icon(&'static str),
    Radio(bool),
    Toggle(bool),
}

impl MenuRow {
    fn is_item(&self) -> bool {
        self.id().is_some()
    }

    fn id(&self) -> Option<&gpui::ElementId> {
        match self {
            MenuRow::Item { id, .. } => Some(id),
            MenuRow::Label(_) | MenuRow::Separator => None,
        }
    }
}

/// A non-selectable block above the rows: what the menu acts on, or the
/// daemon's status (with a coloured dot).
pub(crate) struct MenuHeader {
    pub(crate) dot: Option<u32>,
    pub(crate) title: SharedString,
    pub(crate) subtitle: SharedString,
    pub(crate) error: Option<SharedString>,
}

/// A declarative context menu, built fluently. Rows stay data rather than
/// pre-rendered elements, so callers compose from the live selection while
/// [`ContextMenu`] owns styling, selection and keys.
#[derive(Default)]
pub(crate) struct MenuSpec {
    pub(crate) rows: Vec<MenuRow>,
    pub(crate) header: Option<MenuHeader>,
}

impl MenuSpec {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn row(
        mut self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<SharedString>,
        mark: MenuMark,
        danger: bool,
        action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        self.rows.push(MenuRow::Item {
            id: id.into(),
            label: label.into(),
            mark,
            danger,
            shortcut: None,
            action: Rc::new(action),
        });
        self
    }

    /// One choice of a set, shown with a radio dot.
    pub(crate) fn radio(
        self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<SharedString>,
        on: bool,
        action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        self.row(id, label, MenuMark::Radio(on), false, action)
    }

    /// A setting turned on or off, shown as a switch icon.
    pub(crate) fn toggle(
        self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<SharedString>,
        on: bool,
        action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        self.row(id, label, MenuMark::Toggle(on), false, action)
    }

    /// Show the key bound to `action` beside the last row.
    pub(crate) fn keyed(mut self, action: impl gpui::Action) -> Self {
        if let Some(MenuRow::Item { shortcut, .. }) = self.rows.last_mut() {
            *shortcut = Some(Box::new(action));
        }
        self
    }

    pub(crate) fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.rows.push(MenuRow::Label(text.into()));
        self
    }

    pub(crate) fn item(
        self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<SharedString>,
        icon: &'static str,
        action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        self.row(id, label, MenuMark::Icon(icon), false, action)
    }

    pub(crate) fn danger(
        self,
        id: impl Into<gpui::ElementId>,
        label: impl Into<SharedString>,
        icon: &'static str,
        action: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        self.row(id, label, MenuMark::Icon(icon), true, action)
    }

    pub(crate) fn header(mut self, header: MenuHeader) -> Self {
        self.header = Some(header);
        self
    }

    /// Append `f`'s rows only when `cond` holds — the conditional-row primitive.
    pub(crate) fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }

    /// A group boundary, drawn as a divider only when both sides have items, so
    /// callers add one between optional groups without tracking which emitted.
    pub(crate) fn separator(mut self) -> Self {
        self.rows.push(MenuRow::Separator);
        self
    }
}

pub(crate) struct ContextMenu {
    workspace: WeakEntity<Workspace>,
    header: Option<MenuHeader>,
    rows: Vec<MenuRow>,
    /// Index into `rows` of the highlighted item; `None` until the user moves.
    selected: Option<usize>,
    focus_handle: FocusHandle,
    focused: bool,
}

impl EventEmitter<DismissEvent> for ContextMenu {}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ContextMenu {
    pub(crate) fn new(spec: MenuSpec, workspace: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        // Open on the first item, per the ARIA menu-button pattern: focus
        // belongs on a row, not the container.
        let selected = spec.rows.iter().position(MenuRow::is_item);
        Self {
            workspace,
            header: spec.header,
            rows: spec.rows,
            selected,
            focus_handle: cx.focus_handle(),
            focused: false,
        }
    }

    /// Show `spec` instead, while open; the highlight stays on its item, or goes
    /// back to the first if that is gone.
    pub(crate) fn update_spec(&mut self, spec: MenuSpec, cx: &mut Context<Self>) {
        let selected = self.selected.and_then(|i| self.rows.get(i)).and_then(MenuRow::id);
        self.selected = spec
            .rows
            .iter()
            .position(|r| selected.is_some() && r.id() == selected)
            .or_else(|| spec.rows.iter().position(MenuRow::is_item));
        self.header = spec.header;
        self.rows = spec.rows;
        cx.notify();
    }

    /// Indices of the selectable rows, in display order (separators skipped).
    fn item_indices(&self) -> Vec<usize> {
        self.rows.iter().enumerate().filter(|(_, r)| r.is_item()).map(|(i, _)| i).collect()
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let items = self.item_indices();
        if items.is_empty() {
            return;
        }
        let at = self.selected.and_then(|s| items.iter().position(|&i| i == s));
        let next = match (at, forward) {
            (Some(p), true) => (p + 1) % items.len(),
            (Some(p), false) => (p + items.len() - 1) % items.len(),
            (None, true) => 0,
            (None, false) => items.len() - 1,
        };
        self.selected = Some(items[next]);
        cx.notify();
    }

    fn select_next(&mut self, _: &MenuNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(true, cx);
    }

    fn select_prev(&mut self, _: &MenuPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(false, cx);
    }

    fn cancel(&mut self, _: &MenuCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn confirm(&mut self, _: &MenuConfirm, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.selected.and_then(|i| self.action_at(i)) else {
            return;
        };
        self.run(action, window, cx);
    }

    fn action_at(&self, index: usize) -> Option<MenuAction> {
        match self.rows.get(index) {
            Some(MenuRow::Item { action, .. }) => Some(action.clone()),
            _ => None,
        }
    }

    /// Run a row's action against the workspace, then dismiss.
    fn run(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.update(cx, |ws, cx| action(ws, window, cx)).ok();
        cx.emit(DismissEvent);
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The openers have no `Window`, so focus is claimed here — once, or it
        // would trap focus every frame.
        focus_once(&mut self.focused, &self.focus_handle, window, cx);

        // Resolve separators structurally: a boundary becomes a divider only with
        // an item on both sides, so one never leads, trails, or doubles up no
        // matter which conditional groups are empty.
        let mut items: Vec<AnyElement> = Vec::with_capacity(self.rows.len() + 2);
        if let Some(h) = &self.header {
            items.push(
                v_flex()
                    .w_full()
                    .px(rem(8.0))
                    .pt(rem(6.0))
                    .pb(rem(8.0))
                    .mb(rem(4.0))
                    .gap(px(2.0))
                    .border_b_1()
                    .border_color(rgb(SEPARATOR_ELEVATED))
                    .child(
                        h_flex().gap(rem(8.0)).min_w(px(0.0)).when_some(h.dot, |el, c| el.child(status_dot(c))).child(
                            div()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                // Middle, so a long file name keeps its extension.
                                .text_ellipsis_middle()
                                .text_color(rgb(FG))
                                .child(h.title.clone()),
                        ),
                    )
                    .when(!h.subtitle.is_empty(), |el| {
                        el.child(
                            div()
                                .when(h.dot.is_some(), |el| el.pl(rem(14.0)))
                                .text_xs()
                                .text_color(rgb(FG_SUBTLE))
                                .child(h.subtitle.clone()),
                        )
                    })
                    .when_some(h.error.clone(), |el, e| el.child(div().text_xs().text_color(rgb(DANGER)).child(e)))
                    .into_any_element(),
            );
        }
        let os = cx.platform_info().os;
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        let divider = || div().my(rem(4.0)).h(px(1.0)).bg(rgb(BORDER)).into_any_element();
        // A separator draws only between rows (never first, last, or doubled).
        let (mut any_row, mut pending_divider) = (false, false);
        for (index, row) in self.rows.iter().enumerate() {
            match row {
                MenuRow::Separator => pending_divider = any_row,
                MenuRow::Label(text) => {
                    if std::mem::take(&mut pending_divider) {
                        items.push(divider());
                    }
                    items.push(
                        div()
                            .px(rem(8.0))
                            .pt(rem(4.0))
                            .pb(rem(2.0))
                            .text_xs()
                            .text_color(rgb(FG_SUBTLE))
                            .child(text.clone())
                            .into_any_element(),
                    );
                }
                MenuRow::Item { id, label, mark, danger, shortcut, action } => {
                    if std::mem::take(&mut pending_divider) {
                        items.push(divider());
                    }
                    any_row = true;
                    let (text, icon_color) = if *danger { (DANGER, DANGER) } else { (FG, FG_MUTED) };
                    let keys = shortcut
                        .as_ref()
                        .and_then(|a| keymap.bindings_for_action(a.as_ref()).last().map(|b| binding_label(b, os)));
                    let icon = |path: &'static str, color: u32| {
                        svg().path(path).size(rem(15.0)).flex_shrink_0().text_color(rgb(color)).into_any_element()
                    };
                    let (role, toggled, mark_el) = match mark {
                        MenuMark::Icon(path) => (gpui::Role::MenuItem, None, icon(path, icon_color)),
                        MenuMark::Radio(on) => (gpui::Role::MenuItemRadio, Some(*on), radio(*on).into_any_element()),
                        MenuMark::Toggle(true) => {
                            (gpui::Role::MenuItemCheckBox, Some(true), icon("icons/toggle_right.svg", ACCENT_TEXT))
                        }
                        MenuMark::Toggle(false) => {
                            (gpui::Role::MenuItemCheckBox, Some(false), icon("icons/toggle_left.svg", icon_color))
                        }
                    };
                    let action = action.clone();
                    items.push(
                        h_flex()
                            .id(id.clone())
                            .role(role)
                            .when_some(toggled, |el, on| el.aria_toggled(on.into()))
                            .aria_label(label.clone())
                            .w_full()
                            .h(rem(26.0))
                            .gap(rem(8.0))
                            .px(rem(8.0))
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(rgb(text))
                            .when(self.selected == Some(index), |el| el.bg(rgba(SELECT)))
                            .hover(|s| s.bg(rgba(OVERLAY)))
                            // Keep the keyboard cursor with the pointer.
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered && this.selected != Some(index) {
                                    this.selected = Some(index);
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.run(action.clone(), window, cx);
                            }))
                            .child(mark_el)
                            .child(div().flex_1().min_w(px(0.0)).truncate().child(label.clone()))
                            .when_some(keys, |el, k| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(rgb(if *danger { DANGER } else { FG_SUBTLE }))
                                        .when(*danger, |d| d.opacity(0.7))
                                        .child(k),
                                )
                            })
                            .into_any_element(),
                    );
                }
            }
        }
        drop(keymap);

        v_flex()
            .key_context("Menu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .occlude()
            .min_w(rem(220.0))
            // A long name in the header truncates instead of widening the menu.
            .max_w(rem(300.0))
            .p(rem(4.0))
            .map(menu_chrome)
            .text_color(rgb(FG))
            .on_mouse_down_out(cx.listener(|_, _: &MouseDownEvent, _, cx| cx.emit(DismissEvent)))
            .children(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn an_open_menu_keeps_its_highlight_when_updated(cx: &mut gpui::TestAppContext) {
        let spec = |ids: &[&'static str]| {
            ids.iter().fold(MenuSpec::new().label("rclone"), |m, id| m.item(*id, *id, "icons/x.svg", |_, _, _| {}))
        };
        let menu =
            cx.new(|cx| ContextMenu::new(spec(&["reconnect", "restart", "logs"]), WeakEntity::new_invalid(), cx));
        menu.update(cx, |menu, cx| {
            menu.step(false, cx);
            menu.update_spec(spec(&["reconnect", "logs"]), cx);
            assert_eq!(menu.selected, Some(2), "still on logs");
            menu.update_spec(spec(&["reconnect"]), cx);
            assert_eq!(menu.selected, Some(1), "logs is gone");
        });
    }
}
