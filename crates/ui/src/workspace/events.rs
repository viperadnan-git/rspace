//! What the explorer and sidebar ask of the workspace.

use super::*;

impl Workspace {
    /// Bridge explorer signals to navigation, preview, menus, and file ops —
    /// handled after the explorer's own update completes, so calling back into
    /// the explorer here never re-enters its borrow.
    pub(crate) fn on_explorer_event(
        &mut self,
        explorer: Entity<Explorer>,
        event: &ExplorerEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ExplorerEvent::OpenDir(path) => {
                // A spring-loaded row can open in the unfocused pane of a split.
                self.focus_group_of(&explorer, cx);
                let remote = self.open_remote(cx).unwrap_or_default();
                self.navigate(remote, path.clone(), None, cx);
            }
            ExplorerEvent::OpenFile => self.open_preview(cx),
            ExplorerEvent::Context(entry, pos) => {
                let spec = self.entry_menu_spec(entry.clone(), cx);
                self.open_menu(spec, *pos, cx);
            }
            ExplorerEvent::Background(pos) => {
                let spec = self.bg_menu_spec(cx);
                self.open_menu(spec, *pos, cx);
            }
            ExplorerEvent::Drop(drop) => self.drop_on(drop, cx),
            ExplorerEvent::SortChanged(field, order) => {
                let (field, order) = (*field, *order);
                self.store.update(|s| {
                    s.sort_field = field;
                    s.sort_order = order;
                });
            }
        }
    }

    /// Bridge sidebar signals to the remotes model and navigation.
    pub(crate) fn on_sidebar_event(&mut self, _: Entity<Sidebar>, event: &SidebarEvent, cx: &mut Context<Self>) {
        match event {
            SidebarEvent::Open(ix) => self.load_remote(*ix, cx),
            SidebarEvent::Menu(name, pos) => {
                let spec = self.remote_menu_spec(name.clone());
                self.open_menu(spec, *pos, cx);
            }
            SidebarEvent::MountMenu(name, pos) => {
                let spec = self.mount_menu_spec(name.clone());
                self.open_menu(spec, *pos, cx);
            }
            SidebarEvent::Add => self.begin_add_remote(cx),
            SidebarEvent::Place { name, slot } => self.place_remote(name, slot, cx),
            SidebarEvent::Drop(drop) => self.drop_on(drop, cx),
        }
    }
}
