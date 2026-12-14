//! Mounts served by the daemon, against a real rclone: errors come back
//! directly, outside changes show once refreshed, a busy mount refuses to go, an external unmount is noticed,
//! uploads are reported, and mounts survive a daemon restart but not shutdown.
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
    let mp = root.join("mnt").join("src");
    let _guard = ForceUnmount(mp.clone());

    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    unsafe {
        std::env::set_var("RCLONE_CONFIG_SRC_TYPE", "alias");
        std::env::set_var("RCLONE_CONFIG_SRC_REMOTE", &data);
    }
    let daemon =
        Daemon::start(rclone.path.clone(), root.join("rcd.pid"), root.join("rclone.log"), None).await.expect("daemon");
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
    assert_eq!(std::fs::read_dir(mp.join("sub")).unwrap().count(), 0);
    std::fs::write(data.join("outside.txt"), b"o").unwrap();
    std::fs::write(data.join("sub").join("inner.txt"), b"i").unwrap();
    service.refresh_mounts(&[("src".into(), String::new()), ("src".into(), "sub".into())]);
    // Listings, as Finder reads them: polling a name that is missing caches
    // the miss in macOS's NFS client for as long as the folder's mtime holds.
    let lists = |dir: &Path, name: &str| std::fs::read_dir(dir).unwrap().any(|e| e.unwrap().file_name() == name);
    eventually(30, || lists(&mp, "outside.txt") && lists(&mp.join("sub"), "inner.txt")).await;

    // A write is queued for upload (write-back delay) and reported.
    std::fs::write(mp.join("new.txt"), b"x").unwrap();
    let svc = service.clone();
    let pending = tokio::task::spawn_blocking(move || svc.pending_uploads_blocking()).await.unwrap();
    assert_eq!(pending, vec![("src".to_string(), 1)]);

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

    // Unmounted outside rspace (Finder eject): unmount still succeeds, and a
    // mount after that is fresh.
    let external: &[&str] = if cfg!(target_os = "macos") { &["umount"] } else { &["fusermount", "-u"] };
    let status = std::process::Command::new(external[0]).args(&external[1..]).arg(&mp).status().unwrap();
    assert!(status.success());
    mount().await.0.unwrap();
    assert!(mounted(&mp));
    op(MountOp::Unmount, "src").await.0.unwrap();
    assert!(!mounted(&mp) && !mp.exists(), "unmounted and its folder removed");
    assert!(!service.is_mounted("src"));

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
