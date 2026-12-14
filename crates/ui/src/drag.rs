//! gpui drag payloads and resize targets — the values handed to `.on_drag()` for
//! pane/column resizing, tab reordering, file-list drags, and the marquee. Most
//! carry no state and render nothing; [`DragLabel`] paints the drag preview.

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ResizeTarget {
    Sidebar,
    Dock,
    /// The bottom Tasks dock's top edge (adjusts its height).
    Tasks,
    /// The divider between the two panes of a split (adjusts the split ratio).
    PaneSplit,
}

#[derive(Clone)]
pub(crate) struct DragResize(pub(crate) ResizeTarget);

impl Render for DragResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Column {
    Date,
    Size,
}

/// `owner` is the explorer that started the drag: gpui fires `on_drag_move` on
/// every mounted explorer, so each ignores events whose owner isn't itself.
#[derive(Clone)]
pub(crate) struct DragColumn {
    pub(crate) col: Column,
    pub(crate) owner: gpui::EntityId,
}

impl Render for DragColumn {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// Rubber-band selection in the file list. The band's anchor and live selection
/// live on the [`Explorer`]; `owner` scopes the drag to the explorer that started
/// it (gpui fires `on_drag_move` on every mounted explorer).
#[derive(Clone)]
pub(crate) struct DragMarquee {
    pub(crate) owner: gpui::EntityId,
}

impl Render for DragMarquee {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// A sidebar remote: reorders or (un)pins in the sidebar, opens on a pane or tab strip.
pub(crate) struct DraggedRemote {
    pub(crate) name: String,
    pub(crate) pinned: bool,
}

/// A tab being dragged to reorder it within the strip.
#[derive(Clone)]
pub(crate) struct DraggedTab {
    pub(crate) id: usize,
    pub(crate) title: SharedString,
}

/// One entry inside a [`DraggedEntry`].
#[derive(Clone)]
pub(crate) struct DragItem {
    pub(crate) path: String,
    pub(crate) name: String,
    pub(crate) is_dir: bool,
}

/// A drag from the file list — self-contained so a drop is correct anywhere,
/// regardless of the active tab. `remote` and `items` are snapshotted at drag
/// start: `items` is the whole selection (or the single dragged row), each with
/// its full path.
#[derive(Clone)]
pub(crate) struct DraggedEntry {
    pub(crate) remote: String,
    pub(crate) items: Vec<DragItem>,
}

/// Moving `src:path` into `dst:dir` leaves it put: its own folder, or a folder
/// into itself or its subtree. Drops and pastes skip these.
pub(crate) fn stays_put(src: &str, path: &str, is_dir: bool, dst: &str, dir: &str) -> bool {
    src == dst
        && (rspace_rclone_rc::parent_of(path) == dir || is_dir && (dir == path || dir.starts_with(&format!("{path}/"))))
}

impl DraggedEntry {
    pub(crate) fn stays(&self, item: &DragItem, remote: &str, dir: &str) -> bool {
        stays_put(&self.remote, &item.path, item.is_dir, remote, dir)
    }

    /// Whether a drop into `remote:dir` would do anything.
    pub(crate) fn lands(&self, remote: &str, dir: &str) -> bool {
        self.items.iter().any(|i| !self.stays(i, remote, dir))
    }
}

/// What a folder target received: file-list entries, or files from the OS.
#[derive(Clone)]
pub(crate) enum Dropped {
    Entries(DraggedEntry),
    Files(Vec<std::path::PathBuf>),
}

/// A drop onto a folder: what, where, and the modifiers held.
#[derive(Clone)]
pub(crate) struct FolderDrop {
    pub(crate) dropped: Dropped,
    pub(crate) remote: String,
    pub(crate) dir: String,
    pub(crate) mods: Modifiers,
}

/// Folder targets (rows, list, crumbs, remotes, tabs) take both file-list
/// entries and OS files the same way.
pub(crate) trait FolderTarget: InteractiveElement + Sized {
    /// Accept drops into `remote:dir`, tinting `tint` while one hovers. Entries
    /// that would stay put neither tint nor drop (the drop is still consumed, so
    /// it can't fall through to the list behind).
    fn folder_drop(
        self,
        remote: String,
        dir: String,
        tint: u32,
        on_drop: impl Fn(&FolderDrop, &mut Window, &mut App) + 'static,
    ) -> Self {
        let on_drop = std::rc::Rc::new(on_drop);
        let on_files = on_drop.clone();
        let (r, d) = (remote.clone(), dir.clone());
        let (fr, fd) = (remote.clone(), dir.clone());
        self.drag_over::<DraggedEntry>(
            move |s, e: &DraggedEntry, _, _| if e.lands(&r, &d) { s.bg(rgba(tint)) } else { s },
        )
        .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| s.bg(rgba(tint)))
        .on_drop(move |e: &DraggedEntry, window, cx| {
            if e.lands(&remote, &dir) {
                let drop = FolderDrop {
                    dropped: Dropped::Entries(e.clone()),
                    remote: remote.clone(),
                    dir: dir.clone(),
                    mods: window.modifiers(),
                };
                on_drop(&drop, window, cx);
            }
        })
        .on_drop(move |p: &gpui::ExternalPaths, window, cx| {
            let drop = FolderDrop {
                dropped: Dropped::Files(p.paths().to_vec()),
                remote: fr.clone(),
                dir: fd.clone(),
                mods: Modifiers::default(),
            };
            on_files(&drop, window, cx);
        })
    }

    /// On every move of an entry or OS-file drag: whether it hovers this element
    /// and would land in `remote:dir` — the input for spring-loading.
    fn on_folder_hover(self, remote: String, dir: String, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        let f = std::rc::Rc::new(f);
        let g = f.clone();
        self.on_drag_move::<DraggedEntry>(move |e, window, cx| {
            let over = e.bounds.contains(&e.event.position) && e.drag(cx).lands(&remote, &dir);
            f(&over, window, cx)
        })
        .on_drag_move::<gpui::ExternalPaths>(move |e, window, cx| g(&e.bounds.contains(&e.event.position), window, cx))
    }
}

impl<E: InteractiveElement> FolderTarget for E {}

pub(crate) struct DragLabel {
    pub(crate) text: SharedString,
    /// Cursor position within the grabbed element at drag start. gpui paints the
    /// drag preview at `cursor - offset`, so shifting the label back by `offset`
    /// re-anchors it to the cursor regardless of where a wide row was grabbed.
    pub(crate) offset: Point<Pixels>,
}

impl DragLabel {
    pub(crate) fn new(text: impl Into<SharedString>, offset: Point<Pixels>) -> Self {
        Self { text: text.into(), offset }
    }
}

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.offset.x + px(12.0)).pt(self.offset.y + px(8.0)).child(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(ELEVATED))
                .shadow_lg()
                .text_xs()
                .text_color(rgb(FG))
                .child(self.text.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::stays_put;
    use crate::DraggedRemote;
    use crate::sidebar::RemoteSlot;

    #[test]
    fn drops_that_leave_items_put_are_skipped() {
        assert!(stays_put("r", "a/f.txt", false, "r", "a"), "own folder");
        assert!(stays_put("r", "a", true, "r", "a"), "folder onto itself");
        assert!(stays_put("r", "a", true, "r", "a/b"), "folder into its subtree");
        assert!(!stays_put("r", "a", true, "r", "ab"), "sibling sharing a prefix");
        assert!(!stays_put("r", "a/f.txt", false, "r", ""), "up to the root");
        assert!(!stays_put("r", "a/f.txt", false, "s", "a"), "other remote");
    }

    #[test]
    fn remote_slots_take_only_changing_drops() {
        let pinned = DraggedRemote { name: "x".into(), pinned: true };
        let other = DraggedRemote { name: "y".into(), pinned: false };
        assert!(RemoteSlot::Unpin.takes(&pinned));
        assert!(!RemoteSlot::Unpin.takes(&other));
        assert!(!RemoteSlot::PinBefore("x".into()).takes(&pinned));
        assert!(RemoteSlot::PinBefore("x".into()).takes(&other));
        assert!(RemoteSlot::PinLast.takes(&other));
    }
}
