## 1. VM orchestrator TDD

- [x] 1.1 [vm] Add a `/say` contract test in `crates/radiobox-orchestrator/tests/mcp_contract.rs` for an uncertain `ResolvedPlayable::Programme(_)` failure that proves the response is `404 unknown_entity`, the voice bridge attempts safe error speech, and no optimistic `"Playing X"` TTS happens before resolver success.
- [x] 1.2 [vm] Add a `/say` contract test in `crates/radiobox-orchestrator/tests/mcp_contract.rs` for an optimistic live-radio or curated-podcast failure that proves a prior confirmation attempt does not suppress the later safe error speech.
- [x] 1.3 [vm] Extend the orchestrator voice-bridge assertions so they keep accepting the existing `result.tts` field while also checking the additive multi-attempt diagnostic shape when both confirmation and error speech occur in one request.

## 2. VM orchestrator response ordering

- [x] 2.1 [vm] Refactor `crates/radiobox-orchestrator/src/http.rs` so `ResolvedPlayable::Programme(_)` runs `execute_resolve_and_play()` before speaking any confirmation, while `LiveStation(_)` and canonical `Podcast(_)` keep their current pre-flight confirmation behavior.
- [x] 2.2 [vm] Update `voice_error_response` and adjacent helpers in `crates/radiobox-orchestrator/src/http.rs` so voice-command failures always attempt a user-safe error utterance even when an earlier confirmation TTS diagnostic already exists.
- [x] 2.3 [vm] Add backward-compatible additive TTS-attempt diagnostics in `crates/radiobox-orchestrator/src/http.rs` and, if needed, `crates/radiobox-orchestrator/src/tts.rs`, keeping `result.tts` as the last-attempt diagnostic while exposing both `confirmation` and `error` attempts for multi-speech requests.

## 3. Validation

- [x] 3.1 [vm] Run focused orchestrator tests for the new `/say` scenarios and iterate until the deterministic `Programme(_)` failure path, optimistic failure path, and existing confirmation-failure-on-success path all pass.
- [x] 3.2 [vm] Run `cargo test -p radiobox-orchestrator` to confirm the broader HTTP, MCP, and TTS contracts still pass after the spoken-response ordering change.
