//! live-radio: the removed laptop-local playback target
//! (`RADIOBOX_PLAYBACK_TARGET`) is rejected by `radiobox server`, and the
//! `radiobox play` client ignores it and goes through the orchestrator.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

mod mcp_contract_common;

use mcp_contract_common::{lock_env, spawn_ollama_tool_stub, spawn_orchestrator_with_dry_run, EnvGuard};
use radiobox_orchestrator::resolve::contracts::{contract, ContractExt};
use serde_json::json;
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A PATH directory holding an `mpv` stub that records any invocation.
fn mpv_stub(dir: &Path) -> (PathBuf, PathBuf) {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("create bin dir");
    let marker = dir.join("mpv-was-spawned");
    let stub = bin.join("mpv");
    std::fs::write(
        &stub,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\n", marker.display()),
    )
    .expect("write mpv stub");
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod stub");
    (bin, marker)
}

fn radiobox(dir: &Path, stub_bin: &Path, args: &[&str]) -> Command {
    let path_var = format!(
        "{}:{}",
        stub_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_radiobox"));
    cmd.args(args)
        // An empty cwd so dotenvy finds no .env to override the test env.
        .current_dir(dir)
        .env("PATH", path_var)
        .env("RADIOBOX_PLAYBACK_TARGET", "local")
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// Wait for the child to exit within a bounded deadline; a server that
/// does not refuse to start would run forever, so kill it and fail.
fn wait_bounded(mut child: Child, deadline: Duration) -> Output {
    let start = Instant::now();
    loop {
        if child.try_wait().expect("try_wait").is_some() {
            return child.wait_with_output().expect("collect output");
        }
        if start.elapsed() > deadline {
            let _ = child.kill();
            let out = child.wait_with_output().expect("collect output");
            panic!(
                "radiobox server did not refuse to start; stderr: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        std::thread::yield_now();
        std::thread::park_timeout(Duration::from_millis(20));
    }
}

// spec: live-radio/removed-laptop-local-playback-target-is-rejected
#[test]
fn server_refuses_to_start_when_playback_target_is_set_and_spawns_no_mpv() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (stub_bin, marker) = mpv_stub(dir.path());

    let child = radiobox(dir.path(), &stub_bin, &["server"])
        .env("RADIOBOX_HTTP_LISTEN", "127.0.0.1:0")
        .env("RADIOBOX_DRY_RUN", "false")
        .spawn()
        .expect("spawn radiobox server");
    let output = wait_bounded(child, Duration::from_secs(60));
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    assert!(!output.status.success(), "server started: {stderr}");
    assert!(
        stderr.contains("RADIOBOX_PLAYBACK_TARGET='local' is no longer supported"),
        "{stderr}"
    );
    assert!(
        stderr.contains("delegates all playback to the resolver"),
        "{stderr}"
    );
    assert!(!marker.exists(), "mpv was spawned on the dev host");
}

// spec: live-radio/removed-laptop-local-playback-target-is-rejected
#[tokio::test]
async fn play_client_ignores_playback_target_and_goes_through_the_orchestrator() {
    let orchestrator = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mcp/tools/play_live_radio"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "ok": true,
            "tool": "play_live_radio",
            "result": { "playback_status": "ok" },
        })))
        .expect(1)
        .mount(&orchestrator)
        .await;

    let dir = tempfile::tempdir().expect("tempdir");
    let (stub_bin, marker) = mpv_stub(dir.path());
    let mut cmd = radiobox(dir.path(), &stub_bin, &["play", "radio4"]);
    cmd.env("RADIOBOX_ORCHESTRATOR_URL", orchestrator.uri());
    let output = tokio::task::spawn_blocking(move || cmd.output().expect("run radiobox play"))
        .await
        .expect("join");
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    assert!(output.status.success(), "radiobox play failed: {stderr}");
    assert!(!stderr.contains("no longer supported"), "{stderr}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Playback: ok"));
    let requests = orchestrator.received_requests().await.expect("recorded");
    assert_eq!(requests.len(), 1, "play must talk only to the orchestrator");
    let body: serde_json::Value = requests[0].body_json().expect("json body");
    assert_eq!(body["station"], "radio4");
    assert!(!marker.exists(), "radiobox play spawned mpv locally");
}

/// Run the real `radiobox` client binary (with the removed variable set)
/// against `orchestrator_url`, off the async runtime that serves it. The
/// temp dir is returned so the mpv marker can still be checked.
async fn run_client(
    orchestrator_url: &str,
    args: &'static [&'static str],
) -> (Output, tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (stub_bin, marker) = mpv_stub(dir.path());
    let mut cmd = radiobox(dir.path(), &stub_bin, args);
    cmd.env("RADIOBOX_ORCHESTRATOR_URL", orchestrator_url);
    let output = tokio::task::spawn_blocking(move || cmd.output().expect("run radiobox client"))
        .await
        .expect("join");
    (output, dir, marker)
}

/// The whole dev-host chain: `radiobox play radio4` with the removed variable
/// set → the real orchestrator → the resolver's `/play`. Live radio reaches
/// the resolver and nothing plays locally.
// spec: live-radio/removed-laptop-local-playback-target-is-rejected
#[tokio::test]
async fn play_with_playback_target_set_reaches_the_resolver_play_through_the_orchestrator() {
    let _guard = lock_env();
    let resolver = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/play"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("play/live-radio")))
        .expect(1)
        .mount(&resolver)
        .await;
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;

    let (output, _dir, marker) = run_client(&orchestrator.base_url, &["play", "radio4"]).await;
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    assert!(output.status.success(), "radiobox play failed: {stderr}");
    let plays: Vec<serde_json::Value> = resolver
        .received_requests()
        .await
        .expect("recorded")
        .iter()
        .filter(|r| r.url.path() == "/play")
        .map(|r| r.body_json().expect("json body"))
        .collect();
    assert_eq!(plays.len(), 1, "live radio must play through the resolver's /play");
    assert_eq!(plays[0]["kind"], "live_radio", "{:?}", plays[0]);
    assert_eq!(plays[0]["name"], "radio4", "{:?}", plays[0]);
    assert!(!marker.exists(), "mpv was spawned on the dev host");
}

/// A dev-host rewind: `radiobox say "rewind 30 minutes"` with the removed
/// variable set → the real orchestrator → the resolver's `/seek` with
/// `relative_back_from_live`, the request on which the resolver swaps the
/// master for the live shim (as on the Pi). Nothing plays locally.
// spec: live-radio/removed-laptop-local-playback-target-is-rejected
#[tokio::test]
async fn rewind_with_playback_target_set_goes_to_the_resolver_seek_back_from_live() {
    let _guard = lock_env();
    let resolver = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/state"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("state/playing-live")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/unpause"))
        .respond_with(ResponseTemplate::new(200).set_body_json(contract("unpause/playing")))
        .mount(&resolver)
        .await;
    Mock::given(method("POST"))
        .and(path("/seek"))
        .and(body_json(json!({ "position_s": 1800, "mode": "relative_back_from_live" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                contract("seek/rewind-from-live").with_field("rewound_s", json!(1800)),
            ),
        )
        .expect(1)
        .mount(&resolver)
        .await;
    let ollama = spawn_ollama_tool_stub(
        "playback_control",
        json!({ "action": "seek_relative", "delta_s": -1800, "heard_text": "rewind 30 minutes" }),
    )
    .await;
    let mut env = EnvGuard::default();
    env.set("RADIOBOX_RSS_BASE_URL", "http://127.0.0.1:9");
    env.set("OLLAMA_BASE_URL", &ollama.base_url);
    let orchestrator = spawn_orchestrator_with_dry_run(resolver.uri(), false).await;

    let (output, _dir, marker) =
        run_client(&orchestrator.base_url, &["say", "rewind", "30", "minutes"]).await;
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    assert!(output.status.success(), "radiobox say failed: {stderr}");
    let seeks: Vec<serde_json::Value> = resolver
        .received_requests()
        .await
        .expect("recorded")
        .iter()
        .filter(|r| r.url.path() == "/seek")
        .map(|r| r.body_json().expect("json body"))
        .collect();
    assert_eq!(
        seeks,
        vec![json!({ "position_s": 1800, "mode": "relative_back_from_live" })],
        "the rewind must go to the resolver's /seek back from live"
    );
    assert!(!marker.exists(), "mpv was spawned on the dev host");
}
