## Why

A new skill must be added in three places today (`server.rs:250-293` main list, `server.rs:323-331` picker set, `skills/mod.rs:78-92` aggregator). Forgetting any one silently breaks routing — miss the picker list and the skill never gets picker-routed; miss the aggregator and ASR-degraded / picker-failure paths can't reach the skill's tools. Ordering rules and a skill's three properties (claim-routable, picker-advertised, aggregator-advertised) are emergent from *where* it's registered, not declared. With a wave of new skills incoming, the triple-registration footgun needs to go.

## What Changes

- Introduce a per-skill `SkillManifest` declared by each `Skill` impl: `picker_advertised: bool`, `aggregator_advertised: bool`, optional ordering constraint (`Before(skill_id)` / `First`).
- Single registration site that consumes manifests and constructs the main `skill_list`, the picker's advertised set, and the aggregator's tool union from one source of truth.
- Make the **aggregator-safety-net invariant structurally enforced**: a manifest with `picker_advertised: true` and `aggregator_advertised: false` SHALL fail at construction time. The existing rule "never remove a picker-routed tool from the aggregator" stops being a convention.
- Preserve all existing routing behaviour: registration order, claim precedence (`PlaybackControl` → `Bbc` → `Spotify`), the Spotify-NOT-in-picker / IS-in-aggregator split, and the aggregator's prompt-section order (used by the existing `assembled_prompt_matches_pre_s25_baseline` snapshot test).
- Tests at the manifest layer that would catch each of the three "forgot to register" footguns.

## Capabilities

### New Capabilities

(none — this is a refactor of how an existing capability is wired)

### Modified Capabilities

- `skill-routing`: adds a requirement that each skill declares its routing properties via a manifest, and that the manifest layer structurally enforces the aggregator-safety-net invariant. Existing scenarios (Spotify regex-exhaustive + aggregator-included; `PlaybackControl` precedence) survive unchanged and become *consequences* of the manifest values rather than facts about three registration sites.

## Impact

- Affected code: `crates/radiobox-orchestrator/src/skills/mod.rs` (manifest type, single registration call), `crates/radiobox-orchestrator/src/server.rs:248-340` (collapse the three registration blocks into one), each per-skill module (`skills/{bbc,timer,weather,shopping_list,now_playing,playback_control,spotify,stop_everything,maths}.rs` — each adds a `manifest()` method or const).
- No wire changes — orchestrator HTTP surface, MCP, picker prompt, aggregator prompt all stay byte-identical (the existing snapshot test enforces this).
- No deployment / config changes.
- Not phase-gated; this is solo-developer code-health work and the user is about to add new skills, so the payback is immediate.
