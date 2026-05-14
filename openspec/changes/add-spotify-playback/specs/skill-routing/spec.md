## ADDED Requirements

### Requirement: Spotify claims regex-exhaustively and is NOT in the picker-advertised set

The `SpotifySkill` SHALL implement `claim` as a case-insensitive, word-bounded regex match on `\bspotify\b` over the utterance text. The skill SHALL NOT appear in the picker prompt's option set. This pairing is deliberate: the regex is exhaustive over the set of utterances the skill is intended to handle (the family-taught keyword `spotify`), so the picker has no remaining work to do for this skill, and including it in the picker would risk routing generic music utterances ("play some music") to Spotify against the documented routing rule (`project_spotify_disambiguation`).

The Spotify skill DOES ship its own scoped `dispatch` (with tool `play_spotify` only), so the existing `Aggregator tool union includes every picker-advertised skill's tools` invariant does NOT require Spotify's tools in the aggregator — Spotify is unreachable via the audio-only / picker-failure paths by design. The aggregator's tool list SHALL NOT include `play_spotify`.

#### Scenario: Utterance containing "spotify" claim-routes to SpotifySkill

- **WHEN** the user utters "play the Beatles on Spotify"
- **THEN** `SpotifySkill::claim` returns a non-empty claim
- **AND** `route_path` is recorded as `claimed`
- **AND** no skill-picker LLM call is issued
- **AND** the activations record has `skill = spotify`

#### Scenario: Utterance not containing "spotify" does not reach SpotifySkill

- **WHEN** the user utters "play some music"
- **THEN** `SpotifySkill::claim` returns no claim
- **AND** routing falls through to the picker (or aggregator)
- **AND** `play_spotify` is NOT invoked

#### Scenario: Picker prompt does not advertise SpotifySkill

- **WHEN** the orchestrator boots with the picker enabled and the picker prompt is rendered
- **THEN** the rendered option set does NOT include the Spotify skill's identifier
- **AND** the picker has no way to route an utterance to Spotify

#### Scenario: Aggregator tool union does not include play_spotify

- **WHEN** the aggregator skill's tool list is assembled at boot
- **THEN** it does NOT contain `play_spotify`
- **AND** an audio-only utterance routed through the aggregator cannot reach Spotify
- **AND** this asymmetry vs picker-advertised skills is intentional (Spotify routes exclusively via its claim regex)
