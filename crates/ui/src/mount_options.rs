//! Per-remote mount options: folder, cache mode, read-only, mount at startup
//! and cache limits. Saving a mounted remote remounts it, and the dialog stays open
//! until that is done, showing why if it fails.

use std::path::{Path, PathBuf};

use gpui::{ClickEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight};

use super::*;

actions!(mount_options, [MountSave, MountCancel]);
use crate::text_input::TextInput;
use rspace_core::{CacheMode, MountConfig, limit_errors};

pub(crate) enum MountOptionsEvent {
    Save { config: MountConfig, path: Option<PathBuf>, at_startup: bool },
    Dismiss,
}

/// The cache modes as segmented-control options.
pub(crate) fn mode_options() -> [(CacheMode, &'static str); 4] {
    CacheMode::ALL.map(|m| (m, m.label()))
}

/// One line on what a cache mode is good for.
pub(crate) fn mode_hint(mode: CacheMode) -> &'static str {
    match mode {
        CacheMode::Off => "Streams everything. Some apps can\u{2019}t save or seek inside files.",
        CacheMode::Minimal => "Caches only files opened to read and write at once.",
        CacheMode::Writes => "Caches files while they\u{2019}re written. Works with most apps.",
        CacheMode::Full => "Also keeps what you open on this computer: fast reopening, most disk.",
    }
}

/// The limits in a few words, for the folded "Cache limits" row.
fn limits_summary(size: &str, age: &str) -> String {
    let size = if size.is_empty() { "No size limit".to_string() } else { format!("Up to {size}") };
    let age = if age.is_empty() { "kept 1h".to_string() } else { format!("kept {age}") };
    format!("{size}, {age}")
}

/// Why `remote` can't mount at `dir`, if it can't. `taken` is where the other
/// remotes mount; `current` is where `remote` is mounted now.
fn folder_error(dir: &Path, taken: &[(String, PathBuf)], current: Option<&Path>) -> Option<String> {
    if current == Some(dir) {
        return None;
    }
    if let Some((other, _)) = taken.iter().find(|(_, p)| dir.starts_with(p) || p.starts_with(dir)) {
        return Some(format!("That folder overlaps where {other} mounts."));
    }
    let has_files =
        std::fs::read_dir(dir).is_ok_and(|mut entries| entries.any(|e| e.is_ok_and(|e| e.file_name() != ".DS_Store")));
    has_files.then(|| "Choose an empty folder: a mount hides what\u{2019}s in it.".to_string())
}

/// What the dialog is opened with.
pub(crate) struct MountOptionsSeed {
    pub(crate) remote: String,
    pub(crate) kind: String,
    pub(crate) config: MountConfig,
    /// The remote's own mount folder, if it has one.
    pub(crate) path: Option<PathBuf>,
    pub(crate) default_path: Option<PathBuf>,
    /// Where the other remotes mount.
    pub(crate) taken: Vec<(String, PathBuf)>,
    pub(crate) defaults: MountConfig,
    pub(crate) at_startup: bool,
    pub(crate) mounted: bool,
    pub(crate) uploads: u64,
}

pub(crate) struct MountOptionsModal {
    focus_handle: FocusHandle,
    seed: MountOptionsSeed,
    cache_mode: CacheMode,
    read_only: bool,
    at_startup: bool,
    path: Option<PathBuf>,
    path_error: Option<String>,
    limits_open: bool,
    cache_size: Entity<TextInput>,
    cache_age: Entity<TextInput>,
    saving: bool,
    error: Option<MountFailure>,
    focused: bool,
}

impl EventEmitter<MountOptionsEvent> for MountOptionsModal {}

impl Focusable for MountOptionsModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MountOptionsModal {
    fn title(&self) -> String {
        format!("Mount {}", self.seed.remote)
    }

    pub(crate) fn new(seed: MountOptionsSeed, cx: &mut Context<Self>) -> Self {
        let cache_size = cx.new(|cx| TextInput::new(cx, "No limit"));
        // rclone's own default for --vfs-cache-max-age.
        let cache_age = cx.new(|cx| TextInput::new(cx, "1h"));
        let mut this = Self {
            focus_handle: cx.focus_handle(),
            cache_mode: seed.config.cache_mode,
            read_only: seed.config.read_only,
            at_startup: seed.at_startup,
            path: seed.path.clone(),
            path_error: None,
            limits_open: false,
            cache_size,
            cache_age,
            saving: false,
            error: None,
            focused: false,
            seed,
        };
        let config = this.seed.config.clone();
        this.load(&config, cx);
        this
    }

    fn load(&mut self, config: &MountConfig, cx: &mut Context<Self>) {
        self.cache_mode = config.cache_mode;
        self.read_only = config.read_only;
        self.cache_size.update(cx, |i, cx| i.set_text(config.cache_max_size.clone(), cx));
        self.cache_age.update(cx, |i, cx| i.set_text(config.cache_max_age.clone(), cx));
        cx.notify();
    }

    /// The options as entered; marks the limit fields rclone wouldn't accept.
    fn validated(&mut self, cx: &mut Context<Self>) -> Option<MountConfig> {
        let size = self.cache_size.read(cx).text().trim().to_string();
        let age = self.cache_age.read(cx).text().trim().to_string();
        let (size_error, age_error) = limit_errors(&size, &age);
        self.cache_size.update(cx, |i, cx| i.set_error(size_error.map(Into::into), cx));
        self.cache_age.update(cx, |i, cx| i.set_error(age_error.map(Into::into), cx));
        if size_error.is_some() || age_error.is_some() {
            self.limits_open = true;
            cx.notify();
            return None;
        }
        Some(MountConfig {
            cache_mode: self.cache_mode,
            read_only: self.read_only,
            cache_max_size: size,
            cache_max_age: age,
        })
    }

    fn emit_save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if let Some(config) = self.validated(cx) {
            self.error = None;
            self.saving = self.seed.mounted;
            cx.emit(MountOptionsEvent::Save { config, path: self.path.clone(), at_startup: self.at_startup });
            cx.notify();
        }
    }

    /// Where the remote will mount, as chosen so far.
    fn shown_path(&self) -> Option<&Path> {
        self.path.as_deref().or(self.seed.default_path.as_deref())
    }

    /// Use `dir` (`None` = the default), unless the remote can't mount there.
    fn set_folder(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        let dir = dir.filter(|d| Some(d) != self.seed.default_path.as_ref());
        let current = self.seed.mounted.then(|| rspace_core::mountpoint(&self.seed.remote)).flatten();
        self.path_error = dir.as_deref().and_then(|d| folder_error(d, &self.seed.taken, current.as_deref()));
        if self.path_error.is_none() {
            self.path = dir;
        }
        cx.notify();
    }

    fn folder_row(&self, cx: &mut Context<Self>) -> gpui::Div {
        let path = self.shown_path().map(tilde).unwrap_or_default();
        v_flex()
            .gap(rem(4.0))
            .child(
                h_flex()
                    .gap(rem(16.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(div().text_size(rem(13.0)).child("Folder"))
                            .child(
                                div().truncate().font_family(MONO_FONT).text_xs().text_color(rgb(FG_MUTED)).child(path),
                            ),
                    )
                    .when(self.path.is_some(), |el| {
                        el.child(
                            Button::new("mo-folder-reset", "Use default", ButtonStyle::Ghost)
                                .size(ControlSize::Small)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.set_folder(None, cx))),
                        )
                    })
                    .child(
                        Button::new("mo-folder-choose", "Choose\u{2026}", ButtonStyle::Secondary)
                            .size(ControlSize::Small)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                                pick_dir(cx, |this: &mut Self, dir, cx| this.set_folder(Some(dir), cx))
                            })),
                    ),
            )
            .when_some(self.path_error.clone(), |el, e| el.child(div().text_xs().text_color(rgb(DANGER)).child(e)))
    }

    /// The remount after saving failed; the options are saved regardless.
    pub(crate) fn failed(&mut self, failure: MountFailure, cx: &mut Context<Self>) {
        self.saving = false;
        self.error = Some(failure);
        cx.notify();
    }

    fn save(&mut self, _: &MountSave, _: &mut Window, cx: &mut Context<Self>) {
        self.emit_save(cx);
    }

    fn cancel(&mut self, _: &MountCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(MountOptionsEvent::Dismiss);
    }

    fn header(&self, cx: &mut Context<Self>) -> gpui::Div {
        let remote = self.seed.remote.clone();
        let path =
            if self.seed.mounted { mount_path(&remote) } else { self.shown_path().map(tilde).unwrap_or_default() };
        let status = if self.seed.mounted {
            h_flex()
                .min_w(px(0.0))
                .gap(rem(6.0))
                .text_xs()
                .text_color(rgb(FG_MUTED))
                .child(status_dot(SUCCESS))
                .child("Mounted at")
                .child(div().min_w(px(0.0)).truncate().font_family(MONO_FONT).text_color(rgb(FG)).child(path))
                .child(
                    div()
                        .id("mo-reveal")
                        .flex_shrink_0()
                        .cursor_pointer()
                        .text_color(rgb(ACCENT_TEXT))
                        .hover(|s| s.underline())
                        .child(crate::SHOW_IN_FILE_MANAGER)
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            if let Some(mp) = rspace_core::mountpoint(&remote) {
                                cx.open_with_system(&mp);
                            }
                        })),
                )
        } else {
            h_flex()
                .min_w(px(0.0))
                .gap(rem(6.0))
                .text_xs()
                .text_color(rgb(FG_MUTED))
                .child("Appears at")
                .child(div().min_w(px(0.0)).truncate().font_family(MONO_FONT).text_color(rgb(FG)).child(path))
                .child("when mounted")
        };
        h_flex()
            .items_start()
            .gap(rem(12.0))
            .child(
                h_flex()
                    .size(rem(32.0))
                    .flex_shrink_0()
                    .justify_center()
                    .rounded(rem(8.0))
                    .bg(rgb(SEPARATOR_ELEVATED))
                    .child(svg().path(remote_icon(&self.seed.kind)).size(rem(16.0)).text_color(rgb(FG))),
            )
            .child(v_flex().flex_1().min_w(px(0.0)).gap(rem(3.0)).child(dialog_title(self.title())).child(status))
            .child(
                icon_button("mo-close", "icons/x.svg", "Close")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(MountOptionsEvent::Dismiss))),
            )
    }

    fn switch_row(
        &self,
        id: &'static str,
        title: &'static str,
        desc: String,
        on: bool,
        toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        h_flex()
            .gap(rem(16.0))
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(div().text_size(rem(13.0)).child(title))
                    .child(div().text_xs().text_color(rgb(FG_MUTED)).child(desc)),
            )
            .child(switch(id, title, on, None, move |this: &mut Self, cx| toggle(this, cx), cx))
    }

    fn limits(&self, cx: &mut Context<Self>) -> gpui::Div {
        let open = self.limits_open;
        let summary = limits_summary(self.cache_size.read(cx).text().trim(), self.cache_age.read(cx).text().trim());
        v_flex()
            .child(
                h_flex()
                    .id("mo-limits")
                    .h(rem(24.0))
                    .gap(rem(6.0))
                    .cursor_pointer()
                    .text_size(rem(13.0))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.limits_open = !this.limits_open;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(if open { "icons/chevron_down.svg" } else { "icons/chevron_right.svg" })
                            .size(rem(13.0))
                            .text_color(rgb(FG_MUTED)),
                    )
                    .child(div().flex_1().child("Cache limits"))
                    .when(!open, |el| el.child(div().text_xs().text_color(rgb(FG_SUBTLE)).child(summary))),
            )
            .when(open, |el| {
                el.child(
                    h_flex()
                        .items_start()
                        .gap(rem(12.0))
                        .pt(rem(10.0))
                        .pl(rem(19.0))
                        .child(div().flex_1().min_w(px(0.0)).child(form_field(
                            "Cache size limit",
                            "For example 10G or 500M.",
                            false,
                            self.cache_size.read(cx).error(),
                            self.cache_size.clone(),
                        )))
                        .child(div().flex_1().min_w(px(0.0)).child(form_field(
                            "Keep cached files for",
                            "For example 30m or 12h.",
                            false,
                            self.cache_age.read(cx).error(),
                            self.cache_age.clone(),
                        ))),
                )
            })
    }

    /// Before saving a mounted remote: what saving does. After a failed
    /// remount: why.
    fn banner(&self) -> Option<impl IntoElement> {
        let remote = &self.seed.remote;
        let (icon, color, bg, lead, text, detail) = if let Some(e) = &self.error {
            // A busy remote stays mounted with its old options until saved again.
            let lead = Some(sentence(&e.summary));
            ("icons/alert.svg", DANGER, DANGER_SOFT, lead, "Your options are saved.".to_string(), e.detail.clone())
        } else if self.seed.mounted {
            let text = match self.seed.uploads {
                0 => format!("Saving remounts {remote}."),
                1 => format!("Saving remounts {remote}. 1 file is still uploading; it carries on after."),
                n => format!("Saving remounts {remote}. {n} files are still uploading; they carry on after."),
            };
            ("icons/info.svg", ACCENT_TEXT, ACCENT_SOFT, None, text, None)
        } else {
            return None;
        };
        Some(
            h_flex()
                .items_start()
                .gap(rem(8.0))
                .px(rem(12.0))
                .py(rem(10.0))
                .rounded(rem(8.0))
                .bg(rgba(bg))
                .text_xs()
                .text_color(rgb(if lead.is_some() { FG } else { FG_MUTED }))
                .child(svg().path(icon).size(rem(14.0)).mt(px(1.0)).flex_shrink_0().text_color(rgb(color)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(rem(4.0))
                        .child(match lead {
                            Some(lead) => div()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(lead))
                                .child(text)
                                .into_any_element(),
                            None => div().child(text).into_any_element(),
                        })
                        .when_some(detail, |el, d| el.child(div().text_color(rgb(FG_MUTED)).child(d))),
                ),
        )
    }
}

impl Workspace {
    /// Open the mount-options dialog for `remote`, seeded with its options.
    pub(crate) fn begin_mount_options(&mut self, remote: String, cx: &mut Context<Self>) {
        let seed = MountOptionsSeed {
            kind: self.remotes.iter().find(|r| r.name == remote).map(|r| r.kind.clone()).unwrap_or_default(),
            config: self.mount_config_for(&remote),
            path: rspace_core::custom_mountpoint(&remote),
            default_path: default_mountpoint(&remote),
            taken: self
                .remotes
                .iter()
                .filter(|r| r.name != remote)
                .filter_map(|r| Some((r.name.clone(), mountpoint(&r.name)?)))
                .collect(),
            defaults: self.store.get().mount_defaults.clone(),
            at_startup: self.mounts_at_startup(&remote),
            mounted: self.is_mounted(&remote),
            uploads: match self.mount_state(&remote) {
                Some(MountState::Mounted(n)) => *n,
                _ => 0,
            },
            remote: remote.clone(),
        };
        let modal = cx.new(|cx| MountOptionsModal::new(seed, cx));
        let sub = cx.subscribe(&modal, move |this, modal, event, cx| {
            match event {
                MountOptionsEvent::Save { config, path, at_startup } => {
                    this.set_mount_at_startup(&remote, *at_startup, cx);
                    let (remote, modal) = (remote.clone(), modal.downgrade());
                    let mounted = this.is_mounted(&remote);
                    this.apply_mount_config(
                        remote.clone(),
                        config.clone(),
                        path.clone(),
                        Box::new(move |this, result, cx| match result {
                            Ok(()) => {
                                if this.modal_is::<MountOptionsModal>() {
                                    this.modal = None;
                                }
                                if mounted {
                                    this.toast(ToastBody::done(format!("{remote} remounted")), cx);
                                }
                                cx.notify();
                            }
                            Err(why) => {
                                modal.update(cx, |m, cx| m.failed(why, cx)).ok();
                            }
                        }),
                        cx,
                    );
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
        let remote = self.seed.remote.clone();
        let save_label = match (self.seed.mounted, self.saving) {
            (_, true) => "Remounting\u{2026}",
            (true, false) => "Save and remount",
            (false, false) => "Save",
        };
        let read_only = self.switch_row(
            "mo-readonly",
            "Read-only",
            "Block changes made through the mount.".into(),
            self.read_only,
            |this, cx| {
                this.read_only = !this.read_only;
                cx.notify();
            },
            cx,
        );
        let startup = self.switch_row(
            "mo-startup",
            "Mount at startup",
            format!("Mount {remote} whenever rspace opens."),
            self.at_startup,
            |this, cx| {
                this.at_startup = !this.at_startup;
                cx.notify();
            },
            cx,
        );
        let (header, folder, limits, banner) = (self.header(cx), self.folder_row(cx), self.limits(cx), self.banner());
        let default_note = format!("{} is the default", self.seed.defaults.cache_mode.label());
        let mode = segmented(
            "mo-mode",
            &mode_options(),
            self.cache_mode,
            |this: &mut Self, mode, cx| {
                this.cache_mode = mode;
                cx.notify();
            },
            cx,
        );
        modal_card("mount-options-card", self.title(), &self.focus_handle, cx)
            .key_context("modal MountOptions")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::cancel))
            .w(rem(500.0))
            .gap(rem(18.0))
            .child(header)
            .child(divider())
            // Windows mounts a drive letter, not a folder.
            .when(!cfg!(windows), |el| el.child(folder))
            .child(
                v_flex()
                    .gap(rem(8.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(FG_MUTED)).child("File cache"))
                            .child(div().text_color(rgb(FG_SUBTLE)).child(default_note)),
                    )
                    .child(mode)
                    .child(div().text_xs().text_color(rgb(FG_MUTED)).child(mode_hint(self.cache_mode))),
            )
            .child(v_flex().gap(rem(14.0)).child(read_only).child(startup))
            .child(limits)
            .children(banner)
            .child(
                h_flex()
                    .w_full()
                    .gap(rem(8.0))
                    .child(
                        Button::new("mo-reset", "Use my defaults", ButtonStyle::Ghost)
                            .tight()
                            .tooltip("The options from Settings \u{203a} Mounts")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                let defaults = this.seed.defaults.clone();
                                this.load(&defaults, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("mo-cancel", "Cancel", ButtonStyle::Ghost)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(MountOptionsEvent::Dismiss))),
                    )
                    .child(
                        Button::new("mo-save", save_label, ButtonStyle::Primary)
                            .loading(self.saving)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.emit_save(cx))),
                    ),
            )
    }
}

/// `text` ending in a full stop, to run on into another sentence.
fn sentence(text: &str) -> String {
    if text.ends_with('.') { text.to_string() } else { format!("{text}.") }
}

/// Where `remote` mounts, with the home folder shortened to `~`.
pub(crate) fn mount_path(remote: &str) -> String {
    rspace_core::mountpoint(remote).map_or_else(|| remote.to_string(), |p| tilde(&p))
}

/// `path` with the home folder shortened to `~` (not on Windows, where `~`
/// means nothing to users).
pub(crate) fn tilde(path: &std::path::Path) -> String {
    match std::env::home_dir().and_then(|h| path.strip_prefix(h).ok().map(|p| p.to_path_buf())) {
        Some(rel) if !cfg!(windows) && rel.as_os_str().is_empty() => "~".to_string(),
        Some(rel) if !cfg!(windows) => format!("~/{}", rel.display()),
        _ => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_summary_reads_as_a_phrase() {
        assert_eq!(limits_summary("", ""), "No size limit, kept 1h");
        assert_eq!(limits_summary("10G", "12h"), "Up to 10G, kept 12h");
    }

    #[test]
    fn folder_must_be_empty_and_apart_from_other_mounts() {
        let dir = std::env::temp_dir().join(format!("rspace-folder-error-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".DS_Store"), "").unwrap();
        assert_eq!(folder_error(&dir, &[], None), None, "only Finder's .DS_Store");
        std::fs::write(dir.join("a"), "").unwrap();
        assert!(folder_error(&dir, &[], None).is_some(), "has files");
        assert_eq!(folder_error(&dir, &[], Some(&dir)), None, "where it is mounted now");
        let taken = [("b".to_string(), dir.join("b"))];
        assert!(folder_error(&dir.join("b"), &taken, None).unwrap().contains('b'));
        assert!(folder_error(&dir.join("b/c"), &taken, None).is_some(), "inside another mount");
        assert!(folder_error(&dir, &taken, None).is_some(), "holds another mount");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sentence_ends_once() {
        assert_eq!(sentence("Couldn\u{2019}t mount a"), "Couldn\u{2019}t mount a.");
        assert_eq!(sentence("a is in use. Try again."), "a is in use. Try again.");
    }
}
