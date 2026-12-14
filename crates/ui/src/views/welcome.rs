//! Home: shown when no remote is open. Brand and status on top; first run
//! offers common storage to add, afterwards recent folders (↑/↓ and Enter),
//! mounts and the main starting actions.

use super::*;

/// Common first remotes: (backend, name, how you connect). The last opens the full list.
const QUICK_ADD: [(Option<&str>, &str, &str, &str); 6] = [
    (Some("drive"), "icons/drive.svg", "Google Drive", "Sign in with Google"),
    (Some("dropbox"), "icons/dropbox.svg", "Dropbox", "Sign in with Dropbox"),
    (Some("onedrive"), "icons/onedrive.svg", "OneDrive", "Personal or work account"),
    (Some("s3"), "icons/s3.svg", "Amazon S3", "Also R2, Wasabi, MinIO"),
    (Some("sftp"), "icons/server.svg", "SFTP", "Any server over SSH"),
    (None, "icons/cloud.svg", "Other storage", "Browse every type rclone supports"),
];

fn plural(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// Section label; add a trailing control as a child.
fn section(title: &'static str) -> Div {
    h_flex()
        .h(rem(24.0))
        .px(rem(10.0))
        .pb(rem(4.0))
        .justify_between()
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(FG_SUBTLE))
        .child(title)
}

fn row(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    h_flex().id(id).h(rem(32.0)).px(rem(10.0)).gap(rem(10.0)).rounded_md().text_size(rem(13.0))
}

fn row_icon(path: &'static str) -> impl IntoElement {
    svg().path(path).size(rem(15.0)).flex_shrink_0().text_color(rgb(FG_MUTED))
}

impl Workspace {
    /// `active`: this is the focused group's Home, the one that takes the keyboard.
    pub(crate) fn render_welcome(&self, active: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let first_run = self.remotes.is_empty();
        let recent_len = if first_run { 0 } else { self.recent().len() };
        let cursor =
            (active && recent_len > 0 && self.home_focus.is_focused(window)).then(|| self.home_sel.min(recent_len - 1));
        let body = if first_run {
            self.first_run(cx).into_any_element()
        } else {
            self.returning(cursor, cx).into_any_element()
        };
        h_flex()
            .id("home")
            .when(active, |el| {
                el.track_focus(&self.home_focus)
                    .key_context("Home")
                    .on_action(cx.listener(Self::home_next))
                    .on_action(cx.listener(Self::home_prev))
                    .on_action(cx.listener(Self::home_open))
            })
            .flex_1()
            .min_h(px(0.0))
            .items_start()
            .justify_center()
            .overflow_y_scroll()
            .px(rem(48.0))
            .pt(rem(if recent_len > 0 { 28.0 } else { 32.0 }))
            .pb(rem(24.0))
            .child(body)
    }

    /// Recent folders on remotes that still exist, with each one's remote.
    fn recent(&self) -> Vec<(&rspace_core::RecentFolder, &RemoteInfo)> {
        self.recent_folders
            .iter()
            .filter_map(|f| Some((f, self.remotes.iter().find(|r| r.name == f.remote)?)))
            .take(RECENT_FOLDERS_SHOWN)
            .collect()
    }

    fn home_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.home_sel + 1 < self.recent().len() {
            self.home_sel += 1;
            cx.notify();
        }
    }

    fn home_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.home_sel = self.home_sel.saturating_sub(1);
        cx.notify();
    }

    fn home_open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        self.open_recent(self.home_sel, window, cx);
    }

    fn open_recent(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let recent = self.recent();
        let Some((f, _)) = recent.get(ix.min(recent.len().saturating_sub(1))) else {
            return;
        };
        let (remote, path) = (f.remote.clone(), f.path.clone());
        self.navigate(remote, path, None, cx);
        self.enter_explorer(window, cx);
    }

    /// Logo tile, wordmark and one status line.
    fn brand(&self, status: String) -> impl IntoElement {
        let line = if self.version.is_empty() { status } else { format!("{} \u{b7} {status}", self.version) };
        h_flex()
            .gap(rem(12.0))
            .child(
                h_flex()
                    .size(rem(44.0))
                    .flex_shrink_0()
                    .justify_center()
                    .rounded(rem(10.0))
                    .bg(rgba(OVERLAY))
                    .border_1()
                    .border_color(rgb(SEPARATOR_ELEVATED))
                    .child(svg().path("logo.svg").size(rem(24.0)).text_color(rgb(FG))),
            )
            .child(
                v_flex()
                    .min_w(px(0.0))
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(rem(22.0))
                            .line_height(rem(24.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(FG))
                            .child("rspace"),
                    )
                    .child(div().truncate().text_xs().text_color(rgb(FG_SUBTLE)).child(line)),
            )
    }

    fn first_run(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let config = self
            .settings
            .rclone_paths
            .as_ref()
            .map(|p| p.config.clone())
            .unwrap_or_else(|| "your rclone config file".into());
        v_flex()
            .w(rem(600.0))
            .max_w_full()
            .gap(rem(24.0))
            .child(self.brand("no remotes yet".into()))
            .child(
                v_flex()
                    .gap(rem(8.0))
                    .child(
                        div()
                            .text_size(rem(22.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(FG))
                            .child("Add your first remote"),
                    )
                    .child(div().text_sm().line_height(rem(21.0)).text_color(rgb(FG_MUTED)).child(
                        "A remote is one storage account: a Google Drive, an S3 bucket, a server over SFTP. \
                         Remotes live in your rclone config, so they work in rclone too.",
                    )),
            )
            .child(div().grid().grid_cols(3).gap(rem(8.0)).children(QUICK_ADD.into_iter().map(
                |(kind, icon, name, desc)| {
                    h_flex()
                        .id(name)
                        .items_start()
                        .gap(rem(10.0))
                        .p(rem(12.0))
                        .rounded_lg()
                        .bg(rgb(INSET))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .cursor_pointer()
                        .hover(|s| s.border_color(rgb(BORDER_STRONG)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.begin_add_remote_of(kind.map(Into::into), cx)
                        }))
                        .child(
                            h_flex()
                                .size(rem(30.0))
                                .flex_shrink_0()
                                .justify_center()
                                .rounded(rem(7.0))
                                .bg(rgba(OVERLAY))
                                .child(svg().path(icon).size(rem(16.0)).text_color(rgb(FG))),
                        )
                        .child(
                            v_flex()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(rem(13.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgb(FG))
                                        .child(name),
                                )
                                .child(div().text_xs().text_color(rgb(FG_MUTED)).child(desc)),
                        )
                },
            )))
            .child(
                h_flex()
                    .items_start()
                    .gap(rem(10.0))
                    .p(rem(12.0))
                    .rounded_lg()
                    .bg(rgb(INSET))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(
                        svg()
                            .path("icons/info.svg")
                            .size(rem(15.0))
                            .mt(px(1.0))
                            .flex_shrink_0()
                            .text_color(rgb(FG_MUTED)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(rem(6.0))
                            .child(div().text_size(rem(13.0)).text_color(rgb(FG)).child("Already use rclone?"))
                            .child(div().text_xs().text_color(rgb(FG_MUTED)).child(format!(
                                "rspace reads {config}. If your remotes are elsewhere, point rspace at that file."
                            ))),
                    )
                    .child(
                        Button::new("home-choose-config", "Choose config file\u{2026}", ButtonStyle::Outline)
                            .size(ControlSize::Small)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.open_settings(cx);
                                this.settings.section = SettingsSection::Rclone;
                                let current =
                                    this.settings.rclone_paths.as_ref().map(|p| p.config.clone()).unwrap_or_default();
                                this.begin_rclone_edit(RcloneField::Config, current, cx);
                            })),
                    ),
            )
    }

    fn returning(&self, cursor: Option<usize>, cx: &mut Context<Self>) -> impl IntoElement {
        let mounted: Vec<RemoteInfo> =
            self.remotes.iter().filter(|r| self.mounted.contains(&r.name)).cloned().collect();
        let mut status = plural(self.remotes.len(), "remote");
        if !mounted.is_empty() {
            status.push_str(&format!(" \u{b7} {} mounted", mounted.len()));
        }
        v_flex()
            .w(rem(560.0))
            .max_w_full()
            .gap(rem(24.0))
            .child(self.brand(status))
            .child(self.recent_section(cursor, cx))
            .when(!mounted.is_empty(), |el| el.child(self.mounted_section(mounted, cx)))
            .child(self.start_section(cx))
    }

    /// `cursor`: the keyboard-selected row, while Home has focus.
    fn recent_section(&self, cursor: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let recent = self.recent();
        if recent.is_empty() {
            return self.recent_empty(cx).into_any_element();
        }
        v_flex()
            .gap(px(2.0))
            .child(section("Recent").child(
                div().id("recent-clear").cursor_pointer().hover(|s| s.text_color(rgb(FG))).child("Clear").on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.app.db.clear_recent_folders();
                        this.recent_folders.clear();
                        cx.notify();
                    }),
                ),
            ))
            .children(recent.into_iter().enumerate().map(|(ix, (f, r))| {
                let (parents, leaf) = match f.path.rsplit_once('/') {
                    Some((p, leaf)) => (format!("{} / ", p.replace('/', " / ")), leaf.to_string()),
                    None if f.path.is_empty() => (String::new(), "/".to_string()),
                    None => (String::new(), f.path.clone()),
                };
                let selected = cursor == Some(ix);
                row(("recent", ix))
                    .cursor_pointer()
                    .when(selected, |el| el.bg(rgba(SELECT)))
                    .when(!selected, |el| el.hover(|s| s.bg(rgba(OVERLAY))))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.open_recent(ix, window, cx)))
                    .child(row_icon(remote_icon(&r.kind)))
                    .child(div().w(rem(84.0)).flex_shrink_0().truncate().text_color(rgb(FG)).child(r.name.clone()))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(div().min_w(px(0.0)).truncate().text_color(rgb(FG_SUBTLE)).child(parents))
                            .child(div().flex_shrink_0().text_color(rgb(FG_MUTED)).child(leaf)),
                    )
                    .child(
                        h_flex().w(rem(76.0)).flex_shrink_0().justify_end().text_xs().text_color(rgb(FG_SUBTLE)).map(
                            |el| if selected { el.child(key_binding("\u{21b5}")) } else { el.child(f.opened.label()) },
                        ),
                    )
            }))
            .into_any_element()
    }

    /// Recent's place before anything was opened: says what will appear and
    /// offers the pinned remotes (else the first few) as starts.
    fn recent_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pinned = self.pinned_count();
        let starts: Vec<RemoteInfo> =
            self.ordered_remotes().into_iter().take(if pinned > 0 { pinned.min(3) } else { 3 }).collect();
        let lead = if pinned > 0 { "Start with a pinned remote:" } else { "Start with one of your remotes:" };
        v_flex().gap(px(2.0)).child(section("Recent")).child(
            v_flex()
                .gap(rem(12.0))
                .p(rem(16.0))
                .rounded_lg()
                .border_1()
                .border_dashed()
                .border_color(rgb(BORDER))
                .text_size(rem(13.0))
                .child(
                    v_flex().gap(rem(4.0)).child(div().text_color(rgb(FG)).child("No recent folders yet")).child(
                        div()
                            .text_color(rgb(FG_MUTED))
                            .child(format!("Folders you open show up here, newest first. {lead}")),
                    ),
                )
                .child(h_flex().flex_wrap().gap(rem(6.0)).children(starts.into_iter().enumerate().map(|(ix, r)| {
                    let name = r.name.clone();
                    h_flex()
                        .id(("home-start-remote", ix))
                        .h(rem(26.0))
                        .px(rem(10.0))
                        .gap(rem(6.0))
                        .rounded_md()
                        .bg(rgba(OVERLAY))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(SELECT)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.navigate(name.clone(), String::new(), None, cx);
                            this.enter_explorer(window, cx);
                        }))
                        .child(svg().path(remote_icon(&r.kind)).size(rem(14.0)).text_color(rgb(FG_MUTED)))
                        .child(div().text_color(rgb(FG)).child(r.name))
                }))),
        )
    }

    fn mounted_section(&self, mounted: Vec<RemoteInfo>, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap(px(2.0)).child(section("Mounted")).children(mounted.into_iter().enumerate().map(|(ix, r)| {
            let path = rspace_core::mount_root().map(|root| root.join(&r.name));
            let name = r.name.clone();
            row(("home-mounted", ix))
                .child(row_icon(remote_icon(&r.kind)))
                .child(div().w(rem(84.0)).flex_shrink_0().truncate().text_color(rgb(FG)).child(r.name.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .font_family(MONO_FONT)
                        .text_xs()
                        .text_color(rgb(FG_MUTED))
                        .child(crate::mount_options::mount_path(&r.name)),
                )
                .child(
                    Button::new("home-reveal", crate::SHOW_IN_FILE_MANAGER, ButtonStyle::Secondary)
                        .size(ControlSize::Small)
                        .on_click(move |_, _, cx| {
                            if let Some(p) = &path {
                                cx.open_with_system(p);
                            }
                        }),
                )
                .child(
                    icon_button(("home-unmount", ix), "icons/x.svg", format!("Unmount {name}"))
                        .tip("Unmount")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_mount(name.clone(), cx))),
                )
        }))
    }

    /// The main starting actions with their shortcuts, two per row.
    fn start_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let keymap = cx.key_bindings();
        let os = cx.platform_info().os;
        let actions: [(Box<dyn gpui::Action>, &'static str, &'static str); 4] = [
            (Box::new(TogglePalette), "icons/search.svg", "Search files and commands"),
            (Box::new(ToggleSplit), "icons/git_compare.svg", "Compare two folders"),
            (Box::new(AddRemote), "icons/plus.svg", "Add a remote"),
            (Box::new(ShowKeybindings), "icons/keyboard.svg", "All shortcuts"),
        ];
        v_flex().gap(px(2.0)).child(section("Start")).child(
            div().grid().grid_cols(2).gap_x(rem(8.0)).gap_y(px(2.0)).children(actions.into_iter().enumerate().map(
                |(ix, (action, icon, label))| {
                    let key = keymap
                        .borrow()
                        .bindings_for_action(action.as_ref())
                        .last()
                        .map(|b| crate::keybindings::binding_label(b, os));
                    row(("home-start", ix))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(OVERLAY)))
                        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
                        .child(row_icon(icon))
                        .child(div().flex_1().min_w(px(0.0)).truncate().text_color(rgb(FG)).child(label))
                        .children(key.map(key_binding))
                },
            )),
        )
    }
}
