//! Unlocking an encrypted rclone config: the password modal, plus the Keychain
//! round-trip that skips it on later launches. The daemon starts with
//! `--ask-password=false`, so a locked config surfaces as
//! [`ServiceError::is_config_locked`] and lands here.

use gpui::{ClickEvent, Entity, EventEmitter, FocusHandle, Focusable};

use super::*;

actions!(unlock, [UnlockSubmit, UnlockCancel]);
use crate::text_input::TextInput;

/// Keychain entry per config file, so switching configs never feeds one file's
/// password to another.
fn keychain_url(config_path: &str) -> String {
    format!("rspace-rclone-config:{config_path}")
}

pub(crate) enum UnlockEvent {
    Submit { password: String, remember: bool },
    Dismiss,
}

const TITLE: &str = "Unlock rclone config";

pub(crate) struct UnlockModal {
    focus_handle: FocusHandle,
    input: Entity<TextInput>,
    remember: bool,
    remember_focus: FocusHandle,
    /// A verification is in flight: ignore repeat submits.
    busy: bool,
    focused: bool,
}

impl EventEmitter<UnlockEvent> for UnlockModal {}

impl Focusable for UnlockModal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl UnlockModal {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            input: cx.new(|cx| TextInput::new(cx, "Config password").masked(true)),
            remember: true,
            remember_focus: cx.focus_handle(),
            busy: false,
            focused: false,
        }
    }

    fn emit_submit(&mut self, cx: &mut Context<Self>) {
        let password = self.input.read(cx).text().to_string();
        if self.busy || password.is_empty() {
            return;
        }
        self.busy = true;
        self.input.update(cx, |i, cx| i.set_error(None, cx));
        cx.emit(UnlockEvent::Submit { password, remember: self.remember });
        cx.notify();
    }

    /// Verification failed: show why and let the user retry.
    fn reject(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.busy = false;
        self.input.update(cx, |i, cx| i.set_error(Some(message.into()), cx));
        cx.notify();
    }

    fn submit(&mut self, _: &UnlockSubmit, _: &mut Window, cx: &mut Context<Self>) {
        self.emit_submit(cx);
    }

    fn cancel(&mut self, _: &UnlockCancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(UnlockEvent::Dismiss);
    }
}

impl Render for UnlockModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input_focus = self.input.read(cx).focus_handle(cx);
        focus_once(&mut self.focused, &input_focus, window, cx);
        modal_card("unlock-card", TITLE, &self.focus_handle, cx)
            .key_context("modal Unlock")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::cancel))
            .w(rem(400.0))
            .gap(rem(16.0))
            .child(dialog_head(
                Some(("icons/lock.svg", ACCENT_TEXT)),
                TITLE,
                Some("Your config file is encrypted. Enter its password to load your remotes.".into()),
            ))
            .child(form_field("Config password", "", false, self.input.read(cx).error(), self.input.clone()))
            .child(
                Checkbox::new("unlock-remember", self.remember)
                    .label(if cfg!(target_os = "macos") { "Remember in Keychain" } else { "Remember password" })
                    .description("Unlocks automatically next time.")
                    .focus(&self.remember_focus)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.remember = !this.remember;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt(rem(4.0))
                    .gap(rem(8.0))
                    .child(
                        Button::new("unlock-cancel", "Continue without remotes", ButtonStyle::Ghost)
                            .tight()
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(UnlockEvent::Dismiss))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("unlock-submit", "Unlock", ButtonStyle::Primary)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.emit_submit(cx))),
                    ),
            )
    }
}

impl Workspace {
    /// The config is encrypted and locked: try the Keychain's password, else ask.
    pub(crate) fn unlock_config(&mut self, cx: &mut Context<Self>) {
        if self.modal_is::<UnlockModal>() {
            return;
        }
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let Ok(paths) = service.config_paths().await else {
                this.update(cx, |this, cx| this.ask_unlock(None, cx)).ok();
                return;
            };
            let url = keychain_url(&paths.config);
            let Ok(read) = this.update(cx, |_, cx| cx.read_credentials(&url)) else {
                return;
            };
            let stored = read.await.ok().flatten().and_then(|(_, p)| String::from_utf8(p).ok());
            if let Some(password) = stored
                && service.unlock_config(password).await.is_ok()
            {
                this.update(cx, |this, cx| this.on_config_unlocked(cx)).ok();
                return;
            }
            this.update(cx, |this, cx| this.ask_unlock(Some(url), cx)).ok();
        })
        .detach();
    }

    /// Show the password modal. `url` is the Keychain entry to update, or `None`
    /// when the config path is unknown (nothing is remembered then).
    fn ask_unlock(&mut self, url: Option<String>, cx: &mut Context<Self>) {
        if self.modal_is::<UnlockModal>() {
            return;
        }
        let modal = cx.new(UnlockModal::new);
        let sub = cx.subscribe(&modal, move |this, modal, event, cx| match event {
            UnlockEvent::Submit { password, remember } => {
                let (password, remember) = (password.clone(), *remember);
                let (service, url) = (this.app.service.clone(), url.clone());
                cx.spawn(async move |this, cx| {
                    let result = service.unlock_config(password.clone()).await;
                    this.update(cx, |this, cx| match result {
                        Ok(()) => {
                            if let Some(url) = url {
                                let task = if remember {
                                    cx.write_credentials(&url, "rclone", password.as_bytes())
                                } else {
                                    cx.delete_credentials(&url)
                                };
                                task.detach_and_log_err(cx);
                            }
                            this.modal = None;
                            this.on_config_unlocked(cx);
                        }
                        Err(e) => {
                            let message =
                                if e.is_config_locked() { "Wrong password".to_string() } else { e.to_string() };
                            modal.update(cx, |m, cx| m.reject(message, cx));
                        }
                    })
                    .ok();
                })
                .detach();
            }
            UnlockEvent::Dismiss => {
                this.modal = None;
                let body = ToastBody::notice("Your rclone config is locked")
                    .detail("Remotes are unavailable until you unlock it.");
                this.toast(body, cx);
                cx.notify();
            }
        });
        self.show_modal(ActiveModal::new(modal).subscribe(sub), cx);
    }

    fn on_config_unlocked(&mut self, cx: &mut Context<Self>) {
        self.load_remotes(cx);
        if self.open_remote(cx).is_some() {
            self.force_reload_entries(cx);
        }
        cx.notify();
    }
}
