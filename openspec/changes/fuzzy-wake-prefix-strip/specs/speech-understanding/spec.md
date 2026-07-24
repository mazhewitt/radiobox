# speech-understanding spec delta: fuzzy wake-prefix table pass

## MODIFIED Requirements

### Requirement: Wake-phrase strip before LLM invocation

The orchestrator SHALL strip the wake phrase from the ASR transcript before passing the transcript to the LLM. The strip SHALL apply only to `/listen` requests with `source=wakeword` (CLI-driven `radiobox listen <wav>` calls and other `source` values SHALL pass through unstripped, since they are not preceded by a wake phrase).

For `source=wakeword`, the orchestrator SHALL try two passes in order, taking the first one that matches:

1. **Fuzzy wake-prefix table pass.** A fixed, explicit data table of known ASR mis-renderings of the wake phrase as ordinary content words (e.g. Whisper hearing "hey jarvis" as "my job is", "great jarvis", "your job is", "the day job is", "good job", "job is", "javas", "javis"). Each table entry is an ordered sequence of normalized (lowercased, punctuation-stripped) word tokens, and every entry's first word is unique across the table so match order never matters. A match SHALL be **start-anchored**: the first token of the transcript (tolerating leading whitespace and a leading dash, matching the same dialogue-mode tolerance as the regex pass) must equal the entry's first word, and so on for the full entry length. A table word appearing anywhere other than the transcript's start SHALL NOT strip. No table entry SHALL be shaped as a content-verb followed by an open-ended name (e.g. "play jarvis `<anything>`") — a `play jarvis` entry was evaluated and rejected because it stripped the legitimate command "play jarvis cocker" (an artist name) down to "cocker"; that ASR rendering (`play jarvis resume.`, from the medium.en bench) is therefore NOT covered by the table and continues to reach the LLM unstripped, same as before this change. This pass exists because ASR mis-renderings of the wake phrase are not always shaped like "hey" + a `j`-word — they can be ordinary, unrelated words that the regex pass (described below) either misses entirely or, worse, partially matches in a way that corrupts the remaining command (e.g. the regex's `my` + j-word alternation partially matches "my **job**" inside "my job is resume.", leaving the poisoned remainder "is resume." — the fuzzy table's "my job is" entry consumes the whole prefix instead, leaving the clean "resume."). For this reason the fuzzy pass SHALL be tried BEFORE the regex pass.
2. **Regex pass**, unchanged from prior behaviour: see below.

The fuzzy table pass SHALL NOT apply to `source=follow_up` — follow-up transcripts have no preroll guarantee that a wake phrase precedes the command (a real follow-up utterance could legitimately begin with a table word like "great" or "good"), so `source=follow_up` continues to use only its own separate, fixed, conservative regex (requiring an explicit hey/hi/ok/okay/ay/may/my prefix before a j-word) — unaffected and unchanged by this requirement.

The regex pass SHALL be implemented as a case-insensitive regex applied with **find-last-match** semantics: the orchestrator runs the pattern across the full transcript, takes the position of the **last** match, and returns everything that comes after it (whitespace-trimmed). This is a deliberate departure from a strict start-anchored match, motivated by Whisper-base.en transcription noise observed on UTM (2026-05-12): the ASR commonly prefixes wake-phrase-only utterances with hallucinated dialogue artefacts like `"- nothing. - hey, jarvis."` or `"- thank you. - hey, jarvis."`. A start-anchored match would miss those, leaving the LLM to wrestle with the noise; find-last-match swallows the leading hallucination AND repeated wake phrases in one pass.

The default regex pattern SHALL match: a "hey"-style prefix (`hey|hi|ok|okay|ay` — the alternatives cover Whisper mis-hearings of "hey") followed by any separator (whitespace, comma, dash, or punctuation) followed by **any word starting with `j`** (`j\w+`), with optional trailing punctuation, allowed to repeat (`+`) so doubled wake phrases get fully consumed. The j-word wildcard covers `jarvis`, `java`, `javid`, `jevis`, `jarbis`, `jervais`, and every other observed Whisper mis-hearing of "jarvis" — they all start with `j`. The false-positive radius is bounded by the wake-source gate: the regex pass only runs when `source=wakeword`, which means the satellite's wake detector already fired, so the first j-token after "hey" is the wake phrase by construction. The regex pattern SHALL be overridable via `RADIOBOX_WAKE_PHRASE_STRIP_REGEX`; the fuzzy table pass is a fixed constant and is NOT covered by this environment override.

If neither the fuzzy table nor the regex pass matches anywhere in the transcript, the orchestrator SHALL log a `wake.strip_miss` diagnostic at DEBUG including the first 32 characters of the transcript, and SHALL pass the unstripped transcript to the LLM. The LLM prompt SHALL be tolerant of an unstripped wake phrase as a degraded fallback (it interprets "hey jarvis play radio 4" the same way as "play radio 4").

The transcription-traceability diagnostic (see "Transcription traceability") SHALL include both the raw ASR transcript and the post-strip transcript so the strip behaviour is observable per turn. The same log line SHALL include a `stripped_fuzzy` boolean (true when the fuzzy table pass produced the match) and a `fuzzy_removed` field carrying the exact text the fuzzy pass removed (or a placeholder when the fuzzy pass did not fire), so the nightly over-stripping audit can distinguish fuzzy-table matches from regex matches per turn.

#### Scenario: Default strip removes the wake phrase from a one-shot command

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis play radio 4"
- **THEN** the orchestrator strips the leading "hey jarvis" from the transcript via the regex pass (no fuzzy table entry matches "hey jarvis")
- **AND** the LLM is invoked with the prompt "play radio 4" (modulo whitespace normalisation)
- **AND** the per-turn diagnostic includes `raw_transcript="hey jarvis play radio 4"`, `stripped_transcript="play radio 4"`, and `stripped_fuzzy=false`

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
- **THEN** neither the fuzzy table nor the strip regex matches
- **AND** the orchestrator logs a `wake.strip_miss` diagnostic at DEBUG
- **AND** the LLM is invoked with the unmodified transcript "play radio 4"
- **AND** the resolved command behaves identically to a successful strip case

#### Scenario: Strip does not apply to non-wakeword sources

- **WHEN** a `/listen` request arrives with `source=cli` (e.g. `radiobox listen sounds/play-radio-4.wav`)
- **AND** the ASR transcript is "hey jarvis play radio 4" (the WAV happens to contain the wake phrase)
- **THEN** the orchestrator does NOT apply the wake-phrase strip (neither fuzzy table nor regex)
- **AND** the LLM is invoked with the unmodified transcript

#### Scenario: Fuzzy table pass catches non-j-word wake-phrase renderings

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "my job is resume." (small.en mis-rendering the spoken "Jarvis, resume")
- **THEN** the fuzzy table's "my job is" entry matches the transcript's start
- **AND** the LLM is invoked with "resume." (not the regex pass's partial-match remainder "is resume.")
- **AND** the per-turn diagnostic includes `stripped_fuzzy=true` and `fuzzy_removed="my job is"`

#### Scenario: Fuzzy table pass covers medium.en's residual wake-prefix renderings

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is either "your job is increase volume." or "the day job is resume playing." (medium.en renderings from the `bump-asr-to-medium-en` bench)
- **THEN** the corresponding fuzzy table entry ("your job is" or "the day job is") matches and strips
- **AND** the LLM is invoked with the clean command ("increase volume." or "resume playing." respectively)

#### Scenario: Fuzzy table entry does not eat content-initial utterances that merely resemble it

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "play the my job is done podcast"
- **THEN** the fuzzy table's "my job is" entry does NOT match, because it does not occur at the transcript's start
- **AND** no other table entry matches either (there is no "play `<anything>`"-shaped entry — see the rejected `play jarvis` entry above)
- **AND** the fuzzy pass does not strip anything (falls through to the regex pass)

#### Scenario: No table entry strips a legitimate "play jarvis `<name>`" command

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "play jarvis cocker" (a real request to play music by Jarvis Cocker) or "play jarvis cocker on spotify"
- **THEN** the fuzzy table does not match (no entry is shaped as a content-verb followed by an open-ended name)
- **AND** the regex pass also does not match (the transcript is neither hey-prefixed nor a bare leading `j`-word)
- **AND** the LLM is invoked with the transcript unmodified
- **AND** the medium.en rendering "play jarvis resume." this would otherwise have covered remains an accepted, undocumented-by-the-table gap (see proposal.md's "Rejected entry" section)

#### Scenario: Fuzzy-only transcript short-circuits the same as a regex-only match

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "my job is." (fuzzy wake-prefix with no remaining content)
- **THEN** the fuzzy table's "my job is" entry matches and the remainder is empty
- **AND** the orchestrator triggers the "Empty post-strip transcript" short-circuit, with `stripped_fuzzy=true` in its diagnostic

#### Scenario: Follow-up transcripts never use the fuzzy table

- **WHEN** a `/listen` request arrives with `source=follow_up`
- **AND** the ASR transcript is "great jarvis, increased volume." (a fuzzy table entry, but with no hey/hi/ok/okay/ay/may/my prefix)
- **THEN** the orchestrator does NOT apply the fuzzy table pass
- **AND** the follow-up's own conservative regex also misses, since "great" is not in its hey/hi/ok/okay/ay/may/my prefix alternation
- **AND** the LLM is invoked with the unmodified transcript
