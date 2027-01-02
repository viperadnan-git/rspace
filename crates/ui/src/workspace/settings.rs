//! Settings panel, command palette, dialogs, daemon.

use super::*;

/// Ways out of rspace; each stops the daemon and every running job.
#[derive(Clone, Copy)]
pub(crate) enum Exit {
    Quit,
    Restart,
}

impl Exit {
    fn verb(self) -> &'static str {
        match self {
            Self::Quit => "Quit",
            Self::Restart => "Restart",
        }
    }

    fn warning(self) -> &'static str {
        match self {
            Self::Quit => "Quitting stops them. They won\u{2019}t resume when you reopen rspace.",
            Self::Restart => "Restarting stops them. They won\u{2019}t resume after the restart.",
        }
    }

    pub(crate) fn run(self, cx: &mut App) {
        match self {
            Self::Quit => cx.quit(),
            Self::Restart => crate::update::restart(cx),
        }
    }
}

impl Workspace {
    pub(crate) fn toggle_palette(&mut self, _: &TogglePalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is::<Picker<CommandPaletteDelegate>>() {
            self.close_modal(cx);
            return;
        }
        if self.modal.is_some() || self.prompt.is_some() {
            return;
        }
        let previous_focus = window.focused(cx).unwrap_or_else(|| self.focus.clone());
        let workspace = cx.entity().downgrade();
        let app = self.app.clone();
        // Pinned-first (pin order preserved), matching the sidebar; the palette's
        // stable fuzzy sort keeps this order on empty query and score ties.
        let remotes = self.ordered_remotes();
        let current_remote = self.open_remote(cx);
        let palette = cx.new(|cx| {
            let delegate =
                CommandPaletteDelegate::new(previous_focus, workspace, app, remotes, current_remote, window, cx);
            Picker::new(delegate, window, cx)
        });
        let sub = cx.subscribe(&palette, |this, _, _: &DismissEvent, cx| this.close_modal(cx));
        self.show_modal(ActiveModal::new(palette).align_top().subscribe(sub), cx);
    }

    pub(crate) fn action_add_remote(&mut self, _: &AddRemote, _: &mut Window, cx: &mut Context<Self>) {
        self.begin_add_remote(cx);
    }

    pub(crate) fn action_open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(cx);
    }

    pub(crate) fn action_show_keybindings(&mut self, _: &ShowKeybindings, _: &mut Window, cx: &mut Context<Self>) {
        self.open_keybindings(cx);
    }

    pub(crate) fn open_keybindings(&mut self, cx: &mut Context<Self>) {
        let view = cx.new(KeybindingsView::new);
        let sub = cx.subscribe(&view, |this, _, _: &DismissEvent, cx| this.close_modal(cx));
        self.show_modal(ActiveModal::new(view).subscribe(sub), cx);
    }

    /// Show `screen` in place of the one open, or close it.
    pub(crate) fn set_screen(&mut self, screen: Option<Screen>, cx: &mut Context<Self>) {
        if self.screen != screen {
            self.screen = screen;
            cx.notify();
        }
    }

    pub(crate) fn toggle_tasks(&mut self, cx: &mut Context<Self>) {
        let open = self.screen == Some(Screen::Tasks);
        self.set_screen((!open).then_some(Screen::Tasks), cx);
    }

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.set_screen(Some(Screen::Settings), cx);
        // Re-seed both edit buffers: they commit on Enter, so an abandoned edit
        // would still be on screen.
        let font_px = self.ui_font_size().round() as u64;
        let refresh_secs = self.store.get().refresh_secs;
        self.settings.ui_font_field.update(cx, |f, cx| f.set_value(font_px, cx));
        self.settings.refresh_field.update(cx, |f, cx| f.set_value(refresh_secs, cx));
        self.seed_mount_limits(cx);
        self.refresh_storage_size(cx);
        self.fetch_rclone_info(cx);
        cx.notify();
    }

    /// Size the state dirs off the UI thread; it is a recursive walk.
    pub(crate) fn refresh_storage_size(&mut self, cx: &mut Context<Self>) {
        let paths = self.app.paths.clone();
        cx.spawn(async move |this, cx| {
            let size = cx.background_executor().spawn(async move { paths.storage_size() }).await;
            this.update(cx, |this, cx| {
                this.settings.storage_size = Some(size);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Resolve rclone's own paths (`config/paths`, fetched once) and size its
    /// cache. The VFS cache can be many GB, so the walk runs on the background
    /// executor rather than blocking the UI thread.
    pub(crate) fn fetch_rclone_info(&mut self, cx: &mut Context<Self>) {
        let service = self.app.service.clone();
        // Resolve paths only once (they don't change at runtime); the size walk
        // runs every open so it stays fresh.
        let cache = self.settings.rclone_paths.as_ref().map(|p| p.cache.clone());
        cx.spawn(async move |this, cx| {
            let (cache, fetched) = match cache {
                Some(cache) => (cache, None),
                None => match service.config_paths().await {
                    Ok(paths) => (paths.cache.clone(), Some(paths)),
                    Err(_) => return,
                },
            };
            let size = cx.background_executor().spawn(async move { dir_size(Path::new(&cache)) }).await;
            this.update(cx, |this, cx| {
                this.settings.rclone_cache_size = Some(size);
                if let Some(paths) = fetched {
                    this.settings.rclone_paths = Some(paths);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn action_restart_daemon(&mut self, _: &RestartDaemon, _: &mut Window, cx: &mut Context<Self>) {
        self.daemon.update(cx, |d, cx| d.restart(false, cx));
    }

    /// Handled here (before the app-level fallback) so it can be confirmed.
    pub(crate) fn action_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.exit(Exit::Quit, cx);
    }

    /// Exit now, or once the user agrees to stop what is running. Returns whether
    /// it went ahead without asking.
    pub(crate) fn exit(&mut self, exit: Exit, cx: &mut Context<Self>) -> bool {
        let allowed = self.allow_exit(exit, cx);
        if allowed {
            exit.run(cx);
        }
        allowed
    }

    /// Whether `exit` may proceed now. It stops the daemon, and with it every
    /// job and mount upload, so while any runs this asks instead and exits on
    /// confirm.
    pub(crate) fn allow_exit(&mut self, exit: Exit, cx: &mut Context<Self>) -> bool {
        let running = self.jobs.read(cx).running_count();
        let uploads = if !self.any_mounted() { Vec::new() } else { self.uploads_left(cx) };
        if running == 0 && uploads.is_empty() {
            return true;
        }
        let verb = exit.verb();
        let title = match running {
            0 => format!("{verb} while files are uploading?"),
            1 => format!("{verb} while a task is running?"),
            n => format!("{verb} while {n} tasks are running?"),
        };
        let jobs = self.jobs.read(cx).items().iter();
        let mut rows: Vec<WellRow> = jobs.filter(|j| !j.done).map(Job::well_row).collect();
        rows.extend(uploads.into_iter().map(|(remote, n)| WellRow::Item {
            icon: "icons/hard_drive.svg",
            name: remote.into(),
            meta: format!("{n} to upload").into(),
        }));
        // Pending mount writes wait in rclone's VFS cache and upload on its next start.
        let message = if running == 0 {
            "Mounted remotes still have files to upload. They resume the next time you mount them."
        } else {
            exit.warning()
        };
        let modal = cx.new(|cx| {
            ConfirmModal::new(title, message, verb, true, cx)
                .badge("icons/alert.svg", WARNING)
                .well(WellRow::capped(rows))
                .keep("Keep running")
        });
        self.show_confirm(modal, move |_, cx| exit.run(cx), cx);
        false
    }

    pub(crate) fn action_uninstall(&mut self, _: &Uninstall, _: &mut Window, cx: &mut Context<Self>) {
        let mut rows = vec![
            WellRow::Removed("Preferences and pinned remotes"),
            WellRow::Removed("History, logs and cache"),
            WellRow::Rule,
            WellRow::Kept("Your rclone config"),
            WellRow::Kept("Files on your remotes"),
        ];
        // Windows can't delete a running program.
        if !cfg!(windows) {
            rows.insert(0, WellRow::Removed("The rspace app"));
        }
        let modal = cx.new(|cx| {
            ConfirmModal::new("Uninstall rspace?", "rspace closes when it\u{2019}s done.", "Uninstall", true, cx)
                .badge("icons/trash.svg", DANGER)
                .well(rows)
        });
        let uninstall = |this: &mut Self, cx: &mut Context<Self>| {
            rspace_core::uninstall::run(&this.app.paths);
            cx.quit(); // the quit hook stops mounts and the daemon
        };
        self.show_confirm(modal, uninstall, cx);
    }

    pub(crate) fn action_toggle_tasks(&mut self, _: &ToggleTasks, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_tasks(cx);
    }

    /// Show `modal` and run `accept` if it's confirmed.
    pub(crate) fn show_confirm(
        &mut self,
        modal: Entity<ConfirmModal>,
        accept: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.show_confirm_or(modal, accept, |_, _| {}, cx);
    }

    /// Like [`Self::show_confirm`], with `aside` for the modal's alternative.
    pub(crate) fn show_confirm_or(
        &mut self,
        modal: Entity<ConfirmModal>,
        accept: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        aside: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let mut actions = Some((accept, aside));
        let sub = cx.subscribe(&modal, move |this, _, event, cx| {
            this.modal = None;
            if let Some((accept, aside)) = actions.take() {
                match event {
                    confirm::ConfirmEvent::Accepted => accept(this, cx),
                    confirm::ConfirmEvent::Aside => aside(this, cx),
                    confirm::ConfirmEvent::Dismissed => {}
                }
            }
            cx.notify();
        });
        self.show_modal(ActiveModal::new(modal).subscribe(sub), cx);
    }

    /// Start an inline edit; `action` runs with the entered text on submit.
    /// `target` is the renamed entry's path, or `None` for a new item at the top.
    pub(crate) fn begin_edit(
        &mut self,
        value: impl Into<String>,
        placeholder: impl Into<SharedString>,
        icon_dir: bool,
        target: Option<String>,
        action: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let modal = cx.new(|cx| PromptModal::new(value, placeholder, icon_dir, target, cx));
        let mut action = Some(action);
        self.prompt_sub = Some(cx.subscribe(&modal, move |this, _, event, cx| {
            match event {
                prompt::PromptEvent::Submitted(value) => {
                    this.prompt = None;
                    if let Some(action) = action.take() {
                        action(this, value.clone(), cx);
                    }
                }
                prompt::PromptEvent::Cancelled => this.prompt = None,
            }
            cx.notify();
        }));
        self.prompt = Some(modal);
        cx.notify();
    }

    pub(crate) fn close_settings(&mut self, _: &CloseSettings, window: &mut Window, cx: &mut Context<Self>) {
        // Esc first cancels a drag in flight (Zed); springs check for a live drag.
        if cx.stop_active_drag(window) {
            return;
        }
        // A dialog over Settings or Tasks closes alone.
        if self.modal.is_some() && self.screen.is_some() {
            self.close_modal(cx);
            return;
        }
        if self.screen.is_some()
            || matches!(self.menu, Some(ActiveMenu::Items { .. }))
            || self.modal.is_some()
            || self.prompt.is_some()
        {
            self.screen = None;
            self.prompt = None;
            self.close_modal(cx);
            self.close_menus();
            cx.notify();
        } else if self.explorer_focused(window, cx) && self.explorer().read(cx).selection_len() > 1 {
            // Nothing to close: collapse a multi-selection back to the cursor.
            self.explorer().update(cx, |e, cx| e.collapse_selection(cx));
            cx.notify();
        }
    }

    /// Mirror the refresh cadence into every tab's explorer (shared setting).
    pub(crate) fn set_refresh(&mut self, secs: u64, cx: &mut Context<Self>) {
        self.store.update(|s| s.refresh_secs = secs);
        for group in &self.groups {
            for tab in &group.tabs {
                let explorer = tab.pane.read(cx).explorer.clone();
                explorer.update(cx, |e, _| e.set_refresh(secs));
            }
        }
        cx.notify();
    }

    /// Limit transfers to `rate` (rclone spec) or lift it; persisted.
    pub(crate) fn set_bwlimit(&mut self, rate: Option<String>, cx: &mut Context<Self>) {
        self.store.update(|s| s.bwlimit = rate.clone());
        if let Some(mib) = panels::custom_mib(rate.as_deref()) {
            self.settings.bwlimit_field.update(cx, |field, cx| field.set_value(mib, cx));
        }
        self.refresh_rc_menu(cx);
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            if let Err(e) = service.set_bwlimit(rate).await {
                let body = ToastBody::failed("Couldn\u{2019}t change the speed limit").detail(e.to_string());
                this.update(cx, |this, cx| this.toast(body, cx)).ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn choose_download_dir(&mut self, cx: &mut Context<Self>) {
        pick_dir(cx, |this: &mut Self, dir, cx| {
            let dir = dir.to_string_lossy().into_owned();
            this.store.update(|s| s.download_dir = Some(dir));
            cx.notify();
        });
    }

    /// Fill the default cache-limit fields from the store.
    pub(crate) fn seed_mount_limits(&mut self, cx: &mut Context<Self>) {
        let defaults = self.store.get().mount_defaults.clone();
        self.settings.mount_size_field.update(cx, |f, cx| f.set_text(defaults.cache_max_size, cx));
        self.settings.mount_age_field.update(cx, |f, cx| f.set_text(defaults.cache_max_age, cx));
    }

    /// Store the default cache limits whenever both fields hold values rclone
    /// accepts; the page shows what's wrong with the others.
    pub(crate) fn commit_mount_limits(&mut self, cx: &mut Context<Self>) {
        let size = self.settings.mount_size_field.read(cx).text().trim().to_string();
        let age = self.settings.mount_age_field.read(cx).text().trim().to_string();
        let (size_error, age_error) = rspace_core::limit_errors(&size, &age);
        for (field, error) in
            [(&self.settings.mount_size_field, size_error), (&self.settings.mount_age_field, age_error)]
        {
            field.update(cx, |f, cx| f.set_error(error.map(SharedString::from), cx));
        }
        if size_error.is_none() && age_error.is_none() {
            self.store.update(|s| {
                s.mount_defaults.cache_max_size = size;
                s.mount_defaults.cache_max_age = age;
            });
        }
    }

    pub(crate) fn choose_mount_dir(&mut self, cx: &mut Context<Self>) {
        pick_dir(cx, |this: &mut Self, dir, cx| this.set_mount_dir(Some(dir.to_string_lossy().into_owned()), cx));
    }

    /// Mount remotes under `dir` (`None` = `~/rspace`). Refused while anything
    /// is mounted: those mounts would be stranded at the old place.
    pub(crate) fn set_mount_dir(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
        if !self.mounts.is_empty() {
            self.toast_unmount_first("Unmount all remotes to move the mount folder", cx);
            return;
        }
        rspace_core::set_mount_dir(dir.as_ref().map(Into::into));
        self.store.update(|s| s.mount_dir = dir);
        cx.notify();
    }
}
