//! The settings modal: a section sidebar and one page per section. Every row
//! has the same shape: name and a one-line explanation, the control on the right.

use gpui::{ElementId, FontWeight};

use super::*;

mod actions;
mod mounts;
pub(crate) use mounts::mount_limit_fields;
mod sections;

impl Workspace {
    pub(crate) fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let section = self.settings.section;
        let page = match section {
            SettingsSection::General => self.general_section(cx).into_any_element(),
            SettingsSection::Mounts => self.mounts_section(cx).into_any_element(),
            SettingsSection::Rclone => self.rclone_section(cx).into_any_element(),
            SettingsSection::Storage => self.storage_section(cx).into_any_element(),
            SettingsSection::About => self.about_section(cx).into_any_element(),
        };
        let card = modal_card("settings-card", "Settings", &self.focus, cx)
            .flex_row()
            .p_0()
            .w(rem(880.0))
            .h(rem(560.0))
            .max_w(relative(0.94))
            .max_h(relative(0.9))
            .bg(rgb(CANVAS))
            .overflow_hidden()
            .child(self.settings_nav(section, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .h(rem(52.0))
                            .pl(rem(32.0))
                            .pr(rem(12.0))
                            .justify_between()
                            .child(dialog_title(section.title()))
                            .child(
                                icon_button("settings-close", "icons/x.svg", "Close settings")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.hide_settings(cx))),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("settings-body")
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .pt(rem(4.0))
                            .px(rem(32.0))
                            .pb(rem(24.0))
                            .child(v_flex().w_full().max_w(rem(600.0)).child(page)),
                    ),
            );
        self.modal_overlay(false, Self::hide_settings, card, cx)
    }

    fn hide_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.open = false;
        cx.notify();
    }

    fn settings_nav(&self, current: SettingsSection, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(rem(184.0))
            .flex_shrink_0()
            .gap(px(2.0))
            .pt(rem(16.0))
            .pb(rem(12.0))
            .px(rem(8.0))
            .bg(rgb(INSET))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .px(rem(8.0))
                    .pb(rem(12.0))
                    .text_size(rem(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(FG_MUTED))
                    .child("Settings"),
            )
            .children(SettingsSection::ALL.into_iter().map(|s| {
                let on = s == current;
                h_flex()
                    .id(SharedString::from(format!("settings-nav-{}", s.title())))
                    .h(rem(28.0))
                    .px(rem(8.0))
                    .gap(rem(8.0))
                    .rounded_md()
                    .cursor_pointer()
                    .text_size(rem(13.0))
                    .text_color(rgb(if on { FG } else { FG_MUTED }))
                    .map(|el| if on { el.bg(rgba(SELECT)) } else { el.hover(|st| st.bg(rgba(OVERLAY))) })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.section = s;
                        cx.notify();
                    }))
                    .child(svg().path(s.icon()).size(rem(15.0)).flex_shrink_0().text_color(rgb(if on {
                        FG
                    } else {
                        FG_MUTED
                    })))
                    .child(s.title())
            }))
            .child(div().flex_1())
            .child(
                h_flex()
                    .px(rem(8.0))
                    .gap(rem(6.0))
                    .text_xs()
                    .text_color(rgb(FG_SUBTLE))
                    .child(key_binding("esc"))
                    .child("to close"),
            )
    }
}

/// A small heading over a group of rows.
fn sub_heading(text: &'static str, first: bool) -> impl IntoElement {
    div()
        .pt(rem(if first { 0.0 } else { 22.0 }))
        .pb(rem(2.0))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(FG_SUBTLE))
        .child(text)
}

/// One settings row: name over its explanation on the left, control on the right.
fn row(title: &'static str, desc: impl IntoElement, control: impl IntoElement, last: bool) -> Div {
    h_flex()
        .w_full()
        .py(rem(12.0))
        .gap(rem(24.0))
        .items_center()
        .when(!last, |el| el.border_b_1().border_color(rgb(SEPARATOR)))
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.0))
                .gap(rem(3.0))
                .child(div().text_size(rem(13.0)).text_color(rgb(FG)).child(title))
                .child(desc),
        )
        .child(h_flex().flex_shrink_0().gap(rem(6.0)).items_center().child(control))
}

fn desc(text: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(FG_MUTED)).child(text.into())
}

/// A path in the mono face; opens with the OS default app on click.
fn path_text(id: impl Into<ElementId>, path: Option<String>, color: u32, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let shown: SharedString = path.clone().map(Into::into).unwrap_or_else(|| "…".into());
    let el =
        div().id(id).min_w(px(0.0)).truncate().font_family(MONO_FONT).text_xs().text_color(rgb(color)).child(shown);
    match path {
        Some(path) => el
            .cursor_pointer()
            .tip("Open with default app")
            .hover(|s| s.text_color(rgb(ACCENT_TEXT)))
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_with_system(Path::new(&path)))),
        None => el,
    }
}

/// A small rounded label, e.g. "Automatic" or "Custom".
fn pill(text: &'static str, color: u32) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .px(rem(6.0))
        .h(rem(18.0))
        .flex()
        .items_center()
        .rounded_full()
        .bg(gpui::Hsla::from(rgb(color)).opacity(0.14))
        .text_size(rem(11.0))
        .text_color(rgb(color))
        .child(text)
}

/// Opens a folder in the OS file manager, creating it first if missing: these
/// folders appear only once used (the mount folder goes with the last mount),
/// and the OS opener fails silently on a missing path.
fn reveal_button(id: impl Into<ElementId>, path: Option<String>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let label = crate::SHOW_IN_FILE_MANAGER;
    icon_button(id, "icons/folder_open.svg", label).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        let Some(p) = &path else { return };
        match std::fs::create_dir_all(p) {
            Ok(()) => cx.open_with_system(Path::new(p)),
            Err(e) => this.toast(format!("Couldn\u{2019}t open {p}: {e}"), true, cx),
        }
    }))
}
