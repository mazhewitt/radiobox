//! The static default-aggregate intent surface (`default_intent_prompt()` +
//! `default_intent_tools()`), which the voice bridge serialises for Ollama
//! with no live runtime: footer rules, fragment ordering, the lights
//! vocabulary and the BBC tool list.

use radiobox_common::skill_prompts::{
    default_intent_prompt, default_intent_tools, CONTROL_LIGHTS_COLOUR_VOCAB,
    CONTROL_LIGHTS_REPRESENTATIVE_ZONES, MATHS_PROMPT_FRAGMENT, SHARED_FOOTER,
    SPOTIFY_PROMPT_FRAGMENT,
};
use serde_json::Value;

fn tool_named<'a>(tools: &'a [Value], name: &str) -> Option<&'a Value> {
    tools.iter().find(|t| t["function"]["name"] == name)
}

// spec: speech-understanding/aggregator-footer-carries-the-cross-skill-bare-stop-bare-pause-rules
#[test]
fn rendered_prompt_footer_carries_bare_stop_pause_resume_and_timer_keyword_rules() {
    let prompt = default_intent_prompt();
    let footer_at = prompt
        .find(SHARED_FOOTER)
        .expect("rendered prompt must contain SHARED_FOOTER");
    let footer = &prompt[footer_at..];

    for rule in [
        "- 'stop' (bare) → playback_control(action='stop')",
        "- 'pause' (bare) → playback_control(action='pause')",
        "- 'resume' (bare) → playback_control(action='resume')",
        "- The word 'timer' MUST appear (or 'everything'/'shut up' for the panic verb) for any *_timer",
    ] {
        assert!(footer.contains(rule), "footer missing rule: {rule}");
    }
}

// spec: speech-understanding/maths-prompt-fragment-is-present-in-the-default-aggregate-prompt
#[test]
fn maths_fragment_sits_after_spotify_and_before_the_footer() {
    let prompt = default_intent_prompt();
    let spotify = prompt.find(SPOTIFY_PROMPT_FRAGMENT).expect("spotify fragment");
    let maths = prompt.find(MATHS_PROMPT_FRAGMENT).expect("maths fragment");
    let footer = prompt.find(SHARED_FOOTER).expect("shared footer");
    assert!(spotify < maths, "maths fragment must follow the Spotify fragment");
    assert!(maths < footer, "maths fragment must precede the shared footer");
}

// spec: speech-understanding/static-intent-path-carries-vocabulary-without-a-live-roster
#[test]
fn static_control_lights_schema_lists_colour_vocab_and_representative_zones() {
    // The static surface is assembled with no runtime: nothing live is passed in.
    let _prompt = default_intent_prompt();
    let tools = default_intent_tools();
    let lights = tool_named(&tools, "control_lights_zone_set")
        .expect("static tool list must carry control_lights_zone_set");
    let text = serde_json::to_string(lights).unwrap();

    assert!(!CONTROL_LIGHTS_COLOUR_VOCAB.is_empty());
    for colour in CONTROL_LIGHTS_COLOUR_VOCAB {
        assert!(text.contains(colour), "schema missing colour {colour}");
    }
    assert!(!CONTROL_LIGHTS_REPRESENTATIVE_ZONES.is_empty());
    for zone in CONTROL_LIGHTS_REPRESENTATIVE_ZONES {
        assert!(text.contains(zone), "schema missing zone {zone}");
    }
}

// spec: speech-understanding/the-voice-bridge-tool-list-contains-play-audio-and-not-the-legacy-on-demand-tools
#[test]
fn voice_bridge_tool_list_has_play_audio_and_no_legacy_on_demand_tools() {
    let tools = default_intent_tools();
    let play_audio = tool_named(&tools, "play_audio").expect("play_audio must be listed");
    let params = &play_audio["function"]["parameters"];
    let props = params["properties"].as_object().expect("properties object");

    let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["episode", "heard_text", "name"]);
    for key in keys {
        assert_eq!(props[key]["type"], "string", "{key} must be a string");
    }
    let mut required: Vec<&str> = params["required"]
        .as_array()
        .expect("required array")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    required.sort_unstable();
    assert_eq!(required, ["heard_text", "name"], "episode must be optional");

    assert!(tool_named(&tools, "play_podcast").is_none());
    assert!(tool_named(&tools, "play_programme").is_none());
}
