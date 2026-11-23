//! `make list-hue-zones` (the `radiobox-hue-zones` binary) against a
//! reachable bridge prints a paste-ready YAML zone skeleton — canonical
//! name, bridge name, `hue` backend, empty aliases — for every room/zone the
//! bridge exposes. The bridge is a self-signed HTTPS stub on loopback that
//! serves `/clip/v2/resource/room` and `/clip/v2/resource/zone`.

use std::process::Command;
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

const ROOMS: &str = r#"{"errors":[],"data":[
  {"id":"r1","type":"room","metadata":{"name":"Living Room"},
   "services":[{"rid":"g1","rtype":"grouped_light"}]},
  {"id":"r2","type":"room","metadata":{"name":"Kitchen"},
   "services":[{"rid":"g2","rtype":"grouped_light"}]}
]}"#;

const ZONES: &str = r#"{"errors":[],"data":[
  {"id":"z1","type":"zone","metadata":{"name":"Downstairs"},
   "services":[{"rid":"g3","rtype":"grouped_light"}]}
]}"#;

/// Start a self-signed HTTPS Hue bridge stub; returns its `host:port`.
async fn spawn_bridge() -> String {
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(include_bytes!("fixtures/tls/self-signed-cert.pem"))
            .collect::<Result<_, _>>()
            .unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("fixtures/tls/self-signed-key.pem"))
        .unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let tls_cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else { break };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(sock).await else { return };
                let mut buf = vec![0u8; 8192];
                let n = tls.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                let authed = text.to_lowercase().contains("hue-application-key: test-key");
                let (status, body) = if !authed {
                    ("403 Forbidden", "{}")
                } else if line.contains("/clip/v2/resource/room ") {
                    ("200 OK", ROOMS)
                } else if line.contains("/clip/v2/resource/zone ") {
                    ("200 OK", ZONES)
                } else {
                    ("404 Not Found", "{}")
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = tls.write_all(resp.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    addr.to_string()
}

// spec: light-control/discovery-helper-emits-a-yaml-skeleton
#[tokio::test(flavor = "multi_thread")]
async fn list_hue_zones_prints_yaml_skeleton_for_every_bridge_room_and_zone() {
    let bridge = spawn_bridge().await;
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("hue-app-key.json");
    std::fs::write(
        &key_file,
        format!(r#"{{"app_key":"test-key","bridge_ip":"{bridge}"}}"#),
    )
    .unwrap();

    let out = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_radiobox-hue-zones"))
            .arg("--app-key-file")
            .arg(&key_file)
            .output()
            .unwrap()
    })
    .await
    .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr: {stderr}");

    let expected = "\
zones:
  - name: downstairs
    aliases: []
    backend: hue
    hue_name: Downstairs   # bridge zone
  - name: kitchen
    aliases: []
    backend: hue
    hue_name: Kitchen   # bridge room
  - name: living room
    aliases: []
    backend: hue
    hue_name: Living Room   # bridge room
";
    assert_eq!(stdout, expected, "stderr: {stderr}");
}
