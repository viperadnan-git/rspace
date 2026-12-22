//! rclone integration: binary detection, `rclone rcd` lifecycle, RC API client.

pub mod client;
pub mod daemon;
pub mod detect;
pub mod mount;
pub mod obscure;
pub mod ops;
mod proc;
mod rename;
pub mod service;
pub mod sync;

pub use client::{
    ConfigPaths, ConfigStep, Entry, FsInfo, JobStatus, Matcher, OptionExample, Provider, RcClient, RcError, RemoteInfo,
    RemoteOption, Stats, Transfer,
};
pub use daemon::{Daemon, DaemonError, reap_orphan};
pub use detect::{INSTALL_URL, MIN_VERSION, NotFound, Rclone, check_path, detect, from_path, too_old};
pub use mount::{MountError, MountOp, reap_orphans as reap_mount_orphans};
pub use ops::{
    ArgKind, ArgSpec, ArgValue, Endpoint, InfoOp, InfoResult, Operation, is_root, is_web_url, join, parent_of,
    split_parent,
};
pub use rename::name_problem;
pub use rspace_core::{CacheMode, MountConfig};
pub use service::{Service, ServiceError, TransferMode};
pub use sync::{DiffEntry, DiffState, SyncMode};
