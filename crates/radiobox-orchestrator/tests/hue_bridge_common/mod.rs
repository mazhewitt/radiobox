//! A fake Hue Bridge reachable through the production `https://<bridge_ip>/`
//! URLs. The Hue backend hard-codes `https://<ip>` on port 443, so the test
//! client is pointed at a CONNECT proxy that terminates TLS itself (self-signed
//! cert; the client skips certificate validation exactly as the production
//! Hue client does) and records every request it serves. The bridge can be
//! taken "down" — the proxy then drops each tunnel request unanswered, which
//! the client sees as a transport failure.

#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

pub const BALCONY_GROUPED_LIGHT_ID: &str = "balcony-gl-uuid";

/// One HTTP request the fake bridge served.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// The `CONNECT` authority the client tunnelled to (`<bridge_ip>:443`).
    pub connect_target: String,
    pub method: String,
    pub path: String,
    /// Header names lower-cased.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn json_body(&self) -> Value {
        serde_json::from_slice(&self.body).expect("request body is JSON")
    }
}

pub struct FakeBridge {
    /// A client that reaches this bridge for any `https://` URL.
    pub client: Arc<reqwest::Client>,
    /// `http://<addr>` of the CONNECT proxy — for `HTTPS_PROXY`, so clients
    /// built by production code reach this bridge too.
    pub proxy_url: String,
    pub up: Arc<AtomicBool>,
    /// Tunnel requests refused while the bridge was down.
    pub refused: Arc<AtomicUsize>,
    pub requests: Arc<Mutex<Vec<Recorded>>>,
}

impl FakeBridge {
    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

/// Start a fake bridge on the current tokio runtime. It serves a `room`
/// listing with one room "Balcony" → [`BALCONY_GROUPED_LIGHT_ID`], an empty
/// `zone` listing, and 200 to any `grouped_light` PUT.
pub async fn spawn_fake_bridge(up: bool) -> FakeBridge {
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(include_bytes!("../fixtures/tls/self-signed-cert.pem"))
            .collect::<Result<_, _>>()
            .unwrap();
    let key =
        PrivateKeyDer::from_pem_slice(include_bytes!("../fixtures/tls/self-signed-key.pem")).unwrap();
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
    let proxy_url = format!("http://{addr}");
    let bridge = FakeBridge {
        client: Arc::new(
            reqwest::Client::builder()
                .danger_accept_invalid_certs(true)
                .proxy(reqwest::Proxy::https(&proxy_url).unwrap())
                .build()
                .unwrap(),
        ),
        proxy_url,
        up: Arc::new(AtomicBool::new(up)),
        refused: Arc::default(),
        requests: Arc::default(),
    };
    let (is_up, refused, requests) = (
        bridge.up.clone(),
        bridge.refused.clone(),
        bridge.requests.clone(),
    );
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let (acceptor, is_up, refused, requests) = (
                acceptor.clone(),
                is_up.clone(),
                refused.clone(),
                requests.clone(),
            );
            tokio::spawn(async move {
                let Some((head, _)) = read_head(&mut sock, Vec::new()).await else { return };
                let connect_target = head
                    .lines()
                    .next()
                    .and_then(|l| l.strip_prefix("CONNECT "))
                    .and_then(|l| l.split_whitespace().next())
                    .unwrap_or_default()
                    .to_string();
                if !is_up.load(Ordering::SeqCst) {
                    refused.fetch_add(1, Ordering::SeqCst);
                    return; // drop the tunnel: bridge unreachable
                }
                if sock
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let Ok(mut tls) = acceptor.accept(sock).await else { return };
                let Some((head, mut body)) = read_head(&mut tls, Vec::new()).await else { return };
                let mut lines = head.lines();
                let mut request_line = lines.next().unwrap_or_default().split_whitespace();
                let method = request_line.next().unwrap_or_default().to_string();
                let path = request_line.next().unwrap_or_default().to_string();
                let headers: Vec<(String, String)> = lines
                    .filter_map(|l| l.split_once(':'))
                    .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
                    .collect();
                let len: usize = headers
                    .iter()
                    .find(|(k, _)| k == "content-length")
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap_or(0);
                while body.len() < len {
                    let mut chunk = [0u8; 4096];
                    match tls.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => body.extend_from_slice(&chunk[..n]),
                    }
                }
                let reply = match (method.as_str(), path.as_str()) {
                    ("GET", "/clip/v2/resource/room") => json!({"data": [{
                        "metadata": {"name": "Balcony"},
                        "services": [{"rtype": "grouped_light", "rid": BALCONY_GROUPED_LIGHT_ID}]
                    }]}),
                    ("GET", "/clip/v2/resource/zone") => json!({"data": []}),
                    _ => json!({"data": [], "errors": []}),
                }
                .to_string();
                requests.lock().unwrap().push(Recorded {
                    connect_target,
                    method,
                    path,
                    headers,
                    body,
                });
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = tls.write_all(resp.as_bytes()).await;
                let _ = tls.shutdown().await;
            });
        }
    });
    bridge
}

/// Read up to the end of an HTTP head; returns the head text and any bytes
/// already read past it.
async fn read_head<S: AsyncRead + Unpin>(sock: &mut S, mut buf: Vec<u8>) -> Option<(String, Vec<u8>)> {
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..i]).into_owned();
            return Some((head, buf[i + 4..].to_vec()));
        }
        let mut chunk = [0u8; 4096];
        match sock.read(&mut chunk).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}
