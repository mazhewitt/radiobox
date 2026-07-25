//! Tool-call reading smoke checks for the Spotify skill: how
//! `extract_structured_query` maps `play_spotify` arguments onto a
//! [`StructuredQuery`]. Moved verbatim from the single-file skill's
//! `mod tests`.

use radiobox_voice::tools::ToolCall;
use serde_json::json;

use super::intent::extract_structured_query;

#[test]
fn extract_structured_query_freeform_only() {
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({"query": "Charli XCX", "heard_text": "play charli xcx on spotify"}),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert_eq!(q.query.as_deref(), Some("Charli XCX"));
    assert_eq!(q.track, None);
    assert_eq!(q.album, None);
    assert_eq!(q.artist, None);
}

#[test]
fn extract_structured_query_track_and_artist() {
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({
            "track": "running up that hill",
            "artist": "placebo",
            "heard_text": "play running up that hill by placebo on spotify",
        }),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert_eq!(q.track.as_deref(), Some("running up that hill"));
    assert_eq!(q.artist.as_deref(), Some("placebo"));
    assert_eq!(q.query, None);
}

#[test]
fn extract_structured_query_missing_fields_are_none() {
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({"heard_text": "play spotify"}),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert!(q.is_empty());
}

#[test]
fn extract_structured_query_explicit_track_marker() {
    // Contract: when the LLM honours the explicit-marker rule for
    // "play the track Wet Dream by Wet Leg", it emits track + artist
    // with the marker noun ('track') stripped. This test does NOT
    // exercise the LLM — it pins the orchestrator's read of the
    // tool-call arguments so the post-LLM path is unambiguous.
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({
            "track": "Wet Dream",
            "artist": "Wet Leg",
            "heard_text": "play the track Wet Dream by Wet Leg",
        }),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert_eq!(q.track.as_deref(), Some("Wet Dream"));
    assert_eq!(q.artist.as_deref(), Some("Wet Leg"));
    assert_eq!(q.album, None);
    assert_eq!(q.playlist, None);
    assert_eq!(q.query, None);
}

#[test]
fn extract_structured_query_show_field() {
    // Contract: when the LLM honours the explicit podcast-marker rule
    // (e.g. "play the podcast Hard Fork" → show='Hard Fork'), the
    // orchestrator reads the `show` field correctly. This pins the
    // post-LLM read so the `add-spotify-podcasts` path is unambiguous.
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({
            "show": "Hard Fork",
            "heard_text": "play the podcast Hard Fork",
        }),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert_eq!(q.show.as_deref(), Some("Hard Fork"));
    assert_eq!(q.track, None);
    assert_eq!(q.album, None);
    assert_eq!(q.artist, None);
    assert_eq!(q.playlist, None);
    assert_eq!(q.query, None);
    assert!(!q.is_empty(), "show field must make query non-empty");
}

#[test]
fn extract_structured_query_show_and_episode_selector() {
    // Contract: "play the previous Hard Fork" → show + episode='previous'.
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({
            "show": "Hard Fork",
            "episode": "previous",
            "heard_text": "play the previous Hard Fork",
        }),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert_eq!(q.show.as_deref(), Some("Hard Fork"));
    assert_eq!(q.episode.as_deref(), Some("previous"));
}

#[test]
fn extract_structured_query_episode_alone_is_empty() {
    // `episode` is a selector, not a play target: with no show/target
    // the query is still empty (handler prompts "what to play").
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({
            "episode": "previous",
            "heard_text": "play the previous one",
        }),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert_eq!(q.episode.as_deref(), Some("previous"));
    assert!(
        q.is_empty(),
        "episode selector alone must not satisfy is_empty"
    );
}

#[test]
fn extract_structured_query_empty_strings_become_none() {
    // Empty strings are treated as missing — the handler's
    // is_empty() check catches the "say what to play" case.
    let call = ToolCall {
        name: "play_spotify".to_string(),
        arguments: json!({"query": "", "track": "", "heard_text": "hey jarvis play spotify"}),
        ..Default::default()
    };
    let q = extract_structured_query(&call);
    assert_eq!(q.query, None);
    assert_eq!(q.track, None);
    assert!(q.is_empty());
}
