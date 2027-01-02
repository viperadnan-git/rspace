//! Settings actions: rclone overrides, cache and data cleanup.

use super::*;
use crate::mount_options::tilde;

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
            return self.set_rclone_override(field, Some(path), cx);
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
                    Ok(_) => this.set_rclone_override(field, Some(path), cx),
                    Err(e) => {
                        this.toast(ToastBody::failed("Couldn\u{2019}t use this rclone").detail(e), cx);
                    }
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
        self.set_rclone_override(field, None, cx);
    }

    /// Persist (`Some`) or clear (`None`) the override for `field`, then relaunch,
    /// as it is only read at launch.
    fn set_rclone_override(&mut self, field: RcloneField, value: Option<String>, cx: &mut Context<Self>) {
        self.store.update(|s| match field {
            RcloneField::Binary => s.rclone_path = value,
            RcloneField::Config => s.rclone_config_path = value,
        });
        self.settings.rclone_edit = None;
        if !self.exit(Exit::Restart, cx) {
            self.toast(ToastBody::done("Saved").detail("Takes effect the next time rspace starts."), cx);
        }
        cx.notify();
    }

    /// Refuse while mounts are live (clearing the cache would corrupt them),
    /// else confirm before deleting rclone's cache dir.
    pub(super) fn request_clear_rclone_cache(&mut self, cx: &mut Context<Self>) {
        if self.settings.clearing_cache {
            return;
        }
        if self.any_mounted() {
            self.toast_unmount_first("Unmount all remotes to clear the cache", cx);
            return;
        }
        let Some(paths) = &self.settings.rclone_paths else {
            return;
        };
        let size = self.settings.rclone_cache_size.map(|n| human_size(n as i64));
        let label = size.as_ref().map_or("Clear".to_string(), |size| format!("Clear {size}"));
        let cache = tilde(std::path::Path::new(&paths.cache));
        let row = WellRow::place("icons/folder.svg", cache, size.unwrap_or_default());
        let modal = cx.new(|cx| {
            let message = "Every rclone tool on this computer shares it. rclone rebuilds it when needed.";
            ConfirmModal::new("Clear the rclone cache?", message, label, false, cx)
                .badge("icons/database.svg", FG_MUTED)
                .well(vec![row])
        });
        self.show_confirm(modal, |this, cx| this.clear_rclone_cache(cx), cx);
    }

    /// The cache can hold many GB, so it is deleted off the UI thread;
    /// [`Self::run_mount`] refuses to mount meanwhile.
    fn clear_rclone_cache(&mut self, cx: &mut Context<Self>) {
        if self.any_mounted() {
            self.toast_unmount_first("Unmount all remotes to clear the cache", cx);
            return;
        }
        let Some(cache) = self.settings.rclone_paths.as_ref().map(|p| p.cache.clone()) else {
            return;
        };
        self.settings.clearing_cache = true;
        let pending = self.toast(ToastBody::working("Clearing the rclone cache\u{2026}"), cx);
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { std::fs::remove_dir_all(&cache) }).await;
            this.update(cx, |this, cx| {
                this.settings.clearing_cache = false;
                let body = match result {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        ToastBody::failed("Couldn\u{2019}t clear all of the rclone cache").detail(e.to_string())
                    }
                    _ => ToastBody::done("Cleared the rclone cache"),
                };
                this.resolve_toast(pending, body, cx);
                this.fetch_rclone_info(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Confirm, then clear disposable history + logs (keeps preferences + pins).
    pub(super) fn request_cleanup(&mut self, cx: &mut Context<Self>) {
        let message = match self.settings.storage_size {
            Some((_, clearable)) => format!("Frees {}.", human_size(clearable as i64)),
            None => "Frees the space used by history and old logs.".to_string(),
        };
        let modal = cx.new(|cx| {
            ConfirmModal::new("Clean up rspace data?", message, "Clean up", false, cx)
                .badge("icons/database.svg", FG_MUTED)
                .well(vec![
                    WellRow::Removed("Recent folders and command history"),
                    WellRow::Removed("Old logs"),
                    WellRow::Rule,
                    WellRow::Kept("Preferences and pinned remotes"),
                ])
        });
        self.show_confirm(modal, |this, cx| this.cleanup_storage(cx), cx);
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
                this.toast(ToastBody::done("Cleaned up rspace data"), cx);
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
