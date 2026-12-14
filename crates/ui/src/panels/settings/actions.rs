//! Settings actions: rclone overrides, cache and data cleanup.

use super::*;

impl Workspace {
    pub(crate) fn begin_rclone_edit(&mut self, field: RcloneField, current: String, cx: &mut Context<Self>) {
        let input = cx.new(|cx| crate::text_input::TextInput::new(cx, field.placeholder()));
        if !current.is_empty() {
            input.update(cx, |i, cx| i.set_text(current, cx));
        }
        self.settings.rclone_edit = Some((field, input));
        self.settings.rclone_edit_focus = true;
        cx.notify();
    }

    pub(super) fn cancel_rclone_edit(&mut self, cx: &mut Context<Self>) {
        self.settings.rclone_edit = None;
        cx.notify();
    }

    /// Save the edited override (validating the binary), then relaunch.
    pub(super) fn confirm_rclone_edit(&mut self, cx: &mut Context<Self>) {
        let Some((field, input)) = self.settings.rclone_edit.as_ref() else {
            return;
        };
        let field = *field;
        let path = input.read(cx).text().trim().to_string();
        if path.is_empty() {
            self.cancel_rclone_edit(cx);
            return;
        }
        if field == RcloneField::Config {
            self.set_rclone_override(field, Some(path));
            return cx.restart();
        }
        if self.settings.rclone_checking {
            return;
        }
        self.settings.rclone_checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let checked = {
                let path = path.clone();
                cx.background_spawn(async move { rspace_rclone_rc::check_path(&path) }).await
            };
            this.update(cx, |this, cx| {
                this.settings.rclone_checking = false;
                match checked {
                    Ok(_) => {
                        this.set_rclone_override(field, Some(path));
                        cx.restart();
                    }
                    Err(e) => this.toast(e, true, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Fill the edit input from a file picker (the user still confirms).
    pub(super) fn browse_rclone_edit(&mut self, cx: &mut Context<Self>) {
        if let Some((_, input)) = self.settings.rclone_edit.as_ref() {
            pick_file_into(input.clone(), cx);
        }
    }

    /// Drop an override and relaunch (back to automatic resolution).
    pub(super) fn reset_rclone(&mut self, field: RcloneField, cx: &mut Context<Self>) {
        self.set_rclone_override(field, None);
        cx.restart();
    }

    /// Persist (`Some`) or clear (`None`) the override for `field`.
    fn set_rclone_override(&mut self, field: RcloneField, value: Option<String>) {
        self.store.update(|s| match field {
            RcloneField::Binary => s.rclone_path = value,
            RcloneField::Config => s.rclone_config_path = value,
        });
    }

    /// Refuse while mounts are live (clearing the cache would corrupt them),
    /// else confirm before deleting rclone's cache dir.
    pub(super) fn request_clear_rclone_cache(&mut self, cx: &mut Context<Self>) {
        if !self.mounted.is_empty() {
            self.toast("Unmount all remotes before clearing the cache", true, cx);
            return;
        }
        if self.settings.rclone_paths.is_none() {
            return;
        }
        self.ask_confirm(
            "Clear rclone cache?",
            "Deletes rclone's shared cache directory (used by all rclone tools on this system). It is rebuilt on demand.",
            "Clear",
            false,
            |this, cx| this.clear_rclone_cache(cx),
            cx,
        );
    }

    fn clear_rclone_cache(&mut self, cx: &mut Context<Self>) {
        if !self.mounted.is_empty() {
            self.toast("Unmount all remotes before clearing the cache", true, cx);
            return;
        }
        let Some(cache) = self.settings.rclone_paths.as_ref().map(|p| p.cache.clone()) else {
            return;
        };
        let _ = std::fs::remove_dir_all(&cache);
        self.settings.rclone_cache_size = Some(0);
        self.toast("rclone cache cleared", false, cx);
    }

    /// Confirm, then clear disposable history + logs (keeps preferences + pins).
    pub(super) fn request_cleanup(&mut self, cx: &mut Context<Self>) {
        self.ask_confirm(
            "Clean up data?",
            "Clears remote and command history, the job log, and old logs. Your preferences and pinned remotes are kept.",
            "Clean up",
            false,
            |this, cx| this.cleanup_storage(cx),
            cx,
        );
    }

    /// `clear_history` VACUUMs and the log sweep walks a directory; both block,
    /// so they run off the UI thread.
    fn cleanup_storage(&mut self, cx: &mut Context<Self>) {
        let (db, logs) = (self.app.db.clone(), self.app.paths.logs_dir().to_path_buf());
        self.recent_folders.clear();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async move {
                    db.clear_history();
                    delete_rotated_logs(&logs);
                })
                .await;
            this.update(cx, |this, cx| {
                this.refresh_storage_size(cx);
                this.toast("Cleaned up", false, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn delete_rotated_logs(logs_dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(logs_dir) else {
        return;
    };
    // Only rspace's own logs: rclone rotates `rclone.log` itself.
    let files: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rspace")))
        .collect();
    let active = files
        .iter()
        .filter_map(|p| p.metadata().ok()?.modified().ok().map(|t| (p, t)))
        .max_by_key(|&(_, t)| t)
        .map(|(p, _)| p.clone());
    for p in &files {
        if Some(p) != active.as_ref() {
            let _ = std::fs::remove_file(p);
        }
    }
}
