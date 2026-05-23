## MODIFIED Requirements

### Requirement: WasteCollectionSkill claims via regex and is picker-advertised

`WasteCollectionSkill` SHALL be registered with a `SkillManifest` declaring `claims_via_regex: true`, `picker_advertised: true`, and `aggregator_order: Some(<n>)` where `<n>` places it at the tail of the aggregator order (after `maths`). Its `claim` MUST match closed-vocab waste-collection phrasings — including:

- Municipal stream nouns (cardboard / paper / refuse / green-waste / Christmas-tree / leaves and their German equivalents), combined with "when is the next", "is X tomorrow", "what's the next collection", or "how many X this month".
- The Mr. Green brand-name token (`mr green` / `mr. green` / `mister green` case-insensitive; DE: `Mr Green Tag`, `Mr Green Abholung`), combined with the same intent verbs.
- The cross-stream phrasings ("what's the next collection?", "what's the next pickup?", "wann ist die nächste Abfuhr?") with no stream noun.
- The new count-month phrasing ("how many <stream> days/pickups this month?", "wie viele <stream>-Tage diesen Monat?") for any supported stream.

The claim MUST NOT match general questions about dates, weather, or timers. The Mr. Green branch of the regex MUST require the literal brand-name token — a bare "when is the next pickup" without "Mr Green" MUST resolve via the cross-stream `next_any` intent, not as a `mr_green` claim.

The skill's `claim` MUST NOT shadow `TimerSkill`, `PlaybackControlSkill`, `BbcSkill`, or `SpotifySkill` claims. In particular, the regex MUST require an explicit stream token (municipal noun or Mr. Green brand) OR a cross-stream phrasing; a bare "when is the next thing" without any stream noun or cross-stream marker MUST NOT claim.

No new skill is added by this change; the dispatch / picker / aggregator order constants from the prior change are unchanged.

#### Scenario: Cardboard query claims via regex
- **WHEN** the orchestrator receives utterance "when is the next cardboard collection?"
- **THEN** `WasteCollectionSkill.claim` returns `Some(Claim { intent: NextCollection { stream: Karton } })`
- **AND** dispatch proceeds with no LLM call

#### Scenario: Bin-day phrasing claims via regex
- **WHEN** the utterance is "when's the next bin day?"
- **THEN** `WasteCollectionSkill.claim` returns `Some` with stream resolved to `Kehricht`

#### Scenario: Mr. Green next-date phrasing claims via regex
- **WHEN** the utterance is "when is the next Mr Green day?"
- **THEN** `WasteCollectionSkill.claim` returns `Some` with stream resolved to `MrGreen`, intent `NextCollection`

#### Scenario: Mr. Green is-day phrasing claims via regex
- **WHEN** the utterance is "is it Mr Green day on Monday?"
- **THEN** `WasteCollectionSkill.claim` returns `Some` with stream `MrGreen`, intent `IsDay { weekday: Monday }`

#### Scenario: Mr. Green count-month phrasing claims via regex
- **WHEN** the utterance is "how many Mr Green days this month?"
- **THEN** `WasteCollectionSkill.claim` returns `Some` with stream `MrGreen`, intent `CountInMonth`

#### Scenario: Count-month for municipal stream claims via regex
- **WHEN** the utterance is "how many cardboard pickups this month?"
- **THEN** `WasteCollectionSkill.claim` returns `Some` with stream `Karton`, intent `CountInMonth`

#### Scenario: Cross-stream "next pickup" claims as next_any (not mr_green)
- **WHEN** the utterance is "what's the next pickup?" (no brand, no stream noun)
- **THEN** `WasteCollectionSkill.claim` returns `Some` with intent `NextAny` — NOT a `MrGreen` claim

#### Scenario: Unrelated date question does not claim
- **WHEN** the utterance is "what time is it?" or "what's the date?"
- **THEN** `WasteCollectionSkill.claim` returns `None`

#### Scenario: Picker-routed dispatch
- **WHEN** the regex does not claim (e.g. an ASR-degraded turn like "next pickup of the brown stuff")
- **AND** the picker routes the turn to `waste-collection`
- **THEN** `WasteCollectionSkill.dispatch` resolves the stream from the canonical vocabulary and answers, OR returns the freshness/unknown-stream failure

#### Scenario: Aggregator safety-net registration unchanged
- **WHEN** the orchestrator builds the skill registry
- **THEN** `waste-collection` appears in the aggregator tool union (its `tool_subset` includes `waste_collection_query`)
- **AND** the registry-construction invariant (picker-advertised ⇒ aggregator-included) is satisfied
- **AND** no new tool is registered by this change (`waste_collection_query` remains owned exclusively by `WasteCollectionSkill`)
