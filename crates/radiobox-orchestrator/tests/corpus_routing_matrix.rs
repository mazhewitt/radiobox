//! Task 5: corpus routing matrix for the
//! `skill-claim-router-weather-spike` change.
//!
//! Runs the 68-utterance corpus through `SkillRouter::route` twice — once
//! with the picker flag OFF (baseline arm), once with the picker flag ON
//! (spike arm) — and records per-utterance: expected_tool, actual_tool,
//! pass/fail, route_path, picker_pick, wall-clock latency. Persists the
//! matrix to `openspec/changes/skill-claim-router-weather-spike/eval-matrix.md`
//! and computes the three subset accuracies per arm (overall, weather,
//! non-weather) used by the §5.5 decision rule.
//!
//! Gated `#[ignore]`: needs warm laptop Ollama at `OLLAMA_BASE_URL` (or
//! 127.0.0.1:11434) with `gemma4:e4b` pulled. Run with:
//!
//! ```
//! cargo test -p radiobox-orchestrator --test corpus_routing_matrix \
//!     -- --ignored --nocapture corpus_routing_matrix
//! ```
//!
//! The test deliberately makes real Ollama calls for the aggregator and
//! picker paths and real Open-Meteo / resolver calls in the dispatch
//! tails (the cost we pay for matrix attribution to a tool name we can
//! compare against expected_tool). TTS is disabled via `tts_enabled=false`
//! and dispatched audio is suppressed via `dry_run=true`.

#![cfg(test)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use radiobox_orchestrator::config::{AsrFallback, Config};
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{
    BbcSkill, LlmFallthroughSkill, NowPlayingSkill, OrchestratorContext, PlaybackControlSkill,
    RoutePath, RouteResult, ShoppingListSkill, SkillPickerRouter, SkillRouter,
    StopEverythingSkill, TimerSkill, WeatherSkill, build_llm_aggregate,
};
use radiobox_voice::eval;
use radiobox_voice::skill::{Skill, Utterance};
use radiobox_voice::VoiceConfig;

fn manifest_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .join("sounds")
        .join("manifest.toml")
}

fn matrix_output_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .join("openspec/changes/skill-claim-router-weather-spike/eval-matrix.md")
}

fn test_config() -> Config {
    Config {
        http_listen: "127.0.0.1:0".to_string(),
        resolver_url: "http://127.0.0.1:9".to_string(),
        socks_proxy: None,
        vm_ssh: None,
        dry_run: true,
        tts_url: "http://127.0.0.1:9".to_string(),
        tts_enabled: false,
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        shopping_list_group_jid: String::new(),
        timer_state_path: std::env::temp_dir()
            .join(format!("radiobox-matrix-timer-{}.json", uuid::Uuid::new_v4())),
        satellite_url: "http://127.0.0.1:9".to_string(),
        chime_file: "timer-fire.wav".to_string(),
        timers_enabled: true,
        asr_enabled: false,
        asr_url: "http://127.0.0.1:9".to_string(),
        asr_timeout_ms: 500,
        asr_fallback: AsrFallback::GemmaAudio,
        activations_enabled: false,
        activations_dir: std::env::temp_dir().join(format!(
            "radiobox-matrix-activations-{}",
            uuid::Uuid::new_v4()
        )),
        activations_cap: 10,
        activations_max_wav_bytes: 1024,
        wake_phrase_strip_regex: r"^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*".to_string(),
        preferences_path: std::env::temp_dir().join(format!(
            "radiobox-matrix-prefs-{}.json",
            uuid::Uuid::new_v4()
        )),
        // The router under test is constructed manually per-arm with or
        // without the picker; this Config flag is only relevant for the
        // `build_skill_router_for_test` helper (set per arm below).
        skill_picker_enabled: false,
    }
}

fn build_skill_router_for_arm(picker_on: bool) -> Arc<SkillRouter> {
    let llm_aggregate = build_llm_aggregate();
    let fallthrough = LlmFallthroughSkill::new(llm_aggregate);
    let fallthrough_id = fallthrough.id();

    let skill_list: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(StopEverythingSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(NowPlayingSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(BbcSkill::new()),
        Box::new(WeatherSkill::new()),
    ];

    let mut router = SkillRouter::new(skill_list, Box::new(fallthrough));
    if picker_on {
        let scoped_skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
            Box::new(WeatherSkill::new()),
        ];
        let picker = SkillPickerRouter::new(
            &scoped_skills,
            fallthrough_id,
            VoiceConfig::default(),
        );
        router = router.with_picker(picker);
    }
    Arc::new(router)
}

struct RowResult {
    transcript: String,
    expected_tool: String,
    actual_tool: Option<String>,
    pass: bool,
    route_path: RoutePath,
    picker_pick: Option<String>,
    latency_ms: u64,
    error: Option<String>,
}

async fn run_arm(label: &str, picker_on: bool, transcripts: &[(String, String)]) -> Vec<RowResult> {
    eprintln!("[matrix] arm={label} picker_on={picker_on} n={}", transcripts.len());
    let mut cfg = test_config();
    cfg.skill_picker_enabled = picker_on;
    let state = ServerState::new(cfg).expect("build server state");
    let ctx = OrchestratorContext::new(state);
    let router = build_skill_router_for_arm(picker_on);

    let mut rows = Vec::with_capacity(transcripts.len());
    for (i, (transcript, expected_tool)) in transcripts.iter().enumerate() {
        let utt = Utterance::text(transcript.clone());
        let t0 = Instant::now();
        let RouteResult {
            skill_id: _,
            result,
            route_path,
            picker_pick,
            picker_invalid_response: _,
        } = router.route(&ctx, utt).await;
        let latency_ms = t0.elapsed().as_millis() as u64;

        let (actual_tool, error) = match &result {
            Ok(outcome) => (outcome.tool.clone(), None),
            Err(failure) => (failure.tool.clone(), Some(failure.message.clone())),
        };
        let pass = actual_tool.as_deref() == Some(expected_tool.as_str());

        eprintln!(
            "[matrix] {label} {i:>2}/{n} {pass} expected={expected:<22} actual={actual:<22} route={route} pick={pick:<10} {ms}ms  «{tx}»",
            n = transcripts.len(),
            pass = if pass { "✓" } else { "✗" },
            expected = expected_tool,
            actual = actual_tool.as_deref().unwrap_or("-"),
            route = route_path.as_str(),
            pick = picker_pick.as_deref().unwrap_or("-"),
            ms = latency_ms,
            tx = transcript,
        );

        rows.push(RowResult {
            transcript: transcript.clone(),
            expected_tool: expected_tool.clone(),
            actual_tool,
            pass,
            route_path,
            picker_pick,
            latency_ms,
            error,
        });
    }
    rows
}

fn subset_accuracy(rows: &[RowResult], filter: impl Fn(&RowResult) -> bool) -> (usize, usize) {
    let subset: Vec<&RowResult> = rows.iter().filter(|r| filter(r)).collect();
    let n = subset.len();
    let passed = subset.iter().filter(|r| r.pass).count();
    (passed, n)
}

fn fmt_accuracy(passed: usize, n: usize) -> String {
    if n == 0 {
        "n/a (no entries)".to_string()
    } else {
        let pct = (passed as f64 / n as f64) * 100.0;
        format!("{passed}/{n} ({pct:.1}%)")
    }
}

fn fmt_table(rows: &[RowResult]) -> String {
    let mut out = String::new();
    out.push_str("| # | transcript | expected | actual | pass | route_path | picker_pick | latency_ms |\n");
    out.push_str("|---|------------|----------|--------|------|------------|-------------|------------|\n");
    for (i, r) in rows.iter().enumerate() {
        out.push_str(&format!(
            "| {i} | {transcript} | `{expected}` | {actual} | {pass} | `{route}` | {pick} | {ms} |\n",
            i = i + 1,
            transcript = r.transcript.replace('|', "\\|"),
            expected = r.expected_tool,
            actual = match &r.actual_tool {
                Some(t) => format!("`{t}`"),
                None => "—".to_string(),
            },
            pass = if r.pass { "✓" } else { "✗" },
            route = r.route_path.as_str(),
            pick = r.picker_pick.as_deref().unwrap_or("—"),
            ms = r.latency_ms,
        ));
    }
    out
}

#[tokio::test]
#[ignore = "requires warm laptop Ollama with gemma4:e4b; takes ~10-20 minutes wall-clock"]
async fn corpus_routing_matrix() {
    let path = manifest_path();
    if !path.exists() {
        panic!("manifest not found at {}", path.display());
    }
    let manifest = eval::load_manifest(&path).expect("manifest loads");
    let transcripts: Vec<(String, String)> = manifest
        .entries
        .iter()
        .filter_map(|e| e.transcript.clone().map(|t| (t, e.tool.clone())))
        .collect();
    assert!(!transcripts.is_empty(), "corpus is empty");

    let baseline = run_arm("baseline (picker off)", false, &transcripts).await;
    let spike = run_arm("spike    (picker on) ", true, &transcripts).await;

    // Subset accuracies.
    let (b_overall_p, b_overall_n) = subset_accuracy(&baseline, |_| true);
    let (b_weather_p, b_weather_n) = subset_accuracy(&baseline, |r| r.expected_tool == "weather_query");
    let (b_nonw_p, b_nonw_n) = subset_accuracy(&baseline, |r| r.expected_tool != "weather_query");

    let (s_overall_p, s_overall_n) = subset_accuracy(&spike, |_| true);
    let (s_weather_p, s_weather_n) = subset_accuracy(&spike, |r| r.expected_tool == "weather_query");
    let (s_nonw_p, s_nonw_n) = subset_accuracy(&spike, |r| r.expected_tool != "weather_query");

    // Apply the §5.5 decision rule.
    let weather_ok = s_weather_p as f64 / s_weather_n.max(1) as f64
        >= b_weather_p as f64 / b_weather_n.max(1) as f64;
    let nonw_ok = s_nonw_p as f64 / s_nonw_n.max(1) as f64
        >= b_nonw_p as f64 / b_nonw_n.max(1) as f64;
    let overall_ok = s_overall_p as f64 / s_overall_n.max(1) as f64
        >= b_overall_p as f64 / b_overall_n.max(1) as f64;

    let decision = if weather_ok && nonw_ok && overall_ok {
        "**SHIP THE FULL SPIKE** — default the picker flag on across hosts. Weather stays in the aggregator as the audio-only safety net (per the §3.3 reversal)."
    } else if !nonw_ok && (s_weather_p as f64 / s_weather_n.max(1) as f64)
        <= (b_weather_p as f64 / b_weather_n.max(1) as f64)
    {
        "**REVERT EVERYTHING** — non-weather subset regressed and there is no compensating weather gain. Rip out trait widening, picker, scoped weather; flip `laptop_vms.yml` back."
    } else {
        "**SHIP SCAFFOLDING ONLY** — trait widening + router + picker code stay in tree (with flag default off in inventory). Picker remains on for laptop_vms only. Do not default-on for Pi until a future spike wins the matrix."
    };

    // Write the matrix file.
    let out = matrix_output_path();
    let mut md = String::new();
    md.push_str("# Corpus routing matrix — skill-claim-router-weather-spike\n\n");
    md.push_str(&format!(
        "Generated by `cargo test -p radiobox-orchestrator --test corpus_routing_matrix -- --ignored` against warm laptop Ollama (`{}`, model `{}`).\n\n",
        VoiceConfig::default().ollama_base_url,
        VoiceConfig::default().model,
    ));
    md.push_str("## Subset accuracy\n\n");
    md.push_str("| arm | overall | weather subset | non-weather subset |\n");
    md.push_str("|-----|---------|----------------|--------------------|\n");
    md.push_str(&format!(
        "| baseline (picker off) | {} | {} | {} |\n",
        fmt_accuracy(b_overall_p, b_overall_n),
        fmt_accuracy(b_weather_p, b_weather_n),
        fmt_accuracy(b_nonw_p, b_nonw_n),
    ));
    md.push_str(&format!(
        "| spike    (picker on)  | {} | {} | {} |\n",
        fmt_accuracy(s_overall_p, s_overall_n),
        fmt_accuracy(s_weather_p, s_weather_n),
        fmt_accuracy(s_nonw_p, s_nonw_n),
    ));
    md.push_str("\n## Decision\n\n");
    md.push_str(decision);
    md.push_str("\n\n");
    md.push_str("**Decision rule (from `tasks.md` §5.5, revised after the §3.3 reversal):**\n");
    md.push_str("- Ship full iff spike weather ≥ baseline weather AND spike non-weather ≥ baseline non-weather AND spike overall ≥ baseline overall.\n");
    md.push_str("- Revert iff spike non-weather regresses AND there is no compensating weather gain.\n");
    md.push_str("- Otherwise: ship scaffolding only.\n\n");
    md.push_str("## Rollback path\n\n");
    md.push_str("Flip `RADIOBOX_SKILL_PICKER=0` in the host's orchestrator env (or `radiobox_skill_picker: \"0\"` in the inventory group_vars / host_vars) and restart `radiobox-orchestrator.service`. No rebuild required.\n\n");
    md.push_str("## Baseline arm (picker off)\n\n");
    md.push_str(&fmt_table(&baseline));
    md.push_str("\n## Spike arm (picker on)\n\n");
    md.push_str(&fmt_table(&spike));

    std::fs::write(&out, md).expect("write eval-matrix.md");
    eprintln!("[matrix] wrote {}", out.display());

    // Print a one-line decision summary so the test output is the canonical
    // source of truth for the matrix outcome.
    eprintln!(
        "[matrix] baseline overall={}, weather={}, non-weather={}",
        fmt_accuracy(b_overall_p, b_overall_n),
        fmt_accuracy(b_weather_p, b_weather_n),
        fmt_accuracy(b_nonw_p, b_nonw_n),
    );
    eprintln!(
        "[matrix] spike    overall={}, weather={}, non-weather={}",
        fmt_accuracy(s_overall_p, s_overall_n),
        fmt_accuracy(s_weather_p, s_weather_n),
        fmt_accuracy(s_nonw_p, s_nonw_n),
    );
    eprintln!("[matrix] {}", decision);
}
