//! Level 3: End-to-end CLI tests.
//!
//! Run the actual `radiobox` binary as a subprocess and verify output.
//! This is the phase gate: radiobox play radio4 → audio plays in VM.

#[path = "common.rs"]
mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;

fn start_mock_vm_service(
    vpn_connected: bool,
    playback_ok: bool,
    expected_requests: usize,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("failed to bind mock vm-service");
    let addr = listener.local_addr().expect("failed to read mock address");

    let handle = thread::spawn(move || {
        for stream in listener.incoming().take(expected_requests) {
            let mut stream = match stream {
                Ok(s) => s,
                Err(_) => continue,
            };

            let mut buf = [0_u8; 4096];
            let n = match stream.read(&mut buf) {
                Ok(n) => n,
                Err(_) => continue,
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or_default();
            let path = first_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("/");

            let (status, body) = match path {
                "/health" => {
                    if vpn_connected {
                        (
                            "200 OK",
                            r#"{"vpn":{"connected":true,"detected_country":"GB","last_check":"2026-04-19T10:30:00Z"},"browser":{"running":true}}"#,
                        )
                    } else {
                        (
                            "200 OK",
                            r#"{"vpn":{"connected":false,"detected_country":null,"last_check":"2026-04-19T10:30:00Z"},"browser":{"running":true}}"#,
                        )
                    }
                }
                "/navigate" => ("200 OK", r#"{"title":"Radio 4"}"#),
                "/playback/play" => {
                    if playback_ok {
                        ("200 OK", r#"{"state":"playing"}"#)
                    } else {
                        (
                            "404 Not Found",
                            r#"{"error":"playback control not found for verb: play"}"#,
                        )
                    }
                }
                "/playback/state" => ("200 OK", r#"{"state":"idle"}"#),
                _ => ("404 Not Found", r#"{"error":"not found"}"#),
            };

            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });

    (format!("http://{addr}"), handle)
}

fn radiobox_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_radiobox"));
    // Pass through env vars for config
    if let Ok(v) = std::env::var("VM_SERVICE_URL") {
        cmd.env("VM_SERVICE_URL", v);
    } else {
        cmd.env("VM_SERVICE_URL", "http://linux:3000");
    }
    if let Ok(v) = std::env::var("SOCKS_PROXY") {
        cmd.env("SOCKS_PROXY", v);
    }
    if let Ok(v) = std::env::var("VM_SSH") {
        cmd.env("VM_SSH", v);
    }
    cmd
}

#[test]
fn cli_help() {
    common::skip_if_no_infra!();
    let output = radiobox_cmd()
        .arg("--help")
        .output()
        .expect("failed to run radiobox");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("play"), "help doesn't mention play: {stdout}");
    assert!(stdout.contains("status"), "help doesn't mention status: {stdout}");
}

#[test]
fn cli_play_unknown_station_shows_available() {
    common::skip_if_no_infra!();
    let output = radiobox_cmd()
        .args(["play", "radio99"])
        .output()
        .expect("failed to run radiobox");

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{stdout}{stderr}");

    assert!(!output.status.success(), "should fail for unknown station");
    assert!(
        combined.contains("radio4") || combined.contains("Available"),
        "should list available stations, got: {combined}"
    );
}

#[test]
fn cli_status_reports_services() {
    common::skip_if_no_infra!();
    let output = radiobox_cmd()
        .arg("status")
        .output()
        .expect("failed to run radiobox");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    assert!(
        combined.contains("vm-service"),
        "status should mention vm-service: {combined}"
    );
    assert!(
        combined.contains("SOCKS"),
        "status should mention SOCKS proxy: {combined}"
    );
}

#[test]
fn cli_play_podcast_resolves_via_rss() {
    common::skip_if_no_infra!();
    // This test doesn't need VPN — RSS is public
    let output = radiobox_cmd()
        .args(["play", "podcast", "in-our-time"])
        .output()
        .expect("failed to run radiobox");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    // Should resolve via Tier 1 (RSS) even if playback fails (no VM_SSH)
    assert!(
        combined.contains("Tier 1 (RSS)") || combined.contains("Resolved via"),
        "should resolve via RSS, got: {combined}"
    );
}

#[test]
fn cli_play_radio_reports_playback_state_on_contract_failure() {
    let (mock_url, server) = start_mock_vm_service(true, false, 8);

    let output = Command::new(env!("CARGO_BIN_EXE_radiobox"))
        .env("VM_SERVICE_URL", mock_url)
        .env_remove("SOCKS_PROXY")
        .args(["play", "radio4"])
        .output()
        .expect("failed to run radiobox");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    assert!(
        !output.status.success(),
        "play should fail when vm-service playback contract returns 404"
    );
    assert!(
        combined.contains("/playback/play failed"),
        "expected /playback/play failure in output, got: {combined}"
    );
    assert!(
        combined.contains("playback_state=idle"),
        "expected playback state diagnostics in output, got: {combined}"
    );

    server.join().expect("mock vm-service thread panicked");
}

#[test]
fn cli_play_radio_falls_back_to_tier3_when_tier2_fails() {
    let (mock_url, server) = start_mock_vm_service(true, true, 3);

    let output = Command::new(env!("CARGO_BIN_EXE_radiobox"))
        .env("VM_SERVICE_URL", mock_url)
        .env("SOCKS_PROXY", "socks5h://127.0.0.1:9")
        .env_remove("VM_SSH")
        .args(["play", "radio4"])
        .output()
        .expect("failed to run radiobox");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    assert!(
        output.status.success(),
        "play should succeed via Tier 3 fallback when Tier 2 fails: {combined}"
    );
    assert!(
        combined.contains("Tier 2 (BBC API) failed"),
        "expected Tier 2 failure log before fallback, got: {combined}"
    );
    assert!(
        combined.contains("Resolved via Tier 3 (Browser)"),
        "expected browser-tier resolution after fallback, got: {combined}"
    );

    server.join().expect("mock vm-service thread panicked");
}

#[test]
fn cli_play_radio_falls_back_to_tier1_when_vpn_unavailable() {
    let (mock_url, server) = start_mock_vm_service(false, true, 1);

    let output = Command::new(env!("CARGO_BIN_EXE_radiobox"))
        .env("VM_SERVICE_URL", mock_url)
        .env("SOCKS_PROXY", "socks5h://127.0.0.1:1080")
        .env_remove("VM_SSH")
        .args(["play", "radio4"])
        .output()
        .expect("failed to run radiobox");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    assert!(
        !output.status.success(),
        "without VM_SSH, Tier 1 fallback playback should fail after resolution"
    );
    assert!(
        combined.contains("Tier 2 skipped (VPN unavailable)"),
        "expected Tier 2 to be skipped when VPN is unavailable: {combined}"
    );
    assert!(
        combined.contains("Resolved via Tier 1 (RSS)"),
        "expected Tier 1 fallback resolution when VPN is unavailable: {combined}"
    );

    server.join().expect("mock vm-service thread panicked");
}
