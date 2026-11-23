## Purpose

Skill routing distributes voice intents to the correct tool via regex claims, preventing overlap and ensuring the picker surfaces only user-known commands while fallback pathways capture new tool actions.

## Requirements

### Requirement: Spotify claims regex-exhaustively and is NOT in the picker-advertised set

The `SpotifySkill` SHALL implement `claim` as a case-insensitive, word-bounded regex match on `\b(spotify|album|track|artist|playlist|podcast)\b` over the utterance text. The skill SHALL NOT appear in the picker prompt's option set. This pairing is deliberate: the regex is exhaustive over the set of utterances the skill is intended to handle, so the picker has no remaining work to do for this skill, and including it in the picker would risk routing generic music utterances ("play some music") to Spotify against the documented routing rule (`project_spotify_disambiguation`).

Utterances outside the keyword set no longer fall through to the picker unconditionally: a bare play command with a named subject is first offered to the catalog index probe (see "Bare play utterances route by catalog index probe, not by the picker"). That happens in the claim/probe phase and does not change the picker's advertised option set — Spotify remains invisible to the picker, and generic music requests still fall through to it.

The music-account nouns (`album`, `track`, `artist`, `playlist`, and `podcast` per `add-spotify-podcasts` D2) are added to the keyword set because the household's BBC voice surface does not use them — they're music-account concepts. This lets the user say "play that album" without the literal word "spotify". The trade-off: if BBC introduces a programme whose name contains one of these words, it would be mis-claimed. Revisit if the activations buffer shows real mis-routes.

BBC takes precedence over the Spotify keyword claim: the `BbcSkill` is registered before `SpotifySkill` in the router and claims when its station-phrasing regex matches OR when the utterance contains `\bbbc\b`. So "play that BBC track about climate" routes to BBC (the `bbc` keyword wins over `track`), while "play that track" — no `bbc` mention — routes to Spotify.

The Spotify skill ships its own scoped `dispatch` (with tool `play_spotify` only) for the primary regex-claimed path. The aggregator's tool union also includes `play_spotify` (via `SpotifySkill::tool_subset` + `system_prompt_fragment`), so audio-only / ASR-degraded turns that fall through to the aggregator can still dispatch Spotify. This honours the "picker as overlay, not replacement" rule: removing a tool from the aggregator breaks the ASR-degraded path even when the regex-claim primary path is healthy.

#### Scenario: Utterance containing "spotify" claim-routes to SpotifySkill

- **WHEN** the user utters "play the Beatles on Spotify"
- **THEN** `SpotifySkill::claim` returns a non-empty claim
- **AND** `route_path` is recorded as `claimed`
- **AND** no skill-picker LLM call is issued
- **AND** the activations record has `skill = spotify`

#### Scenario: Utterance containing a music-account noun claim-routes to SpotifySkill

- **WHEN** the user utters "play me a Charli XCX track" (or any utterance containing `album`, `track`, `artist`, `playlist`, or `podcast` as a whole word)
- **THEN** `SpotifySkill::claim` returns a non-empty claim
- **AND** the activations record has `skill = spotify`

#### Scenario: BBC keyword beats Spotify music-account noun

- **WHEN** the user utters "play that BBC track about climate" (contains both `bbc` and `track`)
- **THEN** `BbcSkill::claim` returns a non-empty claim
- **AND** `SpotifySkill::claim` is never asked (router registration order wins)
- **AND** the activations record has `skill = bbc`

#### Scenario: Utterance not containing the keyword set does not reach SpotifySkill

- **WHEN** the user utters "play some music"
- **THEN** `SpotifySkill::claim` returns no claim
- **AND** routing falls through to the picker (or aggregator)
- **AND** `play_spotify` is NOT invoked

#### Scenario: Picker prompt does not advertise SpotifySkill

- **WHEN** the orchestrator boots with the picker enabled and the picker prompt is rendered
- **THEN** the rendered option set does NOT include the Spotify skill's identifier
- **AND** the picker has no way to route an utterance to Spotify

#### Scenario: Aggregator tool union includes play_spotify

- **WHEN** the aggregator skill's tool list is assembled at boot
- **THEN** it contains `play_spotify`
- **AND** an audio-only / ASR-degraded utterance routed through the aggregator can dispatch `play_spotify` directly
- **AND** the regex-claimed primary path is unchanged — Spotify-claim turns never reach the aggregator

### Requirement: PlaybackControlSkill claims new playback verbs via regex

The orchestrator's `PlaybackControlSkill` SHALL claim the following utterance patterns via regex fast-path (no LLM call, no picker), mapping each to the corresponding `PlaybackAction`:

| Pattern (after `normalise_utterance`) | PlaybackAction |
|---------------------------------------|----------------|
| `previous` \| `previous track` \| `go back` | `Previous` |
| `restart` \| `restart the track` \| `restart the episode` \| `restart the programme` \| `rewind to the beginning` \| `rewind to the start` \| `start over` \| `play it again` \| `play again` | `Restart` |
| `back to live` \| `go live` \| `return to live` \| `catch up` \| `catch up to live` | `BackToLive` |
| `louder` \| `turn it up` \| `turn that up` \| `volume up` | `VolumeUp` |
| `quieter` \| `turn it down` \| `turn that down` \| `volume down` | `VolumeDown` |
| `next` \| `skip` | `Next` |
| `rewind <dur>` \| `go back <dur>` \| `skip back <dur>` | `SeekRelative { delta_s = -parse_duration(dur) }` |
| `forward <dur>` \| `fast forward <dur>` \| `skip ahead <dur>` \| `skip forward <dur>` | `SeekRelative { delta_s = +parse_duration(dur) }` |

`<dur>` is a duration phrase parseable by the shared `parse_duration` helper (originally from `skills/timer.rs`, promoted to a shared module by this change) — covering "10 seconds", "5 minutes", "an hour", "half an hour", "twenty-five minutes", number words 0–99, and unit aliases (sec/secs/min/mins/hr/hrs).

The regex SHALL be anchored (`^...$`) against the normalised utterance, mirroring the existing patterns. A claim by this skill SHALL bypass the picker and the LLM aggregator.

The `BackToLive` patterns SHALL NOT include the bare word `live` alone — this avoids collisions with potential future "play live <station>" utterance shapes and with conversational uses of the word. Patterns require at least two words to claim.

Bare verbs (`rewind`, `forward`, `fast forward`, `skip back`, `skip forward`, `skip ahead`, `go back`) WITHOUT a duration phrase SHALL NOT claim under the `SeekRelative` patterns. (Note: `go back` and `previous` already claim under the `Previous` pattern when bare — that takes precedence here. Other bare seek verbs fall through to the LLM aggregator, which is expected to either supply a sensible delta or return `seek_relative { delta_s: 0 }`, triggering the orchestrator's `missing_amount` graceful refusal per the `playback` capability.)

If the regex captures a duration phrase but `parse_duration` returns `None` (unparseable, e.g. "rewind a bit"), the skill SHALL NOT claim — the utterance falls through to the LLM aggregator.

#### Scenario: "previous" claims to PlaybackControlSkill with PlaybackAction::Previous

- **WHEN** the orchestrator receives an utterance `"previous"` (or `"previous track"` or `"go back"`)
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::Previous`
- **AND** the picker is not invoked
- **AND** the LLM aggregator is not invoked

#### Scenario: "restart the track" claims to PlaybackControlSkill with PlaybackAction::Restart

- **WHEN** the orchestrator receives an utterance `"restart the track"` (or any of the listed restart variants)
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::Restart`
- **AND** the picker is not invoked

#### Scenario: "play again" routes to restart, not to a content-provider replay

- **WHEN** the orchestrator receives an utterance `"play again"` (or `"play it again"`)
- **THEN** the utterance is claimed by `PlaybackControlSkill` as `PlaybackAction::Restart` — NOT by `BbcSkill` or `SpotifySkill` as a new playback request
- **AND** the response routes through the restart dispatch path for the current provider

#### Scenario: "back to live" claims to PlaybackControlSkill with PlaybackAction::BackToLive

- **WHEN** the orchestrator receives an utterance `"back to live"` (or `"go live"`, `"return to live"`, `"catch up"`, `"catch up to live"`)
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::BackToLive`
- **AND** the picker is not invoked
- **AND** the LLM aggregator is not invoked
- **AND** the response routes through the back-to-live dispatch path for the current provider (per the `playback` capability's "BBC live back-to-live routing" requirement)

#### Scenario: Bare "live" does NOT claim to PlaybackControlSkill

- **WHEN** the orchestrator receives the single-word utterance `"live"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `None` (no claim)
- **AND** routing falls through to subsequent skills / the picker / the aggregator

#### Scenario: "rewind 5 minutes" claims to PlaybackControlSkill with SeekRelative -300

- **WHEN** the orchestrator receives an utterance `"rewind 5 minutes"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::SeekRelative { delta_s: -300 }`
- **AND** the picker is not invoked
- **AND** the LLM aggregator is not invoked

#### Scenario: "go back 30 seconds" claims to PlaybackControlSkill with SeekRelative -30

- **WHEN** the orchestrator receives an utterance `"go back 30 seconds"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::SeekRelative { delta_s: -30 }`

#### Scenario: "skip forward 1 minute" claims to PlaybackControlSkill with SeekRelative +60

- **WHEN** the orchestrator receives an utterance `"skip forward 1 minute"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::SeekRelative { delta_s: 60 }`

#### Scenario: "rewind an hour" claims with the shared parse_duration

- **WHEN** the orchestrator receives an utterance `"rewind an hour"`
- **THEN** `parse_duration("an hour")` returns `Some(3600)`
- **AND** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::SeekRelative { delta_s: -3600 }`

#### Scenario: "fast forward twenty-five minutes" claims with a number word

- **WHEN** the orchestrator receives an utterance `"fast forward twenty-five minutes"`
- **THEN** `parse_duration("twenty-five minutes")` returns `Some(1500)`
- **AND** the resolved action is `PlaybackAction::SeekRelative { delta_s: 1500 }`

#### Scenario: Bare "rewind" does NOT claim, falls through to aggregator

- **WHEN** the orchestrator receives the single-word utterance `"rewind"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `None` for the SeekRelative patterns (the existing `Restart` pattern's `^rewind to the beginning$` is also a non-match)
- **AND** routing falls through to the LLM aggregator
- **AND** the aggregator's `playback_control` call with `seek_relative { delta_s: 0 }` (or missing `delta_s`) triggers the orchestrator's `missing_amount` graceful refusal

#### Scenario: "rewind a bit" does NOT claim (unparseable duration)

- **WHEN** the orchestrator receives an utterance `"rewind a bit"`
- **THEN** the regex captures `"a bit"` as `<dur>` but `parse_duration("a bit")` returns `None`
- **AND** `PlaybackControlSkill::try_dispatch` returns `None`
- **AND** routing falls through to the LLM aggregator

### Requirement: PlaybackControlSkill claim takes precedence over BBC/Spotify keyword claims

Where a `PlaybackControlSkill` regex matches, the orchestrator SHALL NOT also try `SpotifySkill` (keyword regex `\b(spotify|album|track|artist|playlist)\b`) or `BbcSkill` (keyword `\bbbc\b`) for the same utterance. This is enforced by skill iteration order: the orchestrator's skill registration SHALL place `PlaybackControlSkill` ahead of `BbcSkill` and `SpotifySkill` in the dispatch list.

The collision is not theoretical: `SpotifySkill`'s keyword set includes `track`, `album`, `artist`, and `playlist`. Without precedence, utterances like `"restart the track"`, `"previous track"`, and `"restart the album"` (if family ever says it) would be stolen by `SpotifySkill` and routed to a music search instead of a playback control.

This precedence SHALL be covered by at least one router-level integration test that constructs a `SkillRouter` in production order and routes a colliding utterance through it; per-skill `claim()` tests in isolation are insufficient because they do not exercise iteration order.

#### Scenario: "play it again" does not trigger a new Spotify search

- **WHEN** `current_provider == Spotify` and a track is playing
- **AND** the orchestrator receives `"play it again"`
- **THEN** `PlaybackControlSkill` claims first with `PlaybackAction::Restart`
- **AND** `SpotifySkill::try_dispatch` is not invoked
- **AND** the Spotify Web API is called with `PUT /v1/me/player/seek?position_ms=0` (not `GET /v1/search`)

### Requirement: PlaybackControlSkill volume claim tolerates natural-language phrasings

In addition to the base volume patterns (`louder` / `turn it up` / `turn that up` / `volume up` → `VolumeUp`; `quieter` / `turn it down` / `turn that down` / `volume down` → `VolumeDown`), `PlaybackControlSkill` SHALL claim the common natural-language volume phrasings that users actually say, so a degraded turn reaches the regex fast-path instead of falling through to the LLM aggregator.

The extended forms SHALL include at least: `quiet` / `quieten`, `turn it down a bit` / `turn it up a bit`, `down a bit` / `up a bit`, `a bit louder` / `a bit quieter`, `lower` / `lower the volume`, `raise` / `raise the volume`. Every extended pattern SHALL remain **fully anchored to the whole normalised utterance** (`^...$`), preserving the invariant that the early playback claim slot cannot steal partial-match utterances from `BbcSkill`, `SpotifySkill`, or other skills. A claim under these patterns SHALL bypass the picker and the LLM aggregator, identical to the base patterns.

#### Scenario: "turn it down a bit" claims VolumeDown

- **WHEN** the orchestrator receives the utterance `"turn it down a bit"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::VolumeDown`
- **AND** the picker and the LLM aggregator are not invoked

#### Scenario: "a bit louder" claims VolumeUp

- **WHEN** the orchestrator receives the utterance `"a bit louder"`
- **THEN** the resolved action is `PlaybackAction::VolumeUp`

#### Scenario: "quieten" claims VolumeDown

- **WHEN** the orchestrator receives the utterance `"quieten"` (or `"quiet"`)
- **THEN** the resolved action is `PlaybackAction::VolumeDown`

#### Scenario: Extended volume patterns do not steal non-volume utterances

- **WHEN** the orchestrator receives `"play radio 4"`, `"set a five minute timer"`, or `"stop everything"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `None` for the volume patterns
- **AND** routing proceeds to the appropriate skill / picker / aggregator unchanged

### Requirement: Unrecoverable ASR mis-transcriptions fall through, not crash

When a stripped utterance matches no playback regex and is not a recoverable near-miss of a known volume verb, it SHALL fall through to the aggregator as today. The orchestrator MUST NOT attempt to force an arbitrary mis-transcription (e.g. `"quanta"`) into a volume command via an unsafe heuristic. Any optional fuzzy near-miss snap SHALL apply only when the entire normalised utterance is a single token within a tightly bounded edit distance of a known volume verb.

#### Scenario: Unrecoverable token falls through cleanly

- **WHEN** the orchestrator receives a single-token utterance that is not within the bounded edit distance of any volume verb (e.g. `"quanta"`)
- **THEN** `PlaybackControlSkill` does NOT claim it as a volume command
- **AND** the utterance falls through to the aggregator without error in the claim path

#### Scenario: Bounded near-miss snap is conservative

- **WHEN** a fuzzy near-miss snap is enabled and the normalised utterance is a single token within the bounded edit distance of a volume verb
- **THEN** it MAY claim the corresponding `VolumeUp` / `VolumeDown` action
- **AND** a multi-token utterance is never snapped by this rule

### Requirement: normalise_utterance strips a leading wake-word j-word filler

`normalise_utterance` (the per-skill input normaliser used by `PlaybackControlSkill::match_regex` and other regex-claim skills in `crates/radiobox-orchestrator/src/skills/`) SHALL strip a single leading wake-word "j-word" token if present, in addition to its existing leading-filler set (`please|okay|ok|yeah|yes|um|uh|er|hey`). The j-word set SHALL be the same family the wake-phrase strip recognises in `wake_phrase.rs` — at minimum `jarvis`, plus the common Whisper mishearings `java`, `javid`, `jevis`, `jeremy`, `jericho`, `jarbis`.

This makes the regex-claim contract for `PlaybackControlSkill` (and any future regex-claim skill that calls `normalise_utterance`) identical between the two transcript-arrival paths:

- The production wakeword path (`source == "wakeword"`) where `wake_phrase::strip` already removes the wake phrase before dispatch.
- The `/say` and corpus-replay paths (`source != "wakeword"`) where `wake_phrase::strip` is bypassed and the wake-word token survives into the per-skill normaliser.

The leading-jword stripping SHALL apply only at the start of the utterance — a mid-utterance j-word (for example, `"play java tutorial"`) MUST NOT be stripped, so a regex-claim cannot accidentally swallow content. The behaviour SHALL mirror the wake-phrase strip's anchored fallback branch (`^\s*-?\s*j\w+[,.!?\s\-]+`).

#### Scenario: "Jarvis, stop." regex-claims to PlaybackControlSkill::Stop via /say

- **WHEN** the orchestrator receives an utterance `"Jarvis, stop."` via a path that bypasses the wake-phrase strip (e.g., `POST /say` with `source != "wakeword"`, or the corpus-replay test harness)
- **THEN** `normalise_utterance` produces `"stop"` (lowercase, leading jword stripped, trailing punctuation stripped)
- **AND** `PlaybackControlSkill::match_regex` matches the `^(?:stop|bye)$` pattern
- **AND** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::Stop`
- **AND** the LLM aggregator is not invoked
- **AND** the activations record has `intent.via = "regex"` and `intent.skill = "playback-control"`

#### Scenario: "Jarvis stop" (no comma) also regex-claims

- **WHEN** the orchestrator receives an utterance `"Jarvis stop"` via a non-wakeword source
- **THEN** `normalise_utterance` produces `"stop"`
- **AND** `PlaybackControlSkill::match_regex` returns the `Stop` action

#### Scenario: Whisper j-word mishearing also strips

- **WHEN** the orchestrator receives any of the utterances `"java pause"`, `"jevis louder"`, `"jericho next"` via a non-wakeword source
- **THEN** `normalise_utterance` produces `"pause"`, `"louder"`, `"next"` respectively
- **AND** `PlaybackControlSkill::match_regex` resolves each to the corresponding `PlaybackAction`

#### Scenario: Mid-utterance j-word is NOT stripped

- **WHEN** the orchestrator receives an utterance `"play java tutorial"` (no wake-word prefix; "java" is real content)
- **THEN** `normalise_utterance` returns `"play java tutorial"` unchanged (with respect to the j-word — lowercasing still applies)
- **AND** `PlaybackControlSkill::match_regex` returns no match (the anchored patterns do not match "play java tutorial")
- **AND** routing falls through to the picker / aggregator with the j-word intact

#### Scenario: Wakeword path is unchanged by this normalisation

- **WHEN** the orchestrator receives an utterance `"hey jarvis, stop"` via `source = "wakeword"`
- **AND** `wake_phrase::strip` has already removed the wake phrase, leaving `"stop"`
- **THEN** `normalise_utterance` returns `"stop"` (the additional leading-jword branch is a no-op here)
- **AND** `PlaybackControlSkill` claims as before

### Requirement: PlaybackControlSkill BackToLive claim takes precedence over BBC/Spotify keyword claims

Where a `PlaybackControlSkill` `BackToLive` regex matches, the orchestrator SHALL NOT also try `SpotifySkill` or `BbcSkill` for the same utterance. This is enforced by the existing skill iteration order, which places `PlaybackControlSkill` ahead of `BbcSkill` and `SpotifySkill` in the dispatch list.

The collision case for BackToLive is subtle: `BbcSkill::claim` matches utterances containing `\bbbc\b` — but no `BackToLive` pattern listed in the modified requirement above contains "bbc", so no current collision exists. This precedence requirement is documented to prevent future regression if `BackToLive` patterns expand or `BbcSkill`'s keyword set changes.

#### Scenario: "back to live" does not trigger a BBC live-station claim

- **WHEN** `current_provider == Bbc` and Radio 4 is playing
- **AND** the orchestrator receives `"back to live"`
- **THEN** `PlaybackControlSkill` claims first with `PlaybackAction::BackToLive`
- **AND** `BbcSkill::try_dispatch` is not invoked
- **AND** the orchestrator dispatches through the back-to-live path, not a fresh live-radio play

### Requirement: MathsSkill is picker-advertised with `claim=None`

The `MathsSkill` SHALL be advertised in the picker's option set (alongside `weather`, `bbc`, `playback-control`, `timer`, etc. — the existing advertised set). The skill's `claim` method SHALL return `None` for every utterance — there SHALL NOT be a closed-vocab regex fast path for maths. Routing for maths utterances SHALL therefore always traverse the picker phase rather than the Phase-1 claim loop.

The picker's prompt description for `maths` SHALL be `"quick arithmetic and unit conversions (calculate, convert)"` (or close equivalent). The picker corpus (`picker_aug.csv` or the equivalent loaded labelled corpus used by the TF-IDF / KNN classifier) SHALL include between 12 and 20 maths-labelled phrasings sourced from actual family vocabulary per [`feedback_picker_corpus_actual_family_phrasings`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_corpus_actual_family_phrasings.md). Synthetic synonyms beyond what the family has actually said SHALL NOT be added.

The picker-routed dispatch path for `maths` SHALL issue a scoped LLM call (or skip the LLM via the deterministic parser — see `maths-and-conversions` capability spec) using **only** `[calculate_schema(), convert_schema()]`. The aggregator's union of tools SHALL NOT leak into the scoped path.

#### Scenario: Picker advertises maths

- **WHEN** the orchestrator boots with `RADIOBOX_SKILL_PICKER=1` and the picker prompt is rendered
- **THEN** the rendered option set includes `maths` with its description
- **AND** the picker can route an utterance to `maths`

#### Scenario: MathsSkill never claims at the regex layer

- **WHEN** any utterance is presented to `MathsSkill::claim`
- **THEN** the claim returns `None`
- **AND** `route_path` for a maths-routed turn is recorded as `picker_routed`, never `claimed`

#### Scenario: Maths scoped dispatch carries only maths tools

- **WHEN** the picker selects `maths` and the router invokes `MathsSkill::dispatch`
- **AND** dispatch issues the Gemma fallback `ollama::chat` call
- **THEN** the request's `tools` array contains exactly `calculate` and `convert`
- **AND** no other tool name (e.g. `weather_query`, `play_live_radio`, `start_timer`) appears in the serialised tool list

### Requirement: BBC / Timer / Playback regex claims take precedence over picker maths routing

The `BbcSkill`, `TimerSkill`, `PlaybackControlSkill`, `StopEverythingSkill`, and `SpotifySkill` regex-claim paths SHALL run before the picker phase per the existing router ordering. An utterance that matches one of those regex claims SHALL NOT reach the picker, even if it superficially looks maths-like (e.g. `"set a timer for five minutes"` contains a number but is a timer claim).

This is already the router's contract; the requirement is restated here to make the maths-vs-timer disambiguation explicit and testable.

#### Scenario: Timer phrasing with a duration never routes to maths

- **WHEN** the user says `"set a timer for five minutes"`
- **THEN** `TimerSkill::claim` returns a non-empty claim
- **AND** the picker is never invoked
- **AND** `route_path` is `claimed`
- **AND** the activation record's `intent.skill` is `"timer"`

#### Scenario: Bare "stop" never routes to maths

- **WHEN** the user says `"stop"` while audio is playing
- **THEN** `PlaybackControlSkill::claim` returns a non-empty claim
- **AND** the picker is never invoked
- **AND** `intent.skill` is `"playback-control"`

### Requirement: Each skill declares its routing properties via a SkillManifest

Every `Skill` impl in the orchestrator SHALL provide a `manifest()` method returning a `&'static SkillManifest` that declares:

- `claims_via_regex: bool` — whether the skill's `claim` is a cheap regex/keyword probe that can return `Some` before any LLM call.
- `picker_advertised: bool` — whether the skill's id is offered to the picker LLM as a routable option.
- `aggregator_order: Option<u32>` — `Some(n)` to include the skill's `system_prompt_fragment` and `tool_subset` in the aggregator's union at position `n`; `None` to exclude.
- `before: &'static [&'static str]` — skill ids this skill MUST be registered before, used to derive claim-phase iteration order.

The orchestrator SHALL construct exactly one `SkillRegistry` at boot from the list of registered skills. The registry SHALL derive the three operational views (claim-phase dispatch list, picker advertised set, aggregator skill set) from the manifests — they are not declared separately.

#### Scenario: A skill's manifest determines all three of its routing properties

- **WHEN** a skill `FooSkill` is registered with `manifest = { claims_via_regex: false, picker_advertised: true, aggregator_order: Some(50), before: &[] }`
- **THEN** `FooSkill` appears in the claim-phase dispatch list at the position derived from `before` and registration order; `claims_via_regex` is declarative only (the registry and router do not branch on it), so `FooSkill`'s `claim` is still called during the claim phase and a `claims_via_regex: false` skill stays out of that phase by returning `None` from `claim`
- **AND** `FooSkill`'s id appears in the picker's option set
- **AND** `FooSkill`'s `system_prompt_fragment` and `tool_subset` appear in the aggregator at position 50

#### Scenario: A skill's `before` declarations determine claim precedence

- **WHEN** `PlaybackControlSkill` is registered with `before: &["bbc", "spotify"]`
- **AND** the registry produces the dispatch list via topological sort with registration-order tiebreaking
- **THEN** `PlaybackControlSkill` appears in the dispatch list before both `BbcSkill` and `SpotifySkill`
- **AND** the existing claim-precedence scenarios (`"play it again"` routes to PlaybackControl, not Spotify; `"play that BBC track"` routes to BBC, not Spotify) continue to pass byte-for-byte

#### Scenario: An unknown `before` reference fails at registry construction

- **WHEN** a skill is registered with `before: &["does-not-exist"]`
- **AND** the registry is built
- **THEN** construction panics with a message naming the unknown id

### Requirement: The aggregator-safety-net invariant is enforced at registry construction

The orchestrator SHALL refuse to start if any registered skill has `picker_advertised: true` and `aggregator_order: None`. This makes the safety-net rule from the existing Spotify scenario ("Aggregator tool union includes play_spotify" — applied generally) structural rather than conventional.

The rationale, repeated here so it survives changes to the implementation: the picker is an overlay on the aggregator. ASR-degraded turns, picker-invalid-response turns, and the `gemma_text` test-fallback path all fall through to the aggregator. If a skill is picker-advertised but missing from the aggregator, those fall-through paths cannot reach its tools — a silent routing failure rather than a loud one.

#### Scenario: A picker-advertised skill missing from the aggregator panics at boot

- **WHEN** `WeatherSkill` is registered with `manifest = { picker_advertised: true, aggregator_order: None, ... }`
- **AND** the orchestrator attempts to build the `SkillRegistry`
- **THEN** construction panics with a message naming `weather` and the invariant
- **AND** the orchestrator process does not begin serving HTTP

#### Scenario: A picker-advertised skill with an aggregator slot validates cleanly

- **WHEN** every picker-advertised skill in the registered list has `aggregator_order: Some(_)`
- **THEN** registry construction succeeds
- **AND** the orchestrator begins serving HTTP

### Requirement: Skill registration happens in exactly one site

The orchestrator SHALL register all skills via a single call (`SkillRegistry::builder()...build()`) in `crates/radiobox-orchestrator/src/server.rs`. The previous three sites (the main `skill_list`, the picker `scoped_skills` set, and `build_llm_aggregate()`) SHALL be removed; their behaviour SHALL be derived from the registry.

This requirement is testable as a structural invariant: a grep for `Box::new(WeatherSkill::new())` (or any other skill constructor) across the orchestrator crate SHALL return at most one match outside of tests.

#### Scenario: Adding a new skill requires editing exactly one file in production code

- **WHEN** a developer adds a new `FooSkill` to the orchestrator
- **AND** the skill is intended to be picker-advertised and aggregator-included
- **THEN** the developer creates `crates/radiobox-orchestrator/src/skills/foo.rs` with the skill impl and its `manifest()`
- **AND** the developer adds one line `.skill(Box::new(FooSkill::new()))` to the registry builder in `server.rs`
- **AND** no edit to a picker list or an aggregator list is required — the registry derives both from the manifest

#### Scenario: Each existing skill constructor is referenced once outside tests

- **WHEN** the orchestrator source under `crates/radiobox-orchestrator/src/` is searched for skill-constructor calls (outside `#[cfg(test)]` modules and the `tests/` directory)
- **THEN** `NowPlayingSkill::new`, `PlaybackControlSkill::new`, `BbcSkill::new`, `SpotifySkill::new`, `StopEverythingSkill::new`, `TimerSkill::new`, `ShoppingListSkill::new`, `WeatherSkill::new`, and `MathsSkill::new` each appear exactly once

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

### Requirement: ControlLightsSkill claims via regex on `lights|lamp` + on/off + known zone

The `ControlLightsSkill` SHALL implement `claim` as a case-insensitive, word-bounded regex match requiring all three of:

1. The token `lights` (or `light`, or `lamp`) appears in the utterance.
2. The token `on` or `off` appears in the utterance.
3. A configured zone name or alias appears in the utterance.

If any of the three is absent, the skill SHALL NOT claim the utterance. Synonyms for state (`bright`, `dim`, brightness percentages, scene names) SHALL NOT trigger a claim — only literal `on` / `off`.

The skill SHALL be registered with `claims_via_regex: true` in the skill registry.

#### Scenario: Canonical on phrasing claims
- **WHEN** the user says "turn the kitchen lights on"
- **THEN** `ControlLightsSkill::claim` returns a populated `Claim` resolving to the kitchen zone with state `on`

#### Scenario: Canonical off phrasing claims
- **WHEN** the user says "balcony lights off"
- **THEN** `ControlLightsSkill::claim` returns a populated `Claim` resolving to the balcony zone with state `off`

#### Scenario: Missing zone does not claim
- **WHEN** the user says "turn off the lights" with no zone named
- **THEN** `ControlLightsSkill::claim` returns `None` and routing falls through to the aggregator

#### Scenario: Missing state does not claim
- **WHEN** the user says "kitchen lights"
- **THEN** `ControlLightsSkill::claim` returns `None`

#### Scenario: Brightness phrasing does not claim
- **WHEN** the user says "kitchen lights to fifty percent"
- **THEN** `ControlLightsSkill::claim` returns `None`

### Requirement: ControlLightsSkill is also picker-advertised and exposed as an aggregator tool

The `ControlLightsSkill` SHALL be present in the picker prompt's option set AND SHALL be registered as a tool in the aggregator. This ensures degraded-ASR turns that the regex misses still route correctly via the picker, and that the aggregator does not hallucinate a different tool (BBC, Spotify) for clearly-lights utterances. This mirrors the routing pattern established for Spotify (regex claim + aggregator tool).

#### Scenario: Skill is in the picker option set
- **WHEN** the picker prompt is constructed
- **THEN** the option set contains `control_lights` with a description naming on/off zone control

#### Scenario: Skill is in the aggregator tool set
- **WHEN** the aggregator tool list is constructed for a request that bypasses regex claims
- **THEN** the tool list contains `control_lights_zone_set` with parameters `zone` (string, required), `state` (`"on"` | `"off"`), `description` (string: a colour, white tone or scene, given instead of `state`) and `heard_text` (string, required)

### Requirement: ControlLightsSkill claim takes precedence over BBC and Spotify keyword claims

The `ControlLightsSkill` SHALL be registered earlier in the skill router than `BbcSkill` and `SpotifySkill`. This ensures that utterances combining a zone name with a music-related noun do not get mis-routed (e.g. a hypothetical "play the kitchen lights playlist" is not what the user said when they said "kitchen lights on", but defensive precedence keeps the lighting skill unambiguous).

#### Scenario: Lights utterance is not stolen by Spotify keyword claim
- **WHEN** the user says "kitchen lights on" and `Spotify` is registered with its keyword claim
- **THEN** the router invokes `ControlLightsSkill::claim` before `SpotifySkill::claim` and the lights skill wins

### Requirement: Help tool joins the aggregator union without stealing action turns

The help skill SHALL contribute its `system_prompt_fragment()` and the `help` tool to the LLM aggregator union (`LlmAggregate::from_registry`) like any other registered skill. It SHALL NOT register a regex claim and SHALL NOT appear in the picker's advertised option set — help questions reach it only through the aggregator. Adding the help fragment SHALL NOT change the routing of any existing claimed, picked, or aggregated intent: question-shaped commands ("can you play radio 4?") continue to route to their action tool.

#### Scenario: Aggregator tool union includes help

- **WHEN** the aggregator skill's tool list is assembled at boot with the help skill registered
- **THEN** it contains `help`
- **AND** the picker prompt's option set does NOT include the help skill

#### Scenario: Claimed routes are unaffected by the help fragment

- **WHEN** an utterance matches an existing regex claim (e.g. "back to live", "play the Beatles on Spotify")
- **THEN** the claiming skill dispatches exactly as before
- **AND** the aggregator (and therefore the help tool) is never consulted

### Requirement: BbcSkill claims bare episode-stepping phrasings via regex when BBC on-demand is current

The `BbcSkill` SHALL claim, by a deterministic regex over the normalised utterance and without a language-model call, the bare episode-stepping phrasings that name no programme: an optional play verb ("play", "put on") followed by "the one before", "the previous one", "the one after", "the next one", "an older one", "a newer one", "the earlier one", "the later one" (and the same with "episode" for "one"). The claim SHALL be taken only when the current provider is BBC and the last BBC item is on-demand; otherwise the claim SHALL return nothing and routing proceeds as before. The claimed turn SHALL dispatch as a relative-ordinal episode selector on the current item's programme (see the `episode-navigation` capability). `PlaybackControlSkill` claims (`next`, `previous`, `stop`, volume, back-to-live) keep their precedence: the bare verb "next" is a playback-control turn, not a stepping turn.

#### Scenario: Bare stepping phrase claims BBC while a BBC programme is current

- **WHEN** More or Less is the current BBC on-demand item and the user utters "play the one before"
- **THEN** `BbcSkill::claim` returns a non-empty claim with a pre-resolved `play_audio` carrying `episode = "before"` for that programme
- **AND** `route_path` is recorded as `claimed` and no LLM call is issued
- **AND** the activations record has `skill = bbc`

#### Scenario: Bare stepping phrase is not claimed while Spotify is current

- **WHEN** the current provider is Spotify and the user utters "play the previous one"
- **THEN** `BbcSkill::claim` returns no claim
- **AND** routing proceeds exactly as before this requirement

#### Scenario: Bare stepping phrase is not claimed while BBC live radio is current

- **WHEN** Radio 4 live is the current BBC item and the user utters "play the one before"
- **THEN** `BbcSkill::claim` returns no claim

#### Scenario: The bare verb "next" is still a playback-control turn

- **WHEN** More or Less is current and the user utters "next"
- **THEN** `PlaybackControlSkill` claims the turn and BBC returns the existing "there's nothing to skip on the radio" refusal

### Requirement: Explicit provider clues claim by keyword before any LLM runs

An utterance carrying an explicit provider clue SHALL be claimed in the regex claim phase, before the catalog probe and before any LLM runs. The BBC clue is the `\bbbc\b` keyword (so "play the archers on the bbc" claims to `BbcSkill`); the Spotify clue is the `\b(spotify|album|track|artist|playlist|podcast)\b` keyword set (so "play taylor swift on spotify" claims to `SpotifySkill`). Neither pattern SHALL match the other's phrasing, so registration order never decides a tie between them.

The claim carries the utterance's play subject through unchanged — including the trailing clue itself (`"the archers on the bbc"`, not `"the archers"`). That is a recorded gap, not a requirement: it costs nothing user-visible (the skill still claims) but it is the subject the scoped intent call and, on other paths, the catalog probe are asked, so the most explicitly-BBC phrasing is the one most likely to miss a short-circuit. Stripping the clue changes a routing input and is tracked separately (`.scratch/search-improvements/14-play-subject-keeps-the-provider-clue.md`).

A station phrasing with a trailing clue ("play radio 4 on the bbc") is NOT a regex station match: the station vocabulary is a fully anchored closed set by design, and the trailing clue takes the utterance out of it. Such an utterance is still claimed to `BbcSkill` by the keyword and resolves through its scoped LLM call. Relaxing the anchor to make it a station match would re-open the title hijack the anchoring exists to prevent.

#### Scenario: "on the bbc" clue claims to BBC

- **WHEN** the user utters "play the archers on the bbc"
- **THEN** `BbcSkill::claim` returns a non-empty claim
- **AND** `route_path` is recorded as `claimed`
- **AND** no skill-picker LLM call is issued

#### Scenario: "on spotify" clue claims to Spotify

- **WHEN** the user utters "play taylor swift on spotify"
- **THEN** `SpotifySkill::claim` returns a non-empty claim
- **AND** no skill-picker LLM call is issued

#### Scenario: The two clue patterns are mutually exclusive

- **WHEN** the BBC keyword pattern is run over "play taylor swift on spotify" and the Spotify keyword pattern over "play the archers on the bbc"
- **THEN** neither pattern matches
- **AND** adding a word to either alternation that creates an overlap fails the pinning test

#### Scenario: A station phrase with a trailing clue is not a regex station match

- **WHEN** the user utters "play radio 4 on the bbc"
- **THEN** the anchored station vocabulary does NOT match
- **AND** the utterance is still claimed to `BbcSkill` by the `bbc` keyword and resolves via the scoped intent call

### Requirement: A closed generic-BBC vocabulary claims before the probe

A short closed vocabulary of generic BBC requests SHALL claim in the claim phase, before the catalog probe, resolving to a fixed target: "the radio" to the live station `bbc_radio_fourfm`, and "the news" to the BBC News brand `p002vsmz` — the rolling five-minute World Service bulletin, resolved to its latest episode at play time through the brand path (see `content-resolution`, "Brand candidates resolve to a playable episode without a browser"). These phrases name no title, so the probe cannot resolve them — "the radio" scores 0 against every catalog entry — and without the vocabulary they would fall to the picker.

The patterns SHALL be fully anchored. `The News Quiz`, `The World at One` and similar titles begin with the same words, and an unanchored match would hijack every one of them. Four phrase shapes are accepted, mirroring the station patterns: `play the X`, `put/stick/turn the X on`, `i want to listen to the X`, and bare `the X`.

#### Scenario: "play the news" plays the news bulletin

- **WHEN** the user utters "play the news"
- **THEN** the claim resolves to the BBC News brand `p002vsmz`
- **AND** no skill-picker LLM call is issued
- **AND** the catalog probe is never consulted

#### Scenario: "play the radio" plays Radio 4

- **WHEN** the user utters "play the radio" (or "put the radio on", "turn the radio on", "stick the radio on")
- **THEN** the claim resolves to the live station `bbc_radio_fourfm`

#### Scenario: The vocabulary is exact — longer titles are not hijacked

- **WHEN** the user utters "play the news quiz" (or any utterance beginning with but not equal to a vocabulary phrase)
- **THEN** the generic vocabulary does NOT claim
- **AND** the utterance continues to the catalog probe like any other title

### Requirement: Bare play utterances route by catalog index probe, not by the picker

For an utterance shaped like a play command that no regex claim matched, the orchestrator SHALL probe the resolver's catalog-match endpoint before consulting the picker. A match at or above 0.9 SHALL route to `BbcSkill` with the matched programme's title (the title, not the PID: the spoken confirmation is formatted from it, and it re-scores to the same catalog entry). Every other outcome — a match below the threshold, no match, or a probe failure — SHALL fall through to the picker path byte-identically to a turn that issued no probe.

The probe is a single local HTTP call and SHALL be strictly optional: a non-200 response, a timeout, a connection error, or an unparseable body SHALL fall through to today's picker path so that a new orchestrator running against an older resolver degrades to current behaviour rather than stranding the turn.

**Deferred: the Spotify elimination default.** Routing a no-match subject to Spotify would be decided by elimination — no BBC match, therefore music. That is a default, not an identification, and it is only sound once "no BBC match" is trustworthy. Against the probe's podcast-directory catalog alone it is not (`Today`, `PM`, `The World at One` are absent from that directory), so the elimination default is NOT enabled: the ≥0.9 fast path is the whole of the shipped behaviour, and enabling the default is its own change. Until then `project_spotify_disambiguation` stands unchanged: Spotify remains absent from the picker's advertised option set, and generic music requests still fall through to the picker.

The probe SHALL run only for utterances shaped like a play command (a leading `play`, `put on`, `stick on` or `listen to` followed by a non-empty subject), and SHALL probe the subject rather than the whole utterance. Every other utterance skips it without issuing a request. Turns routed this way SHALL record `route_path` as `index_probed` — `claimed` and `picker_routed` both misdescribe it. The probe's outcome and score are carried on the `orch.catalog_probe` span (see `latency-observability`), which is what makes the 0.9 threshold re-tunable from real data.

#### Scenario: A strong catalog match routes to BBC without the picker

- **WHEN** the user utters "play more or less"
- **AND** the catalog-match probe returns that programme with score ≥ 0.9
- **THEN** the turn routes to `BbcSkill` with the matched title
- **AND** no skill-picker LLM call is issued
- **AND** `route_path` is recorded as `index_probed`
- **AND** the spoken confirmation names the title, never the PID

#### Scenario: The probe runs only on play-shaped utterances

- **WHEN** the utterance does not begin with a play verb (e.g. "what's the weather")
- **THEN** no catalog-match request is issued at all
- **AND** routing proceeds exactly as it does today

#### Scenario: The probe queries the subject, not the utterance

- **WHEN** the user utters "play more or less"
- **THEN** the probe query is `more or less`, not the full utterance

#### Scenario: A below-threshold or no-match probe falls through to the picker

- **WHEN** the user utters "play billie eilish" (or any play-shaped utterance no regex claims)
- **AND** the catalog-match probe returns no match, or a match below 0.9
- **THEN** routing falls through to the picker (or aggregator) exactly as before
- **AND** no turn is routed to Spotify by elimination

#### Scenario: Probe failure falls through to the picker

- **WHEN** the catalog-match probe times out, errors, or returns a non-200 response
- **THEN** the turn falls through to the picker path unchanged
- **AND** the turn is not failed or refused on account of the probe
