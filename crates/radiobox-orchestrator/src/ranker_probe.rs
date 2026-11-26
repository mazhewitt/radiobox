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

use radiobox_common::skill_prompts::shopping_list_tools;
use radiobox_voice::ollama;
use radiobox_voice::ranker::{rank_candidates, RankResult};
use radiobox_voice::types::{Input, VoiceError};
use radiobox_voice::VoiceConfig;
use tokio::sync::RwLock;

use crate::ranker_backend::RankerBackend;
use crate::ranker_probe_kev::probe_backend_once;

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
    pub(crate) fn healthy() -> Self {
        Self {
            ok: true,
            reason: None,
            checked_at: crate::server::now_rfc3339(),
        }
    }

    pub(crate) fn degraded(reason: impl Into<String>) -> Self {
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
        Ok(RankResult::NoMatch { .. }) => RankerProbeResult::degraded(format!(
            "ranker reported no match for the unambiguous probe query {PROBE_QUERY:?}"
        )),
        Ok(RankResult::Invalid) => RankerProbeResult::degraded(
            "ranker returned a malformed or out-of-range response".to_string(),
        ),
        Err(err) => RankerProbeResult::degraded(format!("ranker unreachable: {err:#}")),
    }
}

// ── Tool-call liveness ──────────────────────────────────────────────────
//
// The ranker probe above exercises `chat_text` (a prose completion parsed as
// JSON). It says nothing about *tool calling*, which is the shape BOTH the
// scoped per-skill intent extraction and the aggregator use, and which has its
// own failure mode: Ollama 0.30.9 broke MLX tool calls outright while prose
// completions kept working. One shared probe covers that class for every
// tool-call site (decision 2026-09-21, Maz:
// `.scratch/inference-liveness-probes/03-probe-intent-extraction-and-picker.md`)
// — three per-call-shape probes would be three times the traffic for no
// additional outage class seen so far.

/// The synthetic utterance. Deliberately the most unambiguous request in the
/// shipped shopping-list prompt (it is one of that prompt's own examples), so
/// anything other than `add_to_shopping_list` coming back is evidence of a
/// sick model rather than a defensible judgement call. The probe asserts the
/// TOOL NAME only, never the arguments — argument drift is a quality question,
/// not a liveness one.
pub const TOOL_PROBE_UTTERANCE: &str = "add spaghetti to the shopping list";

/// The only tool the probe's tool list contains, and therefore the only name a
/// healthy reply can carry.
pub const TOOL_PROBE_EXPECTED_TOOL: &str = "add_to_shopping_list";

/// Cached last-outcome of the tool-call probe. Same shape and same
/// "never-run is not healthy" rule as [`RankerProbeState`]; aliased rather
/// than duplicated so the two blocks cannot drift apart.
pub type ToolCallProbeState = RankerProbeState;

/// The probe's system prompt is the shopping-list skill's REAL scoped
/// prompt (`skills::shopping_list::SHOPPING_LIST_SCOPED_SYSTEM_PROMPT`), not
/// a copy: a prompt change that breaks tool calling in production shows up
/// here because there is only one prompt.
fn tool_probe_system_prompt() -> &'static str {
    crate::skills::shopping_list::SHOPPING_LIST_SCOPED_SYSTEM_PROMPT
}

/// The probe's request timeout is the scoped-extraction path's deadline
/// (`VoiceConfig::for_intent`, `RADIOBOX_INTENT_LLM_DEADLINE_SECS`, default
/// 15 s), not the caller's — a model that answers correctly in 40 s is a
/// live-turn failure and must read degraded here too. Everything else
/// (base URL, model) comes from the caller so tests can point at a stub.
fn tool_probe_config(cfg: &VoiceConfig) -> VoiceConfig {
    VoiceConfig {
        request_timeout_secs: VoiceConfig::for_intent().request_timeout_secs,
        ..cfg.clone()
    }
}

/// Run the REAL scoped tool-call RPC once and classify the outcome.
///
/// This is `radiobox_voice::ollama::chat(.., think = false)` — byte for byte
/// the call `skills::scoped_extract::scoped_intent_chat` makes on every scoped
/// turn — with the skill's own prompt, its deadline, and a one-entry tool list. Healthy is "a tool
/// call came back and its name is [`TOOL_PROBE_EXPECTED_TOOL`]". The reasons
/// distinguish the three failures that matter: the transport is down, the
/// model answered but emitted no tool call (the 0.30.9 class), and the model
/// emitted the wrong tool.
pub async fn probe_tool_call_once(cfg: &VoiceConfig) -> RankerProbeResult {
    let input = Input::text(TOOL_PROBE_UTTERANCE);
    let tools = shopping_list_tools();
    let cfg = tool_probe_config(cfg);
    match ollama::chat(&input, &cfg, tool_probe_system_prompt(), &tools, false).await {
        Ok(call) if call.name == TOOL_PROBE_EXPECTED_TOOL => {
            // INFO for the same reason the ranker's healthy line is: prod
            // ships `RUST_LOG=info`, and a future Grafana rule needs a
            // "zero successes" leg to clear on. The message text is the
            // match target — coloured output makes `key=value` unmatchable.
            tracing::info!(
                target: "ranker_probe",
                tool = %call.name,
                "tool-call liveness probe ok"
            );
            RankerProbeResult::healthy()
        }
        Ok(call) => RankerProbeResult::degraded(format!(
            "tool-call probe answered wrong: expected tool {TOOL_PROBE_EXPECTED_TOOL:?}, \
             got {:?}",
            call.name
        )),
        Err(err) => {
            let reason = match err.downcast_ref::<VoiceError>() {
                Some(VoiceError::OllamaUnreachable { .. }) => {
                    format!("tool-call probe unreachable: {err:#}")
                }
                Some(VoiceError::NoToolCall { .. }) => {
                    format!("tool-call probe answered wrong: no tool call in the reply ({err:#})")
                }
                _ => format!("tool-call probe returned a malformed reply: {err:#}"),
            };
            RankerProbeResult::degraded(reason)
        }
    }
}

/// Background probe loop. Sleeps `initial_delay`, then probes every `interval`
/// forever, recording each outcome. Every tick is non-fatal by construction —
/// a degradation is data, not an error, and the loop never terminates.
///
/// One tick runs the ranker probe and then the tool-call probe, sequentially
/// and on the same schedule — one cadence, one pair of env vars, and two
/// independent `/health` blocks.
pub async fn run_ranker_probe(
    cfg: VoiceConfig,
    state: Arc<RankerProbeState>,
    tool_call_state: Arc<ToolCallProbeState>,
    initial_delay: Duration,
    interval: Duration,
) {
    run_ranker_probe_for(
        RankerBackend::Gemma,
        cfg,
        state,
        tool_call_state,
        initial_delay,
        interval,
    )
    .await
}

/// [`run_ranker_probe`] with the ranker half on the configured `backend`
/// ([`crate::ranker_probe_kev::probe_backend_once`]). The tool-call half
/// always uses the Ollama `cfg`.
pub async fn run_ranker_probe_for(
    backend: RankerBackend,
    cfg: VoiceConfig,
    state: Arc<RankerProbeState>,
    tool_call_state: Arc<ToolCallProbeState>,
    initial_delay: Duration,
    interval: Duration,
) {
    tokio::time::sleep(initial_delay).await;
    let mut ticker = tokio::time::interval(interval);
    loop {
        // `interval` fires its first tick immediately, which is what we want
        // here: the startup delay has already elapsed.
        ticker.tick().await;
        let result = probe_backend_once(&backend, &cfg).await;
        if !result.ok {
            tracing::warn!(
                target: "ranker_probe",
                reason = %result.reason.as_deref().unwrap_or("unknown"),
                "ranker liveness probe DEGRADED — ambiguous on-demand queries \
                 are falling back to deterministic scoring"
            );
        }
        state.record(result).await;

        let tool_result = probe_tool_call_once(&cfg).await;
        if !tool_result.ok {
            tracing::warn!(
                target: "ranker_probe",
                reason = %tool_result.reason.as_deref().unwrap_or("unknown"),
                "tool-call liveness probe DEGRADED — scoped intent extraction \
                 and the aggregator cannot get a tool call out of the model"
            );
        }
        tool_call_state.record(tool_result).await;
    }
}

fn duration_from_lookup(
    get: crate::config::subsystems::EnvLookup<'_>,
    var: &str,
    default_secs: u64,
) -> Duration {
    let secs = get(var)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(default_secs);
    Duration::from_secs(secs)
}

/// Gap between probes, from `RADIOBOX_RANKER_PROBE_INTERVAL_SECS`; read once
/// at startup into `Config.subsystems.ranker_probe_interval`.
pub fn probe_interval_from(get: crate::config::subsystems::EnvLookup<'_>) -> Duration {
    duration_from_lookup(
        get,
        "RADIOBOX_RANKER_PROBE_INTERVAL_SECS",
        DEFAULT_INTERVAL_SECS,
    )
}

/// Delay before the first probe, from
/// `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS`; read once at startup into
/// `Config.subsystems.ranker_probe_initial_delay`.
pub fn probe_initial_delay_from(get: crate::config::subsystems::EnvLookup<'_>) -> Duration {
    duration_from_lookup(
        get,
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

    // spec: content-resolution/a-working-ranker-reports-healthy
    #[tokio::test]
    async fn healthy_when_model_returns_a_valid_in_range_index() {
        let base = spawn_stub(chat_reply("{\"index\": 1, \"reason\": \"exact\"}")).await;
        let result = probe_once(&cfg(&base)).await;
        assert!(result.ok, "expected ok probe, got {result:?}");
        assert!(result.reason.is_none(), "healthy probe carries no reason");
        assert!(!result.checked_at.is_empty());
    }

    // spec: content-resolution/an-unreachable-ranker-reports-degraded-not-silence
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
            Arc::new(ToolCallProbeState::default()),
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

    /// Evaluate `f` with both cadence vars reading `value` (or unset when
    /// `None`), through the pure lookup seam `Config` uses.
    fn with_cadence_env<T>(
        value: Option<&str>,
        f: impl FnOnce(&dyn Fn(&str) -> Option<String>) -> T,
    ) -> T {
        let value = value.map(str::to_string);
        f(&move |_var: &str| value.clone())
    }

    #[test]
    fn cadence_falls_back_to_the_compiled_in_defaults_when_unset() {
        // Pins the shipped cadence. A typo turning 900 into 9 would otherwise
        // hammer Ollama every nine seconds with nothing to catch it, and the
        // deploy template's defaults (orchestrator.env.j2) are written to
        // match these numbers.
        with_cadence_env(None, |get| {
            assert_eq!(probe_interval_from(get), Duration::from_secs(900));
            assert_eq!(probe_initial_delay_from(get), Duration::from_secs(60));
        });
    }

    #[test]
    fn zero_and_non_numeric_cadence_values_fall_back_to_the_defaults() {
        // `tokio::time::interval` PANICS on a zero period, so a `0` in the
        // env — or a stray unit suffix like "15m" — must never reach it. The
        // `> 0` filter in `duration_from_lookup` is what stands between a
        // fat-fingered deploy variable and a crash-looping orchestrator.
        with_cadence_env(Some("0"), |get| {
            assert_eq!(probe_interval_from(get), Duration::from_secs(900));
            assert_eq!(probe_initial_delay_from(get), Duration::from_secs(60));
        });
        with_cadence_env(Some("15m"), |get| {
            assert_eq!(probe_interval_from(get), Duration::from_secs(900));
            assert_eq!(probe_initial_delay_from(get), Duration::from_secs(60));
        });
        // A legitimate override still takes effect.
        with_cadence_env(Some("30"), |get| {
            assert_eq!(probe_interval_from(get), Duration::from_secs(30));
            assert_eq!(probe_initial_delay_from(get), Duration::from_secs(30));
        });
    }

    fn tool_call_reply(name: &str) -> Value {
        json!({
            "message": {
                "role": "assistant",
                "tool_calls": [{
                    "function": {"name": name, "arguments": {"item": "spaghetti", "heard_text": TOOL_PROBE_UTTERANCE}}
                }]
            },
            "done": true
        })
    }

    /// One body both probes accept: `message.content` carries the ranker's
    /// JSON index (`chat_text` ignores `tool_calls`) while `message.tool_calls`
    /// carries the tool call `ollama::chat` parses.
    fn both_probes_reply() -> Value {
        let mut body = tool_call_reply(TOOL_PROBE_EXPECTED_TOOL);
        body["message"]["content"] = json!("{\"index\": 1, \"reason\": \"exact\"}");
        body
    }

    #[tokio::test]
    async fn tool_call_probe_healthy_when_the_expected_tool_comes_back() {
        let base = spawn_stub(tool_call_reply(TOOL_PROBE_EXPECTED_TOOL)).await;
        let result = probe_tool_call_once(&cfg(&base)).await;
        assert!(result.ok, "expected ok tool-call probe, got {result:?}");
        assert!(result.reason.is_none(), "healthy probe carries no reason");
        assert!(!result.checked_at.is_empty());
    }

    #[tokio::test]
    async fn tool_call_probe_degraded_on_transport_error() {
        // Port 1 is privileged and always refused.
        let result = probe_tool_call_once(&cfg("http://127.0.0.1:1")).await;
        assert!(!result.ok, "unreachable Ollama must be degraded");
        let reason = result.reason.expect("degraded probe carries a reason");
        assert!(
            reason.contains("unreachable"),
            "transport failure must name the transport problem; got: {reason}"
        );
    }

    #[tokio::test]
    async fn tool_call_probe_degraded_answered_wrong_on_a_different_tool_name() {
        let base = spawn_stub(tool_call_reply("play_live_radio")).await;
        let result = probe_tool_call_once(&cfg(&base)).await;
        assert!(!result.ok, "a wrong tool name must be degraded");
        let reason = result.reason.expect("degraded probe carries a reason");
        assert!(
            reason.contains("answered wrong") && reason.contains("play_live_radio"),
            "a wrong tool name must be distinguishable from a transport failure \
             and must name what came back; got: {reason}"
        );
    }

    #[tokio::test]
    async fn tool_call_probe_degraded_when_the_model_replies_with_prose() {
        // No `tool_calls` and nothing call-shaped to salvage: exactly the
        // Ollama 0.30.9 tool-calling regression this probe exists to catch.
        let base = spawn_stub(chat_reply("Sure, I have added that for you.")).await;
        let result = probe_tool_call_once(&cfg(&base)).await;
        assert!(!result.ok, "a reply with no tool call must be degraded");
        let reason = result.reason.expect("degraded probe carries a reason");
        assert!(
            reason.contains("answered wrong") && reason.contains("no tool call"),
            "a missing tool call must be distinguishable from both a transport \
             failure and a wrong tool name; got: {reason}"
        );
    }

    #[tokio::test]
    async fn the_shared_loop_records_both_probes_on_one_tick() {
        let base = spawn_stub(both_probes_reply()).await;
        let ranker = Arc::new(RankerProbeState::default());
        let tool_call = Arc::new(ToolCallProbeState::default());
        let handle = tokio::spawn(run_ranker_probe(
            cfg(&base),
            ranker.clone(),
            tool_call.clone(),
            Duration::from_millis(50),
            Duration::from_secs(3600),
        ));

        let mut snap = None;
        for _ in 0..100 {
            if let Some(s) = tool_call.snapshot().await {
                snap = Some(s);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        handle.abort();

        let snap = snap.expect("the shared loop must run the tool-call probe too");
        assert!(
            snap.ok,
            "stubbed Ollama returns the expected tool: {snap:?}"
        );
        let ranker_snap = ranker
            .snapshot()
            .await
            .expect("the same tick still runs the ranker probe");
        assert!(
            ranker_snap.ok,
            "ranker probe still healthy: {ranker_snap:?}"
        );
    }

    /// The probe must send the skill's REAL prompt, not a copy. The wake-phrase
    /// rule is the line the first hand-copied version had already dropped, so
    /// it is the discriminating check.
    #[test]
    fn tool_call_probe_uses_the_shopping_list_skills_real_scoped_prompt() {
        let prompt = tool_probe_system_prompt();
        assert_eq!(
            prompt,
            crate::skills::shopping_list::SHOPPING_LIST_SCOPED_SYSTEM_PROMPT
        );
        assert!(
            prompt.contains("ignore the wake phrase"),
            "the real scoped prompt carries the wake-phrase rule; a copy that lacks it has drifted"
        );
    }

    /// A slow-but-correct model is a live-turn failure at the intent deadline,
    /// so the probe must run under that deadline, not the caller's 60 s.
    #[test]
    fn tool_call_probe_runs_under_the_intent_path_deadline() {
        let caller = VoiceConfig {
            request_timeout_secs: 60,
            ..cfg("http://127.0.0.1:1")
        };
        let probe_cfg = tool_probe_config(&caller);
        assert_eq!(
            probe_cfg.request_timeout_secs,
            VoiceConfig::for_intent().request_timeout_secs
        );
        assert_ne!(probe_cfg.request_timeout_secs, 60);
        assert_eq!(probe_cfg.ollama_base_url, caller.ollama_base_url);
    }

    #[tokio::test]
    async fn a_never_run_tool_call_probe_has_no_snapshot() {
        let state = ToolCallProbeState::default();
        assert!(
            state.snapshot().await.is_none(),
            "a tool-call probe that has never run must not read as healthy"
        );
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
