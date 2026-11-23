//! Skill-routing: the picker option set and the aggregator tool union are
//! derived from each registered skill's manifest, never from a separate
//! hand-maintained list.

use std::sync::Arc;

use async_trait::async_trait;
use radiobox_voice::skill::{Skill, SkillFailure, SkillManifest, SkillOutcome, Utterance};
use serde_json::{json, Value};

use super::control_lights::runtime::LightsRuntime;
use super::control_lights::{DeviceError as LightsDeviceError, LightZone, ZoneOutcome};
use super::{
    BbcSkill, ControlLightsSkill, CourtesySkill, HelpCatalog, HelpSkill, LlmAggregate, MathsSkill,
    NowPlayingSkill, OrchestratorContext, PickerConfig, PlaybackControlSkill, ReclaimSpeakerSkill,
    ShoppingListSkill, SkillRegistry, SkillRouter, SpotifySkill, StopEverythingSkill, TimerSkill,
    WasteCollectionSkill, WeatherSkill, ZoneSwitchSkill,
};
use crate::spotify::SpotifyClient;

const FALLTHROUGH_ID: &str = "aggregator";

/// Picker system prompt of a router built from `registry`, exactly as
/// `server.rs` wires it (`with_picker_from_registry`).
fn picker_prompt(registry: SkillRegistry) -> String {
    let router = SkillRouter::from_registry(registry, Box::new(StopEverythingSkill::new()))
        .with_picker_from_registry(PickerConfig::llm(FALLTHROUGH_ID));
    router
        .picker
        .as_ref()
        .expect("picker attached")
        .system_prompt()
        .to_string()
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("tool has name").to_string())
        .collect()
}

static FOO_MANIFEST: SkillManifest = SkillManifest {
    claims_via_regex: false,
    picker_advertised: true,
    aggregator_order: Some(42),
    before: &[],
};

/// A brand-new skill whose only wiring is its own `manifest()`.
struct FooSkill;

#[async_trait]
impl Skill<OrchestratorContext> for FooSkill {
    fn id(&self) -> &'static str {
        "foo"
    }
    fn manifest(&self) -> &'static SkillManifest {
        &FOO_MANIFEST
    }
    fn description(&self) -> &'static str {
        "answer questions about foo"
    }
    fn system_prompt_fragment(&self) -> Option<&'static str> {
        Some("Use `foo_query` for questions about foo.")
    }
    fn tool_subset(&self) -> Vec<Value> {
        vec![json!({
            "type": "function",
            "function": {"name": "foo_query", "description": "foo", "parameters": {"type": "object", "properties": {}}}
        })]
    }
    async fn try_dispatch(
        &self,
        _ctx: &OrchestratorContext,
        _utt: &Utterance,
    ) -> Option<Result<SkillOutcome, SkillFailure>> {
        None
    }
}

/// The production registry builder chain of `server.rs`, mirrored line for
/// line between the two marker comments: the same `.skill(..)` registrations
/// in the same order, the lights skill (registered there only when lights
/// are configured) and the help skill built from the catalog of the skills
/// before it. `extra` goes where a developer would add one more `.skill(..)`
/// line. `the_server_rs_builder_is_the_one_edit_site_for_a_new_skill` keeps
/// this mirror equal to `server.rs`.
fn registry_with(extra: Option<Box<dyn Skill<OrchestratorContext>>>) -> SkillRegistry {
    // BEGIN production-mirror
    let mut b = SkillRegistry::builder()
        .skill(Box::new(CourtesySkill::new()))
        .skill(Box::new(NowPlayingSkill::new()))
        .skill(Box::new(PlaybackControlSkill::new()))
        .skill(Box::new(ZoneSwitchSkill::new()))
        .skill(Box::new(BbcSkill::new()))
        .skill(Box::new(SpotifySkill::new(
            Arc::new(SpotifyClient::degraded_for_test()),
            Arc::new(crate::playback_memory::PlaybackMemory::new()),
        )))
        .skill(Box::new(ReclaimSpeakerSkill::new()))
        .skill(Box::new(StopEverythingSkill::new()))
        .skill(Box::new(TimerSkill::new()))
        .skill(Box::new(ShoppingListSkill::new()))
        .skill(Box::new(WeatherSkill::new()))
        .skill(Box::new(MathsSkill::new()))
        .skill(Box::new(WasteCollectionSkill::new()));
    if let Some(s) = extra {
        b = b.skill(s);
    }
    b = b.skill(Box::new(ControlLightsSkill::new(kitchen_lights_runtime())));
    let help_catalog = Arc::new(HelpCatalog::from_skills(b.skills()));
    b = b.skill(Box::new(HelpSkill::new(help_catalog)));
    // END production-mirror
    b.build()
}

// spec: skill-routing/adding-a-new-skill-requires-editing-exactly-one-file-in-production-code
#[test]
fn a_new_skill_added_by_one_builder_line_appears_in_picker_and_aggregator_views() {
    // `FooSkill` is added by one `.skill(..)` registration and nothing else.
    let registry = registry_with(Some(Box::new(FooSkill)));

    assert!(
        registry.picker_advertised_ids().contains(&"foo"),
        "picker-advertised set must derive from the manifest; got {:?}",
        registry.picker_advertised_ids()
    );
    let agg_ids: Vec<&str> = registry
        .aggregator_skills_in_order()
        .into_iter()
        .map(|s| s.id())
        .collect();
    assert!(agg_ids.contains(&"foo"), "aggregator order must include foo: {agg_ids:?}");

    let aggregate = LlmAggregate::from_registry(&registry);
    assert!(
        tool_names(aggregate.tools()).contains(&"foo_query".to_string()),
        "aggregator tool union must carry the new skill's tool_subset"
    );
    assert!(
        aggregate.system_prompt().contains("Use `foo_query` for questions about foo."),
        "aggregator prompt must carry the new skill's fragment"
    );

    let prompt = picker_prompt(registry);
    assert!(
        prompt.contains("- foo — answer questions about foo\n"),
        "picker prompt must offer the new skill from its manifest:\n{prompt}"
    );
}

// spec: skill-routing/aggregator-safety-net-registration-unchanged
#[test]
fn waste_collection_query_is_in_the_aggregator_union_owned_only_by_waste_collection() {
    // build() enforces picker-advertised ⇒ aggregator-included; reaching
    // the assertions means the invariant held.
    let registry = registry_with(None);
    let manifest = WasteCollectionSkill::new();
    let m = Skill::<OrchestratorContext>::manifest(&manifest);
    assert!(m.picker_advertised && m.aggregator_order.is_some());

    let aggregate = LlmAggregate::from_registry(&registry);
    let names = tool_names(aggregate.tools());
    assert_eq!(
        names.iter().filter(|n| *n == "waste_collection_query").count(),
        1,
        "waste_collection_query must appear exactly once in the union: {names:?}"
    );

    let owners: Vec<&str> = registry
        .aggregator_skills_in_order()
        .into_iter()
        .filter(|s| tool_names(&s.tool_subset()).contains(&"waste_collection_query".to_string()))
        .map(|s| s.id())
        .collect();
    assert_eq!(owners, vec!["waste-collection"]);
    let waste_tools = registry
        .aggregator_skills_in_order()
        .into_iter()
        .find(|s| s.id() == "waste-collection")
        .expect("waste-collection is aggregator-included")
        .tool_subset();
    assert_eq!(tool_names(&waste_tools), vec!["waste_collection_query".to_string()]);
}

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

fn kitchen_lights_runtime() -> Arc<LightsRuntime> {
    Arc::new(
        LightsRuntime::build(vec![(
            vec!["kitchen".to_string()],
            Arc::new(NoopLightZone) as Arc<dyn LightZone>,
        )])
        .expect("runtime with one zone"),
    )
}

// spec: skill-routing/skill-is-in-the-picker-option-set
#[test]
fn control_lights_is_offered_by_the_picker_prompt_as_on_off_zone_control() {
    let registry = registry_with(None);
    let prompt = picker_prompt(registry);
    let line = prompt
        .lines()
        .find(|l| l.starts_with("- control_lights — "))
        .unwrap_or_else(|| panic!("picker prompt must offer control_lights:\n{prompt}"));
    assert!(line.contains("on/off"), "description must name on/off: {line}");
    assert!(line.contains("zones"), "description must name zone control: {line}");
}

fn orchestrator_src() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn read_src(rel: &str) -> String {
    let path = orchestrator_src().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The text between `start` and the first `end` after it.
fn section<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let from = text.find(start).unwrap_or_else(|| panic!("`{start}` not found"));
    let len = text[from..]
        .find(end)
        .unwrap_or_else(|| panic!("`{end}` not found after `{start}`"));
    &text[from..from + len]
}

/// Skill types registered by `.skill(Box::new(<Type>::new(..)))` lines, in order.
fn registered_skill_types(builder: &str) -> Vec<String> {
    let re = regex::Regex::new(r"\.skill\(Box::new\((?:crate::skills::|super::)?(\w+Skill)::new\(")
        .expect("regex");
    re.captures_iter(builder).map(|c| c[1].to_string()).collect()
}

/// Production text of a source file: line comments dropped, and the
/// top-level `#[cfg(test)]` module (always last in these files) cut off.
fn production_text(source: &str) -> String {
    let cut = source.find("\n#[cfg(test)]\nmod tests").unwrap_or(source.len());
    source[..cut]
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn rust_files_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files_under(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

// spec: skill-routing/adding-a-new-skill-requires-editing-exactly-one-file-in-production-code
#[test]
fn the_server_rs_builder_is_the_one_edit_site_for_a_new_skill() {
    let server = read_src("server.rs");
    let builder = section(&server, "SkillRegistry::builder()", "registry_builder.build()");
    let server_types = registered_skill_types(builder);

    // The registry the views test runs against is the one server.rs builds.
    let this_file = include_str!("skill_routing_manifest_derived_views_tests.rs");
    let mirror = section(this_file, "// BEGIN production-mirror", "// END production-mirror");
    assert_eq!(
        registered_skill_types(mirror),
        server_types,
        "registry_with must mirror the server.rs registry builder"
    );

    // One `.skill(..)` registration per skill in the server.rs builder.
    for ty in &server_types {
        assert_eq!(
            server_types.iter().filter(|t| *t == ty).count(),
            1,
            "{ty} must be registered by exactly one builder line in server.rs"
        );
    }

    // Each registered skill's impl and its `manifest()` live in one file of
    // their own under skills/ — the file a new skill adds.
    let mut files = Vec::new();
    rust_files_under(&orchestrator_src().join("skills"), &mut files);
    let mut impl_files = Vec::new();
    for ty in &server_types {
        let needle = format!("impl Skill<OrchestratorContext> for {ty} ");
        let homes: Vec<_> = files
            .iter()
            .filter(|f| std::fs::read_to_string(f).expect("read skill file").contains(&needle))
            .collect();
        assert_eq!(homes.len(), 1, "{ty} must be implemented in one file, found {homes:?}");
        let text = std::fs::read_to_string(homes[0]).expect("read skill file");
        assert!(text.contains("fn manifest(&self)"), "{ty}'s file must declare its manifest()");
        impl_files.push(homes[0].clone());
    }
    let mut unique = impl_files.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), impl_files.len(), "two skills share a file: {impl_files:?}");

    // The picker and the aggregator are built from the registry, never from
    // a hand-picked skill list.
    assert!(server.contains("LlmAggregate::from_registry(&registry)"));
    assert!(server.contains(".with_picker_from_registry("));
    assert!(!server.contains("LlmAggregate::from_skills("), "server.rs builds the aggregate by hand");
    assert!(!server.contains(".with_picker(&"), "server.rs hands the picker its own skill list");

    // No picker, classifier, aggregator or registry code names a registered
    // skill, so there is no list there for a new skill to be added to.
    let registry = registry_with(None);
    let ids: Vec<&str> = registry.dispatch_list().iter().map(|s| s.id()).collect();
    assert_eq!(ids.len(), server_types.len());
    for rel in ["skills/picker.rs", "skills/classifier.rs", "skills/llm_fallthrough.rs", "skills/registry.rs"] {
        let text = production_text(&read_src(rel));
        for id in &ids {
            assert!(
                !text.contains(&format!("\"{id}\"")),
                "{rel} names skill id \"{id}\": a hand-maintained skill list"
            );
        }
        for ty in &server_types {
            assert!(!text.contains(ty.as_str()), "{rel} names {ty}: a hand-maintained skill list");
        }
    }
}
