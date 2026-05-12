## ADDED Requirements

### Requirement: Wake-phrase strip before LLM invocation

The orchestrator SHALL strip the wake phrase from the ASR transcript before passing the transcript to the LLM. The strip SHALL apply only to `/listen` requests with `source=wakeword` (CLI-driven `radiobox listen <wav>` calls and other `source` values SHALL pass through unstripped, since they are not preceded by a wake phrase).

The strip SHALL be implemented as a case-insensitive regex applied with **find-last-match** semantics: the orchestrator runs the pattern across the full transcript, takes the position of the **last** match, and returns everything that comes after it (whitespace-trimmed). This is a deliberate departure from a strict start-anchored match, motivated by Whisper-base.en transcription noise observed on UTM (2026-05-12): the ASR commonly prefixes wake-phrase-only utterances with hallucinated dialogue artefacts like `"- nothing. - hey, jarvis."` or `"- thank you. - hey, jarvis."`. A start-anchored match would miss those, leaving the LLM to wrestle with the noise; find-last-match swallows the leading hallucination AND repeated wake phrases in one pass.

The default pattern SHALL match: a "hey"-style prefix (`hey|hi|ok|okay|ay` — the alternatives cover Whisper mis-hearings of "hey") followed by any separator (whitespace, comma, dash, or punctuation) followed by **any word starting with `j`** (`j\w+`), with optional trailing punctuation, allowed to repeat (`+`) so doubled wake phrases get fully consumed. The j-word wildcard covers `jarvis`, `java`, `javid`, `jevis`, `jarbis`, `jervais`, and every other observed Whisper mis-hearing of "jarvis" — they all start with `j`. The false-positive radius is bounded by the wake-source gate: the strip only runs when `source=wakeword`, which means the satellite's wake detector already fired, so the first j-token after "hey" is the wake phrase by construction. The pattern SHALL be overridable via `RADIOBOX_WAKE_PHRASE_STRIP_REGEX`.

If the regex does not match anywhere in the transcript, the orchestrator SHALL log a `wake.strip_miss` diagnostic at DEBUG including the first 32 characters of the transcript, and SHALL pass the unstripped transcript to the LLM. The LLM prompt SHALL be tolerant of an unstripped wake phrase as a degraded fallback (it interprets "hey jarvis play radio 4" the same way as "play radio 4").

The transcription-traceability diagnostic (see "Transcription traceability") SHALL include both the raw ASR transcript and the post-strip transcript so the strip behaviour is observable per turn.

#### Scenario: Default strip removes the wake phrase from a one-shot command

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis play radio 4"
- **THEN** the orchestrator strips the leading "hey jarvis" from the transcript
- **AND** the LLM is invoked with the prompt "play radio 4" (modulo whitespace normalisation)
- **AND** the per-turn diagnostic includes `raw_transcript="hey jarvis play radio 4"` and `stripped_transcript="play radio 4"`

#### Scenario: Strip handles common mis-transcriptions

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "ay jarvis what's the time"
- **THEN** the strip regex matches "ay jarvis" and removes it
- **AND** the LLM is invoked with "what's the time"

#### Scenario: J-word wildcard covers Whisper mis-hearings of "jarvis"

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey, java stop." (Whisper mis-heard "jarvis" as "java")
- **THEN** the strip regex matches "hey, java " via the j-word wildcard
- **AND** the LLM is invoked with "stop."
- **AND** the same applies to other observed mis-hearings: "hey javid …", "hey jevis …", "hey jarbis …", etc.

#### Scenario: Find-last-match eats Whisper hallucinations before the wake phrase

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "- nothing. - hey, jarvis." (Whisper hallucinated dialogue prefix on a wake-phrase-only utterance)
- **THEN** the strip regex finds "hey, jarvis." as the last wake-phrase match
- **AND** the remainder after the match is empty
- **AND** the orchestrator triggers the "Empty post-strip transcript" short-circuit (see the requirement below)

#### Scenario: Repeated wake phrases collapse to whatever follows the last one

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis hey jarvis stop" (a stutter, or doubled detection)
- **THEN** the strip regex matches the last "hey jarvis " occurrence
- **AND** the LLM is invoked with "stop"

#### Scenario: Strip miss falls through unstripped with diagnostic

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "play radio 4" (no leading wake phrase, e.g. wake phrase was clipped from the captured WAV)
- **THEN** the strip regex does not match
- **AND** the orchestrator logs a `wake.strip_miss` diagnostic at DEBUG
- **AND** the LLM is invoked with the unmodified transcript "play radio 4"
- **AND** the resolved command behaves identically to a successful strip case

#### Scenario: Strip does not apply to non-wakeword sources

- **WHEN** a `/listen` request arrives with `source=cli` (e.g. `radiobox listen sounds/play-radio-4.wav`)
- **AND** the ASR transcript is "hey jarvis play radio 4" (the WAV happens to contain the wake phrase)
- **THEN** the orchestrator does NOT apply the wake-phrase strip
- **AND** the LLM is invoked with the unmodified transcript

### Requirement: Empty post-strip transcript triggers a late-boop and short-circuits the pipeline

When a `/listen` request has `source=wakeword` and the post-strip transcript is empty or whitespace-only (e.g. the captured WAV contained only the wake phrase, perhaps because the wake-phrase tail bled past capture-open and caused VAD to extend capture), the orchestrator SHALL short-circuit the voice pipeline. It SHALL:

- POST `/play-canned/boop` to the satellite (fire-and-forget) so the user hears the late-boop "still listening?" cue.
- SHALL NOT invoke the LLM.
- SHALL NOT trigger the post-capture canned ack (`right_you_are` etc.) — that cue confirms a real command was understood, which did not happen here.
- SHALL NOT trigger the implicit unpause defined in `audio-duck-on-wake` (the user gave no command; treat this like a no-speech bail at the satellite layer). The orchestrator MAY still resume playback via the same `/unpause` mechanism — but only if the wake-driven duck paused playback — so that audio comes back. Implementations SHALL preserve user-perceived parity with the satellite-side no-speech bail.
- SHALL return a `200 OK` `/listen` response with a body indicating no command was resolved (e.g. `{"ok": true, "stripped_empty": true}`); the response SHALL NOT be a 4xx/5xx error.
- SHALL log a `wake.stripped_empty` diagnostic at INFO including the raw transcript.

#### Scenario: Captured wake-phrase-only WAV short-circuits to late-boop

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis" (capture caught the wake-phrase tail and nothing else)
- **AND** the wake-phrase strip reduces the transcript to an empty string
- **THEN** the orchestrator POSTs to the satellite's `/play-canned/boop`
- **AND** does NOT invoke the LLM
- **AND** does NOT POST a post-capture canned ack
- **AND** restores playback via `/unpause` if the wake-driven duck had paused it
- **AND** returns `200 OK` with `stripped_empty: true` in the body
- **AND** logs `wake.stripped_empty` at INFO

#### Scenario: Whitespace-only post-strip transcript is treated as empty

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis." (trailing punctuation included in the strip regex's tail)
- **AND** the strip yields a transcript containing only whitespace
- **THEN** the orchestrator applies the same short-circuit as for an empty transcript

#### Scenario: Non-empty post-strip transcript proceeds normally

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis play radio 4"
- **AND** the strip yields "play radio 4"
- **THEN** the orchestrator does NOT POST to `/play-canned/boop`
- **AND** invokes the LLM with the stripped transcript as defined in "Wake-phrase strip before LLM invocation"
