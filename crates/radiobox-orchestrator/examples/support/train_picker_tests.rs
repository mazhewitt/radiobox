//! Tests for the picker trainer's activation-record loader.

use super::*;

fn class_idx() -> HashMap<&'static str, usize> {
    CLASSES.iter().enumerate().map(|(i, c)| (*c, i)).collect()
}

fn record(skill: &str, via: &str, command: &str, transcript: &str) -> Value {
    json!({
        "schema": "radiobox.activation/v1",
        "asr": { "transcript": transcript, "engine": "whisper", "dur_ms_server": 120 },
        "intent": { "skill": skill, "via": via, "command": command, "args": {} },
        "outcome": "success",
    })
}

// spec: activations-buffer/pre-s2-record-is-still-readable
#[test]
fn pre_s2_monolithic_record_is_loaded_as_a_valid_v1_record() {
    let dir = tempfile::tempdir().unwrap();
    let monolithic = record("monolithic", "regex", "play_live_radio", "play radio four");
    let per_skill = record("timer", "regex", "start_timer", "set a timer for five minutes");
    fs::write(dir.path().join("a-pre-s2.json"), monolithic.to_string()).unwrap();
    fs::write(dir.path().join("b-post-s2.json"), per_skill.to_string()).unwrap();

    let idx = class_idx();
    let mut examples = Vec::new();
    let added = load_activations(dir.path(), &idx, &mut examples).unwrap();

    assert_eq!(added, 2, "the legacy skill id must not cause the record to be skipped");
    assert_eq!(
        examples[0],
        (idx["bbc"], tokenise("play radio four")),
        "the pre-S2 record contributes its transcript, labelled by intent.command"
    );
    assert_eq!(examples[1], (idx["timer"], tokenise("set a timer for five minutes")));
}
