# speech-understanding spec delta: retry once on a transient connection failure

## REMOVED Requirements

### Requirement: The ASR fast path retries once on a deadline miss

**Reason**: Broadened to also cover a transient connection failure; the retry-once rule for deadline misses is restated in the requirement below without change.

**Migration**: None. The replacement requirement keeps every deadline-miss behaviour and scenario.

## ADDED Requirements

### Requirement: The ASR fast path retries once on a deadline miss or a transient connection failure

When the `Transcribe` call fails because the fast-path deadline expired, or because the connection to the ASR server failed (`Unavailable`, a connection refusal or a dropped transport), the orchestrator SHALL issue exactly ONE further `Transcribe` call before applying `RADIOBOX_ASR_FALLBACK`. A deadline-miss retry SHALL use the same `RADIOBOX_ASR_TIMEOUT_MS` budget. A connection-failure retry SHALL wait a short fixed backoff (250 ms) before the second call, because a failed connect returns in milliseconds and would otherwise race the same network drop that caused it. The orchestrator SHALL NOT make a third attempt, and it SHALL NOT retry any other failure: a non-deadline server error or a malformed response falls through to the fallback immediately.

A deadline miss SHALL be recognised regardless of which side of the RPC enforced it. The client bounds the call locally AND sends a `grpc-timeout` header of the same duration, so one physical timeout surfaces either as a client-side timeout or as a server-side cancellation; both SHALL be treated as the same condition. Recognising only one of them would leave the more common face unretried.

The deadline retry exists because ASR and the intent LLM share one host: while a model is being loaded, transcription stalls pre-compute long enough to blow the deadline and then completes correctly a fraction of a second later. The connection-failure retry exists because the satellite reaches ASR over a Wi-Fi link that can drop for a fraction of a second while the server stays healthy. Each retry converts its class of failure from a dead turn into a slightly slower successful one. The cost falls only on a genuinely failing ASR, which now takes two attempts rather than one before the spoken error.

#### Scenario: A stalled transcription is rescued by the retry

- **WHEN** the satellite POSTs `/listen`
- **AND** the first `Transcribe` call exceeds `RADIOBOX_ASR_TIMEOUT_MS` because the shared host is loading another model
- **AND** the second call returns a transcript within the budget
- **THEN** the turn proceeds and routes on that transcript exactly as an un-retried turn would
- **AND** no error TTS is spoken and no 5xx is returned
- **AND** the `voice.asr` span records that a retry occurred (see the `latency-observability` capability)

#### Scenario: A transient connection failure is rescued by the retry

- **WHEN** the satellite POSTs `/listen`
- **AND** the first `Transcribe` call fails with `Unavailable` (a connection refusal or a dropped transport)
- **AND** the second call, made after the 250 ms backoff, returns a transcript
- **THEN** the turn proceeds and routes on that transcript exactly as an un-retried turn would
- **AND** no error TTS is spoken and no 5xx is returned
- **AND** the `voice.asr` span records that a retry occurred with the first attempt's duration

#### Scenario: A non-deadline server error is not retried

- **WHEN** the satellite POSTs `/listen`
- **AND** the `Transcribe` call fails with a server-side error that is neither a deadline miss nor `Unavailable`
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
