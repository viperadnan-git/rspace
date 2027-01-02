//! gpui desktop shell: a two-pane remote browser.

mod action_bar;
mod background;
mod bootstrap;
mod command_palette;
mod components;
mod daemon;
#[cfg(target_os = "macos")]
mod dock_quit;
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
    confirm, context_menu, image_view, number_field, picker, prompt, text_input, toast, well, widgets,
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
    WeakEntity, Window, WindowBounds, WindowOptions, actions, deferred, div, point, prelude::*, px, relative, rgb,
    rgba, size, svg, uniform_list,
};
use gpui_platform::application;
use rspace_core::{
    Db, Paths, Settings, SettingsStore, SortField, SortOrder, UiState, default_mountpoint, dir_size, mounted_path,
    mountpoint, root_of,
};
use rspace_rclone_rc::{
    ArgKind, ArgSpec, ArgValue, ConfigPaths, DiffEntry, DiffState, Entry, InfoOp, InfoResult, Matcher, MountConfig,
    MountError, MountOp, Operation, Provider, RemoteInfo, RemoteOption, Service, ServiceError, SyncMode, TransferMode,
};

use action_bar::ActionBar;
use command_palette::CommandPaletteDelegate;
use confirm::{ConfirmModal, FieldCheck};
use context_menu::{ContextMenu, MenuHeader, MenuSpec};
use daemon::{DaemonStatus, RcHealth};
use explorer::{Explorer, ExplorerEvent};
use jobs::{MountAction, MountFailure, MountState};
use keybindings::KeybindingsView;
use number_field::{NumberField, NumberFieldEvent};
use panels::RcMenu;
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
use toast::{ToastBody, Toasts};
use transfers::{Job, JobKind, JobTarget, Jobs, JobsEvent};
use well::WellRow;
use widgets::*;
use workspace::modal::ActiveModal;
use workspace::os_notifications::{OsNotifications, RCLONE_TAG, UPDATE_TAG, mount_tag};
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
    /// The limit was set as a custom one, even if a preset has the same value.
    bwlimit_custom: bool,
    /// Edit buffers for the default cache limits; committed while valid.
    mount_size_field: Entity<TextInput>,
    mount_age_field: Entity<TextInput>,
    storage_size: Option<(u64, u64)>,
    rclone_paths: Option<ConfigPaths>,
    rclone_cache_size: Option<u64>,
    /// rclone's cache is being deleted, which must not happen under a mount.
    clearing_cache: bool,
}

/// A full dialog over the panes; one shows at a time.
#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Settings,
    Tasks,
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
    RcPopover { menu: Entity<RcMenu>, _events: gpui::Subscription },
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

/// The preview dock: whether it shows and its persisted width.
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
        /// The folders compared, `remote:path`; the tabs may have moved on since.
        folders: (String, String),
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
    /// [`Jobs::settled_writes`] when the compare began; its counts hold only
    /// while that is unchanged.
    compared_at: Option<usize>,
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
    /// The settings panel and its local state (rclone-override edit,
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
    /// When a remote's unmount timed out: it may yet finish, as asked.
    late_unmounts: HashMap<String, std::time::Instant>,
    /// The window was closed to the Dock or tray (see `background`).
    hidden: Option<background::Hidden>,
    /// Quitting now could leave the app half replaced.
    installing_update: bool,
    /// The single active modal overlay (palette, remote config, mount options,
    /// confirm). At most one is open; see [`ActiveModal`].
    modal: Option<ActiveModal>,
    prompt: Option<Entity<PromptModal>>,
    prompt_sub: Option<gpui::Subscription>,
    toasts: Entity<Toasts>,
    /// The toast that further tasks of its kind add to while it shows.
    finished: Option<workspace::toasts::Finished>,
    /// Actions with a finished task and others still running, by [`Job::action`].
    tallies: HashMap<usize, workspace::toasts::Tally>,
    jobs: Entity<Jobs>,
    /// The right dock (preview).
    dock: Dock,
    /// The full dialog open over the panes, if any. Confirmations stack on top
    /// of it as `modal`.
    screen: Option<Screen>,
    /// The preview panel (owns its subject, fetch, and cache). Workspace-level
    /// and re-targeted onto the focused pane's explorer on switch.
    preview: Entity<PreviewPane>,
    /// The rcd status item (owns daemon health + popover).
    daemon: Entity<DaemonStatus>,
    clipboard: Option<Clipboard>,
    /// The Tasks dialog (own entity; owns its selection + focus). Reads `jobs`.
    tasks: Entity<TasksPane>,
    /// The Sync panel (compare/sync controls for a split), shown in a status-bar
    /// popover. Reads workspace state.
    sync_pane: Entity<SyncPane>,
    /// Split-view compare/sync state (see [`SyncState`]).
    sync: SyncState,
    os: OsNotifications,
}
