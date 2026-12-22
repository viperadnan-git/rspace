//! Notifications posted to the OS while the window isn't active, one per user
//! action, and withdrawn once the window has been seen.

use super::*;

/// Tags say where a click leads (see [`Workspace::open_notification`]), so one
/// still works after a relaunch.
const TASK_TAG: &str = "task:";
pub(crate) const RCLONE_TAG: &str = "rclone";
pub(crate) const UPDATE_TAG: &str = "update";

pub(super) fn task_tag(action: usize) -> String {
    format!("{TASK_TAG}{action}")
}

pub(crate) fn mount_tag(remote: &str) -> String {
    format!("mount:{remote}")
}

/// Asks macOS for permission; it prompts once, then repeats the user's answer.
/// Nothing is sent back without one: outside an app bundle, where the API
/// aborts, or in a temporary folder, where macOS refuses without prompting.
#[cfg(target_os = "macos")]
fn request_permission(cx: &App) -> async_channel::Receiver<bool> {
    use objc2::runtime::Bool;
    use objc2_foundation::{NSBundle, NSError};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter,
    };
    use std::ptr::NonNull;

    let (tx, rx) = async_channel::unbounded();
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return rx;
    }
    // The call can wait on the notification service.
    cx.background_executor()
        .spawn(async move {
            let status = block2::RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
                // SAFETY: valid for the duration of the callback.
                let status = unsafe { settings.as_ref() }.authorizationStatus();
                if status != UNAuthorizationStatus::NotDetermined {
                    tx.try_send(status != UNAuthorizationStatus::Denied).ok();
                }
            });
            let answered = block2::RcBlock::new(move |_: Bool, _: *mut NSError| {
                UNUserNotificationCenter::currentNotificationCenter()
                    .getNotificationSettingsWithCompletionHandler(&status);
            });
            UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
                &answered,
            );
        })
        .detach();
    rx
}

pub(crate) struct OsNotifications {
    window_active: bool,
    /// The user's answer to macOS's permission prompt, once known.
    allowed: Option<bool>,
    /// What is posted and not yet seen, by tag.
    posted: HashMap<SharedString, (SharedString, SharedString)>,
}

impl OsNotifications {
    pub(crate) fn new() -> Self {
        Self { window_active: true, allowed: None, posted: HashMap::new() }
    }

    /// An active window shows everything itself, so what was posted goes.
    pub(crate) fn set_window_active(&mut self, active: bool, cx: &App) {
        self.window_active = active;
        if active {
            for (tag, _) in self.posted.drain() {
                cx.dismiss_system_notification(&tag).detach();
            }
        }
    }

    fn withdraw(&mut self, tag: &str, cx: &App) {
        if self.posted.remove(tag).is_some() {
            cx.dismiss_system_notification(tag).detach();
        }
    }

    /// Whether macOS refuses what rspace posts.
    pub(crate) fn blocked(&self) -> bool {
        self.allowed == Some(false)
    }

    fn post(&mut self, tag: SharedString, title: SharedString, body: SharedString, cx: &App) {
        let text = (title, body);
        if self.window_active || self.posted.get(&tag) == Some(&text) {
            return;
        }
        tracing::debug!(%tag, title = %text.0, "notification posted");
        let (title, body) = text.clone();
        cx.show_system_notification(gpui::SystemNotification { tag: tag.clone(), title, body, actions: Vec::new() });
        self.posted.insert(tag, text);
    }
}

impl Workspace {
    /// Ask ahead of the first notification: gpui asks only when it posts one,
    /// which is then lost.
    #[cfg(target_os = "macos")]
    pub(crate) fn ask_to_notify(&self, cx: &mut Context<Self>) {
        if !self.store.get().notifications {
            return;
        }
        let answer = request_permission(cx);
        cx.spawn(async move |this, cx| {
            let Ok(allowed) = answer.recv().await else { return };
            this.update(cx, |this, cx| {
                if this.os.allowed.replace(allowed) != Some(allowed) {
                    tracing::info!(allowed, "notification permission");
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Only macOS asks.
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn ask_to_notify(&self, _: &mut Context<Self>) {}

    /// The answer may have changed in System Settings. Not while the prompt is open.
    pub(crate) fn recheck_permission(&self, cx: &mut Context<Self>) {
        if self.os.allowed.is_some() {
            self.ask_to_notify(cx);
        }
    }

    /// Tell the OS, if the user is away and wants it.
    pub(crate) fn notify_os(
        &mut self,
        tag: impl Into<SharedString>,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        cx: &App,
    ) {
        if self.store.get().notifications {
            self.os.post(tag.into(), title.into(), body.into(), cx);
        }
    }

    /// What was said under `tag`, here and to the OS, no longer holds.
    pub(crate) fn withdraw(&mut self, tag: &str, cx: &mut Context<Self>) {
        self.os.withdraw(tag, cx);
        self.toasts.update(cx, |t, cx| t.withdraw(tag, cx));
    }

    /// A notification was clicked: show what it was about.
    pub(crate) fn open_notification(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_window(window, cx);
        if tag.starts_with(TASK_TAG) {
            self.set_screen(Some(Screen::Tasks), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn posts_only_while_away_and_withdraws_once_seen(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_app_identity("test", "test"));
        let mut os = OsNotifications::new();
        let post = |os: &mut OsNotifications, body: &'static str, cx: &mut TestAppContext| {
            cx.update(|cx| os.post("rclone".into(), "Stopped".into(), body.into(), cx));
            cx.shown_system_notifications().len()
        };
        assert_eq!(post(&mut os, "a", cx), 0, "the window is active");
        cx.update(|cx| os.set_window_active(false, cx));
        assert_eq!(post(&mut os, "a", cx), 1);
        assert_eq!(post(&mut os, "a", cx), 1, "says nothing new");
        assert_eq!(post(&mut os, "b", cx), 2);
        cx.update(|cx| os.withdraw("rclone", cx));
        assert!(cx.delivered_system_notifications().is_empty());
        assert_eq!(post(&mut os, "b", cx), 3, "news again once withdrawn");
        cx.update(|cx| os.set_window_active(true, cx));
        assert!(cx.delivered_system_notifications().is_empty());
        cx.update(|cx| os.set_window_active(false, cx));
        assert_eq!(post(&mut os, "b", cx), 4, "news again once seen");
    }
}
