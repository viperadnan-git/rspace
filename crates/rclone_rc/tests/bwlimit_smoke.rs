//! The bandwidth limit is a launch setting of the daemon: given at start, and
//! carried across a restart. Ignored by default.

use rspace_rclone_rc::{Daemon, Service, detect};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn bwlimit_survives_daemon_restart() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(
        rclone.path.clone(),
        tmp.path().join("rcd.pid"),
        tmp.path().join("rclone.log"),
        Some("10M".into()),
        None,
    )
    .await
    .expect("daemon");
    let service = Service::from_daemon(tokio::runtime::Handle::current(), daemon);
    let rate = async || service.query("core/bwlimit", json!({})).await.unwrap()["rate"].as_str().unwrap().to_string();

    assert_eq!(rate().await, "10Mi", "limit given at start");
    service.restart_daemon().await.unwrap();
    assert_eq!(rate().await, "10Mi", "limit carried to the new daemon");

    service.set_bwlimit(None).await.unwrap();
    assert_eq!(rate().await, "off");
    service.restart_daemon().await.unwrap();
    assert_eq!(rate().await, "off");
    service.shutdown().await;
}
