//! Settings › Mounts: where mounts appear, running on with the window closed,
//! what mounts at startup, and the options for remotes without their own.

use rspace_core::MountConfig;

use super::*;
use crate::mount_options::{mode_hint, mode_options, tilde};
use crate::text_input::TextInputEvent;

/// Where the app waits while the window is closed.
const BACKGROUND: &str = if cfg!(target_os = "macos") { "Dock" } else { "tray" };

/// The default cache-limit fields, holding `limits`; edits commit while valid.
pub(crate) fn mount_limit_fields(
    limits: &MountConfig,
    cx: &mut Context<Workspace>,
) -> (Entity<TextInput>, Entity<TextInput>) {
    let field = |placeholder: &str, text: String, cx: &mut Context<Workspace>| {
        let field = cx.new(|cx| {
            let mut field = TextInput::new(cx, placeholder.to_string());
            field.set_text(text, cx);
            field
        });
        cx.subscribe(&field, |this, _, event, cx| {
            if let TextInputEvent::Changed = event {
                this.commit_mount_limits(cx);
            }
        })
        .detach();
        field
    };
    // "1h" is rclone's own default for --vfs-cache-max-age.
    (field("No limit", limits.cache_max_size.clone(), cx), field("1h", limits.cache_max_age.clone(), cx))
}

impl Workspace {
    pub(super) fn mounts_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.store.get();
        let root = rspace_core::mount_root();
        let busy = !self.mounts.is_empty();
        let custom_root = settings.mount_dir.is_some();
        let keep = settings.keep_running;
        let mode = settings.mount_defaults.cache_mode;
        // Why the default cache limits aren't saved, if they aren't.
        let limits_error =
            self.settings.mount_size_field.read(cx).error().or_else(|| self.settings.mount_age_field.read(cx).error());
        let choose = Button::new("mount-root-choose", "Choose\u{2026}", ButtonStyle::Secondary)
            .size(ControlSize::Small)
            .disabled(busy)
            .when(busy, |b| b.tooltip("Unmount everything to move it"))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_mount_dir(cx)));
        v_flex()
            .child(sub_heading("Location", true))
            .child(row(
                "Mount folder",
                h_flex()
                    .min_w(px(0.0))
                    .gap(rem(6.0))
                    .child(svg().path("icons/folder.svg").size(rem(13.0)).flex_shrink_0().text_color(rgb(FG_SUBTLE)))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .font_family(MONO_FONT)
                            .text_xs()
                            .text_color(rgb(FG_MUTED))
                            .child(root.as_deref().map(tilde).unwrap_or_default()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(FG_SUBTLE))
                            .child("\u{2014} each remote is a folder inside"),
                    ),
                h_flex()
                    .gap(rem(4.0))
                    .child(reveal_button("mount-root-reveal", root.map(|p| p.display().to_string()), cx))
                    .when(custom_root, |el| {
                        el.child(
                            Button::new("mount-root-reset", "Use default", ButtonStyle::Ghost)
                                .size(ControlSize::Small)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.set_mount_dir(None, cx))),
                        )
                    })
                    .child(choose),
                false,
            ))
            .child(row(
                "Keep running when the window closes",
                desc(format!(
                    "While anything is mounted, rspace stays in the {BACKGROUND} so mounts stay up. Quit from the \
                     {BACKGROUND} to unmount."
                )),
                switch(
                    "keep-running",
                    "Keep running when the window closes",
                    keep,
                    None,
                    |this: &mut Self, cx| {
                        this.store.update(|s| s.keep_running = !s.keep_running);
                        cx.notify();
                    },
                    cx,
                ),
                true,
            ))
            .child(sub_heading("Mount at startup", false))
            .child(self.startup_checklist(cx))
            .child(sub_heading("Defaults for new mounts", false))
            .child(row(
                "File cache",
                desc(format!("For remotes you haven\u{2019}t set up. {}", mode_hint(mode))),
                div().w(rem(240.0)).child(segmented(
                    "mount-default-mode",
                    &mode_options(),
                    mode,
                    |this: &mut Self, mode, cx| {
                        this.store.update(|s| s.mount_defaults.cache_mode = mode);
                        cx.notify();
                    },
                    cx,
                )),
                false,
            ))
            .child(row(
                "Cache limits",
                match limits_error {
                    Some(e) => div().text_xs().text_color(rgb(DANGER)).child(e),
                    None => desc("Size and age of each remote\u{2019}s cache. Cached files live in rclone\u{2019}s cache; see Storage."),
                },
                h_flex()
                    .gap(rem(8.0))
                    .child(div().w(rem(96.0)).child(self.settings.mount_size_field.clone()))
                    .child(div().w(rem(72.0)).child(self.settings.mount_age_field.clone())),
                true,
            ))
    }

    /// Every remote, three to a row, checked if it mounts at startup; a dot
    /// marks the ones mounted now.
    fn startup_checklist(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let remotes = self.ordered_remotes();
        if remotes.is_empty() {
            return v_flex().py(rem(8.0)).child(desc("Add a remote to choose what mounts at startup."));
        }
        v_flex()
            .gap(rem(8.0))
            .pt(rem(8.0))
            .pb(rem(4.0))
            .child(desc("Checked remotes mount when rspace opens. The dot marks what\u{2019}s mounted now."))
            .child(div().grid().grid_cols(3).gap(rem(4.0)).children(remotes.into_iter().map(|r| {
                let on = self.mounts_at_startup(&r.name);
                let mounted = self.is_mounted(&r.name);
                let name = r.name.clone();
                h_flex()
                    .id(SharedString::from(format!("startup-{}", r.name)))
                    .min_w(px(0.0))
                    .h(rem(30.0))
                    .px(rem(8.0))
                    .gap(rem(8.0))
                    .rounded_md()
                    .cursor_pointer()
                    .when(on, |el| el.bg(rgba(OVERLAY)))
                    .hover(|s| s.bg(rgba(OVERLAY)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_mount_at_startup(&name, !on, cx)))
                    .child(Checkbox::new(SharedString::from(format!("startup-box-{}", r.name)), on))
                    .child(svg().path(remote_icon(&r.kind)).size(rem(14.0)).flex_shrink_0().text_color(rgb(FG_MUTED)))
                    .child(div().flex_1().min_w(px(0.0)).truncate().text_size(rem(13.0)).child(r.name))
                    .when(mounted, |el| el.child(status_dot(SUCCESS)))
            })))
    }
}
