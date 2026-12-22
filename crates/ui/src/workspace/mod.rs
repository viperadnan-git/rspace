//! `Workspace` behavior and rendering, split by concern.

use super::*;

mod dock;
mod events;
mod init;
mod layout;
pub(crate) mod modal;
mod navigation;
pub(crate) mod os_notifications;
pub(crate) mod pane;
mod remotes;
mod render;
pub(crate) mod settings;
mod split;
mod tabs;
pub(crate) mod toasts;
