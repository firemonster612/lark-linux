use super::*;
use crate::ui::cloud::Account;
use std::process::{Child, Stdio};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The memory backend lives for one process only. Expose it to each
/// short-lived rclone client through a private, disposable Unix socket.
#[test]
#[ignore = "requires LARK_TEST_RCLONE pointing at a recent rclone"]
fn real_rclone_memory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let rc = Rclone {
        bin: std::env::var_os("LARK_TEST_RCLONE").unwrap().into(),
        config: Some(root.join("config")),
    };
    let socket = root.join("dav.sock");
    fs::write(
        root.join("config"),
        format!(
            "[test]\ntype = webdav\nurl = http://localhost/\nunix_socket = {}\nvendor = other\n",
            socket.display()
        ),
    )
    .unwrap();
    let _server = Server(
        rc.command()
            .args([
                "serve",
                "webdav",
                ":memory:",
                "--addr",
                &format!("unix://{}", socket.display()),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if socket.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let source = root.join("source");
    fs::write(&source, b"memory bytes").unwrap();
    execute(
        rc.command()
            .arg("copyto")
            .arg(&source)
            .arg("test:proof.txt"),
        "seed memory",
    )
    .unwrap();
    let account = Account {
        name: "test".into(),
        kind: "drive".into(),
        mount: Some(root.to_owned()),
        owned: true,
        view: None,
    };
    let target = account.target(&root.join("proof.txt"), false).unwrap();
    let pin = Pin::create(&rc, &target, &root.join("pins")).unwrap();
    assert_eq!(fs::read(pin.local()).unwrap(), b"memory bytes");
    fs::write(pin.local(), b"edited bytes").unwrap();
    assert!(pin.release(&rc).is_err());
    assert_eq!(fs::read(pin.local()).unwrap(), b"edited bytes");
    fs::write(pin.local(), b"memory bytes").unwrap();
    pin.release(&rc).unwrap();
    assert!(!pin.local().exists());
    assert_eq!(
        execute(rc.command().args(["cat", "test:proof.txt"]), "read memory").unwrap(),
        "memory bytes"
    );
}
