mod common;

use common::spawn_hub;

#[tokio::test]
async fn healthz_returns_ok_json() {
    let hub = spawn_hub(&[]).await;

    let resp = reqwest::get(format!("http://{}/healthz", hub.addr))
        .await
        .expect("request");
    assert_eq!(resp.status(), 200);

    let body: serde_json::Value = resp.json().await.expect("json body");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["service"], "surftap");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn healthz_skips_the_host_check() {
    let hub = spawn_hub(&[]).await;

    let resp = reqwest::Client::new()
        .get(format!("http://{}/healthz", hub.addr))
        .header("host", "172.17.0.2:47831")
        .send()
        .await
        .expect("request");
    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn unknown_path_returns_not_found() {
    let hub = spawn_hub(&[]).await;

    let resp = reqwest::get(format!("http://{}/nope", hub.addr))
        .await
        .expect("request");
    assert_eq!(resp.status(), 404);
}
