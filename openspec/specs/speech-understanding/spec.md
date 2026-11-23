# speech-understanding Specification

## Purpose
TBD - created by archiving change radiobox-voice-gemma4. Update Purpose after archive.

## Requirements

### Requirement: Intent recognition from utterances

The system SHALL interpret a user utterance — supplied as either a text string, a WAV audio file uploaded by the CLI, or a WAV captured by the on-device wakeword service after a wake event — and emit a single structured command drawn from the supported BBC audio operations and timer/shopping/weather/Spotify tool set. The pipeline SHALL produce identical envelopes regardless of utterance source, except that `source=wakeword` captures pass through the wake-phrase strip and the empty-transcript late-boop short-circuit; otherwise the source is a diagnostic, not a behavioural switch.

For WAV-bearing inputs (`/listen` from CLI or wakeword), the system SHALL transcribe the WAV via the ASR server before any LLM invocation; the LLM sees only the (wake-phrase-stripped) transcript text. For text inputs (`/say`), the text is used verbatim. In both cases, the LLM call is text-only — `content` is always a JSON string and never a multimodal content array.

#### Scenario: Text utterance requesting a live station

- **WHEN** the user runs `radiobox say "play Radio 4"`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`

#### Scenario: Audio utterance requesting a curated podcast

- **WHEN** the user runs `radiobox listen sounds/play-desert-island-discs.wav` and the audio says "Play Desert Island Discs"
- **AND** the ASR server transcribes the WAV to "play desert island discs"
- **THEN** the system produces a `play_audio` command whose `name` argument matches "Desert Island Discs" (case-insensitive)
- **AND** the command resolves to the canonical Desert Island Discs programme
- **AND** the outbound LLM chat request, if invoked, carries text-only content

#### Scenario: Audio utterance requesting a non-curated brand

- **WHEN** the user utters "play the kitchen cabinet" (transcribed by ASR)
- **THEN** the system produces a `play_audio` command whose `name` argument is "the kitchen cabinet"
- **AND** the command does NOT default to a curated catalog brand whose name partially overlaps the utterance

#### Scenario: Wake-word-captured utterance requesting a live station

- **WHEN** the wakeword service detects a wake word and captures audio saying "play Radio 4"
- **AND** posts the captured WAV to `/listen` with `source=wakeword`
- **AND** ASR transcribes the WAV
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`
- **AND** the command's envelope shape is identical to the CLI-uploaded WAV path

#### Scenario: Playback control utterance

- **WHEN** the user runs `radiobox say "pause"` (or supplies audio saying "pause" via either CLI or wakeword)
- **THEN** the system produces a `playback_control` command with action `pause`

#### Scenario: Conversational wrapping is ignored

- **WHEN** the user utters "Can you put on BBC Radio 4 please"
- **THEN** the system produces a `play_live_radio` command with station resolved to `bbc_radio_fourfm`, treating "can you" / "please" as conversational padding

### Requirement: Entity resolution to canonical IDs

The system SHALL resolve human-readable entity names emitted by the model (e.g. "Radio 4", "Desert Island Discs") to the canonical IDs used by the orchestrator and existing `radiobox-common` mappings, except on-demand programme names, which the voice side passes through unchanged for the resolver's Tier 1 catalog to resolve (see "Podcast name matches existing mapping"). Resolution MUST be case-insensitive and tolerate alias variants.

#### Scenario: Station alias resolves correctly

- **WHEN** the model emits station `"Radio Four"` or `"BBC Radio 4"` or `"radio 4"`
- **THEN** the resolver produces canonical ID `bbc_radio_fourfm`

#### Scenario: Podcast name matches existing mapping

- **WHEN** the model emits `play_audio` with name `"In Our Time"`
- **THEN** the voice-side resolution passes the name through unchanged as on-demand audio, with no local `radiobox-common` lookup
- **AND** the resolver service's Tier 1 catalog (see the `podcasts` capability) resolves it to the canonical In Our Time programme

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
- **AND** the laptop CLI prints `heard_text` and the playback result identically to the audio path (neither path prints the tool name)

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

The same function definitions bound to Gemma SHALL be exposed verbatim by the MCP server. The schemas live in a single module that both `radiobox-voice` (model side) and `radiobox-orchestrator` (MCP HTTP side at `GET /mcp/tools`) consume. For every tool it advertises, the MCP server SHALL serve JSON byte-identical (after deterministic field ordering) to the shared module's definition of that tool — it filters the shared schemas, it never restates them. `GET /mcp/tools` SHALL advertise exactly the tools that have an MCP handler, which MAY be a proper subset of the tool union the voice bridge binds to Gemma; a tool the orchestrator cannot run SHALL NOT be advertised. The unified on-demand surface SHALL expose exactly one play tool for non-live audio: `play_audio(name, heard_text, episode?)`, and one listing tool: `list_episodes(name, heard_text)` for "what episodes of X are there" / "what X episodes haven't I heard" questions, which never plays. The optional `episode` argument names WHICH episode of the programme to play and SHALL be extracted by the same rule as `play_spotify.episode`: the selector token verbatim, stripped of the filler words "the", "episode" and "one" ("play the previous More or Less" → `name = "More or Less", episode = "previous"`; "play last Saturday's More or Less" → `episode = "last saturday"`; "More or Less from yesterday" → `episode = "yesterday"`), and left unset for a plain programme request. A topic phrase ("play the More or Less about card shuffles" → `name = "More or Less", episode = "about card shuffles"`; "the one with the seagulls" → `episode = "with the seagulls"`) SHALL be passed through as the selector verbatim, with the programme name left out of it. The scoped BBC extraction and the aggregator path SHALL apply the same rule.

#### Scenario: A test asserts schema parity between voice bridge and MCP surface

- **WHEN** the test suite serialises tool definitions via the voice-bridge code path
- **AND** independently fetches `GET /mcp/tools` from a running orchestrator
- **THEN** the fetched array compares equal (after deterministic field ordering) to the voice-bridge array filtered to the tools with an MCP handler
- **AND** the test fails if a parameter or description is added to one consumer and not the other, or if a tool the MCP surface advertises differs in any byte from the shared module's definition

#### Scenario: The voice-bridge tool list contains play_audio and not the legacy on-demand tools

- **WHEN** the voice-bridge serialises tool definitions for Ollama
- **THEN** the resulting list includes a tool named `play_audio` with parameters `{ name: string, heard_text: string, episode?: string }`
- **AND** the list does NOT include a tool named `play_podcast` or `play_programme`

#### Scenario: The episode selector is extracted verbatim and stripped of filler

- **WHEN** the user says "play the previous More or Less" (or "play the one before More or Less", "play last Saturday's More or Less", "play More or Less from yesterday")
- **THEN** the system produces a `play_audio` command whose `name` matches "More or Less" (case-insensitive) and whose `episode` is `previous` (respectively `before`, `last saturday`, `yesterday`)
- **AND** "play More or Less" alone produces `play_audio` with `episode` unset

#### Scenario: A topic phrase is passed through as the selector

- **WHEN** the user says "play the More or Less about card shuffles" (or "play the More or Less episode with the seagulls")
- **THEN** the system produces `play_audio` with `name` matching "More or Less" and `episode` of `about card shuffles` (respectively `with the seagulls`)
- **AND** the programme name does not appear in `episode`

#### Scenario: A listing question produces list_episodes, not play_audio

- **WHEN** the user says "what other More or Less episodes are there?" (or "what More or Less episodes haven't I heard?")
- **THEN** the system produces `list_episodes` with `name` matching "More or Less"
- **AND** it does NOT produce `play_audio`

#### Scenario: Adding a tool surfaces in both places automatically

- **WHEN** a developer adds a new tool definition to the shared schema module
- **THEN** the voice bridge ships the new tool to Gemma without further code changes
- **AND** the MCP `GET /mcp/tools` endpoint includes it only once a corresponding `POST /mcp/tools/<name>` handler is wired and the tool is added to the orchestrator's handled-tool list
- **AND** the parity test fails if a handled tool is missing from the advertised list, or if an advertised tool has no handler

### Requirement: Stop utterances resolve source-independently while playback is active

The speech-understanding pipeline SHALL resolve audio that says "stop" to `playback_control` action `stop` regardless of whether the utterance is supplied by CLI upload or by wake-word capture, and regardless of whether resolver playback is currently active.

#### Scenario: CLI stop audio resolves to playback control

- **WHEN** the operator posts `sounds/stop.wav` to orchestrator `/listen` with source `cli`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator response reports `tool` equal to `playback_control`
- **AND** the response result includes action `stop`
- **AND** the result includes `heard_text` for diagnosis

#### Scenario: Wakeword-captured stop audio resolves to the same command

- **WHEN** the wakeword service captures a post-wake utterance saying "stop" (the WAV includes the wake-phrase preroll)
- **AND** posts the captured WAV to orchestrator `/listen` with source `wakeword`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator strips the wake phrase from the ASR transcript (the `source=wakeword` step in "Wake-phrase strip before LLM invocation") and routes the remaining transcript through the same speech-understanding path as CLI audio
- **AND** the response resolves to `playback_control` action `stop`
- **AND** apart from the wakeword-only wake-phrase strip and its empty-transcript late-boop short-circuit, the source does not change how the command is resolved

### Requirement: Gemma exposes atomic timer tools

The orchestrator SHALL register seven atomic timer tools in the Gemma function-calling surface alongside the existing playback tools, defined in `radiobox-common::tool_schemas`:

- `start_timer(duration_secs: integer ≥ 1, heard_text: string)`
- `cancel_timer(heard_text: string)`
- `pause_timer(heard_text: string)`
- `resume_timer(heard_text: string)`
- `extend_timer(delta_secs: integer ≥ 1, heard_text: string)`
- `query_timer(heard_text: string)`
- `stop_everything(heard_text: string)`

Gemma SHALL convert natural-language duration phrases (e.g. "ten minutes", "twenty-five minute timer", "an hour and a half", "thirty seconds") that reach it to total integer seconds in `duration_secs` / `delta_secs` directly. The orchestrator SHALL trust the converted value. A phrase the timer skill's regex claims SHALL be converted by the shared Rust duration parser before any LLM call, and Gemma is not called for it.

The system prompt SHALL include explicit examples for each tool plus disambiguation rules covering bare `stop` / `pause` / `resume` (which MUST route to `playback_control`, not the timer tools).

#### Scenario: Set-timer phrase reaches Gemma and produces a tool call

- **WHEN** the user asks for a timer in words the timer skill's regex does not claim (for example "I need a timer for ten minutes") via `/listen` or `/say`
- **THEN** ASR transcribes the utterance and the transcript text (never the audio) reaches Gemma, which selects the `start_timer` tool
- **AND** Gemma populates `duration_secs: 600` and `heard_text` with the transcript
- **AND** the orchestrator's `tool_call_to_command` parser produces `StartTimer { duration_secs: 600 }`
- **AND** a phrase the regex does claim, such as "set a 10 minute timer", is dispatched without calling Gemma (see "Timer phrases match the regex")

#### Scenario: Word-form duration is converted by Gemma

- **WHEN** the user asks for a timer with a word-form duration in a phrasing the timer skill's regex does not claim (for example "I need a twenty-five minute timer")
- **THEN** Gemma, given the transcript text, emits `start_timer(duration_secs=1500, heard_text=...)`
- **AND** the orchestrator dispatches a 25-minute (1500-second) timer
- **AND** when the regex does claim the phrase (for example "set a twenty-five minute timer"), the shared Rust duration parser converts "twenty-five minute" to 1500 seconds and Gemma is not called; the dispatched timer is the same

#### Scenario: Bare `stop` is NOT a timer tool

- **WHEN** the user says "stop" with no chime firing
- **THEN** `playback_control` claims it by regex with `action="stop"`, before any LLM call; neither `cancel_timer` nor `stop_everything` is selected
- **AND** the orchestrator dispatches the existing radio-stop behaviour

### Requirement: Orchestrator dispatches timer tool calls directly to TimerService

For each timer tool returned by Gemma, the orchestrator's `execute_voice_resolved_command` SHALL invoke the corresponding `TimerService` method (set / cancel / pause / resume / extend / snapshot) and return a JSON envelope; the spoken acknowledgement (a canned WAV, or a Piper fallback phrase) SHALL go through the confirmation seam (`POST /play-canned/<id>` to the satellite) rather than being carried in the envelope. No intermediate parser, classifier, or override layer SHALL sit between Gemma's tool choice and the `TimerService` call.

#### Scenario: Cancel-timer dispatch path

- **WHEN** `cancel_timer` is resolved for "cancel the timer" (by the timer skill's regex or by Gemma's tool call) and a timer is running
- **THEN** the orchestrator calls `TimerService::cancel()` addressing the most recently set timer and receives the prior `Timer`
- **AND** the response envelope has `tool: "cancel_timer"`, `result.command: "cancel_timer"`, `result.had_timer: true`, `result.state: "cancelled"`
- **AND** the `timer-cancelled` canned acknowledgement is played through the confirmation seam (`POST /play-canned/timer-cancelled` to the satellite); the envelope carries no `canned_ack` field

#### Scenario: Cancel-timer with no running timer

- **WHEN** `cancel_timer` is resolved, no timer is running, and no timer chime is ringing
- **THEN** the orchestrator calls `TimerService::cancel()` and receives `None`
- **AND** the response envelope has `result.had_timer: false`, `result.state: "no_timer"`
- **AND** the `no-timer-running` canned acknowledgement is played through the confirmation seam (`POST /play-canned/no-timer-running` to the satellite); the envelope carries no `canned_ack` field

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

The orchestrator's `/listen` handler SHALL run a two-step dispatch order on every turn:

1. **Transcribe**: send the WAV bytes to the ASR server (gRPC `radiobox.asr.v1.Asr/Transcribe`). ASR is mandatory — see "ASR is mandatory on /listen".
2. **Route**: pass the resulting (wake-phrase-stripped) transcript to the skills router. The router walks registered skills in order; each skill's `try_dispatch` runs any internal regex pre-parser and, when needed, its own scoped LLM call against the transcript. The BBC aggregator LLM fallthrough is the final stop and likewise receives only the transcript.

There SHALL NOT be an audio fallback path. The LLM never receives WAV bytes regardless of whether the regex pre-parser matched, whether ASR succeeded with low confidence, or whether the scoped LLM call returned `NoToolCall`.

The directionality is strictly: `WAV → ASR → text → router → (regex | scoped LLM | aggregator LLM)`. The regex never sees LLM output and the LLM never sees raw audio.

#### Scenario: ASR transcript matches a closed-set pattern, gemma is skipped

- **WHEN** the satellite POSTs `/listen` with a WAV saying "play radio four"
- **AND** the ASR server returns transcript `"play radio four"`
- **AND** a skill's regex matches the transcript to a `Command::PlayLiveRadio(bbc_radio_fourfm)`
- **THEN** the orchestrator dispatches `play_live_radio` for `bbc_radio_fourfm` directly
- **AND** does NOT call Ollama gemma for this turn
- **AND** the response envelope's `tool` field equals `"play_live_radio"` and `result.station_id` equals `"bbc_radio_fourfm"`

#### Scenario: ASR transcript does not match the regex, gemma is invoked with text only

- **WHEN** the satellite POSTs `/listen` with a WAV saying "find me something funny on radio 4 for the drive home"
- **AND** the ASR server returns the transcript faithfully
- **AND** no skill's regex matches
- **THEN** the orchestrator falls back to the aggregator LLM fallthrough with the transcript as a JSON string
- **AND** the outbound chat request body contains no `input_audio` content part
- **AND** dispatches whatever tool the LLM returns
- **AND** the response envelope is shaped identically to the regex-matched path

### Requirement: The ASR fast path retries once on a deadline miss

When the `Transcribe` call fails because the fast-path deadline expired, the orchestrator SHALL issue exactly ONE further `Transcribe` call with the same `RADIOBOX_ASR_TIMEOUT_MS` budget before applying `RADIOBOX_ASR_FALLBACK`. It SHALL NOT make a third attempt, and it SHALL NOT retry any other failure — a connection refusal, a non-deadline server error, or a malformed response falls through to the fallback immediately.

A deadline miss SHALL be recognised regardless of which side of the RPC enforced it. The client bounds the call locally AND sends a `grpc-timeout` header of the same duration, so one physical timeout surfaces either as a client-side timeout or as a server-side cancellation; both SHALL be treated as the same condition. Recognising only one of them would leave the more common face unretried.

The retry exists because ASR and the intent LLM share one host: while a model is being loaded, transcription stalls pre-compute long enough to blow the deadline and then completes correctly a fraction of a second later. The retry converts that class of failure from a dead turn into a slightly slower successful one. The cost falls only on a genuinely failing ASR, which now takes two budgets rather than one before the spoken error.

#### Scenario: A stalled transcription is rescued by the retry

- **WHEN** the satellite POSTs `/listen`
- **AND** the first `Transcribe` call exceeds `RADIOBOX_ASR_TIMEOUT_MS` because the shared host is loading another model
- **AND** the second call returns a transcript within the budget
- **THEN** the turn proceeds and routes on that transcript exactly as an un-retried turn would
- **AND** no error TTS is spoken and no 5xx is returned
- **AND** the `voice.asr` span records that a retry occurred (see the `latency-observability` capability)

#### Scenario: A non-deadline failure is not retried

- **WHEN** the satellite POSTs `/listen`
- **AND** the `Transcribe` call fails with a connection refusal rather than a deadline miss
- **THEN** the orchestrator makes exactly one `Transcribe` call
- **AND** applies `RADIOBOX_ASR_FALLBACK` without a second attempt

#### Scenario: ASR is unreachable under the error fallback

- **WHEN** the satellite POSTs `/listen`
- **AND** the gRPC `Transcribe` call fails (timeout, connection refused, server returned error), and any permitted retry has also failed
- **AND** `RADIOBOX_ASR_FALLBACK=error` (the default for production hosts)
- **THEN** the orchestrator emits the error TTS per the "ASR unreachable surfaces as error TTS" requirement
- **AND** returns 5xx
- **AND** does NOT invoke the LLM with placeholder text or audio

#### Scenario: ASR is unreachable under the gemma_text fallback

- **WHEN** the satellite POSTs `/listen`
- **AND** the gRPC `Transcribe` call fails, and any permitted retry has also failed
- **AND** `RADIOBOX_ASR_FALLBACK=gemma_text` (opt-in, primarily for tests)
- **THEN** the orchestrator invokes the LLM with placeholder text `"audio transcription unavailable"` and no audio
- **AND** an error counter or log entry records the ASR failure for diagnosis

#### Scenario: Bare "stop" via ASR-first dispatch

- **WHEN** the satellite POSTs `/listen` with a WAV saying "stop"
- **AND** ASR returns `"stop"`
- **AND** the regex matches `Command::PlaybackControl(Stop)`
- **THEN** the orchestrator dispatches the existing playback-stop path
- **AND** the existing chime-context override (silence chime if a chime is active) still applies

#### Scenario: Timer phrases match the regex

- **WHEN** the satellite POSTs `/listen` with a WAV saying "set a 10 minute timer"
- **AND** ASR returns `"set a 10 minute timer"`
- **AND** the regex matches `Command::StartTimer { duration_secs: 600 }`
- **THEN** the orchestrator dispatches `start_timer` with `duration_secs=600` directly
- **AND** does NOT call gemma to convert "10 minute" to seconds

### Requirement: Voice intent LLM input is text-only

The voice intent LLM call (`radiobox_voice::ollama::chat`) SHALL send the user message as a JSON string (`content: "<text>"`), never as a multimodal content array. The implementation SHALL NOT serialise any `input_audio` content part, and the `radiobox_voice::types::Input` value passed to `chat` SHALL be a text-only structure (no `audio: Option<Vec<u8>>` field).

This requirement makes the text-only contract enforceable at the type-system layer, not just at the call sites. Callers that previously paired a transcript with a WAV (the four scoped skills — timer, weather, bbc, shopping_list — plus the BBC aggregator LLM fallthrough and the play_spotify dispatch) SHALL pass only the transcript.

#### Scenario: Scoped-skill dispatch sends a text-only chat message

- **WHEN** a scoped skill (e.g. `TimerSkill::dispatch`) is invoked with a transcript "set a 12 second timer" via `/listen` (post-ASR)
- **THEN** the outbound POST to Ollama's native `/api/chat` has `messages[1].content` as a JSON string equal to `"set a 12 second timer"`
- **AND** the request body contains no `input_audio` content part

#### Scenario: Aggregator LLM fallthrough sends a text-only chat message

- **WHEN** the BBC aggregator's `llm_fallthrough` path is reached with a transcript and the prior WAV bytes available in memory
- **THEN** the outbound chat request still serialises `content` as a JSON string with no audio part
- **AND** the WAV bytes are not base64-encoded into the request body

### Requirement: ASR is mandatory on /listen

The orchestrator's `/listen` handler SHALL transcribe every incoming WAV via the ASR server before routing. There SHALL NOT be an `asr_enabled=false` mode that ships the WAV to the LLM without transcription. The `RADIOBOX_ASR_ENABLED` environment variable SHALL be removed; the orchestrator SHALL refuse to start if `RADIOBOX_ASR_URL` is unset.

The `AsrOutcome` discriminant SHALL NOT include a `FallThroughAudio` variant; the `AsrFallback` config enum SHALL NOT include a `GemmaAudio` variant.

The remaining ASR-failure modes are configurable via `RADIOBOX_ASR_FALLBACK`:

- `error` (default for all hosts): ASR-unreachable returns 5xx and triggers an error TTS (see "ASR unreachable surfaces as error TTS").
- `gemma_text`: ASR-unreachable invokes the LLM with a placeholder text (`"audio transcription unavailable"`) so the router still runs. Retained as an opt-in for tests.

#### Scenario: /listen with no ASR URL fails fast at boot

- **WHEN** the orchestrator process starts with `RADIOBOX_ASR_URL` unset
- **THEN** the process exits with a non-zero status and a config error referencing `RADIOBOX_ASR_URL`
- **AND** does NOT begin serving HTTP

#### Scenario: /listen always invokes ASR on a wake-captured WAV

- **WHEN** the satellite POSTs `/listen` with a wake-captured WAV
- **AND** the ASR server is reachable
- **THEN** the orchestrator calls the ASR server's `Transcribe` RPC before invoking any LLM call
- **AND** the resulting transcript (post wake-phrase strip) is the only utterance text that reaches the LLM or the skill router

### Requirement: ASR unreachable surfaces as error TTS

When `try_asr_fast_path` returns `ServeError` under `RADIOBOX_ASR_FALLBACK=error`, the orchestrator SHALL:

1. Record the activation with `Outcome::Error` and `error = "asr unavailable"`.
2. Speak an error TTS through the existing Piper TTS path. The phrase SHALL be a short apology that prompts the user to retry (the canonical phrase is "Sorry, I couldn't hear you. Please try again in a moment." — exact wording MAY be tuned during implementation).
3. Return a 5xx HTTP response to the satellite for diagnostics.

The error TTS SHALL NOT bake a new canned-ack asset; it SHALL use Piper synthesis because this is a low-frequency path.

#### Scenario: ASR server unreachable triggers Piper error TTS and 5xx

- **WHEN** the satellite POSTs `/listen` with a WAV
- **AND** the gRPC `Transcribe` call fails (connection refused, timeout, or server returns an error)
- **AND** `RADIOBOX_ASR_FALLBACK=error`
- **THEN** the orchestrator emits a Piper-synthesised TTS apology asking the user to retry
- **AND** the activation is recorded with `outcome=error` and `error="asr unavailable"`
- **AND** the HTTP response status is 5xx
- **AND** no LLM call is made for this turn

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

For `source=wakeword`, the orchestrator SHALL try three passes in order, taking the first one that matches:

1. **Fuzzy wake-prefix table pass.** A fixed, explicit data table of known ASR mis-renderings of the wake phrase as ordinary content words (e.g. Whisper hearing "hey jarvis" as "my job is", "great jarvis", "your job is", "the day job is", "good job", "job is", "javas", "javis"). Each table entry is an ordered sequence of normalized (lowercased, punctuation-stripped) word tokens, and every entry's first word is unique across the table so match order never matters. A match SHALL be **start-anchored**: the first token of the transcript (tolerating leading whitespace and a leading dash, matching the same dialogue-mode tolerance as the regex pass) must equal the entry's first word, and so on for the full entry length. A table word appearing anywhere other than the transcript's start SHALL NOT strip. No table entry SHALL be shaped as a content-verb followed by an open-ended name (e.g. "play jarvis `<anything>`") — a `play jarvis` entry was evaluated and rejected because it stripped the legitimate command "play jarvis cocker" (an artist name) down to "cocker"; that ASR rendering (`play jarvis resume.`, from the medium.en bench) is therefore NOT covered by the table and continues to reach the LLM unstripped, same as before this change. This pass exists because ASR mis-renderings of the wake phrase are not always shaped like "hey" + a `j`-word — they can be ordinary, unrelated words that the regex pass (described below) either misses entirely or, worse, partially matches in a way that corrupts the remaining command (e.g. the regex's `my` + j-word alternation partially matches "my **job**" inside "my job is resume.", leaving the poisoned remainder "is resume." — the fuzzy table's "my job is" entry consumes the whole prefix instead, leaving the clean "resume."). For this reason the fuzzy pass SHALL be tried BEFORE the regex pass.
2. **Regex pass**, unchanged from prior behaviour: see below.
3. **Wake-only-utterance pass** (last resort, tried only when both passes above missed). A transcript of **three words or fewer whose LAST word starts with `j`, with nothing but punctuation after it**, SHALL be treated as the wake phrase alone (`StrippedEmpty`). Passes 1 and 2 both work forwards — they must recognise what came BEFORE the j-word — and Whisper, given the ~700 ms of audio a wake-phrase-only capture contains, invents that leading word freely: "happy jarvis", "stay jarvis", "i'm dave jarvis" were all observed for a plain "hey jarvis", on the dev VM and in prod on the AEC-equipped XVF3800 alike (4 turns in 7 days of prod, 2026-07-24→31). Enumerating the inventions is unbounded; the SHAPE is stable, so this pass matches on shape instead. Its false-positive radius is bounded three ways: the wake-source gate (the detector demonstrably fired, and the satellite's preroll guarantees the audio opened with the wake phrase, so a trailing j-word in that window IS the wake phrase); the word budget; and the end-of-utterance guard — nothing may follow the j-word, which is the same guard this capability's fuzzy table cites when rejecting a `play jarvis <anything>` entry, and which keeps "play jarvis cocker" intact. The residual edge is a bare two-word request ending in the name ("play jarvis"), which becomes a wake-only short-circuit; seven days of prod contained no such request, and the re-prompt window behind the resulting boop (capability `wake-word-loop`) asks the user again rather than dropping the turn, which is what makes the trade acceptable. The orchestrator SHALL log `wake.strip_wake_only_utterance` at INFO with the transcript when this pass fires. This pass SHALL NOT apply to `source=follow_up`, for the same reason the fuzzy table does not.

The fuzzy table pass SHALL NOT apply to `source=follow_up` — follow-up transcripts have no preroll guarantee that a wake phrase precedes the command (a real follow-up utterance could legitimately begin with a table word like "great" or "good"), so `source=follow_up` continues to use only its own separate, fixed, conservative regex (requiring an explicit hey/hi/ok/okay/ay/may/my prefix before a j-word) — unaffected and unchanged by this requirement.

The regex pass SHALL be implemented as a case-insensitive regex applied with **find-last-match** semantics: the orchestrator runs the pattern across the full transcript, takes the position of the **last** match, and returns everything that comes after it (whitespace-trimmed). This is a deliberate departure from a strict start-anchored match, motivated by Whisper-base.en transcription noise observed on UTM (2026-05-12): the ASR commonly prefixes wake-phrase-only utterances with hallucinated dialogue artefacts like `"- nothing. - hey, jarvis."` or `"- thank you. - hey, jarvis."`. A start-anchored match would miss those, leaving the LLM to wrestle with the noise; find-last-match swallows the leading hallucination AND repeated wake phrases in one pass.

The default regex pattern SHALL match: a "hey"-style prefix (`hey|hi|ok|okay|ay` — the alternatives cover Whisper mis-hearings of "hey") followed by any separator (whitespace, comma, dash, or punctuation) followed by **any word starting with `j`** (`j\w+`), with optional trailing punctuation, allowed to repeat (`+`) so doubled wake phrases get fully consumed. The j-word wildcard covers `jarvis`, `java`, `javid`, `jevis`, `jarbis`, `jervais`, and every other observed Whisper mis-hearing of "jarvis" — they all start with `j`. The false-positive radius is bounded by the wake-source gate: the regex pass only runs when `source=wakeword`, which means the satellite's wake detector already fired, so the first j-token after "hey" is the wake phrase by construction. The regex pattern SHALL be overridable via `RADIOBOX_WAKE_PHRASE_STRIP_REGEX`; the fuzzy table pass is a fixed constant and is NOT covered by this environment override.

If none of the three passes matches anywhere in the transcript, the orchestrator SHALL log a `wake.strip_miss` diagnostic at DEBUG including the first 32 characters of the transcript, and SHALL pass the unstripped transcript to the LLM. The LLM prompt SHALL be tolerant of an unstripped wake phrase as a degraded fallback (it interprets "hey jarvis play radio 4" the same way as "play radio 4").

The transcription-traceability diagnostic (see "Transcription traceability") SHALL include both the raw ASR transcript and the post-strip transcript so the strip behaviour is observable per turn. The same log line SHALL include a `stripped_fuzzy` boolean (true when the fuzzy table pass produced the match) and a `fuzzy_removed` field carrying the exact text the fuzzy pass removed (or a placeholder when the fuzzy pass did not fire), so the nightly over-stripping audit can distinguish fuzzy-table matches from regex matches per turn.

#### Scenario: Default strip removes the wake phrase from a one-shot command

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis play radio 4"
- **THEN** the orchestrator strips the leading "hey jarvis" from the transcript via the regex pass (no fuzzy table entry matches "hey jarvis")
- **AND** the skills router receives "play radio 4" (modulo whitespace normalisation): the live-radio skill claims it and no LLM call is made; a stripped transcript that no skill claims reaches the LLM as the stripped text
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
- **AND** the skills router receives "stop.", which `playback_control` claims by regex with no LLM call
- **AND** the same strip applies to other observed mis-hearings: "hey javid …", "hey jevis …", "hey jarbis …", etc.; a remainder no skill claims (for example "tell me about otters.") reaches the LLM as the stripped text

#### Scenario: A short trailing-j-word utterance is the wake phrase whatever the ASR made of the "hey"

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "happy jarvis." (or "stay jarvis.", "i'm dave jarvis." — all observed in prod, 2026-07-24→31)
- **AND** neither the fuzzy table nor the regex matches, because the invented leading word is not one either pass knows
- **THEN** the wake-only-utterance pass matches on shape (≤3 words, last word starts with `j`, nothing but punctuation after it) and yields an empty post-strip transcript
- **AND** the LLM is NOT invoked
- **AND** the turn takes the empty-post-strip short-circuit — boop, listen window held open, re-prompt (see "Empty post-strip transcript triggers a late-boop and short-circuits the pipeline")
- **AND** the orchestrator logs `wake.strip_wake_only_utterance` at INFO

#### Scenario: A courtesy phrase addressed to the wake name ends silently instead of re-prompting

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "Thank you, jarvis." (observed in prod, 2026-07-24→31) — a sign-off that the wake-only-utterance pass also matches on shape (≤3 words, last word starts with `j`)
- **THEN** the orchestrator SHALL test the RAW transcript against the closed courtesy set (see "Courtesy phrases are terminal non-command turns") BEFORE deciding the empty-post-strip short-circuit
- **AND** because it matches, the turn SHALL end as a silent terminal courtesy turn: no boop, no re-prompt, no listen window held open, nothing spoken, and `outcome=courtesy` on the `orch.recv` span
- **AND** the orchestrator logs `wake.stripped_empty_courtesy` at INFO
- **AND** a genuine wake-only utterance ("happy jarvis.", "hey jarvis.") is unaffected and still takes the boop/re-prompt short-circuit

#### Scenario: A j-word with content after it is a request, not a wake phrase

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "play jarvis cocker"
- **THEN** the wake-only-utterance pass does NOT fire — its end-of-utterance guard requires nothing after the j-word
- **AND** the transcript reaches the LLM with its content word intact

#### Scenario: Find-last-match eats Whisper hallucinations before the wake phrase

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "- nothing. - hey, jarvis." (Whisper hallucinated dialogue prefix on a wake-phrase-only utterance)
- **THEN** the strip regex finds "hey, jarvis." as the last wake-phrase match
- **AND** the remainder after the match is empty
- **AND** the orchestrator triggers the "Empty post-strip transcript" short-circuit (see the requirement below)

#### Scenario: Repeated wake phrases collapse to whatever follows the last one

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis hey jarvis stop" (a stutter, or doubled detection)
- **THEN** the strip removes everything up to and including the last "hey jarvis "
- **AND** the skills router receives "stop", which `playback_control` claims by regex with no LLM call

#### Scenario: Strip miss falls through unstripped with diagnostic

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "play radio 4" (no leading wake phrase, e.g. wake phrase was clipped from the captured WAV)
- **THEN** neither the fuzzy table nor the strip regex matches
- **AND** the orchestrator logs a `wake.strip_miss` diagnostic at DEBUG
- **AND** the skills router receives the unmodified transcript "play radio 4"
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
- **AND** the skills router receives "resume." (not the regex pass's partial-match remainder "is resume."), which `playback_control` claims by regex with no LLM call
- **AND** the per-turn diagnostic includes `stripped_fuzzy=true` and `fuzzy_removed="my job is"`

#### Scenario: Fuzzy table pass covers medium.en's residual wake-prefix renderings

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is either "your job is increase volume." or "the day job is resume playing." (medium.en renderings from the `bump-asr-to-medium-en` bench)
- **THEN** the corresponding fuzzy table entry ("your job is" or "the day job is") matches and strips
- **AND** the skills router receives the clean command: "increase volume." reaches the LLM as that text, and "resume playing." is claimed by `playback_control` with no LLM call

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

### Requirement: Empty post-strip transcript triggers a late-boop and short-circuits the pipeline

When a `/listen` request has `source=wakeword` and the post-strip transcript is empty or whitespace-only (e.g. the captured WAV contained only the wake phrase, perhaps because the wake-phrase tail bled past capture-open and caused VAD to extend capture), the orchestrator SHALL short-circuit the voice pipeline — EXCEPT when the raw (pre-strip) transcript matches the closed courtesy set (see "Courtesy phrases are terminal non-command turns" and the courtesy-precedence scenario under "Wake-phrase strip before LLM invocation"), in which case the turn ends as a silent courtesy turn and none of the following applies. Otherwise it SHALL:

- POST `/play-canned/boop` to the satellite (fire-and-forget) so the user hears the late-boop "still listening?" cue.
- SHALL NOT invoke the LLM.
- SHALL NOT trigger the post-capture canned ack (`right_you_are` etc.) — that cue confirms a real command was understood, which did not happen here.
- SHALL NOT trigger the implicit unpause defined in `audio-duck-on-wake` (the user gave no command; treat this like a no-speech bail at the satellite layer). The orchestrator MAY still resume playback via the same `/unpause` mechanism — but only if the wake-driven duck paused playback — so that audio comes back. Implementations SHALL preserve user-perceived parity with the satellite-side no-speech bail.
- SHALL NOT end the turn at the boop. That cue means "go ahead, I'm listening" everywhere else in the system, so the orchestrator SHALL hold the listen window (and with it the duck) open and SHALL signal the satellite to open its after-boop capture window — the same window the satellite opens when it plays the boop itself (capability `wake-word-loop`). The end-of-listen, and therefore the resume above, is deferred to whichever ends that window: the command it captures, its `/listening/cancel` on a silent timeout, or the listen watchdog. A cue that invites the user to speak while nothing is listening is worse than the acoustic ambiguity that produced it (prod turn `b4e891f9`, `.scratch/boop-then-nothing-listens/01`).
- SHALL return a `200 OK` `/listen` response with a body indicating no command was resolved and that a re-prompt is expected (e.g. `{"ok": true, "stripped_empty": true, "expecting_reprompt": true}`); the response SHALL NOT be a 4xx/5xx error.
- SHALL log a `wake.stripped_empty` diagnostic at INFO including the raw transcript, and record `reprompt=true` on the receive span.

The re-prompt SHALL be limited to `source=wakeword`. A `source=follow_up` capture that strips to empty SHALL end the turn at the boop as before — the no-wake window is one hop and must never chain — and a transcript that is only a non-speech annotation (the `(beep)` discard) SHALL likewise end the turn, since that transcript is typically the box hearing its OWN boop and re-prompting would loop.

#### Scenario: Captured wake-phrase-only WAV short-circuits to late-boop

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "hey jarvis" (capture caught the wake-phrase tail and nothing else)
- **AND** the wake-phrase strip reduces the transcript to an empty string
- **THEN** the orchestrator POSTs to the satellite's `/play-canned/boop`
- **AND** does NOT invoke the LLM
- **AND** does NOT POST a post-capture canned ack
- **AND** returns `200 OK` with `stripped_empty: true` AND `expecting_reprompt: true` in the body
- **AND** holds the listen window open rather than completing it, so the satellite's after-boop window captures the command the user speaks next and the duck is restored when THAT window ends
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
- **AND** routes the stripped transcript as defined in "Wake-phrase strip before LLM invocation"

#### Scenario: A courtesy sign-off that strips to empty is not short-circuited

- **WHEN** a `/listen` request arrives with `source=wakeword`
- **AND** the ASR transcript is "Thank you, jarvis." (empty after the wake-only-utterance pass)
- **THEN** no boop is played, the listen window is not held open and the response does not carry `expecting_reprompt`
- **AND** the turn ends as a courtesy turn (`outcome=courtesy` on `orch.recv`)

### Requirement: LLM intent prompt and tool list are assembled from per-skill registrations

The orchestrator SHALL construct the system prompt and tool list sent to the *aggregator* intent LLM call by concatenating per-skill prompt fragments and unioning per-skill tool subsets registered through the skills router, rather than reading them from a single global constant or function. This requirement documents the structural contract introduced by roadmap slice S2.5 and refined by S3 — per-skill ownership of prompt fragments and tool subsets is the prerequisite for the prompt diet and for per-skill scoped LLM calls.

Slice "skill-claim-router-weather-spike" added a second path: a skill that is selected via the skill-picker (or that claims directly) MAY make its own LLM call with a system prompt and tool list scoped to that skill alone. When a skill takes that path, the aggregator's assembled prompt and tool list are NOT sent to the model for that turn. The skill-picker LLM call itself sees neither the aggregator prompt nor any tool schemas; it sees only skill identifiers and one-line descriptions (see the `skill-routing` capability).

Slice "scoped-dispatch-bbc-timer-shopping" extends scoped dispatch from one skill (weather) to four (weather, bbc, timer, shopping_list). The scoped-prompt-construction discipline introduced by weather SHALL apply uniformly across all picker-advertised skills: a scoped prompt is the skill's own guidance (what its `system_prompt_fragment` says about that skill, less any cross-skill sentence) plus the universal preamble (`heard_text` contract + wake-phrase rule). Cross-skill rules (bare-verb disambiguation, "timer keyword required for *_timer tools", refuse-on-out-of-scope) SHALL NOT appear in scoped prompts — they live in the aggregator's `SHARED_FOOTER` and are read only on the aggregator-fallthrough path. See the `skill-routing` capability's "Scoped skill prompts omit cross-skill disambiguation rules" requirement for the testable contract.

The aggregator's prompt and tool union SHALL include the prompt fragments and tool subsets of every picker-advertised skill, regardless of whether those skills also ship scoped dispatch. This is the audio-only / picker-failure safety net (see `skill-routing` capability's "Aggregator tool union includes every picker-advertised skill's tools" requirement).

The shared header (preamble + `heard_text` contract + wake-phrase rule) MAY remain in the aggregator and MAY also be embedded in a skill's scoped prompt where the skill judges it relevant. Per-tool rules SHALL live in the skill that owns the corresponding tool.

#### Scenario: Aggregator assembly remains per-skill registered

- **WHEN** the orchestrator boots and the aggregator skill is constructed from the registered skill list
- **THEN** the aggregator's system prompt is the concatenation of registered skills' prompt fragments, in ascending `aggregator_order` (see the `skill-routing` capability), not in registration order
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
- **THEN** there is no public module-level `SYSTEM_PROMPT` constant in `radiobox-voice` serving as a global intent prompt, and no `tool_definitions()` function in `radiobox-common` that returns the union of all tool schemas
- **AND** private prompt constants for non-intent LLM calls (e.g. the on-demand ranker's prompt in `ranker.rs`) are not covered by this rule

#### Scenario: Every picker-advertised skill has both a scoped prompt and an aggregator registration

- **WHEN** the orchestrator boots and the picker-advertised set is `[weather, bbc, timer, shopping_list]`
- **THEN** each of those skills owns a non-empty `<SKILL>_SCOPED_SYSTEM_PROMPT` constant containing that skill's own guidance plus the universal preamble, and no cross-skill rule (it need not repeat `system_prompt_fragment()` word for word: the fragment may carry cross-skill sentences that the scoped prompt leaves out)
- **AND** each of those skills' `system_prompt_fragment()` is included in the aggregator's assembled system prompt
- **AND** each of those skills' `tool_subset()` is included in the aggregator's assembled tool union

### Requirement: Playback control action vocabulary covers the full runtime enum

The `playback_control` tool schema's `action` enum SHALL include all ten wire values (snake_case names from the wire enum's `#[serde(rename_all = "snake_case")]`): `pause`, `resume`, `stop`, `next`, `previous`, `restart`, `back_to_live`, `volume_up`, `volume_down`, `seek_relative`. The intent parser SHALL emit any of these ten values when the corresponding utterance is recognised. The prompt fragment for `PlaybackControlSkill` SHALL list human trigger phrases for each value (e.g. "turn it up" / "louder" → `volume_up`; "turn it down" / "quieter" → `volume_down`; "skip" / "next" → `next`; "go back" / "previous" → `previous`).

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
- **THEN** the `action` field's `enum` list equals `["pause","resume","stop","next","previous","restart","back_to_live","volume_up","volume_down","seek_relative"]` in some order
- **AND** every value in that enum deserialises to a `PlaybackControlRequestAction` wire variant via its snake_case `serde` rename

### Requirement: Aggregator footer carries the cross-skill disambiguation rules

The aggregator's `SHARED_FOOTER` SHALL carry the cross-skill bare-verb disambiguation rules (`bare stop → playback_control(stop)`, `bare pause → playback_control(pause)`, `bare resume → playback_control(resume)`, `timer keyword required for *_timer tools`), the `heard_text` contract, and the wake-phrase rule. The footer SHALL NOT carry a refuse-on-out-of-scope rule; slice S3 removed it as a prompt-side change (it was linked to a silent prose-refusal failure mode and the wakeword satellite already suppresses empty / prose-only responses).

#### Scenario: Aggregator footer carries the cross-skill bare-stop / bare-pause rules

- **WHEN** the assembled system prompt is rendered
- **THEN** the SHARED_FOOTER section contains the rules "bare 'stop' → `playback_control(stop)`", "bare 'pause' → `playback_control(pause)`", "bare 'resume' → `playback_control(resume)`", and "the word 'timer' MUST appear for any *_timer tool"

#### Scenario: Aggregator footer does not carry an out-of-scope refusal rule

- **WHEN** the assembled `SHARED_FOOTER` is inspected
- **THEN** it contains no instruction asking the model to "refuse" requests "clearly outside the supported tools"
- **AND** out-of-scope utterances surface as `tool: null` activations rows rather than prose refusals

### Requirement: Maths and conversion tools are registered in the per-skill tool surface

The `MathsSkill` SHALL contribute `MATHS_PROMPT_FRAGMENT` via `Skill::system_prompt_fragment()` and `[calculate_schema(), convert_schema()]` via `Skill::tool_subset()`. Both SHALL be defined in [`crates/radiobox-common/src/skill_prompts.rs`](../../../../crates/radiobox-common/src/skill_prompts.rs) so they are reachable from both `radiobox-voice` (default-aggregate path) and `radiobox-orchestrator` (skill-registered aggregator path) without a circular dependency.

The `calculate` tool schema SHALL declare:

- `expression`: required string. Restricted (in the description) to `+ - * /`, parentheses, and decimal numbers. The voice intent layer SHALL NOT compute the value — it emits only the expression and the orchestrator's deterministic backend evaluates it.
- `heard_text`: required string. Verbatim user transcription per the spec's universal `heard_text` requirement.

The `convert` tool schema SHALL declare:

- `value`: required number.
- `from_unit`: required string. Accepted canonical ids include the multiplicative unit families (`g`/`kg`/`mg`/`oz`/`lb`/`ml`/`l`/`cup`/`tbsp`/`tsp`/`fl_oz`/`cm`/`m`/`mm`/`km`/`in`/`ft`), the `stick` alias (= 113 g), the affine temperature units (`celsius`/`fahrenheit`), the `gas_mark` unit, and the semantic-oven aliases (`slow_oven`, `moderate_oven`, `hot_oven`, `very_hot_oven`). The schema description SHALL enumerate these so Gemma's fallback path produces valid values.
- `to_unit`: required string. Same accepted set as `from_unit`, except the semantic-oven aliases SHALL be accepted only as `from_unit` (the orchestrator rejects them as `to_unit` with `state = "unsupported_unit"` — see the maths-and-conversions capability spec).
- `ingredient`: **optional** string. When supplied, enables volume↔mass crossing via the orchestrator's ingredient-density table. Schema description names the recognised ingredients (flour, sugar, brown sugar, butter, oats, rice, honey, milk, water, cocoa, almonds, salt) and notes that unknown ingredients return a graceful refusal.
- `heard_text`: required string.

Both schemas SHALL include `heard_text` in the `required` array — the `heard_text_is_required_in_every_tool_schema` structural test SHALL pass with the maths tools added. The `ingredient` field SHALL NOT appear in `required`.

`default_intent_prompt()` SHALL include `MATHS_PROMPT_FRAGMENT` after `SPOTIFY_PROMPT_FRAGMENT` and before `SHARED_FOOTER`. `default_intent_tools()` SHALL include the maths tools in the same position. The aggregator's assembled prompt MUST therefore carry the maths tools as an overlay safety net for ASR-degraded turns and picker-failure turns per the picker-as-overlay rule.

#### Scenario: Maths tools are present in the default aggregate tool list

- **WHEN** `default_intent_tools()` is invoked
- **THEN** the returned list contains entries with `function.name` equal to `"calculate"` and `"convert"`
- **AND** both entries' `parameters.required` arrays contain `"heard_text"`

#### Scenario: Maths prompt fragment is present in the default aggregate prompt

- **WHEN** `default_intent_prompt()` is invoked
- **THEN** the returned string contains the canonical maths prompt fragment
- **AND** the fragment appears after the Spotify fragment and before the shared footer

#### Scenario: Aggregator includes the maths skill at the registered-skill level

- **WHEN** `build_llm_aggregate()` constructs the default aggregator
- **THEN** the registered skill set includes one instance of `MathsSkill`
- **AND** that instance's `tool_subset()` returns `[calculate_schema(), convert_schema()]`

### Requirement: Maths tool calls produce Command::Calculate / Command::Convert via the tool-call decoder

The voice tool-call decoder ([`crates/radiobox-voice/src/tools.rs`](../../../../crates/radiobox-voice/src/tools.rs)) SHALL recognise `calculate` and `convert` as valid tool names and decode them into the new `Command::Calculate { expression, heard_text }` and `Command::Convert { value, from_unit, to_unit, ingredient, heard_text }` variants, where `ingredient` is `Option<String>`. The `resolve` step SHALL pass these variants through as `ResolvedPlayable::Calculate { expression }` and `ResolvedPlayable::Convert { value, from_unit, to_unit, ingredient }` respectively (no entity resolution is needed — the orchestrator-side maths backend does the work).

Missing required arguments SHALL produce a tool-call decode error consistent with the existing decoder behaviour (e.g. `Command::StartTimer` missing `duration_secs`).

#### Scenario: calculate tool call decodes to Command::Calculate

- **WHEN** the decoder sees a tool call `{ name: "calculate", args: { expression: "(3/4)*250", heard_text: "three quarters of 250" } }`
- **THEN** it returns `Command::Calculate { expression: "(3/4)*250", heard_text: "three quarters of 250" }`

#### Scenario: convert tool call decodes to Command::Convert

- **WHEN** the decoder sees `{ name: "convert", args: { value: 500, from_unit: "ml", to_unit: "cups", heard_text: "how many cups in 500 ml" } }`
- **THEN** it returns `Command::Convert { value: 500, from_unit: "ml", to_unit: "cups", ingredient: None, heard_text: "how many cups in 500 ml" }`

#### Scenario: convert tool call with ingredient decodes to Command::Convert with ingredient

- **WHEN** the decoder sees `{ name: "convert", args: { value: 1, from_unit: "cup", to_unit: "g", ingredient: "flour", heard_text: "how many grams in a cup of flour" } }`
- **THEN** it returns `Command::Convert { value: 1, from_unit: "cup", to_unit: "g", ingredient: Some("flour"), heard_text: "how many grams in a cup of flour" }`

#### Scenario: convert tool call without ingredient is still valid

- **WHEN** the decoder sees a `convert` call whose `args` omits `ingredient` entirely
- **THEN** the decoder SHALL NOT error
- **AND** the returned `Command::Convert` has `ingredient: None`

#### Scenario: calculate tool call missing `expression` is a decode error

- **WHEN** the decoder sees `{ name: "calculate", args: { heard_text: "what" } }`
- **THEN** it returns an error mentioning `expression`

### Requirement: Tool schema is the single source of truth (maths)

The `calculate` and `convert` tool schemas exposed via `MathsSkill::tool_subset()` SHALL be byte-identical to the schemas surfaced via `GET /mcp/tools` (when maths is exposed on MCP) and to the schemas the voice pipeline presents to Gemma in either the scoped or aggregator paths. There SHALL be exactly one definition of each schema — defined in [`radiobox-common::skill_prompts`](../../../../crates/radiobox-common/src/skill_prompts.rs) — re-exported via the skill trait.

This requirement extends the existing "Tool schema is the single source of truth" requirement (see the same-named requirement in this spec for the baseline) to cover the maths tools.

#### Scenario: One definition site

- **WHEN** the test harness greps the workspace for `name":\s*"calculate"` and `name":\s*"convert"` in schema definitions
- **THEN** exactly one definition of each appears under `crates/radiobox-common/src/skill_prompts.rs`
- **AND** no other crate redefines either schema inline

### Requirement: control_lights tool schema is assembled from the live zone roster and colour vocabulary

The `control_lights_zone_set` tool schema and prompt fragment SHALL be assembled from runtime state rather than static examples: the `zone` parameter SHALL be built from the live set of configured zone canonical names, and the colour guidance SHALL carry the known colour / white-tone / scene vocabulary derived from the colour-resolution tables. The prompt SHALL instruct the LLM to map a spoken room to the closest configured zone and to map a spoken colour to the closest entry in the supplied vocabulary. This keeps the LLM-facing vocabulary in lock-step with the orchestrator's actual zones and resolvable colours, so it cannot drift from the resolution logic.

On the orchestrator path the zone roster SHALL come from the skill's live `LightsRuntime`. On the static `default_intent_*` path (CLI / eval, which has no live runtime) the schema SHALL carry the colour vocabulary and a representative zone list.

#### Scenario: Zone parameter reflects the configured zones

- **WHEN** the control_lights tool schema is assembled on the orchestrator path with zones `[kitchen, balcony, living room]` configured
- **THEN** the `zone` parameter presents those configured canonical names to the LLM

#### Scenario: Colour vocabulary in the schema matches the resolver

- **WHEN** the control_lights tool schema is assembled
- **THEN** the colour vocabulary it presents is derived from the colour-resolution tables
- **AND** every colour name it lists is resolvable by the orchestrator's colour resolver

#### Scenario: Static intent path carries vocabulary without a live roster

- **WHEN** the static `default_intent_tools` / `default_intent_prompt` surface is assembled with no live runtime
- **THEN** the control_lights schema carries the colour vocabulary and a representative zone list

### Requirement: Confident wakeword no-route turns receive spoken feedback

When a `/listen` turn falls through every registered skill and the LLM aggregator produces no tool call (`NoToolCall`), the orchestrator SHALL decide whether to speak based on the request source and the wake confidence, rather than unconditionally suppressing it for `source=wakeword`.

The orchestrator SHALL speak a short capability-teaching line through the existing `speak_error()` Piper path (the canonical phrase is the no-route teaching backstop derived from the authored voice-help capability overview — "I can't do that. I can do radio and podcasts, music, timers, weather, shopping list, maths and lights. Ask me what I can do." — at most 25 words; exact wording MAY be tuned during implementation, but it SHALL be composed from the same authored category list the voice-help overview names, so the two spoken surfaces cannot drift, and no new canned asset SHALL be baked) in all of the following cases:

- the request `source` is not `wakeword` (e.g. CLI or push-to-talk), OR
- `wake_confidence` is absent (older satellite build, or a source that omits it), OR
- `wake_confidence` is present and `>= RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`.

The orchestrator SHALL stay silent (no spoken feedback) only when ALL of the following hold: `source == wakeword`, `wake_confidence` is present, and `wake_confidence < RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`. This preserves quietness on accidental low-confidence wakes.

The threshold SHALL be read from `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`, defaulting to `0.80`.

This requirement applies only to the no-tool-call ("did not pick any tool") fallthrough outcome. It SHALL NOT alter the `stripped_empty` wake-only short-circuit (which keeps its late-boop behaviour and never reaches this decision), the ASR-unreachable error TTS, or any path where a skill produced a tool call.

#### Scenario: Confident wakeword miss speaks an apology

- **WHEN** a `/listen` request arrives with `source=wakeword`, `wake_confidence=0.92`, the transcript has real words beyond the wake phrase, no closed-vocab skill claims it, and the aggregator returns no tool call
- **THEN** the orchestrator speaks the capability-teaching backstop ("I can't do that. I can do … Ask me what I can do.") via the Piper `speak_error` path
- **AND** the listen window duck is released

#### Scenario: Low-confidence wakeword miss stays silent

- **WHEN** a `/listen` request arrives with `source=wakeword`, `wake_confidence=0.55` (below the 0.80 default), and the aggregator returns no tool call
- **THEN** the orchestrator speaks nothing
- **AND** the listen window duck is released

#### Scenario: Missing wake_confidence fails open

- **WHEN** a `/listen` request arrives with `source=wakeword`, no `wake_confidence` field, and the aggregator returns no tool call
- **THEN** the orchestrator speaks the teaching backstop (fail-open)

#### Scenario: Non-wakeword source always speaks

- **WHEN** a `/listen` request arrives with `source=cli` (or any non-wakeword source) and the aggregator returns no tool call
- **THEN** the orchestrator speaks the teaching backstop regardless of any `wake_confidence` value

#### Scenario: Threshold is env-tunable

- **WHEN** `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` is set to `0.95` and a wakeword miss arrives with `wake_confidence=0.90`
- **THEN** the orchestrator stays silent (0.90 < 0.95)

#### Scenario: Tool-call turns are unaffected

- **WHEN** a `/listen` request resolves to a tool call (any skill produces an outcome)
- **THEN** this requirement does not apply and no teaching backstop is spoken on the success path

#### Scenario: The teaching line is derived from the authored capability overview

- **WHEN** the spoken no-route line is assembled
- **THEN** it is composed from the same authored capability-category list the voice-help overview names (one source of truth), and every category it speaks is also named by that overview
- **AND** it names no tool identifier, is at most 30 words, and ends with an invitation to ask what the system can do

#### Scenario: The two no-route outcomes stay distinguishable in logs

- **WHEN** a no-route turn is decided either way
- **THEN** the turn's `orch.recv` span carries an attribute distinguishing the spoken teaching response from the suppressed silent one
- **AND** the `outcome` and `route_path` span attributes are unchanged

### Requirement: Follow-up utterances are understood as a command first, then in context

A `/listen` request arriving with `source=follow_up` SHALL be understood with the outstanding clarification in scope, by the layered order the `continued-conversation` capability defines: a dismissal, then a confident complete command, then an in-context answer, else discarded. Two understanding behaviours are required of this capability:

- **Complete-command understanding**: when the transcript independently parses as a complete, unambiguous command (a full tool call with all required arguments resolved), the system SHALL understand it as that command and run it, even when it does not answer the outstanding clarification. A bare fragment that does NOT parse to a complete command SHALL NOT be treated as a class-2 command.
- **In-context answer understanding**: when the transcript is a bare answer the clarification disambiguates, the system SHALL resolve it as the action the question implied — so "Radio 4" answering "which station?" is understood as "play Radio 4" without a full command. The width of this in-context answer space follows the clarification's kind: an **open** prompt ("what would you like to play?") admits any play intent; a **closed** prompt ("which station?") admits its offered candidates and the fragments they disambiguate.

A transcript that resolves to none of these (and is not a dismissal) SHALL be treated as unresolved in context and discarded, NOT routed into the general pipeline. When the conversation holds no outstanding clarification, `source=follow_up` has no special meaning and the request is handled as an ordinary utterance.

#### Scenario: A bare reply is understood as the implied action

- **WHEN** the outstanding clarification asked which station to play
- **AND** a `source=follow_up` request arrives transcribing to "Radio 4"
- **THEN** the system resolves it as the implied play action for Radio 4
- **AND** runs it as a turn in the same conversation

#### Scenario: A complete command is understood even when it does not answer the question

- **WHEN** the outstanding clarification is the open prompt "what would you like to play?"
- **AND** a `source=follow_up` request arrives transcribing to "play Billie Eilish on Spotify"
- **THEN** the system understands it as that complete command and runs it
- **AND** does not discard it for failing to name a BBC station

#### Scenario: A follow-up transcript that is neither a command nor an answer is unresolved in context

- **WHEN** the outstanding clarification asked which station to play
- **AND** a `source=follow_up` request arrives transcribing to something that is neither a complete command, a candidate, nor a dismissal
- **THEN** the system treats it as unresolved in context
- **AND** does not route it into the general intent pipeline

### Requirement: Courtesy phrases are terminal non-command turns

An utterance that, after the wake-phrase strip, lower-casing, punctuation removal and whitespace collapsing, and after removing one optional leading or trailing wake-name token, EXACTLY matches a small closed courtesy set (`thank you`, `thanks`, `thank you very much`, `thanks very much`, `cheers`, `ta`) SHALL be recognised deterministically before any LLM routing and SHALL end the turn as a non-command: the orchestrator SHALL speak nothing, SHALL NOT produce an error or the no-route apology, SHALL NOT open a follow-up window, and SHALL NOT call the picker or aggregator. Matching SHALL be exact, never a prefix or substring test, so an utterance that contains a courtesy phrase alongside anything else routes as a normal command.

#### Scenario: A bare thank-you is silent and error-free

- **WHEN** a wake-word turn's transcript is "Thank you." (or "thanks", "cheers")
- **THEN** the turn completes successfully with no spoken response
- **AND** no LLM routing call is made
- **AND** no error utterance is spoken

#### Scenario: A courtesy prefix on a real command routes normally

- **WHEN** the transcript is "thank you, play Radio 4"
- **THEN** the utterance is not treated as a courtesy turn and routes through the normal skill pipeline
