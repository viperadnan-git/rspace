//! Remote list: loading, pinning, ordering, renaming, deletion.

use super::*;

/// Drop pins whose remote is gone from the config (deleted or renamed outside
/// rspace). An empty list proves nothing: the config file may just be missing.
/// Returns whether any were dropped.
fn drop_stale_pins(pinned: &mut Vec<String>, remotes: &[RemoteInfo]) -> bool {
    let before = pinned.len();
    if !remotes.is_empty() {
        pinned.retain(|name| remotes.iter().any(|r| &r.name == name));
    }
    pinned.len() != before
}

impl Workspace {
    pub(crate) fn load_remotes(&self, cx: &mut Context<Self>) {
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let result = service.remotes().await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(remotes) => {
                        this.remotes = remotes;
                        if drop_stale_pins(&mut this.pinned, &this.remotes) {
                            this.app.db.save_pinned(&this.pinned);
                        }
                        this.mount_at_startup(cx);
                    }
                    Err(e) if e.is_config_locked() => this.unlock_config(cx),
                    Err(e) => {
                        this.toast(ToastBody::failed("Couldn\u{2019}t load your remotes").detail(e.to_string()), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn load_remote(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(remote) = self.ordered_remotes().get(ix) {
            let name = remote.name.clone();
            let path = self.remote_paths.get(&name).cloned().unwrap_or_default();
            self.navigate(name, path, None, cx);
        }
    }

    pub(crate) fn is_pinned(&self, name: &str) -> bool {
        self.pinned.iter().any(|n| n == name)
    }

    /// Why `name` can't be renamed now: a mount or task goes on using the old name.
    pub(crate) fn rename_blocked(&self, name: &str, cx: &App) -> Option<&'static str> {
        if self.mount_state(name).is_some_and(|m| !matches!(m, MountState::Failed(_))) {
            Some("Unmount it before renaming")
        } else if self.jobs.read(cx).running_count() > 0 {
            Some("Wait for running tasks to finish before renaming")
        } else {
            None
        }
    }

    /// Rename a remote in the rclone config, and everything kept under its name.
    pub(crate) fn rename_remote(&mut self, old: String, new: String, cx: &mut Context<Self>) {
        let failed = |old: &str, why: String| ToastBody::failed(format!("Couldn\u{2019}t rename {old}")).detail(why);
        // Asked again: signing in may have taken a while since the form was checked.
        if let Some(why) = self.rename_blocked(&old, cx) {
            self.toast(failed(&old, why.into()), cx);
            return self.load_remotes(cx);
        }
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let result = service.config_rename(old.clone(), new.clone()).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.remote_renamed(&old, &new, cx),
                    Err(e) => {
                        this.toast(failed(&old, e.to_string()), cx);
                    }
                }
                this.load_remotes(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Carry pins, mount settings, history, tabs and the clipboard over.
    fn remote_renamed(&mut self, old: &str, new: &str, cx: &mut Context<Self>) {
        let selected = self.sidebar_cursor_name(cx).map(|n| if n == old { new.to_string() } else { n });
        self.app.db.rename_remote(old, new);
        self.pinned = self.app.db.load_pinned();
        self.recent_folders = self.app.db.recent_folders(RECENT_FOLDERS_FETCH);
        self.mount_configs.remove(new);
        if let Some(config) = self.mount_configs.remove(old) {
            self.mount_configs.insert(new.to_string(), config);
        }
        self.mount_at_startup.remove(new);
        if self.mount_at_startup.remove(old) {
            self.mount_at_startup.insert(new.to_string());
        }
        rspace_core::set_mount_path(new, rspace_core::custom_mountpoint(old));
        rspace_core::set_mount_path(old, None);
        if self.mounts.remove(old).is_some() {
            self.mounts_changed(cx);
        }
        if let Some(path) = self.remote_paths.remove(old) {
            self.remote_paths.insert(new.to_string(), path);
        }
        if let Some(clip) = self.clipboard.as_mut().filter(|c| c.remote == old) {
            clip.remote = new.to_string();
        }
        for tab in self.groups.iter().flat_map(|g| &g.tabs) {
            tab.pane.update(cx, |pane, cx| {
                for place in pane.history.iter_mut().filter(|l| l.remote == old) {
                    place.remote = new.to_string();
                }
                if pane.open_remote.as_deref() == Some(old) {
                    pane.open_remote = Some(new.to_string());
                    let path = pane.path.clone();
                    pane.explorer.update(cx, |e, cx| e.show(Some(new.to_string()), path, None, cx));
                }
            });
        }
        // Renamed here too, so the row doesn't drop out until the list reloads.
        if let Some(remote) = self.remotes.iter_mut().find(|r| r.name == old) {
            remote.name = new.to_string();
        }
        self.remotes.sort_by_key(|r| r.name.to_lowercase());
        self.select_remote(selected.as_deref(), cx);
        cx.notify();
    }

    /// Confirm, then remove a remote from the rclone config (files untouched).
    pub(crate) fn request_delete_remote(&mut self, name: String, cx: &mut Context<Self>) {
        let kind = self.remote_kind(&name).to_string();
        let row = WellRow::Item { icon: remote_icon(&kind), name: name.clone().into(), meta: kind.into() };
        let modal = cx.new(|cx| {
            ConfirmModal::new(
                format!("Delete remote {name}?"),
                "Removes it from your rclone config. Files stored on it aren\u{2019}t touched.",
                "Delete remote",
                true,
                cx,
            )
            .badge("icons/trash.svg", DANGER)
            .well(vec![row])
            .require_text(name.clone(), "", cx)
        });
        self.show_confirm(modal, move |this, cx| this.delete_remote(name, cx), cx);
    }

    pub(crate) fn delete_remote(&mut self, name: String, cx: &mut Context<Self>) {
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let result = service.config_delete(name.clone()).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        // Reset any tab parked on the now-deleted remote back to
                        // the welcome screen, clearing its explorer listing too.
                        for group in &this.groups {
                            for tab in &group.tabs {
                                if tab.pane.read(cx).open_remote.as_deref() != Some(name.as_str()) {
                                    continue;
                                }
                                tab.pane.update(cx, |pane, cx| {
                                    pane.open_remote = None;
                                    pane.path = String::new();
                                    pane.history.clear();
                                    pane.history_pos = 0;
                                    pane.explorer.update(cx, |e, cx| e.show(None, String::new(), None, cx));
                                });
                            }
                        }
                        this.remote_paths.remove(&name);
                        this.pinned.retain(|n| n != &name);
                        this.app.db.save_pinned(&this.pinned);
                        this.app.db.forget_mount(&name);
                        rspace_core::set_mount_path(&name, None);
                        this.mount_configs.remove(&name);
                        this.mount_at_startup.remove(&name);
                        this.load_remotes(cx);
                    }
                    Err(e) => {
                        let title = format!("Couldn\u{2019}t delete remote {name}");
                        this.toast(ToastBody::failed(title).detail(e.to_string()), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Pinned remotes (in pinned order), then the rest in their existing sort.
    pub(crate) fn pinned_remotes(&self) -> Vec<RemoteInfo> {
        self.pinned.iter().filter_map(|n| self.remotes.iter().find(|r| &r.name == n).cloned()).collect()
    }

    pub(crate) fn unpinned_remotes(&self) -> Vec<RemoteInfo> {
        self.remotes.iter().filter(|r| !self.is_pinned(&r.name)).cloned().collect()
    }

    pub(crate) fn ordered_remotes(&self) -> Vec<RemoteInfo> {
        let mut v = self.pinned_remotes();
        v.extend(self.unpinned_remotes());
        v
    }

    /// Number of pinned rows shown (only pins that exist in the remote list).
    pub(crate) fn pinned_count(&self) -> usize {
        self.pinned_remotes().len()
    }

    pub(crate) fn has_open_remote(&self, cx: &App) -> bool {
        self.open_remote(cx).is_some()
    }

    pub(crate) fn mounted_set(&self) -> HashSet<String> {
        self.mounted_remotes().into_iter().collect()
    }

    fn sidebar_cursor_name(&self, cx: &App) -> Option<String> {
        self.sidebar.read(cx).selected_name(&self.ordered_remotes())
    }

    pub(crate) fn toggle_pin(&mut self, name: String, cx: &mut Context<Self>) {
        let selected = self.sidebar_cursor_name(cx);
        match self.pinned.iter().position(|n| n == &name) {
            Some(pos) => {
                self.pinned.remove(pos);
            }
            None => self.pinned.push(name.clone()),
        }
        self.app.db.save_pinned(&self.pinned);
        self.select_remote(selected.as_deref(), cx);
        cx.notify();
    }

    /// A remote dropped in the sidebar: pinned at `slot`, or unpinned.
    pub(crate) fn place_remote(&mut self, name: &str, slot: &RemoteSlot, cx: &mut Context<Self>) {
        if matches!(slot, RemoteSlot::PinBefore(b) if b == name) {
            return;
        }
        let selected = self.sidebar_cursor_name(cx);
        self.pinned.retain(|n| n != name);
        match slot {
            RemoteSlot::Unpin => {}
            RemoteSlot::PinBefore(before) => {
                let at = self.pinned.iter().position(|n| n == before).unwrap_or(self.pinned.len());
                self.pinned.insert(at, name.to_string());
            }
            RemoteSlot::PinLast => self.pinned.push(name.to_string()),
        }
        self.app.db.save_pinned(&self.pinned);
        self.select_remote(selected.as_deref(), cx);
        cx.notify();
    }

    /// Move the sidebar cursor/highlight onto `name` (no-op if it isn't listed).
    /// The highlight is derived from this by-name, so every path that opens or
    /// reorders remotes routes through here — the selection can't drift from the
    /// open remote.
    pub(crate) fn select_remote(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        let ordered = self.ordered_remotes();
        self.sidebar.update(cx, |s, _| s.select_by_name(name, &ordered));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_pins_go_but_an_empty_config_keeps_them() {
        let remotes = |names: &[&str]| -> Vec<RemoteInfo> {
            names.iter().map(|n| RemoteInfo { name: n.to_string(), kind: String::new() }).collect()
        };
        let mut pinned = vec!["b".to_string(), "gone".into(), "a".into()];
        assert!(!drop_stale_pins(&mut pinned, &remotes(&[])));
        assert_eq!(pinned.len(), 3);
        assert!(drop_stale_pins(&mut pinned, &remotes(&["a", "b", "c"])));
        assert_eq!(pinned, ["b", "a"], "order kept");
        assert!(!drop_stale_pins(&mut pinned, &remotes(&["a", "b"])));
    }
}
