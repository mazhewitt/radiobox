//! Task 5: corpus routing matrix for the
//! `skill-claim-router-weather-spike` change.
//!
//! Runs the 68-utterance corpus through `SkillRouter::route` twice — once
//! with the picker flag OFF (baseline arm), once with the picker flag ON
//! (spike arm) — and records per-utterance: expected_tool, actual_tool,
//! pass/fail, route_path, picker_pick, wall-clock latency. Persists the
//! matrix to `target/evals/eval-matrix-weather-spike.md`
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

use radiobox_orchestrator::config::Config;
use radiobox_orchestrator::server::ServerState;
use radiobox_orchestrator::skills::{
    BbcSkill, LlmAggregate, LlmFallthroughSkill, MathsSkill, NowPlayingSkill, OrchestratorContext,
    PickerConfig, PickerKind, PlaybackControlSkill, RoutePath, RouteResult, ShoppingListSkill,
    SkillRouter, SpotifySkill, StopEverythingSkill, TimerSkill, WeatherSkill,
};
use radiobox_orchestrator::spotify::SpotifyClient;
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

/// Directory for generated eval reports: `RADIOBOX_EVAL_OUT_DIR`, else the
/// gitignored `<workspace>/target/evals/`. The source changes these matrices
/// were written for are archived, so reports never land under `openspec/`.
fn eval_out_dir() -> PathBuf {
    let dir = resolve_eval_out_dir(std::env::var_os("RADIOBOX_EVAL_OUT_DIR"));
    std::fs::create_dir_all(&dir).expect("create eval output dir");
    dir
}

/// Pure resolution of the eval output dir (no filesystem side effects), so
/// the default and the override are both observable from a plain unit test.
fn resolve_eval_out_dir(override_dir: Option<std::ffi::OsString>) -> PathBuf {
    override_dir.map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir")
            .parent()
            .expect("workspace root")
            .join("target/evals")
    })
}

const MATRIX_FILE_WEATHER_SPIKE: &str = "eval-matrix-weather-spike.md";
const MATRIX_FILE_S36: &str = "eval-matrix-s36.md";
const MATRIX_FILE_S37: &str = "eval-matrix-s37.md";

fn matrix_output_path() -> PathBuf {
    eval_out_dir().join(MATRIX_FILE_WEATHER_SPIKE)
}

fn matrix_output_path_s36() -> PathBuf {
    eval_out_dir().join(MATRIX_FILE_S36)
}

fn test_config() -> Config {
    Config {
        tts_timeout_secs: 10,
        whatsapp_bridge_url: "http://127.0.0.1:9".to_string(),
        timers_enabled: true,
        asr_timeout_ms: 500,
        // The router under test is constructed manually per-arm with or
        // without the picker; this Config flag is only relevant for the
        // `build_skill_router_for_test` helper (set per arm below).
        skill_picker_enabled: false,
        ..Config::test_default()
    }
}

/// Per-arm picker configuration: which skills are advertised, which
/// mechanism the picker uses, and the classifier weights path/threshold
/// (only consulted when `kind != Llm`).
#[derive(Clone)]
struct ArmPickerSpec {
    advertised: Vec<String>,
    kind: PickerKind,
    weights_path: Option<PathBuf>,
    confidence_threshold: f32,
}

impl ArmPickerSpec {
    fn llm(advertised: &[&str]) -> Self {
        Self {
            advertised: advertised.iter().map(|s| s.to_string()).collect(),
            kind: PickerKind::Llm,
            weights_path: None,
            confidence_threshold: 0.7,
        }
    }

    #[allow(dead_code)] // used by classifier/hybrid arms once those run
    fn classifier(advertised: &[&str], weights: PathBuf, threshold: f32) -> Self {
        Self {
            advertised: advertised.iter().map(|s| s.to_string()).collect(),
            kind: PickerKind::Classifier,
            weights_path: Some(weights),
            confidence_threshold: threshold,
        }
    }

    #[allow(dead_code)]
    fn hybrid(advertised: &[&str], weights: PathBuf, threshold: f32) -> Self {
        Self {
            advertised: advertised.iter().map(|s| s.to_string()).collect(),
            kind: PickerKind::Hybrid,
            weights_path: Some(weights),
            confidence_threshold: threshold,
        }
    }
}

/// Build a router with a configurable advertised set. `advertised` is
/// the list of skill ids (e.g. `["weather", "bbc"]`) that participate in
/// the picker. Empty list = picker off. LLM-mechanism only; for
/// classifier/hybrid arms use [`build_skill_router_with_spec`].
fn build_skill_router_with_advertised(advertised: &[&str]) -> Arc<SkillRouter> {
    build_skill_router_with_spec(&ArmPickerSpec::llm(advertised))
}

fn build_skill_router_with_spec(spec: &ArmPickerSpec) -> Arc<SkillRouter> {
    // Aggregator mirrors what `server.rs` constructs via
    // `LlmAggregate::from_registry`: all nine skills in their declared
    // `aggregator_order`. We construct the list by hand here (rather than
    // running the full registry) because the corpus test owns its own
    // dispatch-phase skill ordering and uses the aggregator only for the
    // fallthrough path. SpotifyClient is degraded — the aggregator never
    // dispatches against the client, only reads static prompt fragments
    // and tool schemas.
    let degraded_spotify = Arc::new(SpotifyClient::degraded_for_test());
    let bbc_provider = Arc::new(radiobox_orchestrator::playback_memory::PlaybackMemory::new());
    let aggregator_skills: Vec<Box<dyn Skill<OrchestratorContext>>> = vec![
        Box::new(BbcSkill::new()),
        Box::new(PlaybackControlSkill::new()),
        Box::new(NowPlayingSkill::new()),
        Box::new(ShoppingListSkill::new()),
        Box::new(TimerSkill::new()),
        Box::new(StopEverythingSkill::new()),
        Box::new(WeatherSkill::new()),
        Box::new(SpotifySkill::new(degraded_spotify, bbc_provider)),
        Box::new(MathsSkill::new()),
    ];
    let llm_aggregate = LlmAggregate::from_skills(&aggregator_skills);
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
        Box::new(MathsSkill::new()),
    ];

    let mut router = SkillRouter::new(skill_list, Box::new(fallthrough));
    if !spec.advertised.is_empty() {
        let mut scoped_skills: Vec<Box<dyn Skill<OrchestratorContext>>> = Vec::new();
        for id in &spec.advertised {
            match id.as_str() {
                "weather" => scoped_skills.push(Box::new(WeatherSkill::new())),
                "bbc" => scoped_skills.push(Box::new(BbcSkill::new())),
                "timer" => scoped_skills.push(Box::new(TimerSkill::new())),
                "shopping-list" => scoped_skills.push(Box::new(ShoppingListSkill::new())),
                "maths" => scoped_skills.push(Box::new(MathsSkill::new())),
                other => panic!("unknown scoped-skill id `{other}` in advertised set"),
            }
        }
        let picker_cfg = PickerConfig {
            fallthrough_id,
            voice_config: VoiceConfig::default(),
            kind: spec.kind,
            classifier_weights_path: spec.weights_path.clone(),
            confidence_threshold: spec.confidence_threshold,
        };
        router = router.with_picker(&scoped_skills, picker_cfg);
    }
    Arc::new(router)
}

fn build_skill_router_for_arm(picker_on: bool) -> Arc<SkillRouter> {
    let advertised: &[&str] = if picker_on { &["weather"] } else { &[] };
    build_skill_router_with_spec(&ArmPickerSpec::llm(advertised))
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
    eprintln!(
        "[matrix] arm={label} picker_on={picker_on} n={}",
        transcripts.len()
    );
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
            picker_kind: _,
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
    out.push_str(
        "| # | transcript | expected | actual | pass | route_path | picker_pick | latency_ms |\n",
    );
    out.push_str(
        "|---|------------|----------|--------|------|------------|-------------|------------|\n",
    );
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
    let (b_weather_p, b_weather_n) =
        subset_accuracy(&baseline, |r| r.expected_tool == "weather_query");
    let (b_nonw_p, b_nonw_n) = subset_accuracy(&baseline, |r| r.expected_tool != "weather_query");

    let (s_overall_p, s_overall_n) = subset_accuracy(&spike, |_| true);
    let (s_weather_p, s_weather_n) =
        subset_accuracy(&spike, |r| r.expected_tool == "weather_query");
    let (s_nonw_p, s_nonw_n) = subset_accuracy(&spike, |r| r.expected_tool != "weather_query");

    // Apply the §5.5 decision rule.
    let weather_ok = s_weather_p as f64 / s_weather_n.max(1) as f64
        >= b_weather_p as f64 / b_weather_n.max(1) as f64;
    let nonw_ok =
        s_nonw_p as f64 / s_nonw_n.max(1) as f64 >= b_nonw_p as f64 / b_nonw_n.max(1) as f64;
    let overall_ok = s_overall_p as f64 / s_overall_n.max(1) as f64
        >= b_overall_p as f64 / b_overall_n.max(1) as f64;

    let decision = if weather_ok && nonw_ok && overall_ok {
        "**SHIP THE FULL SPIKE** — default the picker flag on across hosts. Weather stays in the aggregator as the audio-only safety net (per the §3.3 reversal)."
    } else if !nonw_ok
        && (s_weather_p as f64 / s_weather_n.max(1) as f64)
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
    md.push_str(
        "- Revert iff spike non-weather regresses AND there is no compensating weather gain.\n",
    );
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

// ── S3.6 multi-arm matrix ───────────────────────────────────────────────
//
// Drives arms A/B/C plus bisection sub-arms per design.md §D4 of the
// `scoped-dispatch-bbc-timer-shopping` change. Output lands at
// `target/evals/eval-matrix-s36.md`.

async fn run_arm_advertised(
    label: &str,
    advertised: &[&str],
    transcripts: &[(String, String)],
) -> Vec<RowResult> {
    eprintln!(
        "[matrix-s36] arm={label} advertised={:?} n={}",
        advertised,
        transcripts.len()
    );
    let mut cfg = test_config();
    cfg.skill_picker_enabled = !advertised.is_empty();
    let state = ServerState::new(cfg).expect("build server state");
    let ctx = OrchestratorContext::new(state);
    let router = build_skill_router_with_advertised(advertised);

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
            picker_kind: _,
        } = router.route(&ctx, utt).await;
        let latency_ms = t0.elapsed().as_millis() as u64;
        let (actual_tool, error) = match &result {
            Ok(outcome) => (outcome.tool.clone(), None),
            Err(failure) => (failure.tool.clone(), Some(failure.message.clone())),
        };
        let pass = actual_tool.as_deref() == Some(expected_tool.as_str());

        eprintln!(
            "[matrix-s36] {label} {i:>2}/{n} {pass} expected={expected:<22} actual={actual:<22} route={route} pick={pick:<14} {ms}ms  «{tx}»",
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

/// Subset accuracy as a triple (overall, weather, non-weather).
fn three_subsets(rows: &[RowResult]) -> ((usize, usize), (usize, usize), (usize, usize)) {
    (
        subset_accuracy(rows, |_| true),
        subset_accuracy(rows, |r| r.expected_tool == "weather_query"),
        subset_accuracy(rows, |r| r.expected_tool != "weather_query"),
    )
}

fn frac(p: usize, n: usize) -> f64 {
    if n == 0 {
        0.0
    } else {
        p as f64 / n as f64
    }
}

fn subsets_all_at_least(
    candidate: &((usize, usize), (usize, usize), (usize, usize)),
    baseline: &((usize, usize), (usize, usize), (usize, usize)),
) -> bool {
    frac(candidate.0 .0, candidate.0 .1) >= frac(baseline.0 .0, baseline.0 .1)
        && frac(candidate.1 .0, candidate.1 .1) >= frac(baseline.1 .0, baseline.1 .1)
        && frac(candidate.2 .0, candidate.2 .1) >= frac(baseline.2 .0, baseline.2 .1)
}

fn fmt_subsets(s: &((usize, usize), (usize, usize), (usize, usize))) -> String {
    format!(
        "{} | {} | {}",
        fmt_accuracy(s.0 .0, s.0 .1),
        fmt_accuracy(s.1 .0, s.1 .1),
        fmt_accuracy(s.2 .0, s.2 .1),
    )
}

#[tokio::test]
#[ignore = "requires warm laptop Ollama with gemma4:e4b; arms A+B+C take ~15-30 minutes wall-clock; bisection runs three more on regression"]
async fn corpus_routing_matrix_s36() {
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

    // Arms A / B / C.
    let arm_a = run_arm_advertised("A (picker off)         ", &[], &transcripts).await;
    let arm_b = run_arm_advertised("B (picker on [w])      ", &["weather"], &transcripts).await;
    let arm_c = run_arm_advertised(
        "C (picker on [w,b,t,s])",
        &["weather", "bbc", "timer", "shopping-list"],
        &transcripts,
    )
    .await;

    let s_a = three_subsets(&arm_a);
    let s_b = three_subsets(&arm_b);
    let s_c = three_subsets(&arm_c);

    // Decision rule from design.md §D4:
    //   1. If C ≥ B on all three subsets → ship Arm C.
    //   2. Otherwise run bisection sub-arms B+bbc, B+timer, B+shopping.
    //      Ship the union of skills whose individual addition keeps all
    //      three subsets ≥ Arm B.
    //   3. If no addition passes → ship Arm B unchanged.
    let mut bisection_rows: Vec<(
        String,
        Vec<RowResult>,
        ((usize, usize), (usize, usize), (usize, usize)),
        bool,
    )> = Vec::new();
    let mut shipped: Vec<&'static str> = vec!["weather"];
    let decision: String;

    if subsets_all_at_least(&s_c, &s_b) {
        shipped = vec!["weather", "bbc", "timer", "shopping-list"];
        decision = "**SHIP ARM C** — all four scoped skills are picker-advertised. Every subset accuracy ≥ Arm B.".to_string();
    } else {
        // Bisection.
        for (name, advertised) in [
            ("B+bbc", vec!["weather", "bbc"]),
            ("B+timer", vec!["weather", "timer"]),
            ("B+shopping", vec!["weather", "shopping-list"]),
        ] {
            let label = format!("{name:<24}");
            let rows = run_arm_advertised(&label, &advertised, &transcripts).await;
            let subsets = three_subsets(&rows);
            let passes = subsets_all_at_least(&subsets, &s_b);
            bisection_rows.push((name.to_string(), rows, subsets, passes));
        }
        for (name, _, _, passes) in &bisection_rows {
            if *passes {
                match name.as_str() {
                    "B+bbc" => shipped.push("bbc"),
                    "B+timer" => shipped.push("timer"),
                    "B+shopping" => shipped.push("shopping-list"),
                    _ => unreachable!(),
                }
            }
        }
        if shipped.len() == 1 {
            decision = "**SHIP ARM B UNCHANGED** — no addition (bbc/timer/shopping) passed the no-regression rule against Arm B. Each migrated skill's scoped `dispatch` stays in tree but is unreachable from the picker. File a follow-up scratch issue per regressed skill.".to_string();
        } else {
            decision = format!(
                "**SHIP SUBSET** — Arm C regressed but bisection found {:?} pass individually. Final picker-advertised set: {:?}.",
                shipped.iter().filter(|s| **s != "weather").collect::<Vec<_>>(),
                shipped,
            );
        }
    }

    // Build the eval-matrix.md report.
    let out = matrix_output_path_s36();
    let mut md = String::new();
    md.push_str("# Corpus routing matrix — scoped-dispatch-bbc-timer-shopping (S3.6)\n\n");
    md.push_str(&format!(
        "Generated by `cargo test -p radiobox-orchestrator --test corpus_routing_matrix -- --ignored corpus_routing_matrix_s36` against warm laptop Ollama (`{}`, model `{}`).\n\n",
        VoiceConfig::default().ollama_base_url,
        VoiceConfig::default().model,
    ));
    md.push_str("## Subset accuracy\n\n");
    md.push_str("| arm | advertised | overall | weather | non-weather |\n");
    md.push_str("|-----|------------|---------|---------|-------------|\n");
    md.push_str(&format!("| A | (picker off) | {} |\n", fmt_subsets(&s_a)));
    md.push_str(&format!("| B | [weather] | {} |\n", fmt_subsets(&s_b)));
    md.push_str(&format!(
        "| C | [weather, bbc, timer, shopping-list] | {} |\n",
        fmt_subsets(&s_c)
    ));
    for (name, _, subsets, passes) in &bisection_rows {
        md.push_str(&format!(
            "| {name} | (bisection) | {} | {} |\n",
            fmt_subsets(subsets),
            if *passes { "passes" } else { "regresses" },
        ));
    }
    md.push_str("\n## Decision\n\n");
    md.push_str(&decision);
    md.push_str("\n\n");
    md.push_str(&format!("Final picker-advertised set: `{:?}`\n\n", shipped));
    md.push_str("**Decision rule (design.md §D4):**\n");
    md.push_str("- Ship Arm C iff (C.overall ≥ B.overall) AND (C.weather ≥ B.weather) AND (C.non_weather ≥ B.non_weather).\n");
    md.push_str("- Otherwise run bisection sub-arms B+bbc / B+timer / B+shopping. Ship the union of additions whose all-subsets-≥-B test passes.\n");
    md.push_str("- If no addition passes: ship Arm B unchanged; scoped `dispatch` code stays in tree but picker advertised set stays `[weather]`.\n\n");
    md.push_str("## Rollback path\n\n");
    md.push_str("Flip `RADIOBOX_SKILL_PICKER=0` in the host's orchestrator env (no rebuild required). Aggregator handles all utterances as it did pre-S3.5. Per-skill rollback: revert the `scoped_skills` list in `server.rs` to exclude the regressing skill — single one-line change, no spec churn.\n\n");
    md.push_str("## Arm A — picker off\n\n");
    md.push_str(&fmt_table(&arm_a));
    md.push_str("\n## Arm B — picker on [weather]\n\n");
    md.push_str(&fmt_table(&arm_b));
    md.push_str("\n## Arm C — picker on [weather, bbc, timer, shopping-list]\n\n");
    md.push_str(&fmt_table(&arm_c));
    for (name, rows, _, _) in &bisection_rows {
        md.push_str(&format!("\n## Bisection arm — {name}\n\n"));
        md.push_str(&fmt_table(rows));
    }

    std::fs::write(&out, md).expect("write eval-matrix.md");
    eprintln!("[matrix-s36] wrote {}", out.display());
    eprintln!("[matrix-s36] A: {}", fmt_subsets(&s_a));
    eprintln!("[matrix-s36] B: {}", fmt_subsets(&s_b));
    eprintln!("[matrix-s36] C: {}", fmt_subsets(&s_c));
    eprintln!("[matrix-s36] {}", decision);
}

// ── S3.7 router-cleanup-and-classifier-picker matrix ────────────────────
//
// Drives arms per design.md §D5 of `router-cleanup-and-classifier-picker`:
//   Control       — kind=Llm, advertised=[weather, bbc, timer, shopping]
//   Classifier    — kind=Classifier, threshold 0.0 (every prediction taken)
//   Hybrid-{0.6, 0.7, 0.8} — kind=Hybrid, three threshold candidates
//
// Output lands at
// `target/evals/eval-matrix-s37.md`.

fn matrix_output_path_s37() -> PathBuf {
    eval_out_dir().join(MATRIX_FILE_S37)
}

fn picker_weights_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("data")
        .join("picker_weights.json")
}

async fn run_arm_with_spec(
    label: &str,
    spec: &ArmPickerSpec,
    transcripts: &[(String, String)],
) -> Vec<RowResult> {
    eprintln!(
        "[matrix-s37] arm={label} kind={} advertised={:?} threshold={} n={}",
        spec.kind.as_str(),
        spec.advertised,
        spec.confidence_threshold,
        transcripts.len()
    );
    let mut cfg = test_config();
    cfg.skill_picker_enabled = !spec.advertised.is_empty();
    let state = ServerState::new(cfg).expect("build server state");
    let ctx = OrchestratorContext::new(state);
    let router = build_skill_router_with_spec(spec);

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
            picker_kind: _,
        } = router.route(&ctx, utt).await;
        let latency_ms = t0.elapsed().as_millis() as u64;
        let (actual_tool, error) = match &result {
            Ok(outcome) => (outcome.tool.clone(), None),
            Err(failure) => (failure.tool.clone(), Some(failure.message.clone())),
        };
        let pass = actual_tool.as_deref() == Some(expected_tool.as_str());

        eprintln!(
            "[matrix-s37] {label} {i:>2}/{n} {pass} expected={expected:<22} actual={actual:<22} route={route} pick={pick:<14} {ms}ms  «{tx}»",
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

#[tokio::test]
#[ignore = "requires warm laptop Ollama with gemma4:e4b; classifier arms are fast (<1s/turn) but the LLM control + hybrid fallbacks take ~10-20 min wall-clock"]
async fn corpus_routing_matrix_s37() {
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

    let advertised: &[&str] = &["weather", "bbc", "timer", "shopping-list"];
    let weights = picker_weights_path();
    assert!(
        weights.exists(),
        "picker weights file not found at {} — run `cargo run -p radiobox-orchestrator --example train_picker` first",
        weights.display(),
    );

    // Control: LLM picker (mirrors S3.6 Arm C).
    let control = run_arm_with_spec(
        "Control (LLM)            ",
        &ArmPickerSpec::llm(advertised),
        &transcripts,
    )
    .await;

    // Classifier-only, threshold 0 (every prediction taken).
    let classifier = run_arm_with_spec(
        "Classifier (TFIDF, t=0)  ",
        &ArmPickerSpec::classifier(advertised, weights.clone(), 0.0),
        &transcripts,
    )
    .await;

    // Hybrid at three threshold values.
    let hybrid_06 = run_arm_with_spec(
        "Hybrid (TFIDF, t=0.6)    ",
        &ArmPickerSpec::hybrid(advertised, weights.clone(), 0.6),
        &transcripts,
    )
    .await;
    let hybrid_07 = run_arm_with_spec(
        "Hybrid (TFIDF, t=0.7)    ",
        &ArmPickerSpec::hybrid(advertised, weights.clone(), 0.7),
        &transcripts,
    )
    .await;
    let hybrid_08 = run_arm_with_spec(
        "Hybrid (TFIDF, t=0.8)    ",
        &ArmPickerSpec::hybrid(advertised, weights, 0.8),
        &transcripts,
    )
    .await;

    // Subset accuracies.
    let s_ctrl = three_subsets(&control);
    let s_cls = three_subsets(&classifier);
    let s_h06 = three_subsets(&hybrid_06);
    let s_h07 = three_subsets(&hybrid_07);
    let s_h08 = three_subsets(&hybrid_08);

    // Mean latency per arm (informational — the load-bearing data point).
    let mean_ms = |rows: &[RowResult]| -> f64 {
        if rows.is_empty() {
            return 0.0;
        }
        rows.iter().map(|r| r.latency_ms as f64).sum::<f64>() / rows.len() as f64
    };

    // Decision rule per design.md §D5:
    //   Ship the lowest-cost arm whose accuracy on all three subsets ≥
    //   Control AND its mean picker-path latency is meaningfully lower.
    let candidates = [
        ("classifier", &s_cls, mean_ms(&classifier)),
        ("hybrid_t=0.6", &s_h06, mean_ms(&hybrid_06)),
        ("hybrid_t=0.7", &s_h07, mean_ms(&hybrid_07)),
        ("hybrid_t=0.8", &s_h08, mean_ms(&hybrid_08)),
    ];
    let ctrl_ms = mean_ms(&control);
    let mut shipped: Option<&'static str> = None;
    for (name, subsets, ms) in &candidates {
        if subsets_all_at_least(subsets, &s_ctrl) && *ms < ctrl_ms {
            shipped = Some(name);
            break;
        }
    }
    let decision = match shipped {
        Some(name) => format!(
            "**SHIP {name}** — matches/beats Control on all three subsets AND mean latency {:.0} ms < {:.0} ms.",
            candidates.iter().find(|(n, _, _)| n == &name).unwrap().2,
            ctrl_ms,
        ),
        None => "**REVERT (3)** — no classifier or hybrid arm met the no-regression + faster-than-LLM bar. Ship (1) and (2) only; keep the LLM picker.".to_string(),
    };

    // Build the eval-matrix.md report.
    let out = matrix_output_path_s37();
    let mut md = String::new();
    md.push_str("# Corpus routing matrix — router-cleanup-and-classifier-picker (S3.7)\n\n");
    md.push_str(&format!(
        "Generated by `cargo test -p radiobox-orchestrator --test corpus_routing_matrix -- --ignored corpus_routing_matrix_s37` against warm laptop Ollama (`{}`, model `{}`).\n\n",
        VoiceConfig::default().ollama_base_url,
        VoiceConfig::default().model,
    ));
    md.push_str("## Subset accuracy + mean latency\n\n");
    md.push_str("| arm | overall | weather | non-weather | mean ms |\n");
    md.push_str("|-----|---------|---------|-------------|---------|\n");
    let row = |label: &str, s: &((usize, usize), (usize, usize), (usize, usize)), ms: f64| {
        format!("| {label} | {} | {:.0} |\n", fmt_subsets(s), ms)
    };
    md.push_str(&row("Control (LLM)", &s_ctrl, ctrl_ms));
    md.push_str(&row("Classifier (t=0)", &s_cls, mean_ms(&classifier)));
    md.push_str(&row("Hybrid (t=0.6)", &s_h06, mean_ms(&hybrid_06)));
    md.push_str(&row("Hybrid (t=0.7)", &s_h07, mean_ms(&hybrid_07)));
    md.push_str(&row("Hybrid (t=0.8)", &s_h08, mean_ms(&hybrid_08)));
    md.push_str(&format!("\n## Decision\n\n{decision}\n\n"));
    md.push_str("## Rollback\n\n");
    md.push_str("Set `RADIOBOX_SKILL_PICKER_KIND=llm` in the host's orchestrator env to restore pre-S3.7 picker behaviour (no rebuild required). Aggregator and scoped dispatch paths unaffected.\n\n");
    md.push_str("## Control (LLM)\n\n");
    md.push_str(&fmt_table(&control));
    md.push_str("\n## Classifier (t=0)\n\n");
    md.push_str(&fmt_table(&classifier));
    md.push_str("\n## Hybrid (t=0.6)\n\n");
    md.push_str(&fmt_table(&hybrid_06));
    md.push_str("\n## Hybrid (t=0.7)\n\n");
    md.push_str(&fmt_table(&hybrid_07));
    md.push_str("\n## Hybrid (t=0.8)\n\n");
    md.push_str(&fmt_table(&hybrid_08));

    std::fs::write(&out, md).expect("write eval-matrix.md");
    eprintln!("[matrix-s37] wrote {}", out.display());
    eprintln!(
        "[matrix-s37] Control:   {} mean={:.0}ms",
        fmt_subsets(&s_ctrl),
        ctrl_ms
    );
    eprintln!(
        "[matrix-s37] Classifier:{} mean={:.0}ms",
        fmt_subsets(&s_cls),
        mean_ms(&classifier)
    );
    eprintln!(
        "[matrix-s37] Hybrid 0.6:{} mean={:.0}ms",
        fmt_subsets(&s_h06),
        mean_ms(&hybrid_06)
    );
    eprintln!(
        "[matrix-s37] Hybrid 0.7:{} mean={:.0}ms",
        fmt_subsets(&s_h07),
        mean_ms(&hybrid_07)
    );
    eprintln!(
        "[matrix-s37] Hybrid 0.8:{} mean={:.0}ms",
        fmt_subsets(&s_h08),
        mean_ms(&hybrid_08)
    );
    eprintln!("[matrix-s37] {}", decision);
}

// ── Maths utterances — picker-advertised set structural test ─────────────
//
// Verifies that:
//   1. `build_skill_router_with_spec` accepts "maths" without panicking.
//   2. The 15 picker-corpus phrasings are recognised by the deterministic
//      parser (MathsSkill::dispatch parser-hit path → intent.via = "regex").
//
// No Ollama required: MathsSkill::dispatch runs the parser first; if the
// parser fires, no LLM call is made. The router is built without a picker
// (advertised=[]) so utterances fall through to the aggregator, which
// has no TTS/resolver in dry_run=true. We assert the parser fires for each
// utterance by checking the maths grammar directly without a full E2E turn.

#[test]
fn maths_advertised_id_resolves_in_build_helper() {
    let spec = ArmPickerSpec::llm(&["weather", "bbc", "timer", "shopping-list", "maths"]);
    let router = build_skill_router_with_spec(&spec);
    let ids = router.skill_ids();
    assert!(
        ids.contains(&"maths"),
        "maths must be in skill_ids after registration"
    );
}

#[test]
fn maths_picker_corpus_phrasings_parse_to_commands() {
    use radiobox_orchestrator::skills::maths::parse_maths;

    let phrasings = [
        "what's 350 fahrenheit in celsius",
        "180 c to fahrenheit",
        "what's gas mark 4 in celsius",
        "what's a moderate oven in celsius",
        "how many ml in a cup",
        "convert two cups to millilitres",
        "how many ml in a fluid ounce",
        "what's a stick of butter in grams",
        "how many grams in an ounce",
        "how much does a cup of flour weigh",
        "how many grams in a cup of butter",
        "halve 350 grams",
        "triple 1 and a half cups",
        "what's a third of 500",
        "what's 60 percent of 400 ml",
    ];

    for phrasing in &phrasings {
        let result = parse_maths(phrasing);
        assert!(
            result.is_some(),
            "maths parser must match picker-corpus phrasing: {phrasing:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Eval-matrix output paths (no Ollama required)
// ---------------------------------------------------------------------------
//
// The `#[ignore]` matrix runs above are skipped by `make test-local`, so these
// plain tests pin where each run writes its report: the gitignored
// `target/evals/` (or `RADIOBOX_EVAL_OUT_DIR`), never the archived
// `openspec/changes/<change>/` dirs whose absence made the writes panic.

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf()
}

#[test]
fn eval_out_dir_defaults_to_gitignored_target_evals() {
    assert_eq!(resolve_eval_out_dir(None), workspace_root().join("target/evals"));
}

#[test]
fn eval_out_dir_honours_env_override() {
    assert_eq!(
        resolve_eval_out_dir(Some("/tmp/radiobox-evals-x".into())),
        PathBuf::from("/tmp/radiobox-evals-x")
    );
}

#[test]
fn matrix_reports_land_in_eval_out_dir_with_distinct_names() {
    let dir = resolve_eval_out_dir(std::env::var_os("RADIOBOX_EVAL_OUT_DIR"));
    let cases = [
        (matrix_output_path(), "eval-matrix-weather-spike.md"),
        (matrix_output_path_s36(), "eval-matrix-s36.md"),
        (matrix_output_path_s37(), "eval-matrix-s37.md"),
    ];
    for (path, name) in &cases {
        assert_eq!(path, &dir.join(name), "report path for {name}");
        assert!(
            !path.components().any(|c| c.as_os_str() == "openspec"),
            "eval report must not be written under openspec/: {}",
            path.display()
        );
        assert!(
            path.parent().is_some_and(|p| p.is_dir()),
            "eval output dir must exist before the matrix writes: {}",
            path.display()
        );
    }
}
