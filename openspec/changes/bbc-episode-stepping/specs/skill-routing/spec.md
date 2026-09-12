## ADDED Requirements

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
