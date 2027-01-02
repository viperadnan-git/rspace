//! Single source of truth for file operations.
//!
//! Each [`Operation`] declares its label, its ordered argument requirements
//! ([`ArgSpec`]), whether it belongs in the right-click context menu, and how it
//! maps to an rclone rc `(method, params)`. The context menu, command palette,
//! executor, and validation all derive from here — no per-operation param
//! building duplicated elsewhere.

use rspace_core::root_of;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Copy,
    Move,
    Sync,
    Delete,
    Cleanup,
    Rmdir,
    Rmdirs,
    MakeDir,
    Rename,
    CopyUrl,
    SetTier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// An existing file or directory: remote + path (+ `is_dir`). Path-completed.
    SourcePath,
    /// A destination directory: remote + path. Path-completed (dirs only).
    DestDir,
    /// A whole remote (no folder descent), e.g. for remote-level queries.
    Remote,
    /// Free text (no completion), e.g. a new folder or rename name.
    Name,
    /// A web address ([`is_web_url`]), typed in full.
    Url,
}

#[derive(Debug, Clone, Copy)]
pub struct ArgSpec {
    pub kind: ArgKind,
    pub label: &'static str,
}

const fn arg(kind: ArgKind, label: &'static str) -> ArgSpec {
    ArgSpec { kind, label }
}

const TRANSFER_ARGS: &[ArgSpec] = &[arg(ArgKind::SourcePath, "Source"), arg(ArgKind::DestDir, "Destination")];
const DELETE_ARGS: &[ArgSpec] = &[arg(ArgKind::SourcePath, "Target")];
const MKDIR_ARGS: &[ArgSpec] = &[arg(ArgKind::DestDir, "In"), arg(ArgKind::Name, "Folder name")];
const RENAME_ARGS: &[ArgSpec] = &[arg(ArgKind::SourcePath, "Target"), arg(ArgKind::Name, "New name")];
const COPYURL_ARGS: &[ArgSpec] = &[arg(ArgKind::Url, "URL"), arg(ArgKind::DestDir, "Destination")];
const SETTIER_ARGS: &[ArgSpec] = &[arg(ArgKind::SourcePath, "Target"), arg(ArgKind::Name, "Tier")];

#[derive(Debug, Clone)]
pub enum ArgValue {
    Path { remote: String, path: String, is_dir: bool },
    Name(String),
}

/// A `remote:path` that an operation reads or changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub remote: String,
    pub path: String,
    pub is_dir: bool,
}

impl Endpoint {
    fn location(&self) -> String {
        format!("{}:{}", self.remote, self.path)
    }
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Operation::Copy => "Copy",
            Operation::Move => "Move",
            Operation::Sync => "Sync",
            Operation::Delete => "Delete",
            Operation::Cleanup => "Clean Up",
            Operation::Rmdir => "Remove Empty Folder",
            Operation::Rmdirs => "Remove Empty Folders",
            Operation::MakeDir => "New Folder",
            Operation::Rename => "Rename",
            Operation::CopyUrl => "Copy from URL",
            Operation::SetTier => "Set Tier",
        }
    }

    pub fn args(self) -> &'static [ArgSpec] {
        match self {
            Operation::Copy | Operation::Move | Operation::Sync => TRANSFER_ARGS,
            Operation::Delete | Operation::Cleanup | Operation::Rmdir | Operation::Rmdirs => DELETE_ARGS,
            Operation::MakeDir => MKDIR_ARGS,
            Operation::Rename => RENAME_ARGS,
            Operation::CopyUrl => COPYURL_ARGS,
            Operation::SetTier => SETTIER_ARGS,
        }
    }

    /// The backend capability (`operations/fsinfo` feature) it needs, if any.
    pub fn required_feature(self) -> Option<&'static str> {
        match self {
            Operation::Cleanup => Some("CleanUp"),
            Operation::SetTier => Some("SetTier"),
            _ => None,
        }
    }

    /// Removes or destroys data — the UI should confirm before running.
    /// `Sync` is `sync/sync`, which deletes everything at the destination that
    /// isn't in the source.
    pub fn destructive(self) -> bool {
        matches!(self, Operation::Delete | Operation::Cleanup | Operation::Sync | Operation::Rmdir | Operation::Rmdirs)
    }

    pub fn cli_verb(self, is_dir: bool) -> &'static str {
        match (self, is_dir) {
            (Operation::Copy, true) => "copy",
            (Operation::Copy, false) => "copyto",
            (Operation::Move, true) => "move",
            (Operation::Move, false) => "moveto",
            (Operation::Sync, _) => "sync",
            (Operation::Delete, true) => "purge",
            (Operation::Delete, false) => "deletefile",
            (Operation::Cleanup, _) => "cleanup",
            (Operation::Rmdir, _) => "rmdir",
            (Operation::Rmdirs, _) => "rmdirs",
            (Operation::MakeDir, _) => "mkdir",
            (Operation::Rename, true) => "move",
            (Operation::Rename, false) => "moveto",
            (Operation::CopyUrl, _) => "copyurl --auto-filename --no-clobber",
            (Operation::SetTier, _) => "settier",
        }
    }

    /// What running with `args` touches, source first: a transfer ends at the item
    /// it creates, not at the folder picked for it. `None` if `args` don't fit.
    pub fn endpoints(self, args: &[ArgValue]) -> Option<Vec<Endpoint>> {
        let at = |remote: &str, path: String, is_dir| Endpoint { remote: remote.to_string(), path, is_dir };
        Some(match (self, args) {
            (Operation::Copy | Operation::Move, [src, dst]) => {
                let (sr, sp, is_dir) = src.as_path()?;
                let (dr, dd, _) = dst.as_path()?;
                // A whole remote has no name: its contents land in the folder itself.
                let to = if is_root(sp) { dd.to_string() } else { join(dd, &basename(sp)) };
                vec![at(sr, sp.to_string(), is_dir), at(dr, to, is_dir)]
            }
            (Operation::Sync, [src, dst]) => {
                let (sr, sp, _) = src.as_path()?;
                let (dr, dp, _) = dst.as_path()?;
                vec![at(sr, sp.to_string(), true), at(dr, dp.to_string(), true)]
            }
            (Operation::Cleanup, [target]) => {
                let (r, p, is_dir) = target.as_path()?;
                // rclone cleans up a directory (and 500s on a file).
                vec![at(r, if is_dir { p.to_string() } else { split_parent(p).0 }, true)]
            }
            (Operation::Delete | Operation::Rmdir | Operation::Rmdirs, [target])
            | (Operation::SetTier, [target, _])
            | (Operation::CopyUrl, [_, target]) => {
                let (r, p, is_dir) = target.as_path()?;
                vec![at(r, p.to_string(), is_dir)]
            }
            (Operation::MakeDir, [dir, name]) => {
                let (r, p, _) = dir.as_path()?;
                vec![at(r, join(p, name.as_name()?), true)]
            }
            (Operation::Rename, [target, name]) => {
                let (r, p, is_dir) = target.as_path()?;
                vec![at(r, p.to_string(), is_dir), at(r, join(&split_parent(p).0, name.as_name()?), is_dir)]
            }
            _ => return None,
        })
    }

    /// The operands of the equivalent rclone command, after [`Self::cli_verb`].
    pub fn cli_operands(self, args: &[ArgValue]) -> Option<Vec<String>> {
        let mut operands = match (self, args) {
            (Operation::CopyUrl, [text, _]) | (Operation::SetTier, [_, text]) => vec![text.as_name()?.to_string()],
            _ => Vec::new(),
        };
        operands.extend(self.endpoints(args)?.iter().map(Endpoint::location));
        Some(operands)
    }

    /// Build the rclone rc `(method, params)` for `args`, or `None` if `args`
    /// don't satisfy [`Operation::args`] (the single validation point).
    pub fn build(self, args: &[ArgValue]) -> Option<(&'static str, Value)> {
        match self {
            Operation::Copy | Operation::Move => {
                let [src, dst] = args else { return None };
                let (sr, sp, is_dir) = src.as_path()?;
                let (dr, dd, _) = dst.as_path()?;
                let mv = matches!(self, Operation::Move);
                Some(transfer(mv, (&format!("{sr}:"), sp, is_dir), (&format!("{dr}:"), dd)))
            }
            Operation::Sync => {
                let [src, dst] = args else { return None };
                let (sr, sp, _) = src.as_path()?;
                let (dr, dd, _) = dst.as_path()?;
                Some((
                    "sync/sync",
                    json!({ "srcFs": format!("{sr}:{sp}"), "dstFs": format!("{dr}:{dd}"), "createEmptySrcDirs": true }),
                ))
            }
            Operation::Delete => {
                let [target] = args else { return None };
                let (r, p, is_dir) = target.as_path()?;
                Some(if is_dir {
                    ("operations/purge", fs_remote(r, p))
                } else {
                    // Listing-based delete restricted to exactly this file (same reason
                    // as copy: works where NewObject/deletefile can't resolve a path).
                    let (parent, leaf) = split_parent(p);
                    (
                        "operations/delete",
                        json!({ "fs": format!("{r}:{parent}"), "_filter": { "IncludeRule": [only_file(&leaf)] } }),
                    )
                })
            }
            Operation::Cleanup => {
                let ends = self.endpoints(args)?;
                Some(("operations/cleanup", json!({ "fs": ends.first()?.location() })))
            }
            Operation::Rmdir => {
                let [target] = args else { return None };
                let (r, p, _) = target.as_path()?;
                Some(("operations/rmdir", fs_remote(r, p)))
            }
            Operation::Rmdirs => {
                let [target] = args else { return None };
                let (r, p, _) = target.as_path()?;
                Some(("operations/rmdirs", fs_remote(r, p)))
            }
            Operation::MakeDir => {
                let ends = self.endpoints(args)?;
                let dir = ends.first()?;
                Some(("operations/mkdir", fs_remote(&dir.remote, &dir.path)))
            }
            Operation::Rename => {
                let ends = self.endpoints(args)?;
                let [from, to] = ends.as_slice() else { return None };
                Some(if from.is_dir {
                    (
                        "sync/move",
                        json!({ "srcFs": from.location(), "dstFs": to.location(), "createEmptySrcDirs": true, "deleteEmptySrcDirs": true }),
                    )
                } else {
                    // Keeps movefile where its siblings use the listing-based
                    // `only_file` workaround: the sync engine preserves names, so
                    // it cannot express a rename. Renaming therefore still needs
                    // NewObject, and fails where that can't resolve (some WebDAV servers).
                    let (src_fs, src_leaf) = fs_leaf(&from.remote, &from.path);
                    let (dst_fs, dst_leaf) = fs_leaf(&to.remote, &to.path);
                    (
                        "operations/movefile",
                        json!({ "srcFs": src_fs, "srcRemote": src_leaf, "dstFs": dst_fs, "dstRemote": dst_leaf }),
                    )
                })
            }
            Operation::CopyUrl => {
                let [url, dst] = args else { return None };
                let url = url.as_name().filter(|url| is_web_url(url))?;
                let (r, d, _) = dst.as_path()?;
                // `autoFilename` replaces `remote` (still required) with the file's
                // name, so the destination folder belongs in `fs`.
                Some((
                    "operations/copyurl",
                    json!({
                        "url": url,
                        "fs": format!("{r}:{d}"),
                        "remote": "",
                        "autoFilename": true,
                        "noClobber": true,
                    }),
                ))
            }
            Operation::SetTier => {
                let [target, tier] = args else { return None };
                let (r, p, is_dir) = target.as_path()?;
                let tier = tier.as_name()?;
                // `fs` must resolve to a directory (rclone 500s on a file), so a
                // single object goes through settierfile.
                Some(if is_dir {
                    ("operations/settier", json!({ "fs": format!("{r}:{p}"), "tier": tier }))
                } else {
                    let (fs, leaf) = fs_leaf(r, p);
                    ("operations/settierfile", json!({ "fs": fs, "remote": leaf, "tier": tier }))
                })
            }
        }
    }
}

/// Whether `text` is a whole web address that `copyurl` can fetch.
pub fn is_web_url(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["https://", "http://"].iter().find_map(|s| lower.strip_prefix(s)).is_some_and(|rest| {
        !rest.is_empty() && !rest.starts_with(['/', '?', '#', ':']) && !rest.contains(char::is_whitespace)
    })
}

impl ArgValue {
    fn as_path(&self) -> Option<(&str, &str, bool)> {
        match self {
            ArgValue::Path { remote, path, is_dir } => Some((remote, path, *is_dir)),
            ArgValue::Name(_) => None,
        }
    }

    fn as_name(&self) -> Option<&str> {
        match self {
            ArgValue::Name(s) => Some(s),
            ArgValue::Path { .. } => None,
        }
    }
}

/// Read-only query operations: they return data to display rather than running
/// a job. Single source of truth, like [`Operation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoOp {
    Size,
    About,
    Stat,
    PublicLink,
    /// A file's checksum of one hash type, computed by the backend.
    Hash,
}

const SIZE_ARGS: &[ArgSpec] = &[arg(ArgKind::SourcePath, "Target")];
const ABOUT_ARGS: &[ArgSpec] = &[arg(ArgKind::Remote, "Remote")];
const HASH_ARGS: &[ArgSpec] = &[arg(ArgKind::SourcePath, "File"), arg(ArgKind::Name, "Hash type")];

/// Parsed result of an [`InfoOp`]; the UI renders it (humanizing bytes etc.).
#[derive(Debug, Clone)]
pub enum InfoResult {
    Size { count: i64, bytes: i64 },
    Quota { used: Option<i64>, total: Option<i64>, free: Option<i64> },
    Stat { name: String, bytes: i64, is_dir: bool },
    Link(String),
    Hash(String),
}

impl InfoOp {
    pub fn label(self) -> &'static str {
        match self {
            InfoOp::Size => "Size",
            InfoOp::About => "About",
            InfoOp::Stat => "Stat",
            InfoOp::PublicLink => "Public Link",
            InfoOp::Hash => "Checksum",
        }
    }

    pub fn args(self) -> &'static [ArgSpec] {
        match self {
            InfoOp::About => ABOUT_ARGS,
            InfoOp::Hash => HASH_ARGS,
            _ => SIZE_ARGS,
        }
    }

    /// The backend capability (`operations/fsinfo` feature) it needs, if any.
    pub fn required_feature(self) -> Option<&'static str> {
        match self {
            InfoOp::About => Some("About"),
            InfoOp::PublicLink => Some("PublicLink"),
            _ => None,
        }
    }

    pub fn build(self, args: &[ArgValue]) -> Option<(&'static str, Value)> {
        if let (InfoOp::Hash, [target, ArgValue::Name(hash)]) = (self, args) {
            let (r, p, _) = target.as_path()?;
            let mut params = fs_remote(r, p);
            params["hashType"] = hash.as_str().into();
            return Some(("operations/hashsumfile", params));
        }
        let [target] = args else { return None };
        let (r, p, is_dir) = target.as_path()?;
        Some(match self {
            // `fs` must resolve to a directory (rclone 500s on a file), so size a
            // single file by listing its parent restricted to just that entry.
            InfoOp::Size if !is_dir => {
                let (fs, leaf) = fs_leaf(r, p);
                ("operations/size", json!({ "fs": fs, "_filter": { "IncludeRule": [only_file(&leaf)] } }))
            }
            InfoOp::Size => ("operations/size", json!({ "fs": format!("{r}:{p}") })),
            InfoOp::About => ("operations/about", json!({ "fs": format!("{r}:") })),
            InfoOp::Stat => ("operations/stat", fs_remote(r, p)),
            InfoOp::PublicLink => ("operations/publiclink", fs_remote(r, p)),
            InfoOp::Hash => return None,
        })
    }

    pub fn parse(self, v: &Value) -> Option<InfoResult> {
        Some(match self {
            InfoOp::Size => InfoResult::Size {
                count: v.get("count").and_then(Value::as_i64).unwrap_or(0),
                bytes: v.get("bytes").and_then(Value::as_i64).unwrap_or(0),
            },
            InfoOp::About => InfoResult::Quota {
                used: v.get("used").and_then(Value::as_i64),
                total: v.get("total").and_then(Value::as_i64),
                free: v.get("free").and_then(Value::as_i64),
            },
            InfoOp::Stat => {
                let item = v.get("item").filter(|i| !i.is_null())?;
                InfoResult::Stat {
                    name: item.get("Name").and_then(Value::as_str).unwrap_or_default().to_string(),
                    bytes: item.get("Size").and_then(Value::as_i64).unwrap_or(0),
                    is_dir: item.get("IsDir").and_then(Value::as_bool).unwrap_or(false),
                }
            }
            InfoOp::PublicLink => InfoResult::Link(v.get("url")?.as_str()?.to_string()),
            InfoOp::Hash => InfoResult::Hash(v.get("hash")?.as_str().filter(|h| !h.is_empty())?.to_string()),
        })
    }
}

pub(crate) fn basename(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

// Paths are `/`-separated and relative to the remote's root. A leading `/`
// (or a drive, `C:/`, on Windows) makes one absolute (rclone's `remote:/abs`), the
// way to reach anywhere on a `local` remote, whose root is rcd's working directory.

/// The parent directory: at a root (see [`root_of`]), that root.
pub fn parent_of(path: &str) -> &str {
    let root = root_of(path).len();
    let parent = path[root..].rfind('/').unwrap_or(0);
    &path[..root + parent]
}

/// `(parent, name)`; see [`parent_of`] for the parent at either root.
pub fn split_parent(path: &str) -> (String, String) {
    let name = path.rsplit('/').next().unwrap_or(path);
    (parent_of(path).to_string(), name.to_string())
}

/// Join a directory and a name (no doubled slash at either root).
pub fn join(dir: &str, name: &str) -> String {
    match dir {
        "" => name.to_string(),
        d if d.ends_with('/') => format!("{d}{name}"),
        d => format!("{d}/{name}"),
    }
}

/// The rc call copying (or moving) `path` from fs root `src` into the folder
/// `dst_dir` on fs root `dst`, keeping its name (paste semantics). A root is
/// `"remote:"`, or `""` for a local path. A single file goes through the sync
/// engine restricted to it by [`only_file`], so it resolves by listing its
/// parent: that works on backends whose NewObject can't resolve a path
/// (some WebDAV servers), where `operations/copyfile` fails.
pub(crate) fn transfer(
    mv: bool,
    (src, path, is_dir): (&str, &str, bool),
    (dst, dst_dir): (&str, &str),
) -> (&'static str, Value) {
    let method = if mv { "sync/move" } else { "sync/copy" };
    if is_dir {
        let dst_path = join(dst_dir, &basename(path));
        let params = json!({
            "srcFs": format!("{src}{path}"),
            "dstFs": format!("{dst}{dst_path}"),
            "createEmptySrcDirs": true,
            "deleteEmptySrcDirs": mv,
        });
        (method, params)
    } else {
        let (parent, leaf) = split_parent(path);
        let params = json!({
            "srcFs": format!("{src}{parent}"),
            "dstFs": format!("{dst}{dst_dir}"),
            "_filter": { "IncludeRule": [only_file(&leaf)] },
        });
        (method, params)
    }
}

/// Whether `path` is a root (the remote's, or an absolute one): nothing above.
pub fn is_root(path: &str) -> bool {
    path == root_of(path)
}

/// rclone's `(fs, remote)` pair for `remote:path`, for calls that take them
/// separately. `remote` is always joined *under* `fs`, so an absolute path
/// must root the fs at its own root instead.
pub(crate) fn fs_split(remote: &str, path: &str) -> (String, String) {
    let root = root_of(path);
    (format!("{remote}:{root}"), path[root.len()..].to_string())
}

/// The `{fs, remote}` params addressing `remote:path` (see [`fs_split`]).
pub(crate) fn fs_remote(remote: &str, path: &str) -> Value {
    let (fs, rel) = fs_split(remote, path);
    json!({ "fs": fs, "remote": rel })
}

/// Address a single file object the way rclone's own `NewFsFile` does: the fs is
/// the file's parent directory and the remote is the leaf name. Pure split.
pub(crate) fn fs_leaf(remote: &str, path: &str) -> (String, String) {
    let (parent, leaf) = split_parent(path);
    (format!("{remote}:{parent}"), leaf)
}

/// An `IncludeRule` matching exactly `leaf` at the fs root (anchored, glob chars
/// escaped) — lets the sync engine resolve a single file by listing, for backends
/// whose `NewObject` can't resolve a path (some WebDAV servers). See the `glob_escape` test.
pub(crate) fn only_file(leaf: &str) -> String {
    let mut out = String::with_capacity(leaf.len() + 1);
    out.push('/');
    for c in leaf.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '{' | '}' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_escape() {
        assert_eq!(only_file("movie.mp4"), "/movie.mp4");
        assert_eq!(only_file("a[1].txt"), "/a\\[1\\].txt");
        assert_eq!(only_file("b*?{x}.mkv"), "/b\\*\\?\\{x\\}.mkv");
        assert_eq!(only_file("back\\slash"), "/back\\\\slash");
    }

    #[test]
    fn commands_name_what_is_really_touched() {
        let path = |path: &str, is_dir| ArgValue::Path { remote: "r".into(), path: path.into(), is_dir };
        let name = |s: &str| ArgValue::Name(s.into());
        let cases = [
            (Operation::Copy, vec![path("x/a.txt", false), path("y", true)], "copyto r:x/a.txt r:y/a.txt"),
            (Operation::Move, vec![path("x/d", true), path("", true)], "move r:x/d r:d"),
            (Operation::Copy, vec![path("", true), path("y", true)], "copy r: r:y"),
            (Operation::Sync, vec![path("x", true), path("y", true)], "sync r:x r:y"),
            (Operation::Rename, vec![path("x/a", false), name("b")], "moveto r:x/a r:x/b"),
            (Operation::MakeDir, vec![path("x", true), name("new")], "mkdir r:x/new"),
            (Operation::Delete, vec![path("x/a", false)], "deletefile r:x/a"),
            (Operation::Cleanup, vec![path("x/a", false)], "cleanup r:x"),
            (Operation::SetTier, vec![path("x/a", false), name("Cool")], "settier Cool r:x/a"),
        ];
        for (op, args, command) in cases {
            let is_dir = op.endpoints(&args).unwrap()[0].is_dir;
            assert_eq!(format!("{} {}", op.cli_verb(is_dir), op.cli_operands(&args).unwrap().join(" ")), command);
        }
    }

    #[test]
    fn copy_url_takes_only_web_addresses() {
        let build = |url: &str| {
            let dir = ArgValue::Path { remote: "r".into(), path: "d".into(), is_dir: true };
            Operation::CopyUrl.build(&[ArgValue::Name(url.into()), dir])
        };
        for url in ["https://x.com/a.zip", "HTTP://nas.local:80/f?x=1", "https://[::1]/f"] {
            assert!(build(url).is_some(), "{url}");
        }
        for url in ["", "https://", "x.com/a.zip", "ftp://x.com/a", "https:///a", "https://x.com/a b"] {
            assert!(build(url).is_none(), "{url}");
        }
    }

    #[test]
    fn fs_leaf_splits_parent() {
        assert_eq!(fs_leaf("r", "dir/file.txt"), ("r:dir".into(), "file.txt".into()));
        assert_eq!(fs_leaf("r", "file.txt"), ("r:".into(), "file.txt".into()));
    }
}

#[cfg(test)]
mod path_tests {
    use super::{fs_leaf, fs_split, is_root, join, parent_of, split_parent};

    #[test]
    fn join_handles_root() {
        assert_eq!(join("", "a"), "a");
        assert_eq!(join("a/b", "c"), "a/b/c");
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/a", "b"), "/a/b");
    }

    #[test]
    fn absolute_paths_keep_their_root() {
        assert_eq!(parent_of("/Volumes"), "/");
        assert_eq!(parent_of("/Volumes/X"), "/Volumes");
        assert_eq!(parent_of("a"), "");
        assert_eq!(split_parent("/x"), ("/".to_string(), "x".to_string()));
        assert_eq!(fs_leaf("loc", "/x"), ("loc:/".into(), "x".into()));
        assert_eq!(fs_split("loc", "/Volumes/X"), ("loc:/".into(), "Volumes/X".into()));
        assert_eq!(fs_split("loc", "/"), ("loc:/".into(), String::new()));
        assert_eq!(fs_split("loc", "a/b"), ("loc:".into(), "a/b".into()));
        assert!(is_root("/") && is_root("") && !is_root("/x") && !is_root("x"));
    }

    #[test]
    #[cfg(windows)]
    fn a_drive_is_an_absolute_root() {
        assert_eq!(parent_of("C:/Users"), "C:/");
        assert_eq!(parent_of("C:/Users/X"), "C:/Users");
        assert_eq!(fs_leaf("loc", "C:/x"), ("loc:C:/".into(), "x".into()));
        assert_eq!(fs_split("loc", "C:/Users/X"), ("loc:C:/".into(), "Users/X".into()));
        assert!(is_root("C:/") && !is_root("C:/x"));
        assert_eq!(fs_split("loc", "ab:/x"), ("loc:".into(), "ab:/x".into()), "not a drive");
    }

    #[test]
    fn split_parent_splits_last_slash() {
        assert_eq!(split_parent("a/b/c"), ("a/b".to_string(), "c".to_string()));
        assert_eq!(split_parent("a"), (String::new(), "a".to_string()));
        assert_eq!(split_parent(""), (String::new(), String::new()));
    }
}
