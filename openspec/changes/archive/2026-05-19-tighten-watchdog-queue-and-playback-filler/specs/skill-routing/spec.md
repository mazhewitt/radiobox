## ADDED Requirements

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
