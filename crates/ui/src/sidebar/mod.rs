//! The remotes sidebar as a focusable child view (Zed `Pane`-style). Owns the
//! cursor, scroll, and focus, and renders the remote list; the remotes model
//! and its operations stay on the [`Workspace`], reached through [`SidebarEvent`].

use gpui::{EventEmitter, WeakEntity};

use super::*;

mod view;

/// Signals to the owning [`Workspace`] (handled after the sidebar update).
pub(crate) enum SidebarEvent {
    /// Open the remote at this index into the ordered list.
    Open(usize),
    /// Right-click a remote: open its menu at the cursor.
    Menu(String, Point<Pixels>),
    /// Right-click a row under Mounted: open the mount's menu.
    MountMenu(String, Point<Pixels>),
    /// The "+" header button: start the add-remote flow.
    Add,
    /// A remote was dropped between rows: pin it there, or unpin it.
    Place { name: String, slot: RemoteSlot },
    /// Entries or OS files dropped on a remote — into its root.
    Drop(FolderDrop),
}

/// Where a remote dragged within the sidebar lands.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RemoteSlot {
    Unpin,
    PinBefore(String),
    PinLast,
}

impl RemoteSlot {
    /// Whether dropping `d` here changes anything: unpinning needs a pin, and a
    /// pin can't go before itself.
    pub(crate) fn takes(&self, d: &DraggedRemote) -> bool {
        match self {
            Self::Unpin => d.pinned,
            Self::PinBefore(before) => *before != d.name,
            Self::PinLast => true,
        }
    }
}

pub(crate) struct Sidebar {
    workspace: WeakEntity<Workspace>,
    focus: FocusHandle,
    /// Cursor row into the ordered remote list (drives the highlight).
    remote_sel: usize,
    remote_scroll: ScrollHandle,
    /// Pane width (resizable; persisted by the workspace).
    width: Pixels,
    /// Spring-loaded remotes: a drag dwelling on a row opens it.
    spring: SpringLoad<usize>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Sidebar {
    pub(crate) fn new(workspace: WeakEntity<Workspace>, width: Pixels, cx: &mut Context<Self>) -> Self {
        Self {
            workspace,
            focus: cx.focus_handle(),
            remote_sel: 0,
            remote_scroll: ScrollHandle::new(),
            width,
            spring: SpringLoad::new(),
        }
    }

    /// A drag dwelling on remote row `ix`: after a 1s dwell, open it (so the user
    /// can drop into it). Emits `Open` — handled after this update, so opening the
    /// remote (which calls back into the sidebar) can't re-enter it.
    pub(crate) fn spring_hover(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(generation) = self.spring.arm(ix) else { return };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(SPRING_LOAD_MS)).await;
            this.update(cx, |this, cx| {
                if this.spring.live(generation, &ix) && cx.has_active_drag() {
                    cx.emit(SidebarEvent::Open(ix));
                }
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn spring_clear(&mut self) {
        self.spring.clear();
    }

    pub(crate) fn width(&self) -> Pixels {
        self.width
    }

    pub(crate) fn set_width(&mut self, width: Pixels, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            cx.notify();
        }
    }

    pub(crate) fn reset_width(&mut self, cx: &mut Context<Self>) {
        self.set_width(px(SIDEBAR_W), cx);
    }

    /// The remote list in display order (pinned first), read from the workspace.
    fn ordered(&self, cx: &App) -> Vec<RemoteInfo> {
        self.workspace.upgrade().map(|ws| ws.read(cx).ordered_remotes()).unwrap_or_default()
    }

    /// Move the highlight onto `name` (no-op if it isn't listed). The caller
    /// passes the current ordered list so this never re-reads the workspace
    /// while the workspace is mid-update.
    pub(crate) fn select_by_name(&mut self, name: Option<&str>, ordered: &[RemoteInfo]) {
        if let Some(name) = name
            && let Some(ix) = ordered.iter().position(|r| r.name == name)
        {
            self.remote_sel = ix;
        }
    }

    pub(crate) fn selected_name(&self, ordered: &[RemoteInfo]) -> Option<String> {
        ordered.get(self.remote_sel).map(|r| r.name.clone())
    }

    fn scroll_to_cursor(&self) {
        // Child `ix` of the list is remote `ix` (a section heading rides inside
        // the row it precedes), so the indices line up.
        self.remote_scroll.scroll_to_item(self.remote_sel);
    }

    pub(crate) fn select_next(&mut self, _: &SelectNext, _window: &mut Window, cx: &mut Context<Self>) {
        let len = self.ordered(cx).len();
        if len > 0 && self.remote_sel + 1 < len {
            self.remote_sel += 1;
            self.scroll_to_cursor();
            cx.notify();
        }
    }

    pub(crate) fn select_prev(&mut self, _: &SelectPrev, _window: &mut Window, cx: &mut Context<Self>) {
        self.remote_sel = self.remote_sel.saturating_sub(1);
        self.scroll_to_cursor();
        cx.notify();
    }

    pub(crate) fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_explorer(window, cx);
        cx.emit(SidebarEvent::Open(self.remote_sel));
    }

    /// Hand keyboard focus to the explorer pane (used when opening a remote).
    fn focus_explorer(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() {
            let handle = ws.read(cx).explorer().focus_handle(cx);
            handle.focus(window, cx);
        }
    }
}
