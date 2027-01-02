//! Passwords round-trip through the rc config API as the remote form does it:
//! sent plain with `obscure: true`, stored obscured once, revealed back by
//! [`obscure::reveal`], and left alone by an update that doesn't send them;
//! and what [`obscure::obscure`] makes, rclone reveals.
//! Against a real rclone; ignored by default.

use rspace_rclone_rc::{Daemon, detect, obscure};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn passwords_round_trip() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    unsafe { std::env::set_var("RCLONE_CONFIG", tmp.path().join("rclone.conf")) };
    let daemon =
        Daemon::start(rclone.path.clone(), tmp.path().join("rcd.pid"), tmp.path().join("rclone.log"), None, None)
            .await
            .expect("daemon");
    let client = daemon.client().clone();
    let opt = json!({ "nonInteractive": true, "obscure": true });
    let stored = |key: &'static str| {
        let client = client.clone();
        async move { client.config_get("vault").await.unwrap()[key].as_str().unwrap().to_string() }
    };

    let params = json!({ "remote": tmp.path().join("data"), "password": "p@ss wörd", "password2": "salt" });
    client.config_create("vault", "crypt", params, opt.clone()).await.unwrap();
    let pass = stored("password").await;
    assert_ne!(pass, "p@ss wörd", "stored obscured");
    assert_eq!(obscure::reveal(&pass).as_deref(), Some("p@ss wörd"), "obscured exactly once");
    assert_eq!(obscure::reveal(&stored("password2").await).as_deref(), Some("salt"));

    client.config_update("vault", json!({ "filename_encryption": "off" }), opt.clone()).await.unwrap();
    assert_eq!(stored("password").await, pass, "untouched when not sent");

    client.config_update("vault", json!({ "password": "new one" }), opt).await.unwrap();
    assert_eq!(obscure::reveal(&stored("password").await).as_deref(), Some("new one"));

    // A mid-flow password answer is stored as sent, so rspace obscures it;
    // rclone itself must read that back as the clear text.
    let ours = obscure::obscure("answered");
    client
        .config_update("vault", json!({ "password": ours }), json!({ "nonInteractive": true, "noObscure": true }))
        .await
        .unwrap();
    assert_eq!(stored("password").await, ours);
    // `--`: an obscured value may start with `-`, which rclone would read as a flag.
    let out = std::process::Command::new(&rclone.path).args(["reveal", "--", &ours]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "answered");
}
