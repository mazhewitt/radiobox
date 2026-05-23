## ADDED Requirements

### Requirement: WasteCollectionSkill claims via regex and is picker-advertised

`WasteCollectionSkill` SHALL be registered with a `SkillManifest` declaring `claims_via_regex: true`, `picker_advertised: true`, and `aggregator_order: Some(<n>)` where `<n>` places it at the tail of the aggregator order (after `maths`). Its `claim` MUST match closed-vocab waste-collection phrasings (cardboard / paper / refuse / green-waste / Christmas-tree / leaves and their German equivalents, combined with "when is the next", "is X tomorrow", "what's the next collection") and MUST NOT match general questions about dates, weather, or timers.

The skill's `claim` MUST NOT shadow `TimerSkill`, `PlaybackControlSkill`, `BbcSkill`, or `SpotifySkill` claims. In particular, the regex MUST require an explicit stream token (or the "next collection" phrasing with no stream); a bare "when is the next thing" without a stream noun MUST NOT claim.

#### Scenario: Cardboard query claims via regex

- **WHEN** the orchestrator receives utterance "when is the next cardboard collection?"
- **THEN** `WasteCollectionSkill.claim` returns `Some(Claim { intent: NextCollection { stream: Karton } })`
- **AND** dispatch proceeds with no LLM call

#### Scenario: Bin-day phrasing claims via regex

- **WHEN** the utterance is "when's the next bin day?"
- **THEN** `WasteCollectionSkill.claim` returns `Some` with stream resolved to `Kehricht`

#### Scenario: Unrelated date question does not claim

- **WHEN** the utterance is "what time is it?" or "what's the date?"
- **THEN** `WasteCollectionSkill.claim` returns `None`

#### Scenario: Picker-routed dispatch

- **WHEN** the regex does not claim (e.g. an ASR-degraded turn like "next pickup of the brown stuff")
- **AND** the picker routes the turn to `waste-collection`
- **THEN** `WasteCollectionSkill.dispatch` resolves the stream from the canonical vocabulary and answers, OR returns the freshness/unknown-stream failure

#### Scenario: Aggregator safety-net registration

- **WHEN** the orchestrator builds the skill registry
- **THEN** `waste-collection` appears in the aggregator tool union (its `tool_subset` includes `waste_collection_query`)
- **AND** the registry-construction invariant (picker-advertised ⇒ aggregator-included) is satisfied

## MODIFIED Requirements

### Requirement: Existing dispatch order, picker set, and aggregator order are preserved

The migration to manifests SHALL be behaviour-preserving for the skills that existed at migration time. The derived dispatch list, picker advertised set, and aggregator order SHALL include all previously-registered skills in their previous relative order, with `waste-collection` appended at the tail of each ordering:

- **Dispatch order**: `NowPlaying → PlaybackControl → Bbc → Spotify → StopEverything → Timer → ShoppingList → Weather → Maths → WasteCollection`.
- **Picker advertised set**: `weather`, `bbc`, `timer`, `shopping-list`, `maths`, `waste-collection` (plus the aggregator fallthrough id).
- **Aggregator order**: `Bbc → PlaybackControl → NowPlaying → ShoppingList → Timer → StopEverything → Weather → Spotify → Maths → WasteCollection`.

The aggregator order is pinned by `registry_aggregator_order_matches_pre_change` (in `skills/assembly_snapshot_tests.rs`), which builds a registry from the real skill manifests and asserts the resulting aggregator-ordered ids equal `["bbc", "playback-control", "now-playing", "shopping-list", "timer", "stop-everything", "weather", "spotify", "maths", "waste-collection"]`. The companion `per_skill_tool_ownership_is_exclusive` test (also against the registry-built aggregate) catches accidental tool double-registration; `waste_collection_query` MUST be owned exclusively by `WasteCollectionSkill`.

The relative order of the pre-existing skills MUST NOT change as a result of adding `WasteCollection`.

#### Scenario: Aggregator order is preserved with waste-collection appended

- **WHEN** the orchestrator boots with the manifest-based registry including `WasteCollectionSkill`
- **AND** `LlmAggregate::from_registry` assembles the system prompt and tool union
- **THEN** the aggregator-ordered skill ids equal `bbc, playback-control, now-playing, shopping-list, timer, stop-everything, weather, spotify, maths, waste-collection`
- **AND** `registry_aggregator_order_matches_pre_change` passes against the updated expected list
- **AND** `per_skill_tool_ownership_is_exclusive` passes

#### Scenario: Dispatch order is preserved with waste-collection appended

- **WHEN** the registry derives the claim-phase dispatch list
- **THEN** the order is `now-playing, playback-control, bbc, spotify, stop-everything, timer, shopping-list, weather, maths, waste-collection`
- **AND** the existing claim-precedence scenarios (e.g. `"play it again"` → PlaybackControl, `"play that BBC track"` → BBC) continue to pass byte-for-byte

#### Scenario: Picker set is preserved with waste-collection appended

- **WHEN** the registry derives the picker-advertised set
- **THEN** the set is `weather, bbc, timer, shopping-list, maths, waste-collection` (plus the aggregator fallthrough id)
- **AND** the existing picker-routing scenarios continue to pass
