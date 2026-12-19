## 1. Spec

- [x] 1.1 Delta replaces the deadline-only retry requirement with the deadline-or-connection-failure requirement (`specs/speech-understanding/spec.md`)

## 2. Implementation

- [x] 2.1 Failing tests first: a stub returning `Unavailable` on call 1 is rescued; two `Unavailable` results cap at two calls (`crates/radiobox-orchestrator/src/http/listen/asr.rs`)
- [x] 2.2 `transcribe_with_retry` retries `Unavailable` once after a 250 ms backoff

## 3. Tests that encode the old policy

- [x] 3.1 Refused-ASR tests (`speech_understanding_asr_refused_no_retry_and_gemma_text_fallback.rs`) now expect the one retry and the `retried` span attribute
- [x] 3.2 Watchdog error-branch test budget widened to 5 s (`audio_duck_on_wake_listen_window.rs`); production watchdog stays 20 s

## 4. Follow-up

- [ ] 4.1 `latency-observability` scenario still reads "the retry — if the failure was a deadline miss"; reword once this change is archived
