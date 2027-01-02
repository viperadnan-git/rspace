//! Verify `CopyUrl` fetches into a folder, names the file from the URL, and
//! never overwrites, against a real rclone. Ignored by default.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

use rspace_rclone_rc::{ArgValue, Daemon, Operation, detect};
use serde_json::Value;

/// Serves "new" for any path.
fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            BufReader::new(&stream).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).for_each(drop);
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnew").unwrap();
        }
    });
    base
}

#[tokio::test]
#[ignore = "requires rclone"]
async fn copy_url_names_the_file_and_keeps_existing() {
    let rclone = detect().expect("rclone");
    let tmp = tempfile::tempdir().unwrap();
    let mut daemon =
        Daemon::start(rclone.path.clone(), tmp.path().join("rcd.pid"), tmp.path().join("rclone.log"), None, None)
            .await
            .expect("daemon");
    let dst = tmp.path().join("dst");
    std::fs::create_dir(&dst).unwrap();
    std::fs::write(dst.join("taken.txt"), b"old").unwrap();

    let base = serve();
    let copy = async |path: &str| {
        let folder = ArgValue::Path { remote: ":local".into(), path: dst.to_string_lossy().into_owned(), is_dir: true };
        let (method, params) = Operation::CopyUrl.build(&[ArgValue::Name(format!("{base}/{path}")), folder]).unwrap();
        daemon.client().call_backend::<Value>(method, &params).await
    };

    copy("a.txt?sig=1").await.expect("named by the URL");
    assert_eq!(std::fs::read(dst.join("a.txt")).unwrap(), b"new");
    assert!(copy("taken.txt").await.is_err(), "an existing file is refused");
    assert_eq!(std::fs::read(dst.join("taken.txt")).unwrap(), b"old");

    daemon.shutdown().await;
}
