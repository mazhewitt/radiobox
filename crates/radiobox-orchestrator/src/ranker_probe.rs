//! Synthetic liveness probe for the on-demand LLM ranker.
//!
//! # Why this exists
//!
//! The LLM ranker was 100% dead in prod for a month (2026-06-15 → 2026-07-12)
//! and nothing noticed: every ambiguous on-demand query blind-played the merged
//! candidate at index 0, and the only symptom was "search is a bit rubbish".
//! The existing 24-hour `rank_path` fallback-rate alert cannot close the gap —
//! it needs ≥3 LLM-branch outcomes in the window, so it cannot distinguish a
//! healthy ranker from *no on-demand traffic at all*. A quiet alert is not
//! evidence of health.
//!
//! So: run a fixed two-candidate list through the REAL
//! [`radiobox_voice::ranker::rank_candidates`] on a slow schedule, and surface
//! the last outcome on `/health`. Nothing here reimplements any part of the
//! ranking call — exercising the same code path the live turn uses (including
//! the `think: false` fix the outage was about) is the entire value of the
//! probe. No playback, no audio, no resolver call: it can run unattended at any
//! hour without disturbing the household.
//!
//! # Why it is a background task and not a `/health` (or `?deep=1`) call
//!
//! `/health` drives Quadlet `HealthOnFailure=kill` on a `--max-time 10` budget
//! (`radiobox-orchestrator.container.j2`). `http::status::get_health` already
//! runs its four dependency probes concurrently rather than serially precisely
//! so their timeouts cannot sum past that budget and false-kill a live
//! orchestrator. An LLM call is multi-second and unbounded in practice, so it
//! has no business on that path even behind a query parameter. It runs here, on
//! its own schedule, and `/health` reports only the cached result.
//!
//! # Why a degraded probe is informational only
//!
//! See [`crate::server::RankerHealth`]: a dead Ollama is not an orchestrator
//! liveness failure, and letting it fail `/health` would turn an Ollama outage
//! into a container restart storm.

use std::sync::Arc;
use std::time::Duration;

use radiobox_voice::ranker::{rank_candidates, RankResult};
use radiobox_voice::VoiceConfig;
use tokio::sync::RwLock;

/// The synthetic query. It is deliberately unambiguous against
/// [`PROBE_CANDIDATES`] so that a `null` answer is real evidence of a sick
/// ranker rather than a defensible judgement call.
///
/// Note: the originating issue warns that the probe query must not be "an
/// exact title that short-circuits". That trap belongs to the *spoken*
/// end-to-end verification, where the deterministic confidence band decides
/// whether the ranker is reached at all. This probe calls `rank_candidates`
/// directly and so bypasses the band entirely — short-circuiting is simply not
/// in play here, and the query does not need to be contorted to avoid it.
pub const PROBE_QUERY: &str = "the shipping forecast";

/// A fixed two-candidate list. Two is the smallest list where an index carries
/// information, and fixing it keeps the probe's cost and its expected answer
/// constant over time.
pub const PROBE_CANDIDATES: &[&str] = &["The Archers", "Shipping Forecast"];

/// Default gap between probes. `keep_alive: "24h"` keeps the model resident, so
/// a low frequency costs essentially nothing while still catching a regression
/// the same working day.
const DEFAULT_INTERVAL_SECS: u64 = 900;

/// Default delay before the *first* probe. Not zero: a cold start is already
/// competing with the ASR warmup and the browser launch, and the probe has no
/// business joining that stampede — it is a trend signal, not a boot gate.
const DEFAULT_INITIAL_DELAY_SECS: u64 = 60;

/// Outcome of one probe. `ok` is the whole signal; `reason` explains a
/// degradation; `checked_at` is load-bearing, not decoration — "the probe says
/// ok" is meaningless if you cannot tell it last ran three days ago.
#[derive(Debug, Clone)]
pub struct RankerProbeResult {
    pub ok: bool,
    pub reason: Option<String>,
    pub checked_at: String,
}

impl RankerProbeResult {
    fn healthy() -> Self {
        Self {
            ok: true,
            reason: None,
            checked_at: crate::server::now_rfc3339(),
        }
    }

    fn degraded(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            reason: Some(reason.into()),
            checked_at: crate::server::now_rfc3339(),
        }
    }
}

/// Cached last-probe outcome. `None` until the first probe completes — a
/// never-run probe must never read as healthy.
#[derive(Debug, Default)]
pub struct RankerProbeState {
    last: RwLock<Option<RankerProbeResult>>,
}

impl RankerProbeState {
    pub async fn record(&self, result: RankerProbeResult) {
        *self.last.write().await = Some(result);
    }

    /// In-memory read, no network I/O — safe on the liveness-critical
    /// `/health` path.
    pub async fn snapshot(&self) -> Option<RankerProbeResult> {
        self.last.read().await.clone()
    }
}

/// Run the real ranking call once and classify the outcome.
///
/// Healthy is "a valid in-range index came back". We deliberately do NOT
/// require the *correct* index: `rank_candidates` has already validated the
/// range, and demanding a specific pick would make ordinary model
/// non-determinism read as a liveness failure. Everything else — transport
/// failure, malformed reply, out-of-range index, and an explicit `null` on an
/// unambiguous query — is degraded, with a reason that distinguishes "answered
/// wrong" from "didn't answer".
pub async fn probe_once(cfg: &VoiceConfig) -> RankerProbeResult {
    match rank_candidates(PROBE_QUERY, PROBE_CANDIDATES, cfg).await {
        Ok(RankResult::Picked { index, .. }) => {
            // INFO, not DEBUG: prod ships `RUST_LOG=info`
            // (deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2),
            // so a debug line never reaches Loki and the Grafana rule
            // (ranker-probe-degraded.yml) had no "zero successes" leg to clear
            // on. One line per probe — every 15 min by default — is negligible
            // volume. The message text is the match target: orchestrator
            // output is ANSI-coloured, so `key=value` pairs are not contiguous.
            tracing::info!(
                target: "ranker_probe",
                index,
                "ranker liveness probe ok"
            );
            RankerProbeResult::healthy()
        }
        Ok(RankResult::NoMatch) => RankerProbeResult::degraded(format!(
            "ranker reported no match for the unambiguous probe query {PROBE_QUERY:?}"
        )),
        Ok(RankResult::Invalid) => RankerProbeResult::degraded(
            "ranker returned a malformed or out-of-range response".to_string(),
        ),
        Err(err) => RankerProbeResult::degraded(format!("ranker unreachable: {err:#}")),
    }
}

/// Background probe loop. Sleeps `initial_delay`, then probes every `interval`
/// forever, recording each outcome. Every tick is non-fatal by construction —
/// a degradation is data, not an error, and the loop never terminates.
pub async fn run_ranker_probe(
    cfg: VoiceConfig,
    state: Arc<RankerProbeState>,
    initial_delay: Duration,
    interval: Duration,
) {
    tokio::time::sleep(initial_delay).await;
    let mut ticker = tokio::time::interval(interval);
    loop {
        // `interval` fires its first tick immediately, which is what we want
        // here: the startup delay has already elapsed.
        ticker.tick().await;
        let result = probe_once(&cfg).await;
        if !result.ok {
            tracing::warn!(
                target: "ranker_probe",
                reason = %result.reason.as_deref().unwrap_or("unknown"),
                "ranker liveness probe DEGRADED — ambiguous on-demand queries \
                 are falling back to deterministic scoring"
            );
        }
        state.record(result).await;
    }
}

fn duration_from_env(var: &str, default_secs: u64) -> Duration {
    let secs = std::env::var(var)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(default_secs);
    Duration::from_secs(secs)
}

/// Gap between probes, from `RADIOBOX_RANKER_PROBE_INTERVAL_SECS`.
pub fn probe_interval() -> Duration {
    duration_from_env("RADIOBOX_RANKER_PROBE_INTERVAL_SECS", DEFAULT_INTERVAL_SECS)
}

/// Delay before the first probe, from
/// `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS`.
pub fn probe_initial_delay() -> Duration {
    duration_from_env(
        "RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS",
        DEFAULT_INITIAL_DELAY_SECS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn cfg(base_url: &str) -> VoiceConfig {
        VoiceConfig {
            ollama_base_url: base_url.to_string(),
            model: "gemma4:e4b".to_string(),
            keep_alive: "1m".to_string(),
            request_timeout_secs: 10,
        }
    }

    /// Minimal Ollama `/api/chat` stub returning a fixed body. `make
    /// test-local` never touches a real Ollama.
    async fn spawn_stub(body: Value) -> String {
        use axum::{routing::post, Json, Router};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new().route(
                    "/api/chat",
                    post(move || {
                        let b = body.clone();
                        async move { Json(b) }
                    }),
                ),
            )
            .await
            .ok();
        });
        format!("http://{addr}")
    }

    fn chat_reply(content: &str) -> Value {
        json!({
            "message": {"role": "assistant", "content": content},
            "done": true
        })
    }

    #[tokio::test]
    async fn healthy_when_model_returns_a_valid_in_range_index() {
        let base = spawn_stub(chat_reply("{\"index\": 1, \"reason\": \"exact\"}")).await;
        let result = probe_once(&cfg(&base)).await;
        assert!(result.ok, "expected ok probe, got {result:?}");
        assert!(result.reason.is_none(), "healthy probe carries no reason");
        assert!(!result.checked_at.is_empty());
    }

    #[tokio::test]
    async fn degraded_on_transport_error() {
        // Port 1 is privileged and always refused.
        let result = probe_once(&cfg("http://127.0.0.1:1")).await;
        assert!(!result.ok, "unreachable Ollama must be degraded");
        let reason = result.reason.expect("degraded probe carries a reason");
        assert!(
            reason.contains("unreachable") || reason.contains("POST"),
            "transport failure must name the transport problem; got: {reason}"
        );
    }

    #[tokio::test]
    async fn degraded_on_malformed_json() {
        let base = spawn_stub(chat_reply("not json at all")).await;
        let result = probe_once(&cfg(&base)).await;
        assert!(!result.ok, "malformed reply must be degraded");
        let reason = result.reason.expect("degraded probe carries a reason");
        assert!(
            reason.contains("malformed") || reason.contains("out-of-range"),
            "malformed reply must be distinguishable from a transport failure; got: {reason}"
        );
    }

    #[tokio::test]
    async fn degraded_on_out_of_range_index() {
        let base = spawn_stub(chat_reply("{\"index\": 99, \"reason\": \"oops\"}")).await;
        let result = probe_once(&cfg(&base)).await;
        assert!(!result.ok, "out-of-range index must be degraded");
        assert!(result.reason.is_some());
    }

    #[tokio::test]
    async fn degraded_on_null_index() {
        // The probe query is unambiguous against the fixed candidate list, so
        // an explicit `null` means the ranker is not doing its job.
        let base = spawn_stub(chat_reply("{\"index\": null, \"reason\": \"none\"}")).await;
        let result = probe_once(&cfg(&base)).await;
        assert!(!result.ok, "null index must be degraded");
        let reason = result.reason.expect("degraded probe carries a reason");
        assert!(
            reason.contains("no match"),
            "null index must be distinguishable from malformed; got: {reason}"
        );
    }

    #[tokio::test]
    async fn a_never_run_probe_is_distinguishable_from_a_passed_one() {
        let state = RankerProbeState::default();
        assert!(
            state.snapshot().await.is_none(),
            "a probe that has never run has no snapshot"
        );

        state
            .record(RankerProbeResult {
                ok: true,
                reason: None,
                checked_at: "2026-07-27T00:00:00Z".to_string(),
            })
            .await;
        let snap = state.snapshot().await.expect("recorded probe");
        assert!(snap.ok);
        assert_eq!(snap.checked_at, "2026-07-27T00:00:00Z");
    }

    #[tokio::test]
    async fn background_loop_records_a_result_and_respects_the_initial_delay() {
        let base = spawn_stub(chat_reply("{\"index\": 1, \"reason\": \"exact\"}")).await;
        let state = Arc::new(RankerProbeState::default());
        let handle = tokio::spawn(run_ranker_probe(
            cfg(&base),
            state.clone(),
            Duration::from_millis(150),
            Duration::from_secs(3600),
        ));

        // The first probe must NOT fire at t=0 — a cold start is already busy
        // with ASR warmup and the browser launch.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            state.snapshot().await.is_none(),
            "the first probe must not fire during the startup stampede"
        );

        tokio::time::sleep(Duration::from_millis(600)).await;
        let snap = state.snapshot().await.expect("probe ran after the delay");
        assert!(snap.ok, "stubbed Ollama answers correctly: {snap:?}");
        handle.abort();
    }

    /// Serialises the process-wide env mutation in the two cadence tests.
    fn env_lock() -> &'static std::sync::Mutex<()> {
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
    }

    /// Run `f` with both cadence vars set to `value` (or unset when `None`),
    /// restoring whatever was there before.
    fn with_cadence_env<T>(value: Option<&str>, f: impl FnOnce() -> T) -> T {
        const VARS: [&str; 2] = [
            "RADIOBOX_RANKER_PROBE_INTERVAL_SECS",
            "RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS",
        ];
        let _guard = env_lock().lock().unwrap_or_else(|e| e.into_inner());
        let previous: Vec<_> = VARS.iter().map(|v| (*v, std::env::var(v).ok())).collect();
        for var in VARS {
            match value {
                Some(v) => std::env::set_var(var, v),
                None => std::env::remove_var(var),
            }
        }
        let out = f();
        for (var, prev) in previous {
            match prev {
                Some(v) => std::env::set_var(var, v),
                None => std::env::remove_var(var),
            }
        }
        out
    }

    #[test]
    fn cadence_falls_back_to_the_compiled_in_defaults_when_unset() {
        // Pins the shipped cadence. A typo turning 900 into 9 would otherwise
        // hammer Ollama every nine seconds with nothing to catch it, and the
        // deploy template's defaults (orchestrator.env.j2) are written to
        // match these numbers.
        with_cadence_env(None, || {
            assert_eq!(probe_interval(), Duration::from_secs(900));
            assert_eq!(probe_initial_delay(), Duration::from_secs(60));
        });
    }

    #[test]
    fn zero_and_non_numeric_cadence_values_fall_back_to_the_defaults() {
        // `tokio::time::interval` PANICS on a zero period, so a `0` in the
        // env — or a stray unit suffix like "15m" — must never reach it. The
        // `> 0` filter in `duration_from_env` is what stands between a
        // fat-fingered deploy variable and a crash-looping orchestrator.
        with_cadence_env(Some("0"), || {
            assert_eq!(probe_interval(), Duration::from_secs(900));
            assert_eq!(probe_initial_delay(), Duration::from_secs(60));
        });
        with_cadence_env(Some("15m"), || {
            assert_eq!(probe_interval(), Duration::from_secs(900));
            assert_eq!(probe_initial_delay(), Duration::from_secs(60));
        });
        // A legitimate override still takes effect.
        with_cadence_env(Some("30"), || {
            assert_eq!(probe_interval(), Duration::from_secs(30));
            assert_eq!(probe_initial_delay(), Duration::from_secs(30));
        });
    }

    #[tokio::test]
    async fn probe_uses_a_fixed_two_candidate_list() {
        assert_eq!(
            PROBE_CANDIDATES.len(),
            2,
            "an index over fewer than two candidates carries no information"
        );
    }
}
