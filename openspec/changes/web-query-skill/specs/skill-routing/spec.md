## MODIFIED Requirements

### Requirement: Existing dispatch order, picker set, and aggregator order are preserved

The migration to manifests SHALL be behaviour-preserving for the skills that existed at migration time. The derived dispatch list, picker advertised set, and aggregator order SHALL include all previously-registered skills in their previous relative order. Adding `WebQuerySkill` (id `web-query`: picker-advertised, `aggregator_order: Some(12)`, `claims_via_regex: false`, `before: []`) SHALL only insert `web-query`; it SHALL NOT move any existing skill. The orderings below are those of the registry the snapshot tests build (`build_test_registry` / `build_test_registry_with_lights` in `skills/assembly_snapshot_tests.rs`), which mirrors `server.rs` except that production additionally registers `courtesy` first (regex-claim-only, no picker or aggregator slot):

- **Dispatch order** (no lights configured): `now-playing → playback-control → speaker-zone → bbc → spotify → reclaim-speaker → stop-everything → timer → shopping-list → weather → maths → waste-collection → web-query → help`. When lights are configured, `control_lights` is registered after `waste-collection` and its `before: ["bbc", "spotify"]` places it ahead of `bbc` and `spotify`. `WebQuerySkill` SHALL be registered after `WasteCollectionSkill` and any `ControlLightsSkill`, and before `HelpSkill`, so that the help catalog (assembled from the skills registered before `HelpSkill`) includes the web-query help fragment. `web-query` appears in the dispatch list by registration, but its `claim` SHALL return `None` for every utterance, so it never wins the claim phase.
- **Picker advertised set**: `weather`, `bbc`, `timer`, `shopping-list`, `maths`, `waste-collection`, `web-query`, plus `control_lights` when lights are configured (plus the aggregator fallthrough id). `help` SHALL NOT be picker-advertised.
- **Aggregator order** (no lights configured): `bbc (0) → playback-control (1) → now-playing (2) → shopping-list (3) → timer (4) → stop-everything (5) → weather (6) → spotify (7) → maths (8) → waste-collection (9) → help (11) → web-query (12)`. With lights configured, `control_lights (10)` sits between `waste-collection` and `help`.

`web-query` takes aggregator slot 12, after `help` (11), rather than a slot between `control_lights` and `help`. Slot 12 is the first free slot: placing it before `help` would require renumbering `help`, and the existing lights-on and lights-off snapshot tests change only by appending `web-query`. Prompt-fragment order is not what keeps capability questions with `help`: `"what can you do"` reaches `help` through the picker's negative corpus rows (which route it to the aggregator fallthrough, not to `web-query`) and through the web-query fragment's explicit exclusion of capability and command questions. With `help` before it, the help fragment is still assembled ahead of the web-query fragment.

The aggregator order is pinned by `registry_aggregator_order_matches_pre_change`, which builds a registry from the real skill manifests (no lights) and asserts the resulting aggregator-ordered ids equal `["bbc", "playback-control", "now-playing", "shopping-list", "timer", "stop-everything", "weather", "spotify", "maths", "waste-collection", "help", "web-query"]`, and by `registry_aggregator_order_pins_control_lights_at_position_10` (lights configured), which asserts `["bbc", "playback-control", "now-playing", "shopping-list", "timer", "stop-everything", "weather", "spotify", "maths", "waste-collection", "control_lights", "help", "web-query"]`. The companion `per_skill_tool_ownership_is_exclusive` test (also against the registry-built aggregate) catches accidental tool double-registration; `waste_collection_query` MUST be owned exclusively by `WasteCollectionSkill`, and `web_query` MUST be owned exclusively by `WebQuerySkill`.

The relative order of the pre-existing skills MUST NOT change as a result of adding `WasteCollection` or `WebQuery`.

#### Scenario: Aggregator order is preserved with web-query appended after help

- **WHEN** the orchestrator boots with the manifest-based registry including `WasteCollectionSkill`, `HelpSkill` and `WebQuerySkill`, without lights configured
- **AND** `LlmAggregate::from_registry` assembles the system prompt and tool union
- **THEN** the aggregator-ordered skill ids equal `bbc, playback-control, now-playing, shopping-list, timer, stop-everything, weather, spotify, maths, waste-collection, help, web-query`
- **AND** `registry_aggregator_order_matches_pre_change` passes against the updated expected list
- **AND** `per_skill_tool_ownership_is_exclusive` passes

#### Scenario: Aggregator order with lights keeps control_lights at slot 10 and help at slot 11

- **WHEN** the registry is built with lights configured
- **THEN** the aggregator-ordered skill ids equal `bbc, playback-control, now-playing, shopping-list, timer, stop-everything, weather, spotify, maths, waste-collection, control_lights, help, web-query`
- **AND** `registry_aggregator_order_pins_control_lights_at_position_10` passes against the updated expected list

#### Scenario: Dispatch order is preserved with web-query inserted before help

- **WHEN** the registry derives the claim-phase dispatch list without lights configured
- **THEN** the order is `now-playing, playback-control, speaker-zone, bbc, spotify, reclaim-speaker, stop-everything, timer, shopping-list, weather, maths, waste-collection, web-query, help`
- **AND** `web-query`'s `claim` returns `None` for every utterance
- **AND** the existing claim-precedence scenarios (e.g. `"play it again"` → PlaybackControl, `"play that BBC track"` → BBC, `"play this in the living room"` → speaker-zone) continue to pass byte-for-byte

#### Scenario: Picker set is preserved with web-query added

- **WHEN** the registry derives the picker-advertised set without lights configured
- **THEN** the set is `weather, bbc, timer, shopping-list, maths, waste-collection, web-query` (plus the aggregator fallthrough id)
- **AND** with lights configured the set additionally contains `control_lights`
- **AND** `help` is not in the set
- **AND** the existing picker-routing scenarios continue to pass
