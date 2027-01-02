//! Renaming a remote keeps its settings exactly, and the remotes built on it
//! keep working. Against a real rclone; ignored by default.

use rspace_rclone_rc::{Daemon, detect, obscure};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires rclone"]
async fn rename_keeps_settings_and_dependents() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let conf = tmp.path().join("rclone.conf");
    let files = tmp.path().join("files");
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("hello.txt"), "hi").unwrap();
    let pass = obscure::obscure("secret");
    let token = r#"{"access_token":"a","refresh_token":"r","expiry":"2020-01-01T00:00:00Z"}"#;
    std::fs::write(
        &conf,
        format!(
            "[base]\ntype = alias\nremote = {}\n\n[vault]\ntype = crypt\nremote = base:enc\npassword = {pass}\n\n\
             [all]\ntype = union\nupstreams = base: vault:\n\n\
             [cloud]\ntype = drive\ntoken = {token}\nteam_drive =\nunknown_key = kept\n",
            files.display()
        ),
    )
    .unwrap();
    // SAFETY: this test binary runs only this test; set before the daemon spawns.
    unsafe {
        std::env::set_var("RCLONE_CONFIG", &conf);
        std::env::set_var("RCLONE_CACHE_DIR", tmp.path().join("cache"));
    }
    let daemon =
        Daemon::start(rclone.path.clone(), tmp.path().join("rcd.pid"), tmp.path().join("rclone.log"), None, None)
            .await
            .expect("daemon");
    let client = daemon.client().clone();

    let before = client.config_get("cloud").await.unwrap();
    client.config_rename("cloud", "my cloud").await.unwrap();
    assert_eq!(client.config_get("my cloud").await.unwrap(), before);

    client.config_rename("base", "new base").await.unwrap();
    let names: Vec<String> = client.remotes().await.unwrap().into_iter().map(|r| r.name).collect();
    assert_eq!(names, ["all", "my cloud", "new base", "vault"]);
    let vault = client.config_get("vault").await.unwrap();
    assert_eq!((&vault["remote"], &vault["password"]), (&json!("new base:enc"), &json!(pass)));
    let listed = client.list("all:", "").await.unwrap();
    assert!(listed.iter().any(|e| e.name == "hello.txt"), "the union still reads the renamed remote");

    // A file rclone has cached for `vault`'s mount but not uploaded holds it back.
    let meta = tmp.path().join("cache").join("vfsMeta").join("vault").join("sub");
    std::fs::create_dir_all(&meta).unwrap();
    std::fs::write(meta.join("a.txt"), r#"{"Size":1,"Dirty":true}"#).unwrap();
    let refused = client.config_rename("vault", "safe").await.unwrap_err().to_string();
    assert!(refused.contains("uploaded yet"), "{refused}");
    std::fs::write(meta.join("a.txt"), r#"{"Size":1,"Dirty":false}"#).unwrap();

    assert!(client.config_rename("vault", "bad:name").await.is_err());
    assert!(client.config_rename("vault", "my cloud").await.is_err(), "taken");
    assert_eq!(client.config_get("my cloud").await.unwrap(), before);
    assert_eq!(client.config_get("vault").await.unwrap(), vault, "a refused rename changes nothing");
}
