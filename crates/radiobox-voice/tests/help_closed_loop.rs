//! Closed-loop phrasing gate for the authored voice-help docs
//! (`voice-help` capability: "Taught phrasings must parse").
//!
//! Every phrasing the help docs teach the user is fed through the REAL
//! aggregator surface (`default_intent_prompt()` + `default_intent_tools()`
//! under `ollama::AGGREGATOR_THINK`) and must produce the tool the doc
//! claims it triggers. Promoted from the 01 spike's harness
//! (`.scratch/voice-help/eval/run_eval.py`), whose first run caught a real
//! authored-doc bug: teaching 'set another timer for five minutes' would
//! have silently taught users to fire `extend_timer`.
//!
//! Needs a live Ollama with the prod model resident — skipped by default,
//! same discipline as `corpus_replay.rs`. Run with:
//!     RADIOBOX_RUN_HELP_CLOSED_LOOP=1 \
//!         OLLAMA_BASE_URL=http://192.168.1.117:11434 \
//!         RADIOBOX_VOICE_MODEL=gemma4:e4b-nvfp4 \
//!         cargo test -p radiobox-voice --test help_closed_loop -- --nocapture

use radiobox_common::help_topics;
use radiobox_voice::{ollama, Input, VoiceConfig};

#[tokio::test(flavor = "multi_thread")]
async fn every_taught_phrasing_parses_to_its_expected_tool() {
    if std::env::var("RADIOBOX_RUN_HELP_CLOSED_LOOP")
        .ok()
        .as_deref()
        != Some("1")
    {
        eprintln!(
            "skipping help closed-loop gate; set RADIOBOX_RUN_HELP_CLOSED_LOOP=1 to run \
             (requires live Ollama with the configured model resident)"
        );
        return;
    }

    let cfg = VoiceConfig::default();
    let system_prompt = radiobox_common::skill_prompts::default_intent_prompt();
    let tools = radiobox_common::skill_prompts::default_intent_tools();
    let _ = ollama::warmup(&cfg).await;

    let mut failures: Vec<String> = Vec::new();
    let mut checked = 0usize;
    for topic in help_topics::default_topics() {
        for sub in topic.subtopics {
            for p in sub.phrasings {
                checked += 1;
                let input = Input::text(p.phrase.to_string());
                let observed = match ollama::chat(
                    &input,
                    &cfg,
                    &system_prompt,
                    &tools,
                    ollama::AGGREGATOR_THINK,
                )
                .await
                {
                    Ok(tc) => tc.name,
                    Err(e) => format!("<error: {e}>"),
                };
                let ok = observed == p.expected_tool;
                eprintln!(
                    "[{}] {}/{} \"{}\" → {} (expected {})",
                    if ok { "ok" } else { "MISMATCH" },
                    topic.id,
                    sub.id,
                    p.phrase,
                    observed,
                    p.expected_tool
                );
                if !ok {
                    failures.push(format!(
                        "{}/{}: \"{}\" → {} (doc claims {})",
                        topic.id, sub.id, p.phrase, observed, p.expected_tool
                    ));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{}/{checked} taught phrasings do not parse to the tool the help doc \
         claims — fix the doc (or the prompt) before shipping:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
