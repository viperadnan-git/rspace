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
            Self::Restart => cx.restart(),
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

    pub(crate) fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.open = true;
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
        self.daemon.update(cx, |d, cx| d.restart(cx));
    }

    /// Handled here (before the app-level fallback) so it can be confirmed.
    pub(crate) fn action_quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        if self.allow_exit(Exit::Quit, cx) {
            cx.quit();
        }
    }

    /// Whether `exit` may proceed now. It stops the daemon, and with it every
    /// job and mount upload, so while any runs this asks instead and exits on
    /// confirm.
    pub(crate) fn allow_exit(&mut self, exit: Exit, cx: &mut Context<Self>) -> bool {
        let running = self.jobs.read(cx).running_count();
        let uploads = if self.mounted.is_empty() { Vec::new() } else { self.app.service.pending_uploads_blocking() };
        if running == 0 && uploads.is_empty() {
            return true;
        }
        let verb = exit.verb();
        let title = match running {
            0 => format!("{verb} while files are uploading?"),
            1 => format!("{verb} while a task is running?"),
            n => format!("{verb} while {n} tasks are running?"),
        };
        let mut items: Vec<ConfirmItem> = self
            .jobs
            .read(cx)
            .items()
            .iter()
            .filter(|j| !j.done)
            .map(|j| {
                let share = if j.total > 0 { j.bytes as f32 / j.total as f32 } else { 0.0 };
                ConfirmItem {
                    icon: None,
                    name: j.label().into(),
                    meta: format!("{}%", (share * 100.0).round() as u32).into(),
                    progress: Some(share),
                }
            })
            .collect();
        items.extend(uploads.into_iter().map(|(remote, n)| ConfirmItem {
            icon: Some("icons/hard_drive.svg"),
            name: remote.into(),
            meta: format!("{n} to upload").into(),
            progress: None,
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
                .items(items)
                .keep("Keep running")
        });
        self.show_confirm(modal, move |_, cx| exit.run(cx), cx);
        false
    }

    pub(crate) fn action_uninstall(&mut self, _: &Uninstall, _: &mut Window, cx: &mut Context<Self>) {
        self.ask_confirm(
            "Uninstall rspace?",
            "Removes rspace and all its data — settings, pinned remotes, history, logs, and cache. Your rclone config and cloud files are left untouched.",
            "Uninstall",
            true,
            |this, cx| {
                rspace_core::uninstall::run(&this.app.paths);
                cx.quit(); // the quit hook stops mounts and the daemon
            },
            cx,
        );
    }

    pub(crate) fn action_toggle_tasks(&mut self, _: &ToggleTasks, _: &mut Window, cx: &mut Context<Self>) {
        self.show_tasks(!self.tasks_dock.open, cx);
    }

    pub(crate) fn ask_confirm(
        &mut self,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
        danger: bool,
        action: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let modal = cx.new(|cx| ConfirmModal::new(title, message, confirm_label, danger, cx));
        self.show_confirm(modal, action, cx);
    }

    /// Like [`Self::ask_confirm`], but accept unlocks only once the user types
    /// `require` verbatim — for irreversible whole-remote actions, where one
    /// stray Return would erase everything.
    pub(crate) fn ask_confirm_typed(
        &mut self,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        confirm_label: impl Into<SharedString>,
        require: impl Into<SharedString>,
        action: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let modal = cx.new(|cx| ConfirmModal::new(title, message, confirm_label, true, cx).require_text(require, cx));
        self.show_confirm(modal, action, cx);
    }

    pub(crate) fn show_confirm(
        &mut self,
        modal: Entity<ConfirmModal>,
        action: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let mut action = Some(action);
        let sub = cx.subscribe(&modal, move |this, _, event, cx| {
            this.modal = None;
            if let confirm::ConfirmEvent::Accepted = event
                && let Some(action) = action.take()
            {
                action(this, cx);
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
        if self.settings.open
            || matches!(self.menu, Some(ActiveMenu::Items { .. }))
            || self.modal.is_some()
            || self.prompt.is_some()
            || self.tasks_dock.open
        {
            self.settings.open = false;
            // Esc dismisses the transient Tasks dock, but leaves the Preview be.
            self.show_tasks(false, cx);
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
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            if let Err(e) = service.set_bwlimit(rate).await {
                this.update(cx, |this, cx| this.toast(format!("Couldn't set bandwidth limit: {e}"), true, cx)).ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn choose_download_dir(&mut self, cx: &mut Context<Self>) {
        self.choose_dir(cx, |this, dir, cx| {
            this.store.update(|s| s.download_dir = Some(dir));
            cx.notify();
        });
    }

    /// Ask for a folder; `on_pick` gets its path.
    fn choose_dir(
        &mut self,
        cx: &mut Context<Self>,
        on_pick: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static,
    ) {
        let rx =
            cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                this.update(cx, |this, cx| on_pick(this, dir.to_string_lossy().into_owned(), cx)).ok();
            }
        })
        .detach();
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
        // Only on change: setting an error notifies the field, which calls back here.
        for (field, error) in
            [(&self.settings.mount_size_field, size_error), (&self.settings.mount_age_field, age_error)]
        {
            let error = error.map(SharedString::from);
            if field.read(cx).error() != error {
                field.update(cx, |f, cx| f.set_error(error, cx));
            }
        }
        let valid = size_error.is_none() && age_error.is_none();
        let defaults = &self.store.get().mount_defaults;
        // The fields notify on every caret blink; write only real changes.
        if valid && (defaults.cache_max_size != size || defaults.cache_max_age != age) {
            self.store.update(|s| {
                s.mount_defaults.cache_max_size = size;
                s.mount_defaults.cache_max_age = age;
            });
        }
    }

    pub(crate) fn choose_mount_dir(&mut self, cx: &mut Context<Self>) {
        self.choose_dir(cx, |this, dir, cx| this.set_mount_dir(Some(dir), cx));
    }

    /// Mount remotes under `dir` (`None` = `~/rspace`). Refused while anything
    /// is mounted: those mounts would be stranded at the old place.
    pub(crate) fn set_mount_dir(&mut self, dir: Option<String>, cx: &mut Context<Self>) {
        if !self.mounted.is_empty() || !self.mount_status.is_empty() {
            self.toast("Unmount everything before moving the mount folder", true, cx);
            return;
        }
        rspace_core::set_mount_dir(dir.as_ref().map(Into::into));
        self.store.update(|s| s.mount_dir = dir);
        cx.notify();
    }
}
