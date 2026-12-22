//! The rcd (rclone rc daemon) connection: health polling and recovery. A model
//! entity owned by the workspace — it polls the daemon and exposes its health,
//! reaching back only to re-sync the views on recovery. The status-bar button
//! and popover that surface it are rendered by `panels::status`.

use std::time::Instant;

use gpui::WeakEntity;

use super::*;

/// Reachability of the rclone rc daemon.
#[derive(Clone)]
pub(crate) enum RcHealth {
    Unknown,
    Up,
    Down(String),
    /// Daemon is being restarted (a fresh `rcd` is spawning).
    Restarting,
}

/// At most one automatic restart per this long, so an rclone that keeps
/// crashing isn't respawned nonstop.
const AUTO_RESTART_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq)]
enum CrashStep {
    Restart,
    /// Too soon to restart again: say so, once.
    Tell,
    Wait,
}

/// What to do about a crashed daemon, asked on every ping.
#[derive(Default)]
struct Crashes {
    last_restart: Option<Instant>,
    /// The user knows it is down.
    told: bool,
}

impl Crashes {
    fn next(&mut self, now: Instant) -> CrashStep {
        if self.last_restart.is_none_or(|t| now.duration_since(t) >= AUTO_RESTART_EVERY) {
            self.last_restart = Some(now);
            CrashStep::Restart
        } else if !std::mem::replace(&mut self.told, true) {
            CrashStep::Tell
        } else {
            CrashStep::Wait
        }
    }
}

pub(crate) struct DaemonStatus {
    workspace: WeakEntity<Workspace>,
    service: Service,
    health: RcHealth,
    crashes: Crashes,
}

impl DaemonStatus {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        service: Service,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Ping on an interval for the status dot; runs unfocused.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let service = match cx.update(|_, app| this.update(app, |v, _| v.service.clone()).ok()) {
                    Ok(Some(s)) => s,
                    _ => break,
                };
                let (health, crashed) = match service.ping().await {
                    Ok(()) => (RcHealth::Up, false),
                    Err(e) => (RcHealth::Down(e.to_string()), service.daemon_crashed().await),
                };
                let alive = cx
                    .update(|_, app| {
                        this.update(app, |this, cx| {
                            // Don't fight an in-flight restart (it pings the old, dead port).
                            if matches!(this.health, RcHealth::Restarting) {
                                return;
                            }
                            if matches!((&this.health, &health), (RcHealth::Down(_), RcHealth::Up)) {
                                this.crashes.told = false;
                                this.workspace.update(cx, |ws, cx| ws.withdraw(RCLONE_TAG, cx)).ok();
                            }
                            this.health = health;
                            if crashed {
                                this.on_crash(cx);
                            }
                            cx.notify();
                        })
                        .is_ok()
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        })
        .detach();
        Self { workspace, service, health: RcHealth::Unknown, crashes: Crashes::default() }
    }

    pub(crate) fn health(&self) -> &RcHealth {
        &self.health
    }

    fn on_crash(&mut self, cx: &mut Context<Self>) {
        match self.crashes.next(Instant::now()) {
            CrashStep::Restart => {
                tracing::warn!("rclone daemon exited unexpectedly; restarting");
                self.restart(true, cx);
            }
            CrashStep::Tell => {
                self.toast_down("rclone stopped again", "rspace will restart it within a minute.", "Restart now", cx)
            }
            CrashStep::Wait => {}
        }
    }

    /// Tell the user rclone is down, here and through the OS, until it is back.
    fn toast_down(
        &mut self,
        title: &'static str,
        why: impl Into<SharedString>,
        restart: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.crashes.told = true;
        self.workspace
            .update(cx, |ws, cx| {
                let again = Workspace::toast_action(cx, |ws, cx| {
                    ws.daemon.update(cx, |d, cx| d.restart(false, cx));
                });
                ws.toast(ToastBody::failed(title).detail(why).action(restart, again).away(RCLONE_TAG), cx);
            })
            .ok();
    }

    /// Mark the daemon healthy and re-sync the workspace views.
    fn on_daemon_up(&mut self, cx: &mut Context<Self>) {
        self.health = RcHealth::Up;
        self.crashes.told = false;
        self.workspace
            .update(cx, |ws, cx| {
                ws.withdraw(RCLONE_TAG, cx);
                ws.load_remotes(cx);
                if ws.open_remote(cx).is_some() {
                    ws.force_reload_entries(cx);
                }
            })
            .ok();
    }

    /// Re-ping the daemon and refresh the listings (recover a lost connection).
    pub(crate) fn reconnect(&mut self, cx: &mut Context<Self>) {
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = service.ping().await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.on_daemon_up(cx),
                    Err(e) => this.health = RcHealth::Down(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stop and respawn `rcd`, then refresh. The swap-able client means every
    /// in-flight and future call picks up the new endpoint automatically.
    /// Mounts are remounted on the new daemon; any that fail are dropped.
    /// `crashed`: it exited on its own, which the user is told once it is back.
    pub(crate) fn restart(&mut self, crashed: bool, cx: &mut Context<Self>) {
        self.health = RcHealth::Restarting;
        cx.notify();
        // Only a crash: a requested restart comes from inside a workspace update.
        let stranded =
            crashed && self.workspace.read_with(cx, |ws, cx| ws.jobs.read(cx).running_count() > 0).unwrap_or(false);
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = service.restart_daemon().await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(failed) => {
                        this.workspace
                            .update(cx, |ws, cx| {
                                if crashed {
                                    let mut body = ToastBody::notice("rclone stopped and was restarted");
                                    if stranded {
                                        let show = Workspace::toast_action(cx, |ws, cx| {
                                            ws.set_screen(Some(Screen::Tasks), cx)
                                        });
                                        body = body
                                            .detail("Tasks that were running have failed. Try them again from Tasks.")
                                            .action("Show tasks", show);
                                    }
                                    ws.toast(body, cx);
                                }
                                ws.mounts_lost(failed, cx);
                            })
                            .ok();
                        this.on_daemon_up(cx);
                    }
                    Err(e) => {
                        let why = e.to_string();
                        this.health = RcHealth::Down(why.clone());
                        this.toast_down("Couldn\u{2019}t restart rclone", why, "Restart", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_crash_is_told_once_until_the_next_restart() {
        let mut crashes = Crashes::default();
        let start = Instant::now();
        let after = |secs| start + Duration::from_secs(secs);
        assert_eq!(crashes.next(start), CrashStep::Restart);
        assert_eq!(crashes.next(after(10)), CrashStep::Tell);
        assert_eq!(crashes.next(after(13)), CrashStep::Wait);
        assert_eq!(crashes.next(after(60)), CrashStep::Restart);
    }
}
