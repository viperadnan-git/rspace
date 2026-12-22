//! The four settings pages.

use gpui::FontWeight;

use super::*;
use crate::bootstrap::APP_ID;
use crate::status_screen::{REPO_URL, semver};
use crate::update::RELEASES_URL;

const RCLONE_URL: &str = "https://rclone.org";
/// An app's own page in macOS System Settings; its id follows.
const NOTIFICATION_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=";

/// Where the app waits while the window is closed.
const BACKGROUND: &str = if cfg!(target_os = "macos") { "Dock" } else { "tray" };

impl Workspace {
    pub(super) fn general_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = |action: &dyn gpui::Action| crate::keybindings::action_keys(action, cx).unwrap_or_default();
        let size_keys = format!(
            "Scales the whole app. {} and {} work anywhere; {} resets.",
            keys(&ZoomIn),
            keys(&ZoomOut),
            keys(&ZoomReset)
        );
        let shortcuts = keys(&ShowKeybindings);
        let download = self.store.get().download_dir().display().to_string();
        v_flex()
            .child(sub_heading("Interface", true))
            .child(row("Interface size", desc(size_keys), self.settings.ui_font_field.clone(), false))
            .child(row(
                "Refresh open folders",
                desc("How often rspace checks open folders for changes."),
                self.settings.refresh_field.clone(),
                true,
            ))
            .child(sub_heading("Background", false))
            .child(row(
                "Keep running when the window closes",
                desc(format!(
                    "While tasks run or anything is mounted, rspace stays in the {BACKGROUND}. It quits when they\u{2019}re \
                     done, or stays if something failed."
                )),
                switch(
                    "keep-running",
                    "Keep running when the window closes",
                    self.store.get().keep_running,
                    None,
                    |this: &mut Self, cx| {
                        this.store.update(|s| s.keep_running = !s.keep_running);
                        cx.notify();
                    },
                    cx,
                ),
                false,
            ))
            .child(row(
                "Notifications",
                v_flex()
                    .gap(rem(8.0))
                    .child(desc(
                        "While you\u{2019}re in another app, rspace tells you when tasks finish and when a mount or \
                         rclone fails.",
                    ))
                    .when(self.store.get().notifications && self.os.blocked(), |el| {
                        el.child(
                            h_flex()
                                .gap(rem(8.0))
                                .child(desc("Turned off in System Settings.").text_color(rgb(WARNING)))
                                .child(
                                    Button::new("notification-settings", "Open System Settings", ButtonStyle::Secondary)
                                        .size(ControlSize::Small)
                                        .on_click(|_, _, cx| cx.open_url(&format!("{NOTIFICATION_SETTINGS_URL}{APP_ID}"))),
                                ),
                        )
                    }),
                switch(
                    "notifications",
                    "Notifications",
                    self.store.get().notifications,
                    None,
                    |this: &mut Self, cx| {
                        this.store.update(|s| s.notifications = !s.notifications);
                        this.ask_to_notify(cx);
                        cx.notify();
                    },
                    cx,
                ),
                true,
            ))
            .child(sub_heading("Transfers", false))
            .child(row(
                "Download location",
                h_flex()
                    .min_w(px(0.0))
                    .gap(rem(6.0))
                    .child(svg().path("icons/folder.svg").size(rem(13.0)).flex_shrink_0().text_color(rgb(FG_SUBTLE)))
                    .child(path_text("download-dir", Some(download.clone()), FG_MUTED, cx)),
                h_flex().gap(rem(4.0)).child(reveal_button("download-reveal", Some(download), cx)).child(
                    Button::new("choose-dir", "Choose\u{2026}", ButtonStyle::Secondary)
                        .size(ControlSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_download_dir(cx))),
                ),
                false,
            ))
            .child(row(
                "Bandwidth limit",
                desc("Caps every transfer. Also in the rclone menu in the status bar."),
                self.bandwidth_segments(cx),
                true,
            ))
            .child(sub_heading("Keyboard", false))
            .child(row(
                "Keyboard shortcuts",
                desc("Every command and its keys."),
                h_flex().gap(rem(8.0)).child(key_binding(shortcuts)).child(
                    Button::new("settings-shortcuts", "Show all", ButtonStyle::Secondary)
                        .size(ControlSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.set_screen(None, cx);
                            this.open_keybindings(cx);
                        })),
                ),
                true,
            ))
    }

    /// The bandwidth presets as chips (same values as the status-bar menu), plus
    /// Custom: picking it applies the MiB/s field shown beneath.
    fn bandwidth_segments(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.store.get().bwlimit.clone();
        let value = custom_rate(self.settings.bwlimit_field.read(cx).value());
        let custom = custom_mib(current.as_deref()).is_some()
            || (self.settings.bwlimit_custom && current.as_deref() == Some(value.as_str()));
        v_flex()
            .items_end()
            .gap(rem(8.0))
            .child(
                h_flex()
                    .gap(rem(4.0))
                    .children(BANDWIDTH.into_iter().map(|(rate, label)| {
                        let on = !custom && current.as_deref() == rate;
                        chip(SharedString::from(format!("bw-{label}")), label, on).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.settings.bwlimit_custom = false;
                                this.set_bwlimit(rate.map(Into::into), cx)
                            },
                        ))
                    }))
                    .child(chip("bw-custom", "Custom", custom).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings.bwlimit_custom = true;
                        let mib = this.settings.bwlimit_field.read(cx).value();
                        this.set_bwlimit(Some(custom_rate(mib)), cx);
                    }))),
            )
            .when(custom, |el| el.child(self.settings.bwlimit_field.clone()))
    }

    pub(super) fn rclone_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let paths = self.settings.rclone_paths.as_ref();
        let binary = Some(self.settings.rclone_bin.clone()).filter(|s| !s.is_empty());
        let config = paths.map(|p| p.config.clone());
        let cache = paths.map(|p| p.cache.clone());
        let cache_desc = match self.settings.rclone_cache_size {
            Some(b) => format!("{}, shared by every rclone tool on this computer.", human_size(b as i64)),
            None => "Shared by every rclone tool on this computer.".to_string(),
        };
        let bin_override = self.store.get().rclone_path.is_some();
        let config_override = self.store.get().rclone_config_path.is_some();
        v_flex()
            .child(self.rclone_chain(config.as_deref(), cx))
            .child(sub_heading("Locations", false))
            .child(self.rclone_path_row(RcloneField::Binary, binary, bin_override, cx))
            .child(self.rclone_path_row(RcloneField::Config, config, config_override, cx))
            .child(sub_heading("Cache", false))
            .child(row(
                "rclone cache",
                v_flex().min_w(px(0.0)).gap(px(2.0)).child(desc(cache_desc)).child(path_text(
                    "rclone-cache",
                    cache.clone(),
                    FG_SUBTLE,
                    cx,
                )),
                h_flex().gap(rem(4.0)).child(reveal_button("cache-reveal", cache, cx)).child(
                    Button::new("clear-rclone-cache", "Clear\u{2026}", ButtonStyle::Secondary)
                        .size(ControlSize::Small)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.request_clear_rclone_cache(cx))),
                ),
                true,
            ))
    }

    /// rspace → rclone → remotes, with the connection state and Restart: the
    /// same chain the startup screen draws when something is broken.
    fn rclone_chain(&self, config: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let health = self.daemon.read(cx).health().clone();
        let (dot, state) = match health {
            RcHealth::Up => (SUCCESS, "Connected"),
            RcHealth::Down(..) => (DANGER, "Disconnected"),
            RcHealth::Restarting => (FG_SUBTLE, "Restarting\u{2026}"),
            RcHealth::Unknown => (FG_SUBTLE, "Connecting\u{2026}"),
        };
        let version = semver(&self.version);
        let remotes = match self.remotes.len() {
            1 => "1 remote".to_string(),
            n => format!("{n} remotes"),
        };
        let config_name = config
            .and_then(|c| Path::new(c).file_name())
            .map(|n| format!("from {}", n.to_string_lossy()))
            .unwrap_or_else(|| "from your rclone config".into());
        let node = |title: AnyElement, caption: SharedString| {
            v_flex()
                .flex_shrink_0()
                .gap(px(2.0))
                .child(title)
                .child(div().text_xs().text_color(rgb(FG_MUTED)).child(caption))
        };
        let strong =
            |s: String| div().text_size(rem(13.0)).font_weight(FontWeight::SEMIBOLD).child(s).into_any_element();
        let link = || div().flex_1().min_w(rem(24.0)).mx(rem(4.0)).h(px(1.5)).bg(rgb(BORDER_STRONG));
        h_flex()
            .px(rem(16.0))
            .py(rem(14.0))
            .gap(rem(12.0))
            .rounded(rem(8.0))
            .bg(rgb(INSET))
            .border_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(FG))
            .child(node(strong("rspace".into()), VERSION.into()))
            .child(link())
            .child(node(
                h_flex()
                    .gap(rem(6.0))
                    .child(status_dot(dot))
                    .child(strong(format!("rclone {version}")))
                    .into_any_element(),
                state.into(),
            ))
            .child(link())
            .child(node(strong(remotes), config_name.into()))
            .child(div().w(px(1.0)).h(rem(32.0)).mx(rem(4.0)).bg(rgb(BORDER)))
            .child(
                Button::new("settings-restart-rclone", "Restart", ButtonStyle::Secondary)
                    .size(ControlSize::Small)
                    .icon("icons/refresh.svg")
                    .disabled(matches!(self.daemon.read(cx).health(), RcHealth::Restarting))
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.daemon.update(cx, |d, cx| d.restart(false, cx))),
                    ),
            )
    }

    /// One rclone override row: the path and whether it's automatic or custom;
    /// editing opens in place with Browse and a "Save and relaunch".
    fn rclone_path_row(
        &self,
        field: RcloneField,
        current: Option<String>,
        overridden: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, link_id, change_id, reset_id, browse_id, cancel_id, save_id) = match field {
            RcloneField::Binary => {
                ("Binary", "rclone-bin", "change-bin", "reset-bin", "browse-bin", "cancel-bin", "save-bin")
            }
            RcloneField::Config => (
                "Config file",
                "rclone-config",
                "change-config",
                "reset-config",
                "browse-config",
                "cancel-config",
                "save-config",
            ),
        };
        let provenance = if overridden {
            pill("Custom", ACCENT_TEXT).into_any_element()
        } else {
            pill("Automatic", FG_MUTED).into_any_element()
        };
        let editing = self.settings.rclone_edit.as_ref().filter(|(f, _)| *f == field).map(|(_, i)| i.clone());
        if let Some(input) = editing {
            return v_flex()
                .w_full()
                .py(rem(12.0))
                .gap(rem(8.0))
                .border_b_1()
                .border_color(rgb(SEPARATOR))
                .child(
                    h_flex()
                        .gap(rem(8.0))
                        .child(div().flex_1().text_size(rem(13.0)).text_color(rgb(FG)).child(title))
                        .child(provenance),
                )
                .child(
                    h_flex().gap(rem(8.0)).child(div().flex_1().min_w(px(0.0)).child(input)).child(
                        Button::new(browse_id, "Browse\u{2026}", ButtonStyle::Secondary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.browse_rclone_edit(cx))),
                    ),
                )
                .child(
                    h_flex()
                        .gap(rem(8.0))
                        .child(desc("Saving relaunches rspace."))
                        .child(div().flex_1())
                        .child(
                            Button::new(cancel_id, "Cancel", ButtonStyle::Ghost)
                                .size(ControlSize::Small)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_rclone_edit(cx))),
                        )
                        .child(
                            Button::new(save_id, "Save and relaunch", ButtonStyle::Primary)
                                .size(ControlSize::Small)
                                .loading(self.settings.rclone_checking)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_rclone_edit(cx))),
                        ),
                )
                .into_any_element();
        }
        let current_for_edit = current.clone().unwrap_or_default();
        row(
            title,
            h_flex().min_w(px(0.0)).gap(rem(8.0)).child(path_text(link_id, current, FG_MUTED, cx)).child(provenance),
            h_flex()
                .gap(rem(6.0))
                .when(overridden, |el| {
                    el.child(
                        Button::new(reset_id, "Reset", ButtonStyle::Ghost)
                            .size(ControlSize::Small)
                            .tooltip("Use automatic resolution")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.reset_rclone(field, cx))),
                    )
                })
                .child(
                    Button::new(change_id, "Change\u{2026}", ButtonStyle::Secondary).size(ControlSize::Small).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.begin_rclone_edit(field, current_for_edit.clone(), cx)
                        }),
                    ),
                ),
            false,
        )
        .into_any_element()
    }

    pub(super) fn storage_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.app.paths;
        let dirs = [
            ("path-config", "Config", p.config_dir().display().to_string()),
            ("path-data", "Data", p.data_dir().display().to_string()),
            ("path-cache", "Cache", p.cache_dir().display().to_string()),
            ("path-logs", "Logs", p.logs_dir().display().to_string()),
        ];
        let last = dirs.len() - 1;
        v_flex()
            .child(self.storage_usage(cx))
            .child(sub_heading("Folders", false))
            .children(dirs.into_iter().enumerate().map(|(i, (id, label, dir))| {
                h_flex()
                    .h(rem(36.0))
                    .gap(rem(12.0))
                    .when(i != last, |el| el.border_b_1().border_color(rgb(SEPARATOR)))
                    .child(
                        div().w(rem(56.0)).flex_shrink_0().text_size(rem(13.0)).text_color(rgb(FG_MUTED)).child(label),
                    )
                    .child(path_text(id, Some(dir.clone()), FG_MUTED, cx))
                    .child(div().flex_1())
                    .child(reveal_button(SharedString::from(format!("{id}-reveal")), Some(dir), cx))
            }))
            .child(sub_heading("Uninstall", false))
            .child(row(
                "Uninstall rspace",
                desc("Removes the app and all its data. Your rclone config and cloud files stay."),
                Button::new("settings-uninstall", "Uninstall\u{2026}", ButtonStyle::DangerOutline)
                    .size(ControlSize::Small)
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.action_uninstall(&Uninstall, window, cx)),
                    ),
                true,
            ))
    }

    /// What rspace stores, split into what Clean up removes and what it keeps.
    fn storage_usage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (total, clearable) = self.settings.storage_size.unwrap_or_default();
        let kept = total.saturating_sub(clearable);
        let share = if total == 0 { 0.0 } else { clearable as f32 / total as f32 };
        let legend = |color: u32, amount: u64, what: &'static str, detail: &'static str| {
            h_flex()
                .gap(rem(6.0))
                .child(status_dot(color))
                .child(div().text_color(rgb(FG)).child(format!("{} {what}", human_size(amount as i64))))
                .child(div().text_color(rgb(FG_MUTED)).child(detail))
        };
        v_flex()
            .gap(rem(10.0))
            .px(rem(16.0))
            .py(rem(14.0))
            .rounded(rem(8.0))
            .bg(rgb(INSET))
            .border_1()
            .border_color(rgb(BORDER))
            .child(
                h_flex()
                    .gap(rem(8.0))
                    .items_baseline()
                    .child(
                        div()
                            .text_size(rem(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(FG))
                            .child(human_size(total as i64)),
                    )
                    .child(desc("used by rspace"))
                    .child(div().flex_1())
                    .child(
                        Button::new("clean-up", "Clean up\u{2026}", ButtonStyle::Secondary)
                            .size(ControlSize::Small)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.request_cleanup(cx))),
                    ),
            )
            .child(
                h_flex()
                    .h(rem(6.0))
                    .gap(px(2.0))
                    .rounded(rem(3.0))
                    .overflow_hidden()
                    .when(share > 0.0, |el| el.child(div().h_full().w(relative(share)).bg(rgb(ACCENT_TEXT))))
                    .child(div().h_full().flex_1().bg(rgb(BORDER_STRONG))),
            )
            .child(
                h_flex()
                    .gap(rem(24.0))
                    .text_xs()
                    .child(legend(ACCENT_TEXT, clearable, "clearable", "history, old logs"))
                    .child(legend(BORDER_STRONG, kept, "kept", "preferences, pinned remotes")),
            )
    }

    pub(super) fn about_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // `github`: lead with the GitHub mark, for links that land on GitHub's own pages.
        let link = |id: &'static str, label: &'static str, url: String, github: bool, cx: &mut Context<Self>| {
            h_flex()
                .id(id)
                .gap(rem(4.0))
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(ACCENT_TEXT))
                .hover(|s| s.underline())
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&url)))
                .when(github, |el| {
                    el.child(svg().path("icons/github.svg").size(rem(13.0)).mr(rem(2.0)).text_color(rgb(ACCENT_TEXT)))
                })
                .child(label)
                .child(svg().path("icons/external_link.svg").size(rem(11.0)).text_color(rgb(ACCENT_TEXT)))
        };
        let rclone = format!("{} at {}", semver(&self.version), self.settings.rclone_bin);
        v_flex()
            .child(
                h_flex()
                    .gap(rem(16.0))
                    .pt(rem(8.0))
                    .pb(rem(20.0))
                    .border_b_1()
                    .border_color(rgb(SEPARATOR))
                    .child(
                        h_flex()
                            .size(rem(64.0))
                            .flex_shrink_0()
                            .justify_center()
                            .rounded(rem(14.0))
                            .bg(rgb(INSET))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .child(svg().path("logo.svg").size(rem(40.0)).text_color(rgb(FG))),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(rem(4.0))
                            .child(
                                div()
                                    .text_size(rem(18.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(FG))
                                    .child("rspace"),
                            )
                            .child(
                                div()
                                    .text_size(rem(13.0))
                                    .text_color(rgb(FG_MUTED))
                                    .child(format!("Version {VERSION} \u{00b7} a desktop app for rclone")),
                            ),
                    )
                    .child(
                        Button::new("settings-check-updates", "Check for updates", ButtonStyle::Secondary)
                            .icon("icons/refresh.svg")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.check_for_updates(&CheckForUpdates, window, cx)
                            })),
                    ),
            )
            .child(row(
                "Release notes",
                desc("What changed in each version."),
                link("about-releases", "GitHub releases", RELEASES_URL.into(), true, cx),
                false,
            ))
            .child(row(
                "Source code",
                desc("viperadnan-git/rspace"),
                link("about-source", "Open on GitHub", REPO_URL.into(), true, cx),
                false,
            ))
            .child(row(
                "License",
                desc("GPL-3.0-or-later \u{00b7} \u{00a9} Adnan Ahmad"),
                link("about-license", "Read license", format!("{REPO_URL}/blob/main/LICENSE"), false, cx),
                false,
            ))
            .child(row("rclone", desc(rclone), link("about-rclone", "rclone.org", RCLONE_URL.into(), false, cx), true))
    }
}
