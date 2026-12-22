//! The rcd (rclone rc daemon) connection: health polling and recovery. A model
//! entity owned by the workspace — it polls the daemon and exposes its health,
//! reaching back only to re-sync the views on recovery. The status-bar button
//! and popover that surface it are rendered by `panels::status`.

use std::time::Instant;

use gpui::WeakEntity;

use super::*;

/// Reachability of the rclone rc daemon.
#[derive(Clone, PartialEq)]
pub(crate) enum RcHealth {
    Unknown,
    Up,
    Down(DownCause, String),
    /// Daemon is being restarted (a fresh `rcd` is spawning).
    Restarting,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DownCause {
    /// It exited; rspace restarts it on its own.
    Stopped,
    RestartFailed,
    /// Still running, but not answering.
    Unreachable,
}

impl RcHealth {
    /// The health after a ping. Why a restart failed says more than the failed
    /// pings that follow, so it stays.
    fn pinged(&self, error: Option<String>, crashed: bool) -> Self {
        match (error, self) {
            (None, _) => Self::Up,
            (Some(_), Self::Down(DownCause::RestartFailed, _)) if crashed => self.clone(),
            (Some(e), _) => Self::Down(if crashed { DownCause::Stopped } else { DownCause::Unreachable }, e),
        }
    }
}

/// At most one automatic restart per this long, so an rclone that keeps
/// crashing isn't respawned nonstop.
const AUTO_RESTART_EVERY: Duration = Duration::from_secs(60);
/// [`AUTO_RESTART_EVERY`], as the user is told.
pub(crate) const RESTARTS_SOON: &str = "rspace will restart it within a minute.";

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
                let error = service.ping().await.err().map(|e| e.to_string());
                let crashed = error.is_some() && service.daemon_crashed().await;
                let alive = cx
                    .update(|_, app| {
                        this.update(app, |this, cx| {
                            // Don't fight an in-flight restart (it pings the old, dead port).
                            if matches!(this.health, RcHealth::Restarting) {
                                return;
                            }
                            if error.is_none() && matches!(this.health, RcHealth::Down(..)) {
                                this.on_daemon_up(cx);
                                return;
                            }
                            this.set_health(this.health.pinged(error, crashed), cx);
                            if crashed {
                                this.on_crash(cx);
                            }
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

    /// The only place health changes: once up, what was said of it being down
    /// no longer holds. Every ping lands here, so no change must cost no redraw.
    fn set_health(&mut self, health: RcHealth, cx: &mut Context<Self>) {
        if self.health == health {
            return;
        }
        if matches!(health, RcHealth::Up) {
            self.crashes.told = false;
            self.workspace.update(cx, |ws, cx| ws.withdraw(RCLONE_TAG, cx)).ok();
        }
        self.health = health;
        cx.notify();
    }

    fn on_crash(&mut self, cx: &mut Context<Self>) {
        match self.crashes.next(Instant::now()) {
            CrashStep::Restart => {
                tracing::warn!("rclone daemon exited unexpectedly; restarting");
                self.restart(true, cx);
            }
            CrashStep::Tell => self.toast_down("rclone stopped again", RESTARTS_SOON, "Restart now", cx),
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
        self.set_health(RcHealth::Up, cx);
        self.workspace
            .update(cx, |ws, cx| {
                ws.load_remotes(cx);
                if ws.open_remote(cx).is_some() {
                    ws.force_reload_entries(cx);
                }
            })
            .ok();
    }

    /// Stop and respawn `rcd`, then refresh. The swap-able client means every
    /// in-flight and future call picks up the new endpoint automatically.
    /// Mounts are remounted on the new daemon; any that fail are dropped.
    /// `crashed`: it exited on its own, which the user is told once it is back.
    pub(crate) fn restart(&mut self, crashed: bool, cx: &mut Context<Self>) {
        // Retried every minute, so a failure is told only the first time.
        let told = crashed && matches!(self.health, RcHealth::Down(DownCause::RestartFailed, _));
        self.set_health(RcHealth::Restarting, cx);
        // Only a crash: a requested restart comes from inside a workspace update.
        let stranded =
            crashed && self.workspace.read_with(cx, |ws, cx| ws.jobs.read(cx).running_count() > 0).unwrap_or(false);
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let result = service.restart_daemon().await;
            this.update(cx, |this, cx| match result {
                Ok(failed) => {
                    this.workspace
                        .update(cx, |ws, cx| {
                            if crashed {
                                let mut body = ToastBody::notice("rclone stopped and was restarted");
                                if stranded {
                                    let show =
                                        Workspace::toast_action(cx, |ws, cx| ws.set_screen(Some(Screen::Tasks), cx));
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
                    this.set_health(RcHealth::Down(DownCause::RestartFailed, why.clone()), cx);
                    if !told {
                        this.toast_down("Couldn\u{2019}t restart rclone", why, "Try again", cx);
                    }
                }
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
    fn a_failed_restart_keeps_its_reason() {
        let failed = RcHealth::Down(DownCause::RestartFailed, "no such file".into());
        let ping = || Some("connection refused".to_string());
        assert!(
            matches!(failed.pinged(ping(), true), RcHealth::Down(DownCause::RestartFailed, e) if e == "no such file")
        );
        assert!(matches!(RcHealth::Up.pinged(ping(), true), RcHealth::Down(DownCause::Stopped, _)));
        assert!(matches!(RcHealth::Up.pinged(ping(), false), RcHealth::Down(DownCause::Unreachable, _)));
        assert!(matches!(failed.pinged(None, false), RcHealth::Up));
    }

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
