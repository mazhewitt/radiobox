//! The eval harness end to end against a stub Ollama: a populated corpus
//! manifest goes through `eval::run`, and the report carries the total pass
//! rate, the per-tool pass rate, the list of mismatched files, and
//! `heard_text` divergences kept apart from tool/entity mismatches.

use axum::{routing::post, Json, Router};
use radiobox_voice::eval::{self, Outcome, Report};
use radiobox_voice::types::VoiceConfig;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// What the stub model answers for each utterance: (tool, arguments).
fn scripted_reply(utterance: &str) -> (&'static str, Value) {
    match utterance {
        "pause" => ("playback_control", json!({"action": "pause", "heard_text": "pause"})),
        "next" => ("playback_control", json!({"action": "next", "heard_text": "next"})),
        // Entity mismatch: the manifest expects volume_up.
        "louder" => ("playback_control", json!({"action": "pause", "heard_text": "louder"})),
        // Tool mismatch: the manifest expects playback_control(stop).
        "stop" => ("now_playing", json!({"heard_text": "stop"})),
        // Right tool, but the model heard something else.
        "what's playing" => ("now_playing", json!({"heard_text": "watts paying"})),
        other => panic!("stub model got an unscripted utterance {other:?}"),
    }
}

async fn stub_ollama() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = Router::new().route(
        "/api/chat",
        post(|Json(body): Json<Value>| async move {
            let utterance = body["messages"]
                .as_array()
                .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
                .and_then(|m| m["content"].as_str())
                .expect("request carries a user message")
                .to_string();
            let (name, arguments) = scripted_reply(&utterance);
            Json(json!({
                "message": {
                    "role": "assistant",
                    "tool_calls": [{"function": {"name": name, "arguments": arguments}}]
                },
                "done": true,
                "done_reason": "stop"
            }))
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

const MANIFEST: &str = r#"
[[entry]]
file = "pause.wav"
tool = "playback_control"
action = "pause"
transcript = "pause"

[[entry]]
file = "next.wav"
tool = "playback_control"
action = "next"
transcript = "next"

[[entry]]
file = "louder.wav"
tool = "playback_control"
action = "volume_up"
transcript = "louder"

[[entry]]
file = "stop.wav"
tool = "playback_control"
action = "stop"
transcript = "stop"

[[entry]]
file = "whats-playing.wav"
tool = "now_playing"
transcript = "what's playing"
"#;

fn write_manifest(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "radiobox-eval-report-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("manifest.toml");
    std::fs::write(&path, MANIFEST).unwrap();
    path
}

async fn run_corpus(name: &str) -> (Report, PathBuf) {
    let manifest = write_manifest(name);
    let cfg = VoiceConfig {
        ollama_base_url: stub_ollama().await,
        model: "gemma4:e4b".to_string(),
        keep_alive: "24h".to_string(),
        request_timeout_secs: 5,
    };
    let report = eval::run(&manifest, &cfg).await.expect("eval runs");
    let base = manifest.parent().unwrap().to_path_buf();
    (report, base)
}

fn names(files: &[&PathBuf], base: &Path) -> Vec<String> {
    files
        .iter()
        .map(|f| f.strip_prefix(base).unwrap().display().to_string())
        .collect()
}

/// The lines of `section` in the rendered report: from its heading up to
/// the next blank line.
fn section<'a>(rendered: &'a str, heading: &str) -> Vec<&'a str> {
    rendered
        .lines()
        .skip_while(|l| *l != heading)
        .skip(1)
        .take_while(|l| !l.is_empty())
        .collect()
}

// spec: speech-understanding/eval-runs-the-corpus-and-reports-results
#[tokio::test]
async fn eval_reports_pass_rate_per_tool_rate_and_mismatched_files() {
    let (report, base) = run_corpus("rates").await;
    let rendered = report.render();

    assert!(
        rendered.contains("Total: 5, Passed: 3 (60.0%)"),
        "total pass rate missing:\n{rendered}"
    );
    let per_tool = section(&rendered, "Per tool:");
    assert_eq!(per_tool.len(), 2, "{rendered}");
    assert!(per_tool[0].trim_start().starts_with("now_playing"), "{rendered}");
    assert!(per_tool[0].ends_with(" 1/1 (100.0%)"), "{rendered}");
    assert!(per_tool[1].trim_start().starts_with("playback_control"), "{rendered}");
    assert!(per_tool[1].ends_with(" 2/4 (50.0%)"), "{rendered}");

    // The mismatched files are listed under Failures, each with its outcome;
    // the files that matched are not.
    let failures = section(&rendered, "Failures:").join("\n");
    let louder = format!("{} — EntityMismatch", base.join("louder.wav").display());
    let stop = format!("{} — ToolMismatch", base.join("stop.wav").display());
    assert!(failures.contains(&louder), "{rendered}");
    assert!(failures.contains(&stop), "{rendered}");
    for passed in ["pause.wav", "next.wav", "whats-playing.wav"] {
        assert!(!failures.contains(passed), "{passed} listed as failed:\n{rendered}");
    }
}

// spec: speech-understanding/heard-text-divergence-is-flagged
#[tokio::test]
async fn heard_text_divergence_is_flagged_apart_from_tool_and_entity_mismatches() {
    let (report, base) = run_corpus("divergence").await;

    let diverged: Vec<&PathBuf> = report
        .results
        .iter()
        .filter(|r| r.transcript_divergence.is_some())
        .map(|r| &r.file)
        .collect();
    assert_eq!(names(&diverged, &base), ["whats-playing.wav"]);

    let flagged = report
        .results
        .iter()
        .find(|r| r.file == base.join("whats-playing.wav"))
        .unwrap();
    let diff = flagged.transcript_divergence.as_ref().unwrap();
    assert_eq!(diff.ground_truth, "what's playing");
    assert_eq!(diff.heard, "watts paying");
    // A transcription mismatch is not an intent error: the file still passes.
    assert_eq!(flagged.outcome, Outcome::Pass);

    // And the intent errors carry no transcription flag (heard == truth).
    for file in ["louder.wav", "stop.wav"] {
        let r = report.results.iter().find(|r| r.file == base.join(file)).unwrap();
        assert_ne!(r.outcome, Outcome::Pass, "{file}");
        assert!(r.transcript_divergence.is_none(), "{file}");
    }

    // The operator report lists it under its own heading, not under Failures.
    let rendered = report.render();
    let divergences = section(&rendered, "Transcript divergences (not counted as failures):");
    assert_eq!(divergences.len(), 1, "{rendered}");
    assert!(divergences[0].contains("whats-playing.wav"), "{rendered}");
    assert!(divergences[0].contains(r#""what's playing" vs heard "watts paying""#), "{rendered}");
    assert!(!section(&rendered, "Failures:").join("\n").contains("whats-playing.wav"), "{rendered}");
}
