//! Running on with the window closed while remotes are mounted: closing
//! would quit, and quitting unmounts. A tray icon (the menu bar on macOS)
//! lists the mounts; macOS also keeps the app in the Dock, with a Dock menu.

use super::*;

/// Dock menu: open a mounted remote's folder.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = rspace, no_json)]
pub(crate) struct RevealMount(pub String);

/// Dock menu: unmount a remote.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = rspace, no_json)]
pub(crate) struct UnmountRemote(pub String);

/// App-level handlers: a Dock or tray action arrives with the window hidden,
/// where no view would receive it.
pub(crate) fn bind(cx: &mut App) {
    cx.on_action(|a: &RevealMount, cx| with_workspace(cx, |ws, _, cx| ws.reveal_mount(&a.0, cx)));
    cx.on_action(|a: &UnmountRemote, cx| {
        with_workspace(cx, |ws, _, cx| {
            if ws.mounted.contains(&a.0) {
                ws.set_mount(a.0.clone(), false, cx);
            }
        })
    });
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    tray::listen(cx);
}

/// Quit with no window focused (hidden, or the status screen): still guarded
/// while the workspace has work to lose, shown for the answer.
pub(crate) fn quit(cx: &mut App) {
    let Some(handle) = cx.windows().iter().find_map(|w| w.downcast::<Workspace>()) else {
        return cx.quit();
    };
    let allowed = handle.update(cx, |ws, _, cx| ws.allow_exit(Exit::Quit, cx)).unwrap_or(true);
    if allowed {
        cx.quit();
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
    /// Hide instead of closing while anything is mounted, unless turned off in
    /// Settings › Mounts. Returns whether the window was kept.
    pub(crate) fn keep_running_on_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.store.get().keep_running || self.mounted.is_empty() {
            return false;
        }
        self.save_ui();
        self.hidden = true;
        hide_window(window, cx);
        true
    }

    /// Bring the window back from the Dock or tray.
    pub(crate) fn show_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hidden = false;
        show_window(window, cx);
    }

    /// The mounted set or a mount's status changed: mirror it into the Dock
    /// menu or tray. With the window hidden and nothing left mounted, there is
    /// no reason to stay in the background, so the window comes back.
    pub(crate) fn mounts_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_dock_menu(cx);
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        tray::sync(self.tray_state());
        if self.hidden && self.mounted.is_empty() && self.mount_status.is_empty() && !cfg!(target_os = "macos") {
            cx.defer(|cx| with_workspace(cx, |ws, window, cx| ws.show_window(window, cx)));
        }
        cx.notify();
    }

    /// Mirror the mounted set into the Dock menu: a submenu per remote.
    fn sync_dock_menu(&self, cx: &mut App) {
        // Windows turns the Dock menu into a jump list, whose items relaunch
        // the app instead of reaching this one.
        if !cfg!(target_os = "macos") {
            return;
        }
        let mut names: Vec<&String> = self.mounted.iter().collect();
        names.sort();
        let items = names
            .into_iter()
            .map(|name| {
                MenuItem::submenu(Menu::new(name.clone()).items([
                    MenuItem::action(crate::SHOW_IN_FILE_MANAGER, RevealMount(name.clone())),
                    MenuItem::action("Unmount", UnmountRemote(name.clone())),
                ]))
            })
            .collect();
        cx.set_dock_menu(items);
    }

    /// What the tray shows: each mount, and each failed one, with its status,
    /// in sidebar order.
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    fn tray_state(&self) -> Vec<(String, Option<MountStatus>)> {
        self.mount_rows()
            .into_iter()
            .filter(|(name, s)| self.mounted.contains(name) || matches!(s, Some(MountStatus::Failed(_))))
            .collect()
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
/// while something is mounted.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod tray {
    use std::cell::RefCell;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::*;

    /// Mounted, uploading, failed: 32px at 2x. macOS draws them as template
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

    /// Each remote the tray lists, with its status.
    type Shown = Vec<(String, Option<MountStatus>)>;

    thread_local! {
        /// Created and dropped on the UI thread, which runs the event loop the
        /// Windows icon needs.
        /// The icon, and the mounts it shows.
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
            Some(("reveal", remote)) => with_workspace(cx, |ws, _, cx| ws.reveal_mount(remote, cx)),
            Some(("unmount", remote)) => with_workspace(cx, |ws, _, cx| ws.set_mount(remote.to_string(), false, cx)),
            Some(("retry", remote)) => with_workspace(cx, |ws, _, cx| ws.set_mount(remote.to_string(), true, cx)),
            _ => match id.as_str() {
                "open" => with_workspace(cx, |ws, window, cx| ws.show_window(window, cx)),
                "unmount-all" => with_workspace(cx, |ws, _, cx| ws.unmount_all(cx)),
                "quit" => quit(cx),
                _ => {}
            },
        }
    }

    /// Show `mounts` (name, status): the icon and menu while there are any,
    /// nothing otherwise.
    pub(super) fn sync(mounts: Shown) {
        TRAY.with_borrow_mut(|tray| {
            if mounts.is_empty() {
                *tray = None;
                return;
            }
            if tray.as_ref().is_some_and(|(_, shown)| *shown == mounts) {
                return;
            }
            let (icon, tip) = look(&mounts);
            match tray {
                Some((t, shown)) => {
                    #[cfg(target_os = "macos")]
                    let _ = t.set_icon_templated(Some(icon));
                    #[cfg(not(target_os = "macos"))]
                    let _ = t.set_icon(Some(icon));
                    let _ = t.set_tooltip(Some(tip));
                    t.set_menu(Some(Box::new(menu(&mounts))));
                    *shown = mounts;
                }
                None => {
                    let builder = TrayIconBuilder::new().with_id("rspace");
                    #[cfg(target_os = "macos")]
                    let builder = builder.with_icon_templated(icon);
                    #[cfg(not(target_os = "macos"))]
                    let builder = builder.with_icon(icon);
                    let built = builder
                        .with_tooltip(tip)
                        .with_menu(Box::new(menu(&mounts)))
                        .with_menu_on_left_click(cfg!(target_os = "macos"))
                        .build();
                    match built {
                        Ok(t) => *tray = Some((t, mounts)),
                        Err(e) => tracing::warn!(error = %e, "tray icon unavailable"),
                    }
                }
            }
        });
    }

    /// The icon (badged while uploading, or when a mount failed) and tooltip.
    fn look(mounts: &[(String, Option<MountStatus>)]) -> (Icon, String) {
        let uploads: u64 = mounts
            .iter()
            .filter_map(|(_, s)| if let Some(MountStatus::Uploading(n)) = s { Some(*n) } else { None })
            .sum();
        let failed = mounts.iter().any(|(_, s)| matches!(s, Some(MountStatus::Failed(_))));
        let (rgba, tip) = if failed {
            (ICONS[2], "rspace: a mount failed".to_string())
        } else if uploads > 0 {
            (ICONS[1], format!("rspace: uploading {}", plural(uploads, "file")))
        } else {
            (ICONS[0], format!("rspace: {} mounted", mounts.len()))
        };
        (Icon::from_rgba_with_scale(rgba.to_vec(), 32, 32, 2.0).expect("32x32 RGBA"), tip)
    }

    fn menu(mounts: &[(String, Option<MountStatus>)]) -> Menu {
        let menu = Menu::new();
        let _ = menu.append(&MenuItem::with_id("open", "Open rspace", true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
        for (name, status) in mounts {
            let label = match status {
                Some(MountStatus::Uploading(n)) => format!("{name} \u{2014} uploading {}", plural(*n, "file")),
                Some(MountStatus::Failed(_)) => format!("{name} \u{2014} couldn\u{2019}t mount"),
                _ => name.clone(),
            };
            let sub = Submenu::new(label, true);
            if matches!(status, Some(MountStatus::Failed(_))) {
                let _ = sub.append(&MenuItem::with_id(format!("retry:{name}"), "Retry mount", true, None));
            } else {
                let _ =
                    sub.append(&MenuItem::with_id(format!("reveal:{name}"), crate::SHOW_IN_FILE_MANAGER, true, None));
                let _ = sub.append(&MenuItem::with_id(format!("unmount:{name}"), "Unmount", true, None));
            }
            let _ = menu.append(&sub);
        }
        if mounts.iter().any(|(_, s)| !matches!(s, Some(MountStatus::Failed(_)))) {
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&MenuItem::with_id("unmount-all", "Unmount all", true, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("quit", "Quit rspace", true, None));
        menu
    }
}
