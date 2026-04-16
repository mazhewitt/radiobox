//! Level 3: End-to-end CLI tests.
//!
//! Run the actual `radiobox` binary as a subprocess and verify output.
//! This is the phase gate: radiobox play radio4 → audio plays in VM.

#[path = "common.rs"]
mod common;

use std::process::Command;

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
