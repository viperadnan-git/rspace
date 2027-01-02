//! A `local` remote reaches anywhere through a `/`-prefixed path, the same in
//! listings, operations and file fetches, while rcd runs in the home dir.
//! Ignored by default.

use rspace_rclone_rc::{ArgValue, Daemon, InfoOp, InfoResult, Operation, Service, detect};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn absolute_paths_on_a_local_remote() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    // Canonical: macOS temp dirs sit behind the `/var` → `/private/var` symlink,
    // which rclone's local backend doesn't follow.
    let root = tmp.path().canonicalize().unwrap();
    std::fs::write(root.join("hello.txt"), b"hi").unwrap();
    let abs = root.to_string_lossy().into_owned();

    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    unsafe { std::env::set_var("RCLONE_CONFIG_LOC_TYPE", "local") };
    let daemon = Daemon::start(rclone.path.clone(), root.join("rcd.pid"), root.join("rclone.log"), None, None)
        .await
        .expect("daemon");
    let service = Service::from_daemon(tokio::runtime::Handle::current(), daemon);
    let path = |p: &str, is_dir| ArgValue::Path { remote: "loc".into(), path: p.into(), is_dir };

    let listed = service.list_dir("loc", &abs).await.unwrap();
    let file = format!("{abs}/hello.txt");
    assert!(listed.iter().any(|e| e.path == file), "absolute entry paths: {listed:?}");

    let args = [path(&abs, true), ArgValue::Name("made".into())];
    let (method, params) = Operation::MakeDir.build(&args).unwrap();
    service.query(method, params).await.unwrap();
    assert!(root.join("made").is_dir(), "mkdir landed at the absolute path");

    let (method, params) = InfoOp::Stat.build(&[path(&file, false)]).unwrap();
    let stat = service.query(method, params).await.unwrap();
    assert_eq!(stat["item"]["Name"], "hello.txt");

    let bytes = service.read_file("loc".into(), file.clone(), 16).await.unwrap();
    assert_eq!(bytes, b"hi");

    // md5("hi")
    let hash = [path(&file, false), ArgValue::Name("md5".into())];
    let (method, params) = InfoOp::Hash.build(&hash).unwrap();
    let sum = InfoOp::Hash.parse(&service.query(method, params).await.unwrap());
    assert!(matches!(sum, Some(InfoResult::Hash(s)) if s == "49f68a5c8493ec2c0bf489821c21fc3b"));

    let fetched = service.fetch_to("loc", &file, &root.join("fetched")).await.unwrap();
    assert_eq!(std::fs::read(fetched).unwrap(), b"hi");

    let (method, params) = Operation::Delete.build(&[path(&format!("{abs}/made"), true)]).unwrap();
    service.query(method, params).await.unwrap();
    assert!(!root.join("made").exists());
    service.shutdown().await;
}
