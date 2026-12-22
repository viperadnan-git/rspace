//! File-preview pane: classify by extension, fetch over `--rc-serve` (capped,
//! cached), and render an image / text view, or a rich info card otherwise.
//!
//! A focusless child view: it observes the explorer's cursor and keeps its
//! subject in sync. The workspace owns only the pane's visibility/width.
//!
//! Adding a format: give it an arm in [`classify`] and a render branch in
//! [`PreviewPane::render`]. Adding a whole new kind: add a [`PreviewKind`]
//! variant (drives the fetch) and a [`PreviewState`] variant (drives rendering).

use std::sync::Arc;

use gpui::{Image, ImageFormat, WeakEntity};

use crate::image_view::ImageView;

use super::*;

/// Range cap per fetch: text is shown truncated, images skipped past the cap.
const TEXT_MAX: u64 = 256 * 1024;
const IMAGE_MAX: u64 = 16 * 1024 * 1024;
/// Decoded previews kept for instant re-selection.
const CACHE_CAP: usize = 24;
/// Largest unmounted file Quick Look downloads first; mounted remotes have no cap.
const QUICK_LOOK_MAX: u64 = 512 * 1024 * 1024;

const TEXT_EXTS: &[&str] = &[
    "txt",
    "text",
    "md",
    "markdown",
    "rst",
    "log",
    "csv",
    "tsv",
    "json",
    "json5",
    "jsonc",
    "yaml",
    "yml",
    "toml",
    "ini",
    "conf",
    "cfg",
    "env",
    "properties",
    "xml",
    "svg",
    "html",
    "htm",
    "css",
    "scss",
    "less",
    "rs",
    "py",
    "pyi",
    "js",
    "jsx",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "go",
    "c",
    "h",
    "cc",
    "cpp",
    "cxx",
    "hpp",
    "hh",
    "java",
    "kt",
    "kts",
    "swift",
    "rb",
    "php",
    "pl",
    "lua",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "bat",
    "sql",
    "graphql",
    "proto",
    "dockerfile",
    "makefile",
    "cmake",
    "gradle",
    "vim",
    "el",
    "clj",
    "ex",
    "exs",
    "erl",
    "hs",
    "ml",
    "scala",
    "dart",
    "r",
    "jl",
    "nim",
    "zig",
    "tf",
    "diff",
    "patch",
    "gitignore",
    "editorconfig",
];

/// What a file can be rendered as, decided by extension (the extension point).
#[derive(Clone, Copy)]
pub(crate) enum PreviewKind {
    Image(ImageFormat),
    Text,
}

fn classify(name: &str) -> Option<PreviewKind> {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return Some(PreviewKind::Text); // extensionless: README, LICENSE, Makefile…
    };
    Some(match ext.to_ascii_lowercase().as_str() {
        "png" => PreviewKind::Image(ImageFormat::Png),
        "jpg" | "jpeg" => PreviewKind::Image(ImageFormat::Jpeg),
        "gif" => PreviewKind::Image(ImageFormat::Gif),
        "webp" => PreviewKind::Image(ImageFormat::Webp),
        "bmp" => PreviewKind::Image(ImageFormat::Bmp),
        "tif" | "tiff" => PreviewKind::Image(ImageFormat::Tiff),
        "svg" => PreviewKind::Image(ImageFormat::Svg),
        ext if TEXT_EXTS.contains(&ext) => PreviewKind::Text,
        _ => return None,
    })
}

/// The rendered (or in-flight) state of the current preview.
#[derive(Clone)]
pub(crate) enum PreviewState {
    Loading,
    Image(Arc<Image>),
    Text(SharedString),
    /// Directory, or a type we can't render: show the info card only.
    Info,
    TooLarge,
    Error(SharedString),
}

/// An on-demand fact about the subject: a directory's total size (rclone walks
/// the tree) or a file's checksum (may read the whole file). Opt-in, so idle
/// until asked.
#[derive(Clone)]
enum Detail {
    Idle,
    Loading,
    /// The text shown, and the value a click copies, if any.
    Done(String, Option<String>),
}

/// The preview subject: a selected entry, or the current directory/remote when
/// nothing is selected. Identity is `(remote, entry.path)` — qualified by remote
/// so an async result can't bind to a same-named path on a different remote.
struct Preview {
    remote: String,
    entry: Entry,
    state: PreviewState,
    detail: Detail,
}

impl Preview {
    fn is(&self, remote: &str, path: &str) -> bool {
        self.remote == remote && self.entry.path == path
    }
}

/// The preview pane: tracks the explorer cursor, fetches/caches content, renders.
/// Workspace-level and shared: it mirrors whichever tab is active, re-pointed via
/// [`Self::set_explorer`]. Its width and visibility belong to the right dock.
pub(crate) struct PreviewPane {
    workspace: WeakEntity<Workspace>,
    /// The explorer whose cursor we mirror — the active tab's.
    explorer: Entity<Explorer>,
    /// Observation of `explorer`; replaced when the explorer is re-pointed.
    _obs: gpui::Subscription,
    service: Service,
    current: Option<Preview>,
    /// The zoomable image component, reused across subjects.
    image: Entity<ImageView>,
    /// Recently loaded previews, keyed by `remote:path` (LRU, bounded).
    cache: Vec<(String, PreviewState)>,
}

impl PreviewPane {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        explorer: Entity<Explorer>,
        service: Service,
        cx: &mut Context<Self>,
    ) -> Self {
        // Track the cursor: every selection/navigation change notifies the
        // explorer, so observing it keeps the subject in sync.
        let obs = cx.observe(&explorer, |this, _, cx| this.refresh(cx));
        let image = cx.new(|_| ImageView::new());
        Self { workspace, explorer, _obs: obs, service, current: None, image, cache: Vec::new() }
    }

    /// Re-point at a different explorer (the active tab changed) and refresh.
    pub(crate) fn set_explorer(&mut self, explorer: Entity<Explorer>, cx: &mut Context<Self>) {
        self._obs = cx.observe(&explorer, |this, _, cx| this.refresh(cx));
        self.explorer = explorer;
        self.refresh(cx);
    }

    /// The open `(remote, path)`, read from the explorer (the source of what's
    /// shown) — never the workspace, which may be mid-update when `refresh` runs.
    fn location(&self, cx: &App) -> Option<(String, String)> {
        self.explorer.read(cx).location()
    }

    /// Keep the preview subject in sync: the selected entry, or the current
    /// directory/remote when nothing is selected (the cursor is not a selection).
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some((remote, path)) = self.location(cx) else {
            self.current = None;
            return;
        };
        let cursor = self.explorer.read(cx).cursor_entry();
        let subject_path = cursor.as_ref().map_or(path.clone(), |e| e.path.clone());
        if self.current.as_ref().is_some_and(|p| p.is(&remote, &subject_path)) {
            return;
        }
        let entry = cursor.unwrap_or_else(|| location_entry(&remote, &path));
        let key = format!("{remote}:{}", entry.path);
        if let Some(state) = self.cache_get(&key) {
            self.show_state(&state, cx);
            self.current = Some(Preview { remote, entry, state, detail: Detail::Idle });
            cx.notify();
            return;
        }
        let state = match classify(&entry.name) {
            _ if entry.is_dir => PreviewState::Info,
            None => PreviewState::Info,
            Some(PreviewKind::Image(_)) if entry.size as u64 > IMAGE_MAX => PreviewState::TooLarge,
            Some(kind) => {
                self.spawn_fetch(remote.clone(), entry.path.clone(), kind, cx);
                PreviewState::Loading
            }
        };
        self.current = Some(Preview { remote, entry, state, detail: Detail::Idle });
        cx.notify();
    }

    /// Walk the selected directory to total its size (rclone `operations/size`).
    fn calculate_dir_size(&mut self, cx: &mut Context<Self>) {
        self.load_detail(cx, async |service, remote, path| {
            let args = vec![ArgValue::Path { remote, path, is_dir: true }];
            let (method, params) = InfoOp::Size.build(&args)?;
            match InfoOp::Size.parse(&service.query(method, params).await.ok()?)? {
                InfoResult::Size { count, bytes } => {
                    Some((format!("{} \u{b7} {}", plural(count as u64, "item"), human_size(bytes)), None))
                }
                _ => None,
            }
        });
    }

    /// Hash the selected file with the backend's first native hash type.
    fn calculate_checksum(&mut self, hash: String, cx: &mut Context<Self>) {
        self.load_detail(cx, async move |service, remote, path| {
            let args = [ArgValue::Path { remote, path, is_dir: false }, ArgValue::Name(hash.clone())];
            let (method, params) = InfoOp::Hash.build(&args)?;
            let InfoResult::Hash(sum) = InfoOp::Hash.parse(&service.query(method, params).await.ok()?)? else {
                return None;
            };
            Some((format!("{} {sum}", hash.to_uppercase()), Some(sum)))
        });
    }

    /// Fill the subject's [`Detail`] from `load`, unless the subject changed meanwhile.
    fn load_detail(
        &mut self,
        cx: &mut Context<Self>,
        load: impl AsyncFnOnce(Service, String, String) -> Option<(String, Option<String>)> + 'static,
    ) {
        let Some(preview) = self.current.as_mut() else {
            return;
        };
        let (remote, path) = (preview.remote.clone(), preview.entry.path.clone());
        preview.detail = Detail::Loading;
        cx.notify();
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            let done = load(service, remote.clone(), path.clone()).await;
            this.update(cx, |this, cx| {
                if let Some(preview) = this.current.as_mut().filter(|p| p.is(&remote, &path)) {
                    let (text, copy) = done.unwrap_or_else(|| ("\u{2014}".into(), None));
                    preview.detail = Detail::Done(text, copy);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn spawn_fetch(&self, remote: String, path: String, kind: PreviewKind, cx: &mut Context<Self>) {
        let cap = match kind {
            PreviewKind::Image(_) => IMAGE_MAX,
            PreviewKind::Text => TEXT_MAX,
        };
        let service = self.service.clone();
        let (fetch_remote, fetch_path) = (remote.clone(), path.clone());
        cx.spawn(async move |this, cx| {
            let bytes = service.read_file(fetch_remote, fetch_path, cap).await;
            this.update(cx, |this, cx| this.on_loaded(remote, path, kind, bytes, cx)).ok();
        })
        .detach();
    }

    fn on_loaded(
        &mut self,
        remote: String,
        path: String,
        kind: PreviewKind,
        bytes: Result<Vec<u8>, ServiceError>,
        cx: &mut Context<Self>,
    ) {
        let state = match bytes {
            Err(e) => PreviewState::Error(e.to_string().into()),
            Ok(bytes) => match kind {
                PreviewKind::Image(format) => PreviewState::Image(Arc::new(Image::from_bytes(format, bytes))),
                PreviewKind::Text => PreviewState::Text(String::from_utf8_lossy(&bytes).into_owned().into()),
            },
        };
        if self.current.as_ref().is_some_and(|p| p.is(&remote, &path)) {
            self.show_state(&state, cx);
            self.current.as_mut().unwrap().state = state.clone();
            cx.notify();
        }
        self.cache_put(format!("{remote}:{path}"), state);
    }

    /// Feed an image state into the reused [`ImageView`]; other states need no
    /// child update (they render inline).
    fn show_state(&self, state: &PreviewState, cx: &mut Context<Self>) {
        if let PreviewState::Image(image) = state {
            self.image.update(cx, |v, cx| v.show(image.clone(), cx));
        }
    }

    /// Drop the previews kept for `remote`, whose name now means another remote
    /// or none.
    pub(crate) fn forget_remote(&mut self, remote: &str, cx: &mut Context<Self>) {
        self.cache.retain(|(key, _)| key.split_once(':').is_none_or(|(r, _)| r != remote));
        if self.current.as_ref().is_some_and(|p| p.remote == remote) {
            self.current = None;
            self.refresh(cx);
        }
    }

    /// LRU fetch: promote to most-recent on hit.
    fn cache_get(&mut self, key: &str) -> Option<PreviewState> {
        let pos = self.cache.iter().position(|(k, _)| k == key)?;
        let entry = self.cache.remove(pos);
        self.cache.push(entry.clone());
        Some(entry.1)
    }

    fn cache_put(&mut self, key: String, state: PreviewState) {
        if let Some(pos) = self.cache.iter().position(|(k, _)| *k == key) {
            self.cache.remove(pos);
        }
        self.cache.push((key, state));
        if self.cache.len() > CACHE_CAP {
            self.cache.remove(0);
        }
    }

    /// Backend type of the open remote (`RemoteInfo::kind`), or empty if unknown.
    fn open_remote_kind(&self, cx: &App) -> String {
        // Read this pane's own explorer (not the workspace's active tab) so the
        // glyph stays correct regardless of which tab is active.
        let Some((remote, _)) = self.explorer.read(cx).location() else {
            return String::new();
        };
        self.workspace.upgrade().map(|ws| ws.read(cx).remote_kind(&remote).to_string()).unwrap_or_default()
    }

    /// A big type glyph, shown when there's nothing to render (remote / dir /
    /// unsupported). The remote root uses the backend's brand icon.
    fn glyph(&self, entry: &Entry, cx: &App) -> impl IntoElement {
        let icon = match (entry.is_dir, entry.path.is_empty()) {
            (true, true) => remote_icon(&self.open_remote_kind(cx)),
            (true, false) => "icons/folder.svg",
            (false, _) => "icons/file.svg",
        };
        v_flex()
            .flex_1()
            .justify_center()
            .items_center()
            .p_3()
            .child(svg().path(icon).size(rem(64.0)).text_color(rgb(FG_SUBTLE)))
    }

    /// Metadata footer: name, a label/value grid, and the subject's actions.
    fn info(&self, entry: &Entry, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = match (entry.is_dir, entry.path.is_empty()) {
            (true, true) => match self.open_remote_kind(cx) {
                k if k.is_empty() => "Remote".to_string(),
                k => format!("Remote \u{b7} {k}"),
            },
            (true, false) => "Folder".to_string(),
            (false, _) => file_kind(&entry.name),
        };
        let detail = self.current.as_ref().map(|p| p.detail.clone()).unwrap_or(Detail::Idle);
        let size = match (&detail, entry.is_dir) {
            (Detail::Done(text, None), true) => Some(text.clone()),
            (_, true) => None,
            (_, false) => Some(human_size(entry.size)),
        };
        let checksum = match (&detail, entry.is_dir) {
            (Detail::Done(text, Some(copy)), false) => Some((text.clone(), copy.clone())),
            _ => None,
        };
        let date = human_date(&entry.mod_time);
        let full_path = self.current.as_ref().map(|p| format!("{}:{}", p.remote, entry.path));
        let label = |text: &'static str| div().w(rem(72.0)).flex_shrink_0().text_color(rgb(FG_SUBTLE)).child(text);
        // Values wrap rather than truncate: the info card shows every field in
        // full. Path is the exception: one line, with a copy button.
        let value = |text: String| div().flex_1().min_w(px(0.0)).text_color(rgb(FG_MUTED)).child(text);
        let fact = |name: &'static str, text: String| h_flex().items_start().child(label(name)).child(value(text));
        v_flex()
            .flex_shrink_0()
            .gap(rem(10.0))
            .p(rem(12.0))
            .border_t_1()
            .border_color(rgb(SEPARATOR))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(FG)).child(entry.name.clone()))
            .child(
                v_flex()
                    .gap(rem(4.0))
                    .text_xs()
                    .font_features(tabular_nums())
                    .child(fact("Kind", kind))
                    .when_some(size, |el, size| el.child(fact("Size", size)))
                    .when(!date.is_empty(), |el| el.child(fact("Modified", date)))
                    .when_some(full_path, |el, path| {
                        let ws = self.workspace.clone();
                        let copied = ws.upgrade().is_some_and(|w| w.read(cx).copied_from(CopySource::PreviewPath));
                        el.child(
                            h_flex().items_center().child(label("Path")).child(value(path.clone()).truncate()).child(
                                copy_button("copy-path", copied, "Copy path").flex_shrink_0().on_click(
                                    move |_, _, cx| {
                                        let path = path.clone();
                                        ws.update(cx, |ws, cx| {
                                            ws.copy_with_feedback(CopySource::PreviewPath, path, cx)
                                        })
                                        .ok();
                                    },
                                ),
                            ),
                        )
                    })
                    .when_some(checksum, |el, (text, copy)| {
                        el.child(
                            h_flex()
                                .id("checksum")
                                .items_start()
                                .cursor_pointer()
                                .tip("Copy checksum")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                })
                                .child(label("Checksum"))
                                .child(value(text)),
                        )
                    }),
            )
            .children(self.actions(entry, &detail, cx))
    }

    /// Quick Look and Show checksum for a file; Calculate size for a folder.
    fn actions(&self, entry: &Entry, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        let loading = matches!(detail, Detail::Loading);
        let idle = matches!(detail, Detail::Idle);
        let action = |id: &'static str, icon: &'static str, label: &'static str| {
            // Grows from its content width, so a narrow pane wraps the pair onto
            // two lines instead of clipping their labels.
            h_flex()
                .id(id)
                .flex_grow(1.0)
                .min_w(px(0.0))
                .h(rem(26.0))
                .px(rem(8.0))
                .justify_center()
                .gap(rem(6.0))
                .rounded_md()
                .bg(rgba(SELECT))
                .hover(|s| s.bg(rgba(SELECT_HOVER)))
                .cursor_pointer()
                .text_xs()
                .text_color(rgb(FG))
                .child(svg().path(icon).size(rem(13.0)).flex_shrink_0().text_color(rgb(FG)))
                .child(div().min_w(px(0.0)).truncate().child(label))
        };
        if entry.is_dir {
            return (idle || loading).then(|| {
                action(
                    "calc-size",
                    "icons/hard_drive.svg",
                    if loading { "Calculating\u{2026}" } else { "Calculate size" },
                )
                .when(idle, |el| el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.calculate_dir_size(cx))))
                .into_any_element()
            });
        }
        let hash = self.current.as_ref().and_then(|p| self.service.fs_info(&p.remote)?.hashes.first().cloned());
        let shortcut = crate::keybindings::action_keys(&QuickLook, cx);
        Some(
            h_flex()
                .flex_wrap()
                .gap(rem(6.0))
                .child(
                    action("quick-look", "icons/eye.svg", "Quick Look")
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(QuickLook), cx))
                        .children(shortcut.map(|keys| div().flex_shrink_0().text_color(rgb(FG_MUTED)).child(keys))),
                )
                .when_some(hash.filter(|_| idle || loading), |el, hash| {
                    el.child(
                        action(
                            "calc-hash",
                            "icons/hash.svg",
                            if loading { "Hashing\u{2026}" } else { "Show checksum" },
                        )
                        .when(idle, |el| {
                            el.on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.calculate_checksum(hash.clone(), cx)
                                }),
                            )
                        }),
                    )
                })
                .into_any_element(),
        )
    }
}

/// A synthetic directory entry for the current location — the open folder, or the
/// remote root (empty path) — used as the preview subject with no selection.
fn location_entry(remote: &str, path: &str) -> Entry {
    let name = if path.is_empty() {
        remote.to_string()
    } else {
        path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(path).to_string()
    };
    Entry { name, path: path.to_string(), size: 0, mod_time: String::new(), is_dir: true }
}

impl Render for PreviewPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // No open remote (welcome screen): the pane is open but has nothing to
        // show — a plain placeholder instead of a perpetual spinner.
        if self.explorer.read(cx).location().is_none() {
            return centered("Open a remote to preview files", FG_SUBTLE).into_any_element();
        }
        // Driven solely by the subject (`current`), never the cursor: with nothing
        // selected the subject is the current directory/remote.
        let content = match self.current.as_ref().map(|p| (&p.entry, &p.state)) {
            None => loading_view().into_any_element(),
            Some((_, PreviewState::Image(_))) => self.image.clone().into_any_element(),
            Some((_, PreviewState::Text(text))) => div()
                .id("preview-text")
                .flex_1()
                .min_h(px(0.0))
                .overflow_scroll()
                .p_3()
                .text_xs()
                .text_color(rgb(FG))
                .child(text.clone())
                .into_any_element(),
            Some((entry, PreviewState::Info)) => self.glyph(entry, cx).into_any_element(),
            Some((_, PreviewState::TooLarge)) => centered("File too large to preview", FG_SUBTLE).into_any_element(),
            Some((_, PreviewState::Error(message))) => v_flex()
                .flex_1()
                .justify_center()
                .items_center()
                .p_3()
                .gap_2()
                .child(div().text_xs().text_color(rgb(DANGER)).child(message.clone()))
                .into_any_element(),
            Some((_, PreviewState::Loading)) => loading_view().into_any_element(),
        };
        let entry = self.current.as_ref().map(|p| p.entry.clone());
        v_flex()
            .size_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(content)
            .when_some(entry, |el, entry| el.child(self.info(&entry, cx)))
            .into_any_element()
    }
}

impl Workspace {
    pub(crate) fn toggle_preview(&mut self, _: &TogglePreview, _: &mut Window, cx: &mut Context<Self>) {
        self.show_preview(!self.dock.open, cx);
    }

    /// The OS preview (macOS Quick Look) of the file under the cursor. A
    /// mounted remote is read in place; otherwise the file is fetched to a temp
    /// dir first, since the OS previewer needs a local path.
    pub(crate) fn quick_look(&mut self, _: &QuickLook, window: &mut Window, cx: &mut Context<Self>) {
        if !window.can_preview_files() {
            return;
        }
        let Some(remote) = self.open_remote(cx) else { return };
        let Some(entry) = self.explorer().read(cx).cursor_entry().filter(|e| !e.is_dir) else { return };
        if self.is_mounted(&remote)
            && let Some(local) = mounted_path(&remote, &entry.path)
        {
            window.preview_file(&local, &QuickLook);
            return;
        }
        if entry.size as u64 > QUICK_LOOK_MAX {
            let body = ToastBody::notice(format!("{} is too large for Quick Look", entry.name))
                .detail("Mount the remote to preview it.");
            self.toast(body, cx);
            return;
        }
        // ponytail: fetched copies are left for the OS to clear from $TMPDIR.
        let dir = std::env::temp_dir().join("rspace-quicklook");
        let fetching = format!("Fetching {}\u{2026}", entry.name);
        let fetching = move || ToastBody::working(fetching.clone()).detail("For Quick Look");
        let toast = self.toast(fetching(), cx);
        let service = self.app.service.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = service.fetch_to(&remote, &entry.path, &dir).await;
            this.update_in(cx, |this, window, cx| match res {
                Ok(local) => {
                    window.preview_file(&local, &QuickLook);
                    this.toasts.update(cx, |t, cx| t.dismiss(toast, cx));
                }
                Err(e) => {
                    let title = format!("Couldn\u{2019}t fetch {}", entry.name);
                    this.resolve_toast(toast, ToastBody::failed(title).detail(e.to_string()), cx);
                }
            })
            .ok();
        });
        // The button owns the fetch; dropping it stops the copy.
        let task = std::cell::Cell::new(Some(task));
        let cancel = move |_: &mut Window, _: &mut App| drop(task.take());
        self.resolve_toast(toast, fetching().action("Cancel", cancel), cx);
    }

    /// Open the preview panel and show the current entry.
    pub(crate) fn open_preview(&mut self, cx: &mut Context<Self>) {
        self.show_preview(true, cx);
    }
}
