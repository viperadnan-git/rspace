// No console window in release builds; debug ones keep theirs for the log.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logging;

use anyhow::{Context, Result};
use rspace_core::{Db, Paths, SettingsStore, mount_root, set_mount_dir, set_mount_path};
use rspace_rclone_rc::{Daemon, INSTALL_URL, Rclone, Service, detect, from_path, reap_mount_orphans};
use rspace_ui::{RcloneStatus, Startup, run};

fn resolve_rclone(store: &SettingsStore) -> Option<Rclone> {
    if let Some(path) = store.get().rclone_path.as_deref() {
        if let Some(found) = from_path(path) {
            return Some(found);
        }
        tracing::warn!(path, "configured rclone path is invalid; falling back to detection");
    }
    detect().ok()
}

#[cfg(not(windows))]
fn main() -> Result<()> {
    launch()
}

/// Release builds have no console, so what ends the app is shown in a dialog.
#[cfg(windows)]
fn main() -> Result<()> {
    // gpui panics when it can't start (no usable graphics device).
    match std::panic::catch_unwind(launch) {
        Ok(result) => result.inspect_err(|e| show_error(&format!("rspace couldn\u{2019}t start.\n\n{e:#}"))),
        Err(panic) => {
            let reason = panic.downcast_ref::<String>().map(String::as_str);
            let reason = reason.or_else(|| panic.downcast_ref::<&str>().copied()).unwrap_or("Unknown error");
            show_error(&format!("rspace stopped because of an error.\n\n{reason}"));
            std::panic::resume_unwind(panic)
        }
    }
}

#[cfg(windows)]
fn show_error(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};

    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), windows_sys::core::w!("rspace"), MB_ICONERROR) };
}

fn launch() -> Result<()> {
    let paths = Paths::resolve()?;
    paths.ensure().context("Couldn\u{2019}t create the data folders")?;
    // Held until the process exits so the background log writer flushes.
    let _log_guard = logging::init(paths.logs_dir())?;
    tracing::info!(
        config = %paths.config_dir().display(),
        data = %paths.data_dir().display(),
        cache = %paths.cache_dir().display(),
        "storage ready"
    );

    let store = SettingsStore::load(paths.settings_path());
    let db = Db::open(&paths.db_path(), &paths.history_db_path());

    // Point every rclone invocation (rcd, mounts, detection) at a custom config
    // file via the env var rclone reads. Safe: startup is single-threaded, before
    // the runtime or UI spawn any threads.
    if let Some(config) = store.get().rclone_config_path.clone() {
        unsafe { std::env::set_var("RCLONE_CONFIG", config) };
    }

    // Before any exit below: the UI can start the daemon later (setup, Check again).
    set_mount_dir(store.get().mount_dir.as_ref().map(Into::into));
    let mount_paths = db.load_mount_paths();
    for (remote, path) in &mount_paths {
        set_mount_path(remote, Some(path.into()));
    }
    let custom_mounts: Vec<std::path::PathBuf> = mount_paths.into_iter().map(|(_, p)| p.into()).collect();

    let Some(found) = resolve_rclone(&store) else {
        return run(Startup {
            rclone: RcloneStatus::Missing { install_url: INSTALL_URL.to_string() },
            service: None,
            paths: paths.clone(),
            store,
            db: db.clone(),
        });
    };
    tracing::info!(path = %found.path.display(), version = %found.version, "rclone detected");
    if !found.is_supported() {
        tracing::warn!(version = %found.version, "rclone is older than the supported minimum");
        return run(Startup {
            rclone: RcloneStatus::Outdated { path: found.path.display().to_string(), version: found.version },
            service: None,
            paths: paths.clone(),
            store,
            db: db.clone(),
        });
    }

    // Clear any mount left by a crashed previous run before starting fresh.
    if let Some(root) = mount_root() {
        reap_mount_orphans(&root, &custom_mounts);
    }

    // reqwest's reactor lives on this runtime; the UI dispatches RC calls to it.
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let pidfile = paths.pid_path();

    let bwlimit = store.get().bwlimit.clone();
    match runtime.block_on(Daemon::start(found.path.clone(), pidfile, paths.rclone_log_path(), bwlimit)) {
        Ok(daemon) => {
            let service = Service::from_daemon(runtime.handle().clone(), daemon);
            service.install_signal_cleanup();
            run(Startup {
                rclone: RcloneStatus::Found { path: found.path.display().to_string(), version: found.version },
                service: Some(service.clone()),
                paths: paths.clone(),
                store,
                db: db.clone(),
            })
        }
        Err(e) => {
            tracing::error!(error = %e, "rcd failed to start");
            run(Startup {
                rclone: RcloneStatus::Error { message: e.to_string() },
                service: None,
                paths: paths.clone(),
                store,
                db: db.clone(),
            })
        }
    }
}
