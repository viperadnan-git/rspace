mod logging;

use anyhow::Result;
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

fn main() -> Result<()> {
    let paths = Paths::resolve()?;
    paths.ensure()?;
    // Held until the process exits so the background log writer flushes.
    let _log_guard = logging::init(paths.logs_dir());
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
        run(Startup {
            rclone: RcloneStatus::Missing { install_url: INSTALL_URL.to_string() },
            service: None,
            paths: paths.clone(),
            store,
            db: db.clone(),
        });
        return Ok(());
    };
    tracing::info!(path = %found.path.display(), version = %found.version, "rclone detected");
    if !found.is_supported() {
        tracing::warn!(version = %found.version, "rclone is older than the supported minimum");
        run(Startup {
            rclone: RcloneStatus::Outdated { path: found.path.display().to_string(), version: found.version },
            service: None,
            paths: paths.clone(),
            store,
            db: db.clone(),
        });
        return Ok(());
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
            });
        }
        Err(e) => {
            tracing::error!(error = %e, "rcd failed to start");
            run(Startup {
                rclone: RcloneStatus::Error { message: e.to_string() },
                service: None,
                paths: paths.clone(),
                store,
                db: db.clone(),
            });
        }
    }
    Ok(())
}
