//! `.scratch/wake-warmup-boop-race/04`: the A10 gate nudge runs on a detached
//! task, and its `warmup.a10_nudge` line must still carry the caller's
//! `turn_id` so it joins the /say or WhatsApp turn in Loki (task-locals do
//! not cross `tokio::spawn`).
//!
//! This file holds ONE test on purpose. tracing caches, process-wide, whether
//! each log callsite is enabled, and a thread-scoped capturing subscriber
//! loses the line when another test thread reaches the same callsite first.
//! As a lib test beside the other nudge tests this was red in 2 of 6 full
//! runs (2026-11-10). A binary with a single test and a process-global
//! subscriber has no other thread to race.

use std::sync::{Arc, Mutex};

use radiobox_orchestrator::a10_gate::{spawn_a10_gate_nudge, NudgeResult};
use radiobox_orchestrator::eq::EqConfig;
use uuid::Uuid;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn spawned_nudge_logs_the_callers_turn_id() {
    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber)
        .expect("the only subscriber in this binary");

    // A10 on line-in and already playing: the nudge is skipped and says so.
    let a10 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/httpapi.asp"))
        .and(query_param("command", "getPlayerStatus"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(r#"{"status":"play","mode":"60"}"#),
        )
        .expect(1)
        .mount(&a10)
        .await;
    let cfg = EqConfig {
        gate_nudge_enabled: true,
        host: a10.uri().trim_start_matches("http://").to_string(),
        ..EqConfig::default()
    };

    let turn_id = Uuid::new_v4();
    // The nudge is spawned inside the turn's scope and awaited there; its log
    // line is written by the detached task, outside that scope.
    let result = radiobox_common::span::run_with_turn_id(turn_id, async {
        spawn_a10_gate_nudge(&cfg)
            .expect("an active config spawns the nudge")
            .await
            .expect("nudge task")
    })
    .await;

    assert_eq!(result, NudgeResult::Skipped);
    let out = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    let line = out
        .lines()
        .find(|l| l.contains("warmup.a10_nudge result=skipped"))
        .unwrap_or_else(|| panic!("no nudge line in: {out}"));
    assert!(line.contains(&format!("turn_id={turn_id}")), "{line}");
}
