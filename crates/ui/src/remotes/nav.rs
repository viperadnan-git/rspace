//! Keyboard navigation and focus cycling for the remote dialog (see [`super`]).

use super::schema::{self, Control};
use super::*;

impl RemoteConfigModal {
    pub(crate) fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_focus(1, window, cx);
    }

    pub(crate) fn focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_focus(-1, window, cx);
    }

    /// The focus stops for one option: its text input, or its switch, choice
    /// group or list (plus the typed value of a choice group set to "Other").
    fn option_stops(&self, opt: &RemoteOption, provider: Option<&str>, cx: &App) -> Vec<gpui::FocusHandle> {
        let input = self.input(&opt.name).map(|i| i.read(cx).focus_handle(cx));
        let control = self.control_focus.get(&opt.name).cloned();
        match schema::control(opt, provider) {
            Control::Text | Control::Suggest => input.into_iter().collect(),
            Control::Choices if self.other.contains(&opt.name) => control.into_iter().chain(input).collect(),
            Control::Choices | Control::Combo | Control::Switch => control.into_iter().collect(),
        }
    }

    /// Tab / Shift-Tab through every focusable control in the dialog, in visual
    /// order. `window.focus_next` traverses the whole window (background panes
    /// included), so the modal drives its own contained cycle.
    fn cycle_focus(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self.provider(cx);
        let provider = provider.as_deref();
        let mut handles: Vec<gpui::FocusHandle> = Vec::new();
        match self.phase {
            Phase::Form => {
                if self.mode == ConfigMode::Add {
                    handles.push(self.name.read(cx).focus_handle(cx));
                }
                for opt in self.shown_options(false, cx) {
                    handles.extend(self.option_stops(&opt, provider, cx));
                }
                let advanced = self.shown_options(true, cx);
                if !advanced.is_empty() {
                    handles.push(self.advanced_focus.clone());
                    if self.show_advanced {
                        for opt in &advanced {
                            handles.extend(self.option_stops(opt, provider, cx));
                        }
                    }
                }
                if self.mode == ConfigMode::Add {
                    handles.push(self.back_focus.clone());
                }
                handles.push(self.cancel_focus.clone());
                handles.push(self.primary_focus.clone());
                handles.push(self.close_focus.clone());
            }
            Phase::Question => {
                if let Some(q) = self.question.clone() {
                    handles.extend(self.option_stops(&q, provider, cx));
                }
                handles.push(self.cancel_focus.clone());
                handles.push(self.primary_focus.clone());
                handles.push(self.close_focus.clone());
            }
            Phase::PickType | Phase::Busy => return,
        }
        let current = handles.iter().position(|h| h.is_focused(window));
        let next = match current {
            Some(i) => (i as i32 + delta).rem_euclid(handles.len() as i32) as usize,
            None => 0,
        };
        handles[next].focus(window, cx);
        cx.notify();
    }

    pub(crate) fn config_next(&mut self, _: &ConfigNext, window: &mut Window, cx: &mut Context<Self>) {
        self.config_nav(1, window, cx);
    }

    pub(crate) fn config_prev(&mut self, _: &ConfigPrev, window: &mut Window, cx: &mut Context<Self>) {
        self.config_nav(-1, window, cx);
    }

    /// The option (form field or mid-flow question) by name.
    fn option_named(&self, name: &str) -> Option<RemoteOption> {
        match &self.question {
            Some(q) if self.phase == Phase::Question && q.name == name => Some(q.clone()),
            _ => self.options.iter().find(|o| o.name == name).cloned(),
        }
    }

    /// The option whose switch, choice group or list has focus.
    fn focused_control(&self, window: &Window) -> Option<RemoteOption> {
        let (name, _) = self.control_focus.iter().find(|(_, h)| h.is_focused(window))?;
        self.option_named(name)
    }

    /// Up/Down: move through the picker, an open list, or a focused choice group.
    fn config_nav(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let step = |cur: usize, len: usize| (cur.min(len - 1) as i32 + delta).rem_euclid(len as i32) as usize;
        if self.phase == Phase::PickType {
            let (tiles, list) = self.filtered_backends(cx);
            let len = tiles.len() + list.len();
            if len == 0 {
                return;
            }
            self.picker_sel = step(self.picker_sel, len);
            // Scroll children: the tiles block and a heading, then one per type.
            let item = match tiles.len() {
                0 => 1 + self.picker_sel,
                n if self.picker_sel < n => 0,
                n => 2 + self.picker_sel - n,
            };
            self.picker_scroll.scroll_to_item(item);
            cx.notify();
            return;
        }
        let provider = self.provider(cx);
        if let Some(opt) = self.combo.clone().and_then(|n| self.option_named(&n)) {
            let len = self.combo_matches(&opt, provider.as_deref(), cx).len();
            if len > 0 {
                self.combo_sel = step(self.combo_sel, len);
                self.combo_scroll.scroll_to_item(self.combo_sel);
                cx.notify();
            }
            return;
        }
        let Some(opt) = self.focused_control(window) else { return };
        if schema::control(&opt, provider.as_deref()) != Control::Choices {
            return;
        }
        let values: Vec<String> =
            schema::examples(&opt, provider.as_deref()).into_iter().map(|e| e.value.clone()).collect();
        let current = self.value(&opt, cx);
        let at = values.iter().position(|v| *v == current).unwrap_or(0);
        self.choose(&opt.name, values[step(at, values.len())].clone(), cx);
    }

    pub(crate) fn config_confirm(&mut self, _: &ConfigConfirm, window: &mut Window, cx: &mut Context<Self>) {
        let provider = self.provider(cx);
        if let Some(opt) = self.combo.clone().and_then(|n| self.option_named(&n)) {
            let matches = self.combo_matches(&opt, provider.as_deref(), cx);
            if let Some(m) = matches.get(self.combo_sel.min(matches.len().saturating_sub(1))) {
                let value = m.value.clone();
                self.choose(&opt.name, value, cx);
                if let Some(focus) = self.control_focus.get(&opt.name) {
                    focus.focus(window, cx);
                }
            }
            return;
        }
        if let Some(opt) = self.focused_control(window)
            && schema::control(&opt, provider.as_deref()) == Control::Combo
        {
            self.toggle_combo(&opt.name, window, cx);
            return;
        }
        match self.phase {
            Phase::PickType => {
                let (tiles, list) = self.filtered_backends(cx);
                let all: Vec<&Backend> = tiles.iter().chain(&list).collect();
                if let Some(b) = all.get(self.picker_sel.min(all.len().saturating_sub(1))) {
                    self.pick_backend(b.kind.clone(), cx);
                }
            }
            Phase::Form => self.submit_config(cx),
            Phase::Question => self.answer_question(cx),
            Phase::Busy => {}
        }
    }
}
