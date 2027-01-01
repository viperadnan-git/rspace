//! The custom title bar. On Windows it also draws minimize, maximize and close,
//! with the system's glyphs, sizes and behaviour, because it replaces the
//! system's title bar. macOS keeps its native traffic lights.

use std::sync::OnceLock;

use gpui::WindowControlArea;

use super::*;

/// The custom title bar, empty but for the window buttons: it moves the window,
/// so a control added to it must `occlude` to be clickable on Windows.
pub fn title_bar(window: &Window, cx: &App) -> Div {
    let lead = if window.is_fullscreen() { 12.0 } else { TITLE_BAR_LEAD };
    h_flex()
        .relative()
        .window_control_area(WindowControlArea::Drag)
        .h(title_bar_height(window))
        .flex_shrink_0()
        .w_full()
        .pl(px(lead))
        .bg(rgb(INSET))
        .border_b_1()
        .border_color(rgb(BORDER))
        .children(window_controls(window, cx))
}

const BUTTONS: usize = 3;

fn shown(window: &Window) -> bool {
    cfg!(windows) && !window.is_fullscreen()
}

/// The room [`window_controls`] takes at the title bar's right edge.
pub fn window_controls_width(window: &Window) -> Pixels {
    if shown(window) { px(CAPTION_BUTTON_W * BUTTONS as f32) } else { px(0.0) }
}

/// The title bar's height: room for its search field, which scales with the UI
/// font, and no less than [`TITLE_BAR_H`].
fn title_bar_height(window: &Window) -> Pixels {
    (window.rem_size() * 2.0 + px(1.0)).max(px(TITLE_BAR_H))
}

/// Where dialogs and menus may start: below the window buttons, which stay on
/// top of them.
pub fn overlay_top(window: &Window) -> Pixels {
    if shown(window) { title_bar_height(window) } else { px(0.0) }
}

/// The window buttons, pinned to the right edge of a `relative` title bar.
/// Deferred above the modal backdrop, so an open dialog never blocks them.
fn window_controls(window: &Window, cx: &App) -> Option<impl IntoElement> {
    if !shown(window) {
        return None;
    }
    let (max_glyph, max_label) = if window.is_maximized() { ("\u{e923}", "Restore") } else { ("\u{e922}", "Maximize") };
    let buttons: [_; BUTTONS] = [
        caption_button("\u{e921}", "Minimize", WindowControlArea::Min),
        caption_button(max_glyph, max_label, WindowControlArea::Max),
        caption_button("\u{e8bb}", "Close", WindowControlArea::Close),
    ];
    // Dimmed while another window is active, like the system's.
    let color = if window.is_window_active() { FG } else { FG_SUBTLE };
    let row = h_flex()
        .absolute()
        .top_0()
        .right_0()
        .h_full()
        .font_family(caption_font(cx))
        .text_color(rgb(color))
        .children(buttons);
    Some(deferred(row).priority(4))
}

/// The system's caption glyphs: Windows 11's font, else the one Windows 10 has.
fn caption_font(cx: &App) -> &'static str {
    static FONT: OnceLock<&str> = OnceLock::new();
    FONT.get_or_init(|| {
        const FLUENT: &str = "Segoe Fluent Icons";
        let installed = cx.text_system().all_font_names().iter().any(|name| name == FLUENT);
        if installed { FLUENT } else { "Segoe MDL2 Assets" }
    })
}

/// No click handler: the platform acts on `area` itself, which is also what
/// gives the maximize button Windows' snap layouts.
fn caption_button(glyph: &'static str, label: &'static str, area: WindowControlArea) -> impl IntoElement {
    let (hover, pressed, hover_text) = match area {
        WindowControlArea::Close => (rgb(CAPTION_CLOSE), rgb(CAPTION_CLOSE_PRESSED), ON_ACCENT),
        _ => (rgba(OVERLAY), rgba(SELECT), FG),
    };
    h_flex()
        .id(label)
        .role(gpui::Role::Button)
        .aria_label(label)
        .occlude()
        .window_control_area(area)
        .w(px(CAPTION_BUTTON_W))
        .h_full()
        .justify_center()
        .text_size(px(10.0))
        .hover(move |s| s.bg(hover).text_color(rgb(hover_text)))
        .active(move |s| s.bg(pressed))
        .child(glyph)
}
