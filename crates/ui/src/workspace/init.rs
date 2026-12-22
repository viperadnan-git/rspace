//! Builds the workspace: its views, fields, and the subscriptions between them.

use super::*;

impl Workspace {
    pub(crate) fn new(
        app: AppState,
        rclone_bin: String,
        version: String,
        store: SettingsStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let AppState { service, db, paths } = app;
        let focus = cx.focus_handle();
        let ui = db.load_ui();
        let pinned = db.load_pinned();
        let recent_folders = db.recent_folders(RECENT_FOLDERS_FETCH);
        let mount_configs = db
            .load_mount_configs()
            .into_iter()
            .filter_map(|(name, json)| serde_json::from_str(&json).ok().map(|c| (name, c)))
            .collect();
        let mount_at_startup = db.load_mount_at_startup().into_iter().collect();
        let sidebar_width = clamped_width(ui.sidebar_width, SIDEBAR_W, SIDEBAR_MIN, SIDEBAR_MAX);
        let preview_width = clamped_width(ui.preview_width, PREVIEW_W, PREVIEW_MIN, PREVIEW_MAX);
        let col_date_width = clamped_width(ui.col_date_width, COL_DATE, COL_MIN, COL_MAX);
        let col_size_width = clamped_width(ui.col_size_width, COL_SIZE, COL_MIN, COL_MAX);
        let jobs = cx.new(|_| Jobs::new(service.clone()));
        jobs.update(cx, |jobs, cx| jobs.start_polling(cx));
        let refresh_field = cx.new(|cx| NumberField::new(store.get().refresh_secs, 1, 120, 1, "sec", cx));
        cx.subscribe(&refresh_field, |this, _, ev, cx| {
            let NumberFieldEvent::Changed(secs) = ev;
            this.set_refresh(*secs, cx);
        })
        .detach();
        let font_px = store.get().ui_font_size.round() as u64;
        let ui_font_field = cx.new(|cx| NumberField::new(font_px, UI_FONT_MIN as u64, UI_FONT_MAX as u64, 1, "px", cx));
        cx.subscribe(&ui_font_field, |this, _, ev, cx| {
            let NumberFieldEvent::Changed(px) = ev;
            this.store.update(|s| s.ui_font_size = (*px as f32).clamp(UI_FONT_MIN, UI_FONT_MAX));
            cx.notify();
        })
        .detach();
        let custom_mib = panels::custom_mib(store.get().bwlimit.as_deref()).unwrap_or(5);
        let bwlimit_field = cx.new(|cx| panels::custom_limit_field(custom_mib, cx));
        cx.subscribe(&bwlimit_field, |this, _, ev, cx| {
            let NumberFieldEvent::Changed(mib) = ev;
            this.settings.bwlimit_custom = true;
            this.set_bwlimit(Some(panels::custom_rate(*mib)), cx);
        })
        .detach();
        let (mount_size_field, mount_age_field) = panels::mount_limit_fields(&store.get().mount_defaults, cx);
        let toasts = cx.new(|cx| Toasts::new(window, cx));
        let weak = cx.entity().downgrade();
        let settings = store.get();
        let sidebar = cx.new(|cx| Sidebar::new(weak.clone(), sidebar_width, cx));
        let home_focus = cx.focus_handle();
        if recent_folders.is_empty() {
            sidebar.focus_handle(cx).focus(window, cx);
        } else {
            home_focus.focus(window, cx);
        }
        let sidebar_sub = cx.subscribe(&sidebar, Self::on_sidebar_event);
        let tab = Self::build_tab(0, &weak, &service, settings, (col_date_width, col_size_width), window, cx);
        let (first_explorer, first_action_bar) = {
            let pane = tab.pane.read(cx);
            (pane.explorer.clone(), pane.action_bar.clone())
        };
        // The first tab is active: only it polls its folder.
        first_explorer.update(cx, |e, cx| e.set_active(true, cx));
        // One shared preview, bound to the active pane's explorer (re-targeted on
        // tab switch / split focus change). The dock owns its width and visibility.
        let preview = cx.new(|cx| PreviewPane::new(weak.clone(), first_explorer.clone(), service.clone(), cx));
        let tasks = cx.new(|cx| TasksPane::new(weak.clone(), jobs.clone(), cx));
        let sync_pane = cx.new(|cx| SyncPane::new(weak.clone(), cx));
        let daemon = cx.new(|cx| DaemonStatus::new(weak.clone(), service.clone(), window, cx));
        // The status bar and its open popover show the daemon's health.
        cx.observe(&daemon, |this, _, cx| {
            this.refresh_rc_menu(cx);
            cx.notify();
        })
        .detach();
        // Closing the (only) window quits, so it gets the same running-jobs guard,
        // unless tasks or mounts keep the app running.
        let ws = weak.clone();
        window.on_window_should_close(cx, move |window, cx| {
            ws.update(cx, |ws, cx| {
                if ws.keep_running_on_close(window, cx) {
                    return false;
                }
                let close = ws.allow_exit(Exit::Quit, cx);
                if close {
                    ws.save_ui();
                }
                close
            })
            .unwrap_or(true)
        });
        // Track geometry in memory; persisted on close/quit, not per drag frame.
        cx.observe_window_bounds(window, |this, window, _| {
            let (b, maximized) = match window.window_bounds() {
                WindowBounds::Windowed(b) => (b, false),
                WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
            };
            this.ui.window = Some(rspace_core::WindowGeometry {
                x: b.origin.x.into(),
                y: b.origin.y.into(),
                width: b.size.width.into(),
                height: b.size.height.into(),
                maximized,
            });
        })
        .detach();
        cx.on_app_quit(|this, _| {
            this.save_ui();
            async {}
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.os.set_window_active(active, cx);
            // Home's "N min ago" labels are computed per query.
            if active {
                this.window_shown(cx);
                this.recheck_permission(cx);
                this.recent_folders = this.app.db.recent_folders(RECENT_FOLDERS_FETCH);
                cx.notify();
            }
        })
        .detach();
        cx.observe(&jobs, |this, _, cx| {
            this.settle_actions(cx);
            this.refresh_rc_menu(cx);
            // Tasks only matter to the tray and the quit check while hidden.
            if this.hidden.is_some() {
                this.background_changed(cx);
            }
        })
        .detach();
        cx.subscribe(&jobs, |this, _, event, cx| match event {
            JobsEvent::Invalidate(dirs) => this.invalidate_dirs(dirs, cx),
            JobsEvent::Finished(job) => this.on_job_finished(job, cx),
        })
        .detach();
        let app = AppState { service, db, paths };
        let this = Self {
            app,
            version,
            focus,
            remotes: Vec::new(),
            sidebar,
            _sidebar_sub: sidebar_sub,
            menu: None,
            settings: SettingsView {
                section: SettingsSection::General,
                rclone_bin,
                rclone_edit: None,
                rclone_edit_focus: false,
                rclone_checking: false,
                refresh_field,
                ui_font_field,
                mount_size_field,
                mount_age_field,
                bwlimit_field,
                bwlimit_custom: false,
                storage_size: None,
                rclone_paths: None,
                rclone_cache_size: None,
                clearing_cache: false,
            },
            mount_configs,
            mount_at_startup,
            groups: vec![PaneGroup::new(tab)],
            active_group: 0,
            active_explorer: first_explorer,
            active_action_bar: first_action_bar,
            split_ratio: 0.5,
            next_tab_id: 1,
            spring: SpringLoad::new(),
            remote_paths: HashMap::new(),
            copied: None,
            store,
            ui,
            pinned,
            recent_folders,
            home_focus,
            home_sel: 0,
            mounts: HashMap::new(),
            startup_mounts_done: false,
            late_unmounts: HashMap::new(),
            hidden: None,
            installing_update: false,
            modal: None,
            prompt: None,
            prompt_sub: None,
            toasts,
            finished: None,
            tallies: HashMap::new(),
            jobs,
            dock: Dock { open: false, size: preview_width },
            screen: None,
            preview,
            daemon,
            clipboard: None,
            tasks,
            sync_pane,
            sync: SyncState { compare: Compare::Idle, mode: SyncMode::Copy, bisync_resync: false, compared_at: None },
            os: OsNotifications::new(),
        };
        this.load_remotes(cx);
        this.poll_mounts(cx);
        this.ask_to_notify(cx);
        Self::check_updates_on_startup(cx);
        this
    }
}
