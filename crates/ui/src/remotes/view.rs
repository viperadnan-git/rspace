//! The add/edit-remote dialog's frame, storage picker and sign-in page (see
//! [`super`]); the settings form is in [`super::form`].

use gpui::{HighlightStyle, StyledText};

use super::*;

/// Dialog size; the body scrolls and the footer stays put.
const DIALOG_W: f32 = 680.0;
const DIALOG_H: f32 = 560.0;

impl Render for RemoteConfigModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.focus_primary(window, cx);
        let body = match self.phase {
            Phase::Busy => match self.auth_url.clone() {
                Some(url) => self.sign_in(url, cx).into_any_element(),
                None => div().flex_1().child(loading_view()).into_any_element(),
            },
            Phase::PickType => self.config_picker(cx).into_any_element(),
            Phase::Form => self.config_form(cx).into_any_element(),
            Phase::Question => self.config_question(cx).into_any_element(),
        };
        let name = if self.mode == ConfigMode::Add { "Add remote" } else { "Edit remote" };
        modal_card("remote-config-card", name, &self.focus_handle, cx)
            // "modal" suppresses the workspace's `!modal` shortcuts; "RemoteConfig"
            // scopes the dialog's own key bindings.
            .key_context("modal RemoteConfig")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::config_next))
            .on_action(cx.listener(Self::config_prev))
            .on_action(cx.listener(Self::config_confirm))
            .on_action(cx.listener(Self::config_cancel))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev))
            .p_0()
            .w(rem(DIALOG_W))
            .h(rem(DIALOG_H))
            .max_w(relative(0.94))
            .max_h(relative(0.9))
            .bg(rgb(CANVAS))
            .overflow_hidden()
            .child(self.header(cx))
            .when_some(self.error.clone(), |el, e| {
                el.child(
                    h_flex()
                        .flex_shrink_0()
                        .items_start()
                        .gap(rem(6.0))
                        .px(rem(28.0))
                        .pt(rem(12.0))
                        .text_xs()
                        .text_color(rgb(DANGER))
                        .child(svg().path("icons/alert.svg").size(rem(13.0)).flex_shrink_0().text_color(rgb(DANGER)))
                        .child(div().flex_1().min_w(px(0.0)).child(e)),
                )
            })
            .child(body)
            .child(self.footer(cx))
    }
}

impl RemoteConfigModal {
    /// Storage, Settings, and Sign in when the backend signs in through a browser.
    fn steps(&self) -> &'static [&'static str] {
        if self.signs_in() { &["Storage", "Settings", "Sign in"] } else { &["Storage", "Settings"] }
    }

    fn current_step(&self) -> usize {
        match self.phase {
            Phase::PickType => 0,
            Phase::Form => 1,
            // rclone's follow-up questions come after the sign-in for browser backends.
            Phase::Question => self.steps().len() - 1,
            Phase::Busy if self.auth_url.is_some() => 2,
            Phase::Busy if self.kind.is_empty() => 0,
            Phase::Busy => 1,
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let adding = self.mode == ConfigMode::Add;
        let step = self.current_step();
        let title: SharedString = match (adding, step) {
            (_, 2) => "Sign in".into(),
            (true, 0) => "Choose storage".into(),
            (true, _) => "Settings".into(),
            (false, _) => format!("Edit {}", self.name.read(cx).text()).into(),
        };
        h_flex()
            .flex_shrink_0()
            .items_start()
            .gap(rem(12.0))
            .pt(rem(18.0))
            .pr(rem(12.0))
            .pb(rem(14.0))
            .pl(rem(28.0))
            .border_b_1()
            .border_color(rgb(SEPARATOR))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(rem(6.0))
                    .child(dialog_title(title))
                    .when(adding, |el| el.child(self.steps_line(step))),
            )
            .child(
                focus_ring(icon_button("cfg-close", "icons/x.svg", "Close"))
                    .track_focus(&self.close_focus)
                    .tab_index(0)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss(cx))),
            )
    }

    /// `✓ Storage · Google Drive › Settings › Sign in`: done, current, ahead.
    fn steps_line(&self, current: usize) -> impl IntoElement {
        let chosen = (!self.kind.is_empty()).then(|| self.kind_title());
        let mut line = h_flex().min_w(px(0.0)).gap(rem(6.0)).text_xs();
        for (i, step) in self.steps().iter().enumerate() {
            if i > 0 {
                line = line.child(
                    svg()
                        .path("icons/chevron_right.svg")
                        .size(rem(11.0))
                        .flex_shrink_0()
                        .text_color(rgb(BORDER_STRONG)),
                );
            }
            line = line.child(if i < current {
                let label: SharedString = match (&chosen, i) {
                    (Some(name), 0) => format!("{step} \u{b7} {name}").into(),
                    _ => (*step).into(),
                };
                h_flex()
                    .min_w(px(0.0))
                    .gap(rem(4.0))
                    .text_color(rgb(FG_SUBTLE))
                    .child(svg().path("icons/check.svg").size(rem(11.0)).flex_shrink_0().text_color(rgb(FG_SUBTLE)))
                    // rclone's names can run long (S3's lists its providers): full name on hover.
                    .child(div().id(("step", i)).min_w(px(0.0)).truncate().tip(label.clone()).child(label))
            } else {
                h_flex()
                    .flex_shrink_0()
                    .text_color(rgb(if i == current { FG } else { FG_SUBTLE }))
                    .when(i == current, |el| el.font_weight(gpui::FontWeight::MEDIUM))
                    .child(*step)
            });
        }
        line
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let adding = self.mode == ConfigMode::Add;
        let cancel =
            self.config_button(&self.cancel_focus, "cfg-cancel", "Cancel", false, |this, cx| this.dismiss(cx), cx);
        let back = |id: &'static str, cx: &mut Context<Self>, back: fn(&mut Self, &mut Context<Self>)| {
            Button::new(id, "Back", ButtonStyle::Ghost)
                .icon("icons/chevron_left.svg")
                .focus(Some(&self.back_focus))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| back(this, cx)))
        };
        let hint = |keys: &'static str, what: &'static str| h_flex().gap(rem(4.0)).child(key_binding(keys)).child(what);
        let bar = h_flex()
            .flex_shrink_0()
            .gap(rem(8.0))
            .py(rem(12.0))
            .pl(rem(20.0))
            .pr(rem(16.0))
            .border_t_1()
            .border_color(rgb(SEPARATOR));
        match self.phase {
            Phase::PickType => bar
                .child(
                    h_flex()
                        .gap(rem(12.0))
                        .text_xs()
                        .text_color(rgb(FG_SUBTLE))
                        .child(hint("\u{2191}\u{2193}", "choose"))
                        .child(hint("\u{21b5}", "continue")),
                )
                .child(div().flex_1())
                .child(cancel),
            Phase::Form => {
                let primary = match (adding, self.signs_in()) {
                    (false, _) => "Save",
                    (true, true) => "Continue to sign in",
                    (true, false) => "Add remote",
                };
                bar.when(adding, |el| el.child(back("cfg-back", cx, Self::back_to_types)))
                    .child(div().flex_1())
                    .child(cancel)
                    .child(self.config_button(
                        &self.primary_focus,
                        "cfg-save",
                        primary,
                        true,
                        |this, cx| this.submit_config(cx),
                        cx,
                    ))
            }
            Phase::Question => bar.child(div().flex_1()).child(cancel).child(self.config_button(
                &self.primary_focus,
                "cfg-continue",
                "Continue",
                true,
                |this, cx| this.answer_question(cx),
                cx,
            )),
            Phase::Busy => bar
                .when(adding && self.auth_url.is_some(), |el| {
                    el.child(back("cfg-back-sign-in", cx, Self::back_from_sign_in))
                })
                .child(div().flex_1())
                .child(cancel),
        }
    }

    /// Waiting on the browser sign-in, with the link to copy or reopen for when
    /// the browser didn't open or is on another computer.
    fn sign_in(&self, url: String, cx: &mut Context<Self>) -> impl IntoElement {
        let (open, copy) = (url.clone(), url.clone());
        let service = self.kind_title();
        let name = self.name.read(cx).text().trim().to_string();
        let node = |icon: &'static str, label: SharedString| {
            v_flex()
                .w(rem(96.0))
                .flex_shrink_0()
                .items_center()
                .gap(rem(6.0))
                .child(
                    h_flex()
                        .size(rem(44.0))
                        .justify_center()
                        .rounded(rem(10.0))
                        .bg(rgba(OVERLAY))
                        .child(svg().path(icon).size(rem(20.0)).text_color(rgb(FG))),
                )
                .child(div().max_w_full().truncate().text_xs().text_color(rgb(FG_SUBTLE)).child(label))
        };
        let message = format!(
            "A {service} sign-in page opened. Choose the account for {name} and allow access; this window continues by itself."
        );
        let name_at = message.find(&format!("for {name} ")).map(|i| i + 4);
        let message =
            StyledText::new(message)
                .with_highlights(name_at.map(|i| {
                    (i..i + name.len(), HighlightStyle { color: Some(rgb(FG).into()), ..Default::default() })
                }));
        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .gap(rem(16.0))
            .p(rem(16.0))
            .px(rem(28.0))
            .child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(rem(18.0))
                    .child(
                        h_flex()
                            .w(rem(300.0))
                            .child(node("icons/globe.svg", "Your browser".into()))
                            .child(
                                div()
                                    .flex_1()
                                    .mb(rem(22.0))
                                    .border_t(px(1.5))
                                    .border_dashed()
                                    .border_color(rgb(BORDER_STRONG)),
                            )
                            .child(node(remote_icon(&self.kind), name.clone().into())),
                    )
                    .child(
                        v_flex()
                            .items_center()
                            .gap(rem(6.0))
                            .max_w(rem(400.0))
                            .child(
                                div()
                                    .text_size(rem(15.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(rgb(FG))
                                    .child("Approve access in your browser"),
                            )
                            .child(
                                div()
                                    .text_center()
                                    .text_size(rem(13.0))
                                    .line_height(relative(1.5))
                                    .text_color(rgb(FG_MUTED))
                                    .child(message),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap(rem(8.0))
                            .text_xs()
                            .text_color(rgb(FG_SUBTLE))
                            .child(spinner("oauth-spinner", px(14.0), FG_MUTED))
                            .child("Waiting for the browser"),
                    ),
            )
            .child(
                v_flex()
                    .flex_shrink_0()
                    .gap(rem(8.0))
                    .p(rem(12.0))
                    .rounded(rem(8.0))
                    .bg(rgba(OVERLAY))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(FG_MUTED))
                            .child("Browser didn\u{2019}t open, or signing in on another computer?"),
                    )
                    .child(
                        h_flex()
                            .gap(rem(6.0))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h(rem(28.0))
                                    .px(rem(8.0))
                                    .rounded_md()
                                    .bg(rgba(OVERLAY))
                                    .child(
                                        div()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .font_family(MONO_FONT)
                                            .text_xs()
                                            .text_color(rgb(FG_MUTED))
                                            .child(url),
                                    ),
                            )
                            .child(
                                Button::new(
                                    "oauth-copy",
                                    if self.copied { "Copied" } else { "Copy link" },
                                    ButtonStyle::Secondary,
                                )
                                .icon(if self.copied { "icons/check.svg" } else { "icons/copy.svg" })
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                        this.copied = true;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                Button::new("oauth-open", "Open again", ButtonStyle::Secondary)
                                    .icon("icons/external_link.svg")
                                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&open))),
                            ),
                    ),
            )
    }

    /// Search, the popular types as tiles, then every type rclone has.
    fn config_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (tiles, list) = self.filtered_backends(cx);
        let sel = self.picker_sel.min((tiles.len() + list.len()).saturating_sub(1));
        let n_tiles = tiles.len();
        let mut children: Vec<AnyElement> = Vec::with_capacity(list.len() + 2);
        if !tiles.is_empty() {
            let mut grid = v_flex().gap(rem(6.0));
            for (row, chunk) in tiles.chunks(3).enumerate() {
                grid = grid.child(
                    h_flex()
                        .gap(rem(6.0))
                        .children(chunk.iter().enumerate().map(|(j, b)| self.tile(row * 3 + j, b, sel, cx))),
                );
            }
            children
                .push(v_flex().gap(rem(8.0)).pb(rem(12.0)).child(heading("Popular")).child(grid).into_any_element());
        }
        let label = match (self.search.read(cx).text().is_empty(), list.len()) {
            (true, n) => format!("All storage types \u{b7} {n}"),
            (false, 0) => "No storage type matches".to_string(),
            (false, 1) => "1 match".to_string(),
            (false, n) => format!("{n} matches"),
        };
        children.push(heading(label).pb(rem(4.0)).into_any_element());
        children.extend(list.iter().enumerate().map(|(i, b)| self.type_row(n_tiles + i, b, sel, cx)));
        v_flex().flex_1().min_h(px(0.0)).gap(rem(16.0)).pt(rem(16.0)).px(rem(28.0)).child(self.search.clone()).child(
            v_flex()
                .id("cfg-providers")
                .flex_1()
                .min_h(px(0.0))
                // Room inside the clip for the rows' highlight, which reaches 8px past the column.
                .mx(rem(-8.0))
                .px(rem(8.0))
                .pb(rem(12.0))
                .overflow_y_scroll()
                .track_scroll(&self.picker_scroll)
                .children(children),
        )
    }

    fn tile(&self, i: usize, b: &Backend, sel: usize, cx: &mut Context<Self>) -> AnyElement {
        let kind = b.kind.clone();
        v_flex()
            .id(("tile", i))
            .relative()
            .flex_1()
            .flex_basis(px(0.0))
            .min_w(px(0.0))
            .h(rem(76.0))
            .px(rem(12.0))
            .py(rem(10.0))
            .justify_between()
            .rounded(rem(8.0))
            .cursor_pointer()
            .map(|el| if i == sel { el.bg(rgba(SELECT)) } else { el.bg(rgba(OVERLAY)).hover(|s| s.bg(rgba(SELECT))) })
            .tip(b.title.clone())
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_backend(kind.clone(), cx)))
            .child(svg().path(remote_icon(&b.kind)).size(rem(16.0)).text_color(rgb(FG)))
            .when(i == sel, |el| {
                el.child(div().absolute().top(rem(8.0)).right(rem(8.0)).child(key_binding("\u{21b5}")))
            })
            .child(
                v_flex()
                    .min_w(px(0.0))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(rem(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(FG))
                            .child(b.title.clone()),
                    )
                    .child(
                        div()
                            .font_family(MONO_FONT)
                            .text_size(rem(11.0))
                            .text_color(rgb(FG_SUBTLE))
                            .child(b.kind.clone()),
                    ),
            )
            .into_any_element()
    }

    fn type_row(&self, i: usize, b: &Backend, sel: usize, cx: &mut Context<Self>) -> AnyElement {
        let kind = b.kind.clone();
        h_flex()
            .id(("backend", i))
            .flex_shrink_0()
            .h(rem(28.0))
            .mx(rem(-8.0))
            .px(rem(8.0))
            .gap(rem(10.0))
            .rounded_md()
            .cursor_pointer()
            .map(|el| if i == sel { el.bg(rgba(SELECT)) } else { el.hover(|s| s.bg(rgba(OVERLAY))) })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_backend(kind.clone(), cx)))
            .child(svg().path(remote_icon(&b.kind)).size(rem(14.0)).flex_shrink_0().text_color(rgb(FG_MUTED)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(rem(13.0))
                    .text_color(rgb(FG))
                    .child(b.title.clone()),
            )
            .child(div().font_family(MONO_FONT).text_size(rem(11.0)).text_color(rgb(FG_SUBTLE)).child(b.kind.clone()))
            .into_any_element()
    }

    pub(super) fn config_button(
        &self,
        focus: &gpui::FocusHandle,
        id: &'static str,
        label: &'static str,
        primary: bool,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Button {
        let style = if primary { ButtonStyle::Primary } else { ButtonStyle::Ghost };
        Button::new(id, label, style)
            .focus(Some(focus))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| action(this, cx)))
    }
}

/// A small heading over a group: "Popular", "Options".
pub(super) fn heading(text: impl Into<SharedString>) -> Div {
    div().text_xs().font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(FG_SUBTLE)).child(text.into())
}
