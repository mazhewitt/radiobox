//! Eval gate for the `lights-near-miss-resolution` change.
//!
//! Runs the near-miss corpus (`near_miss_corpus.toml`) through `intent()`
//! and reports how often gemma snaps a spoken room synonym to the closest
//! configured zone and normalises an unknown colour word to a known
//! vocabulary entry.
//!
//! Ignored by default — needs laptop Ollama at `OLLAMA_BASE_URL` (or
//! 127.0.0.1:11434) with `gemma4:e4b` pulled. Run with:
//!
//! ```
//! cargo test -p radiobox-voice --test near_miss_lights \
//!     -- --ignored --nocapture
//! ```

use radiobox_voice::eval;
use radiobox_voice::types::VoiceConfig;
use std::path::PathBuf;

fn corpus_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("near_miss_corpus.toml")
}

#[test]
fn near_miss_corpus_loads() {
    eval::load_manifest(&corpus_path()).expect("near-miss corpus loads");
}

#[tokio::test]
#[ignore = "requires Ollama + gemma4:e4b (load-bearing eval gate, run manually)"]
async fn near_miss_snap_and_normalise_rate() {
    let cfg = VoiceConfig::default();
    let report = eval::run(&corpus_path(), &cfg).await.expect("eval run");
    report.print();
    assert!(report.total() > 0, "corpus was empty");

    // The corpus splits into three behaviours with different reliability
    // contracts (see eval-result.md). The eval measured gemma-e4b as
    // *reliable* at zone snapping and cross-skill routing, but only
    // *best-effort* at normalising non-obvious colour words (aubergine /
    // ruby / rose flip run-to-run). Un-normalised colours degrade to a
    // clean spoken refusal at dispatch (`colour::resolve` → UnknownEntity),
    // never a wrong action — so colour is intentionally NOT a hard gate.
    let (mut zone_total, mut zone_pass) = (0u32, 0u32);
    let (mut colour_total, mut colour_pass) = (0u32, 0u32);
    let (mut neg_total, mut neg_pass) = (0u32, 0u32);
    for r in &report.results {
        let pass = r.outcome == eval::Outcome::Pass;
        if r.expected_tool == "control_lights_zone_set" {
            let ent = r.expected_entity.as_deref().unwrap_or("");
            let is_state = ent.ends_with("|on") || ent.ends_with("|off");
            if is_state {
                zone_total += 1;
                zone_pass += u32::from(pass);
            } else {
                colour_total += 1;
                colour_pass += u32::from(pass);
            }
        } else {
            neg_total += 1;
            neg_pass += u32::from(pass);
        }
    }
    println!(
        "zone-snap {zone_pass}/{zone_total} | colour(best-effort) {colour_pass}/{colour_total} | neg-control {neg_pass}/{neg_total}"
    );

    // HARD: zone synonyms must snap to the closest configured zone.
    assert_eq!(
        zone_pass, zone_total,
        "zone near-miss must snap reliably ({zone_pass}/{zone_total})"
    );
    // HARD: colour-map words ('lemon', 'sky') in non-lights utterances must
    // NOT route to control_lights (cross-skill safety).
    assert_eq!(
        neg_pass, neg_total,
        "negative controls must not route to lights ({neg_pass}/{neg_total})"
    );
    // SOFT: colour normalisation is best-effort. Sanity floor only — the
    // path must work for the obvious mappings (banana→yellow) and the exact
    // vocabulary words (sea green); the exotic long tail safely refuses.
    assert!(
        colour_pass >= 1,
        "colour normalisation produced no in-vocabulary mappings at all ({colour_pass}/{colour_total}) — the path is broken, not merely best-effort"
    );
}
