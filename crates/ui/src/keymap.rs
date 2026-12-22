//! Single source of truth for key bindings. The app binds from [`commands`];
//! the command palette and the keybindings reference both render from it, so a
//! shortcut is defined in exactly one place.

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};

use crate::action_bar::{PathCancel, PathSubmit};
use crate::confirm::ConfirmAccept;
use crate::context_menu::{MenuCancel, MenuConfirm, MenuNext, MenuPrev};
use crate::explorer::{CloseSearch, SearchSubmit};
use crate::keybindings::DismissKeybindings;
use crate::mount_options::{MountCancel, MountSave};
use crate::number_field::NumberCommit;
use crate::panels::{ChoiceNext, ChoicePrev};
use crate::prompt::{PromptCancel, PromptSubmit};
use crate::remotes::{ConfigCancel, ConfigConfirm, ConfigNext, ConfigPrev, FocusNext, FocusPrev};
use crate::status_screen::SetupSubmit;
use crate::unlock::{UnlockCancel, UnlockSubmit};
use crate::*;

/// Reference groups, in display order.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Category {
    General,
    Navigation,
    Selection,
    File,
    View,
    Window,
    Dialogs,
}

impl Category {
    pub(crate) const ORDER: [Category; 7] = [
        Category::General,
        Category::Navigation,
        Category::Selection,
        Category::File,
        Category::View,
        Category::Window,
        Category::Dialogs,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Category::General => "General",
            Category::Navigation => "Navigation",
            Category::Selection => "Selection",
            Category::File => "File",
            Category::View => "View",
            Category::Window => "Window",
            Category::Dialogs => "Dialogs",
        }
    }
}

/// One command: its bindings (zero or more keystrokes), where it applies, and how
/// it surfaces in the palette / reference.
pub(crate) struct Command {
    pub category: Category,
    pub label: &'static str,
    /// Whether the command palette offers it (independent of having a keystroke).
    pub in_palette: bool,
    /// One [`KeyBinding`] per keystroke (empty for palette-only commands).
    pub bindings: Vec<KeyBinding>,
    /// A boxed action for palette dispatch.
    pub action: Box<dyn Action>,
}

fn cmd<A: Action + Clone>(
    category: Category,
    label: &'static str,
    keystrokes: &[&'static str],
    action: A,
    context: Option<&'static str>,
    in_palette: bool,
    cx: &App,
) -> Command {
    let bindings = keystrokes.iter().map(|k| binding(k, action.clone(), context, cx)).collect();
    Command { category, label, in_palette, bindings, action: Box::new(action) }
}

/// Bind every keystroke into the keymap. The single binding step for the app.
pub(crate) fn bind(cx: &mut App) {
    let bindings: Vec<_> = commands(cx).into_iter().flat_map(|c| c.bindings).collect();
    cx.bind_keys(bindings);
}

/// A static binding. Unlike `KeyBinding::new`, resolves `secondary-` to cmd on
/// macOS and ctrl elsewhere. Panics on a malformed keystroke or context.
pub(crate) fn binding(keystrokes: &str, action: impl Action, context: Option<&str>, cx: &App) -> KeyBinding {
    let predicate = context.map(|c| KeyBindingContextPredicate::parse(c).expect("valid key context").into());
    KeyBinding::load(keystrokes, Box::new(action), predicate, false, None, cx).expect("valid keystroke")
}

/// The Tasks dialog is a modal, so shortcuts it shares with the workspace name it.
const WS_OR_TASKS: &str = "(Workspace && !modal) || Tasks";
const LIST_OR_TASKS: &str = "(Workspace && !modal && !TextInput) || Tasks";

/// Every command, in reference-display order. Faithful port of the former
/// `bootstrap::bind_keys` table, enriched with labels/categories.
pub(crate) fn commands(cx: &App) -> Vec<Command> {
    // Navigation/mutation are inert while a dialog owns the keyboard.
    let ws = Some("Workspace && !modal && !TextInput");
    let ws_modal = Some("Workspace && !modal");
    let ws_tasks = Some(WS_OR_TASKS);
    let mut v = vec![
        // General
        cmd(Category::General, "Command palette", &["secondary-k"], TogglePalette, Some("Workspace"), false, cx),
        cmd(Category::General, "Keyboard shortcuts", &["secondary-/"], ShowKeybindings, ws_modal, true, cx),
        cmd(Category::General, "Close / dismiss", &["escape"], CloseSettings, Some("Workspace"), false, cx),
        cmd(Category::General, "Add remote", &[], AddRemote, None, true, cx),
        cmd(Category::General, "Open settings", &[], OpenSettings, None, true, cx),
        cmd(Category::General, "Restart daemon", &[], RestartDaemon, None, true, cx),
        cmd(Category::General, "Check for updates", &[], CheckForUpdates, None, true, cx),
        cmd(Category::General, "Quit", &["secondary-q"], Quit, None, true, cx),
        // Navigation
        cmd(Category::Navigation, "Open", &["enter"], Open, ws, false, cx),
        cmd(Category::Navigation, "Toggle pane", &["tab"], TogglePane, ws, true, cx),
        cmd(Category::Navigation, "New tab", &["secondary-n"], NewTab, ws_modal, true, cx),
        cmd(Category::Navigation, "Close tab", &["secondary-w"], CloseTab, ws_modal, true, cx),
        cmd(Category::Navigation, "Next tab", &["ctrl-tab"], NextTab, ws_modal, true, cx),
        cmd(Category::Navigation, "Previous tab", &["ctrl-shift-tab"], PrevTab, ws_modal, true, cx),
        cmd(Category::Navigation, "Go to tab 1", &["secondary-1"], ActivateTab(1), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to tab 2", &["secondary-2"], ActivateTab(2), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to tab 3", &["secondary-3"], ActivateTab(3), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to tab 4", &["secondary-4"], ActivateTab(4), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to tab 5", &["secondary-5"], ActivateTab(5), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to tab 6", &["secondary-6"], ActivateTab(6), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to tab 7", &["secondary-7"], ActivateTab(7), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to tab 8", &["secondary-8"], ActivateTab(8), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to last tab", &["secondary-9"], ActivateTab(9), ws_modal, false, cx),
        cmd(Category::Navigation, "Go to folder path", &["secondary-l"], EditPath, ws_modal, true, cx),
        cmd(Category::Navigation, "Go up", &["backspace"], GoUp, ws, true, cx),
        cmd(Category::Navigation, "Go back", &["secondary-["], GoBack, ws, true, cx),
        cmd(Category::Navigation, "Go forward", &["secondary-]"], GoForward, ws, true, cx),
        cmd(Category::Navigation, "Focus sidebar", &["left"], FocusSidebar, ws, true, cx),
        cmd(Category::Navigation, "Focus explorer", &["right"], FocusExplorer, ws, true, cx),
        // Selection
        cmd(Category::Selection, "Select next", &["down", "j", "shift-down", "shift-j"], SelectNext, ws, false, cx),
        cmd(Category::Selection, "Select previous", &["up", "k", "shift-up", "shift-k"], SelectPrev, ws, false, cx),
        cmd(Category::Selection, "Select all", &["secondary-a"], SelectAll, Some(LIST_OR_TASKS), true, cx),
        // File
        cmd(Category::File, "Copy", &["secondary-c"], CopyEntry, ws, false, cx),
        cmd(Category::File, "Cut", &["secondary-x"], CutEntry, ws, false, cx),
        cmd(Category::File, "Paste", &["secondary-v"], PasteEntry, ws, false, cx),
        cmd(Category::File, "Delete", &["secondary-backspace"], DeleteEntry, ws, false, cx),
        cmd(Category::File, "New folder", &["secondary-shift-n"], NewFolder, ws, true, cx),
        cmd(Category::File, "New file", &["secondary-u"], NewFile, ws, true, cx),
        cmd(Category::File, "Rename", &["f2"], Rename, ws, false, cx),
        // View
        cmd(Category::View, "Reload", &["secondary-r"], Reload, ws, true, cx),
        cmd(Category::View, "Toggle preview", &["space"], TogglePreview, ws, true, cx),
        cmd(Category::View, "Quick Look", &["shift-space"], QuickLook, ws, true, cx),
        cmd(Category::View, "Toggle split", &["secondary-\\"], ToggleSplit, ws_modal, true, cx),
        cmd(Category::View, "Toggle tasks", &["secondary-t"], ToggleTasks, ws_tasks, true, cx),
        cmd(Category::View, "Toggle sync panel", &["secondary-y"], ToggleSync, ws_modal, true, cx),
        cmd(Category::View, "Toggle search", &["secondary-f"], ToggleSearch, ws_modal, false, cx),
        cmd(Category::View, "Zoom in", &["secondary-=", "secondary-+"], ZoomIn, ws_tasks, false, cx),
        cmd(Category::View, "Zoom out", &["secondary--"], ZoomOut, ws_tasks, false, cx),
        cmd(Category::View, "Reset zoom", &["secondary-0"], ZoomReset, ws_tasks, false, cx),
        // Window
        cmd(Category::Window, "Toggle fullscreen", &["ctrl-cmd-f", "f11"], ToggleFullscreen, None, true, cx),
        cmd(Category::Window, "Zoom window", &[], Zoom, None, true, cx),
        cmd(Category::Dialogs, "Next item", &["down", "ctrl-n"], ConfigNext, Some("RemoteConfig"), false, cx),
        cmd(Category::Dialogs, "Previous item", &["up", "ctrl-p"], ConfigPrev, Some("RemoteConfig"), false, cx),
        cmd(Category::Dialogs, "Confirm step", &["enter"], ConfigConfirm, Some("RemoteConfig"), false, cx),
        cmd(Category::Dialogs, "Close list or dialog", &["escape"], ConfigCancel, Some("RemoteConfig"), false, cx),
        cmd(Category::Dialogs, "Next field", &["tab"], FocusNext, Some("RemoteConfig"), false, cx),
        cmd(Category::Dialogs, "Previous field", &["shift-tab"], FocusPrev, Some("RemoteConfig"), false, cx),
        cmd(Category::Dialogs, "Accept", &["enter"], ConfirmAccept, Some("Confirm"), false, cx),
        cmd(Category::Dialogs, "Submit prompt", &["enter"], PromptSubmit, Some("Prompt"), false, cx),
        cmd(Category::Dialogs, "Cancel prompt", &["escape"], PromptCancel, Some("Prompt"), false, cx),
        cmd(Category::Dialogs, "Save mount options", &["enter"], MountSave, Some("MountOptions"), false, cx),
        cmd(Category::Dialogs, "Cancel mount options", &["escape"], MountCancel, Some("MountOptions"), false, cx),
        cmd(Category::Dialogs, "Unlock config", &["enter"], UnlockSubmit, Some("Unlock"), false, cx),
        cmd(Category::Dialogs, "Cancel unlock", &["escape"], UnlockCancel, Some("Unlock"), false, cx),
        cmd(Category::Dialogs, "Submit setup", &["enter"], SetupSubmit, Some("Setup"), false, cx),
        cmd(Category::Dialogs, "Commit value", &["enter"], NumberCommit, Some("NumberField"), false, cx),
        cmd(Category::Dialogs, "Run search", &["enter"], SearchSubmit, Some("ExplorerSearch"), false, cx),
        cmd(Category::Dialogs, "Close search", &["escape"], CloseSearch, Some("ExplorerSearch"), false, cx),
        cmd(Category::Dialogs, "Go to typed path", &["enter"], PathSubmit, Some("PathInput"), false, cx),
        cmd(Category::Dialogs, "Cancel path", &["escape"], PathCancel, Some("PathInput"), false, cx),
        cmd(Category::Dialogs, "Close shortcuts", &["escape"], DismissKeybindings, Some("Keybindings"), false, cx),
        // Both `ContextMenu` and `RcMenu` carry this context.
        cmd(Category::Dialogs, "Next menu item", &["down", "ctrl-n"], MenuNext, Some("Menu"), false, cx),
        cmd(Category::Dialogs, "Previous menu item", &["up", "ctrl-p"], MenuPrev, Some("Menu"), false, cx),
        cmd(Category::Dialogs, "Run menu item", &["enter"], MenuConfirm, Some("Menu"), false, cx),
        cmd(Category::Dialogs, "Close menu", &["escape"], MenuCancel, Some("Menu"), false, cx),
        cmd(Category::Dialogs, "Next speed limit", &["right"], ChoiceNext, Some("RcMenu"), false, cx),
        cmd(Category::Dialogs, "Previous speed limit", &["left"], ChoicePrev, Some("RcMenu"), false, cx),
    ];
    // Minimize is a macOS app convention (cmd-m); elsewhere the window manager owns
    // it, so it stays a palette-only command there.
    v.push(if cfg!(target_os = "macos") {
        cmd(Category::Window, "Minimize", &["cmd-m"], Minimize, None, true, cx)
    } else {
        cmd(Category::Window, "Minimize", &[], Minimize, None, true, cx)
    });
    v
}

#[cfg(test)]
mod tests {
    use gpui::KeyContext;

    use super::*;

    #[test]
    fn tasks_dialog_keeps_only_the_shortcuts_that_name_it() {
        let active = |predicate: &str, stack: &[&str]| {
            let stack: Vec<KeyContext> = stack.iter().map(|c| KeyContext::parse(c).unwrap()).collect();
            KeyBindingContextPredicate::parse(predicate).unwrap().depth_of(&stack).is_some()
        };
        let tasks = ["Workspace", "modal Tasks"];
        for shared in [WS_OR_TASKS, LIST_OR_TASKS] {
            assert!(active(shared, &tasks));
            assert!(active(shared, &["Workspace", "Explorer"]));
            assert!(!active(shared, &["Workspace", "modal Confirm"]));
        }
        assert!(!active("Workspace && !modal && !TextInput", &tasks));
    }
}
