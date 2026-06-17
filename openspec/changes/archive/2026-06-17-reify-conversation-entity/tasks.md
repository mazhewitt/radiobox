## 1. Conversation entity + ListenWindow absorption (mac-studio, orchestrator)

- [x] 1.1 Add `Conversation`, `Phase`, `TurnEcho`, `TurnOutcome` types (and a dormant `Clarification` placeholder) in the orchestrator; hold `Mutex<Conversation>` in `ServerState`
- [x] 1.2 Move `PlaybackIntent` + `chime_ducked` into `Conversation`, porting the existing `ListenWindow` methods (`start`/`complete`/`cancel`/`note_provider_playing`/`note_user_stopped`/`end_listen_inner`) onto it — pure refactor, behaviour-preserving
- [x] 1.3 Repoint `http/listen.rs` and the `/listening/start`, `/listening/cancel` handlers at `Conversation`; delete `listen_window.rs` once callers are migrated
- [x] 1.4 Run the existing `ListenWindow` invariant tests (D1–D5) against `Conversation` and keep them green — proves the absorption regressed nothing

## 2. Per-turn epoch (mac-studio, orchestrator)

- [x] 2.1 Add `Epoch` (monotonic u64) and `SessionId`; mint a new `SessionId` and bump `epoch` per turn at wake-detect (`/listening/start`)
- [x] 2.2 Stamp the epoch onto the `/listen` flow and propagate it through to every outbound `/play-canned/<id>` and Piper `/speak` dispatch
- [x] 2.3 Join `session_id` + `epoch` to `turn_id` on trace spans
- [x] 2.4 Write a failing test that a `/play-canned` dispatch carries the originating turn's epoch; make it pass
- [x] 2.5 Orchestrator-side Piper gate (per design Decision 7 — Piper bypasses the satellite): before invoking Piper `/speak` for a turn's answer, skip synthesis when the turn's epoch is older than the live `Conversation` epoch; reflect the skip in the TTS diagnostic. Failing test first.

## 3. Satellite epoch mirror + playback gate (satellite)

- [x] 3.1 Add `active_epoch` scalar to `wakeword.py`; update it from the pushed-down epoch on wake-detect
- [x] 3.2 Carry the epoch on the `/listen` dispatch alongside `source`/`capture_ms`/`wake_confidence`/`wake_model` (additive, no existing field changed)
- [x] 3.3 Gate `POST /play-canned/<id>` on `active_epoch`: drop stale-epoch playback, log a stale-epoch diagnostic, return without playing. (The Piper `/speak` path is gated orchestrator-side per task 2.5 / design Decision 7 — it never reaches the satellite.)
- [x] 3.4 Generalise the handle-tracked kill (today `_chime_process` / `_chime_lock`) to all result playback so a superseding wake stops in-flight superseded audio
- [x] 3.5 Add a satellite test (manifest/fixture path) asserting a stale-epoch `/play-canned` is dropped and a current-epoch one plays

## 4. Capture-queue flush / ghost-wake guard (satellite)

- [x] 4.1 After dispatch completes in `run_loop`, flush audio buffered during the in-flight turn (and/or apply a short post-turn cooldown) so it cannot drain as a ghost wake
- [x] 4.2 Add a regression test reproducing the buffered-retry ghost-wake (turn in flight → retry audio buffered → turn completes), asserting exactly one wake/response results
- [x] 4.3 Add a test that a genuinely new wake spoken after the turn completes still triggers a capture window (flush is not over-eager)

## 5. Coalesce guard (mac-studio, orchestrator)

- [x] 5.1 Record `last_turn: TurnEcho` (normalized utterance + `Resolving`/`Resolved`/`Failed` outcome) on the `Conversation` as a turn progresses
- [x] 5.2 On a new capture, if its utterance matches `last_turn` while that turn is still `Resolving`, coalesce instead of superseding — do not kill the in-flight answer
- [x] 5.3 Write a failing test for the echo-livelock (re-ask of a still-resolving turn coalesces; a different utterance supersedes); make it pass

## 6. Verification

- [~] 6.1 `make test-local` — this change's suites all green (orchestrator ~968 lib + all integration binaries, satellite 149); the only red is a PRE-EXISTING intermittent flake in two `skills::weather::channel_dispatch_tests::bias_list_e2e_*` tests (wall-clock `chrono::Local::now()` + env-override leaking across parallel tests; they pass in isolation; `weather.rs` untouched by this change)
- [x] 6.2 Fusion VM: `make deploy-vm` clean (failed=0, 7/7 services healthy, VM running the committed SHA 29536ff for orchestrator + wakeword); then `make test-vm` **fully green** with the dev ASR (`:8645`) + Ollama (rebound `0.0.0.0:11434`) reachable — all `verify.sh` probes pass; wake→`/listen`→ASR→resolve→playing; stop-fixture → non-playing; play/stop fixture + live-radio + podcast cleared mpv; In Our Time + Woman's Hour (LLM programme-intent) play/stop passed. "VM full audio/wake-word e2e stage passed."
- [x] 6.3 Confirm conversational fields remain dormant: `pending` is always `None` and `phase` never reaches `AwaitingFollowUp` in this change
- [x] 6.4 `graphify update .` to refresh the knowledge graph after the code lands
