//! Shared rspace domain: on-disk layout, query cache, settings, sorting.

pub mod cache;
pub mod db;
pub mod mount_config;
pub mod paths;
pub mod settings;
pub mod sort;
pub mod uninstall;

pub use cache::{Lookup, QueryCache};
pub use db::{Db, Opened, RecentFolder, UiState, WindowGeometry};
pub use mount_config::{CacheMode, MountConfig, is_duration, is_size, limit_errors};
pub use paths::{Paths, dir_size, mount_root, mounted_path, mountpoint, set_mount_dir};
pub use settings::{Settings, SettingsStore};
pub use sort::{SortField, SortOrder};
