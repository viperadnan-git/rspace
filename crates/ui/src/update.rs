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

/// Blocking; run off the main thread.
fn install() -> bool {
    matches!(newer(), Ok(Some(update)) if update.download_and_install().is_ok())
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
            let ok = cx.background_executor().spawn(async { install() }).await;
            this.update(cx, |this, cx| {
                this.installing_update = false;
                this.background_changed(cx);
                let body = if ok {
                    let restart = Self::toast_action(cx, |this, cx| {
                        if this.allow_exit(Exit::Restart, cx) {
                            Exit::Restart.run(cx);
                        }
                    });
                    ToastBody::done(format!("{name} is installed"))
                        .detail("Restart to start using it.")
                        .action("Restart", restart)
                        .sticky()
                } else {
                    ToastBody::failed(format!("Couldn\u{2019}t install {name}"))
                        .detail("Download it from the releases page instead.")
                        .action("Open releases page", |_, cx| cx.open_url(RELEASES_URL))
                };
                this.resolve_toast(toast, body.away(UPDATE_TAG), cx);
            })
            .ok();
        })
        .detach();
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
