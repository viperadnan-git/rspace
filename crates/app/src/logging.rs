//! Process logging: a non-blocking, daily-rotating file plus stderr, filtered by
//! `RUST_LOG` (default `info`). The background writer keeps I/O off the hot path.
//!
//! Verbose timing: `RUST_LOG=rspace_rclone_rc=debug` logs every RC call's
//! duration; `=trace` also includes the per-second job/stats polls.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::{FormatTime, SystemTime};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

/// Returned guard flushes the background writer on drop; hold it for the whole
/// process lifetime. Panics are recorded too (see [`record_panics`]).
pub fn init(logs_dir: &Path) -> Result<WorkerGuard> {
    let file = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("rspace")
        .filename_suffix("log")
        .max_log_files(7)
        .build(logs_dir)
        .context("Couldn\u{2019}t open the log file")?;
    let (writer, guard) = tracing_appender::non_blocking(file);

    // gpui warns on every launch about macOS's system font listing the same face
    // twice; it already skips the duplicate, so only its errors are worth showing.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,gpui_platform_apple::text_system=error"));

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().with_ansi(false).with_writer(writer))
        .with(fmt::layer().with_writer(std::io::stderr))
        .init();
    record_panics(logs_dir);

    Ok(guard)
}

/// Append panics to `panic.log`, besides the default report on stderr, which a
/// Windows release build doesn't have. Written directly: a panic inside a window
/// callback aborts the process before the background writer would flush.
fn record_panics(logs_dir: &Path) {
    let path = logs_dir.join("panic.log");
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        // The same timestamps as the main log.
        let mut at = String::new();
        let _ = SystemTime.format_time(&mut Writer::new(&mut at));
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{at} rspace {}: {info}", env!("CARGO_PKG_VERSION"));
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_recorded() {
        let dir = std::env::temp_dir().join(format!("rspace-panic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        record_panics(&dir);
        let _ = std::panic::catch_unwind(|| panic!("boom"));
        let log = std::fs::read_to_string(dir.join("panic.log")).unwrap();
        assert!(log.contains("boom") && log.contains("logging.rs"), "{log}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
