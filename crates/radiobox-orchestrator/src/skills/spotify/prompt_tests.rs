//! Scoped-prompt and tool-schema smoke checks for the Spotify skill: the
//! tool subset it contributes to the aggregator, the prompt/schema field
//! parity rules, and the cross-skill leak guard. Moved verbatim from the
//! single-file skill's `mod tests`.

use std::sync::Arc;

use radiobox_common::skill_prompts::{play_spotify_schema, spotify_tools, SPOTIFY_PROMPT_FRAGMENT};
use radiobox_voice::skill::Skill;
use serde_json::Value;
use tokio::sync::RwLock;

use super::intent::SPOTIFY_SCOPED_SYSTEM_PROMPT;
use super::SpotifySkill;
use crate::spotify::{Provider, SpotifyClient};

#[test]
fn tool_subset_contributes_play_spotify_to_aggregator() {
    // SpotifySkill contributes `play_spotify` to the aggregator
    // union as an ASR-degraded safety net (see
    // `feedback_add_play_spotify_to_aggregator`).
    let client = build_offline_client();
    let provider = Arc::new(RwLock::new(Provider::Bbc));
    let skill = SpotifySkill::new(client, provider);
    let tools = skill.tool_subset();
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| {
            t.get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
        })
        .collect();
    assert_eq!(names, vec!["play_spotify"]);
}

#[test]
fn system_prompt_fragment_describes_play_spotify() {
    let client = build_offline_client();
    let provider = Arc::new(RwLock::new(Provider::Bbc));
    let skill = SpotifySkill::new(client, provider);
    let frag = skill.system_prompt_fragment().expect("fragment");
    assert!(frag.contains("play_spotify"));
}

#[test]
fn scoped_prompt_excludes_cross_skill_rule_names() {
    // The scoped prompt MUST NOT mention rule names for tools that
    // are not in its tool list. If the orchestrator ever copies a
    // chunk of `default_intent_prompt` into this string by accident,
    // it'd reintroduce cross-skill cross-talk on the scoped call.
    let forbidden = [
        "playback_control",
        "start_timer",
        "cancel_timer",
        "stop_everything",
        "add_to_shopping_list",
        "weather_query",
        "now_playing",
        "play_live_radio",
        "play_audio",
        "search_bbc_sounds",
    ];
    for name in forbidden {
        assert!(
            !SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(name),
            "scoped prompt leaks cross-skill rule name: {name}"
        );
    }
}

#[test]
fn scoped_tool_list_is_exactly_play_spotify() {
    let tools = spotify_tools();
    assert_eq!(tools.len(), 1);
    let name = tools[0]
        .get("function")
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str);
    assert_eq!(name, Some("play_spotify"));
}

#[test]
fn play_spotify_schema_required_fields() {
    // Only `heard_text` is required. `query` and the structured
    // fields (`track`, `album`, `artist`, `playlist`, `genre`,
    // `year`) are all optional — structured fields can substitute
    // for `query`.
    let schema = play_spotify_schema();
    let required = schema
        .get("function")
        .and_then(|f| f.get("parameters"))
        .and_then(|p| p.get("required"))
        .and_then(Value::as_array)
        .cloned()
        .expect("required array");
    let names: Vec<&str> = required.iter().filter_map(Value::as_str).collect();
    assert_eq!(
        names,
        vec!["heard_text"],
        "only heard_text must be required"
    );

    let properties = schema
        .get("function")
        .and_then(|f| f.get("parameters"))
        .and_then(|p| p.get("properties"))
        .and_then(Value::as_object)
        .expect("properties object");
    for field in [
        "track",
        "album",
        "artist",
        "playlist",
        "show",
        "genre",
        "year",
        "episode",
        "query",
        "heard_text",
    ] {
        assert!(
            properties.contains_key(field),
            "schema missing property {field}"
        );
    }
}

#[test]
fn scoped_prompt_mentions_each_structured_field() {
    // The scoped prompt must name every structured field so the LLM
    // knows the slot exists. Drift between schema and prompt is a
    // class of bug we want a unit test to catch. `show` is the
    // podcast field added in `add-spotify-podcasts`.
    for field in [
        "track", "album", "artist", "playlist", "show", "genre", "year", "episode",
    ] {
        assert!(
            SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(field),
            "scoped prompt missing structured field: {field}"
        );
    }
}

#[test]
fn scoped_prompt_and_fragment_carry_episode_selector_rule() {
    // Task 5.3: the `episode` selector rule must appear in BOTH the
    // scoped prompt and the aggregator-path fragment so the regex-claim
    // and ASR-degraded paths extract the selector identically. Assert
    // on the rule label and its verbatim-strip instruction, not just an
    // example, so dropping the rule trips the test.
    for prompt in [SPOTIFY_SCOPED_SYSTEM_PROMPT, SPOTIFY_PROMPT_FRAGMENT] {
        assert!(
            prompt.contains("Episode selector"),
            "prompt missing the episode-selector rule label"
        );
        assert!(
            prompt.contains("VERBATIM"),
            "prompt missing the verbatim selector-token instruction"
        );
    }
}

#[test]
fn scoped_prompt_mentions_explicit_marker_rule() {
    // Per `spotify-explicit-type-markers` and `add-spotify-podcasts`:
    // the scoped prompt must teach the LLM to honour explicit type
    // markers ("the track X", "the album X", "the playlist X",
    // "the podcast X") as deterministic field selectors.
    for needle in ["the track", "the album", "the playlist", "the podcast"] {
        assert!(
            SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(needle),
            "scoped prompt missing explicit-marker rule needle: {needle:?}"
        );
    }
}

#[test]
fn prompt_fragment_mentions_explicit_marker_rule() {
    // Same rule must be mirrored on the aggregator-path fragment so
    // ASR-degraded turns get identical routing (per design D5).
    // `show` / `"the podcast"` added for `add-spotify-podcasts`.
    for needle in ["the track", "the album", "the playlist", "the podcast"] {
        assert!(
            SPOTIFY_PROMPT_FRAGMENT.contains(needle),
            "SPOTIFY_PROMPT_FRAGMENT missing explicit-marker rule needle: {needle:?}"
        );
    }
}

#[test]
fn scoped_prompt_strips_show_recency_filler() {
    // Per `add-spotify-podcast-latest` task 5.1: the scoped prompt must
    // teach the LLM to strip recency filler ("latest", "newest", "the")
    // from the `show` field so "play the latest Hard Fork podcast"
    // → show='hard fork', NOT show='latest hard fork'. Assert on the
    // strip *instruction* (not just the example words) so a future edit
    // that drops the rule but keeps an example trips the test.
    assert!(
        SPOTIFY_SCOPED_SYSTEM_PROMPT.contains("strip leading recency filler"),
        "scoped prompt missing the show filler-strip instruction"
    );
    for needle in ["latest", "newest", "the"] {
        assert!(
            SPOTIFY_SCOPED_SYSTEM_PROMPT.contains(needle),
            "scoped prompt missing show filler-strip needle: {needle:?}"
        );
    }
}

#[test]
fn prompt_fragment_strips_show_recency_filler() {
    // Parity with `scoped_prompt_strips_show_recency_filler`: the
    // aggregator-path fragment must carry the same show filler-strip
    // rule so ASR-degraded turns get identical extraction.
    assert!(
        SPOTIFY_PROMPT_FRAGMENT.contains("strip leading recency filler"),
        "SPOTIFY_PROMPT_FRAGMENT missing the show filler-strip instruction"
    );
    for needle in ["latest", "newest", "the"] {
        assert!(
            SPOTIFY_PROMPT_FRAGMENT.contains(needle),
            "SPOTIFY_PROMPT_FRAGMENT missing show filler-strip needle: {needle:?}"
        );
    }
}


/// Build a SpotifyClient suitable for prompt/tool shape-checks. The
/// client is permanently degraded — these tests inspect static
/// prompt fragments and tool schemas that never touch the client.
fn build_offline_client() -> Arc<SpotifyClient> {
    Arc::new(SpotifyClient::degraded_for_test())
}
