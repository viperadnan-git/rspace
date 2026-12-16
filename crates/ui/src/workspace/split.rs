//! Splitting the workspace into two side-by-side [`PaneGroup`]s (source left,
//! dest right) — each a full browser with its own tabs. The surface sync compares
//! and reconciles. Capped at two groups; the divider sets the split ratio, and
//! clicking a group makes it the focused one.

use super::*;

impl Workspace {
    /// Split into two groups (cloning the focused tab's location into the new
    /// right group), or merge back to one (the other group's tabs append to the
    /// survivor — nothing is lost).
    pub(crate) fn toggle_split(&mut self, _: &ToggleSplit, window: &mut Window, cx: &mut Context<Self>) {
        let (g, ix) = if self.groups.len() > 1 {
            // Always collapse into the left group, appending the right group's tabs
            // after it (order preserved); keep the focused tab active.
            let focused_id = self.active().id;
            let mut right = self.groups.remove(1).tabs;
            self.groups[0].tabs.append(&mut right);
            let ix = self.groups[0].tabs.iter().position(|t| t.id == focused_id).unwrap_or(0);
            self.clear_compare(cx);
            (0, ix)
        } else {
            let new_tab = self.clone_focused_tab(window, cx);
            self.groups.push(PaneGroup::new(new_tab));
            (self.groups.len() - 1, 0)
        };
        self.activate_tab(g, ix, window, cx);
    }

    /// A fresh tab showing the same location as the focused one.
    fn clone_focused_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let (remote, path) = (self.open_remote(cx), self.open_path(cx));
        let tab = self.fresh_tab(window, cx);
        if let Some(remote) = remote {
            tab.pane.update(cx, |pane, cx| {
                pane.open_remote = Some(remote.clone());
                pane.path = path.clone();
                pane.history = vec![Location { remote: remote.clone(), path: path.clone(), selected: None }];
                pane.explorer.update(cx, |e, cx| e.show(Some(remote), path, None, cx));
            });
        }
        tab
    }

    /// Swap the two groups left↔right (source becomes destination). Invalidates
    /// the compare, since the direction reversed.
    pub(crate) fn swap_panes(&mut self, cx: &mut Context<Self>) {
        if self.groups.len() < 2 {
            return;
        }
        self.groups.swap(0, 1);
        self.active_group = 1 - self.active_group;
        self.clear_compare(cx);
        self.focused_group_changed(cx);
    }

    pub(crate) fn has_compare(&self) -> bool {
        matches!(self.sync.compare, Compare::Done { .. })
    }

    /// Make group `g` the focused one (keyboard + preview target). Only sets the
    /// flag — gpui focus follows the clicked element on its own.
    pub(crate) fn focus_group(&mut self, g: usize, cx: &mut Context<Self>) {
        if g != self.active_group && g < self.groups.len() {
            self.active_group = g;
            self.focused_group_changed(cx);
        }
    }

    pub(crate) fn action_toggle_sync(&mut self, _: &ToggleSync, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_sync_popover(cx);
    }

    /// Open (or close) the sync popover anchored to the status bar. Its anchor
    /// exists only while split, so unsplit it explains itself instead.
    pub(crate) fn toggle_sync_popover(&mut self, cx: &mut Context<Self>) {
        if !self.is_split() {
            self.toast(ToastBody::notice("Split the view to compare two folders"), cx);
            return;
        }
        self.menu = if self.sync_popover_open() { None } else { Some(ActiveMenu::SyncPopover) };
        cx.notify();
    }

    pub(crate) fn is_split(&self) -> bool {
        self.groups.len() > 1
    }

    /// Too little width per pane for the full chrome: the smallest window, or a
    /// split in an ordinary one.
    pub(crate) fn pane_is_narrow(&self, window: &Window) -> bool {
        let density = Density::of(window);
        density == Density::Min || (self.is_split() && density <= Density::Default)
    }

    /// Width of the panes column (between the sidebar and the preview dock).
    pub(crate) fn center_width(&self, window: &Window, cx: &App) -> Pixels {
        let dock = if self.dock.open { self.dock.size } else { px(0.0) };
        window.viewport_size().width - self.sidebar_shown_width(window, cx) - dock
    }

    /// The sidebar shows as an icon rail; its chosen width returns with the room.
    pub(crate) fn sidebar_rail(&self, window: &Window) -> bool {
        Density::of(window) <= Density::Compact || self.pane_is_narrow(window)
    }

    /// The sidebar's width on screen (the rail's, or the user's chosen width).
    pub(crate) fn sidebar_shown_width(&self, window: &Window, cx: &App) -> Pixels {
        if self.sidebar_rail(window) { px(SIDEBAR_RAIL_W) } else { self.sidebar.read(cx).width() }
    }

    pub(crate) fn comparing(&self) -> bool {
        matches!(self.sync.compare, Compare::Running { .. })
    }

    /// `(left, right)` endpoint labels (`remote:path`) when split, for the Sync panel.
    pub(crate) fn sync_endpoints(&self, cx: &App) -> Option<(String, String)> {
        if self.groups.len() < 2 {
            return None;
        }
        let label = |p: &Entity<Pane>| {
            let p = p.read(cx);
            match &p.open_remote {
                Some(r) => format!("{r}:{}", p.path),
                None => "—".to_string(),
            }
        };
        Some((label(&self.groups[0].active_tab().pane), label(&self.groups[1].active_tab().pane)))
    }

    /// The two endpoints (`src_remote`, `src_path`, `dst_remote`, `dst_path`) for a
    /// compare or sync — left is source, right is destination. `None` (with a toast
    /// naming `action`) when the view isn't split or a pane has no folder open.
    fn pane_endpoints(&mut self, action: &str, cx: &mut Context<Self>) -> Option<((String, String), (String, String))> {
        if self.groups.len() < 2 {
            return None;
        }
        let (lr, lp) = {
            let p = self.groups[0].active_tab().pane.read(cx);
            (p.open_remote.clone(), p.path.clone())
        };
        let (rr, rp) = {
            let p = self.groups[1].active_tab().pane.read(cx);
            (p.open_remote.clone(), p.path.clone())
        };
        match (lr, rr) {
            (Some(lr), Some(rr)) => Some(((lr, lp), (rr, rp))),
            _ => {
                self.toast(ToastBody::notice(format!("Open a folder in both panes to {action}")), cx);
                None
            }
        }
    }

    /// `(differ, src_only, dst_only, matched)` from the last compare.
    pub(crate) fn compare_counts(&self) -> Option<DiffCounts> {
        match self.sync.compare {
            Compare::Done { counts, .. } => Some(counts),
            _ => None,
        }
    }

    /// The last compare's counts, if they still say what a one-way sync from
    /// `src` to `dst` would do.
    fn fresh_counts(&self, src: &str, dst: &str, cx: &App) -> Option<DiffCounts> {
        let unchanged = self.sync.compared_at.is_some() && self.sync.compared_at == self.jobs.read(cx).settled_writes();
        match &self.sync.compare {
            Compare::Done { folders: (a, b), counts, .. } if unchanged && a == src && b == dst => Some(*counts),
            _ => None,
        }
    }

    /// Compare the two split panes (left = source, right = destination) with
    /// rclone's own logic for the chosen mode, then overlay the result onto both
    /// file lists.
    pub(crate) fn run_compare(&mut self, cx: &mut Context<Self>) {
        let Some(((lr, lp), (rr, rp))) = self.pane_endpoints("compare", cx) else {
            return;
        };
        let Some(pair) = self.shown_pair() else { return };
        let left_ex = self.groups[0].active_tab().pane.read(cx).explorer.clone();
        let right_ex = self.groups[1].active_tab().pane.read(cx).explorer.clone();
        let (src_fs, dst_fs) = (format!("{lr}:{lp}"), format!("{rr}:{rp}"));
        let folders = (src_fs.clone(), dst_fs.clone());
        let (service, mode) = (self.app.service.clone(), self.sync.mode);
        let task = cx.spawn(async move |this, cx| {
            let res = service.compare(mode, src_fs, dst_fs).await;
            this.update(cx, |this, cx| {
                this.sync.compare = match res {
                    Ok(entries) => {
                        left_ex.update(cx, |e, cx| e.set_diff(&entries, &lp, cx));
                        right_ex.update(cx, |e, cx| e.set_diff(&entries, &rp, cx));
                        Compare::Done { pair, folders, counts: diff_counts(&entries) }
                    }
                    Err(e) => {
                        this.toast(ToastBody::failed("Couldn\u{2019}t compare the folders").detail(e.to_string()), cx);
                        Compare::Idle
                    }
                };
                cx.notify();
            })
            .ok();
        });
        // Replacing a running compare drops (cancels) it.
        self.sync.compared_at = self.jobs.read(cx).settled_writes();
        self.sync.compare = Compare::Running { pair, _task: task };
        cx.notify();
    }

    pub(crate) fn sync_mode(&self) -> SyncMode {
        self.sync.mode
    }

    pub(crate) fn bisync_resync(&self) -> bool {
        self.sync.bisync_resync
    }

    pub(crate) fn set_sync_mode(&mut self, mode: SyncMode, cx: &mut Context<Self>) {
        // Bisync compares by check, one-way modes by dry-run sync: a result from
        // the other engine no longer describes this mode.
        if (mode == SyncMode::Bisync) != (self.sync.mode == SyncMode::Bisync) {
            self.clear_compare(cx);
        }
        self.sync.mode = mode;
        cx.notify();
    }

    pub(crate) fn toggle_resync(&mut self, cx: &mut Context<Self>) {
        self.sync.bisync_resync = !self.sync.bisync_resync;
        cx.notify();
    }

    /// Run the chosen sync between the two panes (left = source, right = dest).
    /// Destructive modes confirm first; the compare result is the preview.
    pub(crate) fn start_sync(&mut self, cx: &mut Context<Self>) {
        let (mode, resync) = (self.sync.mode, self.sync.bisync_resync);
        let Some((src, dst)) = self.pane_endpoints("sync", cx) else {
            return;
        };
        let accept = {
            let (src, dst) = (src.clone(), dst.clone());
            move |this: &mut Self, cx: &mut Context<Self>| this.spawn_sync(mode, src, dst, resync, cx)
        };
        match mode {
            SyncMode::Copy => accept(self, cx),
            SyncMode::Bisync => {
                let modal = self.bisync_modal(&src, &dst, resync, cx);
                self.show_confirm(modal, accept, cx);
            }
            SyncMode::Mirror => {
                let counts = self.fresh_counts(&format!("{}:{}", src.0, src.1), &format!("{}:{}", dst.0, dst.1), cx);
                let modal = self.sync_modal(&src, &dst, counts, cx);
                if counts.is_none() {
                    modal.update(cx, |m, _| m.set_aside("Compare first"));
                }
                let compare = |this: &mut Self, cx: &mut Context<Self>| {
                    this.menu = Some(ActiveMenu::SyncPopover);
                    this.run_compare(cx);
                };
                self.show_confirm_or(modal, accept, compare, cx);
            }
        }
    }

    /// Confirms making `dst` match `src`. `counts` (from a compare) says exactly
    /// what changes; without it the dialog warns in general terms.
    pub(crate) fn sync_modal(
        &self,
        src: &(String, String),
        dst: &(String, String),
        counts: Option<DiffCounts>,
        cx: &mut Context<Self>,
    ) -> Entity<ConfirmModal> {
        let deletes = counts.map(|(_, _, dst_only, _)| dst_only);
        let message = match counts {
            Some(_) => "Makes the second folder match the first.",
            None => {
                "Makes the second folder match the first. Anything that\u{2019}s only in the second folder is deleted."
            }
        };
        let label = match deletes {
            Some(n) if n > 0 => format!("Sync and delete {}", plural(n as u64, "file")),
            _ => "Sync".to_string(),
        };
        let safe = deletes == Some(0);
        let mut rows = self.folder_rows(src, dst, false);
        if let Some((differ, src_only, dst_only, _)) = counts {
            rows.push(WellRow::Counts { copy: src_only, replace: differ, delete: dst_only });
        }
        let remote = dst.0.clone();
        let typed = counts.is_none() && dst.1.is_empty();
        cx.new(|cx| {
            let modal = ConfirmModal::new(format!("Sync to {remote}?"), message, label, !safe, cx)
                .badge("icons/alert.svg", if safe { WARNING } else { DANGER })
                .well(rows);
            // A whole remote could lose everything, and nothing says how much.
            if typed { modal.require_text(remote, "", cx) } else { modal }
        })
    }

    fn bisync_modal(
        &self,
        src: &(String, String),
        dst: &(String, String),
        resync: bool,
        cx: &mut Context<Self>,
    ) -> Entity<ConfirmModal> {
        let (title, message, label, color) = if resync {
            (
                "Resync these folders?",
                "Starts Bisync over: each side gets the files it\u{2019}s missing, and nothing is deleted. \
                 Where a file differs, the first folder\u{2019}s version is kept.",
                "Resync",
                ACCENT_TEXT,
            )
        } else {
            (
                "Bisync these folders?",
                "Copies changes both ways. A file deleted on one side is deleted on the other.",
                "Bisync",
                WARNING,
            )
        };
        let rows = self.folder_rows(src, dst, true);
        cx.new(|cx| ConfirmModal::new(title, message, label, false, cx).badge("icons/swap.svg", color).well(rows))
    }

    /// The two folders of a sync, each saying whether it changes.
    fn folder_rows(&self, src: &(String, String), dst: &(String, String), both: bool) -> Vec<WellRow> {
        let place = |(remote, path): &(String, String), changes: bool| {
            let meta = if changes { "Changes" } else { "Stays as it is" };
            self.remote_row(remote, path, meta)
        };
        vec![place(src, both), WellRow::Arrow { both }, place(dst, true)]
    }

    /// Drop the compare (cancelling one in flight) and its row markers, from
    /// every tab: a pane may have switched away from the compared tab.
    pub(crate) fn clear_compare(&mut self, cx: &mut Context<Self>) {
        self.sync.compare = Compare::Idle;
        for tab in self.groups.iter().flat_map(|g| &g.tabs) {
            let explorer = tab.pane.read(cx).explorer.clone();
            explorer.update(cx, |e, cx| e.clear_diff(cx));
        }
        cx.notify();
    }

    /// Ids of the tabs shown (left, right) while split.
    fn shown_pair(&self) -> Option<(usize, usize)> {
        self.is_split().then(|| (self.groups[0].active_tab().id, self.groups[1].active_tab().id))
    }

    /// A compare belongs to the two tabs it compared; showing any other tab in
    /// either pane cancels it. Called on every tab/group change.
    pub(crate) fn drop_stale_compare(&mut self, cx: &mut Context<Self>) {
        let pair = match self.sync.compare {
            Compare::Idle => return,
            Compare::Running { pair, .. } | Compare::Done { pair, .. } => pair,
        };
        if Some(pair) != self.shown_pair() {
            self.clear_compare(cx);
        }
    }

    pub(crate) fn set_split_ratio(&mut self, ratio: f32, cx: &mut Context<Self>) {
        if (self.split_ratio - ratio).abs() > f32::EPSILON {
            self.split_ratio = ratio;
            cx.notify();
        }
    }

    /// Translate a divider drag (window x) into a split ratio, accounting for the
    /// sidebar and any open dock so the divider tracks the cursor.
    pub(crate) fn resize_split(&mut self, x: f32, window: &Window, cx: &mut Context<Self>) {
        let sidebar = f32::from(self.sidebar_shown_width(window, cx));
        let avail = f32::from(self.center_width(window, cx)).max(1.0);
        let ratio = ((x - sidebar) / avail).clamp(SPLIT_MIN, SPLIT_MAX);
        self.set_split_ratio(ratio, cx);
    }

    /// One group's column: its tab strip above its active tab's body, made focusable
    /// by a click anywhere within it.
    pub(crate) fn render_group_column(&self, g: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .capture_any_mouse_down(cx.listener(move |this, _: &MouseDownEvent, _, cx| this.focus_group(g, cx)))
            .child(self.render_tab_strip(g, window, cx))
            .child(self.render_pane_column(&self.groups[g].active_tab().pane, g == self.active_group, window, cx))
            .when(cx.has_active_drag(), |el| el.children(self.pane_drop_zones(g, cx)))
            .into_any_element()
    }

    /// Drop zones over group `g`'s body, laid over it only while dragging. They
    /// take tabs and remotes; other drags pass through to the pane below. A
    /// remote opens here; a tab from the other group moves here; unsplit, a tab
    /// dropped on the right half splits off into a new group (Zed/VS Code).
    fn pane_drop_zones(&self, g: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let zone = |id: &'static str| div().id((id, g)).absolute().top(px(PANE_HEADER_H)).bottom_0().right_0();
        let own: Vec<usize> = self.groups[g].tabs.iter().map(|t| t.id).collect();
        let split = self.is_split();
        let splittable = !split && own.len() > 1;
        let body = zone("pane-drop")
            .left_0()
            .drag_over::<DraggedRemote>(|s, _, _, _| s.bg(rgba(ACCENT_SOFT)))
            .on_drop(cx.listener(move |this, d: &DraggedRemote, window, cx| {
                this.open_remote_in_group(g, d.name.clone(), window, cx)
            }))
            .when(split, |el| {
                let own2 = own.clone();
                el.drag_over::<DraggedTab>(
                    move |s, d: &DraggedTab, _, _| {
                        if own2.contains(&d.id) { s } else { s.bg(rgba(ACCENT_SOFT)) }
                    },
                )
                .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                    if !own.contains(&d.id) {
                        this.drop_tab_in_group(d.id, g, window, cx);
                    }
                }))
            });
        let mut zones = vec![body.into_any_element()];
        // Unsplit, every tab is this group's; one must stay behind.
        if splittable {
            zones.push(
                zone("pane-split-drop")
                    .w(relative(0.5))
                    .drag_over::<DraggedTab>(|s, _, _, _| {
                        s.bg(rgba(ACCENT_SOFT)).border_l_2().border_color(rgb(ACCENT_TEXT))
                    })
                    .on_drop(cx.listener(|this, d: &DraggedTab, window, cx| this.split_off_tab(d.id, window, cx)))
                    .into_any_element(),
            );
        }
        zones
    }

    /// One pane's body: the welcome screen when it has no remote open, else the
    /// pane entity, which renders its own action bar + explorer. Only the
    /// active group's Home takes the keyboard.
    pub(crate) fn render_pane_column(
        &self,
        pane: &Entity<Pane>,
        active: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if pane.read(cx).open_remote.is_none() {
            return self.render_welcome(active, window, cx).into_any_element();
        }
        pane.clone().into_any_element()
    }

    /// A 1px line with a wider invisible grab zone overlapping both panes (Zed-style).
    pub(crate) fn pane_divider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div().relative().w(px(1.0)).h_full().flex_shrink_0().bg(rgb(BORDER)).child(
            div()
                .id("pane-split-resize")
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(-3.0))
                .w(px(7.0))
                .cursor_col_resize()
                .occlude()
                .on_drag(DragResize(ResizeTarget::PaneSplit), move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| DragResize(ResizeTarget::PaneSplit))
                })
                .on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                    if e.click_count() >= 2 {
                        this.set_split_ratio(0.5, cx);
                    }
                })),
        )
    }
}

fn diff_counts(entries: &[DiffEntry]) -> DiffCounts {
    let (mut differ, mut src, mut dst, mut matched) = (0, 0, 0, 0);
    for e in entries {
        match e.state {
            DiffState::Differ => differ += 1,
            DiffState::SrcOnly => src += 1,
            DiffState::DstOnly => dst += 1,
            DiffState::Match => matched += 1,
            DiffState::Error => {}
        }
    }
    (differ, src, dst, matched)
}
