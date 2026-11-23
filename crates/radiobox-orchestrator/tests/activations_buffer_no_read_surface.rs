//! activations-buffer — the orchestrator exposes no HTTP surface that
//! reads back captured activations. With capture enabled and a record
//! already on disk, no route returns its contents, lists its filename,
//! or streams the directory; the only way to the data is the host
//! filesystem.

mod http_common;

use axum::body::to_bytes;
use axum::http::{Method, Request, StatusCode};
use http_common::*;
use radiobox_orchestrator::http::router;
use radiobox_orchestrator::server::ServerState;
use tower::util::ServiceExt;

const STEM: &str = "20261123T120000Z-seededstem";
const JSON_MARKER: &str = "seeded-activation-json-marker";
const WAV_MARKER: &str = "RIFFseeded-activation-wav-marker";

// spec: activations-buffer/no-http-read-surface
#[tokio::test]
async fn no_route_reads_lists_or_streams_activations() {
    let _guard = env_guard();
    let tmp = tempfile::TempDir::new().expect("tempdir");
    std::fs::write(
        tmp.path().join(format!("{STEM}.json")),
        format!("{{\"schema\":\"radiobox.activation/v1\",\"m\":\"{JSON_MARKER}\"}}"),
    )
    .expect("seed json");
    std::fs::write(tmp.path().join(format!("{STEM}.wav")), WAV_MARKER).expect("seed wav");

    let mut cfg = test_config();
    cfg.activations_enabled = true;
    cfg.activations_dir = tmp.path().to_path_buf();
    cfg.activations_cap = 100;
    cfg.activations_max_wav_bytes = 400_000;
    let app = router(ServerState::new(cfg).expect("server state"));

    let dir = tmp.path().display().to_string();
    let paths = vec![
        "/".to_string(),
        "/health".to_string(),
        "/mcp/tools".to_string(),
        "/mcp/tools/now_playing".to_string(),
        "/activations".to_string(),
        "/activations/".to_string(),
        format!("/activations/{STEM}"),
        format!("/activations/{STEM}.json"),
        format!("/activations/{STEM}.wav"),
        "/activations/latest".to_string(),
        "/activations/stream".to_string(),
        "/api/activations".to_string(),
        "/data/activations".to_string(),
        "/files/activations".to_string(),
        "/var/lib/radiobox/activations".to_string(),
        format!("{dir}/{STEM}.json"),
        format!("/static/{STEM}.wav"),
        format!("/{STEM}.json"),
        format!("/{STEM}.wav"),
    ];

    for path in &paths {
        for method in [Method::GET, Method::POST] {
            let req = Request::builder()
                .method(method.clone())
                .uri(path.as_str())
                .body(axum::body::Body::empty())
                .unwrap();
            let resp = app.clone().oneshot(req).await.expect("response");
            let status = resp.status();
            let body = to_bytes(resp.into_body(), 4 * 1024 * 1024)
                .await
                .expect("body");
            let text = String::from_utf8_lossy(&body);
            assert!(
                !text.contains(STEM) && !text.contains(JSON_MARKER) && !text.contains(WAV_MARKER),
                "{method} {path} ({status}) exposed activation data: {text}"
            );
            if path.contains("activations") || path.contains(STEM) {
                assert!(
                    status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED,
                    "{method} {path} must not be routed, got {status}"
                );
            }
        }
    }

    // The data is still there — reachable only through the filesystem.
    let on_disk = std::fs::read_to_string(tmp.path().join(format!("{STEM}.json"))).unwrap();
    assert!(on_disk.contains(JSON_MARKER));
    assert_eq!(
        std::fs::read(tmp.path().join(format!("{STEM}.wav"))).unwrap(),
        WAV_MARKER.as_bytes()
    );
}
