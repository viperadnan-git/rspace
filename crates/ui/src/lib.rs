//! gpui desktop shell: a two-pane remote browser.

mod action_bar;
mod background;
mod bootstrap;
mod command_palette;
mod components;
mod daemon;
mod drag;
mod explorer;
mod fuzzy;
mod jobs;
mod keybindings;
mod keymap;
mod menus;
mod mount_options;
mod panels;
mod preview;
mod query;
mod remotes;
mod selection;
mod sidebar;
mod spring;
mod status_screen;
mod sync_pane;
mod tasks_pane;
mod theme;
mod transfers;
mod unlock;
mod update;
mod views;
mod workspace;

// Re-exported at the crate root so `use <c>::…` resolves from anywhere.
pub(crate) use components::{
    confirm, context_menu, image_view, number_field, picker, prompt, text_input, toast, widgets,
};
pub(crate) use drag::*;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnyElement, App, AssetSource, Bounds, ClickEvent, ClipboardItem, Context, DismissEvent, Div, DragMoveEvent, Entity,
    FocusHandle, Focusable, Menu, MenuItem, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PathPromptOptions,
    Pixels, Point, ScrollHandle, ScrollStrategy, SharedString, Stateful, TitlebarOptions, UniformListScrollHandle,
    WeakEntity, Window, WindowBounds, WindowOptions, actions, anchored, deferred, div, point, prelude::*, px, relative,
    rgb, rgba, size, svg, uniform_list,
};
use gpui_platform::application;
use rspace_core::{
    Db, Paths, Settings, SettingsStore, SortField, SortOrder, UiState, default_mountpoint, dir_size, mounted_path,
    mountpoint,
};
use rspace_rclone_rc::{
    ArgKind, ArgSpec, ArgValue, ConfigPaths, DiffEntry, DiffState, Entry, InfoOp, InfoResult, Matcher, MountConfig,
    MountError, MountOp, Operation, Provider, RemoteInfo, RemoteOption, Service, ServiceError, SyncMode, TransferMode,
};

use action_bar::ActionBar;
use command_palette::CommandPaletteDelegate;
use confirm::{ConfirmItem, ConfirmModal};
use context_menu::{ContextMenu, MenuHeader, MenuSpec};
use daemon::{DaemonStatus, RcHealth};
use explorer::{Explorer, ExplorerEvent};
use jobs::{MountAction, MountFailure, MountState};
use keybindings::KeybindingsView;
use number_field::{NumberField, NumberFieldEvent};
use picker::Picker;
use preview::PreviewPane;
use prompt::PromptModal;
use query::{Query, Status};
use selection::Selection;
use sidebar::{RemoteSlot, Sidebar, SidebarEvent};
use spring::SpringLoad;
use sync_pane::SyncPane;
use tasks_pane::TasksPane;
use text_input::TextInput;
use theme::*;
use toast::{ToastAction, ToastBody, Toasts};
use transfers::{Job, JobTarget, Jobs, JobsEvent};
use widgets::*;
use workspace::modal::ActiveModal;
use workspace::pane::{Pane, PaneGroup};
use workspace::settings::Exit;

/// Recent folders fetched from history; Home drops those on since-deleted
/// remotes and shows the first few, so over-fetch.
const RECENT_FOLDERS_FETCH: usize = 20;
const RECENT_FOLDERS_SHOWN: usize = 4;

/// Opening a local item in the OS file manager, named as the OS names it.
pub(crate) const SHOW_IN_FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in File Explorer"
} else {
    "Show in file manager"
};

/// App version — the shared workspace version (`cargo release` bumps it, the
/// `vX.Y.Z` tag matches it).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

actions!(
    rspace,
    [
        Quit,
        SelectNext,
        SelectPrev,
        Open,
        GoUp,
        GoBack,
        GoForward,
        Reload,
        TogglePane,
        FocusSidebar,
        FocusExplorer,
        Minimize,
        Zoom,
        ToggleFullscreen,
        CloseSettings,
        CopyEntry,
        CutEntry,
        PasteEntry,
        DeleteEntry,
        ConfirmAccept,
        SelectAll,
        NewFolder,
        NewFile,
        Rename,
        TogglePreview,
        QuickLook,
        EditPath,
        ToggleSplit,
        TogglePalette,
        AddRemote,
        OpenSettings,
        RestartDaemon,
        CheckForUpdates,
        Uninstall,
        ToggleTasks,
        ToggleSync,
        ToggleSearch,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ShowKeybindings,
        NewTab,
        CloseTab,
        NextTab,
        PrevTab
    ]
);

/// Jump to tab `n` (1-based) in the focused group; `n >= 9` means the last tab.
#[derive(Clone, PartialEq, Default, Debug, gpui::Action)]
#[action(namespace = rspace, no_json)]
pub struct ActivateTab(pub usize);

pub use bootstrap::{RcloneStatus, Startup, run};
pub(crate) use status_screen::StatusScreen;

#[derive(PartialEq, Clone, Copy)]
enum CopySource {
    Error,
    PreviewPath,
}

#[derive(Clone, Copy, PartialEq)]
enum RcloneField {
    Binary,
    Config,
}

impl RcloneField {
    fn placeholder(self) -> &'static str {
        match self {
            RcloneField::Binary => "Path to the rclone binary",
            RcloneField::Config => "Path to the rclone config file",
        }
    }
}

/// A page of the settings modal, picked from its sidebar.
#[derive(Clone, Copy, PartialEq)]
enum SettingsSection {
    General,
    Mounts,
    Rclone,
    Storage,
    About,
}

impl SettingsSection {
    const ALL: [SettingsSection; 5] = [
        SettingsSection::General,
        SettingsSection::Mounts,
        SettingsSection::Rclone,
        SettingsSection::Storage,
        SettingsSection::About,
    ];

    fn title(self) -> &'static str {
        match self {
            SettingsSection::General => "General",
            SettingsSection::Mounts => "Mounts",
            SettingsSection::Rclone => "rclone",
            SettingsSection::Storage => "Storage",
            SettingsSection::About => "About",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            SettingsSection::General => "icons/settings.svg",
            SettingsSection::Mounts => "icons/hard_drive.svg",
            SettingsSection::Rclone => "icons/rclone.svg",
            SettingsSection::Storage => "icons/folder.svg",
            SettingsSection::About => "icons/info.svg",
        }
    }
}

#[derive(Clone)]
struct Location {
    remote: String,
    path: String,
    selected: Option<String>,
}

/// Transient state of the settings panel — never the source of truth. Persisted
/// preferences live in [`Workspace::store`]; this holds only edit buffers (seeded
/// from `store`, written back on commit) and read-only fetches for display.
/// Rendered by `panels::settings`, orchestrated by `workspace::settings`.
struct SettingsView {
    open: bool,
    section: SettingsSection,
    /// The rclone binary path in use (fetched, shown in the rclone setting).
    rclone_bin: String,
    /// In-progress rclone binary/config override edit (field + input).
    rclone_edit: Option<(RcloneField, Entity<TextInput>)>,
    /// Focus the rclone edit input once when it opens (not every frame, which
    /// would trap focus in it).
    rclone_edit_focus: bool,
    /// The edited rclone binary is being probed (off the UI thread).
    rclone_checking: bool,
    /// Edit buffer for `store`'s refresh interval; committed on change.
    refresh_field: Entity<NumberField>,
    /// Edit buffer for `store`'s `ui_font_size` (px); committed on change.
    ui_font_field: Entity<NumberField>,
    /// The custom bandwidth limit in MiB/s; committed on change.
    bwlimit_field: Entity<NumberField>,
    /// Edit buffers for the default cache limits; committed while valid.
    mount_size_field: Entity<TextInput>,
    mount_age_field: Entity<TextInput>,
    storage_size: Option<(u64, u64)>,
    rclone_paths: Option<ConfigPaths>,
    rclone_cache_size: Option<u64>,
}

/// The one transient popover/menu open over the workspace — at most one at a
/// time (every opener calls [`Workspace::close_menus`] first, so this is a type
/// invariant). Cleared as a unit by `close_menus`.
enum ActiveMenu {
    /// A right-click menu: the focusable [`ContextMenu`] and where it is anchored.
    /// Its rows are snapshotted at open time, like Zed's.
    Items { menu: Entity<ContextMenu>, pos: Point<Pixels>, _dismiss: gpui::Subscription },
    /// The rc-daemon health popover, anchored to its status-bar button rather
    /// than the cursor, so it renders there instead of via `render_active_menu`.
    RcPopover { menu: Entity<ContextMenu>, _dismiss: gpui::Subscription },
    /// The sync compare/sync popover (status bar).
    SyncPopover,
}

/// Source for a cross-remote copy/cut, resolved against the destination at paste.
#[derive(Clone)]
struct Clipboard {
    remote: String,
    entries: Vec<Entry>,
    mode: TransferMode,
}

/// A dock: whether it shows and its persisted size along its free axis (the
/// right preview dock's width, the bottom Tasks dock's height).
struct Dock {
    open: bool,
    size: Pixels,
}

/// `(differ, src_only, dst_only, matched)` of a compare.
type DiffCounts = (usize, usize, usize, usize);

/// The split view's compare. Each belongs to the ids of the (left, right) tabs
/// it compared; the entries live in those explorers' diff overlays.
enum Compare {
    Idle,
    /// In flight; dropping the task cancels it.
    Running {
        pair: (usize, usize),
        _task: gpui::Task<()>,
    },
    Done {
        pair: (usize, usize),
        counts: DiffCounts,
    },
}

/// Split-view compare/sync state — only meaningful with two panes open.
struct SyncState {
    compare: Compare,
    /// Chosen sync direction/mode.
    mode: SyncMode,
    /// Whether bisync should resync (first run establishes the baseline).
    bisync_resync: bool,
}

/// The app's shared, cheap-to-clone dependencies; cloned out to async tasks as
/// needed.
#[derive(Clone)]
struct AppState {
    service: Service,
    db: Db,
    paths: Paths,
}

/// One browse context — the unit a tab owns: its [`Pane`] (explorer, action bar,
/// and the location/history it's browsing). Lives in a [`PaneGroup`]; the workspace
/// renders the active tab of each group.
struct Tab {
    /// Stable identity (survives reordering on pin/unpin); used to track the
    /// active tab and to target context-menu actions.
    id: usize,
    /// Session-only pin. Pinned tabs sort before unpinned, render compact with no
    /// close button, and close only via the context menu.
    pinned: bool,
    pane: Entity<Pane>,
    /// Workspace-side subscription to the pane's explorer events; tied to the
    /// tab's lifetime so it drops when the tab closes.
    _explorer_sub: gpui::Subscription,
}

struct Workspace {
    app: AppState,
    /// The running rclone binary's version (shown in the status bar).
    version: String,
    focus: FocusHandle,
    remotes: Vec<RemoteInfo>,
    /// The remotes sidebar pane (owns the cursor/scroll/focus).
    sidebar: Entity<Sidebar>,
    _sidebar_sub: gpui::Subscription,
    /// The one open right-click menu / popover, if any (see [`ActiveMenu`]).
    menu: Option<ActiveMenu>,
    /// The settings panel and its local state (visibility, rclone-override edit,
    /// fetched storage/cache info, refresh-interval field).
    settings: SettingsView,
    /// Per-remote mount config (cache mode, read-only, limits); cached from the
    /// DB, edited via the mount-options modal, read when mounting.
    mount_configs: HashMap<String, MountConfig>,
    /// Remotes mounted when rspace starts; cached from the DB.
    mount_at_startup: HashSet<String>,
    /// Pane groups: one, or two side by side when split. Each owns its own tab
    /// strip and tabs. Always non-empty; capped at two.
    groups: Vec<PaneGroup>,
    /// Index of the focused group in `groups` (keyboard + preview target).
    active_group: usize,
    /// Cached handles of the active pane's explorer/action bar, refreshed on
    /// every active-tab change so `explorer()`/`action_bar()` stay borrow-free.
    active_explorer: Entity<Explorer>,
    active_action_bar: Entity<ActionBar>,
    /// Left group's width fraction when split (the right group fills the rest).
    split_ratio: f32,
    /// Monotonic source of `Tab::id` (unique across groups).
    next_tab_id: usize,
    /// Spring-loaded tabs: a drag dwelling on a tab id activates it.
    spring: SpringLoad<usize>,
    /// Last folder viewed per remote; reopening a remote returns to it. Shared
    /// across tabs (a convenience cache, not part of any one browse context).
    remote_paths: HashMap<String, String>,
    copied: Option<CopySource>,
    /// Persisted user preferences (sort, refresh interval, rclone path, font size)
    /// — the source of truth backing the settings panel, written to disk on change.
    /// `SettingsView`'s input widgets are working copies of these values.
    store: SettingsStore,
    /// Cached window-layout state (sidebar/pane/dock widths, split ratio), distinct
    /// from `store`'s preferences; mirrored to `db` on change via [`Self::save_ui`].
    ui: UiState,
    pinned: Vec<String>,
    /// Recently-opened folders (newest first); refreshed on navigate and on
    /// going Home, read by Home — kept out of the render path.
    recent_folders: Vec<rspace_core::RecentFolder>,
    /// Home's keyboard focus and its cursor in the recent list.
    home_focus: FocusHandle,
    home_sel: usize,
    /// Each remote with a mount, or one being made or that failed.
    mounts: HashMap<String, MountState>,
    /// Whether the startup mounts ran; they wait for the first remote list.
    startup_mounts_done: bool,
    /// The window was closed to the Dock or tray (see `background`).
    hidden: bool,
    /// The single active modal overlay (palette, remote config, mount options,
    /// confirm). At most one is open; see [`ActiveModal`].
    modal: Option<ActiveModal>,
    prompt: Option<Entity<PromptModal>>,
    prompt_sub: Option<gpui::Subscription>,
    toasts: Entity<Toasts>,
    jobs: Entity<Jobs>,
    /// The right dock (preview) and the bottom dock (tasks), independent.
    dock: Dock,
    tasks_dock: Dock,
    /// The preview panel (owns its subject, fetch, and cache). Workspace-level
    /// and re-targeted onto the focused pane's explorer on switch.
    preview: Entity<PreviewPane>,
    /// The rcd status item (owns daemon health + popover).
    daemon: Entity<DaemonStatus>,
    clipboard: Option<Clipboard>,
    /// The Tasks panel (own entity; owns its selection + focus). Reads `jobs`.
    tasks: Entity<TasksPane>,
    /// The Sync panel (compare/sync controls for a split), shown in a status-bar
    /// popover. Reads workspace state.
    sync_pane: Entity<SyncPane>,
    /// Split-view compare/sync state (see [`SyncState`]).
    sync: SyncState,
    /// Whether our window is frontmost — gates OS notifications so a finished
    /// transfer only pings the system tray when the user isn't already looking.
    window_active: bool,
}

impl Workspace {
    fn new(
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
        // Docks always start closed; only their sizes persist.
        let tasks_height = px(ui.tasks_height.unwrap_or(TASKS_H).max(TASKS_MIN));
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
        let bwlimit_field = cx.new(|cx| NumberField::new(custom_mib, 1, 9999, 1, "MiB/s", cx));
        cx.subscribe(&bwlimit_field, |this, _, ev, cx| {
            let NumberFieldEvent::Changed(mib) = ev;
            this.set_bwlimit(Some(format!("{mib}M")), cx);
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
        // Re-render the status bar when the daemon's health changes.
        cx.observe(&daemon, |_, _, cx| cx.notify()).detach();
        // Closing the (only) window quits, so it gets the same running-jobs guard,
        // unless mounts keep the app running.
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
        // Track frontmost state to gate OS notifications (see `window_active`).
        cx.observe_window_activation(window, |this, window, cx| {
            this.window_active = window.is_window_active();
            // Home's "N min ago" labels are computed per query.
            if this.window_active {
                this.recent_folders = this.app.db.recent_folders(RECENT_FOLDERS_FETCH);
                cx.notify();
            }
        })
        .detach();
        // Clicking a transfer notification brings the app forward.
        cx.on_system_notification_response(|_, cx| {
            if let Some(handle) = cx.active_window() {
                handle.update(cx, |_, window, _| window.activate_window()).ok();
            }
        });
        cx.subscribe(&jobs, |this, _, event, cx| match event {
            JobsEvent::Invalidate(dirs) => this.invalidate_dirs(dirs, cx),
            JobsEvent::Finished { verb, label, ok, error, dst } => {
                let ws = cx.entity().downgrade();
                let body = if *ok {
                    // A completed bisync establishes the baseline; consume the one-shot
                    // resync so the next run reconciles instead of resyncing again.
                    if verb.as_ref() == SyncMode::Bisync.label() {
                        this.sync.bisync_resync = false;
                    }
                    let show = dst.clone().map(|t| ToastAction {
                        label: "Show".into(),
                        run: std::rc::Rc::new(move |_, cx| {
                            ws.update(cx, |ws, cx| ws.reveal_target_in_explorer(t.clone(), cx)).ok();
                        }),
                    });
                    ToastBody::Message { message: label.clone(), detail: None, danger: false, action: show }
                } else {
                    // Surface rclone's own reason, not just "failed".
                    ToastBody::Message {
                        message: format!("{label} failed").into(),
                        detail: error.clone(),
                        danger: true,
                        action: Some(ToastAction {
                            label: "Details".into(),
                            run: std::rc::Rc::new(move |_, cx| {
                                ws.update(cx, |ws, cx| ws.show_tasks(true, cx)).ok();
                            }),
                        }),
                    }
                };
                this.toasts.update(cx, |t, cx| t.toast_body(body, !*ok, cx));
                this.notify_transfer(label, *ok, error.as_ref(), cx);
                cx.notify();
            }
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
                open: false,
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
                storage_size: None,
                rclone_paths: None,
                rclone_cache_size: None,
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
            hidden: false,
            modal: None,
            prompt: None,
            prompt_sub: None,
            toasts,
            jobs,
            dock: Dock { open: false, size: preview_width },
            tasks_dock: Dock { open: false, size: tasks_height },
            preview,
            daemon,
            clipboard: None,
            tasks,
            sync_pane,
            sync: SyncState { compare: Compare::Idle, mode: SyncMode::Copy, bisync_resync: false },
            window_active: true,
        };
        this.load_remotes(cx);
        this.poll_mount_uploads(cx);
        Self::check_updates_on_startup(cx);
        this
    }

    /// Build a fresh browse-context tab (welcome screen; no remote open), sorted
    /// and refreshed per `settings`, with `cols` column widths.
    fn build_tab(
        id: usize,
        weak: &WeakEntity<Workspace>,
        service: &Service,
        settings: &Settings,
        cols: (Pixels, Pixels),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tab {
        let sort = (settings.sort_field, settings.sort_order);
        let (pane, explorer_sub) = Pane::new(weak, service, sort, settings.refresh_secs, cols, window, cx);
        Tab { id, pinned: false, pane, _explorer_sub: explorer_sub }
    }

    /// A fresh tab matching the focused pane's column widths, so it matches
    /// what's on screen.
    fn fresh_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Tab {
        let weak = cx.entity().downgrade();
        let cols = {
            let e = self.explorer().read(cx);
            (e.col_date_width(), e.col_size_width())
        };
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        Self::build_tab(id, &weak, &self.app.service, self.store.get(), cols, window, cx)
    }

    fn active_group(&self) -> &PaneGroup {
        &self.groups[self.active_group]
    }

    fn active_group_mut(&mut self) -> &mut PaneGroup {
        &mut self.groups[self.active_group]
    }

    /// The focused group's active tab.
    fn active(&self) -> &Tab {
        self.active_group().active_tab()
    }

    /// The focused tab's pane entity (cheap handle; always the current active tab).
    fn focused_pane(&self) -> Entity<Pane> {
        self.active().pane.clone()
    }

    /// The focused pane's open remote / path, read through the pane entity.
    fn open_remote(&self, cx: &App) -> Option<String> {
        self.focused_pane().read(cx).open_remote.clone()
    }

    fn open_path(&self, cx: &App) -> String {
        self.focused_pane().read(cx).path.clone()
    }

    /// The active pane's explorer/action bar. Cached handles, refreshed by
    /// [`Self::sync_active_handles`] on every active-tab change, so these stay
    /// cheap and borrow-free at their many call sites.
    fn explorer(&self) -> Entity<Explorer> {
        self.active_explorer.clone()
    }

    fn action_bar(&self) -> Entity<ActionBar> {
        self.active_action_bar.clone()
    }

    /// Re-cache the active pane's explorer/action-bar handles. Call after any
    /// change to which tab/group is active.
    fn sync_active_handles(&mut self, cx: &App) {
        let pane = self.active().pane.clone();
        let pane = pane.read(cx);
        self.active_explorer = pane.explorer.clone();
        self.active_action_bar = pane.action_bar.clone();
    }

    fn preview(&self) -> Entity<PreviewPane> {
        self.preview.clone()
    }

    /// Bridge explorer signals to navigation, preview, menus, and file ops —
    /// handled after the explorer's own update completes, so calling back into
    /// the explorer here never re-enters its borrow.
    fn on_explorer_event(&mut self, explorer: Entity<Explorer>, event: &ExplorerEvent, cx: &mut Context<Self>) {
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
    fn on_sidebar_event(&mut self, _: Entity<Sidebar>, event: &SidebarEvent, cx: &mut Context<Self>) {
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
