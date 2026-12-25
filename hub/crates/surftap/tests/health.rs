use std::net::SocketAddr;

use tokio::sync::oneshot;

async fn spawn_test_server() -> (SocketAddr, oneshot::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let (tx, rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        surftap::serve_with_shutdown(listener, async {
            let _ = rx.await;
        })
        .await
        .expect("server error");
    });

    (addr, tx)
}

#[tokio::test]
async fn healthz_returns_ok_json() {
    let (addr, shutdown) = spawn_test_server().await;

    let resp = reqwest::get(format!("http://{addr}/healthz"))
        .await
        .expect("request");
    assert_eq!(resp.status(), 200);

    let body: serde_json::Value = resp.json().await.expect("json body");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["service"], "surftap");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));

    let _ = shutdown.send(());
}

#[tokio::test]
async fn unknown_path_returns_not_found() {
    let (addr, shutdown) = spawn_test_server().await;

    let resp = reqwest::get(format!("http://{addr}/nope"))
        .await
        .expect("request");
    assert_eq!(resp.status(), 404);

    let _ = shutdown.send(());
}
