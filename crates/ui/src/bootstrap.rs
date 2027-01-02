//! App entry point: asset source, window bootstrap, global key bindings.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

/// Matches the packager `identifier`.
pub(crate) const APP_ID: &str = "com.viperadnan.rspace";

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        // Brand mark (transparent; tinted by svg()). app-icon.png/.icns derive
        // from it via scripts/make_icns.sh.
        if path == "logo.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!("../../app/resources/logo.svg").as_slice())));
        }
        macro_rules! icons {
            ($($name:literal),* $(,)?) => {
                match path {
                    $(concat!("icons/", $name, ".svg") => Some(std::borrow::Cow::Borrowed(
                        include_bytes!(concat!("../assets/icons/", $name, ".svg")).as_slice(),
                    )),)*
                    _ => None,
                }
            };
        }
        Ok(icons!(
            "arrow_down",
            "eject",
            "loader",
            "move_vertical",
            "folder",
            "file",
            "file_archive",
            "file_text",
            "video",
            "copy",
            "check",
            "settings",
            "alert",
            "download",
            "upload",
            "folder_open",
            "pin",
            "toggle_left",
            "toggle_right",
            "chevron_up",
            "chevron_down",
            "chevron_left",
            "chevron_right",
            "scissors",
            "clipboard",
            "refresh",
            "trash",
            "circle_check",
            "circle_alert",
            "ban",
            "rotate_ccw",
            "x",
            "edit",
            "cloud",
            "hard_drive",
            "server",
            "database",
            "lock",
            "eye",
            "eye_off",
            "hash",
            "globe",
            "info",
            "image",
            "drive",
            "dropbox",
            "gcs",
            "b2",
            "box",
            "mega",
            "swift",
            "yandex",
            "nextcloud",
            "protondrive",
            "icloud",
            "onedrive",
            "s3",
            "azureblob",
            "smb",
            "googlephotos",
            "internetarchive",
            "zoho",
            "seafile",
            "mailru",
            "sharefile",
            "memory",
            "cache",
            "compress",
            "chunker",
            "union",
            "alias",
            "hasher",
            "owncloud",
            "sidebar_right",
            "split",
            "git_compare",
            "swap",
            "plus",
            "rclone",
            "tasks",
            "github",
            "search",
            "corner_down_left",
            "keyboard",
            "new_folder",
            "external_link"
        ))
    }

    fn list(&self, _path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub enum RcloneStatus {
    Found {
        path: String,
        version: String,
    },
    Missing {
        install_url: String,
    },
    /// Runs, but older than [`rspace_rclone_rc::MIN_VERSION`].
    Outdated {
        path: String,
        version: String,
    },
    Error {
        message: String,
    },
}

/// Startup state. `service` is present only when the daemon started.
pub struct Startup {
    pub rclone: RcloneStatus,
    pub service: Option<Service>,
    pub paths: Paths,
    pub store: SettingsStore,
    pub db: Db,
}

/// The native menu bar. Items dispatch the same actions as the keymap, so gpui
/// shows each shortcut automatically; an item is inert unless the focused view
/// handles its action (the workspace handles all of these).
fn app_menus() -> Vec<Menu> {
    vec![
        Menu::new("rspace").items([
            MenuItem::action("Check for Updates", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings", OpenSettings),
            MenuItem::action("Restart Daemon", RestartDaemon),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", gpui::SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Uninstall rspace", Uninstall),
            MenuItem::action("Quit rspace", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Tab", NewTab),
            MenuItem::action("New Folder", NewFolder),
            MenuItem::action("New File", NewFile),
            MenuItem::separator(),
            MenuItem::action("Add Remote\u{2026}", AddRemote),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Copy", CopyEntry),
            MenuItem::action("Cut", CutEntry),
            MenuItem::action("Paste", PasteEntry),
            MenuItem::separator(),
            MenuItem::action("Rename\u{2026}", Rename),
            MenuItem::action("Delete", DeleteEntry),
            MenuItem::separator(),
            MenuItem::action("Select All", SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Reload", Reload),
            MenuItem::separator(),
            MenuItem::action("Toggle Preview", TogglePreview),
            MenuItem::action("Toggle Tasks", ToggleTasks),
            MenuItem::action("Toggle Sync Panel", ToggleSync),
            MenuItem::action("Toggle Split", ToggleSplit),
            MenuItem::action("Toggle Search", ToggleSearch),
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Reset Zoom", ZoomReset),
        ]),
        Menu::new("Go").items([
            MenuItem::action("Back", GoBack),
            MenuItem::action("Forward", GoForward),
            MenuItem::action("Enclosing Folder", GoUp),
            MenuItem::separator(),
            MenuItem::action("Next Tab", NextTab),
            MenuItem::action("Previous Tab", PrevTab),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::action("Toggle Full Screen", ToggleFullscreen),
        ]),
        Menu::new("Help").items([
            MenuItem::action("Command Palette\u{2026}", TogglePalette),
            MenuItem::action("Keyboard Shortcuts", ShowKeybindings),
        ]),
    ]
}

/// Runs the app until it quits; an error means the main window never opened, or an
/// update couldn't be installed on the way out.
/// macOS exits the process on quit, so there it doesn't return.
pub fn run(startup: Startup) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    crate::dock_quit::install();
    let failure = Rc::new(RefCell::new(None));
    let failed = failure.clone();
    application().with_assets(Assets).run(move |cx: &mut App| {
        // Before any window or notification; Windows shows no notification without it.
        cx.set_app_identity(APP_ID, "rspace");
        // gpui's animations honor this but nothing sets it from the OS.
        // ponytail: read once at launch; toggling the setting needs a relaunch.
        cx.set_reduce_motion(os_reduce_motion());
        keymap::bind(cx);
        crate::background::bind(cx);
        text_input::bind_keys(cx);
        picker::bind_keys(cx);
        cx.set_menus(app_menus());
        cx.on_action(|_: &Quit, cx: &mut App| crate::background::quit(cx));
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let window_bounds = saved_bounds(&startup.db, cx)
            .unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, size(px(1000.0), px(640.0)), cx)));
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                // Taskbar and Alt-Tab label; macOS would draw it over the title bar.
                title: cfg!(windows).then(|| "rspace".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(9.0), px(9.0))),
            }),
            window_bounds: Some(window_bounds),
            // Wayland/X11 icon and grouping.
            app_id: Some(APP_ID.into()),
            ..Default::default()
        };

        let Startup { rclone, service, paths, store, db } = startup;
        match service {
            Some(service) => {
                // Every way out (Quit, restart, last window closed) passes here; on
                // macOS the process exits right after, so `run` never returns.
                let quitting = service.clone();
                cx.on_app_quit(move |_| {
                    quitting.shutdown_blocking();
                    async {}
                })
                .detach();
                let (rclone_bin, version) = match &rclone {
                    RcloneStatus::Found { path, version } => (path.clone(), version.clone()),
                    _ => (String::new(), String::new()),
                };
                let task = cx.open_window(options, |window, cx| {
                    cx.new(|cx| Workspace::new(AppState { service, db, paths }, rclone_bin, version, store, window, cx))
                });
                quit_unless_opened(task, failed, cx);
            }
            None => {
                let task = cx.open_window(options, |_, cx| cx.new(|cx| StatusScreen::new(rclone, store, cx)));
                quit_unless_opened(task, failed, cx);
            }
        }
        cx.activate(true);
    });
    if let Some(failure) = failure.take() {
        return Err(failure);
    }
    #[cfg(windows)]
    {
        use anyhow::Context as _;
        crate::update::install_on_exit().with_context(|| {
            format!("Couldn\u{2019}t install the update. Download it from {}", crate::update::RELEASES_URL)
        })?;
    }
    Ok(())
}

/// The last window geometry, if it still lands on a connected display (a
/// since-unplugged monitor would open the window off-screen).
fn saved_bounds(db: &Db, cx: &App) -> Option<WindowBounds> {
    let g = db.load_ui().window?;
    let bounds = Bounds::new(point(px(g.x), px(g.y)), size(px(g.width), px(g.height)));
    let visible = cx.displays().iter().any(|d| d.bounds().intersects(&bounds));
    visible.then_some(if g.maximized { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) })
}

#[cfg(target_os = "macos")]
fn os_reduce_motion() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(not(target_os = "macos"))]
fn os_reduce_motion() -> bool {
    false
}

/// The main window is the whole app: if it fails to open, quit rather than
/// leave an invisible process running, with the reason in `failure`.
fn quit_unless_opened<V: 'static>(
    task: gpui::Task<anyhow::Result<gpui::WindowHandle<V>>>,
    failure: Rc<RefCell<Option<anyhow::Error>>>,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        if let Err(e) = task.await {
            tracing::error!("failed to open main window: {e:#}");
            failure.replace(Some(e.context("Couldn\u{2019}t open the main window")));
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}
