## ADDED Requirements

### Requirement: Explicit provider clues claim before any LLM runs

The orchestrator SHALL claim `play <X> on (the )?bbc` to `BbcSkill` and `play <X> on spotify` to `SpotifySkill` in the claim phase, with `<X>` carried through as the search subject. Station phrasings SHALL continue to win over the generic clue pattern, so "play radio 4 on the bbc" still resolves as a live station rather than an on-demand search for "radio 4".

#### Scenario: "on the bbc" clue claims to BBC

- **WHEN** the user utters "play the archers on the bbc"
- **THEN** `BbcSkill::claim` returns a non-empty claim with subject "the archers"
- **AND** `route_path` is recorded as `claimed`
- **AND** no skill-picker LLM call is issued

#### Scenario: "on spotify" clue claims to Spotify

- **WHEN** the user utters "play taylor swift on spotify"
- **THEN** `SpotifySkill::claim` returns a non-empty claim with subject "taylor swift"
- **AND** no skill-picker LLM call is issued

#### Scenario: A station phrase still beats the generic clue

- **WHEN** the user utters "play radio 4 on the bbc"
- **THEN** the claim resolves to the live station Radio 4
- **AND** it is NOT treated as an on-demand search for the title "radio 4"

### Requirement: Bare play utterances route by catalog index probe, not by the picker

For an utterance shaped like a play command that no regex claim matched, the orchestrator SHALL probe the resolver's catalog-match endpoint before consulting the picker. A match at or above 0.9 SHALL route to `BbcSkill` with the matched programme id; a query that names a specific subject and returns no such match SHALL route to `SpotifySkill`.

The probe is a single local HTTP call and SHALL be strictly optional: a non-200 response, a timeout, a connection error, or an unparseable body SHALL fall through to today's picker path so that a new orchestrator running against an older resolver degrades to current behaviour rather than stranding the turn.

Routing to Spotify here is decided **by elimination** — no BBC match, therefore music. That is a default, not an identification, and it is bounded: it applies only to utterances that name a specific subject. A generic music request with no nameable subject is NOT routed by elimination and continues to fall through to the picker, preserving the documented `project_spotify_disambiguation` rule.

#### Scenario: A strong catalog match routes to BBC without the picker

- **WHEN** the user utters "play more or less"
- **AND** the catalog-match probe returns that programme with score ≥ 0.9
- **THEN** the turn routes to `BbcSkill` with the matched programme id
- **AND** no skill-picker LLM call is issued
- **AND** playback uses the Tier 1 RSS path

#### Scenario: A named subject with no catalog match routes to Spotify

- **WHEN** the user utters "play billie eilish"
- **AND** the catalog-match probe returns no match at or above 0.9
- **THEN** the turn routes to `SpotifySkill` with subject "billie eilish"
- **AND** no skill-picker LLM call is issued

#### Scenario: A generic music request is not routed by elimination

- **WHEN** the user utters "play some music"
- **THEN** the index probe does NOT route the turn to Spotify
- **AND** routing falls through to the picker (or aggregator) exactly as before

#### Scenario: Probe failure falls through to the picker

- **WHEN** the catalog-match probe times out, errors, or returns a non-200 response
- **THEN** the turn falls through to the picker path unchanged
- **AND** the turn is not failed or refused on account of the probe

## MODIFIED Requirements

### Requirement: Spotify claims regex-exhaustively and is NOT in the picker-advertised set

The `SpotifySkill` SHALL implement `claim` as a case-insensitive, word-bounded regex match on `\b(spotify|album|track|artist|playlist|podcast)\b` over the utterance text, plus the explicit `play <X> on spotify` clue pattern. The skill SHALL NOT appear in the picker prompt's option set. This pairing is deliberate: the regex is exhaustive over the set of utterances the skill is intended to handle, so the picker has no remaining work to do for this skill, and including it in the picker would risk routing generic music utterances ("play some music") to Spotify against the documented routing rule (`project_spotify_disambiguation`).

Utterances outside the keyword set no longer fall through to the picker unconditionally: a bare play command with a named subject is decided by the catalog index probe (see "Bare play utterances route by catalog index probe, not by the picker"). That routing happens in the claim/probe phase and does not change the picker's advertised option set — Spotify remains invisible to the picker, and generic music requests still fall through to it.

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
