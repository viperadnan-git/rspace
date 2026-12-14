//! `Render` for the workspace (the whole two-pane layout).

use super::*;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The UI font size is the rem size: it scales all rem-based text + sizing.
        window.set_rem_size(px(self.ui_font_size()));
        // Restore focus only when it has been lost (e.g. a modal closed) — route it
        // to the active pane. Each pane (and the search field, which lives outside
        // the explorer subtree) owns its focus; `focusable_panes` is the registry
        // the guard consults, so a new pane is added there, not as a special case.
        if self.modal.is_some() || self.prompt.is_some() || self.menu_owns_focus() {
        } else if self.settings.open {
            // Settings inputs own their focus; focus a freshly-opened rclone edit
            // input once, then leave it be (re-focusing each frame would trap it).
            if let Some((_, input)) = self.settings.rclone_edit.clone() {
                let handle = input.read(cx).focus_handle(cx);
                focus_once(&mut self.settings.rclone_edit_focus, &handle, window, cx);
            }
        } else if !self.any_pane_focused(window, cx) {
            // Focus lost (e.g. a modal closed): route to the active pane.
            if self.open_remote(cx).is_some() {
                self.focus_explorer_pane(window, cx);
            } else {
                self.focus_home(window, cx);
            }
        }
        v_flex()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::action_quit))
            .on_action(cx.listener(Self::go_up))
            .on_action(cx.listener(Self::action_back))
            .on_action(cx.listener(Self::action_forward))
            .on_action(cx.listener(Self::reload))
            .on_action(cx.listener(Self::minimize))
            .on_action(cx.listener(Self::zoom))
            .on_action(cx.listener(Self::toggle_fullscreen))
            .on_action(cx.listener(Self::close_settings))
            .on_action(cx.listener(Self::toggle_pane))
            .on_action(cx.listener(Self::toggle_search_action))
            .on_action(cx.listener(Self::edit_path_action))
            .on_action(cx.listener(Self::focus_sidebar))
            .on_action(cx.listener(Self::focus_explorer))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::toggle_preview))
            .on_action(cx.listener(Self::quick_look))
            .on_action(cx.listener(Self::toggle_split))
            .on_action(cx.listener(Self::toggle_palette))
            .on_action(cx.listener(Self::action_add_remote))
            .on_action(cx.listener(Self::action_open_settings))
            .on_action(cx.listener(Self::action_show_keybindings))
            .on_action(cx.listener(Self::action_restart_daemon))
            .on_action(cx.listener(Self::action_uninstall))
            .on_action(cx.listener(Self::check_for_updates))
            .on_action(cx.listener(Self::action_toggle_tasks))
            .on_action(cx.listener(Self::action_toggle_sync))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::zoom_reset))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(|this, a: &ActivateTab, w, cx| this.jump_to_tab(a.0, w, cx)))
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DragResize>, window, cx| {
                let x = f32::from(e.event.position.x);
                let viewport = window.viewport_size();
                match e.drag(cx).0 {
                    ResizeTarget::Sidebar => {
                        let w = px(x.clamp(SIDEBAR_MIN, SIDEBAR_MAX));
                        this.sidebar.update(cx, |s, cx| s.set_width(w, cx));
                    }
                    ResizeTarget::Dock => {
                        // Docked right: width grows as the cursor nears the edge.
                        let from_right = f32::from(viewport.width) - x;
                        let w = px(from_right.clamp(PREVIEW_MIN, PREVIEW_MAX));
                        this.set_dock_width(w, cx);
                    }
                    ResizeTarget::Tasks => {
                        // Docked bottom, above the status bar; the panes keep at least a third.
                        let status = f32::from(rem(STATUS_BAR_H).to_pixels(window.rem_size()));
                        let from_bottom = f32::from(viewport.height) - f32::from(e.event.position.y) - status;
                        let max = (f32::from(viewport.height) * 2.0 / 3.0).max(TASKS_MIN);
                        this.set_tasks_height(px(from_bottom.clamp(TASKS_MIN, max)), cx);
                    }
                    ResizeTarget::PaneSplit => this.resize_split(x, window, cx),
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::persist_pane_widths))
            .size_full()
            .bg(rgb(CANVAS))
            .text_color(rgb(FG))
            .text_sm()
            .child(self.render_title_bar(window, cx))
            .child(
                // Three columns: sidebar | the panes over the Tasks dock | the
                // preview dock.
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .child(self.render_sidebar(window, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .min_h(px(0.0))
                            .child(self.render_explorer(window, cx))
                            .children(self.render_tasks_dock(cx)),
                    )
                    .children(self.render_dock(cx)),
            )
            .child(self.render_status_bar(window, cx))
            .children(self.render_active_menu(cx))
            .when(self.settings.open, |el| el.child(self.render_settings(cx)))
            .children(self.render_modal(cx))
            .child(self.toasts.clone())
    }
}
