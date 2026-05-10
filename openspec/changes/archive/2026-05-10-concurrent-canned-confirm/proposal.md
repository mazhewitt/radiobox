## Why

Manual UTM measurement on 2026-05-10 showed a "play Radio 4" turn takes ~9.4 s warm wall-clock, of which the user-perceived gap (b) — between the satellite-local "Right o" canned ack ending and the orchestrator's "Playing Radio 4" being audible — is ~2.7 s. The orchestrator's optimistic-play path (`execute_voice_play` in `crates/radiobox-orchestrator/src/http.rs`) currently `await`s `speak_confirm` (Piper render, ~2.07 s warm) **before** invoking `execute_resolve_and_play` (~6.48 s warm). The two stages are independent for `LiveStation` (the confirmation phrase is canonical and cannot be wrong), so running them sequentially is leaving ~2 s of wall-clock on the table.

A canned-WAV bake step landed in `2026-05-08-satellite-local-ack`: `sounds/canned/manifest.toml` already lists `playing_radio_1`–`playing_asian_network`, `stopped`, `paused`, `resumed`. The timer dispatch path (`http.rs:585`) already uses these via a `canned_ack` field on the response payload, but the live-radio and stop/pause/resume paths still call Piper at runtime. Combining concurrency with a canned short-circuit collapses (b) to <1 s and total wall-clock to ~7.3 s without touching the resolver.

This is Phase 3 latency tuning — orchestrator-only — and unblocks the same gain on Pi-prod once landed (subject to the ~20 % Mac-Studio multiplier).

## What Changes

- **Refactor** `execute_voice_play` (live-radio + canonical podcast path) so `speak_confirm` and `execute_resolve_and_play` run concurrently via `tokio::join!`. Confirmation TTS no longer blocks the resolver call. `execute_voice_play_deferred` (Programme titles) stays sequential — speaking before resolution would risk speaking a wrong title.
- **Refactor** `execute_voice_post_action` (stop / pause / resume / panic verbs) likewise — `execute_resolved_command` and `speak_confirm` run concurrently. Same parallelisation rationale: the confirmation phrase ("Stopped.", "Paused.", "Resumed.") is fixed and cannot be wrong.
- **NEW** satellite endpoint `POST /play-canned/<id>` (alongside the existing `/chime/start` in `satellite/src/wakeword.py`). Returns immediately after dispatching playback to the canned-ack ALSA sink. Body is empty; `<id>` is a phrase id from `sounds/canned/manifest.toml`. 404 on unknown id.
- **NEW** orchestrator lookup table mapping confirmation text → canned phrase id (e.g. "Playing Radio 4." → `playing_radio_4`, "Stopped." → `stopped`). Lives next to the existing `confirmation_for_*` builders so both stay in sync.
- **MODIFIED** `speak_confirm` (`http.rs:1262`): when the input text matches a known canned id, POST to the satellite's `/play-canned/<id>` and return a `TtsDiagnostic` with `voice="canned"` and `duration_ms` reflecting the RPC time (~10 ms). Otherwise fall back to the existing Piper `tts.speak` path. The `TtsDiagnostic` shape is unchanged; downstream readers don't care about the rendering source.
- **NOT CHANGED** the existing `canned_ack` response-payload field (timer dispatch). That mechanism is for paths that cannot start playback until they know the response — different problem, different solution.

Step-by-step delivery (each step lands independently with tests, then validates on UTM):

- **Step A — parallelise live-radio path only**, still using Piper. Confirms the join lands ~2 s wall-clock on (c).
- **Step B — add canned short-circuit + satellite endpoint**. Confirms (b) collapses to <1 s.
- **Step C — parallelise the post-action path** (stop/pause/resume). Picks up the same gain on the most-used STOP turn.

## Capabilities

### New Capabilities

None. The bake mechanism, the satellite-side canned-WAV playback, and the `canned_ack` response shape all already exist. This change wires up an additional trigger path.

### Modified Capabilities

- `spoken-response`: the live-radio and canonical-podcast confirmation timing requirement is changed from "MAY speak before invoking resolver `/play`" to "SHALL run concurrently with resolver `/play`". A new requirement covers the canned-WAV short-circuit for known confirmation phrases. The deferred-play (Programme) requirement is unchanged.
- `wake-word-loop`: gains a new requirement for the satellite's `POST /play-canned/<id>` endpoint, alongside the existing `/chime/start` requirements. This is additive — no existing requirement changes.

## Impact

- **Code**:
  - `crates/radiobox-orchestrator/src/http.rs` — refactor `execute_voice_play` and `execute_voice_post_action` for `tokio::join!`; extend `speak_confirm` with the canned-id lookup and satellite RPC.
  - `crates/radiobox-orchestrator/src/tts.rs` — add a small `play_canned(id)` helper on the satellite client (or inline; deferred to design).
  - New module (or addition to `tts.rs`) — confirmation-text → canned-id lookup table.
  - `satellite/src/wakeword.py` — add `POST /play-canned/<id>` handler reusing the existing `_play_canned_ack_path` helper.
  - Tests: timing assertion that `tokio::join!` delivers concurrency (Step A); unit test that canned text bypasses Piper (Step B); E2E test for stop path concurrency (Step C).
- **APIs / wire format**: new satellite endpoint `POST /play-canned/<id>` (no auth, returns 204/404). No change to orchestrator's external HTTP surface or to the `/listen` response envelope.
- **Configuration**: orchestrator needs a satellite base URL for the RPC. Re-use `RADIOBOX_SATELLITE_URL` if it exists, else add `RADIOBOX_SATELLITE_BASE_URL` env var. Confirmed at design time.
- **Dependencies**: none new. `tokio::join!` is core; `reqwest` is already used.
- **Deployment**: orchestrator + satellite both touched. Standard `make deploy-utm` / `make deploy-pi` pipelines.
- **Phase**: Phase 3 latency tuning. Mac-Studio numbers are ~1.20× UTM, so the same change on Pi-prod should land (b) ≈ 0.7 s, total ≈ 8.7 s.
- **Risk**: the satellite's canned-ack ALSA sink (`sounddevice`) and Piper's sink may briefly contend if a stop is fired during a play confirmation. Memory `project_alsa_dmix_ipc_namespace` notes dmix needs `--ipc=host` — already in place. The `canned_ack` and `piper` ALSA aliases are already independent (memory `project_pi_audio_three_sinks`). No new contention surface.
- **Out of scope**: the gemma stop-refusal accuracy bug (3-of-5 first-try misses on STOP); model swap (closed); resolver `mpv.first_playing` 4.5 s HLS warm-up. All separate work.
