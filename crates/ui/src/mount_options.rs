//! Per-remote mount options modal: VFS cache mode, read-only, and cache limits,
//! mapped to rclone mount flags. Presentational — emits the chosen config; the
//! owning [`Workspace`] persists it and (re)mounts.

use gpui::{ClickEvent, Entity, EventEmitter, FocusHandle, Focusable};

use super::*;

actions!(mount_options, [MountSave, MountCancel]);
use crate::text_input::TextInput;
use rspace_rclone_rc::{CacheMode, MountConfig};

pub(crate) enum MountOptionsEvent {
    Save(MountConfig),
    Dismiss,
}

pub(crate) struct MountOptionsModal {
    focus_handle: FocusHandle,
    remote: SharedString,
    cache_mode: CacheMode,
    read_only: bool,
    cache_size: Entity<TextInput>,
    cache_age: Entity<TextInput>,
    ro_focus: FocusHandle,
    focused: bool,
}

impl EventEmitter<MountOptionsEvent> for MountOptionsModal {}

impl Focusable for MountOptionsModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MountOptionsModal {
    pub(crate) fn new(remote: impl Into<SharedString>, config: MountConfig, cx: &mut Context<Self>) -> Self {
        let cache_size = cx.new(|cx| TextInput::new(cx, "No limit"));
        if !config.cache_max_size.is_empty() {
            cache_size.update(cx, |i, cx| i.set_text(config.cache_max_size.clone(), cx));
        }
        // rclone's own default for --vfs-cache-max-age.
        let cache_age = cx.new(|cx| TextInput::new(cx, "1h"));
        if !config.cache_max_age.is_empty() {
            cache_age.update(cx, |i, cx| i.set_text(config.cache_max_age.clone(), cx));
        }
        Self {
            focus_handle: cx.focus_handle(),
            remote: remote.into(),
            cache_mode: config.cache_mode,
            read_only: config.read_only,
            cache_size,
            cache_age,
            ro_focus: cx.focus_handle(),
            focused: false,
        }
    }

    fn config(&self, cx: &App) -> MountConfig {
        MountConfig {
            cache_mode: self.cache_mode,
            read_only: self.read_only,
            cache_max_size: self.cache_size.read(cx).text().trim().to_string(),
            cache_max_age: self.cache_age.read(cx).text().trim().to_string(),
        }
    }

    fn emit_save(&self, cx: &mut Context<Self>) {
        cx.emit(MountOptionsEvent::Save(self.config(cx)));
    }

    fn save(&mut self, _: &MountSave, _: &mut Window, cx: &mut Context<Self>) {
        self.emit_save(cx);
    }

    fn cancel(&mut self, _: &MountCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(MountOptionsEvent::Dismiss);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let defaults = MountConfig::default();
        self.cache_mode = defaults.cache_mode;
        self.read_only = defaults.read_only;
        self.cache_size.update(cx, |i, cx| i.set_text(defaults.cache_max_size, cx));
        self.cache_age.update(cx, |i, cx| i.set_text(defaults.cache_max_age, cx));
        cx.notify();
    }

    fn mode_row(
        &self,
        mode: CacheMode,
        title: &'static str,
        desc: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = self.cache_mode == mode;
        h_flex()
            .id(SharedString::from(format!("cm-{}", mode.as_arg())))
            .items_start()
            .gap(rem(10.0))
            // The 1px border is always there (transparent when off) so rows
            // don't shift when selected.
            .px(rem(11.0))
            .py(rem(9.0))
            .rounded_md()
            .border_1()
            .cursor_pointer()
            .map(|el| {
                if on {
                    el.border_color(rgb(ACCENT_TEXT)).bg(gpui::Hsla::from(rgb(ACCENT_TEXT)).opacity(0.08))
                } else {
                    el.border_color(gpui::transparent_black()).hover(|s| s.bg(rgba(OVERLAY)))
                }
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.cache_mode = mode;
                cx.notify();
            }))
            .child(div().mt(px(1.0)).child(radio(on)))
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(div().text_size(rem(13.0)).text_color(rgb(FG)).child(title))
                    .child(div().text_xs().text_color(rgb(FG_MUTED)).child(desc)),
            )
    }
}

impl Workspace {
    /// Open the mount-options modal for `remote`, seeded with its saved config.
    pub(crate) fn begin_mount_options(&mut self, remote: String, cx: &mut Context<Self>) {
        let config = self.mount_config_for(&remote);
        let modal = cx.new(|cx| MountOptionsModal::new(remote.clone(), config, cx));
        let sub = cx.subscribe(&modal, move |this, _, event, cx| {
            match event {
                MountOptionsEvent::Save(config) => {
                    this.apply_mount_config(remote.clone(), config.clone(), cx);
                    this.modal = None;
                }
                MountOptionsEvent::Dismiss => this.modal = None,
            }
            cx.notify();
        });
        self.show_modal(ActiveModal::new(modal).subscribe(sub), cx);
    }
}

impl Render for MountOptionsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        focus_once(&mut self.focused, &self.focus_handle, window, cx);
        modal_card("mount-options-card", &self.focus_handle, cx)
            .key_context("modal MountOptions")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::cancel))
            .w(rem(520.0))
            .gap(rem(16.0))
            .child(
                h_flex()
                    .items_start()
                    .gap(rem(12.0))
                    .child(dialog_head(
                        None,
                        format!("Mount options for {}", self.remote),
                        Some(
                            format!(
                                "Appears as a folder at {}. Changes apply the next time you mount.",
                                mount_path(&self.remote)
                            )
                            .into(),
                        ),
                    ))
                    .child(
                        icon_button("mo-close", "icons/x.svg", "Close")
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(MountOptionsEvent::Dismiss))),
                    ),
            )
            .child(form_field(
                "File cache",
                "",
                false,
                None,
                v_flex()
                    .p(px(1.0))
                    .rounded(rem(8.0))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(self.mode_row(
                        CacheMode::Off,
                        "Off",
                        "No local copies. Some apps can\u{2019}t save or seek inside files.",
                        cx,
                    ))
                    .child(self.mode_row(
                        CacheMode::Minimal,
                        "Minimal",
                        "Caches only files opened to read and write at once.",
                        cx,
                    ))
                    .child(self.mode_row(
                        CacheMode::Writes,
                        "Writes",
                        "Caches files while they\u{2019}re written. Works with most apps.",
                        cx,
                    ))
                    .child(self.mode_row(
                        CacheMode::Full,
                        "Full",
                        "Caches everything read or written. Best for editing; uses the most disk.",
                        cx,
                    )),
            ))
            .child(
                h_flex()
                    .items_start()
                    .gap(rem(12.0))
                    .child(div().flex_1().min_w(px(0.0)).child(form_field(
                        "Cache size limit",
                        "For example 10G or 500M.",
                        false,
                        None,
                        self.cache_size.clone(),
                    )))
                    .child(div().flex_1().min_w(px(0.0)).child(form_field(
                        "Keep cached files for",
                        "For example 30m or 12h.",
                        false,
                        None,
                        self.cache_age.clone(),
                    ))),
            )
            .child(
                Checkbox::new("mo-readonly", self.read_only)
                    .label("Read-only")
                    .description("Block changes made through the mount.")
                    .focus(&self.ro_focus)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.read_only = !this.read_only;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt(rem(4.0))
                    .gap(rem(8.0))
                    .child(
                        Button::new("mo-reset", "Reset to defaults", ButtonStyle::Ghost)
                            .tight()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reset(cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("mo-cancel", "Cancel", ButtonStyle::Ghost)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(MountOptionsEvent::Dismiss))),
                    )
                    .child(
                        Button::new("mo-save", "Save", ButtonStyle::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.emit_save(cx))),
                    ),
            )
    }
}

/// Where `remote` mounts, with the home folder shortened to `~`.
pub(crate) fn mount_path(remote: &str) -> String {
    let Some(path) = rspace_core::paths::mount_root().map(|r| r.join(remote)) else {
        return remote.to_string();
    };
    match std::env::home_dir().and_then(|h| path.strip_prefix(h).ok().map(|p| p.to_path_buf())) {
        Some(rel) if !cfg!(windows) => format!("~/{}", rel.display()),
        _ => path.display().to_string(),
    }
}
