//! Running on with the window closed while tasks run or remotes are mounted:
//! closing would quit, and quitting stops both. It quits by itself once neither
//! is left, unless something failed. A tray icon (the menu bar on macOS) lists
//! them; macOS also keeps the app in the Dock, with a Dock menu of the mounts.

use super::*;

/// How long the app stays once idle, so finishing isn't cut short and the
/// window can still be reopened.
const QUIT_DELAY: Duration = Duration::from_secs(5);

/// The window was closed to the Dock or tray.
pub(crate) struct Hidden {
    /// Failed tasks at that point: already seen, so they don't hold the app open.
    failed_before: usize,
    /// Failed mounts at that point, likewise; one tried again counts anew.
    failed_mounts: HashSet<String>,
    /// Quits after [`QUIT_DELAY`]; dropped, and so cancelled, when work appears.
    quit: Option<gpui::Task<()>>,
}

/// Tasks that keep a hidden app open.
#[derive(Clone, Copy, PartialEq, Default)]
struct Tasks {
    running: usize,
    /// Failed since the window was hidden.
    failed: usize,
}

/// Whether closing the window should leave the app running. A failed mount is
/// nothing to keep up.
fn has_work(running: usize, installing: bool, mounts: &HashMap<String, MountState>) -> bool {
    running > 0 || installing || mounts.values().any(|m| !matches!(m, MountState::Failed(_)))
}

/// Whether a hidden app has nothing left to do or to report, given the failed
/// mounts already seen.
fn is_idle(tasks: Tasks, installing: bool, mounts: &HashMap<String, MountState>, seen: &HashSet<String>) -> bool {
    tasks == Tasks::default() && !installing && mounts.keys().all(|name| seen.contains(name))
}

/// Quit a hidden app that is done, unless its window turns out to be on screen: a
/// window manager may ignore the request to minimize it, and macOS can show it
/// again without activating it.
fn quit_if_hidden(cx: &mut App) {
    let mut shown = false;
    with_workspace(cx, |ws, window, cx| {
        shown = is_shown(window);
        if shown {
            ws.window_shown(cx);
        }
    });
    if !shown {
        tracing::info!("nothing left to do in the background; quitting");
        // An update that finished downloading with the window hidden goes in now.
        exit(if crate::update::pending() { Exit::Restart } else { Exit::Quit }, cx);
    }
}

/// Dock menu: an action on a remote's mount.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = rspace, no_json)]
pub(crate) struct DockMountAction(pub String, pub MountAction);

/// App-level handlers: a Dock, tray or notification click arrives with the
/// window hidden, where no view would receive it.
pub(crate) fn bind(cx: &mut App) {
    cx.on_action(|a: &DockMountAction, cx| with_workspace(cx, |ws, _, cx| ws.run_mount_action(&a.0, a.1, cx)));
    cx.on_system_notification_response(|response, cx| {
        with_workspace(cx, |ws, window, cx| ws.open_notification(&response.tag, window, cx))
    });
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    tray::listen(cx);
    #[cfg(target_os = "macos")]
    crate::dock_quit::listen(cx);
}

pub(crate) fn quit(cx: &mut App) {
    exit(Exit::Quit, cx);
}

/// Exit with no window focused (hidden, or the status screen): still guarded
/// while the workspace has work to lose, shown for the answer.
fn exit(exit: Exit, cx: &mut App) {
    let Some(handle) = cx.windows().iter().find_map(|w| w.downcast::<Workspace>()) else {
        return exit.run(cx);
    };
    let allowed = handle.update(cx, |ws, _, cx| ws.allow_exit(exit, cx)).unwrap_or(true);
    if allowed {
        exit.run(cx);
    } else {
        with_workspace(cx, |ws, window, cx| ws.show_window(window, cx));
    }
}

fn with_workspace(cx: &mut App, f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)) {
    if let Some(handle) = cx.windows().iter().find_map(|w| w.downcast::<Workspace>()) {
        handle.update(cx, |ws, window, cx| f(ws, window, cx)).ok();
    }
}

impl Workspace {
    /// Hide instead of closing while there is work, unless turned off in
    /// Settings › General. Returns whether the window was kept.
    pub(crate) fn keep_running_on_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let jobs = self.jobs.read(cx);
        if !self.store.get().keep_running || !has_work(jobs.running_count(), self.installing_update, &self.mounts) {
            return false;
        }
        let failed_mounts =
            self.mounts.iter().filter(|(_, m)| matches!(m, MountState::Failed(_))).map(|(name, _)| name.clone());
        self.hidden =
            Some(Hidden { failed_before: jobs.failed_count(), failed_mounts: failed_mounts.collect(), quit: None });
        self.save_ui();
        // The tray icon first: on Windows it is the only way back.
        self.background_changed(cx);
        hide_window(window, cx);
        true
    }

    /// Bring the window back from the Dock or tray.
    pub(crate) fn show_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window_shown(cx);
        show_window(window, cx);
    }

    /// The window is back, whoever brought it (the Dock does so by itself).
    pub(crate) fn window_shown(&mut self, cx: &mut Context<Self>) {
        if self.hidden.take().is_some() {
            self.background_changed(cx);
        }
    }

    /// The tasks holding the app open; `None` while the window is shown.
    fn background_tasks(&self, cx: &App) -> Option<Tasks> {
        let hidden = self.hidden.as_ref()?;
        let jobs = self.jobs.read(cx);
        Some(Tasks { running: jobs.running_count(), failed: jobs.failed_count().saturating_sub(hidden.failed_before) })
    }

    /// Tasks, mounts or the window's visibility changed: update the tray, and
    /// quit soon if the window is hidden with nothing left to stay for.
    pub(crate) fn background_changed(&mut self, cx: &mut Context<Self>) {
        let tasks = self.background_tasks(cx);
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        tray::sync(tray::Shown { mounts: self.listed_mounts(), tasks });
        let (Some(hidden), Some(tasks)) = (&mut self.hidden, tasks) else { return };
        hidden.failed_mounts.retain(|name| matches!(self.mounts.get(name), Some(MountState::Failed(_))));
        if !is_idle(tasks, self.installing_update, &self.mounts, &hidden.failed_mounts) {
            hidden.quit = None;
        } else if hidden.quit.is_none() {
            hidden.quit = Some(cx.spawn(async move |_, cx| {
                cx.background_executor().timer(QUIT_DELAY).await;
                cx.update(quit_if_hidden);
            }));
        }
    }

    /// The mounted set or a mount's status changed: mirror it into the Dock
    /// menu and tray.
    pub(crate) fn mounts_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_dock_menu(cx);
        self.background_changed(cx);
        cx.notify();
    }

    /// Mirror the listed mounts into the Dock menu: a submenu per remote.
    fn sync_dock_menu(&self, cx: &mut App) {
        // Windows turns the Dock menu into a jump list, whose items relaunch
        // the app instead of reaching this one.
        if !cfg!(target_os = "macos") {
            return;
        }
        let items = self
            .listed_mounts()
            .into_iter()
            .map(|(name, state)| {
                let actions =
                    state.actions().iter().map(|&a| MenuItem::action(a.label(), DockMountAction(name.clone(), a)));
                MenuItem::submenu(Menu::new(mount_label(&name, &state)).items(actions))
            })
            .collect();
        cx.set_dock_menu(items);
    }

    /// What the Dock menu and tray list: each mount, and each failed one,
    /// with its state, in sidebar order.
    fn listed_mounts(&self) -> Vec<(String, MountState)> {
        self.mount_rows().into_iter().filter(|(_, s)| *s != MountState::Mounting).collect()
    }
}

/// A listed mount's menu label: its name, and what's up with it.
fn mount_label(name: &str, state: &MountState) -> String {
    match state {
        MountState::Mounted(n) if *n > 0 => format!("{name} \u{2014} uploading {}", plural(*n, "file")),
        MountState::Failed(_) => format!("{name} \u{2014} not mounted"),
        _ => name.to_string(),
    }
}

#[cfg(target_os = "macos")]
fn hide_window(_: &mut Window, cx: &mut App) {
    cx.hide();
}

/// gpui has no hide on Windows; the window's own handle does.
#[cfg(target_os = "windows")]
fn hide_window(window: &mut Window, _: &mut App) {
    set_shown(window, false);
}

/// Wayland can't hide a toplevel, only minimize it; X11 matches for sameness.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn hide_window(window: &mut Window, _: &mut App) {
    window.minimize_window();
}

/// Whether the window is on screen after [`hide_window`]. gpui counts one that
/// others cover as not visible, so ask whether the app is hidden.
#[cfg(target_os = "macos")]
fn is_shown(_: &Window) -> bool {
    use objc2::{class, msg_send, runtime::AnyObject};
    // SAFETY: documented NSApplication methods with their declared types, called
    // on the main thread.
    let hidden: bool = unsafe {
        let app: &AnyObject = msg_send![class!(NSApplication), sharedApplication];
        msg_send![app, isHidden]
    };
    !hidden
}

#[cfg(not(target_os = "macos"))]
fn is_shown(window: &Window) -> bool {
    window.is_visible() || window.is_window_active()
}

fn show_window(window: &mut Window, cx: &mut App) {
    #[cfg(target_os = "windows")]
    set_shown(window, true);
    cx.activate(true);
    window.activate_window();
}

#[cfg(target_os = "windows")]
fn set_shown(window: &Window, shown: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, ShowWindow};
    // `Window` has an inherent `window_handle` too, returning gpui's own handle.
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::Win32(h) = handle.as_raw()
    {
        // SAFETY: the handle is this live window's own HWND.
        unsafe { ShowWindow(h.hwnd.get() as _, if shown { SW_SHOW } else { SW_HIDE }) };
    }
}

/// The menu bar extra (macOS), notification-area icon (Windows) or
/// StatusNotifierItem (Linux, via ksni over D-Bus: no GTK). Present only
/// while something is mounted or the window is hidden.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod tray {
    use std::cell::RefCell;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::*;

    /// Mounted, uploading (or tasks running), failed: 32px at 2x. macOS draws them as template
    /// images, recoloured to the menu bar.
    #[cfg(target_os = "macos")]
    const ICONS: [&[u8]; 3] = [
        include_bytes!("../assets/tray/macos/mounted.rgba"),
        include_bytes!("../assets/tray/macos/uploading.rgba"),
        include_bytes!("../assets/tray/macos/failed.rgba"),
    ];
    #[cfg(not(target_os = "macos"))]
    const ICONS: [&[u8]; 3] = [
        include_bytes!("../assets/tray/mounted.rgba"),
        include_bytes!("../assets/tray/uploading.rgba"),
        include_bytes!("../assets/tray/failed.rgba"),
    ];

    /// What the tray lists.
    #[derive(PartialEq)]
    pub(super) struct Shown {
        /// Each remote, with its status.
        pub(super) mounts: Vec<(String, MountState)>,
        /// While the window is hidden.
        pub(super) tasks: Option<Tasks>,
    }

    impl Shown {
        /// A line for the running and the failed tasks, if any.
        fn task_lines(&self) -> Vec<String> {
            let Tasks { running, failed } = self.tasks.unwrap_or_default();
            [(running, "running"), (failed, "failed")]
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, state)| format!("{} {state}", plural(n as u64, "task")))
                .collect()
        }
    }

    thread_local! {
        /// Created and dropped on the UI thread, which runs the event loop the
        /// Windows icon needs.
        /// The icon, and what it shows.
        static TRAY: RefCell<Option<(TrayIcon, Shown)>> = const { RefCell::new(None) };
    }

    /// Route tray clicks and menu picks onto the UI thread.
    pub(super) fn listen(cx: &mut App) {
        let (tx, rx) = async_channel::unbounded();
        let menu_tx = tx.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let _ = menu_tx.send_blocking(e.id.0);
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            let open = match e {
                TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => true,
                // ksni reports activation as a left click; on Windows a single
                // click is left to the double-click; on macOS it opens the menu.
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => {
                    cfg!(target_os = "linux")
                }
                _ => false,
            };
            if open {
                let _ = tx.send_blocking("open".to_string());
            }
        }));
        cx.spawn(async move |cx| {
            while let Ok(event) = rx.recv().await {
                cx.update(|cx| handle(event, cx));
            }
        })
        .detach();
    }

    fn handle(id: String, cx: &mut App) {
        match id.split_once(':') {
            Some((action, remote)) if let Some(action) = MountAction::from_id(action) => {
                with_workspace(cx, |ws, _, cx| ws.run_mount_action(remote, action, cx))
            }
            _ => match id.as_str() {
                "open" => with_workspace(cx, |ws, window, cx| ws.show_window(window, cx)),
                "tasks" => with_workspace(cx, |ws, window, cx| {
                    ws.show_window(window, cx);
                    ws.set_screen(Some(Screen::Tasks), cx);
                }),
                "unmount-all" => with_workspace(cx, |ws, _, cx| ws.unmount_all(cx)),
                "quit" => quit(cx),
                _ => {}
            },
        }
    }

    /// Show `now`: the icon and menu while the window is hidden or anything is
    /// mounted, nothing otherwise.
    pub(super) fn sync(now: Shown) {
        TRAY.with_borrow_mut(|tray| {
            if now.mounts.is_empty() && now.tasks.is_none() {
                *tray = None;
                return;
            }
            if tray.as_ref().is_some_and(|(_, shown)| *shown == now) {
                return;
            }
            let (icon, tip) = look(&now);
            match tray {
                Some((t, shown)) => {
                    #[cfg(target_os = "macos")]
                    let _ = t.set_icon_templated(Some(icon));
                    #[cfg(not(target_os = "macos"))]
                    let _ = t.set_icon(Some(icon));
                    let _ = t.set_tooltip(Some(tip));
                    t.set_menu(Some(Box::new(menu(&now))));
                    *shown = now;
                }
                None => {
                    let builder = TrayIconBuilder::new().with_id("rspace");
                    #[cfg(target_os = "macos")]
                    let builder = builder.with_icon_templated(icon);
                    #[cfg(not(target_os = "macos"))]
                    let builder = builder.with_icon(icon);
                    let built = builder
                        .with_tooltip(tip)
                        .with_menu(Box::new(menu(&now)))
                        .with_menu_on_left_click(cfg!(target_os = "macos"))
                        .build();
                    match built {
                        Ok(t) => *tray = Some((t, now)),
                        Err(e) => tracing::warn!(error = %e, "tray icon unavailable"),
                    }
                }
            }
        });
    }

    /// The icon (badged while files move, or when something failed) and tooltip.
    fn look(now: &Shown) -> (Icon, String) {
        let mounts = &now.mounts;
        let tasks = now.tasks.unwrap_or_default();
        let uploads: u64 = mounts.iter().map(|(_, s)| s.uploads()).sum();
        let failed = mounts.iter().any(|(_, s)| matches!(s, MountState::Failed(_)));
        let (rgba, tip) = if failed {
            (ICONS[2], "rspace: a mount failed".to_string())
        } else if tasks.failed > 0 {
            (ICONS[2], format!("rspace: {}", now.task_lines().join(", ")))
        } else if tasks.running > 0 {
            (ICONS[1], format!("rspace: {}", now.task_lines().join(", ")))
        } else if uploads > 0 {
            (ICONS[1], format!("rspace: uploading {}", plural(uploads, "file")))
        } else if mounts.is_empty() {
            (ICONS[0], "rspace".to_string())
        } else {
            (ICONS[0], format!("rspace: {} mounted", mounts.len()))
        };
        (Icon::from_rgba_with_scale(rgba.to_vec(), 32, 32, 2.0).expect("32x32 RGBA"), tip)
    }

    fn menu(now: &Shown) -> Menu {
        let mounts = &now.mounts;
        let menu = Menu::new();
        let _ = menu.append(&MenuItem::with_id("open", "Open rspace", true, None));
        let tasks = now.task_lines();
        if !tasks.is_empty() {
            let _ = menu.append(&PredefinedMenuItem::separator());
            for line in tasks {
                let _ = menu.append(&MenuItem::with_id("tasks", line, true, None));
            }
        }
        if !mounts.is_empty() {
            let _ = menu.append(&PredefinedMenuItem::separator());
        }
        for (name, state) in mounts {
            let sub = Submenu::new(mount_label(name, state), true);
            for action in state.actions() {
                let _ = sub.append(&MenuItem::with_id(format!("{}:{name}", action.id()), action.label(), true, None));
            }
            let _ = menu.append(&sub);
        }
        if mounts.iter().any(|(_, s)| s.is_mounted()) {
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&MenuItem::with_id("unmount-all", "Unmount all", true, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("quit", "Quit rspace", true, None));
        menu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mounts(state: Option<MountState>) -> HashMap<String, MountState> {
        state.into_iter().map(|s| ("nas".to_string(), s)).collect()
    }

    #[test]
    fn closing_keeps_running_only_with_work() {
        assert!(!has_work(0, false, &mounts(None)));
        assert!(has_work(1, false, &mounts(None)));
        assert!(has_work(0, false, &mounts(Some(MountState::Mounted(0)))));
        assert!(has_work(0, false, &mounts(Some(MountState::Mounting))));
        assert!(!has_work(0, false, &mounts(Some(MountState::Failed("no".into())))));
        assert!(has_work(1, false, &mounts(Some(MountState::Failed("no".into())))));
        assert!(has_work(0, true, &mounts(None)), "an update is being installed");
    }

    #[test]
    fn hidden_app_is_idle_only_with_nothing_to_do_or_report() {
        let idle = |running, failed, state| is_idle(Tasks { running, failed }, false, &mounts(state), &HashSet::new());
        let failed = || mounts(Some(MountState::Failed("no".into())));
        assert!(is_idle(Tasks::default(), false, &failed(), &HashSet::from(["nas".to_string()])), "seen before");
        assert!(!is_idle(Tasks::default(), true, &mounts(None), &HashSet::new()), "an update is being installed");
        assert!(idle(0, 0, None), "all done or cancelled");
        assert!(!idle(1, 0, None), "still running");
        assert!(!idle(0, 1, None), "a task failed");
        assert!(!idle(0, 0, Some(MountState::Mounted(0))), "tasks done, still mounted");
        assert!(!idle(0, 0, Some(MountState::Unmounting(0))), "unmount in flight");
        assert!(!idle(0, 0, Some(MountState::Failed("no".into()))), "a mount failed");
    }
}
