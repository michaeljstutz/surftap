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
    assert!(stdout.contains("127.0.0.1:47831"), "{stdout}");
}

#[test]
fn unimplemented_commands_exit_2() {
    for args in [&["mcp"][..], &["pair"], &["targets"], &["snapshots"]] {
        let output = Command::new(BIN).args(args).output().expect("spawn");
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?} wrote to stdout");
    }
}

#[cfg(unix)]
#[test]
fn serve_logs_to_stderr_and_stops_on_sigterm() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let mut child = Command::new(BIN)
        .args(["serve", "--bind", "127.0.0.1:0"])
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

    let mut stdout = String::new();
    child
        .stdout
        .take()
        .expect("stdout")
        .read_to_string(&mut stdout)
        .expect("read stdout");
    assert!(stdout.is_empty(), "serve wrote to stdout: {stdout}");
}
