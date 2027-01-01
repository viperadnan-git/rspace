//! Color palette and layout constants.
//!
//! "Graphite": neutral grays with one blue accent, every pair checked for WCAG
//! contrast on each surface it appears on (text 7:1, secondary and accent text
//! 4.5:1, control borders and focus 3:1). Elevation ladder: chrome/panels
//! darkest, the file-list canvas above it, popovers lightest. Dialogs and toasts
//! share the canvas, set apart by their outline and shadow.

pub const INSET: u32 = 0x161719; // chrome, panels
pub const CANVAS: u32 = 0x1f2023; // file list, window root, dialogs, toasts
pub const ELEVATED: u32 = 0x2d2e30; // popovers, menus

/// Panel edges and card outlines.
pub const BORDER: u32 = 0x454649;
/// Control boundaries (toggles, checkboxes): 3:1 on every surface.
pub const BORDER_STRONG: u32 = 0x75777a;
/// Lines inside a surface (column header, detail lists) on canvas/inset.
pub const SEPARATOR: u32 = 0x292a2d;
/// Lines inside elevated surfaces; one step above `ELEVATED` so they show.
pub const SEPARATOR_ELEVATED: u32 = 0x36383b;

pub const FG: u32 = 0xdee0e2;
pub const FG_MUTED: u32 = 0xaeafb2; // secondary text
pub const FG_SUBTLE: u32 = 0x939597; // labels, placeholders, metadata

/// Accent fill: primary buttons, checked controls. Carries `ON_ACCENT` text.
pub const ACCENT: u32 = 0x3774cc;
pub const ACCENT_HOVER: u32 = 0x2a5ca6;
/// Accent as text/icon/outline: links, match highlights, focus, spinners.
pub const ACCENT_TEXT: u32 = 0x64a3ff;
/// Translucent accent wash for drop targets and selected chips.
pub const ACCENT_SOFT: u32 = 0x64a3ff26;
pub const ON_ACCENT: u32 = 0xffffff;

pub const SUCCESS: u32 = 0x5cb572;
pub const WARNING: u32 = 0xcb9b42;
/// Danger as text/icon.
pub const DANGER: u32 = 0xf87f71;
/// The Tasks strip's fill, from its start to its leading edge.
pub const PROGRESS_WASH: u32 = 0x64a3ff12;
pub const PROGRESS_WASH_EDGE: u32 = 0x64a3ff4d;
/// Translucent danger wash behind a failed row or error block.
pub const DANGER_SOFT: u32 = 0xf87f711f;
/// Danger fill for destructive buttons; carries white text.
pub const DANGER_SOLID: u32 = 0xc74c41;
pub const DANGER_SOLID_HOVER: u32 = 0xb14238;

/// Compare states, told apart by lightness as well as hue (colour-blind safe).
pub const DIFF_ADD: u32 = 0x01aac6; // only on the left
pub const DIFF_DEL: u32 = 0xeb7a52; // only on the right
pub const DIFF_MOD: u32 = 0xf2cd64; // changed
pub const DIFF_ADD_SOFT: u32 = 0x01aac61a;
pub const DIFF_DEL_SOFT: u32 = 0xeb7a521a;
pub const DIFF_MOD_SOFT: u32 = 0xf2cd641a;

// Neutral overlays (FG_SUBTLE at low alpha) so hover/selection read on any
// surface; over `CANVAS` they land on #2a2b2e / #36373a.
pub const OVERLAY: u32 = 0x93959718; // hover; input and chip fill
pub const SELECT: u32 = 0x93959733;
/// Hover on a `SELECT`-filled control (secondary button).
pub const SELECT_HOVER: u32 = 0x93959747;
pub const SELECT_MUTED: u32 = 0x93959726; // selection in an unfocused pane
/// Selected text inside inputs: neutral, like list selection.
pub const TEXT_SELECT: u32 = 0x93959761;
/// Outline for a destructive action that isn't the primary one, and an errored input.
pub const DANGER_BORDER: u32 = 0xf87f718c;
/// Two-part modal shadow: a wide soft drop plus a tight contact shadow.
pub const SHADOW: u32 = 0x00000080;
pub const SHADOW_NEAR: u32 = 0x0000004d;
/// Single soft shadow under menus, the palette and toasts.
pub const SHADOW_MENU: u32 = 0x00000073;
/// Modal backdrop.
pub const SCRIM: u32 = 0x0000008c;

/// Paths and other machine text. gpui has no generic monospace family, so name
/// one that ships with each OS.
#[cfg(target_os = "macos")]
pub const MONO_FONT: &str = "Menlo";
#[cfg(target_os = "windows")]
pub const MONO_FONT: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const MONO_FONT: &str = "DejaVu Sans Mono";

/// File-list column default widths and drag bounds. `COL_SIZE`/`COL_MIN` fit
/// the widest `human_size` value (e.g. "1023.9 MB") so it never wraps or clips.
pub const COL_DATE: f32 = 136.0;
pub const COL_SIZE: f32 = 88.0;
pub const COL_MIN: f32 = 72.0;
pub const COL_MAX: f32 = 340.0;
/// Narrowest Name column; below it the file list drops Modified, then Size.
pub const COL_NAME_MIN: f32 = 120.0;
/// Row/header outer horizontal padding (`px_3`), in px — referenced by the
/// column-resize math, so keep it in sync with the layout. Columns are flush
/// (no inter-column gap); each insets its content with its own `px_2`, so the
/// resize divider sits exactly on the column boundary.
pub const TABLE_PAD: f32 = 12.0;
/// Fixed file-list row height, shared by entry rows and the inline editor so
/// renaming/new-folder never shifts the layout. Scaled by the UI zoom.
pub const ROW_H: f32 = 28.0;

/// The rem size the `rem()`-based sizes were authored at; the live rem size is
/// the user's `ui_font_size`, so all rem sizing scales from it.
pub const BASE_REM: f32 = 16.0;
/// Default + clamp for the user's UI font size (px), à la Zed's `ui_font_size`.
pub const UI_FONT_DEFAULT: f32 = 16.0;
pub const UI_FONT_MIN: f32 = 10.0;
pub const UI_FONT_MAX: f32 = 28.0;

pub const SIDEBAR_W: f32 = 184.0;
pub const SIDEBAR_MIN: f32 = 160.0;
pub const SIDEBAR_RAIL_W: f32 = 44.0;
pub const PREVIEW_W: f32 = 260.0;
pub const PREVIEW_MIN: f32 = 220.0;
pub const PREVIEW_MAX: f32 = 640.0;
pub const TASK_ROW_H: f32 = 52.0;
/// A Tasks group label ("Running", "Failed", "Finished").
pub const TASK_LABEL_H: f32 = 40.0;
/// Below this window width the Tasks dialog tightens and its rows drop the amount and speed.
pub const TASKS_WIDE_MIN: f32 = 800.0;
pub const SIDEBAR_MAX: f32 = 480.0;
pub const RESIZE_HANDLE_W: f32 = 6.0;
/// Min/max width fraction of the left pane in a split.
pub const SPLIT_MIN: f32 = 0.2;
pub const SPLIT_MAX: f32 = 0.8;
pub const TITLE_BAR_H: f32 = 36.0;
/// One window button on Windows (minimize, maximize, close), at the system's size.
pub const CAPTION_BUTTON_W: f32 = 46.0;
/// The system's red behind a hovered close button, and pressed; under white.
pub const CAPTION_CLOSE: u32 = 0xc42b1c;
pub const CAPTION_CLOSE_PRESSED: u32 = 0xb3271a;
/// At the base rem; scales with the UI font.
pub const STATUS_BAR_H: f32 = 28.0;

/// Window-width tiers from the small-window designs (1000, 800 and 640 wide).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Density {
    Min,
    Compact,
    Default,
    Wide,
}

impl Density {
    pub fn of(window: &gpui::Window) -> Self {
        match f32::from(window.viewport_size().width) {
            w if w < 720.0 => Self::Min,
            w if w < 900.0 => Self::Compact,
            w if w < 1200.0 => Self::Default,
            _ => Self::Wide,
        }
    }
}
/// Shared height of the top header of each column — the sidebar "REMOTES" bar,
/// the tab strip, and the dock header — so the three align into one line.
pub const PANE_HEADER_H: f32 = 34.0;
/// Height of the explorer action bar (back/forward, dir actions, search). Fixed
/// so the back/forward divider can span it edge to edge.
pub const ACTION_BAR_H: f32 = 34.0;
/// Spring-load dwell before a hovered drag activates a tab / crumb / remote —
/// the macOS spring-loaded-folders default (`com.apple.springing.delay`).
pub const SPRING_LOAD_MS: u64 = 500;
/// Hover time before a tooltip shows (gpui's default is 500ms).
pub const TOOLTIP_DELAY_MS: u64 = 1000;

/// Left inset of the custom title bar to clear the window controls.
#[cfg(target_os = "macos")]
pub const TITLE_BAR_LEAD: f32 = 80.0;
#[cfg(not(target_os = "macos"))]
pub const TITLE_BAR_LEAD: f32 = 12.0;
