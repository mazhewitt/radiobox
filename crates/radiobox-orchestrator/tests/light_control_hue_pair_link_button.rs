//! End-to-end tests of the `radiobox-hue-pair` link-button flow. The real
//! binary is run against a fake Hue Bridge: a self-signed HTTPS server on
//! 127.0.0.1 (the pairing client skips certificate validation, as it must
//! for a real bridge), reached by passing `--bridge 127.0.0.1:<port>`.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{ServerConfig, ServerConnection, StreamOwned};

const NOT_PRESSED: &str = "link button not pressed";

/// Start a fake bridge. `POST /api` answers "link button not pressed" until
/// it has been polled `grant_on_poll` times, then mints `minted-app-key`
/// (`grant_on_poll == 0` never grants). Returns `127.0.0.1:<port>` and the
/// count of `POST /api` polls served.
fn spawn_fake_bridge(grant_on_poll: usize) -> (String, Arc<AtomicUsize>) {
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(include_bytes!("fixtures/tls/self-signed-cert.pem"))
            .collect::<Result<_, _>>()
            .unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("fixtures/tls/self-signed-key.pem")).unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let tls_cfg = Arc::new(
        ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let polls = Arc::new(AtomicUsize::new(0));
    let served = polls.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(sock) = sock else { break };
            let (tls_cfg, polls) = (tls_cfg.clone(), served.clone());
            std::thread::spawn(move || serve_one(sock, tls_cfg, polls, grant_on_poll));
        }
    });
    (addr, polls)
}

fn serve_one(sock: TcpStream, tls_cfg: Arc<ServerConfig>, polls: Arc<AtomicUsize>, grant_on_poll: usize) {
    let Ok(conn) = ServerConnection::new(tls_cfg) else { return };
    let mut tls = StreamOwned::new(conn, sock);
    let mut buf = Vec::new();
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let mut chunk = [0u8; 4096];
        match tls.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut request_line = head.lines().next().unwrap_or_default().split_whitespace();
    let method = request_line.next().unwrap_or_default().to_string();
    let path = request_line.next().unwrap_or_default().to_string();
    let reply = match (method.as_str(), path.as_str()) {
        ("POST", "/api") => {
            let n = polls.fetch_add(1, Ordering::SeqCst) + 1;
            if grant_on_poll != 0 && n >= grant_on_poll {
                json!([{"success": {"username": "minted-app-key"}}])
            } else {
                json!([{"error": {"type": 101, "address": "", "description": NOT_PRESSED}}])
            }
        }
        _ => json!({"data": [], "errors": []}),
    }
    .to_string();
    let resp = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
        reply.len()
    );
    let _ = tls.write_all(resp.as_bytes());
    let _ = tls.flush();
    tls.conn.send_close_notify();
    let _ = tls.flush();
}

fn hue_pair(bridge: &str, out: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_radiobox-hue-pair"));
    cmd.args(["--bridge", bridge, "--out"]).arg(out);
    for var in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        cmd.env_remove(var);
    }
    cmd.env("NO_PROXY", "*");
    cmd
}

// spec: light-control/successful-pairing
#[test]
fn hue_pair_writes_minted_app_key_and_bridge_ip_when_link_button_pressed_in_time() {
    // The user presses the button between the first and second poll.
    let (bridge, polls) = spawn_fake_bridge(2);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("secrets").join("hue-app-key.json");

    let output = hue_pair(&bridge, &out).output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(output.status.success(), "pairing failed: {stderr}");
    assert_eq!(polls.load(Ordering::SeqCst), 2, "polled until the bridge granted");
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(written, json!({"app_key": "minted-app-key", "bridge_ip": bridge}));
    // Readable by the owning user and its group (the orchestrator's), not world.
    let mode = std::fs::metadata(&out).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o640);
}

// spec: light-control/link-button-not-pressed-in-time
#[test]
fn hue_pair_exits_non_zero_with_retry_message_when_link_button_not_pressed_in_30s() {
    let (bridge, polls) = spawn_fake_bridge(0);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("hue-app-key.json");

    let started = Instant::now();
    let output = hue_pair(&bridge, &out).output().unwrap();
    let elapsed = started.elapsed();
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success(), "expected non-zero exit; stderr: {stderr}");
    assert!(elapsed >= Duration::from_secs(30), "gave up after {elapsed:?}, before 30 s");
    assert!(polls.load(Ordering::SeqCst) > 1, "kept polling while waiting");
    assert!(stderr.contains("timed out after 30s"), "stderr: {stderr}");
    assert!(stderr.contains("Press the link button"), "stderr: {stderr}");
    assert!(stderr.contains("re-run"), "stderr: {stderr}");
    assert!(stderr.contains(NOT_PRESSED), "stderr: {stderr}");
    assert!(!out.exists(), "no app_key file written on timeout");
}
