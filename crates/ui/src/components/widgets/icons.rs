//! Icon glyph resolution: file/folder icons and the rclone-backend brand map.

use gpui::{Svg, prelude::*, rgb, svg};

use crate::theme::*;

use super::rem;

/// An icon at a fixed size that its row can't squeeze.
pub fn glyph(path: &'static str, size: f32, color: u32) -> Svg {
    svg().path(path).size(rem(size)).flex_shrink_0().text_color(rgb(color))
}

/// Folders in accent, files in muted gray with a glyph for their kind.
pub fn file_icon(name: &str, is_dir: bool) -> impl IntoElement {
    let (path, color) = if is_dir { ("icons/folder.svg", ACCENT_TEXT) } else { (kind_icon(name), FG_MUTED) };
    glyph(path, 15.0, color)
}

fn kind_icon(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "avif" | "bmp" | "tif" | "tiff" | "svg" | "dng"
        | "raw" | "cr2" | "cr3" | "nef" | "arw" => "icons/image.svg",
        "mp4" | "mov" | "m4v" | "mkv" | "avi" | "webm" | "wmv" | "mts" => "icons/video.svg",
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "dmg" | "iso" => "icons/file_archive.svg",
        "txt" | "md" | "markdown" | "rtf" | "pdf" | "doc" | "docx" | "csv" | "json" | "xml" | "yaml" | "yml"
        | "toml" | "log" | "gpx" | "html" | "srt" => "icons/file_text.svg",
        _ => "icons/file.svg",
    }
}

/// Glyph for an rclone backend type, keyed by `RemoteInfo::kind`. Brand icons
/// where available, else a category icon; unknown/new backends fall back to a
/// generic cloud. Add a provider by giving it an arm here.
pub fn remote_icon(kind: &str) -> &'static str {
    match kind {
        "drive" => "icons/drive.svg",
        "dropbox" => "icons/dropbox.svg",
        "googlecloudstorage" => "icons/gcs.svg",
        "b2" => "icons/b2.svg",
        "box" => "icons/box.svg",
        "mega" => "icons/mega.svg",
        "swift" => "icons/swift.svg",
        "yandex" => "icons/yandex.svg",
        "protondrive" => "icons/protondrive.svg",
        "iclouddrive" => "icons/icloud.svg",
        "onedrive" => "icons/onedrive.svg",
        "s3" => "icons/s3.svg",
        "azureblob" | "azurefiles" => "icons/azureblob.svg",
        "googlephotos" => "icons/googlephotos.svg",
        "internetarchive" => "icons/internetarchive.svg",
        "zoho" => "icons/zoho.svg",
        "seafile" => "icons/seafile.svg",
        "mailru" => "icons/mailru.svg",
        "sharefile" => "icons/sharefile.svg",
        "smb" => "icons/smb.svg",
        "pixeldrain" => "icons/image.svg",

        // Local disk / in-process.
        "local" => "icons/hard_drive.svg",
        "memory" => "icons/memory.svg",
        "cache" => "icons/cache.svg",
        // Network protocols (generic WebDAV is just a protocol, not Nextcloud).
        "sftp" | "ftp" | "http" | "hdfs" | "nfs" | "webdav" => "icons/server.svg",
        "nextcloud" => "icons/nextcloud.svg",
        "owncloud" => "icons/owncloud.svg",
        "qingstor" | "oracleobjectstorage" | "storj" | "sia" | "netstorage" => "icons/database.svg",
        "crypt" => "icons/lock.svg",
        "hasher" => "icons/hasher.svg",
        "compress" => "icons/compress.svg",
        "chunker" => "icons/chunker.svg",
        "union" | "combine" => "icons/union.svg",
        "alias" => "icons/alias.svg",

        _ => "icons/cloud.svg",
    }
}

#[cfg(test)]
mod tests {
    use super::kind_icon;

    #[test]
    fn kind_icon_by_extension() {
        assert_eq!(kind_icon("DSC_0412.JPG"), "icons/image.svg");
        assert_eq!(kind_icon("aurora.mp4"), "icons/video.svg");
        assert_eq!(kind_icon("edits.tar.gz"), "icons/file_archive.svg");
        assert_eq!(kind_icon("notes.md"), "icons/file_text.svg");
        assert_eq!(kind_icon("Makefile"), "icons/file.svg");
    }
}
