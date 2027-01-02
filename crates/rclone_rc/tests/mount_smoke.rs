//! Mounts served by the daemon, against a real rclone: errors come back
//! directly, outside changes show once refreshed, a busy mount refuses to go, an external unmount is noticed,
//! uploads are reported, mounts survive a daemon restart or crash but not shutdown.
//! Ignored by default; needs NFS (macOS) or FUSE (Linux).
#![cfg(unix)]

use std::path::Path;
use std::time::Duration;

use rspace_rclone_rc::{Daemon, MountConfig, MountOp, Service, ServiceError, detect};

fn mounted(mp: &Path) -> bool {
    let out = std::process::Command::new("mount").output().unwrap();
    String::from_utf8_lossy(&out.stdout).contains(&format!(" on {} ", mp.display()))
}

/// Force-unmounts on drop, before the temp dir is removed: a failed assert
/// would otherwise leave a mount whose server is gone, hanging the cleanup.
struct ForceUnmount(std::path::PathBuf);

impl Drop for ForceUnmount {
    fn drop(&mut self) {
        if mounted(&self.0) {
            let force: &[&str] = if cfg!(target_os = "macos") { &["umount", "-f"] } else { &["fusermount", "-uz"] };
            let _ = std::process::Command::new(force[0]).args(&force[1..]).arg(&self.0).status();
        }
    }
}

async fn eventually(secs: u64, check: impl Fn() -> bool) {
    for _ in 0..secs * 5 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("condition not met within {secs}s");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn mounts_live_in_the_daemon() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let data = root.join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("hello.txt"), b"hi").unwrap();
    std::fs::create_dir(data.join("sub")).unwrap();
    // Old folder mtimes, as a cloud remote's folders have: macOS's NFS client
    // caches those longest.
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let backdate = || {
        for dir in [&data, &data.join("sub")] {
            std::fs::File::open(dir).unwrap().set_modified(old).unwrap();
        }
    };
    backdate();
    // Default folders live here; rspace makes and removes them.
    rspace_core::set_mount_dir(Some(root.join("mnt")));
    let mp = root.join("mnt").join("src");
    let _guard = ForceUnmount(mp.clone());

    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    unsafe {
        std::env::set_var("RCLONE_CONFIG_SRC_TYPE", "alias");
        std::env::set_var("RCLONE_CONFIG_SRC_REMOTE", &data);
    }
    let daemon = Daemon::start(rclone.path.clone(), root.join("rcd.pid"), root.join("rclone.log"), None, None)
        .await
        .expect("daemon");
    let service = Service::from_daemon(tokio::runtime::Handle::current(), daemon);
    let op =
        |op, remote: &str| service.mount_op(op, remote.into(), root.join("mnt").join(remote), MountConfig::default());
    let mount = || op(MountOp::Mount, "src");

    // A bad remote fails at once with rclone's reason, leaving no folder.
    let (bad, mounted_after) = op(MountOp::Mount, "nope").await;
    assert!(!mounted_after);
    let Err(ServiceError::Mount(e)) = bad else { panic!("expected a mount error, got {bad:?}") };
    assert_eq!(e.to_string(), "Couldn\u{2019}t mount nope");
    assert!(e.detail().is_some_and(|d| d.contains("didn't find section")));
    assert!(!root.join("mnt").join("nope").exists());

    mount().await.0.unwrap();
    assert!(mounted(&mp) && service.is_mounted("src"));
    assert_eq!(std::fs::read(mp.join("hello.txt")).unwrap(), b"hi");
    mount().await.0.expect("mounting again is a no-op");

    // Changes made past the mount (rspace's own ops) show once refreshed,
    // without waiting out the VFS directory cache.
    // Folder mtimes are put back, as cloud backends (Google Drive, S3) leave
    // them when a child is added: macOS's NFS client re-reads a folder only
    // when its mtime moves.
    assert_eq!(std::fs::read_dir(mp.join("sub")).unwrap().count(), 0);
    std::fs::write(data.join("outside.txt"), b"o").unwrap();
    std::fs::write(data.join("sub").join("inner.txt"), b"i").unwrap();
    backdate();
    service.refresh_mounts(&[("src".into(), String::new()), ("src".into(), "sub".into())]);
    // Listings, as Finder reads them, and lookups by name.
    let lists = |dir: &Path, name: &str| std::fs::read_dir(dir).unwrap().any(|e| e.unwrap().file_name() == name);
    eventually(5, || lists(&mp, "outside.txt") && lists(&mp.join("sub"), "inner.txt")).await;
    assert!(mp.join("sub").join("inner.txt").exists());

    // A write is queued for upload (write-back delay) and reported. rclone
    // queues it on FUSE's release, which the kernel sends after close returns.
    std::fs::write(mp.join("new.txt"), b"x").unwrap();
    let pending = || tokio::task::block_in_place(|| service.pending_uploads_blocking());
    eventually(4, || pending() == [("src".to_string(), 1)]).await;

    // Busy: an open file keeps it mounted, never forced.
    let open = std::fs::File::open(mp.join("hello.txt")).unwrap();
    let (busy, still_mounted) = op(MountOp::Unmount, "src").await;
    assert!(busy.is_err() && still_mounted && mounted(&mp));
    // A remount refused as busy leaves the mount as it was.
    let (busy, still_mounted) = op(MountOp::Remount, "src").await;
    assert!(busy.is_err() && still_mounted && mounted(&mp));
    drop(open);

    // Survives a daemon restart.
    assert!(service.restart_daemon().await.unwrap().is_empty());
    assert!(mounted(&mp));
    assert_eq!(std::fs::read(mp.join("hello.txt")).unwrap(), b"hi");
    eventually(10, || data.join("new.txt").exists()).await;

    // Unmounted outside rspace (Finder eject, or an unmount finishing after its
    // timeout): it is forgotten, folder included, and a mount after that is fresh.
    assert!(service.drop_gone_mounts().await.is_empty(), "a live mount stays");
    let external: &[&str] = if cfg!(target_os = "macos") { &["umount"] } else { &["fusermount", "-u"] };
    let status = std::process::Command::new(external[0]).args(&external[1..]).arg(&mp).status().unwrap();
    assert!(status.success());
    assert_eq!(service.drop_gone_mounts().await, ["src"]);
    assert!(!service.is_mounted("src") && !mp.exists());
    mount().await.0.unwrap();
    assert!(mounted(&mp));
    op(MountOp::Unmount, "src").await.0.unwrap();
    assert!(!mounted(&mp) && !mp.exists(), "unmounted and its folder removed");
    assert!(!service.is_mounted("src"));

    // A folder the user chose is kept after unmounting.
    let chosen = root.join("chosen");
    std::fs::create_dir(&chosen).unwrap();
    let _chosen_guard = ForceUnmount(chosen.clone());
    let at_chosen = |op| service.mount_op(op, "src".into(), chosen.clone(), MountConfig::default());
    at_chosen(MountOp::Mount).await.0.unwrap();
    assert!(mounted(&chosen));
    at_chosen(MountOp::Unmount).await.0.unwrap();
    assert!(!mounted(&chosen) && chosen.exists(), "unmounted, its folder kept");

    // A crashed daemon is noticed, and a restart brings its mount back.
    mount().await.0.unwrap();
    assert!(!service.daemon_crashed().await);
    let pid = std::fs::read_to_string(root.join("rcd.pid")).unwrap();
    std::process::Command::new("kill").args(["-9", pid.trim()]).status().unwrap();
    let mut crashed = false;
    for _ in 0..25 {
        crashed = service.daemon_crashed().await;
        if crashed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(crashed, "a killed daemon reads as crashed");
    assert!(service.drop_gone_mounts().await.is_empty(), "left to the restart");
    assert!(service.restart_daemon().await.unwrap().is_empty());
    assert!(!service.daemon_crashed().await && mounted(&mp));
    assert_eq!(std::fs::read(mp.join("hello.txt")).unwrap(), b"hi");
    op(MountOp::Unmount, "src").await.0.unwrap();

    // Shutdown takes mounts down before the daemon, forcing a busy one, without
    // hanging or leaving rclone's exit-time `diskutil` behind.
    mount().await.0.unwrap();
    let open = std::fs::File::open(mp.join("hello.txt")).unwrap();
    tokio::time::timeout(Duration::from_secs(10), service.shutdown()).await.expect("shutdown is bounded");
    drop(open);
    assert!(!mounted(&mp));
    let leftover = std::process::Command::new("pgrep").args(["-f", &format!("diskutil.*{}", mp.display())]).output();
    assert!(leftover.unwrap().stdout.is_empty(), "no diskutil outlives the daemon");
}
