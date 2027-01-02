//! Dropping a `fetch_to` stops the copy in rclone and leaves nothing behind.
//! Ignored by default.

use std::time::Duration;

use rspace_rclone_rc::{Daemon, Service, detect};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn dropping_a_fetch_stops_it() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let (src, dst) = (tmp.path().join("src"), tmp.path().join("dst"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(src.join("big.bin"), vec![7u8; 20 << 20]).unwrap();
    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    // macOS would otherwise clone the file at once, ignoring the rate limit.
    unsafe { std::env::set_var("RCLONE_LOCAL_NO_CLONE", "true") };
    let daemon = Daemon::start(
        rclone.path.clone(),
        tmp.path().join("rcd.pid"),
        tmp.path().join("rclone.log"),
        Some("1M".into()),
        None,
    )
    .await
    .expect("daemon");
    let service = Service::from_daemon(tokio::runtime::Handle::current(), daemon);
    // An on-the-fly remote, so the test needs no config.
    let remote = format!(":alias,remote='{}'", src.display());
    let running = async || {
        let stats = service.query("core/stats", json!({})).await.unwrap();
        stats["transferring"].as_array().map_or(0, Vec::len)
    };

    let fetch = service.fetch_to(&remote, "big.bin", &dst);
    let early = tokio::time::timeout(Duration::from_secs(2), fetch).await;
    assert!(early.is_err(), "still copying when dropped: {early:?}");
    tokio::time::sleep(Duration::from_secs(2)).await;

    assert_eq!(running().await, 0, "rclone stopped copying");
    assert_eq!(std::fs::read_dir(&dst).unwrap().count(), 0, "no partial file left");
    service.shutdown().await;
}
