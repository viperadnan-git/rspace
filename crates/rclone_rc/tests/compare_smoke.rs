//! `operations/check` returns its diff arrays as a normal result even when files
//! differ (success: false), and `parse_check` maps them to states. Ignored by default.

use rspace_rclone_rc::sync::{DiffState, parse_check};
use rspace_rclone_rc::{Daemon, detect};
use serde_json::{Value, json};

#[tokio::test]
#[ignore = "requires rclone"]
async fn check_reports_diff_arrays() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let mut daemon =
        Daemon::start(rclone.path.clone(), tmp.path().join("rcd.pid"), tmp.path().join("rclone.log"), None, None)
            .await
            .expect("daemon");
    let client = daemon.client();

    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(src.join("same.txt"), b"a").unwrap();
    std::fs::write(dst.join("same.txt"), b"a").unwrap();
    std::fs::write(src.join("only_src.txt"), b"b").unwrap();
    std::fs::write(dst.join("only_dst.txt"), b"c").unwrap();
    std::fs::write(src.join("diff.txt"), b"x").unwrap();
    std::fs::write(dst.join("diff.txt"), b"y").unwrap();

    // The call must succeed (HTTP 200 + body) despite the differences.
    let v: Value = client
        .call(
            "operations/check",
            &json!({ "srcFs": src.to_string_lossy(), "dstFs": dst.to_string_lossy(), "match": true }),
        )
        .await
        .expect("operations/check returns a result even when files differ");

    let entries = parse_check(&v);
    let state = |name: &str| entries.iter().find(|e| e.path == name).map(|e| e.state);
    assert_eq!(state("same.txt"), Some(DiffState::Match));
    assert_eq!(state("diff.txt"), Some(DiffState::Differ));
    assert_eq!(state("only_src.txt"), Some(DiffState::SrcOnly));
    assert_eq!(state("only_dst.txt"), Some(DiffState::DstOnly));

    daemon.shutdown().await;
}

/// One-way compare is a dry-run sync report: right states, nothing written.
#[tokio::test]
#[ignore = "requires rclone"]
async fn dry_run_compare_reports_without_changing_dst() {
    use rspace_rclone_rc::{Service, SyncMode};

    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let daemon =
        Daemon::start(rclone.path.clone(), tmp.path().join("rcd.pid"), tmp.path().join("rclone.log"), None, None)
            .await
            .expect("daemon");
    let service = Service::from_daemon(tokio::runtime::Handle::current(), daemon);

    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::create_dir_all(&dst).unwrap();
    std::fs::write(src.join("same.txt"), b"a").unwrap();
    std::fs::copy(src.join("same.txt"), dst.join("same.txt")).unwrap();
    std::fs::write(src.join("only_src.txt"), b"b").unwrap();
    std::fs::write(src.join("sub").join("deep.txt"), b"d").unwrap();
    std::fs::write(dst.join("only_dst.txt"), b"c").unwrap();
    std::fs::write(src.join("diff.txt"), b"xx").unwrap();
    std::fs::write(dst.join("diff.txt"), b"yyy").unwrap();
    let before: Vec<_> = std::fs::read_dir(&dst).unwrap().flatten().map(|e| e.file_name()).collect();

    let entries = service
        .compare(SyncMode::Mirror, src.to_string_lossy().into_owned(), dst.to_string_lossy().into_owned())
        .await
        .expect("compare");
    let state = |name: &str| entries.iter().find(|e| e.path == name).map(|e| e.state);
    assert_eq!(state("diff.txt"), Some(DiffState::Differ));
    assert_eq!(state("only_src.txt"), Some(DiffState::SrcOnly));
    assert_eq!(state("sub/deep.txt"), Some(DiffState::SrcOnly));
    assert_eq!(state("only_dst.txt"), Some(DiffState::DstOnly));

    let after: Vec<_> = std::fs::read_dir(&dst).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(before.len(), after.len(), "dry run wrote nothing");
    assert_eq!(std::fs::read(dst.join("diff.txt")).unwrap(), b"yyy");

    service.shutdown().await;
}
