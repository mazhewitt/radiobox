## Purpose

Skill routing distributes voice intents to the correct tool via regex claims, preventing overlap and ensuring the picker surfaces only user-known commands while fallback pathways capture new tool actions.
## Requirements
### Requirement: Spotify claims regex-exhaustively and is NOT in the picker-advertised set

The `SpotifySkill` SHALL implement `claim` as a case-insensitive, word-bounded regex match on `\b(spotify|album|track|artist|playlist)\b` over the utterance text. The skill SHALL NOT appear in the picker prompt's option set. This pairing is deliberate: the regex is exhaustive over the set of utterances the skill is intended to handle, so the picker has no remaining work to do for this skill, and including it in the picker would risk routing generic music utterances ("play some music") to Spotify against the documented routing rule (`project_spotify_disambiguation`).

The four music-account nouns (`album`, `track`, `artist`, `playlist`) are added to the keyword set because the household's BBC voice surface does not use them — they're music-account concepts. This lets the user say "play that album" without the literal word "spotify". The trade-off: if BBC introduces a programme whose name contains one of these words, it would be mis-claimed. Revisit if the activations buffer shows real mis-routes.

BBC takes precedence over the Spotify keyword claim: the `BbcSkill` is registered before `SpotifySkill` in the router and claims when its station-phrasing regex matches OR when the utterance contains `\bbbc\b`. So "play that BBC track about climate" routes to BBC (the `bbc` keyword wins over `track`), while "play that track" — no `bbc` mention — routes to Spotify.

The Spotify skill ships its own scoped `dispatch` (with tool `play_spotify` only) for the primary regex-claimed path. The aggregator's tool union also includes `play_spotify` (via `SpotifySkill::tool_subset` + `system_prompt_fragment`), so audio-only / ASR-degraded turns that fall through to the aggregator can still dispatch Spotify. This honours the "picker as overlay, not replacement" rule: removing a tool from the aggregator breaks the ASR-degraded path even when the regex-claim primary path is healthy.

#### Scenario: Utterance containing "spotify" claim-routes to SpotifySkill

- **WHEN** the user utters "play the Beatles on Spotify"
- **THEN** `SpotifySkill::claim` returns a non-empty claim
- **AND** `route_path` is recorded as `claimed`
- **AND** no skill-picker LLM call is issued
- **AND** the activations record has `skill = spotify`

#### Scenario: Utterance containing a music-account noun claim-routes to SpotifySkill

- **WHEN** the user utters "play me a Charli XCX track" (or any utterance containing `album`, `track`, `artist`, or `playlist` as a whole word)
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

The regex SHALL be anchored (`^...$`) against the normalised utterance, mirroring the existing patterns. A claim by this skill SHALL bypass the picker and the LLM aggregator.

The `BackToLive` patterns SHALL NOT include the bare word `live` alone — this avoids collisions with potential future "play live <station>" utterance shapes and with conversational uses of the word. Patterns require at least two words to claim.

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

