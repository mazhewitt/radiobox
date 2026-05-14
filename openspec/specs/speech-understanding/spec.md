# speech-understanding Specification

## Purpose
TBD - created by archiving change radiobox-voice-gemma4. Update Purpose after archive.
## Requirements
### Requirement: Intent recognition from utterances

The system SHALL interpret a user utterance — supplied as either a text string, a WAV audio file uploaded by the CLI, or a WAV captured by the on-device wakeword service after a wake event — and emit a single structured command drawn from a fixed set of supported BBC audio operations: `play_live_radio`, `play_audio`, `search`, `playback_control`, and `now_playing`. The pipeline SHALL produce identical envelopes regardless of utterance source; the source is a diagnostic, not a behavioural switch.

#### Scenario: Text utterance requesting a live station

- **WHEN** the user runs `radiobox say "play Radio 4"`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`

#### Scenario: Audio utterance requesting a curated podcast

- **WHEN** the user runs `radiobox listen sounds/play-desert-island-discs.wav` and the audio says "Play Desert Island Discs"
- **THEN** the system produces a `play_audio` command whose `name` argument matches "Desert Island Discs" (case-insensitive)
- **AND** the command resolves to the canonical Desert Island Discs programme

#### Scenario: Audio utterance requesting a non-curated brand

- **WHEN** the user utters "play the kitchen cabinet"
- **THEN** the system produces a `play_audio` command whose `name` argument is "the kitchen cabinet"
- **AND** the command does NOT default to a curated catalog brand whose name partially overlaps the utterance

#### Scenario: Wake-word-captured utterance requesting a live station

- **WHEN** the wakeword service detects a wake word and captures audio saying "play Radio 4"
- **AND** posts the captured WAV to `/listen` with `source=wakeword`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`
- **AND** the command's envelope shape is identical to the CLI-uploaded WAV path

#### Scenario: Playback control utterance

- **WHEN** the user runs `radiobox say "pause"` (or supplies audio saying "pause" via either CLI or wakeword)
- **THEN** the system produces a `playback_control` command with action `pause`

#### Scenario: Conversational wrapping is ignored

- **WHEN** the user utters "Can you put on BBC Radio 4 please"
- **THEN** the system produces a `play_live_radio` command with station resolved to `bbc_radio_fourfm`, treating "can you" / "please" as conversational padding

### Requirement: Entity resolution to canonical IDs

The system SHALL resolve human-readable entity names emitted by the model (e.g. "Radio 4", "Desert Island Discs") to the canonical IDs used by the orchestrator and existing `radiobox-common` mappings. Resolution MUST be case-insensitive and tolerate alias variants.

#### Scenario: Station alias resolves correctly

- **WHEN** the model emits station `"Radio Four"` or `"BBC Radio 4"` or `"radio 4"`
- **THEN** the resolver produces canonical ID `bbc_radio_fourfm`

#### Scenario: Podcast name matches existing mapping

- **WHEN** the model emits podcast `"In Our Time"`
- **THEN** the resolver produces the canonical programme ID registered for In Our Time in `radiobox-common`

#### Scenario: Minor transcription variants tolerated

- **WHEN** the model emits `"Desert Island Disks"` (a common mis-spelling)
- **THEN** the resolver still produces the canonical Desert Island Discs programme ID

### Requirement: Transcription traceability

Every emitted command SHALL include the model's transcription of the utterance as a `heard_text` field, so every command is debuggable without a separate transcription call.

#### Scenario: heard_text accompanies a live-radio command

- **WHEN** the user utters "Can you put on BBC Radio 4 please"
- **THEN** the resulting command exposes `heard_text` containing a transcription substantially matching "Can you put on BBC Radio 4 please"

#### Scenario: heard_text accompanies a text-mode command

- **WHEN** the user runs `radiobox say "play Radio 4"`
- **THEN** the resulting command's `heard_text` equals `"play Radio 4"` (the verbatim text input)

### Requirement: Graceful handling of unresolvable utterances

When the system cannot map an utterance to a supported tool or skill, or can pick a tool but cannot resolve its entity against known mappings, it SHALL surface a clear, distinguishable error rather than silently succeed, invent an entity, or execute a default.

This requirement covers utterances that fall through every registered skill — including `WeatherSkill`, `TimerSkill`, `PlaybackControlSkill`, `StopEverythingSkill`, `NowPlayingSkill`, `ShoppingListSkill`, and the `BbcSkill` LLM fallthrough — and for which no skill produces a tool call. The canonical example of an unresolvable utterance is no longer `"what's the weather"` (which now resolves to the weather skill — see the `weather-forecast` capability) but rather an utterance that has no skill at all, such as `"What's the meaning of life"` or `"Tell me a joke"`.

#### Scenario: No tool matches the utterance

- **WHEN** the user utters something outside the supported skill surface (e.g. "What's the meaning of life")
- **THEN** the system exits non-zero with an error message indicating the utterance was not understood as a Radiobox command, including the `heard_text` for debugging

#### Scenario: Tool identified but entity cannot be resolved

- **WHEN** the user utters "Play Station Xyzzy" and the model correctly picks `play_live_radio` with station `"Station Xyzzy"`
- **THEN** the system exits non-zero with an error indicating the station could not be resolved, including the unresolved name and the `heard_text`

#### Scenario: Weather utterance is no longer unresolvable

- **WHEN** the user utters "what's the weather tomorrow"
- **THEN** the system does NOT exit with the unresolvable-utterance error
- **AND** the weather skill claims the utterance per the `weather-forecast` capability
- **AND** the response envelope carries `tool: "weather_query"` and a spoken forecast

### Requirement: Warm-path latency

Warm-path text-mode intent parsing (model already loaded, tool schema prompt-cached) SHALL complete within 1500 milliseconds from CLI invocation to resolved command.

#### Scenario: Text-mode warm latency

- **WHEN** `radiobox say "play Radio 4"` is run after a prior warm call with the same tool schema
- **THEN** the command is emitted within 1500 ms

#### Scenario: Cold-start latency is reported, not silently tolerated

- **WHEN** the first call after Ollama starts incurs model-load time
- **THEN** the command still succeeds, but the system logs or reports the cold-load duration so operators can decide to warm the model at startup

### Requirement: Playback integration via existing orchestrator

Resolved commands SHALL be executed by the existing orchestrator machinery in `radiobox-orchestrator`; the speech-understanding layer MUST NOT duplicate tier selection, resolver calls, playback invocation, or TTS invocation. The laptop CLI invokes the speech pipeline by uploading WAV audio to `/listen` or text to `/say` on the orchestrator. The orchestrator runs voice → tool-call → optional spoken response → resolver-owned playback/control/search. Playback is delegated to the resolver's `/play`, `/pause`, `/stop`, and `/state` endpoints; `RADIOBOX_PLAYBACK_TARGET` is not part of the contract.

#### Scenario: Audio utterance drives BBC Sounds playback

- **WHEN** the user runs `radiobox listen <wav>` on the laptop where the audio says "play Radio 4"
- **AND** the laptop CLI is configured with `RADIOBOX_ORCHESTRATOR_URL` pointing at a running orchestrator container
- **AND** resolver and Ollama are both reachable from the orchestrator
- **THEN** the laptop CLI uploads the WAV to `POST /listen` on the orchestrator
- **AND** the orchestrator's existing voice → tool-call → resolver playback path runs server-side
- **AND** BBC Radio 4 audio plays through the resolver-owned mpv path on the VM/Pi audio sink when audio hardware is available
- **AND** the response includes `tool: "play_live_radio"`, the resolved canonical station ID, and the resolver playback state

#### Scenario: Text utterance drives the same pipeline over /say

- **WHEN** the user runs `radiobox say "play Radio 4"` on the laptop
- **THEN** the laptop CLI POSTs `{ "text": "play Radio 4" }` to `/say` on the orchestrator
- **AND** the orchestrator runs the same voice → tool-call → resolver playback chain
- **AND** the laptop CLI prints `heard_text`, the resolved tool, and the playback result identically to the audio path

#### Scenario: Spoken confirmation is orchestrator behavior, not speech-understanding behavior

- **WHEN** `/say` resolves a text utterance to `play_live_radio`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator may invoke the local TTS service for a confirmation
- **AND** `radiobox-voice` remains responsible only for utterance-to-command resolution
- **AND** the speech-understanding layer does not call Piper directly

#### Scenario: Orchestrator unreachable from the laptop

- **WHEN** the laptop CLI runs `radiobox listen <wav>` or `radiobox say "..."`
- **AND** the orchestrator at `${RADIOBOX_ORCHESTRATOR_URL}` is unreachable
- **THEN** the laptop CLI exits non-zero with a clear error naming the URL it tried and a remedial hint (start the orchestrator container or override `RADIOBOX_ORCHESTRATOR_URL`)
- **AND** does not crash or stack-trace

### Requirement: Evaluation against a test corpus

The system SHALL provide an automated evaluation that runs a user-supplied corpus of WAV recordings against the intent pipeline and reports pass/fail per file plus aggregate accuracy. The corpus manifest SHALL map each WAV file to its expected tool call (tool name and key entity argument).

#### Scenario: Eval runs the corpus and reports results

- **WHEN** the operator runs the eval against a populated corpus
- **THEN** the system reports total pass rate, per-tool pass rate, and the list of files whose emitted tool or entity did not match the manifest expectation

#### Scenario: heard_text divergence is flagged

- **WHEN** a corpus file specifies a ground-truth transcript and the model's emitted `heard_text` diverges substantially
- **THEN** the evaluation flags that file as a transcription mismatch, separately from tool/entity mismatches, so encoder quality is distinguishable from intent errors

#### Scenario: Empty or missing corpus is an explicit error

- **WHEN** the operator runs the eval but the corpus directory or manifest is absent
- **THEN** the system exits non-zero with a message pointing at the expected manifest path, rather than reporting "0 tests passed"

### Requirement: Tool schema is the single source of truth

The same function definitions bound to Gemma SHALL be exposed verbatim by the MCP server. The schemas live in a single module that both `radiobox-voice` (model side) and `radiobox-orchestrator` (MCP HTTP side at `GET /mcp/tools`) consume. The two consumers SHALL produce byte-identical JSON (after deterministic field ordering). The unified on-demand surface SHALL expose exactly one play tool for non-live audio: `play_audio(name, heard_text)`.

#### Scenario: A test asserts schema parity between voice bridge and MCP surface

- **WHEN** the test suite serialises tool definitions via the voice-bridge code path
- **AND** independently fetches `GET /mcp/tools` from a running orchestrator
- **THEN** the two JSON arrays compare equal (after deterministic field ordering)
- **AND** the test fails if a new tool, parameter, or description is added to one consumer and not the other

#### Scenario: The voice-bridge tool list contains play_audio and not the legacy on-demand tools

- **WHEN** the voice-bridge serialises tool definitions for Ollama
- **THEN** the resulting list includes a tool named `play_audio` with parameters `{ name: string, heard_text: string }`
- **AND** the list does NOT include a tool named `play_podcast` or `play_programme`

#### Scenario: Adding a tool surfaces in both places automatically

- **WHEN** a developer adds a new tool definition to the shared schema module
- **THEN** the voice bridge ships the new tool to Gemma without further code changes
- **AND** the MCP `GET /mcp/tools` endpoint includes it on the next orchestrator restart
- **AND** the contract tests fail until a corresponding `POST /mcp/tools/<name>` handler is implemented (forcing the developer to wire the handler before merging)

### Requirement: Stop utterances resolve source-independently while playback is active

The speech-understanding pipeline SHALL resolve audio that says "stop" to `playback_control` action `stop` regardless of whether the utterance is supplied by CLI upload or by wake-word capture, and regardless of whether resolver playback is currently active.

#### Scenario: CLI stop audio resolves to playback control

- **WHEN** the operator posts `sounds/stop.wav` to orchestrator `/listen` with source `cli`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator response reports `tool` equal to `playback_control`
- **AND** the response result includes action `stop`
- **AND** the result includes `heard_text` for diagnosis

#### Scenario: Wakeword-captured stop audio resolves to the same command

- **WHEN** the wakeword service captures a post-wake utterance saying "stop"
- **AND** posts the captured WAV to orchestrator `/listen` with source `wakeword`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator runs the same speech-understanding path as CLI audio
- **AND** the response resolves to `playback_control` action `stop`
- **AND** the source is treated as diagnostic metadata, not as a behavioral switch

### Requirement: Gemma exposes atomic timer tools

The orchestrator SHALL register seven atomic timer tools in the Gemma function-calling surface alongside the existing playback tools, defined in `radiobox-common::tool_schemas`:

- `start_timer(duration_secs: integer ≥ 1, heard_text: string)`
- `cancel_timer(heard_text: string)`
- `pause_timer(heard_text: string)`
- `resume_timer(heard_text: string)`
- `extend_timer(delta_secs: integer ≥ 1, heard_text: string)`
- `query_timer(heard_text: string)`
- `stop_everything(heard_text: string)`

Gemma SHALL convert natural-language duration phrases (e.g. "ten minutes", "twenty-five minute timer", "an hour and a half", "thirty seconds") to total integer seconds in `duration_secs` / `delta_secs` directly. The orchestrator SHALL trust the converted value; no further string parsing of duration words SHALL happen on the Rust side.

The system prompt SHALL include explicit examples for each tool plus disambiguation rules covering bare `stop` / `pause` / `resume` (which MUST route to `playback_control`, not the timer tools).

#### Scenario: Set-timer phrase reaches Gemma and produces a tool call

- **WHEN** the user says "set a 10 minute timer" via `/listen` or `/say`
- **THEN** Gemma transcribes the utterance and selects the `start_timer` tool
- **AND** Gemma populates `duration_secs: 600` and `heard_text: "set a 10 minute timer"`
- **AND** the orchestrator's `tool_call_to_command` parser produces `Command::StartTimer { duration_secs: 600, heard_text: ... }`

#### Scenario: Word-form duration is converted by Gemma

- **WHEN** the user says "set a twenty-five minute timer"
- **THEN** Gemma emits `start_timer(duration_secs=1500, heard_text="set a twenty-five minute timer")`
- **AND** the orchestrator dispatches a 25-minute (1500-second) timer

#### Scenario: Bare `stop` is NOT a timer tool

- **WHEN** the user says "stop" with no chime firing
- **THEN** Gemma selects `playback_control(action="stop")`, NOT `cancel_timer` or `stop_everything`
- **AND** the orchestrator dispatches the existing radio-stop behaviour

### Requirement: Orchestrator dispatches timer tool calls directly to TimerService

For each timer tool returned by Gemma, the orchestrator's `execute_voice_resolved_command` SHALL invoke the corresponding `TimerService` method (set / cancel / pause / resume / extend / snapshot) and return a JSON envelope carrying the canned-WAV filename or a Piper fallback phrase. No intermediate parser, classifier, or override layer SHALL sit between Gemma's tool choice and the `TimerService` call.

#### Scenario: Cancel-timer dispatch path

- **WHEN** Gemma emits `cancel_timer(heard_text="cancel the timer")` and a timer is running
- **THEN** the orchestrator calls `TimerService::cancel()` returning the prior `Timer`
- **AND** the response envelope has `tool: "cancel_timer"`, `result.command: "cancel_timer"`, `result.had_timer: true`, `result.canned_ack: "timer-cancelled.wav"`

#### Scenario: Cancel-timer with no running timer

- **WHEN** Gemma emits `cancel_timer` and no timer is running
- **THEN** the orchestrator calls `TimerService::cancel()` returning `None`
- **AND** the response envelope has `result.had_timer: false`, `result.canned_ack: "no-timer-running.wav"`

### Requirement: Chime context override on bare playback-stop while chime is firing

While a timer chime is actively playing, the orchestrator SHALL intercept `Command::PlaybackControl(Stop)` (the tool Gemma selects for bare "stop") at the top of `process_resolved_listen` and dispatch it as a chime silence instead of a radio stop. This SHALL be a single inline check keyed on `chime.is_active()`; outside chime context, bare `stop` SHALL retain its today-behaviour and stop radio playback.

This override exists because Gemma cannot observe runtime chime state. The orchestrator owns the state, so the orchestrator owns the override.

#### Scenario: Stop during chime silences only the chime

- **WHEN** a chime is playing
- **AND** Gemma resolves the user's "stop" to `playback_control(action="stop")`
- **THEN** the orchestrator detects `chime.is_active()` is true
- **AND** calls `chime.silence()` instead of `resolve::stop()`
- **AND** returns a response with `tool: "silence_chime"`
- **AND** the radio (if ducked) stays ducked until the chime task's restore step runs

#### Scenario: Stop with no chime stops the radio

- **WHEN** no chime is playing
- **AND** Gemma resolves the user's "stop" to `playback_control(action="stop")`
- **THEN** the orchestrator skips the chime override and dispatches the existing playback-stop path

### Requirement: Refusal-resistance is the prompt's responsibility, not a separate pre-parser

The orchestrator SHALL NOT carry a deterministic Rust pre-parser as a fallback for cases where Gemma refuses or selects the wrong tool. Refusal and tool-selection accuracy SHALL be addressed via the Gemma system prompt and (when needed) prompt-tuning. Per `feedback_no_overengineering`, a second dispatch path is rejected unless and until concrete refusal data justifies it.

The system prompt SHALL include a "NEVER refuse" instruction for timer-shaped utterances and explicit conversion examples for natural-language durations, so that the LLM has unambiguous guidance for the closed-form timer surface.

#### Scenario: Wrong tool from Gemma surfaces as a wrong action, not a deterministic miss

- **WHEN** Gemma misroutes "set a timer for 10 minutes" to `play_audio(name="set a timer for 10 minutes")` (hypothetical regression)
- **THEN** the orchestrator dispatches play_audio per the existing handler — no special timer-fallback wiring fires
- **AND** the operator's response is a prompt fix in `radiobox-voice/src/lib.rs::SYSTEM_PROMPT`, NOT a code change in the dispatch path

### Requirement: Closed-set commands skip gemma via ASR-first dispatch

The orchestrator's `/listen` handler SHALL, when `RADIOBOX_ASR_ENABLED=true`, run a three-step dispatch order:

1. **Transcribe**: send the WAV bytes to the ASR server (gRPC `radiobox.asr.v1.Asr/Transcribe`).
2. **Regex pre-parse**: pass the resulting transcript through `intent_regex::match_command`. If it returns `Some(Command)`, dispatch that command directly to the existing tool-execution machinery and return.
3. **Gemma fallback**: if the regex returns `None`, fall through to the existing audio-to-gemma path (or text-to-gemma per `RADIOBOX_ASR_FALLBACK`) using the original WAV.

When `RADIOBOX_ASR_ENABLED=false` (the default until rollout), the handler SHALL behave exactly as today (audio→gemma direct).

This requirement adds a NEW dispatch path; it does NOT replace or weaken the existing requirement that gemma's tool-selection accuracy is the prompt's responsibility (no Rust pre-parser as a fallback for gemma refusals). The directionality is strictly: `ASR transcript → regex → if no match → gemma`. The regex never sees gemma's output and gemma never sees the regex's output.

#### Scenario: ASR transcript matches a closed-set pattern, gemma is skipped

- **WHEN** the satellite POSTs `/listen` with a WAV saying "play radio four"
- **AND** `RADIOBOX_ASR_ENABLED=true`
- **AND** the ASR server returns transcript `"play radio four"`
- **AND** the regex matches the transcript to `Command::PlayLiveRadio(bbc_radio_fourfm)`
- **THEN** the orchestrator dispatches `play_live_radio` for `bbc_radio_fourfm` directly
- **AND** does NOT call Ollama gemma for this turn
- **AND** the response envelope's `tool` field equals `"play_live_radio"` and `result.station` equals `"bbc_radio_fourfm"`

#### Scenario: ASR transcript does not match the regex, gemma is invoked

- **WHEN** the satellite POSTs `/listen` with a WAV saying "find me something funny on radio 4 for the drive home"
- **AND** `RADIOBOX_ASR_ENABLED=true`
- **AND** the ASR server returns the transcript faithfully
- **AND** the regex returns `None` (no closed-set pattern matches)
- **THEN** the orchestrator falls back to the audio-to-gemma path with the original WAV
- **AND** dispatches whatever tool gemma returns
- **AND** the response envelope is shaped identically to the all-gemma path

#### Scenario: ASR is unreachable, gemma fallback is used transparently

- **WHEN** the satellite POSTs `/listen`
- **AND** `RADIOBOX_ASR_ENABLED=true`
- **AND** `RADIOBOX_ASR_FALLBACK=gemma_audio` (the default)
- **AND** the gRPC `Transcribe` call fails (timeout, connection refused, server returned error)
- **THEN** the orchestrator falls back to the audio-to-gemma path with the original WAV
- **AND** the response is identical to what the satellite would get with `RADIOBOX_ASR_ENABLED=false`
- **AND** an error counter or log entry records the ASR failure for diagnosis

#### Scenario: Bare "stop" via ASR-first dispatch

- **WHEN** the satellite POSTs `/listen` with a WAV saying "stop"
- **AND** `RADIOBOX_ASR_ENABLED=true`
- **AND** ASR returns `"stop"`
- **AND** the regex matches `Command::PlaybackControl(Stop)`
- **THEN** the orchestrator dispatches the existing playback-stop path
- **AND** the existing chime-context override (silence chime if a chime is active) still applies, because the override sits on the `Command::PlaybackControl(Stop)` dispatch path itself, not on the gemma path

#### Scenario: Timer phrases match the regex

- **WHEN** the satellite POSTs `/listen` with a WAV saying "set a 10 minute timer"
- **AND** ASR returns `"set a 10 minute timer"`
- **AND** the regex matches `Command::StartTimer { duration_secs: 600 }`
- **THEN** the orchestrator dispatches `start_timer` with `duration_secs=600` directly
- **AND** does NOT call gemma to convert "10 minute" to seconds — the regex does that conversion

### Requirement: Regex pre-parser does not misroute timer-shaped utterances to playback control

The regex pre-parser SHALL evaluate timer-specific patterns before bare playback-control patterns. Phrases like "stop the timer", "cancel the timer", "pause the timer" SHALL match the timer tools (`cancel_timer`, `pause_timer`), not `playback_control`.

The pre-parser SHALL include a unit-test corpus of adversarial phrases that probe the order-sensitivity:

- `"stop"` → `playback_control(stop)`
- `"stop the timer"` → `cancel_timer`
- `"stop everything"` → `stop_everything`
- `"pause"` → `playback_control(pause)`
- `"pause the timer"` → `pause_timer`

#### Scenario: Stop-the-timer matches cancel_timer, not playback_control

- **WHEN** the regex evaluates the transcript `"stop the timer"`
- **THEN** it returns `Some(Command::CancelTimer)`
- **AND** does NOT return `Some(Command::PlaybackControl(Stop))`

#### Scenario: Bare stop matches playback_control

- **WHEN** the regex evaluates the transcript `"stop"`
- **THEN** it returns `Some(Command::PlaybackControl(Stop))`
- **AND** does NOT return `Some(Command::CancelTimer)` or `Some(Command::StopEverything)`

### Requirement: ASR-first dispatch is observable per turn

The orchestrator SHALL emit telemetry that distinguishes the regex-fast-path from the gemma-fallback path on every `/listen` turn. Specifically:

- A `voice.asr` span SHALL be emitted on every `/listen` when `RADIOBOX_ASR_ENABLED=true`, capturing the gRPC `Transcribe` round-trip duration and success boolean.
- A `voice.regex_match` span SHALL be emitted on every `/listen` after `voice.asr` succeeds, with `attrs.matched: bool` and `attrs.tool: <tool_name|"none">`.
- The existing `voice.intent` span SHALL continue to be emitted only on the gemma path — the regex-fast-path SHALL NOT emit `voice.intent`.

This makes "fast path vs fallback path" visible in the existing waterfall report without operator effort.

#### Scenario: Fast path emits asr + regex_match + no intent

- **WHEN** a `/listen` turn matches the regex
- **THEN** the orchestrator emits exactly one `voice.asr` span and exactly one `voice.regex_match` span with `attrs.matched=true`
- **AND** does NOT emit a `voice.intent` span for that turn

#### Scenario: Fallback path emits asr + regex_match + intent

- **WHEN** a `/listen` turn fails to match the regex
- **THEN** the orchestrator emits `voice.asr`, `voice.regex_match` with `attrs.matched=false`, AND `voice.intent` (the gemma round-trip)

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

### Requirement: LLM intent prompt and tool list are assembled from per-skill registrations

The orchestrator SHALL construct the system prompt and tool list sent to the *aggregator* intent LLM call by concatenating per-skill prompt fragments and unioning per-skill tool subsets registered through the skills router, rather than reading them from a single global constant or function. This requirement documents the structural contract introduced by roadmap slice S2.5 and refined by S3 — per-skill ownership of prompt fragments and tool subsets is the prerequisite for the prompt diet and for per-skill scoped LLM calls.

Slice "skill-claim-router-weather-spike" added a second path: a skill that is selected via the skill-picker (or that claims directly) MAY make its own LLM call with a system prompt and tool list scoped to that skill alone. When a skill takes that path, the aggregator's assembled prompt and tool list are NOT sent to the model for that turn. The skill-picker LLM call itself sees neither the aggregator prompt nor any tool schemas; it sees only skill identifiers and one-line descriptions (see the `skill-routing` capability).

Slice "scoped-dispatch-bbc-timer-shopping" extends scoped dispatch from one skill (weather) to four (weather, bbc, timer, shopping_list). The scoped-prompt-construction discipline introduced by weather SHALL apply uniformly across all picker-advertised skills: a scoped prompt is the skill's own `system_prompt_fragment` plus the universal preamble (`heard_text` contract + wake-phrase rule). Cross-skill rules (bare-verb disambiguation, "timer keyword required for *_timer tools", refuse-on-out-of-scope) SHALL NOT appear in scoped prompts — they live in the aggregator's `SHARED_FOOTER` and are read only on the aggregator-fallthrough path. See the `skill-routing` capability's "Scoped skill prompts omit cross-skill disambiguation rules" requirement for the testable contract.

The aggregator's prompt and tool union SHALL include the prompt fragments and tool subsets of every picker-advertised skill, regardless of whether those skills also ship scoped dispatch. This is the audio-only / picker-failure safety net (see `skill-routing` capability's "Aggregator tool union includes every picker-advertised skill's tools" requirement).

The shared header (preamble + `heard_text` contract + wake-phrase rule) MAY remain in the aggregator and MAY also be embedded in a skill's scoped prompt where the skill judges it relevant. Per-tool rules SHALL live in the skill that owns the corresponding tool.

#### Scenario: Aggregator assembly remains per-skill registered

- **WHEN** the orchestrator boots and the aggregator skill is constructed from the registered skill list
- **THEN** the aggregator's system prompt is the concatenation of registered skills' prompt fragments (in registration order)
- **AND** the aggregator's tool list is the union of registered skills' tool subsets

#### Scenario: A scoped skill call does not invoke the aggregator assembly

- **WHEN** a skill (e.g. weather, bbc, timer, shopping_list) handles a turn through its own scoped LLM call
- **THEN** no LLM call is issued using the aggregator's assembled prompt or tool list for that turn

#### Scenario: Scoped skill tool list is a subset of the registered union

- **WHEN** any skill makes its scoped LLM call
- **THEN** the tool list sent to the model is a subset of the registered tools whose owning skill is that skill
- **AND** it contains no tool registered under a different skill

#### Scenario: Per-skill tool ownership is exclusive

- **WHEN** the aggregator collects tool subsets from every registered skill
- **THEN** each tool name in the assembled list is contributed by exactly one skill (no duplicates, no orphan globals)

#### Scenario: Global SYSTEM_PROMPT and tool_definitions remain absent

- **WHEN** the codebase is searched after this slice lands
- **THEN** there is no module-level `SYSTEM_PROMPT` constant in `radiobox-voice` and no `tool_definitions()` function in `radiobox-common` that returns the union of all tool schemas

#### Scenario: Every picker-advertised skill has both a scoped prompt and an aggregator registration

- **WHEN** the orchestrator boots and the picker-advertised set is `[weather, bbc, timer, shopping_list]`
- **THEN** each of those skills owns a non-empty `<SKILL>_SCOPED_SYSTEM_PROMPT` constant containing only that skill's per-skill fragment plus the universal preamble
- **AND** each of those skills' `system_prompt_fragment()` is included in the aggregator's assembled system prompt
- **AND** each of those skills' `tool_subset()` is included in the aggregator's assembled tool union

### Requirement: Playback control action vocabulary covers the full runtime enum

The `playback_control` tool schema's `action` enum SHALL include all seven wire values the runtime `PlaybackAction` enum accepts (snake_case names from its `#[serde(rename_all = "snake_case")]`): `pause`, `resume`, `stop`, `volume_up`, `volume_down`, `next`, `previous`. The intent parser SHALL emit any of these seven values when the corresponding utterance is recognised. The prompt fragment for `PlaybackControlSkill` SHALL list human trigger phrases for each value (e.g. "turn it up" / "louder" → `volume_up`; "turn it down" / "quieter" → `volume_down`; "skip" / "next" → `next`; "go back" / "previous" → `previous`).

#### Scenario: Louder utterance produces playback_control(action="volume_up")

- **WHEN** the user utters "louder" or "turn it up"
- **THEN** the parser emits `playback_control` with `action: "volume_up"`
- **AND** the orchestrator's dispatch path routes to the runtime `PlaybackAction::VolumeUp` handler

#### Scenario: Next utterance produces playback_control(action="next")

- **WHEN** the user utters "next" or "skip"
- **THEN** the parser emits `playback_control` with `action: "next"`
- **AND** the orchestrator's dispatch path routes to the runtime next-track handler

#### Scenario: Previous utterance produces playback_control(action="previous")

- **WHEN** the user utters "previous" or "go back"
- **THEN** the parser emits `playback_control` with `action: "previous"`

#### Scenario: Quieter utterance produces playback_control(action="volume_down")

- **WHEN** the user utters "quieter" or "turn it down"
- **THEN** the parser emits `playback_control` with `action: "volume_down"`

#### Scenario: Schema enum matches the runtime enum

- **WHEN** the `playback_control` tool schema is inspected
- **THEN** the `action` field's `enum` list equals `["pause","resume","stop","volume_up","volume_down","next","previous"]` in some order
- **AND** every value in that enum deserialises to a `PlaybackAction` runtime variant via the existing snake_case `serde` rename

### Requirement: Aggregator footer carries the cross-skill disambiguation rules

The aggregator's `SHARED_FOOTER` SHALL carry the cross-skill bare-verb disambiguation rules (`bare stop → playback_control(stop)`, `bare pause → playback_control(pause)`, `bare resume → playback_control(resume)`, `timer keyword required for *_timer tools`), the `heard_text` contract, and the wake-phrase rule. The footer SHALL NOT carry a refuse-on-out-of-scope rule; slice S3 removed it as a prompt-side change (it was linked to a silent prose-refusal failure mode and the wakeword satellite already suppresses empty / prose-only responses).

#### Scenario: Aggregator footer carries the cross-skill bare-stop / bare-pause rules

- **WHEN** the assembled system prompt is rendered
- **THEN** the SHARED_FOOTER section contains the rules "bare 'stop' → `playback_control(stop)`", "bare 'pause' → `playback_control(pause)`", "bare 'resume' → `playback_control(resume)`", and "the word 'timer' MUST appear for any *_timer tool"

#### Scenario: Aggregator footer does not carry an out-of-scope refusal rule

- **WHEN** the assembled `SHARED_FOOTER` is inspected
- **THEN** it contains no instruction asking the model to "refuse" requests "clearly outside the supported tools"
- **AND** out-of-scope utterances surface as `tool: null` activations rows rather than prose refusals

