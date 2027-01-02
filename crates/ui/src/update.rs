//! In-app updates via `cargo-packager-updater`. A newer version prompts a dialog
//! (Install / Later / Skip); artifacts are signature-verified with the embedded
//! public key. Manual checks fall back to the releases page.

use cargo_packager_updater::{Config, Error, Update, check_update};

use crate::components::update_modal::{UpdateChoice, UpdateModal};

use super::*;

/// Releases page — the fallback when self-update isn't possible.
pub(crate) const RELEASES_URL: &str = "https://github.com/viperadnan-git/rspace/releases/latest";

/// Multi-platform update manifest published on each release; the updater picks
/// its own `{target}-{arch}` entry (e.g. `macos-aarch64`).
const UPDATE_ENDPOINT: &str = "https://github.com/viperadnan-git/rspace/releases/latest/download/latest.json";

/// Public half of the updater signing key (`cargo packager signer generate`).
const UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDhEQ0EzQjRCMUQ5ODAwRUIKUldUckFKZ2RTenZLamZvTXBZQkVNMkx4OXR2NjlsR1kzeGVrZmpRUlhvbEZHRnc0aXFCSWc3RmIK";

/// A newer release the updater found.
struct Available {
    version: String,
    notes: Option<String>,
}

fn updater_config() -> Result<Config, Error> {
    Ok(Config { endpoints: vec![UPDATE_ENDPOINT.parse()?], pubkey: UPDATER_PUBKEY.into(), ..Default::default() })
}

/// The release newer than this build, if any.
fn newer() -> Result<Option<Update>, Error> {
    check_update(env!("CARGO_PKG_VERSION").parse()?, updater_config()?)
}

/// Blocking; run off the main thread.
fn check() -> Result<Option<Available>, Error> {
    Ok(newer()?.map(|u| Available { version: u.version.to_string(), notes: u.body.clone() }))
}

/// Get the new version in place for the next start. Blocking; run off the main thread.
#[cfg(not(windows))]
fn prepare() -> bool {
    matches!(newer(), Ok(Some(update)) if update.download_and_install().is_ok())
}

/// Download the new version's installer, for [`install_on_exit`]. Blocking; run off
/// the main thread.
#[cfg(windows)]
fn prepare() -> bool {
    let Ok(Some(update)) = newer() else { return false };
    let Ok(installer) = update.download() else { return false };
    *INSTALLER.lock().unwrap() = Some((update, installer));
    true
}

#[cfg(windows)]
static INSTALLER: std::sync::Mutex<Option<(Update, Vec<u8>)>> = std::sync::Mutex::new(None);

/// Set by [`restart`]: a plain quit leaves the installer alone, as it starts rspace again.
#[cfg(windows)]
static RESTARTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether an update is downloaded but not installed yet.
pub(crate) fn pending() -> bool {
    #[cfg(windows)]
    return INSTALLER.lock().unwrap().is_some();
    #[cfg(not(windows))]
    false
}

/// Restart rspace, into the update if there is one.
pub(crate) fn restart(cx: &mut App) {
    #[cfg(windows)]
    if pending() {
        RESTARTING.store(true, std::sync::atomic::Ordering::Relaxed);
        return cx.quit();
    }
    cx.restart();
}

/// Run the downloaded installer, which starts rspace again. The updater ends the
/// process as soon as the installer starts, so this comes after everything quitting
/// does; on success it doesn't return.
#[cfg(windows)]
pub(crate) fn install_on_exit() -> Result<(), Error> {
    if RESTARTING.load(std::sync::atomic::Ordering::Relaxed)
        && let Some((update, installer)) = INSTALLER.lock().unwrap().take()
    {
        update.install(installer)?;
    }
    Ok(())
}

impl Workspace {
    pub(crate) fn check_for_updates(&mut self, _: &CheckForUpdates, _: &mut Window, cx: &mut Context<Self>) {
        let toast = self.toast(ToastBody::working("Checking for updates\u{2026}"), cx);
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async { check() }).await;
            this.update(cx, |this, cx| match found {
                Ok(Some(a)) => {
                    this.toasts.update(cx, |t, cx| t.dismiss(toast, cx));
                    this.prompt_update(a, cx);
                }
                Ok(None) => {
                    this.resolve_toast(toast, ToastBody::notice("rspace is up to date"), cx);
                }
                Err(e) => {
                    let body = ToastBody::failed("Couldn\u{2019}t check for updates")
                        .detail(e.to_string())
                        .action("Open releases page", |_, cx| cx.open_url(RELEASES_URL));
                    this.resolve_toast(toast, body, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Launch check: prompt only for a newer, non-skipped version; silent otherwise.
    pub(crate) fn check_updates_on_startup(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async { check() }).await;
            this.update(cx, |this, cx| {
                if let Ok(Some(a)) = found {
                    let skipped = this.store.get().skipped_update_version.clone();
                    if skipped.as_deref() != Some(a.version.as_str()) {
                        this.prompt_update(a, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn prompt_update(&mut self, avail: Available, cx: &mut Context<Self>) {
        let version = avail.version.clone();
        let notes = avail.notes.map(SharedString::from);
        let modal = cx.new(|cx| UpdateModal::new(version.clone(), notes, cx));
        let sub = cx.subscribe(&modal, move |this, _, choice, cx| {
            this.modal = None;
            match choice {
                UpdateChoice::Install => this.install_update(&version, cx),
                UpdateChoice::Later => {}
                UpdateChoice::Skip => this.store.update(|s| s.skipped_update_version = Some(version.clone())),
            }
            cx.notify();
        });
        self.show_modal(ActiveModal::new(modal).subscribe(sub), cx);
    }

    fn install_update(&mut self, version: &str, cx: &mut Context<Self>) {
        // What the last attempt said is old news.
        self.withdraw(UPDATE_TAG, cx);
        let name = format!("rspace {version}");
        let toast = self.toast(ToastBody::working(format!("Downloading {name}\u{2026}")), cx);
        self.installing_update = true;
        self.background_changed(cx);
        cx.spawn(async move |this, cx| {
            let ok = cx.background_executor().spawn(async { prepare() }).await;
            this.update(cx, |this, cx| {
                this.installing_update = false;
                this.background_changed(cx);
                let body = if ok {
                    Self::update_ready(name, cx)
                } else {
                    ToastBody::failed(format!("Couldn\u{2019}t install {name}"))
                        .detail("Download it from the releases page instead.")
                        .action("Open releases page", |_, cx| cx.open_url(RELEASES_URL))
                        .away(UPDATE_TAG)
                };
                this.resolve_toast(toast, body, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Offers to restart into the update `name`, again if work still running makes
    /// the user put it off.
    fn update_ready(name: String, cx: &mut Context<Self>) -> ToastBody {
        let (state, detail) = if cfg!(windows) {
            ("is ready to install", "Restart to install it.")
        } else {
            ("is installed", "Restart to start using it.")
        };
        let title = format!("{name} {state}");
        let restart = Self::toast_action(cx, move |this, cx| {
            if !this.exit(Exit::Restart, cx) {
                let again = Self::update_ready(name.clone(), cx);
                this.toast(again, cx);
            }
        });
        ToastBody::done(title).detail(detail).action("Restart", restart).sticky().away(UPDATE_TAG)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hits the live latest.json: fetch + parse + pubkey + version compare.
    #[test]
    #[ignore = "network"]
    fn updater_sees_the_published_release() {
        let config = updater_config().expect("valid endpoint");
        let update = check_update("0.0.1".parse().unwrap(), config).expect("check succeeds");
        assert!(update.is_some(), "an update is available vs 0.0.1");
    }
}
