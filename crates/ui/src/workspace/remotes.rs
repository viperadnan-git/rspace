//! Remote list: loading, pinning, ordering, deletion.

use super::*;

impl Workspace {
    pub(crate) fn load_remotes(&self, cx: &mut Context<Self>) {
        let service = self.app.service.clone();
        cx.spawn(async move |this, cx| {
            let result = service.remotes().await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(remotes) => {
                        this.remotes = remotes;
                        this.mount_at_startup(cx);
                    }
                    Err(e) if e.is_config_locked() => this.unlock_config(cx),
                    Err(e) => this.toast(format!("Couldn't load remotes: {e}"), true, cx),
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

    /// Confirm, then remove a remote from the rclone config (files untouched).
    pub(crate) fn request_delete_remote(&mut self, name: String, cx: &mut Context<Self>) {
        let shown = name.clone();
        self.ask_confirm(
            "Delete remote?",
            format!("Remove \u{201c}{shown}\u{201d} from the rclone config. Files on the remote are not deleted."),
            "Delete",
            true,
            move |this, cx| this.delete_remote(name, cx),
            cx,
        );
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
                        this.mount_configs.remove(&name);
                        this.mount_at_startup.remove(&name);
                        this.load_remotes(cx);
                    }
                    Err(e) => this.toast(format!("Couldn't delete \"{name}\": {e}"), true, cx),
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

    pub(crate) fn move_pinned(&mut self, name: &str, up: bool, cx: &mut Context<Self>) {
        let selected = self.sidebar_cursor_name(cx);
        if let Some(i) = self.pinned.iter().position(|n| n == name) {
            let j = if up { i.checked_sub(1) } else { (i + 1 < self.pinned.len()).then_some(i + 1) };
            if let Some(j) = j {
                self.pinned.swap(i, j);
                self.app.db.save_pinned(&self.pinned);
            }
        }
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
