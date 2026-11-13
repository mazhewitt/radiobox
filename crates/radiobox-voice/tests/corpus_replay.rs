//! Corpus-replay regression test for the voice intent path.
//!
//! Replays the utterance corpus captured in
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
//! `make test-all` runs it on the Studio (deploy/lib/corpus_replay.sh). The
//! fixture is `{ meta, rows }`: `meta` stamps the Ollama version and model
//! digest the baseline was captured under. A live stamp that differs is red
//! (`ENVIRONMENT CHANGED`) even with no drifted row; otherwise any drifted
//! row is red (`ROUTING DRIFT`). Re-capture with
//! `RADIOBOX_CAPTURE_CORPUS_BASELINE=1` rewrites rows and meta together.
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
use std::time::Duration;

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

/// Environment the baseline was captured under (or the live one it is
/// compared against). A difference in either field is an environment
/// change: red on its own, fixed by re-capturing (Decision 2026-11-13).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
struct Stamp {
    ollama_version: String,
    model: String,
    digest: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct Meta {
    #[serde(flatten)]
    stamp: Stamp,
    captured_at: String,
    git_rev: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct Fixture {
    meta: Meta,
    rows: Vec<CorpusRow>,
}

fn load_fixture() -> Fixture {
    let path = fixture_path();
    let bytes = std::fs::read(&path)
        .unwrap_or_else(|e| panic!("reading corpus fixture {}: {e}", path.display()));
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|e| panic!("parsing corpus fixture {}: {e}", path.display()))
}

/// `(utterance, expected, observed)`.
type Drift = (String, String, String);

/// Pure verdict for a replay run: `None` = green. A stamp mismatch is red
/// even with zero drifted rows; otherwise any drifted row is red.
fn failure_message(
    baseline: &Stamp,
    live: &Stamp,
    drifted: &[Drift],
    total: usize,
) -> Option<String> {
    let detail = drifted
        .iter()
        .map(|(u, exp, got)| format!("  {u:?}\n    expected: {exp}\n    got:      {got}"))
        .collect::<Vec<_>>()
        .join("\n");
    if baseline != live {
        let fmt = |s: &Stamp| {
            format!(
                "ollama {} {}@{}",
                s.ollama_version,
                s.model,
                short(&s.digest)
            )
        };
        return Some(format!(
            "ENVIRONMENT CHANGED: {} \u{2192} {}; if the drift is acceptable re-capture with \
             RADIOBOX_CAPTURE_CORPUS_BASELINE=1 and commit the new stamp\n\
             {}/{total} rows drifted:\n{detail}",
            fmt(baseline),
            fmt(live),
            drifted.len()
        ));
    }
    if drifted.is_empty() {
        return None;
    }
    Some(format!(
        "ROUTING DRIFT: your change moved {} rows (of {total}):\n{detail}",
        drifted.len()
    ))
}

fn short(digest: &str) -> &str {
    &digest[..digest.len().min(12)]
}

fn parse_version(body: &str) -> Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("/api/version: {e}"))?;
    v["version"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("/api/version: no version in {body}"))
}

fn parse_digest(body: &str, model: &str) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|e| format!("/api/tags: {e}"))?;
    v["models"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["name"].as_str() == Some(model) || m["model"].as_str() == Some(model))
        .and_then(|m| m["digest"].as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("/api/tags: model {model} not present"))
}

/// Live stamp from Ollama. Both GETs share a bounded client so a wedged
/// Ollama fails the leg instead of hanging `test-all`.
async fn live_stamp(base_url: &str, model: &str, timeout: Duration) -> Result<Stamp, String> {
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())?;
    let base = base_url.trim_end_matches('/');
    let get = |path: &'static str| {
        let req = client.get(format!("{base}{path}"));
        async move {
            req.send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| format!("GET {path}: {e}"))?
                .text()
                .await
                .map_err(|e| format!("GET {path}: {e}"))
        }
    };
    let ollama_version = parse_version(&get("/api/version").await?)?;
    let digest = parse_digest(&get("/api/tags").await?, model)?;
    Ok(Stamp {
        ollama_version,
        model: model.to_string(),
        digest,
    })
}

const STAMP_TIMEOUT: Duration = Duration::from_secs(10);

fn git_rev() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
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

    let fixture = load_fixture();
    let mut rows = fixture.rows;
    assert!(!rows.is_empty(), "corpus fixture is empty");

    let cfg = VoiceConfig::default();
    let live = live_stamp(&cfg.ollama_base_url, &cfg.model, STAMP_TIMEOUT)
        .await
        .unwrap_or_else(|e| panic!("reading live Ollama stamp: {e}"));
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
        let fixture = Fixture {
            meta: Meta {
                stamp: live,
                captured_at: chrono::Utc::now().format("%Y-%m-%d").to_string(),
                git_rev: git_rev(),
            },
            rows,
        };
        let serialised = serde_json::to_vec_pretty(&fixture).expect("serialise corpus");
        std::fs::write(&path, serialised)
            .unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
        eprintln!(
            "captured baseline written to {} ({} rows)",
            path.display(),
            fixture.rows.len()
        );
        return;
    }

    if let Some(msg) = failure_message(&fixture.meta.stamp, &live, &mismatches, rows.len()) {
        panic!("{msg}");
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
    // ("play radio for." carried an entry here while the aggregator
    // declined it; the 2026-11-13 re-capture on Ollama 0.40.15 routes it to
    // play_live_radio, matching v1, so the entry was removed.)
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

#[cfg(test)]
mod verdict {
    use super::*;

    fn stamp(v: &str, d: &str) -> Stamp {
        Stamp {
            ollama_version: v.into(),
            model: "gemma4:e4b-nvfp4".into(),
            digest: d.into(),
        }
    }
    fn drift() -> Vec<Drift> {
        vec![(
            "play radio for.".into(),
            "(no tool call)".into(),
            "play_live_radio".into(),
        )]
    }

    #[test]
    fn matching_stamp_and_no_drift_is_green() {
        assert_eq!(
            failure_message(&stamp("0.40.15", "abc"), &stamp("0.40.15", "abc"), &[], 64),
            None
        );
    }

    #[test]
    fn digest_change_is_environment_changed_even_without_drift() {
        let msg = failure_message(
            &stamp("0.40.15", "aaaaaaaaaaaaZZ"),
            &stamp("0.40.15", "bbbbbbbbbbbbZZ"),
            &[],
            64,
        )
        .expect("stamp mismatch alone must be red");
        assert!(msg.starts_with("ENVIRONMENT CHANGED: "), "{msg}");
        assert!(
            msg.contains("aaaaaaaaaaaa") && msg.contains("bbbbbbbbbbbb"),
            "{msg}"
        );
        assert!(
            msg.contains("re-capture with RADIOBOX_CAPTURE_CORPUS_BASELINE=1"),
            "{msg}"
        );
    }

    #[test]
    fn version_change_with_drift_names_environment_and_lists_rows() {
        let msg = failure_message(
            &stamp("0.30.8", "abc"),
            &stamp("0.40.15", "abc"),
            &drift(),
            64,
        )
        .unwrap();
        assert!(
            msg.starts_with("ENVIRONMENT CHANGED: ollama 0.30.8"),
            "{msg}"
        );
        assert!(msg.contains("ollama 0.40.15"), "{msg}");
        assert!(msg.contains("\"play radio for.\""), "{msg}");
        assert!(!msg.contains("ROUTING DRIFT"), "{msg}");
    }

    #[test]
    fn matching_stamp_with_drift_is_routing_drift() {
        let msg = failure_message(
            &stamp("0.40.15", "abc"),
            &stamp("0.40.15", "abc"),
            &drift(),
            64,
        )
        .unwrap();
        assert!(
            msg.starts_with("ROUTING DRIFT: your change moved 1 rows"),
            "{msg}"
        );
        assert!(msg.contains("got:      play_live_radio"), "{msg}");
    }

    #[test]
    fn parses_real_ollama_bodies() {
        assert_eq!(
            parse_version(r#"{"version":"0.40.15"}"#).unwrap(),
            "0.40.15"
        );
        let tags = r#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b","digest":"500a"},
            {"name":"gemma4:e4b-nvfp4","model":"gemma4:e4b-nvfp4","digest":"64af8205368d99"}]}"#;
        assert_eq!(
            parse_digest(tags, "gemma4:e4b-nvfp4").unwrap(),
            "64af8205368d99"
        );
        assert!(parse_digest(tags, "missing:model").is_err());
    }

    #[test]
    fn committed_fixture_is_stamped() {
        let f = load_fixture();
        assert!(!f.rows.is_empty());
        assert!(!f.meta.stamp.digest.is_empty() && !f.meta.stamp.ollama_version.is_empty());
    }

    #[tokio::test]
    async fn live_stamp_times_out_on_a_wedged_ollama() {
        // Bound but never accepted/answered: the kernel completes the
        // handshake, nothing ever replies.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let started = std::time::Instant::now();
        let res = live_stamp(&url, "gemma4:e4b-nvfp4", Duration::from_millis(300)).await;
        assert!(res.is_err(), "wedged Ollama must error");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
        drop(listener);
    }
}
