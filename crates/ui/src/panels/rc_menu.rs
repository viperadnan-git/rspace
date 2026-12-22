//! The menu opened from rclone's status-bar cell: its health, the speed limit
//! and what to do when it is down. The workspace feeds it an [`RcState`] and
//! acts on the [`RcMenuEvent`]s it emits.

use gpui::{EventEmitter, FontWeight};

use super::*;
use crate::context_menu::{MenuCancel, MenuConfirm, MenuNext, MenuPrev, menu_divider, menu_row};
use crate::daemon::{DownCause, RESTARTS_SOON};
use crate::number_field::NumberCommit;

actions!(rc_menu, [ChoicePrev, ChoiceNext]);

/// The strip's last choice, after the presets.
const CUSTOM: usize = BANDWIDTH.len();

pub(crate) struct RcState {
    pub(crate) health: RcHealth,
    /// "rclone 1.76.1"
    pub(crate) version: SharedString,
    pub(crate) limit: Option<String>,
    /// How fast the running tasks move, once they do.
    pub(crate) rate: Option<String>,
}

impl RcState {
    /// The limit's place in the strip.
    fn choice(&self) -> usize {
        BANDWIDTH.iter().position(|(rate, _)| *rate == self.limit.as_deref()).unwrap_or(CUSTOM)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RcMenuEvent {
    Limit(Option<String>),
    Restart,
    CopyError(String),
    ShowLogs,
    Dismiss,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Limit,
    Restart,
    CopyError,
    Logs,
}

fn rows(health: &RcHealth) -> &'static [Row] {
    match health {
        RcHealth::Up | RcHealth::Unknown => &[Row::Limit, Row::Restart, Row::Logs],
        RcHealth::Restarting => &[Row::Logs],
        RcHealth::Down(..) => &[Row::Restart, Row::CopyError, Row::Logs],
    }
}

pub(crate) struct RcMenu {
    state: RcState,
    selected: Row,
    /// The strip's keyboard cursor; `None` is on the limit in force.
    cursor: Option<usize>,
    /// Custom was picked but not set yet: the limit in force stays on.
    choosing: bool,
    /// The field set the limit, so it stays, even on a preset's value.
    custom: bool,
    field: Entity<NumberField>,
    focus_handle: FocusHandle,
    focused: bool,
}

impl EventEmitter<RcMenuEvent> for RcMenu {}

impl RcMenu {
    /// `mib`: what the custom field starts on.
    pub(crate) fn new(state: RcState, mib: u64, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| custom_limit_field(mib, cx));
        // While custom is only being chosen, a step isn't in force yet.
        cx.subscribe(&field, |this, _, ev, cx| {
            let NumberFieldEvent::Changed(mib) = ev;
            if !this.choosing {
                this.custom = true;
                cx.emit(RcMenuEvent::Limit(Some(custom_rate(*mib))));
            }
        })
        .detach();
        Self {
            state,
            selected: Row::Restart,
            cursor: None,
            choosing: false,
            custom: false,
            field,
            focus_handle: cx.focus_handle(),
            focused: false,
        }
    }

    pub(crate) fn show(&mut self, state: RcState, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }

    /// The strip's choice in force.
    fn choice(&self) -> usize {
        if self.custom { CUSTOM } else { self.state.choice() }
    }

    /// The highlighted row; the chosen one can be missing in the current state.
    fn row(&self) -> Row {
        let rows = rows(&self.state.health);
        [self.selected, Row::Restart].into_iter().find(|r| rows.contains(r)).unwrap_or(rows[0])
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rows = rows(&self.state.health);
        let at = rows.iter().position(|r| *r == self.row()).unwrap_or(0);
        self.selected = rows[(at + if forward { 1 } else { rows.len() - 1 }) % rows.len()];
        self.cursor = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn step_choice(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.row() == Row::Limit {
            let at = self.cursor.unwrap_or(self.choice());
            self.cursor = Some(if forward { (at + 1).min(CUSTOM) } else { at.saturating_sub(1) });
            cx.notify();
        }
    }

    fn confirm(&mut self, _: &MenuConfirm, window: &mut Window, cx: &mut Context<Self>) {
        match self.row() {
            Row::Limit => self.choose(self.cursor.unwrap_or(self.choice()), window, cx),
            row => self.run(row, cx),
        }
    }

    fn run(&mut self, row: Row, cx: &mut Context<Self>) {
        match (row, &self.state.health) {
            (Row::Restart, _) => cx.emit(RcMenuEvent::Restart),
            (Row::CopyError, RcHealth::Down(_, e)) => cx.emit(RcMenuEvent::CopyError(e.clone())),
            (Row::Logs, _) => cx.emit(RcMenuEvent::ShowLogs),
            (Row::CopyError | Row::Limit, _) => {}
        }
    }

    fn choose(&mut self, choice: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Row::Limit;
        self.cursor = Some(choice);
        self.choosing = choice == CUSTOM && self.choice() != CUSTOM;
        match BANDWIDTH.get(choice) {
            Some((rate, _)) => {
                self.custom = false;
                self.focus_handle.focus(window, cx);
                cx.emit(RcMenuEvent::Limit(rate.map(Into::into)));
            }
            None => self.field.update(cx, |field, cx| field.edit(window, cx)),
        }
        cx.notify();
    }

    /// Put the typed limit in force.
    fn set_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing = false;
        self.cursor = None;
        self.focus_handle.focus(window, cx);
        self.field.update(cx, |field, cx| field.commit(&NumberCommit, window, cx));
        cx.notify();
    }

    /// Out of the field first, then out of the menu.
    fn cancel(&mut self, _: &MenuCancel, window: &mut Window, cx: &mut Context<Self>) {
        if !self.choosing && !self.field.focus_handle(cx).contains_focused(window, cx) {
            cx.emit(RcMenuEvent::Dismiss);
            return;
        }
        self.choosing = false;
        self.cursor = None;
        self.field.update(cx, |field, cx| field.set_value(field.value(), cx));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn header(&self) -> impl IntoElement {
        let alert = || glyph("icons/circle_alert.svg", 15.0, DANGER).into_any_element();
        let dot = |color| status_dot(color).size(rem(7.0)).into_any_element();
        let (mark, title, status): (AnyElement, SharedString, _) = match &self.state.health {
            RcHealth::Up => (dot(SUCCESS), self.state.version.clone(), "Connected"),
            RcHealth::Unknown => (dot(FG_SUBTLE), self.state.version.clone(), "Connecting\u{2026}"),
            RcHealth::Restarting => {
                let spin = spinner("rc-menu-spin", px(12.0), FG_MUTED).into_any_element();
                (spin, "Restarting rclone\u{2026}".into(), "")
            }
            RcHealth::Down(DownCause::Stopped, _) => (alert(), "rclone stopped".into(), ""),
            RcHealth::Down(DownCause::RestartFailed, _) => (alert(), "Couldn\u{2019}t restart rclone".into(), ""),
            RcHealth::Down(DownCause::Unreachable, _) => (alert(), "rclone isn\u{2019}t responding".into(), ""),
        };
        h_flex()
            .h(rem(32.0))
            .px(rem(8.0))
            .gap(rem(8.0))
            .child(h_flex().w(rem(15.0)).flex_shrink_0().justify_center().child(mark))
            .child(div().flex_1().min_w(px(0.0)).truncate().font_weight(FontWeight::MEDIUM).child(title))
            .child(div().flex_shrink_0().text_xs().text_color(rgb(FG_SUBTLE)).child(status))
    }

    fn limit(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on_row = self.row() == Row::Limit;
        let chosen = self.choice();
        let labels = BANDWIDTH.iter().map(|(rate, label)| (rate.map_or("None", |r| r.trim_end_matches('M')), *label));
        let segments = labels.chain([("Custom", "Custom")]).enumerate().map(|(i, (label, name))| {
            let lit = (i == CUSTOM && self.choosing) || (on_row && self.cursor.unwrap_or(chosen) == i);
            segment(("rc-limit", i), name)
                .aria_toggled((i == chosen).into())
                .when(i == CUSTOM, |el| el.flex_grow(1.35))
                .map(|el| {
                    if i == chosen {
                        let fill = if lit { SELECT_HOVER } else { SELECT };
                        el.bg(rgba(fill)).text_color(rgb(FG)).font_weight(FontWeight::MEDIUM)
                    } else {
                        el.text_color(rgb(if lit { FG } else { FG_MUTED }))
                            .when(lit, |el| el.bg(rgba(OVERLAY)))
                            .hover(|s| s.bg(rgba(OVERLAY)).text_color(rgb(FG)))
                    }
                })
                .active(|s| s.bg(rgba(SELECT_HOVER)))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.choose(i, window, cx)))
                .child(label)
        });
        let strip = segment_track()
            .id("rc-limits")
            .role(gpui::Role::RadioGroup)
            .aria_label("Speed limit")
            .debug_selector(|| "rc-segments".into())
            .children(segments);
        let unset = self.state.limit != Some(custom_rate(self.field.read(cx).typed(cx)));
        v_flex()
            .px(rem(8.0))
            .pt(rem(4.0))
            .pb(rem(6.0))
            .gap(rem(6.0))
            .child(h_flex().justify_between().text_xs().text_color(rgb(FG_MUTED)).child("Speed limit, MiB/s").children(
                self.state.rate.as_ref().map(|rate| div().text_color(rgb(ACCENT_TEXT)).child(format!("{rate} now"))),
            ))
            .child(strip)
            .when(self.choosing || chosen == CUSTOM, |el| {
                el.child(
                    h_flex()
                        .debug_selector(|| "rc-field".into())
                        .gap(rem(6.0))
                        .capture_action(cx.listener(|this, _: &NumberCommit, window, cx| {
                            cx.stop_propagation();
                            this.set_custom(window, cx);
                        }))
                        .child(div().flex_1().min_w(px(0.0)).child(self.field.clone()))
                        .when(unset, |el| {
                            el.child(
                                Button::new("rc-limit-set", "Set", ButtonStyle::Primary).on_click(
                                    cx.listener(|this, _: &ClickEvent, window, cx| this.set_custom(window, cx)),
                                ),
                            )
                        }),
                )
            })
    }

    /// What is wrong and, when something can be done about it, the button for it.
    fn trouble(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (text, down) = match &self.state.health {
            RcHealth::Up | RcHealth::Unknown => return None,
            RcHealth::Restarting => ("Your mounts come back when it\u{2019}s ready.", None),
            RcHealth::Down(DownCause::Stopped, e) => (RESTARTS_SOON, Some((e, "Restart now"))),
            RcHealth::Down(DownCause::RestartFailed, e) => {
                ("Files and mounts won\u{2019}t work until it\u{2019}s running.", Some((e, "Try again")))
            }
            RcHealth::Down(DownCause::Unreachable, e) => {
                ("Files and mounts won\u{2019}t work until it answers.", Some((e, "Restart now")))
            }
        };
        Some(
            v_flex()
                .px(rem(8.0))
                .pb(rem(8.0))
                .gap(rem(8.0))
                .text_xs()
                .text_color(rgb(FG_MUTED))
                .child(div().w_full().child(text))
                .when_some(down, |el, (error, button)| {
                    el.child(
                        div()
                            .debug_selector(|| "rc-error".into())
                            .w_full()
                            .font_family(MONO_FONT)
                            .text_size(rem(11.0))
                            .child(error.clone()),
                    )
                    .child(
                        Button::new("rc-menu-restart", button, ButtonStyle::Primary)
                            .in_menu(self.row() == Row::Restart)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.run(Row::Restart, cx))),
                    )
                }),
        )
    }

    fn item(&self, row: Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (id, label, icon): (_, SharedString, _) = match row {
            Row::CopyError => ("rc-copy-error", "Copy error".into(), "icons/copy.svg"),
            Row::Logs => (
                "rc-logs",
                crate::SHOW_IN_FILE_MANAGER.replacen("Show", "Show logs", 1).into(),
                "icons/folder_open.svg",
            ),
            Row::Restart | Row::Limit => ("rc-restart", "Restart rclone".into(), "icons/refresh.svg"),
        };
        menu_row(id, label.clone(), self.row() == row)
            .role(gpui::Role::MenuItem)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.selected != row {
                    this.selected = row;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.run(row, cx)))
            .child(glyph(icon, 15.0, FG_MUTED))
            .child(label)
    }
}

impl Render for RcMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        focus_once(&mut self.focused, &self.focus_handle, window, cx);
        let rows = rows(&self.state.health);
        // The field goes with its row; the keyboard must not go with it.
        if !rows.contains(&Row::Limit) && self.field.focus_handle(cx).contains_focused(window, cx) {
            self.choosing = false;
            self.focus_handle.focus(window, cx);
        }
        let down = matches!(self.state.health, RcHealth::Down(..));
        // The limit and, while down, the restart button are drawn above the rows.
        let items = rows.iter().filter(|r| **r != Row::Limit && !(down && **r == Row::Restart));
        v_flex()
            .debug_selector(|| "rc-menu".into())
            .key_context("Menu RcMenu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &MenuNext, window, cx| this.step(true, window, cx)))
            .on_action(cx.listener(|this, _: &MenuPrev, window, cx| this.step(false, window, cx)))
            .on_action(cx.listener(|this, _: &ChoiceNext, _, cx| this.step_choice(true, cx)))
            .on_action(cx.listener(|this, _: &ChoicePrev, _, cx| this.step_choice(false, cx)))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .occlude()
            .w(rem(264.0))
            .p(rem(4.0))
            .map(menu_chrome)
            .text_size(rem(14.0))
            .text_color(rgb(FG))
            .on_mouse_down_out(cx.listener(|_, _: &MouseDownEvent, _, cx| cx.emit(RcMenuEvent::Dismiss)))
            .child(self.header())
            .children(self.trouble(cx))
            .when(rows.contains(&Row::Limit), |el| el.child(menu_divider()).child(self.limit(cx)))
            .child(menu_divider())
            .children(items.map(|row| self.item(*row, cx)).collect::<Vec<_>>())
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    const ERROR: &str = "rc request: error sending request for url (http://127.0.0.1:50217/rc/noop)";

    fn state(health: RcHealth, limit: Option<&str>) -> RcState {
        RcState { health, version: "rclone 1.76.1".into(), limit: limit.map(Into::into), rate: Some("9.8 MB/s".into()) }
    }

    type Events = Rc<RefCell<Vec<RcMenuEvent>>>;

    /// The menu with the app's keys, applying the limits it asks for.
    fn open(state: RcState, cx: &mut TestAppContext) -> (Entity<RcMenu>, Events, &mut VisualTestContext) {
        cx.update(|cx| {
            crate::text_input::bind_keys(cx);
            let keys: Vec<_> = crate::keymap::commands(cx).into_iter().flat_map(|c| c.bindings).collect();
            cx.bind_keys(keys);
        });
        let (menu, cx) = cx.add_window_view(|_, cx| RcMenu::new(state, 5, cx));
        let events = Events::default();
        let log = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&menu, move |menu, event, cx| {
                if let RcMenuEvent::Limit(rate) = event {
                    menu.update(cx, |menu, _| menu.state.limit = rate.clone());
                }
                log.borrow_mut().push(event.clone());
            })
            .detach();
        });
        cx.run_until_parked();
        (menu, events, cx)
    }

    fn limit(rate: &str) -> RcMenuEvent {
        RcMenuEvent::Limit(Some(rate.into()))
    }

    #[gpui::test]
    fn a_custom_limit_waits_for_enter(cx: &mut TestAppContext) {
        let (menu, events, cx) = open(state(RcHealth::Up, Some("10M")), cx);
        // Up to the strip, right past 50 to Custom, and into the field.
        cx.simulate_keystrokes("up right right enter");
        cx.simulate_input("250");
        assert!(events.borrow().is_empty(), "10 stays on while typing");
        cx.simulate_keystrokes("enter");
        assert_eq!(events.take(), [limit("250M")]);
        assert!(!menu.read_with(cx, |m, _| m.choosing));
        // Now in force: a step applies at once, like in Settings.
        cx.update(|_, cx| menu.update(cx, |m, cx| m.field.update(cx, |f, cx| f.step_by(1, cx))));
        assert_eq!(events.take(), [limit("251M")]);
        cx.simulate_keystrokes("left enter");
        assert_eq!(events.take(), [limit("50M")]);
    }

    #[gpui::test]
    fn a_step_onto_a_preset_keeps_the_field(cx: &mut TestAppContext) {
        let (menu, events, cx) = open(state(RcHealth::Up, Some("11M")), cx);
        menu.update(cx, |m, cx| m.field.update(cx, |f, cx| f.set_value(11, cx)));
        let step = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| menu.update(cx, |m, cx| m.field.update(cx, |f, cx| f.step_by(-1, cx))));
            cx.run_until_parked();
            assert!(cx.debug_bounds("rc-field").is_some());
        };
        step(cx);
        step(cx);
        assert_eq!(events.take(), [limit("10M"), limit("9M")]);
    }

    #[gpui::test]
    fn the_keyboard_outlives_the_field(cx: &mut TestAppContext) {
        let (menu, events, cx) = open(state(RcHealth::Up, None), cx);
        cx.simulate_keystrokes("up right right right right enter");
        menu.update(cx, |m, cx| m.show(state(RcHealth::Down(DownCause::Stopped, ERROR.into()), None), cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        assert_eq!(events.take(), [RcMenuEvent::Dismiss]);
    }

    #[gpui::test]
    fn escape_leaves_the_field_then_the_menu(cx: &mut TestAppContext) {
        let (menu, events, cx) = open(state(RcHealth::Up, None), cx);
        cx.simulate_keystrokes("up right right right right enter");
        cx.simulate_input("9");
        cx.simulate_keystrokes("escape");
        assert!(events.borrow().is_empty() && !menu.read_with(cx, |m, _| m.choosing));
        cx.simulate_keystrokes("escape");
        assert_eq!(events.take(), [RcMenuEvent::Dismiss]);
    }

    #[gpui::test]
    fn enter_restarts_and_the_rows_follow_the_health(cx: &mut TestAppContext) {
        let (menu, events, cx) = open(state(RcHealth::Down(DownCause::Stopped, ERROR.into()), None), cx);
        cx.simulate_keystrokes("enter down enter down enter");
        assert_eq!(events.take(), [RcMenuEvent::Restart, RcMenuEvent::CopyError(ERROR.into()), RcMenuEvent::ShowLogs]);
        cx.simulate_keystrokes("down");
        menu.update(cx, |m, cx| m.show(state(RcHealth::Restarting, None), cx));
        assert_eq!(menu.read_with(cx, |m, _| m.row()), Row::Logs, "nothing to restart meanwhile");
        menu.update(cx, |m, cx| m.show(state(RcHealth::Up, None), cx));
        assert_eq!(menu.read_with(cx, |m, _| m.row()), Row::Restart);
    }

    #[gpui::test]
    fn every_state_fits(cx: &mut TestAppContext) {
        let (menu, _, cx) = open(state(RcHealth::Up, Some("9999M")), cx);
        let down = |cause| RcHealth::Down(cause, ERROR.into());
        let (strip, field, error) = ("rc-segments", "rc-field", "rc-error");
        for (health, limit, parts) in [
            (RcHealth::Up, None, vec![strip]),
            (RcHealth::Up, Some("9999M"), vec![strip, field]),
            (RcHealth::Unknown, Some("1G"), vec![strip, field]),
            (RcHealth::Restarting, None, vec![]),
            (down(DownCause::Stopped), None, vec![error]),
            (down(DownCause::RestartFailed), None, vec![error]),
            (down(DownCause::Unreachable), None, vec![error]),
        ] {
            menu.update(cx, |m, cx| m.show(state(health, limit), cx));
            cx.run_until_parked();
            let menu = cx.debug_bounds("rc-menu").unwrap();
            for part in parts {
                let at = cx.debug_bounds(part).unwrap();
                assert!(at.left() >= menu.left() + px(12.0) && at.right() <= menu.right() - px(12.0), "{part}: {at:?}");
                assert!(at.bottom() < menu.bottom());
                assert!(part != error || at.size.height > px(20.0), "the error wraps");
            }
        }
    }
}
