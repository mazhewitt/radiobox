## ADDED Requirements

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
