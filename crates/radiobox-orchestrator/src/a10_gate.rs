//! Nudge the AudioPro A10's line-in signal-sense gate before unprompted
//! speech (WhatsApp-initiated turns, `POST /say`) — the orchestrator-side twin
//! of the satellite's wake-path nudge (`satellite/src/a10_gate.py`).
//!
//! In a "deaf spell" the gate ignores the piper lead-in, but
//! `setPlayerCmd:resume` while stopped on line-in opens it
//! (`.scratch/wake-warmup-boop-race/02`, `04`). The piper lead-in stays.
//!
//! Guarded: `resume` is sent ONLY on `mode == "60"` AND `status == "stop"`;
//! in any other mode it would unpause whatever the A10 last streamed itself
//! (Spotify Connect / AirPlay). Best-effort: never panics, logs one
//! `warmup.a10_nudge result=sent|skipped|error` line per attempt, and does
//! NOT feed [`crate::eq::A10State`] — a missed nudge is not an EQ apply and
//! must not move `/health`. Gated by its own switch
//! ([`EqConfig::gate_nudge_active`]), not the EQ one.

use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::eq::{EqConfig, EQ_SCHEMES};

/// `getPlayerStatus` `mode` while the A10 sits on line-in. Undocumented
/// LinkPlay value; mirrors `LINE_IN_MODE` in `satellite/src/a10_gate.py`.
const LINE_IN_MODE: &str = "60";

/// Per-request ceiling, regardless of the (longer) EQ timeout. Matches the
/// satellite's `_TIMEOUT_S`.
const NUDGE_TIMEOUT: Duration = Duration::from_millis(1500);

/// Outcome of one [`nudge_a10_gate`] attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NudgeResult {
    /// Nudge disabled or no A10 host (VM): nothing sent, nothing logged.
    Off,
    /// `setPlayerCmd:resume` sent (A10 was stopped on line-in).
    Sent,
    /// A10 already playing, or on a mode other than line-in.
    Skipped,
    /// Unreachable, timed out, or an unparseable status.
    Error,
}

/// One guarded nudge attempt. `turn_id` is logged on the result line so it
/// joins the /say or WhatsApp turn in Loki.
pub async fn nudge_a10_gate(cfg: &EqConfig, turn_id: Option<Uuid>) -> NudgeResult {
    if !cfg.gate_nudge_active() {
        return NudgeResult::Off;
    }
    let started = Instant::now();
    let turn = turn_id.map(|u| u.to_string()).unwrap_or_default();
    let outcome = match tokio::time::timeout(NUDGE_TIMEOUT * 2, attempt(cfg)).await {
        Ok(r) => r,
        Err(_) => Err("timed out".to_string()),
    };
    let ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok((result, status, mode)) => {
            let label = if result == NudgeResult::Sent {
                "sent"
            } else {
                "skipped"
            };
            tracing::info!(target: "eq", turn_id = %turn, %status, %mode, ms, "warmup.a10_nudge result={label}");
            result
        }
        Err(err) => {
            tracing::warn!(target: "eq", turn_id = %turn, ms, %err, "warmup.a10_nudge result=error");
            NudgeResult::Error
        }
    }
}

/// Fire [`nudge_a10_gate`] on a detached task so the speech path never waits
/// on it, carrying the caller's `turn_id` across the spawn (task-locals do
/// not cross `tokio::spawn`). `None` (and no task) when the nudge is off.
pub fn spawn_a10_gate_nudge(cfg: &EqConfig) -> Option<tokio::task::JoinHandle<NudgeResult>> {
    if !cfg.gate_nudge_active() {
        return None;
    }
    let cfg = cfg.clone();
    let turn_id = radiobox_common::span::current_turn_id();
    Some(tokio::spawn(
        async move { nudge_a10_gate(&cfg, turn_id).await },
    ))
}

async fn attempt(cfg: &EqConfig) -> Result<(NudgeResult, String, String), String> {
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(cfg.timeout.min(NUDGE_TIMEOUT))
        .build()
        .map_err(|e| e.to_string())?;
    let mut last_err = String::new();
    for scheme in EQ_SCHEMES {
        let body = match get_command(&client, scheme, &cfg.host, "getPlayerStatus").await {
            Ok(b) => b,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        let player: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| format!("bad status: {e}"))?;
        let field = |k: &str| match player.get(k) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => "None".to_string(),
        };
        let (status, mode) = (field("status"), field("mode"));
        if status != "stop" || mode != LINE_IN_MODE {
            return Ok((NudgeResult::Skipped, status, mode));
        }
        get_command(&client, scheme, &cfg.host, "setPlayerCmd:resume")
            .await
            .map_err(|e| format!("resume failed: {e}"))?;
        return Ok((NudgeResult::Sent, status, mode));
    }
    Err(format!("unreachable on https and http: {last_err}"))
}

async fn get_command(
    client: &reqwest::Client,
    scheme: &str,
    host: &str,
    command: &str,
) -> reqwest::Result<String> {
    let host = host.trim().trim_end_matches('/');
    let url = format!("{scheme}://{host}/httpapi.asp?command={command}");
    client
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn cfg_for(host: String) -> EqConfig {
        EqConfig {
            gate_nudge_enabled: true,
            host,
            ..EqConfig::default()
        }
    }

    fn host_of(uri: &str) -> String {
        uri.trim_start_matches("http://").to_string()
    }

    async fn mount_status(server: &MockServer, body: &str) {
        Mock::given(method("GET"))
            .and(path("/httpapi.asp"))
            .and(query_param("command", "getPlayerStatus"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body.to_string()))
            .expect(1)
            .mount(server)
            .await;
    }

    async fn mount_resume(server: &MockServer, times: u64) {
        Mock::given(method("GET"))
            .and(path("/httpapi.asp"))
            .and(query_param("command", "setPlayerCmd:resume"))
            .respond_with(ResponseTemplate::new(200).set_body_string("OK"))
            .expect(times)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn nudge_sends_resume_on_line_in_stop() {
        let server = MockServer::start().await;
        mount_status(
            &server,
            r#"{"type":"0","status":"stop","mode":"60","vol":"40"}"#,
        )
        .await;
        mount_resume(&server, 1).await;
        let cfg = cfg_for(host_of(&server.uri()));
        assert_eq!(nudge_a10_gate(&cfg, None).await, NudgeResult::Sent);
    }

    #[tokio::test]
    async fn nudge_skips_when_line_in_already_playing() {
        let server = MockServer::start().await;
        mount_status(&server, r#"{"status":"play","mode":"60"}"#).await;
        mount_resume(&server, 0).await;
        let cfg = cfg_for(host_of(&server.uri()));
        assert_eq!(nudge_a10_gate(&cfg, None).await, NudgeResult::Skipped);
    }

    #[tokio::test]
    async fn nudge_skips_stopped_non_line_in_mode() {
        // resume here would unpause whatever the A10 last streamed itself
        // (Spotify Connect / AirPlay) — the mode guard is load-bearing.
        for body in [
            r#"{"status":"stop","mode":"31"}"#,
            r#"{"status":"pause","mode":"60"}"#,
            r#"{"status":"stop"}"#,
        ] {
            let server = MockServer::start().await;
            mount_status(&server, body).await;
            mount_resume(&server, 0).await;
            let cfg = cfg_for(host_of(&server.uri()));
            assert_eq!(
                nudge_a10_gate(&cfg, None).await,
                NudgeResult::Skipped,
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn nudge_unparseable_status_is_error_and_no_resume() {
        let server = MockServer::start().await;
        mount_status(&server, "not json").await;
        mount_resume(&server, 0).await;
        let cfg = cfg_for(host_of(&server.uri()));
        assert_eq!(nudge_a10_gate(&cfg, None).await, NudgeResult::Error);
    }

    #[tokio::test]
    async fn nudge_unreachable_host_is_error_not_panic() {
        let cfg = cfg_for("127.0.0.1:1".into());
        assert_eq!(nudge_a10_gate(&cfg, None).await, NudgeResult::Error);
    }

    #[tokio::test]
    async fn nudge_is_off_without_host_or_when_its_switch_is_off() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        // The rollback flag: EQ on, nudge off → no request at all.
        let switched_off = EqConfig {
            enabled: true,
            gate_nudge_enabled: false,
            host: host_of(&server.uri()),
            ..EqConfig::default()
        };
        assert_eq!(nudge_a10_gate(&switched_off, None).await, NudgeResult::Off);
        assert!(spawn_a10_gate_nudge(&switched_off).is_none());
        let no_host = cfg_for(String::new());
        assert_eq!(nudge_a10_gate(&no_host, None).await, NudgeResult::Off);
        assert!(spawn_a10_gate_nudge(&no_host).is_none());
    }

    #[tokio::test]
    async fn nudge_does_not_need_the_eq_switch() {
        // Independent switches: EQ off must not silence the nudge.
        let server = MockServer::start().await;
        mount_status(&server, r#"{"status":"stop","mode":"60"}"#).await;
        mount_resume(&server, 1).await;
        let cfg = EqConfig {
            enabled: false,
            ..cfg_for(host_of(&server.uri()))
        };
        assert_eq!(nudge_a10_gate(&cfg, None).await, NudgeResult::Sent);
    }

    #[tokio::test]
    async fn nudge_is_bounded_by_short_timeout() {
        // A hung A10 must not hold a nudge beyond its own short budget,
        // even when the EQ timeout is configured longer.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("command", "getPlayerStatus"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"status":"stop","mode":"60"}"#)
                    .set_delay(Duration::from_secs(10)),
            )
            .mount(&server)
            .await;
        mount_resume(&server, 0).await;
        let mut cfg = cfg_for(host_of(&server.uri()));
        cfg.timeout = Duration::from_secs(30);
        let started = Instant::now();
        assert_eq!(nudge_a10_gate(&cfg, None).await, NudgeResult::Error);
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn spawned_nudge_runs_in_background_and_reports() {
        let server = MockServer::start().await;
        mount_status(&server, r#"{"status":"stop","mode":"60"}"#).await;
        mount_resume(&server, 1).await;
        let cfg = cfg_for(host_of(&server.uri()));
        let handle = spawn_a10_gate_nudge(&cfg).expect("active config spawns");
        assert_eq!(handle.await.unwrap(), NudgeResult::Sent);
    }

    /// Captures formatted log lines so the turn_id field can be asserted.
    #[derive(Clone, Default)]
    struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Captured {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn spawned_nudge_logs_the_callers_turn_id() {
        let server = MockServer::start().await;
        mount_status(&server, r#"{"status":"play","mode":"60"}"#).await;
        let cfg = cfg_for(host_of(&server.uri()));
        let buf = Captured::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        let _g = tracing::subscriber::set_default(subscriber);
        let id = Uuid::new_v4();
        let handle = radiobox_common::span::run_with_turn_id(id, async {
            spawn_a10_gate_nudge(&cfg).expect("active")
        })
        .await;
        // The spawned task runs on this (current-thread) runtime, so the
        // thread-local default subscriber above sees its log line.
        assert_eq!(handle.await.unwrap(), NudgeResult::Skipped);
        let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(out.contains("warmup.a10_nudge result=skipped"), "{out}");
        assert!(out.contains(&format!("turn_id={id}")), "{out}");
    }
}
