use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_surftap");

#[test]
fn version_flag_prints_pkg_version() {
    let output = Command::new(BIN).arg("--version").output().expect("spawn");
    assert!(output.status.success(), "exit: {:?}", output.status);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")), "{stdout}");
}

#[test]
fn serve_help_lists_bind_env() {
    let output = Command::new(BIN)
        .args(["serve", "--help"])
        .output()
        .expect("spawn");
    assert!(output.status.success(), "exit: {:?}", output.status);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("SURFTAP_BIND"), "{stdout}");
    assert!(stdout.contains("127.0.0.1:8277"), "{stdout}");
}

#[test]
fn serve_rejects_a_non_websocket_public_url() {
    let output = Command::new(BIN)
        .args(["serve", "--public-url", "https://hub.example"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ws:// or wss://"), "{stderr}");

    for (url, expected) in [
        ("ws://", "ws:// or wss://"),
        ("wss://hub.example/ws#x", "fragment"),
    ] {
        let output = Command::new(BIN)
            .args(["serve", "--public-url", url])
            .output()
            .expect("spawn");
        assert_eq!(output.status.code(), Some(2), "{url}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{url}: {stderr}");
    }
}

#[test]
fn admin_commands_explain_a_missing_data_dir() {
    let root = tempfile::tempdir().expect("temp root");
    for args in [
        &["pair"][..],
        &["targets"],
        &["targets", "revoke", "tgt_x"],
        &["targets", "rename", "tgt_x", "Name"],
        &["targets", "alias", "tgt_x"],
        &["admin"],
        &["admin", "logout-all"],
    ] {
        let output = Command::new(BIN)
            .args(args)
            .env("SURFTAP_DATA_DIR", root.path().join("missing"))
            .output()
            .expect("spawn");
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("cannot open data dir"),
            "{args:?}: {stderr}"
        );
    }
}

#[cfg(unix)]
#[test]
fn serve_logs_to_stderr_and_stops_on_sigterm() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let root = tempfile::tempdir().expect("temp root");
    // A fresh path, so serve creates it 0700 regardless of the umask.
    let data_dir = root.path().join("data");
    let mut child = Command::new(BIN)
        .args(["serve", "--bind", "127.0.0.1:0"])
        .env("SURFTAP_DATA_DIR", &data_dir)
        .env("RUST_LOG", "info")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");

    let stderr = child.stderr.take().expect("stderr");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            // Keep draining after the match so the child never blocks on a full pipe.
            if line.contains("surftap hub listening") {
                let _ = tx.send(());
            }
        }
    });

    if rx.recv_timeout(Duration::from_secs(10)).is_err() {
        let _ = child.kill();
        panic!("no listening log line on stderr");
    }

    // Admin commands reach the hub through its data dir's socket.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let output = Command::new(BIN)
            .arg("targets")
            .env("SURFTAP_DATA_DIR", &data_dir)
            .output()
            .expect("spawn targets");
        if output.status.success() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!(
                "targets failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let sent = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("spawn kill");
    assert!(sent.success(), "kill -TERM failed");
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("serve did not exit within 10s of SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "serve did not exit cleanly: {status:?}");
    assert!(
        data_dir.join("hub.key").is_file(),
        "serve did not create hub.key"
    );
    assert!(
        !data_dir.join(surftap::ADMIN_SOCKET_FILE).exists(),
        "serve left its admin socket behind"
    );

    let mut stdout = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut stdout)
        .expect("read stdout");
    assert!(stdout.is_empty(), "serve wrote to stdout: {stdout}");
}

/// `serve` creates its identity before binding, so a bind failure still shows
/// which data dir it resolved.
fn data_dir_used_by_serve(env: &[(&str, &std::path::Path)]) -> bool {
    let root = tempfile::tempdir().expect("temp root");
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").expect("occupy a port");
    let addr = occupied.local_addr().unwrap().to_string();
    let mut command = Command::new(BIN);
    command
        .args(["serve", "--bind", &addr])
        .env_remove("SURFTAP_DATA_DIR")
        .env_remove("XDG_DATA_HOME")
        .env("HOME", root.path());
    for (name, value) in env {
        command.env(name, root.path().join(value));
    }
    let output = command.output().expect("spawn");
    assert!(
        !output.status.success(),
        "bind to an occupied port must fail"
    );
    let expected = match env.first() {
        Some((_, dir)) => root.path().join(dir).join("surftap"),
        None => root.path().join(".local/share/surftap"),
    };
    expected.join("hub.key").is_file()
}

#[test]
fn serve_defaults_data_dir_to_home() {
    assert!(data_dir_used_by_serve(&[]));
}

#[test]
fn serve_prefers_xdg_data_home() {
    assert!(data_dir_used_by_serve(&[(
        "XDG_DATA_HOME",
        std::path::Path::new("xdg")
    )]));
}

#[test]
fn a_second_hub_cannot_share_a_data_dir() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    let root = tempfile::tempdir().expect("temp root");
    let data_dir = root.path().join("data");
    let mut first = Command::new(BIN)
        .args(["serve", "--bind", "127.0.0.1:0"])
        .env("SURFTAP_DATA_DIR", &data_dir)
        .env("RUST_LOG", "info")
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let stderr = first.stderr.take().expect("stderr");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if line.contains("surftap hub listening") {
                let _ = tx.send(());
            }
        }
    });
    if rx.recv_timeout(Duration::from_secs(10)).is_err() {
        let _ = first.kill();
        panic!("first hub did not start");
    }

    let mut second = Command::new(BIN)
        .args(["serve", "--bind", "127.0.0.1:0"])
        .env("SURFTAP_DATA_DIR", &data_dir)
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    // If locking regressed, the second hub would serve forever.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = second.try_wait().expect("try_wait") {
            break Some(status);
        }
        if std::time::Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    for child in [&mut first, &mut second] {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = status.expect("the second hub kept running");
    assert!(!status.success());
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut second.stderr.take().unwrap(), &mut stderr).unwrap();
    assert!(
        stderr.contains("another hub is already serving from"),
        "{stderr}"
    );
}

/// Tool errors can name bookmarks, so the default log leaves their text out.
#[cfg(unix)]
#[tokio::test]
async fn default_logs_leave_out_tool_error_text() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::{Child, Stdio};

    struct Killed(Child);
    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let root = tempfile::tempdir().expect("temp root");
    let data_dir = root.path().join("data");
    let mut hub = Killed(
        Command::new(BIN)
            .args(["serve", "--bind", "127.0.0.1:0"])
            .env("SURFTAP_DATA_DIR", &data_dir)
            .env("NO_COLOR", "1")
            .env_remove("RUST_LOG")
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn"),
    );
    let mut stderr = BufReader::new(hub.0.stderr.take().expect("stderr"));
    let mut log = String::new();
    while !log.contains("surftap hub listening") {
        assert_ne!(stderr.read_line(&mut log).expect("read stderr"), 0, "{log}");
    }
    let addr = log
        .split_once("local_addr=")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .expect("the log names the address");

    let created = Command::new(BIN)
        .args(["tokens", "create", "agent"])
        .env("SURFTAP_DATA_DIR", &data_dir)
        .output()
        .expect("spawn tokens create");
    let created = String::from_utf8(created.stdout).unwrap();
    let token = created
        .split_whitespace()
        .find(|word| word.starts_with("stp_"))
        .expect("a token");

    let answer = reqwest::Client::new()
        .post(format!("http://{addr}/mcp"))
        .header("accept", "application/json, text/event-stream")
        .bearer_auth(token)
        .json(&serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "bookmarks_get_tree", "arguments": {"target": "private-title"}}
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(answer.contains("private-title"), "{answer}");

    hub.0.kill().expect("kill");
    stderr.read_to_string(&mut log).expect("read stderr");
    assert!(log.contains("bookmarks_get_tree"), "{log}");
    assert!(!log.contains("private-title"), "{log}");
}
