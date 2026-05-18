## ADDED Requirements

### Requirement: Voice intent LLM input is text-only

The voice intent LLM call (`radiobox_voice::ollama::chat`) SHALL send the user message as a JSON string (`content: "<text>"`), never as a multimodal content array. The implementation SHALL NOT serialise any `input_audio` content part, and the `radiobox_voice::types::Input` value passed to `chat` SHALL be a text-only structure (no `audio: Option<Vec<u8>>` field).

This requirement makes the text-only contract enforceable at the type-system layer, not just at the call sites. Callers that previously paired a transcript with a WAV (the four scoped skills — timer, weather, bbc, shopping_list — plus the BBC aggregator LLM fallthrough and the play_spotify dispatch) SHALL pass only the transcript.

#### Scenario: Scoped-skill dispatch sends a text-only chat message

- **WHEN** a scoped skill (e.g. `TimerSkill::dispatch`) is invoked with a transcript "set a 12 second timer" via `/listen` (post-ASR)
- **THEN** the outbound POST to Ollama `/v1/chat/completions` has `messages[1].content` as a JSON string equal to `"set a 12 second timer"`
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

## MODIFIED Requirements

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
- **AND** the response envelope's `tool` field equals `"play_live_radio"` and `result.station` equals `"bbc_radio_fourfm"`

#### Scenario: ASR transcript does not match the regex, gemma is invoked with text only

- **WHEN** the satellite POSTs `/listen` with a WAV saying "find me something funny on radio 4 for the drive home"
- **AND** the ASR server returns the transcript faithfully
- **AND** no skill's regex matches
- **THEN** the orchestrator falls back to the aggregator LLM fallthrough with the transcript as a JSON string
- **AND** the outbound chat request body contains no `input_audio` content part
- **AND** dispatches whatever tool the LLM returns
- **AND** the response envelope is shaped identically to the regex-matched path

#### Scenario: ASR is unreachable under the error fallback

- **WHEN** the satellite POSTs `/listen`
- **AND** the gRPC `Transcribe` call fails (timeout, connection refused, server returned error)
- **AND** `RADIOBOX_ASR_FALLBACK=error` (the default for production hosts)
- **THEN** the orchestrator emits the error TTS per the "ASR unreachable surfaces as error TTS" requirement
- **AND** returns 5xx
- **AND** does NOT invoke the LLM with placeholder text or audio

#### Scenario: ASR is unreachable under the gemma_text fallback

- **WHEN** the satellite POSTs `/listen`
- **AND** the gRPC `Transcribe` call fails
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

### Requirement: Intent recognition from utterances

The system SHALL interpret a user utterance — supplied as either a text string, a WAV audio file uploaded by the CLI, or a WAV captured by the on-device wakeword service after a wake event — and emit a single structured command drawn from the supported BBC audio operations and timer/shopping/weather/Spotify tool set. The pipeline SHALL produce identical envelopes regardless of utterance source; the source is a diagnostic, not a behavioural switch.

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
