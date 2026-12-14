//! Pre-flight screen shown when rclone is missing or fails to start.

use super::*;

actions!(setup, [SetupSubmit]);

pub(crate) const REPO_URL: &str = "https://github.com/viperadnan-git/rspace";

pub(crate) struct StatusScreen {
    rclone: RcloneStatus,
    store: SettingsStore,
    path_input: Entity<TextInput>,
    focus_handle: FocusHandle,
    error: Option<SharedString>,
    show_path: bool,
    /// An rclone probe is running (it spawns `rclone version`, off the UI thread).
    checking: bool,
    /// Focus the screen once on open (not every frame, which would steal focus
    /// back from the path input on click).
    focused: bool,
}

impl Focusable for StatusScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl StatusScreen {
    pub(crate) fn new(rclone: RcloneStatus, store: SettingsStore, cx: &mut Context<Self>) -> Self {
        let placeholder = if cfg!(windows) { "C:\\path\\to\\rclone.exe" } else { "/usr/local/bin/rclone" };
        let path_input = cx.new(|cx| TextInput::new(cx, placeholder));
        if let Some(p) = store.get().rclone_path.clone() {
            path_input.update(cx, |i, cx| i.set_text(p, cx));
        }
        Self {
            rclone,
            store,
            path_input,
            focus_handle: cx.focus_handle(),
            error: None,
            show_path: false,
            checking: false,
            focused: false,
        }
    }

    fn submit(&mut self, _: &SetupSubmit, _: &mut Window, cx: &mut Context<Self>) {
        self.do_submit(cx);
    }

    fn do_submit(&mut self, cx: &mut Context<Self>) {
        let path = self.path_input.read(cx).text().trim().to_string();
        if path.is_empty() {
            self.error = Some("Enter the path to the rclone binary".into());
            cx.notify();
            return;
        }
        if self.checking {
            return;
        }
        self.checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let checked = {
                let path = path.clone();
                cx.background_spawn(async move { rspace_rclone_rc::check_path(&path) }).await
            };
            this.update(cx, |this, cx| {
                this.checking = false;
                match checked {
                    Ok(_) => {
                        this.store.update(|s| s.rclone_path = Some(path));
                        cx.restart();
                    }
                    Err(e) => this.error = Some(e.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn check_again(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        let outdated = matches!(self.rclone, RcloneStatus::Outdated { .. });
        self.checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async { rspace_rclone_rc::detect() }).await;
            this.update(cx, |this, cx| {
                this.checking = false;
                this.error = Some(match found {
                    // From "missing", an outdated find still moves on to its own screen.
                    Ok(found) if found.is_supported() || !outdated => return cx.restart(),
                    Ok(found) => format!(
                        "{} — update it, or enter a newer rclone's path below.",
                        rspace_rclone_rc::too_old(&found.version)
                    )
                    .into(),
                    Err(_) => "rclone still isn't detected — install it, or enter its path below.".into(),
                });
                // The message lives in the path disclosure; open it so it's seen.
                this.show_path = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        pick_file_into(self.path_input.clone(), cx);
    }
}

/// How one step of the rspace → rclone → storage diagram is drawn.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Ok,
    Missing,
    Broken,
}

/// One box of the diagram with its caption. A `Missing` box is hollow and dashed.
fn node(inner: impl IntoElement, caption: SharedString, state: Link, tint: Option<u32>) -> impl IntoElement {
    let hollow = state == Link::Missing;
    v_flex()
        .w(rem(64.0))
        .flex_shrink_0()
        .items_center()
        .gap(rem(8.0))
        .child(
            h_flex()
                .size(rem(64.0))
                .justify_center()
                .rounded(rem(14.0))
                .map(|el| {
                    if hollow {
                        el.border(px(1.5)).border_dashed().border_color(rgb(BORDER_STRONG))
                    } else {
                        el.bg(rgb(INSET)).border_1().border_color(rgb(tint.unwrap_or(BORDER)))
                    }
                })
                .child(inner),
        )
        // Captions may be wider than the box; they centre under it without
        // pushing the links apart.
        .child(
            div().w(rem(64.0)).flex().justify_center().child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(rgb(if hollow { FG_SUBTLE } else { FG_MUTED }))
                    .child(caption),
            ),
        )
}

/// The line between two boxes, level with the boxes' centres; a broken link
/// carries an × in the middle.
fn link(state: Link) -> impl IntoElement {
    let line = div().w_full().map(|el| match state {
        Link::Ok => el.border_t(px(1.5)).border_color(rgb(BORDER_STRONG)),
        Link::Missing => el.border_t(px(1.5)).border_dashed().border_color(rgb(BORDER_STRONG)),
        Link::Broken => el.border_t(px(1.5)).border_dashed().border_color(rgb(DANGER)),
    });
    h_flex().relative().flex_1().mx(rem(12.0)).h(rem(64.0)).self_start().items_center().child(line).when(
        state == Link::Broken,
        |el| {
            el.child(
                h_flex()
                    .absolute()
                    .left(relative(0.5))
                    .ml(rem(-10.0))
                    .size(rem(20.0))
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(CANVAS))
                    .child(svg().path("icons/x.svg").size(rem(13.0)).text_color(rgb(DANGER))),
            )
        },
    )
}

/// One numbered step: a ring with the number, the title, and the step's body.
fn step(n: &'static str, title: impl Into<SharedString>, body: impl IntoElement) -> impl IntoElement {
    h_flex()
        .items_start()
        .gap(rem(12.0))
        .child(
            h_flex()
                .mt(px(1.0))
                .size(rem(22.0))
                .flex_shrink_0()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(rgb(BORDER_STRONG))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(FG_MUTED))
                .child(n),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.0))
                .gap(rem(8.0))
                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(FG)).child(title.into()))
                .child(body),
        )
}

fn caption(text: impl Into<SharedString>) -> impl IntoElement {
    div().text_xs().text_color(rgb(FG_MUTED)).child(text.into())
}

impl StatusScreen {
    fn reveal_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_path = true;
        self.path_input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// rspace → rclone → your storage, with the broken link marked.
    fn diagram(&self) -> impl IntoElement {
        let mono = |text: &'static str, color: u32| {
            div()
                .font_family(MONO_FONT)
                .text_size(rem(13.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(text)
        };
        let storage = v_flex()
            .gap(rem(6.0))
            .child(
                h_flex()
                    .gap(rem(6.0))
                    .child(svg().path("icons/drive.svg").size(rem(14.0)).text_color(rgb(FG_MUTED)))
                    .child(svg().path("icons/dropbox.svg").size(rem(14.0)).text_color(rgb(FG_MUTED))),
            )
            .child(
                h_flex()
                    .gap(rem(6.0))
                    .child(svg().path("icons/cloud.svg").size(rem(14.0)).text_color(rgb(FG_MUTED)))
                    .child(svg().path("icons/server.svg").size(rem(14.0)).text_color(rgb(FG_MUTED))),
            );
        let (rclone_state, rclone_tint, rclone_caption, first, second, storage_state): (_, _, SharedString, _, _, _) =
            match &self.rclone {
                RcloneStatus::Error { .. } => {
                    (Link::Ok, Some(DANGER), "Won\u{2019}t start".into(), Link::Ok, Link::Broken, Link::Ok)
                }
                RcloneStatus::Outdated { version, .. } => (
                    Link::Ok,
                    Some(WARNING),
                    format!("{}, too old", semver(version)).into(),
                    Link::Ok,
                    Link::Missing,
                    Link::Missing,
                ),
                _ => (Link::Missing, None, "Not found".into(), Link::Missing, Link::Missing, Link::Missing),
            };
        let rclone_color = if rclone_state == Link::Missing { FG_SUBTLE } else { FG };
        h_flex()
            .w(rem(560.0))
            .max_w_full()
            .items_start()
            .child(node(svg().path("logo.svg").size(rem(30.0)).text_color(rgb(FG)), "rspace".into(), Link::Ok, None))
            .child(link(first))
            .child(node(mono("rclone", rclone_color), rclone_caption, rclone_state, rclone_tint))
            .child(link(second))
            .child(node(storage, "Your storage".into(), storage_state, None))
    }

    /// Install (or update), then check again.
    fn install_steps(&self, update: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let install_url = rspace_rclone_rc::INSTALL_URL.to_string();
        let (major, minor, patch) = rspace_rclone_rc::MIN_VERSION;
        let (title, note): (SharedString, &'static str) = if update {
            ("Update rclone".into(), "Installs the latest release over the old one.")
        } else {
            (
                format!("Install rclone {major}.{minor}.{patch} or newer").into(),
                "rclone.org/install \u{00b7} about a minute",
            )
        };
        v_flex()
            .gap(rem(18.0))
            .child(step(
                "1",
                title,
                h_flex()
                    .gap(rem(12.0))
                    .child(
                        Button::new("setup-install", "Open install guide", ButtonStyle::Primary)
                            .icon("icons/external_link.svg")
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_url(&install_url))),
                    )
                    .child(caption(note)),
            ))
            .child(step(
                "2",
                "Let rspace find it",
                h_flex()
                    .gap(rem(12.0))
                    .child(
                        Button::new("setup-recheck", "Check again", ButtonStyle::Secondary)
                            .icon("icons/refresh.svg")
                            .loading(self.checking)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_again(cx))),
                    )
                    .when(!update, |el| el.child(caption("Looks in your PATH, Homebrew and ~/.local/bin."))),
            ))
    }

    /// rclone's own message and the two ways forward.
    fn error_block(&self, message: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let copy = message.to_string();
        v_flex()
            .gap(rem(18.0))
            // A red edge on the left (gpui borders take one colour, so it's a bar).
            .child(
                h_flex()
                    .items_stretch()
                    .rounded_md()
                    .overflow_hidden()
                    .bg(rgb(INSET))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(div().w(px(3.0)).flex_shrink_0().bg(rgb(DANGER)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .px(rem(12.0))
                            .py(rem(10.0))
                            .font_family(MONO_FONT)
                            .text_xs()
                            .text_color(rgb(FG))
                            .child(message.to_string()),
                    ),
            )
            .child(
                h_flex()
                    .gap(rem(8.0))
                    .child(
                        Button::new("setup-retry", "Try again", ButtonStyle::Primary)
                            .icon("icons/refresh.svg")
                            .loading(self.checking)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_again(cx))),
                    )
                    .child(
                        Button::new("setup-copy", "Copy error", ButtonStyle::Secondary)
                            .icon("icons/copy.svg")
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
                    ),
            )
    }

    /// "Installed somewhere else?": a quiet link that opens a path field.
    fn manual_path(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().pt(rem(14.0)).border_t_1().border_color(rgb(SEPARATOR)).map(|el| {
            if !self.show_path {
                return el.child(
                    h_flex().gap(rem(8.0)).child(caption("Installed somewhere else?")).child(
                        div()
                            .id("setup-reveal-path")
                            .text_xs()
                            .text_color(rgb(ACCENT_TEXT))
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.reveal_path(window, cx)))
                            .child("Set the rclone path"),
                    ),
                );
            }
            el.child(form_field(
                "Path to the rclone binary",
                "",
                false,
                self.error.clone(),
                h_flex()
                    .gap(rem(8.0))
                    .child(div().flex_1().min_w(px(0.0)).child(self.path_input.clone()))
                    .child(
                        Button::new("setup-browse", "Browse\u{2026}", ButtonStyle::Secondary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.browse(cx))),
                    )
                    .child(
                        Button::new("setup-save", "Use", ButtonStyle::Primary)
                            .loading(self.checking)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.do_submit(cx))),
                    ),
            ))
        })
    }
}

/// "rclone v1.68.2" → "1.68.2".
pub(crate) fn semver(version: &str) -> &str {
    version.trim_start_matches("rclone").trim().trim_start_matches('v')
}

impl Render for StatusScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        focus_once(&mut self.focused, &self.focus_handle, window, cx);
        let (major, minor, patch) = rspace_rclone_rc::MIN_VERSION;
        let (heading, sub): (SharedString, SharedString) = match &self.rclone {
            RcloneStatus::Error { .. } => (
                "rclone won\u{2019}t start".into(),
                "rclone is installed, but its background service quit while starting. rclone said:".into(),
            ),
            RcloneStatus::Outdated { path, version } => (
                "rclone is out of date".into(),
                format!(
                    "rspace found rclone {} at {path}. It needs {major}.{minor}.{patch} or newer.",
                    semver(version)
                )
                .into(),
            ),
            _ => (
                "rspace needs rclone".into(),
                "rclone is the free, open-source tool that talks to your storage. Install it once and rspace drives it for you."
                    .into(),
            ),
        };
        let body = match &self.rclone {
            RcloneStatus::Error { message } => self.error_block(message, cx).into_any_element(),
            RcloneStatus::Outdated { .. } => self.install_steps(true, cx).into_any_element(),
            _ => self.install_steps(false, cx).into_any_element(),
        };
        let lead = if window.is_fullscreen() { 12.0 } else { TITLE_BAR_LEAD };
        let title_bar = h_flex()
            .h(px(TITLE_BAR_H))
            .flex_shrink_0()
            .pl(px(lead))
            .gap(rem(6.0))
            .bg(rgb(INSET))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(svg().path("logo.svg").size(rem(15.0)).text_color(rgb(FG)))
            .child(div().text_sm().font_weight(gpui::FontWeight::BOLD).text_color(rgb(FG)).child("rspace"));
        v_flex()
            .size_full()
            .bg(rgb(CANVAS))
            .text_color(rgb(FG))
            .key_context("Setup")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::submit))
            .child(title_bar)
            .child(
                v_flex()
                    .id("setup-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .items_center()
                    .px(rem(32.0))
                    .pt(rem(40.0))
                    .pb(rem(20.0))
                    .gap(rem(28.0))
                    .child(self.diagram())
                    .child(
                        v_flex()
                            .w(rem(560.0))
                            .max_w_full()
                            .gap(rem(22.0))
                            .child(
                                v_flex()
                                    .gap(rem(6.0))
                                    .child(
                                        div()
                                            .text_size(rem(22.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(FG))
                                            .child(heading),
                                    )
                                    .child(div().text_sm().line_height(rem(21.0)).text_color(rgb(FG_MUTED)).child(sub)),
                            )
                            .child(body)
                            .child(self.manual_path(cx)),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("gh-link")
                            .text_xs()
                            .text_color(rgb(FG_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(FG_MUTED)))
                            .tip(REPO_URL)
                            .on_click(|_, _, cx| cx.open_url(REPO_URL))
                            .child("viperadnan-git/rspace"),
                    ),
            )
    }
}
