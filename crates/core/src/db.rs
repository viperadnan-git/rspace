//! App-internal SQLite state, split across two files by lifecycle:
//! `data/rspace.db` (kept: layout state + pinned remotes) and
//! `cache/history.db` (disposable: recent folders, command usage;
//! wiped by [`Db::clear_history`]). Preferences live in `settings.json`.
//! All access is best-effort — failures swallow and reads default.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

/// Machine-managed layout state (not user-edited). Persisted as one JSON row.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiState {
    pub sidebar_width: Option<f32>,
    /// The right (preview) dock's width.
    pub preview_width: Option<f32>,
    pub col_date_width: Option<f32>,
    pub col_size_width: Option<f32>,
    /// Main-window geometry when last moved or resized; `None` = default.
    pub window: Option<WindowGeometry>,
}

/// Window position and size in logical px; `maximized` keeps these as the
/// restore size.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

/// Visits kept in history; Home shows the newest few.
const RECENT_FOLDERS_KEPT: i64 = 100;

/// A visited folder, `path` relative to the remote's top level (`""`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecentFolder {
    pub remote: String,
    pub path: String,
    pub opened: Opened,
}

/// When a folder was last opened, split in local time by SQLite (which knows
/// the zone) so labels need no date library.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opened {
    pub secs_ago: i64,
    /// Local calendar days back: 0 = today.
    pub days_ago: i64,
    /// 0 = Sunday.
    pub weekday: u8,
    pub month: u8,
    pub day: u8,
}

impl Opened {
    /// "Just now", "5 min ago", "3 hr ago", "Yesterday", "Tue", "Dec 2".
    pub fn label(&self) -> String {
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        match (self.secs_ago, self.days_ago) {
            (s, _) if s < 60 => "Just now".into(),
            (s, _) if s < 3600 => format!("{} min ago", s / 60),
            (s, 0) => format!("{} hr ago", s / 3600),
            (_, 1) => "Yesterday".into(),
            (_, d) if d < 7 => DAYS.get(self.weekday as usize).copied().unwrap_or_default().into(),
            _ => {
                format!("{} {}", MONTHS.get(self.month.wrapping_sub(1) as usize).copied().unwrap_or_default(), self.day)
            }
        }
    }
}

/// Handle to the app-state databases. Cloneable; clones share the connections.
#[derive(Clone)]
pub struct Db {
    data: Arc<Mutex<Connection>>,
    cache: Arc<Mutex<Connection>>,
}

impl Db {
    /// Open the kept-data and disposable-cache databases, creating them if
    /// needed. Infallible: a file that won't open falls back to in-memory so a
    /// bad disk state degrades history rather than blocking app launch.
    pub fn open(data_path: &Path, cache_path: &Path) -> Self {
        Self {
            data: Arc::new(Mutex::new(open_or_memory(data_path, Self::init_data))),
            cache: Arc::new(Mutex::new(open_or_memory(cache_path, Self::init_cache))),
        }
    }

    fn init_data(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS kv (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS pinned (
                 name     TEXT PRIMARY KEY,
                 position INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS mount_config (
                 name   TEXT PRIMARY KEY,
                 config TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS mount_at_startup (
                 name TEXT PRIMARY KEY
             );
             CREATE TABLE IF NOT EXISTS mount_path (
                 name TEXT PRIMARY KEY,
                 path TEXT NOT NULL
             );",
        )
    }

    fn init_cache(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(
            "DROP TABLE IF EXISTS remote_usage;
             CREATE TABLE IF NOT EXISTS folder_visits (
                 remote    TEXT NOT NULL,
                 path      TEXT NOT NULL,
                 last_used INTEGER NOT NULL,
                 PRIMARY KEY (remote, path)
             );
             CREATE TABLE IF NOT EXISTS command_usage (
                 command   TEXT PRIMARY KEY,
                 count     INTEGER NOT NULL,
                 last_used INTEGER NOT NULL
             );",
        )
    }

    /// Empty the disposable history (recent folders + command usage).
    ///
    /// In WAL mode VACUUM writes its rewrite into the `-wal` sidecar, which is
    /// never truncated while the connection stays open — so the checkpoint is
    /// what actually reclaims the space.
    pub fn clear_history(&self) {
        let conn = self.cache.lock().unwrap();
        let _ = conn.execute_batch(
            "DELETE FROM folder_visits; DELETE FROM command_usage;
             VACUUM;
             PRAGMA wal_checkpoint(TRUNCATE);",
        );
    }

    /// Layout state, or the default if nothing has been stored yet.
    pub fn load_ui(&self) -> UiState {
        let conn = self.data.lock().unwrap();
        conn.query_row("SELECT value FROM kv WHERE key = 'ui_state'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_ui(&self, ui: &UiState) {
        let Ok(json) = serde_json::to_string(ui) else {
            return;
        };
        let conn = self.data.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO kv (key, value) VALUES ('ui_state', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [json],
        );
    }

    pub fn load_pinned(&self) -> Vec<String> {
        let conn = self.data.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT name FROM pinned ORDER BY position") else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn save_pinned(&self, names: &[String]) {
        let mut conn = self.data.lock().unwrap();
        let Ok(tx) = conn.transaction() else {
            return;
        };
        let _ = tx.execute("DELETE FROM pinned", []);
        for (i, name) in names.iter().enumerate() {
            let _ = tx.execute("INSERT INTO pinned (name, position) VALUES (?1, ?2)", params![name, i as i64]);
        }
        let _ = tx.commit();
    }

    /// Per-remote mount config as opaque JSON `(name, config)`; the UI owns the
    /// shape. Returned for all remotes so the UI can cache them at startup.
    /// The rows of a two-text-column query; empty on error.
    fn load_pairs(&self, sql: &str) -> Vec<(String, String)> {
        let conn = self.data.lock().unwrap();
        let Ok(mut stmt) = conn.prepare(sql) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn load_mount_configs(&self) -> Vec<(String, String)> {
        self.load_pairs("SELECT name, config FROM mount_config")
    }

    pub fn save_mount_config(&self, name: &str, config: &str) {
        let conn = self.data.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO mount_config (name, config) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET config = excluded.config",
            params![name, config],
        );
    }

    /// Remotes mounted when rspace starts.
    pub fn load_mount_at_startup(&self) -> Vec<String> {
        let conn = self.data.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT name FROM mount_at_startup") else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn set_mount_at_startup(&self, name: &str, on: bool) {
        let conn = self.data.lock().unwrap();
        let sql = if on {
            "INSERT OR IGNORE INTO mount_at_startup (name) VALUES (?1)"
        } else {
            "DELETE FROM mount_at_startup WHERE name = ?1"
        };
        let _ = conn.execute(sql, [name]);
    }

    /// Remotes with a mount folder of their own, as `(name, path)`.
    pub fn load_mount_paths(&self) -> Vec<(String, String)> {
        self.load_pairs("SELECT name, path FROM mount_path")
    }

    /// Set `name`'s own mount folder; `None` goes back to the default.
    pub fn set_mount_path(&self, name: &str, path: Option<&str>) {
        let conn = self.data.lock().unwrap();
        let _ = match path {
            Some(path) => conn.execute(
                "INSERT INTO mount_path (name, path) VALUES (?1, ?2)
                 ON CONFLICT(name) DO UPDATE SET path = excluded.path",
                params![name, path],
            ),
            None => conn.execute("DELETE FROM mount_path WHERE name = ?1", [name]),
        };
    }

    /// Drop what is kept about a deleted remote's mount.
    pub fn forget_mount(&self, name: &str) {
        let conn = self.data.lock().unwrap();
        let _ = conn.execute("DELETE FROM mount_config WHERE name = ?1", [name]);
        let _ = conn.execute("DELETE FROM mount_at_startup WHERE name = ?1", [name]);
        let _ = conn.execute("DELETE FROM mount_path WHERE name = ?1", [name]);
    }

    /// Move what is kept about remote `old` to its new name, replacing anything
    /// left from an earlier remote of that name.
    pub fn rename_remote(&self, old: &str, new: &str) {
        let rename = |conn: &Mutex<Connection>, tables: &[(&str, &str)]| {
            let mut conn = conn.lock().unwrap();
            let Ok(tx) = conn.transaction() else { return };
            for (table, column) in tables {
                let _ = tx.execute(&format!("DELETE FROM {table} WHERE {column} = ?1"), [new]);
                let _ = tx.execute(&format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"), [old, new]);
            }
            let _ = tx.commit();
        };
        rename(
            &self.data,
            &[("pinned", "name"), ("mount_config", "name"), ("mount_at_startup", "name"), ("mount_path", "name")],
        );
        rename(&self.cache, &[("folder_visits", "remote")]);
    }

    /// Record a visit to `path` on `remote` (`""` = its top level). Drops the
    /// folder's recorded ancestors, so browsing down to a folder leaves that
    /// folder rather than every step on the way.
    pub fn record_folder(&self, remote: &str, path: &str) {
        let mut conn = self.cache.lock().unwrap();
        // One transaction: a single disk sync per visit, not three.
        let Ok(tx) = conn.transaction() else { return };
        // Delete then insert, so rowid order is visit order even within a second.
        let _ = tx.execute(
            "DELETE FROM folder_visits WHERE remote = ?1
                 AND (path = ?2 OR path = '' OR substr(?2, 1, length(path) + 1) = path || '/')",
            params![remote, path],
        );
        let _ = tx.execute(
            "INSERT INTO folder_visits (remote, path, last_used) VALUES (?1, ?2, unixepoch())",
            params![remote, path],
        );
        let _ = tx.execute(
            "DELETE FROM folder_visits WHERE rowid <=
                 (SELECT rowid FROM folder_visits ORDER BY rowid DESC LIMIT 1 OFFSET ?1)",
            [RECENT_FOLDERS_KEPT],
        );
        let _ = tx.commit();
    }

    /// Visited folders, newest first.
    pub fn recent_folders(&self, limit: usize) -> Vec<RecentFolder> {
        let conn = self.cache.lock().unwrap();
        let Ok(mut stmt) = conn.prepare(
            "SELECT remote, path, unixepoch() - last_used,
                 CAST(round(julianday('now', 'localtime', 'start of day')
                     - julianday(last_used, 'unixepoch', 'localtime', 'start of day')) AS INTEGER),
                 CAST(strftime('%w', last_used, 'unixepoch', 'localtime') AS INTEGER),
                 CAST(strftime('%m', last_used, 'unixepoch', 'localtime') AS INTEGER),
                 CAST(strftime('%d', last_used, 'unixepoch', 'localtime') AS INTEGER)
             FROM folder_visits ORDER BY rowid DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([limit as i64], |r| {
            Ok(RecentFolder {
                remote: r.get(0)?,
                path: r.get(1)?,
                opened: Opened {
                    secs_ago: r.get(2)?,
                    days_ago: r.get(3)?,
                    weekday: r.get(4)?,
                    month: r.get(5)?,
                    day: r.get(6)?,
                },
            })
        }) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }

    pub fn clear_recent_folders(&self) {
        let _ = self.cache.lock().unwrap().execute("DELETE FROM folder_visits", []);
    }

    pub fn record_command(&self, command: &str) {
        let conn = self.cache.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO command_usage (command, count, last_used) VALUES (?1, 1, unixepoch())
             ON CONFLICT(command) DO UPDATE SET count = count + 1, last_used = unixepoch()",
            params![command],
        );
    }

    /// Command keys ordered most-used first (count, then recency) — the palette
    /// builds a rank map from this to float used commands up.
    pub fn command_rank(&self) -> Vec<String> {
        let conn = self.cache.lock().unwrap();
        let Ok(mut stmt) = conn.prepare("SELECT command FROM command_usage ORDER BY count DESC, last_used DESC") else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.flatten().collect()
    }
}

/// Open a SQLite file (creating its parent), in WAL mode for concurrent reads.
fn open_conn(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    Ok(conn)
}

/// Open + init a SQLite file, falling back to an in-memory database on failure.
fn open_or_memory(path: &Path, init: fn(&Connection) -> rusqlite::Result<()>) -> Connection {
    let opened = open_conn(path).and_then(|c| init(&c).map(|()| c));
    match opened {
        Ok(conn) => conn,
        Err(e) => {
            tracing::error!(path = %path.display(), error = %e, "db open failed; using in-memory");
            let conn = Connection::open_in_memory().expect("in-memory sqlite");
            let _ = init(&conn);
            conn
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Db {
        let data = Connection::open_in_memory().unwrap();
        Db::init_data(&data).unwrap();
        let cache = Connection::open_in_memory().unwrap();
        Db::init_cache(&cache).unwrap();
        Db { data: Arc::new(Mutex::new(data)), cache: Arc::new(Mutex::new(cache)) }
    }

    #[test]
    fn ui_state_defaults_when_absent() {
        let db = memory();
        let ui = db.load_ui();
        assert_eq!(ui.preview_width, None);
        assert_eq!(ui.sidebar_width, None);
    }

    #[test]
    fn ui_state_roundtrips() {
        let db = memory();
        let ui = UiState { sidebar_width: Some(220.0), preview_width: Some(320.0), ..Default::default() };
        db.save_ui(&ui);
        let got = db.load_ui();
        assert_eq!(got.sidebar_width, Some(220.0));
        assert_eq!(got.preview_width, Some(320.0));
    }

    #[test]
    fn recent_folders_newest_first_and_drop_ancestors() {
        let db = memory();
        db.record_folder("g", "");
        db.record_folder("g", "Photos");
        db.record_folder("g", "Photos/2026");
        db.record_folder("n", "backup");
        db.record_folder("g", "Photography"); // a sibling, not a descendant of Photos
        let got: Vec<_> = db.recent_folders(10).into_iter().map(|f| format!("{}:{}", f.remote, f.path)).collect();
        assert_eq!(got, ["g:Photography", "n:backup", "g:Photos/2026"]);
        db.record_folder("g", "Photos/2026"); // revisit moves it to the top
        assert_eq!(db.recent_folders(1)[0].path, "Photos/2026");
        db.clear_recent_folders();
        assert!(db.recent_folders(10).is_empty());
    }

    #[test]
    fn opened_labels() {
        let at = |secs_ago, days_ago| Opened { secs_ago, days_ago, weekday: 2, month: 12, day: 2 };
        assert_eq!(at(5, 0).label(), "Just now");
        assert_eq!(at(150, 0).label(), "2 min ago");
        assert_eq!(at(7300, 0).label(), "2 hr ago");
        assert_eq!(at(7300, 1).label(), "Yesterday");
        assert_eq!(at(300_000, 3).label(), "Tue");
        assert_eq!(at(900_000, 12).label(), "Dec 2");
    }

    #[test]
    fn command_rank_orders_by_count() {
        let db = memory();
        db.record_command("Copy");
        db.record_command("Sync");
        db.record_command("Copy");
        let rank = db.command_rank();
        assert_eq!(rank.first().map(String::as_str), Some("Copy"));
    }

    #[test]
    fn clear_history_keeps_pinned_and_ui() {
        let db = memory();
        db.save_pinned(&["gdrive".into()]);
        db.save_ui(&UiState { preview_width: Some(320.0), ..Default::default() });
        db.record_folder("a", "");
        db.record_command("Copy");
        db.clear_history();
        assert!(db.recent_folders(10).is_empty());
        assert!(db.command_rank().is_empty());
        assert_eq!(db.load_pinned(), vec!["gdrive".to_string()]);
        assert_eq!(db.load_ui().preview_width, Some(320.0));
    }

    #[test]
    fn forget_mount_drops_what_is_kept() {
        let db = memory();
        for name in ["a", "b"] {
            db.save_mount_config(name, "{}");
            db.set_mount_at_startup(name, true);
            db.set_mount_path(name, Some("/mnt/x"));
        }
        db.set_mount_at_startup("b", true);
        db.forget_mount("a");
        assert_eq!(db.load_mount_configs(), vec![("b".to_string(), "{}".to_string())]);
        assert_eq!(db.load_mount_at_startup(), vec!["b".to_string()]);
        assert_eq!(db.load_mount_paths(), vec![("b".to_string(), "/mnt/x".to_string())]);
        db.set_mount_path("b", None);
        assert!(db.load_mount_paths().is_empty());
        db.set_mount_at_startup("b", false);
        assert!(db.load_mount_at_startup().is_empty());
    }

    #[test]
    fn rename_remote_moves_everything_kept() {
        let db = memory();
        db.save_pinned(&["a".into(), "old".into(), "b".into()]);
        db.save_mount_config("old", "{}");
        db.set_mount_at_startup("old", true);
        db.record_folder("old", "Photos");
        db.set_mount_path("new", Some("/left/over"));
        db.rename_remote("old", "new");
        assert_eq!(db.load_pinned(), ["a", "new", "b"]);
        assert_eq!(db.load_mount_configs(), [("new".to_string(), "{}".to_string())]);
        assert_eq!(db.load_mount_at_startup(), ["new"]);
        assert!(db.load_mount_paths().is_empty(), "an earlier remote's folder isn't inherited");
        assert_eq!(db.recent_folders(10)[0].remote, "new");
    }

    #[test]
    fn pinned_roundtrips_in_order() {
        let db = memory();
        assert!(db.load_pinned().is_empty());
        db.save_pinned(&["gdrive".into(), "s3".into(), "box".into()]);
        assert_eq!(db.load_pinned(), vec!["gdrive".to_string(), "s3".into(), "box".into()]);
        // Replace-all semantics + reordering.
        db.save_pinned(&["s3".into(), "gdrive".into()]);
        assert_eq!(db.load_pinned(), vec!["s3".to_string(), "gdrive".into()]);
    }

    #[test]
    fn save_ui_overwrites() {
        let db = memory();
        db.save_ui(&UiState { preview_width: Some(420.0), ..Default::default() });
        db.save_ui(&UiState { preview_width: Some(300.0), ..Default::default() });
        assert_eq!(db.load_ui().preview_width, Some(300.0));
    }
}
