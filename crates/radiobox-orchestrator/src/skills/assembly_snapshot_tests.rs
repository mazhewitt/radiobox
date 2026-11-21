//! Structural tests for the LLM aggregator.
//!
//! Slice S3 deliberately drifts the assembled prompt + tool list from the
//! pre-S2.5 baseline (playback_control schema/prompt widened, refuse-rule
//! removed from SHARED_FOOTER), so the content-equivalence snapshot tests
//! from S2.5 are gone. The structural guards below survive:
//!
//! - no monolithic SYSTEM_PROMPT / tool_definitions globals
//! - each tool contributed by exactly one skill (no double-registration)
//!
//! Wire-format invariants for the assembled prompt + tools (playback enum,
//! mandatory `heard_text`, SHARED_FOOTER carries cross-skill rules, no
//! refuse-rule) live in [`radiobox_common::skill_prompts`] tests.

use std::collections::HashMap;
use std::sync::Arc;

use super::{
    BbcSkill, ControlLightsSkill, LlmAggregate, MathsSkill, NowPlayingSkill, PlaybackControlSkill,
    ReclaimSpeakerSkill, ShoppingListSkill, SkillRegistry, SpotifySkill, StopEverythingSkill,
    TimerSkill, WasteCollectionSkill, WeatherSkill,
};
use crate::skills::control_lights::runtime::LightsRuntime;
use crate::skills::control_lights::{DeviceError as LightsDeviceError, LightZone, ZoneOutcome};
use crate::spotify::SpotifyClient;
use async_trait::async_trait;

/// Grep-based guard: the pre-S2.5 monolithic `SYSTEM_PROMPT` const and
/// `tool_definitions()` function must not exist anywhere in the
/// workspace. Catches accidental reintroduction during follow-up work.
#[test]
fn pre_s25_globals_are_removed_from_workspace() {
    use std::path::PathBuf;
    use std::process::Command;

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_path_buf();

    let banned = [
        // The old top-level prompt constant in radiobox-voice.
        (r"pub const SYSTEM_PROMPT", "crates/radiobox-voice/src"),
        // The old global tool-list aggregator in radiobox-common.
        (r"pub fn tool_definitions", "crates/radiobox-common/src"),
    ];

    for (pattern, dir) in banned {
        let path = workspace_root.join(dir);
        let output = Command::new("grep")
            .arg("-rn")
            .arg("--include=*.rs")
            .arg(pattern)
            .arg(&path)
            .output()
            .expect("invoke grep");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.is_empty(),
            "found banned global `{pattern}` in {}:\n{stdout}",
            path.display()
        );
    }
}

/// Stub backend so the snapshot tests can build a runtime without
/// HTTP. Returns Ok on every call.
struct NoopLightZone;
#[async_trait]
impl LightZone for NoopLightZone {
    fn name(&self) -> &str {
        "kitchen"
    }
    async fn set(&self, _cmd: super::control_lights::LightCommand) -> ZoneOutcome {
        ZoneOutcome::Ok {
            partial_failures: Vec::<LightsDeviceError>::new(),
        }
    }
}

fn stub_lights_runtime() -> Arc<LightsRuntime> {
    Arc::new(
        LightsRuntime::build(vec![(
            vec!["kitchen".to_string()],
            Arc::new(NoopLightZone) as Arc<dyn LightZone>,
        )])
        .expect("runtime with one zone"),
    )
}

/// Build a registry that mirrors `server.rs` but with a degraded
/// SpotifyClient so we can exercise the aggregator without I/O. Without
/// lights — the no-lights-configured production shape.
fn build_test_registry() -> SkillRegistry {
    build_test_registry_with_lights(None)
}

/// Variant that conditionally registers `ControlLightsSkill`. Lights-on
/// snapshot tests use `Some(stub_lights_runtime())` to assert the
/// with-zones production order.
fn build_test_registry_with_lights(lights_runtime: Option<Arc<LightsRuntime>>) -> SkillRegistry {
    let spotify_client = Arc::new(SpotifyClient::degraded_for_test());
    let playback = Arc::new(crate::playback_memory::PlaybackMemory::new());
    let mut b = SkillRegistry::builder()
        .skill(Box::new(NowPlayingSkill::new()))
        .skill(Box::new(PlaybackControlSkill::new()))
        .skill(Box::new(crate::skills::ZoneSwitchSkill::new()))
        .skill(Box::new(BbcSkill::new()))
        .skill(Box::new(SpotifySkill::new(spotify_client, playback)))
        .skill(Box::new(ReclaimSpeakerSkill::new()))
        .skill(Box::new(StopEverythingSkill::new()))
        .skill(Box::new(TimerSkill::new()))
        .skill(Box::new(ShoppingListSkill::new()))
        .skill(Box::new(WeatherSkill::new()))
        .skill(Box::new(MathsSkill::new()))
        .skill(Box::new(WasteCollectionSkill::new()));
    if let Some(rt) = lights_runtime {
        b = b.skill(Box::new(ControlLightsSkill::new(rt)));
    }
    // Mirrors server.rs: help catalog assembled from the registered
    // skills, then HelpSkill registered last (aggregator slot 11).
    let help_catalog = Arc::new(super::HelpCatalog::from_skills(b.skills()));
    b = b.skill(Box::new(super::HelpSkill::new(help_catalog)));
    b.build()
}

// spec: speech-understanding/per-skill-tool-ownership-is-exclusive
#[test]
fn per_skill_tool_ownership_is_exclusive() {
    let registry = build_test_registry();
    let aggregate = LlmAggregate::from_registry(&registry);
    let mut counts: HashMap<String, usize> = HashMap::new();
    for tool in aggregate.tools() {
        let name = tool["function"]["name"]
            .as_str()
            .expect("tool has name")
            .to_string();
        *counts.entry(name).or_insert(0) += 1;
    }
    let duplicates: Vec<_> = counts.iter().filter(|(_, n)| **n > 1).collect();
    assert!(
        duplicates.is_empty(),
        "tools contributed by more than one skill: {duplicates:?}"
    );
}

/// Pin the dispatch order to today's: NowPlaying → PlaybackControl → Bbc
/// → Spotify → StopEverything → Timer → ShoppingList → Weather → Maths.
/// Per the `skill-routing` spec, this preserves all existing claim
/// precedence scenarios.
#[test]
fn registry_dispatch_order_matches_pre_change_order() {
    use radiobox_voice::skill::Skill;
    let registry = build_test_registry();
    let ids: Vec<&'static str> = registry.dispatch_list().iter().map(|s| s.id()).collect();
    assert_eq!(
        ids,
        vec![
            "now-playing",
            "playback-control",
            // speaker-zone (pipewire-airplay-zones) declares before:[bbc,spotify]
            // and is registered here so it claims "play this in the living room".
            "speaker-zone",
            "bbc",
            "spotify",
            "reclaim-speaker",
            "stop-everything",
            "timer",
            "shopping-list",
            "weather",
            "maths",
            "waste-collection",
            "help",
        ]
    );
}

/// Pin the picker-advertised id set to today's: bbc, weather, timer,
/// shopping-list, maths. The fallthrough id is added by the picker's own
/// wiring (`PickerConfig::fallthrough_id`) and is not part of the
/// registry's view.
// spec: skill-routing/picker-set-is-preserved-with-waste-collection-appended
// spec: skill-routing/picker-prompt-does-not-advertise-spotifyskill
#[test]
fn registry_picker_advertised_set_matches_pre_change() {
    use std::collections::HashSet;
    let registry = build_test_registry();
    let actual: HashSet<&'static str> = registry.picker_advertised_ids().iter().copied().collect();
    let expected: HashSet<&'static str> = [
        "bbc",
        "weather",
        "timer",
        "shopping-list",
        "maths",
        "waste-collection",
    ]
    .into_iter()
    .collect();
    assert_eq!(actual, expected);
}

/// Pin the aggregator order to today's:
/// Bbc → PlaybackControl → NowPlaying → ShoppingList → Timer → StopEverything → Weather → Spotify → Maths.
#[test]
fn registry_aggregator_order_matches_pre_change() {
    use radiobox_voice::skill::Skill;
    let registry = build_test_registry();
    let ids: Vec<&'static str> = registry
        .aggregator_skills_in_order()
        .into_iter()
        .map(|s| s.id())
        .collect();
    assert_eq!(
        ids,
        vec![
            "bbc",
            "playback-control",
            "now-playing",
            "shopping-list",
            "timer",
            "stop-everything",
            "weather",
            "spotify",
            "maths",
            "waste-collection",
            "help",
        ]
    );
}

/// Spec invariant from `skill-routing/spec.md` ("Adding a new skill
/// requires editing exactly one file in production code"): every skill
/// constructor SHALL appear exactly once in `server.rs` — the single
/// `SkillRegistry::builder()` call.
///
/// We narrow the grep to `server.rs` (rather than the whole crate) so
/// the test doesn't have to distinguish inline `#[cfg(test)] mod tests`
/// blocks from production code. The spec's promise is "one file change
/// per new skill," and `server.rs` is that file.
// spec: skill-routing/each-existing-skill-constructor-is-referenced-once-outside-tests
#[test]
fn each_skill_constructor_appears_exactly_once_in_server_rs() {
    use std::fs;
    use std::path::PathBuf;

    let server_rs = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("server.rs");
    let contents = fs::read_to_string(&server_rs).expect("read server.rs");

    let constructors = [
        "NowPlayingSkill::new(",
        "PlaybackControlSkill::new(",
        "BbcSkill::new(",
        "SpotifySkill::new(",
        "StopEverythingSkill::new(",
        "TimerSkill::new(",
        "ShoppingListSkill::new(",
        "WeatherSkill::new(",
        "MathsSkill::new(",
        "WasteCollectionSkill::new(",
        "ZoneSwitchSkill::new(",
        "ReclaimSpeakerSkill::new(",
        // control_lights is conditionally registered (only when
        // `lights_runtime` is `Some`) but the constructor invocation
        // still appears exactly once in server.rs, inside the
        // `if let Some(rt) = lights_runtime` block.
        "ControlLightsSkill::new(",
        "HelpSkill::new(",
    ];

    for ctor in constructors {
        let count = contents.matches(ctor).count();
        assert_eq!(
            count, 1,
            "constructor `{ctor}` appears {count} times in server.rs — \
             per skill-routing spec, each skill SHALL be constructed in exactly \
             one production site (the `SkillRegistry::builder()` call)"
        );
    }
}

// ── With-lights variant: pins the production order on a host that has
//    lights.yaml zones configured. ControlLightsSkill declares
//    `before: ["bbc", "spotify"]` so the toposort hoists it ahead of
//    BBC + Spotify in the dispatch list; it sits at aggregator_order=10
//    (after waste_collection at 9). On hosts without zones (no-lights
//    snapshot tests above) the skill is absent and these orderings stay
//    identical to the pre-change baselines.

// spec: skill-routing/lights-utterance-is-not-stolen-by-spotify-keyword-claim
#[test]
fn registry_dispatch_order_includes_lights_before_bbc_and_spotify() {
    use radiobox_voice::skill::Skill;
    let registry = build_test_registry_with_lights(Some(stub_lights_runtime()));
    let ids: Vec<&'static str> = registry.dispatch_list().iter().map(|s| s.id()).collect();
    let lights_idx = ids
        .iter()
        .position(|id| *id == "control_lights")
        .expect("control_lights must be in dispatch list when lights runtime is provided");
    let bbc_idx = ids.iter().position(|id| *id == "bbc").expect("bbc present");
    let spotify_idx = ids
        .iter()
        .position(|id| *id == "spotify")
        .expect("spotify present");
    assert!(
        lights_idx < bbc_idx,
        "control_lights must dispatch before bbc; got ids={ids:?}"
    );
    assert!(
        lights_idx < spotify_idx,
        "control_lights must dispatch before spotify; got ids={ids:?}"
    );
}

#[test]
fn registry_dispatch_order_puts_speaker_zone_before_bbc_and_spotify() {
    // pipewire-airplay-zones: ZoneSwitchSkill declares `before: ["bbc","spotify"]`
    // so "play this in the living room" routes to the zone switch, not a play.
    use radiobox_voice::skill::Skill;
    let registry = build_test_registry();
    let ids: Vec<&'static str> = registry.dispatch_list().iter().map(|s| s.id()).collect();
    let zone_idx = ids
        .iter()
        .position(|id| *id == "speaker-zone")
        .expect("speaker-zone must be in the dispatch list");
    let bbc_idx = ids.iter().position(|id| *id == "bbc").expect("bbc present");
    let spotify_idx = ids
        .iter()
        .position(|id| *id == "spotify")
        .expect("spotify present");
    assert!(
        zone_idx < bbc_idx,
        "speaker-zone must dispatch before bbc; got ids={ids:?}"
    );
    assert!(
        zone_idx < spotify_idx,
        "speaker-zone must dispatch before spotify; got ids={ids:?}"
    );
}

#[test]
fn registry_picker_advertised_set_includes_control_lights_when_configured() {
    let registry = build_test_registry_with_lights(Some(stub_lights_runtime()));
    let ids: std::collections::HashSet<&'static str> =
        registry.picker_advertised_ids().iter().copied().collect();
    assert!(
        ids.contains("control_lights"),
        "control_lights must be picker-advertised when the runtime is provided; got: {ids:?}"
    );
}

#[test]
fn registry_aggregator_order_pins_control_lights_at_position_10() {
    use radiobox_voice::skill::Skill;
    let registry = build_test_registry_with_lights(Some(stub_lights_runtime()));
    let ids: Vec<&'static str> = registry
        .aggregator_skills_in_order()
        .into_iter()
        .map(|s| s.id())
        .collect();
    // Pre-change order plus control_lights at the tail (slot 10).
    assert_eq!(
        ids,
        vec![
            "bbc",
            "playback-control",
            "now-playing",
            "shopping-list",
            "timer",
            "stop-everything",
            "weather",
            "spotify",
            "maths",
            "waste-collection",
            "control_lights",
            "help",
        ]
    );
}

/// Spec `skill-routing` — "Aggregator tool union includes help": the help
/// tool is reachable through the aggregator, and the help skill is never
/// offered to the picker.
// spec: skill-routing/aggregator-tool-union-includes-help
#[test]
fn aggregator_union_includes_help_and_picker_does_not_advertise_it() {
    let registry = build_test_registry();
    let aggregate = LlmAggregate::from_registry(&registry);
    let has_help = aggregate
        .tools()
        .iter()
        .any(|t| t["function"]["name"] == "help");
    assert!(has_help, "aggregator tool union must contain `help`");
    assert!(
        aggregate.system_prompt().contains("NEVER use `help`"),
        "assembled prompt must carry the anti-turn-stealing help fragment"
    );
    assert!(
        !registry.picker_advertised_ids().contains(&"help"),
        "help must never be picker-advertised"
    );
}

/// Spec `voice-help` — the help tool's closed topic enum equals the
/// registry-assembled catalog (per-skill `help_fragment` contributions in
/// registration order), and matches the static default mirror used by the
/// corpus-replay harness when all help-contributing skills are registered.
#[test]
fn help_topic_enum_matches_registry_contributions_and_default_mirror() {
    let registry = build_test_registry_with_lights(Some(stub_lights_runtime()));
    let aggregate = LlmAggregate::from_registry(&registry);
    let help = aggregate
        .tools()
        .iter()
        .find(|t| t["function"]["name"] == "help")
        .expect("help tool present")
        .clone();
    let enum_ids: Vec<&str> = help["function"]["parameters"]["properties"]["topic"]["enum"]
        .as_array()
        .expect("topic enum")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let expected: Vec<&str> = radiobox_common::help_topics::default_topics()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(
        enum_ids, expected,
        "registry-assembled help topics drifted from \
         radiobox_common::help_topics::default_topics() — the corpus-replay \
         mirror (default_intent_tools) no longer matches production"
    );
}

/// Reject a picker-advertised skill without an aggregator slot.
/// Surfaces the structural invariant from the `skill-routing` spec.
#[test]
#[should_panic(expected = "picker_advertised but not aggregator_advertised")]
fn registry_rejects_picker_advertised_without_aggregator() {
    use async_trait::async_trait;
    use radiobox_voice::skill::{Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance};

    static M: SkillManifest = SkillManifest {
        claims_via_regex: false,
        picker_advertised: true,
        aggregator_order: None,
        before: &[],
    };

    struct BadSkill;
    #[async_trait]
    impl Skill<super::OrchestratorContext> for BadSkill {
        fn id(&self) -> &'static str {
            "weather"
        }
        fn manifest(&self) -> &'static SkillManifest {
            &M
        }
        async fn try_dispatch(
            &self,
            _ctx: &super::OrchestratorContext,
            _utt: &Utterance,
        ) -> Option<Result<SkillOutcome, SkillFailure>> {
            None
        }
    }

    let _ = SkillRegistry::builder().skill(Box::new(BadSkill)).build();
}

/// Skill type names registered via `.skill(..)` in `src`, path prefix stripped, in source order. The needle is assembled
/// at runtime so this function's own text never matches it.
fn registered_skill_types(src: &str) -> Vec<String> {
    let needle = format!(".skill({}", "Box::new(");
    src.split(needle.as_str())
        .skip(1)
        .map(|rest| {
            let path = rest.split("::new(").next().unwrap_or("");
            path.rsplit("::").next().unwrap_or("").trim().to_string()
        })
        .collect()
}

/// 04-A (architecture-debt-survey): the hand-kept static surface
/// (`default_intent_prompt` / `default_intent_tools`, used by the CLI,
/// eval, corpus replay and probes) must advertise exactly what the
/// production aggregator (`LlmAggregate::from_registry`) sends: same
/// prompt fragments in the same order, same tool names in the same order.
///
/// Allow-listed differences (by design, not compared here):
/// - control_lights schema bytes: the registry reads the live zone roster,
///   the static path carries a representative zone list (speech-understanding
///   "control_lights tool schema is assembled from the live zone roster").
///   Hence tool NAMES are compared, not schemas.
/// - lights-off production: `ControlLightsSkill` is only registered when
///   lights are configured; the static path always includes it. Parity is
///   checked against the lights-on registry.
/// - `CourtesySkill`: registered first in server.rs but absent from the
///   test builder; it contributes no prompt fragment or tool (asserted).
#[test]
fn default_intent_surface_matches_registry_aggregate() {
    use radiobox_common::skill_prompts::{default_intent_prompt, default_intent_tools};
    use radiobox_voice::skill::Skill;

    // The test builder must register the same skills as server.rs (bar
    // Courtesy, checked below), or parity against it proves nothing.
    let server_src = include_str!("../server.rs");
    let this_src = include_str!("assembly_snapshot_tests.rs");
    let builder_src = this_src
        .split("fn build_test_registry_with_lights(")
        .nth(1)
        .and_then(|s| s.split("b.build()").next())
        .expect("builder body");
    let server_types: Vec<String> = registered_skill_types(server_src)
        .into_iter()
        .filter(|t| t != "CourtesySkill")
        .collect();
    let builder_types = registered_skill_types(builder_src);
    assert_eq!(
        builder_types, server_types,
        "build_test_registry_with_lights drifted from server.rs's .skill(..) list"
    );
    let courtesy = super::CourtesySkill::new();
    assert!(courtesy.system_prompt_fragment().is_none());
    assert!(courtesy.tool_subset().is_empty());

    let registry = build_test_registry_with_lights(Some(stub_lights_runtime()));
    let aggregate = LlmAggregate::from_registry(&registry);

    let names = |tools: &[serde_json::Value]| -> Vec<String> {
        tools
            .iter()
            .map(|t| {
                t["function"]["name"]
                    .as_str()
                    .expect("tool has function.name")
                    .to_string()
            })
            .collect()
    };
    assert_eq!(
        names(&default_intent_tools()),
        names(aggregate.tools()),
        "default_intent_tools() tool names/order drifted from the registry aggregate"
    );
    assert_eq!(
        default_intent_prompt(),
        aggregate.system_prompt(),
        "default_intent_prompt() drifted from the registry aggregate's prompt"
    );
}
