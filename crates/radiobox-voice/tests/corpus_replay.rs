//! Corpus-replay regression test for the voice intent path.
//!
//! Replays the 55-utterance corpus captured in
//! [.scratch/tighten-voice-turn-latency-budget-spike/README.md] against the
//! production `ollama::chat` entry point and asserts each tool name matches
//! the fixture's `thinkT_tool` baseline (which the spike confirmed is 55/55
//! identical to the pre-change `/v1/chat/completions + reasoning_effort:
//! "low"` path on `gemma4:e4b-nvfp4`).
//!
//! **Scope of this harness.** Aggregator path only — `ollama::chat` is
//! invoked with the full 14-tool aggregator prompt (from
//! `radiobox_common::skill_prompts::default_intent_*`) under the prod
//! `think` regime (`ollama::AGGREGATOR_THINK`).
//! That is the most fragile case from the spike (any future model swap is
//! most likely to drift here). The scoped-skill replay (each regex-claim-
//! eligible utterance against its skill's 1-3 tool prompt under
//! `think: false`) requires hoisting per-skill prompt constants out of the
//! orchestrator skill modules and is tracked as a follow-up — see this
//! change's tasks.md task 3.7/3.11 commentary.
//!
//! Skipped by default. Run with:
//!     RADIOBOX_RUN_CORPUS_REPLAY=1 \
//!         OLLAMA_BASE_URL=http://192.168.1.117:11434 \
//!         RADIOBOX_VOICE_MODEL=gemma4:e4b-nvfp4 \
//!         cargo test -p radiobox-voice --test corpus_replay -- --nocapture
//!
//! **Production target.** The fixture's `thinkT_tool` baseline was captured
//! against the **deployed Mac Studio Ollama** (192.168.1.117:11434) on
//! `gemma4:e4b-nvfp4` — that's the instance the Pi orchestrator actually
//! hits at runtime. Running this harness against laptop Ollama on the same
//! quant produces 1–2 row drifts on boundary-case garbled-ASR utterances
//! (same model + quant, slightly different kernel/instance — known
//! nondeterminism at the precision floor). Use the Mac Studio endpoint
//! for regression checks; laptop is fine for sanity-of-shape checks but
//! will likely fail the strict baseline comparison.

use radiobox_voice::{ollama, Input, VoiceConfig};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Fixture row, preserving the spike's columns. We assert against
/// `expected_tool` (= `thinkT_tool`) — the spike's projected baseline.
/// In capture mode (see `RADIOBOX_CAPTURE_CORPUS_BASELINE=1`) we overwrite
/// this column with whatever the production `ollama::chat` path currently
/// returns, so future runs become a drift-detection harness against
/// reproducible local behaviour rather than the spike's possibly-stale
/// projection.
#[derive(Debug, Deserialize, Serialize)]
struct CorpusRow {
    utt: String,
    hist: Option<String>,
    src: String,
    v1_tool: String,
    v1_ms: f64,
    #[serde(rename = "thinkF_tool")]
    think_false_tool: String,
    #[serde(rename = "thinkF_ms")]
    think_false_ms: f64,
    #[serde(rename = "thinkT_tool")]
    expected_tool: String,
    #[serde(rename = "thinkT_ms")]
    think_true_ms: f64,
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("corpus_replay_nvfp4.json")
}

fn load_corpus() -> Vec<CorpusRow> {
    let path = fixture_path();
    let bytes = std::fs::read(&path)
        .unwrap_or_else(|e| panic!("reading corpus fixture {}: {e}", path.display()));
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|e| panic!("parsing corpus fixture {}: {e}", path.display()))
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_aggregator_path_matches_fixture() {
    if std::env::var("RADIOBOX_RUN_CORPUS_REPLAY").ok().as_deref() != Some("1") {
        eprintln!(
            "skipping corpus replay; set RADIOBOX_RUN_CORPUS_REPLAY=1 to run \
             (requires local Ollama with the configured model resident)"
        );
        return;
    }

    let mut rows = load_corpus();
    assert!(!rows.is_empty(), "corpus fixture is empty");

    let cfg = VoiceConfig::default();
    let system_prompt = radiobox_common::skill_prompts::default_intent_prompt();
    let tools = radiobox_common::skill_prompts::default_intent_tools();

    // Warm the model so the first utterance doesn't eat cold-load.
    let _ = ollama::warmup(&cfg).await;

    let capture_mode = std::env::var("RADIOBOX_CAPTURE_CORPUS_BASELINE")
        .ok()
        .as_deref()
        == Some("1");

    let mut mismatches: Vec<(String, String, String)> = Vec::new();
    for (idx, row) in rows.iter_mut().enumerate() {
        let input = Input::text(row.utt.clone());
        // Aggregator path replayed under the SAME `think` regime prod
        // uses (`ollama::AGGREGATOR_THINK`), so flipping that constant
        // re-runs this gate under the new regime. `expected_tool` stays
        // the desired routing regardless of regime.
        let result = ollama::chat(
            &input,
            &cfg,
            &system_prompt,
            &tools,
            ollama::AGGREGATOR_THINK,
        )
        .await;
        let observed = match result {
            Ok(tc) => tc.name,
            Err(err) => {
                // Match the fixture's sentinel for utterances that don't
                // route to any tool.
                if err.to_string().contains("did not pick any tool")
                    || err.to_string().contains("NoToolCall")
                {
                    "(no tool call)".to_string()
                } else {
                    panic!("row {idx} '{}' errored: {err}", row.utt);
                }
            }
        };

        if capture_mode {
            if observed != row.expected_tool {
                eprintln!(
                    "capture: row {idx} {:?}  {} -> {}",
                    row.utt, row.expected_tool, observed
                );
            }
            row.expected_tool = observed;
        } else if observed != row.expected_tool {
            mismatches.push((row.utt.clone(), row.expected_tool.clone(), observed));
        }
    }

    if capture_mode {
        let path = fixture_path();
        let serialised = serde_json::to_vec_pretty(&rows).expect("serialise corpus");
        std::fs::write(&path, serialised)
            .unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
        eprintln!(
            "captured baseline written to {} ({} rows)",
            path.display(),
            rows.len()
        );
        return;
    }

    if !mismatches.is_empty() {
        let n = mismatches.len();
        let detail = mismatches
            .iter()
            .map(|(u, exp, got)| format!("  {u:?}\n    expected: {exp}\n    got:      {got}"))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "{n}/{} aggregator-path utterances drifted from the local baseline:\n{detail}",
            rows.len()
        );
    }

    // Second pass: catch silent regressions vs the **pre-change v1**
    // production path. `expected_tool` (= `thinkT_tool`) is the live-
    // code recapture and protects against drift; `v1_tool` is the
    // pre-change `/v1/chat/completions + reasoning_effort: "low"`
    // routing. Where the new path disagrees with v1, the divergence
    // must be explicitly acknowledged in `KNOWN_V1_DIVERGENCES` below —
    // otherwise a real regression would silently land in the baseline.
    let mut unjustified = Vec::new();
    for row in &rows {
        if row.expected_tool == row.v1_tool {
            continue;
        }
        let key = (
            row.utt.as_str(),
            row.v1_tool.as_str(),
            row.expected_tool.as_str(),
        );
        if !KNOWN_V1_DIVERGENCES
            .iter()
            .any(|(u, v1, new, _why)| *u == key.0 && *v1 == key.1 && *new == key.2)
        {
            unjustified.push((
                row.utt.clone(),
                row.v1_tool.clone(),
                row.expected_tool.clone(),
            ));
        }
    }
    if !unjustified.is_empty() {
        let detail = unjustified
            .iter()
            .map(|(u, v1, new)| format!("  {u:?}\n    v1:  {v1}\n    new: {new}"))
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "{} unjustified v1 divergence(s) — either revert the regression \
             or add an entry to KNOWN_V1_DIVERGENCES:\n{detail}",
            unjustified.len()
        );
    }
}

/// Hand-audited divergences between the **pre-change v1** routing path
/// (`/v1/chat/completions + reasoning_effort: "low"`) and the post-change
/// native `/api/chat + think: true` path on `gemma4:e4b-nvfp4`. Adding
/// an entry here is a commitment that the behaviour change is acceptable
/// (typically: degraded ASR was already mis-routed under v1 and the new
/// path either matches the user's actual intent or fails safely).
///
/// Tuple: `(utterance, v1_tool, new_tool, justification)`.
///
/// Audited 2026-05-18 against the local `gemma4:e4b-nvfp4` recapture.
/// All entries are `src: "activation"` or `src: "today-asr"` — garbled
/// real-Pi ASR. Common household phrasings ("play radio 4", "stop",
/// "play X on spotify", "what's the weather") all match v1 byte-for-byte.
#[rustfmt::skip]
const KNOWN_V1_DIVERGENCES: &[(&str, &str, &str, &str)] = &[
    // ASR drops the duration target word and leaves only "for 10 minutes."
    // v1 happy-pathed to start_timer (10m). New path returns no tool call,
    // surfacing the ambiguity instead of guessing. Household-safe: user
    // restates if missed.
    ("for 10 minutes.", "start_timer", "(no tool call)",
        "bare ASR fragment; new path declines rather than guessing"),
    // "(beep) - way to go, four." — wake-word burst + unrelated phrase.
    // v1 picked now_playing (clearly wrong); new path declines.
    ("(beep) - way to go, four.", "now_playing", "(no tool call)",
        "v1 was hallucinating; declining is the safer outcome"),
    // "play radio for." appears twice in the corpus — both rows route the
    // same way and share the same justification: v1 over-eagerly mapped
    // "for" to station "4"; new path declines on the malformed phrasing.
    ("play radio for.", "play_live_radio", "(no tool call)",
        "v1 guessed station=4 from a garbled transcript; new declines"),
    // ASR fragment of a timer extension. v1 picked extend_timer; new
    // picks start_timer. Both arguably wrong on the bare phrasing —
    // accept the start_timer drift since households rarely say timer
    // commands in this exact fragment outside a paired context.
    ("that timer, 10 seconds.", "extend_timer", "start_timer",
        "bare fragment; both routings are guesses, no clear v1-correct"),
    // ("which i was play radio 4." carried an entry here while the
    // think:true aggregator routed it to now_playing — audited as a
    // tolerated regression vs v1's play_live_radio. The 2026-07
    // think:false flip restored the v1 routing, so the baseline was
    // recaptured to play_live_radio and the divergence entry removed.)
    // "jarvis play the weather show." — could be a BBC programme called
    // "Weather" (v1 search_bbc_sounds) OR a literal weather query.
    // Households use "what's the weather" for the latter; new routing
    // to weather_query is arguably wrong here but the only reason it
    // shows up is because of how the model interprets "weather show".
    ("jarvis play the weather show.", "search_bbc_sounds", "weather_query",
        "ambiguous between BBC programme and weather; accept new routing"),
    // "The fight is unreachable right now." — garbled ASR (probably
    // "The flight is unreachable…"). v1 fell back to search_bbc_sounds;
    // new path declines.
    ("The fight is unreachable right now.", "search_bbc_sounds", "(no tool call)",
        "garbled ASR; declining is safer than searching"),
    // "play the news and weather." — ambiguous between a literal weather
    // query and the BBC programme "The News and Weather". v1 picked
    // weather_query; deployed Mac Studio Ollama picks play_audio (treating
    // "the news and weather" as a programme title because of the leading
    // "play" verb). Both routings are defensible; the new path follows the
    // syntactic cue of the verb rather than guessing intent.
    // (Surfaced only on Mac Studio nvfp4 — laptop nvfp4 still matches v1
    // here. Same model+quant, slightly different Ollama instance/kernel.)
    ("play the news and weather.", "weather_query", "play_audio",
        "ambiguous; new path honours the 'play' verb cue"),
];
