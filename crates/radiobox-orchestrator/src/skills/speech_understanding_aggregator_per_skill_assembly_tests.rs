//! speech-understanding: the aggregator prompt and tool list are assembled
//! from per-skill registrations, and every picker-advertised skill has both
//! a scoped prompt and an aggregator registration.

use std::sync::Arc;

use radiobox_common::skill_prompts::{BBC_SCOPED_SYSTEM_PROMPT, SHARED_FOOTER, SHARED_HEADER};
use serde_json::Value;

use super::{
    BbcSkill, LlmAggregate, MathsSkill, NowPlayingSkill, PlaybackControlSkill,
    ReclaimSpeakerSkill, ShoppingListSkill, SkillRegistry, SpotifySkill, StopEverythingSkill,
    TimerSkill, WasteCollectionSkill, WeatherSkill,
};
use crate::spotify::SpotifyClient;

/// Registers the production skill set in a deliberately scrambled order,
/// so registration order and `aggregator_order` disagree.
fn scrambled_registry() -> SkillRegistry {
    let spotify_client = Arc::new(SpotifyClient::degraded_for_test());
    let playback = Arc::new(crate::playback_memory::PlaybackMemory::new());
    let b = SkillRegistry::builder()
        .skill(Box::new(WeatherSkill::new()))
        .skill(Box::new(WasteCollectionSkill::new()))
        .skill(Box::new(crate::skills::CourtesySkill::new()))
        .skill(Box::new(ShoppingListSkill::new()))
        .skill(Box::new(MathsSkill::new()))
        .skill(Box::new(TimerSkill::new()))
        .skill(Box::new(StopEverythingSkill::new()))
        .skill(Box::new(SpotifySkill::new(spotify_client, playback)))
        .skill(Box::new(ReclaimSpeakerSkill::new()))
        .skill(Box::new(crate::skills::ZoneSwitchSkill::new()))
        .skill(Box::new(BbcSkill::new()))
        .skill(Box::new(PlaybackControlSkill::new()))
        .skill(Box::new(NowPlayingSkill::new()));
    let help_catalog = Arc::new(super::HelpCatalog::from_skills(b.skills()));
    b.skill(Box::new(super::HelpSkill::new(help_catalog))).build()
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("tool name").to_string())
        .collect()
}

// spec: speech-understanding/aggregator-assembly-remains-per-skill-registered
#[test]
fn aggregator_prompt_is_fragments_in_aggregator_order_and_tools_are_their_union() {
    let registry = scrambled_registry();
    let aggregate = LlmAggregate::from_registry(&registry);

    // Expected order derived straight from the manifests, independent of
    // the registry's own ordering helper.
    let mut contributors: Vec<(u32, usize)> = registry
        .dispatch_list()
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.manifest().aggregator_order.map(|o| (o as u32, i)))
        .collect();
    contributors.sort();
    let skills = registry.dispatch_list();

    let mut sections = vec![SHARED_HEADER.to_string()];
    let mut expected_tools: Vec<Value> = Vec::new();
    for (_, i) in &contributors {
        if let Some(f) = skills[*i].system_prompt_fragment() {
            sections.push(f.to_string());
        }
        expected_tools.extend(skills[*i].tool_subset());
    }
    sections.push(SHARED_FOOTER.to_string());
    assert_eq!(aggregate.system_prompt(), sections.join("\n\n"));

    // Not registration order: the same fragments joined in registration
    // order give a different prompt.
    let mut reg_sections = vec![SHARED_HEADER.to_string()];
    for s in skills.iter().filter(|s| s.manifest().aggregator_order.is_some()) {
        if let Some(f) = s.system_prompt_fragment() {
            reg_sections.push(f.to_string());
        }
    }
    reg_sections.push(SHARED_FOOTER.to_string());
    assert_ne!(
        aggregate.system_prompt(),
        reg_sections.join("\n\n"),
        "registration order must not decide the prompt order"
    );

    // Tool list is the union of the registered skills' tool subsets.
    assert_eq!(aggregate.tools(), expected_tools.as_slice());
    let mut every_registered: Vec<String> = skills
        .iter()
        .filter(|s| s.manifest().aggregator_order.is_some())
        .flat_map(|s| tool_names(&s.tool_subset()))
        .collect();
    let mut assembled = tool_names(aggregate.tools());
    every_registered.sort();
    assembled.sort();
    assert_eq!(assembled, every_registered);
}

const UNIVERSAL_PREAMBLE_LINES: [&str; 2] = [
    "Always populate `heard_text` with your verbatim transcription.",
    "If the audio begins with the wake phrase 'hey jarvis' (or variants like 'hi jarvis', 'jarvis'), ignore the wake phrase and act on the command that follows it. The wake phrase is the trigger — never refuse or call a tool because of it.",
];

const CROSS_SKILL_RULES: [&str; 5] = [
    "Critical disambiguation:",
    "'stop' (bare) → playback_control(action='stop')",
    "'pause' (bare) → playback_control(action='pause')",
    "'resume' (bare) → playback_control(action='resume')",
    "The word 'timer' MUST appear",
];

// spec: speech-understanding/every-picker-advertised-skill-has-both-a-scoped-prompt-and-an-aggregator-registration
#[test]
fn every_picker_advertised_skill_has_a_scoped_prompt_and_an_aggregator_registration() {
    let registry = scrambled_registry();
    let aggregate = LlmAggregate::from_registry(&registry);
    let advertised = registry.picker_advertised_ids();

    let scoped: [(&str, &str, &str); 4] = [
        ("weather", super::weather::WEATHER_SCOPED_SYSTEM_PROMPT, "weather_query"),
        ("bbc", BBC_SCOPED_SYSTEM_PROMPT, "play_audio"),
        ("timer", super::timer::TIMER_SCOPED_SYSTEM_PROMPT, "start_timer"),
        (
            "shopping-list",
            super::shopping_list::SHOPPING_LIST_SCOPED_SYSTEM_PROMPT,
            "add_to_shopping_list",
        ),
    ];
    let assembled_tools = tool_names(aggregate.tools());

    for (id, prompt, own_tool) in scoped {
        assert!(advertised.contains(&id), "{id} is picker-advertised: {advertised:?}");

        // Scoped prompt: non-empty, own guidance, universal preamble, no
        // cross-skill rule.
        assert!(!prompt.trim().is_empty(), "{id} scoped prompt is empty");
        assert!(prompt.contains(own_tool), "{id} scoped prompt lacks its own guidance");
        for line in UNIVERSAL_PREAMBLE_LINES {
            assert!(prompt.contains(line), "{id} scoped prompt lacks preamble line {line:?}");
        }
        for rule in CROSS_SKILL_RULES {
            assert!(!prompt.contains(rule), "{id} scoped prompt carries cross-skill rule {rule:?}");
        }

        // Aggregator registration: fragment in the prompt, tools in the union.
        let skill = registry
            .dispatch_list()
            .iter()
            .find(|s| s.id() == id)
            .unwrap_or_else(|| panic!("{id} registered"));
        let fragment = skill
            .system_prompt_fragment()
            .unwrap_or_else(|| panic!("{id} has a prompt fragment"));
        assert!(!fragment.trim().is_empty());
        assert!(
            aggregate.system_prompt().contains(fragment),
            "{id} fragment missing from the aggregator prompt"
        );
        let subset = tool_names(&skill.tool_subset());
        assert!(!subset.is_empty(), "{id} has no tool subset");
        for name in subset {
            assert!(
                assembled_tools.contains(&name),
                "{id} tool {name} missing from the aggregator union"
            );
        }
    }
}
