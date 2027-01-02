//! Copying an empty folder creates it at the destination, as Finder does;
//! rclone alone writes nothing when there is no file. Ignored by default.

mod common;

use std::path::Path;
use std::time::Duration;

use rspace_rclone_rc::{ArgValue, Daemon, Operation, Service, detect};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn copying_an_empty_folder_creates_it() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let abs = common::remote_path(&tmp);
    let root = Path::new(&abs);
    std::fs::create_dir_all(root.join("src/empty")).unwrap();
    std::fs::create_dir_all(root.join("dst")).unwrap();

    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    unsafe { std::env::set_var("RCLONE_CONFIG_LOC_TYPE", "local") };
    let daemon = Daemon::start(rclone.path.clone(), root.join("rcd.pid"), root.join("rclone.log"), None, None)
        .await
        .expect("daemon");
    let service = Service::from_daemon(tokio::runtime::Handle::current(), daemon);
    let path = |p: &str| ArgValue::Path { remote: "loc".into(), path: format!("{abs}/{p}"), is_dir: true };

    let args = vec![path("src/empty"), path("dst")];
    let jobid = service.run_operation(Operation::Copy, args, "rspace-test/0".into()).await.expect("submit copy");
    for _ in 0..50 {
        let st = service.job_status(jobid).await.expect("job/status");
        if st.finished {
            assert!(st.success, "copy failed: {}", st.error);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(root.join("dst/empty").is_dir(), "empty folder not created at the destination");

    service.shutdown().await;
}
