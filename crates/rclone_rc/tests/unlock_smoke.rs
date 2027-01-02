//! An encrypted config reads as `ConfigLocked` until `config/unlock` with the
//! right password, and stays unlocked across a daemon restart, against a real
//! rclone. Ignored by default.

use std::process::Command;

use rspace_rclone_rc::{Daemon, RcError, Service, detect};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn encrypted_config_locks_until_unlocked() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let conf = tmp.path().join("rclone.conf");
    let run = |args: &[&str]| {
        let ok = Command::new(&rclone.path)
            .args(args)
            .env("RCLONE_CONFIG", &conf)
            .env("RCLONE_PASSWORD_COMMAND", "echo secret123")
            .output()
            .expect("run rclone")
            .status
            .success();
        assert!(ok, "rclone {args:?}");
    };
    run(&["config", "create", "loc", "local"]);
    run(&["config", "encryption", "set"]);

    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    unsafe { std::env::set_var("RCLONE_CONFIG", &conf) };
    let daemon =
        Daemon::start(rclone.path.clone(), tmp.path().join("rcd.pid"), tmp.path().join("rclone.log"), None, None)
            .await
            .expect("daemon");
    let client = daemon.client().clone();

    assert!(matches!(client.list_remotes().await, Err(RcError::ConfigLocked)));
    client.config_unlock("wrong").await.expect("unlock accepts any password");
    assert!(matches!(client.list_remotes().await, Err(RcError::ConfigLocked)));

    let service = Service::from_daemon(tokio::runtime::Handle::current(), daemon);
    assert!(service.unlock_config("wrong".into()).await.unwrap_err().is_config_locked());
    service.unlock_config("secret123".into()).await.unwrap();
    assert_eq!(service.remotes().await.unwrap().len(), 1);

    service.restart_daemon().await.unwrap();
    assert_eq!(service.remotes().await.unwrap().len(), 1, "still unlocked after restart");

    service.shutdown().await;
}
