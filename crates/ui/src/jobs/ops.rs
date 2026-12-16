//! File operations (new/rename/copy/paste/delete/upload) and the job queue.

use rspace_rclone_rc::is_web_url;

use super::*;

/// Source-relative drop intent (Finder/Explorer convention): within one remote a
/// drag **moves**; across remotes it **copies**. Modifiers override, cross-OS —
/// force-copy is Option (macOS) / Ctrl (Windows·Linux); force-move is Cmd (macOS)
/// / Shift (Windows·Linux). Returns true for copy.
fn drop_is_copy(same_remote: bool, mods: Modifiers) -> bool {
    let (force_copy, force_move) =
        if cfg!(target_os = "macos") { (mods.alt, mods.platform) } else { (mods.control, mods.shift) };
    if force_copy {
        true
    } else if force_move {
        false
    } else {
        !same_remote
    }
}

impl Workspace {
    pub(crate) fn new_folder(&mut self, _: &NewFolder, _window: &mut Window, cx: &mut Context<Self>) {
        self.begin_new_folder(cx);
    }

    /// A drop on any folder target: file-list entries move/copy, OS files upload.
    pub(crate) fn drop_on(&mut self, drop: &FolderDrop, cx: &mut Context<Self>) {
        let (remote, dir) = (drop.remote.clone(), drop.dir.clone());
        match &drop.dropped {
            Dropped::Entries(dragged) => self.drop_into(dragged, remote, dir, drop.mods, cx),
            Dropped::Files(paths) => self.upload_paths(paths.clone(), remote, dir, cx),
        }
    }

    /// Move (or copy, if `copy`) the dragged entry — or the whole selection it
    /// belongs to — into `dst_remote:dst_dir`. Works within a remote (folder /
    /// breadcrumb drop) or across remotes (drop on the sidebar). One job per item.
    pub(crate) fn drop_into(
        &mut self,
        dragged: &DraggedEntry,
        dst_remote: String,
        dst_dir: String,
        mods: Modifiers,
        cx: &mut Context<Self>,
    ) {
        self.spring_clear();
        // The drag is self-contained (remote + items snapshotted at drag-start), so
        // the drop is correct even if spring-load switched the active tab.
        if dragged.remote.is_empty() || dragged.items.is_empty() {
            return;
        }
        let src = &dragged.remote;
        let mode = if drop_is_copy(*src == dst_remote, mods) { TransferMode::Copy } else { TransferMode::Move };
        for item in &dragged.items {
            if !dragged.stays(item, &dst_remote, &dst_dir) {
                self.spawn_transfer(mode, src, (&item.path, item.is_dir), &dst_remote, &dst_dir, cx);
            }
        }
    }

    /// One tracked copy/move job: `src_remote:path` lands in `dst_remote:dst_dir` under its own name.
    fn spawn_transfer(
        &mut self,
        mode: TransferMode,
        src_remote: &str,
        (path, is_dir): (&str, bool),
        dst_remote: &str,
        dst_dir: &str,
        cx: &mut Context<Self>,
    ) {
        let args = vec![
            ArgValue::Path { remote: src_remote.to_string(), path: path.to_string(), is_dir },
            ArgValue::Path { remote: dst_remote.to_string(), path: dst_dir.to_string(), is_dir: true },
        ];
        self.spawn_operation(mode.operation(), args, cx);
    }

    /// Run a registry [`Operation`] from resolved `args` as a tracked job — the
    /// shared execution path for the command palette (and, later, the context
    /// menu). Destructive ops confirm first; display targets and command string
    /// derive from the same `args`.
    pub(crate) fn run_operation(&mut self, op: Operation, args: Vec<ArgValue>, cx: &mut Context<Self>) {
        if !op.destructive() {
            self.spawn_operation(op, args, cx);
            return;
        }
        // The operand a destructive op consumes is its LAST path arg: the target
        // for delete/cleanup/rmdir, the *destination* for sync.
        let operand = args.iter().rev().find_map(|a| match a {
            ArgValue::Path { remote, path, .. } => Some((remote.clone(), path.clone())),
            ArgValue::Name(_) => None,
        });
        let (remote, path) = operand.unwrap_or_default();
        let accept = {
            let args = args.clone();
            move |this: &mut Self, cx: &mut Context<Self>| this.spawn_operation(op, args, cx)
        };
        if op == Operation::Sync {
            if let [ArgValue::Path { remote: src, path: src_path, .. }, ..] = args.as_slice() {
                let modal = self.sync_modal(&(src.clone(), src_path.clone()), &(remote, path), None, cx);
                self.show_confirm(modal, accept, cx);
            }
            return;
        }
        let root = path.is_empty();
        let name = leaf(&path, &remote).to_string();
        let (title, message, label) = match op {
            Operation::Cleanup => (
                format!("Clean up {name}?"),
                "Empties the trash and deletes old versions of files. Current files stay.",
                "Clean up",
            ),
            Operation::Rmdir => {
                (format!("Remove {name}?"), "The folder is removed only if it\u{2019}s empty.", "Remove folder")
            }
            Operation::Rmdirs => (
                format!("Remove empty folders in {name}?"),
                "Every folder in it that has no files is removed. Files stay.",
                "Remove empty folders",
            ),
            _ if root => (
                format!("Delete everything on {name}?"),
                "Erases every file and folder stored there. This can\u{2019}t be undone.",
                "Delete everything",
            ),
            _ => (format!("Delete {name}?"), "rspace can\u{2019}t undo this.", "Delete"),
        };
        let place = self.remote_row(&remote, &path, "");
        let modal = cx.new(|cx| {
            let modal =
                ConfirmModal::new(title, message, label, true, cx).badge("icons/trash.svg", DANGER).well(vec![place]);
            // A whole remote is unbounded and irreversible.
            if root { modal.require_text(remote, "The remote itself stays in your rclone config.", cx) } else { modal }
        });
        self.show_confirm(modal, accept, cx);
    }

    /// Backend type of the remote called `name` (`RemoteInfo::kind`), or empty if unknown.
    pub(crate) fn remote_kind(&self, name: &str) -> &str {
        self.remotes.iter().find(|r| r.name == name).map_or("", |r| r.kind.as_str())
    }

    /// A dialog's row for a folder on a remote.
    pub(crate) fn remote_row(&self, remote: &str, path: &str, meta: &'static str) -> WellRow {
        WellRow::place(remote_icon(self.remote_kind(remote)), format!("{remote}:{path}"), meta)
    }

    fn spawn_operation(&mut self, op: Operation, args: Vec<ArgValue>, cx: &mut Context<Self>) {
        // Args that don't fit leave these empty; the service then refuses the job.
        let ends = op.endpoints(&args).unwrap_or_default();
        let is_dir = ends.first().is_some_and(|e| e.is_dir);
        let operands = op.cli_operands(&args).unwrap_or_default();
        let command = rclone_cmd(op.cli_verb(is_dir), &operands.iter().map(String::as_str).collect::<Vec<_>>());
        // rclone names a fetched file, so its endpoint is the folder; list it by name.
        let fetched = match (op, args.as_slice()) {
            (Operation::CopyUrl, [ArgValue::Name(url), _]) => Some(url_leaf(url)),
            _ => None,
        };
        let targets = ends
            .into_iter()
            .map(|e| {
                let name = fetched.unwrap_or_else(|| leaf(&e.path, &e.remote)).to_string();
                JobTarget::new(name, e.remote, e.path, e.is_dir)
            })
            .collect();
        let service = self.app.service.clone();
        self.spawn_job(JobKind::Op(op), targets, command, true, cx, move |group| {
            let (service, args) = (service.clone(), args.clone());
            async move { service.run_operation(op, args, group).await }
        });
    }

    /// Reconcile two folders (Copy/Mirror/Bisync) as a tracked job. Source and
    /// destination are whole directories.
    pub(crate) fn spawn_sync(
        &mut self,
        mode: SyncMode,
        (src_remote, src_path): (String, String),
        (dst_remote, dst_path): (String, String),
        resync: bool,
        cx: &mut Context<Self>,
    ) {
        let (src_fs, dst_fs) = (format!("{src_remote}:{src_path}"), format!("{dst_remote}:{dst_path}"));
        let source = JobTarget::new(leaf(&src_path, &src_remote).to_string(), src_remote, src_path, true);
        let dest = JobTarget::new(leaf(&dst_path, &dst_remote).to_string(), dst_remote, dst_path, true);
        let mut parts = vec![src_fs.clone(), dst_fs.clone()];
        if mode == SyncMode::Bisync && resync {
            parts.push("--resync".to_string());
        }
        let command = rclone_cmd(mode.cli_verb(), &parts.iter().map(String::as_str).collect::<Vec<_>>());
        let service = self.app.service.clone();
        self.spawn_job(JobKind::Sync(mode), vec![source, dest], command, true, cx, move |group| {
            let (service, src_fs, dst_fs) = (service.clone(), src_fs.clone(), dst_fs.clone());
            async move { service.run_sync(mode, src_fs, dst_fs, resync, group).await }
        });
    }

    pub(crate) fn begin_new_folder(&mut self, cx: &mut Context<Self>) {
        if self.open_remote(cx).is_none() {
            return;
        }
        self.begin_edit("", "Folder name", true, None, |this, name, cx| this.create_folder(name, cx), cx);
    }

    /// Ask for a URL and copy its file into the open folder.
    pub(crate) fn begin_copy_url(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.open_remote(cx) else { return };
        let path = self.open_path(cx);
        let place = self.remote_row(&remote, &path, "");
        let input = cx.new(|cx| TextInput::new(cx, "https://example.com/file.zip"));
        let modal = cx.new(|cx| {
            let message = "Downloads the file straight to this folder.";
            ConfirmModal::new(Operation::CopyUrl.label(), message, "Copy", false, cx)
                .badge("icons/globe.svg", ACCENT_TEXT)
                .field("URL", "The file keeps its name from the URL.", input.clone(), check_url, cx)
                .well(vec![place])
        });
        let accept = move |this: &mut Self, cx: &mut Context<Self>| {
            let url = input.read(cx).text().trim().to_string();
            let dst = ArgValue::Path { remote, path, is_dir: true };
            this.run_operation(Operation::CopyUrl, vec![ArgValue::Name(url), dst], cx)
        };
        self.show_confirm(modal, accept, cx);
    }

    pub(crate) fn new_file(&mut self, _: &NewFile, _window: &mut Window, cx: &mut Context<Self>) {
        self.begin_upload(cx);
    }

    pub(crate) fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        if !self.explorer_focused(window, cx) {
            return;
        }
        let Some(remote) = self.open_remote(cx) else { return };
        if let Some(entry) = self.explorer().read(cx).cursor_entry() {
            self.begin_rename(remote, entry, cx);
        }
    }

    pub(crate) fn begin_rename(&mut self, remote: String, entry: Entry, cx: &mut Context<Self>) {
        let target = entry.path.clone();
        self.begin_edit(
            entry.name.clone(),
            "",
            entry.is_dir,
            Some(target),
            move |this, name, cx| this.rename_entry(remote, entry, name, cx),
            cx,
        );
    }

    fn rename_entry(&mut self, remote: String, entry: Entry, new_name: String, cx: &mut Context<Self>) {
        if new_name == entry.name {
            return;
        }
        self.explorer().update(cx, |e, _| e.set_pending(new_name.clone()));
        let target = ArgValue::Path { remote, path: entry.path, is_dir: entry.is_dir };
        self.spawn_operation(Operation::Rename, vec![target, ArgValue::Name(new_name)], cx);
    }

    fn create_folder(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(remote) = self.open_remote(cx) else { return };
        let dir = ArgValue::Path { remote, path: self.open_path(cx), is_dir: true };
        self.explorer().update(cx, |e, _| e.set_pending(name.clone()));
        self.spawn_operation(Operation::MakeDir, vec![dir, ArgValue::Name(name)], cx);
    }

    pub(crate) fn begin_upload(&mut self, cx: &mut Context<Self>) {
        // Captured before the picker opens: focus may move while it is up.
        let Some(remote) = self.open_remote(cx) else { return };
        let dst_dir = self.open_path(cx);
        let rx =
            cx.prompt_for_paths(PathPromptOptions { files: true, directories: true, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                this.update(cx, |this, cx| this.upload_paths(paths, remote, dst_dir, cx)).ok();
            }
        })
        .detach();
    }

    /// Upload `paths` into an explicit `remote:dst_dir`. The destination is
    /// passed in, never read from the focused pane: a file drop fires no
    /// mouse-down, so focus never moves to the pane that received it.
    pub(crate) fn upload_paths(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        remote: String,
        dst_dir: String,
        cx: &mut Context<Self>,
    ) {
        for path in paths {
            let is_dir = path.is_dir();
            let local = path.to_string_lossy().into_owned();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| local.clone());
            let (r, d) = (remote.clone(), dst_dir.clone());
            let dst_path = join_path(&d, &name);
            let cli = if is_dir { "copy" } else { "copyto" };
            let command = rclone_cmd(cli, &[&local, &format!("{r}:{dst_path}")]);
            // Local source has no remote location; only the destination is navigable.
            let destination = JobTarget::new(name, r.clone(), dst_path, is_dir);
            let service = self.app.service.clone();
            self.spawn_job(JobKind::Upload, vec![destination], command, true, cx, move |group| {
                let (service, local, r, d) = (service.clone(), local.clone(), r.clone(), d.clone());
                async move { service.upload(local, r, d, is_dir, group).await }
            });
        }
    }
    pub(crate) fn copy(&mut self, _: &CopyEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.explorer_focused(window, cx) {
            self.set_clipboard(TransferMode::Copy, cx);
        }
    }

    pub(crate) fn cut(&mut self, _: &CutEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.explorer_focused(window, cx) {
            self.set_clipboard(TransferMode::Move, cx);
        }
    }

    pub(crate) fn paste(&mut self, _: &PasteEntry, _window: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(cx);
    }

    pub(crate) fn delete(&mut self, _: &DeleteEntry, window: &mut Window, cx: &mut Context<Self>) {
        if self.explorer_focused(window, cx) {
            self.request_delete_selected(cx);
        }
    }

    pub(crate) fn request_delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(remote) = self.open_remote(cx) else { return };
        let entries = self.selected_entries(cx);
        let n = entries.len();
        if n == 0 {
            return;
        }
        let (title, label) = if n == 1 {
            (format!("Delete from {remote}?"), "Delete".to_string())
        } else {
            (format!("Delete {n} items from {remote}?"), format!("Delete {n} items"))
        };
        let items = entries
            .iter()
            .map(|e| WellRow::Item {
                icon: if e.is_dir { "icons/folder.svg" } else { "icons/file.svg" },
                name: e.name.clone().into(),
                meta: if e.is_dir { SharedString::default() } else { human_size(e.size).into() },
            })
            .collect();
        let modal = cx.new(|cx| {
            ConfirmModal::new(title, "rspace can\u{2019}t undo this.", label, true, cx)
                .badge("icons/trash.svg", DANGER)
                .well(WellRow::capped(items))
        });
        self.show_confirm(
            modal,
            move |this, cx| {
                for entry in &entries {
                    let target =
                        ArgValue::Path { remote: remote.clone(), path: entry.path.clone(), is_dir: entry.is_dir };
                    this.spawn_operation(Operation::Delete, vec![target], cx);
                }
            },
            cx,
        );
    }

    pub(crate) fn download_selected(&mut self, cx: &mut Context<Self>) {
        for entry in self.selected_entries(cx) {
            self.download_entry(&entry, cx);
        }
    }

    fn download_entry(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let Some(remote) = self.open_remote(cx) else { return };
        let dest = self.store.get().download_dir();
        let (path, is_dir) = (entry.path.clone(), entry.is_dir);
        let local = dest.join(&entry.name).to_string_lossy().into_owned();
        let source = JobTarget::new(entry.name.clone(), remote.clone(), path.clone(), is_dir);
        let destination = JobTarget::local(entry.name.clone(), local.clone(), is_dir);
        let command = rclone_cmd(TransferMode::Copy.cli_verb(is_dir), &[&format!("{remote}:{path}"), &local]);
        let service = self.app.service.clone();
        self.spawn_job(JobKind::Download, vec![source, destination], command, false, cx, move |group| {
            let (service, remote, path, dest) = (service.clone(), remote.clone(), path.clone(), dest.clone());
            async move { service.download(remote, path, is_dir, dest, group).await }
        });
    }

    pub(crate) fn set_clipboard(&mut self, mode: TransferMode, cx: &mut Context<Self>) {
        let Some(remote) = self.open_remote(cx) else { return };
        let entries = self.selected_entries(cx);
        if entries.is_empty() {
            return;
        }
        self.clipboard = Some(Clipboard { remote, entries, mode });
        cx.notify();
    }

    /// Paste every clipboard item into the open directory, one job each.
    pub(crate) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        self.paste_clipboard_into(self.open_path(cx), cx);
    }

    /// Paste every clipboard item into `dst_dir`, one job each. A cut clears the
    /// clipboard once enqueued; a copy stays for repeated pastes.
    pub(crate) fn paste_clipboard_into(&mut self, dst_dir: String, cx: &mut Context<Self>) {
        let Some(clip) = self.clipboard.clone() else {
            return;
        };
        let Some(dst_remote) = self.open_remote(cx) else { return };
        for entry in &clip.entries {
            if !stays_put(&clip.remote, &entry.path, entry.is_dir, &dst_remote, &dst_dir) {
                let item = (entry.path.as_str(), entry.is_dir);
                self.spawn_transfer(clip.mode, &clip.remote, item, &dst_remote, &dst_dir, cx);
            }
        }
        if matches!(clip.mode, TransferMode::Move) {
            self.clipboard = None;
        }
        cx.notify();
    }

    /// Enqueue a tracked job on the [`Jobs`] entity. Thin delegate so the file
    /// operations above don't reach into the entity directly.
    fn spawn_job<F, Fut>(
        &mut self,
        kind: JobKind,
        targets: Vec<JobTarget>,
        command: String,
        reload_on_done: bool,
        cx: &mut Context<Self>,
        run: F,
    ) where
        F: Fn(String) -> Fut + 'static,
        Fut: std::future::Future<Output = Result<u64, ServiceError>> + 'static,
    {
        self.jobs.update(cx, move |jobs, cx| jobs.spawn_job(kind, targets, command, reload_on_done, cx, run));
    }

    pub(crate) fn retry_job(&mut self, id: usize, cx: &mut Context<Self>) {
        self.jobs.update(cx, |jobs, cx| jobs.retry(id, cx));
    }

    pub(crate) fn clear_job(&mut self, id: usize, cx: &mut Context<Self>) {
        self.jobs.update(cx, |jobs, cx| jobs.clear_job(id, cx));
    }
}

/// The last segment of `path`, or `fallback` at the root.
fn leaf<'a>(path: &'a str, fallback: &'a str) -> &'a str {
    path.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(fallback)
}

/// The last path segment of `url`, or all of it when it has none. Drops the query,
/// which is long and secret on signed URLs.
fn url_leaf(url: &str) -> &str {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    leaf(url, url)
}

/// [`is_web_url`] for a field; an address still being typed isn't called wrong.
fn check_url(text: &str) -> FieldCheck {
    let lower = text.to_ascii_lowercase();
    if is_web_url(text) {
        FieldCheck::Ok
    } else if ["https://", "http://"].iter().any(|s| s.starts_with(&lower)) {
        FieldCheck::Incomplete
    } else {
        FieldCheck::Invalid("Enter a full address, starting with https:// or http://.")
    }
}

#[cfg(test)]
mod tests {
    use super::{FieldCheck, check_url, url_leaf};

    #[test]
    fn url_leaf_names_the_file() {
        assert_eq!(url_leaf("https://x.com/a/b.zip?sig=c/d#e"), "b.zip");
        assert_eq!(url_leaf("https://x.com/"), "https://x.com/");
    }

    #[test]
    fn check_url_waits_for_a_whole_address() {
        for text in ["", "h", "https", "HTTPS://", "http:/"] {
            assert_eq!(check_url(text), FieldCheck::Incomplete, "{text}");
        }
        for text in ["https://x.com/a.zip", "http://nas.local:80/f?x=1", "https://[::1]/f"] {
            assert_eq!(check_url(text), FieldCheck::Ok, "{text}");
        }
        for text in ["x.com/a.zip", "ftp://x.com/a", "https:///a", "https://x.com/a b"] {
            assert!(matches!(check_url(text), FieldCheck::Invalid(_)), "{text}");
        }
    }
}
