## 1. Step A — Parallelise live-radio path with Piper still rendering [orchestrator]

- [x] 1.1 Add a unit test in `crates/radiobox-orchestrator/tests/` that wires `execute_voice_play` against in-process stubs for `speak_confirm` (sleeps ~2 s) and `execute_resolve_and_play` (sleeps ~6 s), and asserts current sequential wall-clock ≥ 7.5 s. This is the "before" assertion that proves the test surface is sensitive.
- [x] 1.2 Refactor `execute_voice_play` (`crates/radiobox-orchestrator/src/http.rs:933`) to drive `speak_confirm` and `execute_resolve_and_play` via `tokio::join!`. Preserve the `VoiceExecutionError` shape and the `attach_tts_diagnostic` call on success.
- [x] 1.3 Update the unit test from 1.1: assertion flips to wall-clock ≤ 6.5 s (concurrent). Test passes.
- [x] 1.4 Add a unit test asserting that when `speak_confirm` errors and `execute_resolve_and_play` succeeds, the response shape is unchanged from today (TTS diagnostic attached as best-effort, command outcome preserved).
- [x] 1.5 Add a unit test asserting that when `execute_resolve_and_play` errors, the in-flight `speak_confirm` is allowed to complete and its diagnostic is attached to the `VoiceExecutionError.confirmation_tts` field. (No spawn-cancel semantics regression.)
- [x] 1.6 Run `cargo test -p radiobox-orchestrator` and ensure the existing `tests/level4_e2e.rs` and `tests/level4_http_e2e.rs` still pass.
- [ ] 1.7 Build + deploy to UTM: `make deploy-utm`. Pull spans from journalctl over a fresh 5-round "play Radio 4" session via the existing `scripts/latency-waterfall.py`. Compare against `/tmp/radiobox-baseline/baseline-2026-05-10.md`. Confirm: total wall-clock down by ≥1.5 s; (b) ≈ unchanged (~2.7 s); (c) down by ≥1.5 s.
- [ ] 1.8 Commit Step A with the before/after numbers in the commit body.

## 2. Step B — Canned short-circuit + satellite endpoint [orchestrator + satellite]

- [x] 2.1 [satellite] Add `POST /play-canned/<id>` handler in `satellite/src/wakeword.py` alongside `/chime/start`. Reuse the existing `play_canned_ack` helper (or factor a shared `play_canned_by_id` helper) for dispatching to the canned-ack ALSA sink in a background thread. Return 202 immediately. 404 on unknown id; 503 on empty manifest.
- [x] 2.2 [satellite] Add unit tests in `satellite/tests/` covering: 202 on known id, 404 on unknown id, 503 on empty manifest, concurrent serving with `/chime/start` (does not interrupt chime).
- [x] 2.3 [orchestrator] Add a `canned_lookup` module (or extend `tts.rs`) with a `OnceLock<HashMap<&'static str, &'static str>>` mapping confirmation strings to canned ids. Initial entries cover all `[live_radio]` and `[playback]` ids in `sounds/canned/manifest.toml`.
- [x] 2.4 [orchestrator] Add a build-time test `tts_canned_lookup_matches_manifest` that parses `sounds/canned/manifest.toml` and asserts every id in the lookup table appears in the manifest, and every `[live_radio]`/`[playback]` id in the manifest appears in the table (or is on an explicit allow-list of intentionally-Piper phrases).
- [x] 2.5 [orchestrator] Add a `play_canned_on_satellite(id) -> Result<TtsDiagnostic, ...>` helper alongside the existing chime client. Uses `RADIOBOX_SATELLITE_URL`. Returns a diagnostic with `voice="canned"` on 202, falls back to caller-mapped error on 404/503/network.
- [x] 2.6 [orchestrator] Modify `speak_confirm` (`http.rs:1262`) to consult the lookup table first: if the text matches, call `play_canned_on_satellite` and return its diagnostic on success. On 404/503/satellite RPC failure, log `tts.canned_fallback` warning and fall through to the existing Piper `tts.speak` path.
- [x] 2.7 Add unit tests for `speak_confirm` covering: canned match → no Piper call; canned text but satellite returns 404 → falls back to Piper; non-canned text → calls Piper directly.
- [ ] 2.8 Build + deploy to UTM. Run a fresh 5-round session. Confirm: (b) drops from ~2.7 s to <1 s warm; total wall-clock unchanged at ~7.3 s; logs show `voice="canned"` on the live-radio confirmation diagnostics.
- [ ] 2.9 Commit Step B with before/after numbers.

## 3. Step C — Parallelise post-action path (stop / pause / resume) [orchestrator]

- [x] 3.1 Add a unit test for `execute_voice_post_action` (`crates/radiobox-orchestrator/src/http.rs:984`) that stubs `execute_resolved_command` (sleep ~500 ms) and `speak_confirm` (sleep ~800 ms with Piper, ~10 ms with canned) and asserts current sequential wall-clock ≥ 1.2 s.
- [x] 3.2 Refactor `execute_voice_post_action` to use `tokio::join!` for the resolved command and `speak_confirm`. Preserve the `attach_tts_diagnostic` semantics.
- [x] 3.3 Update the test from 3.1: assertion flips to wall-clock ≤ 0.6 s (concurrent + canned via Step B). Test passes.
- [x] 3.4 Run `cargo test -p radiobox-orchestrator` — all existing post-action tests still pass.
- [ ] 3.5 Build + deploy to UTM. Run a fresh 5-round session. Confirm: STOP wall-clock drops from ~3 s to ~1.5 s warm; canned `voice="canned"` confirmed on stop diagnostics.
- [ ] 3.6 Commit Step C with before/after numbers.

## 4. Wrap-up [docs + memory]

- [x] 4.1 Update `/tmp/radiobox-baseline/baseline-2026-05-10.md` (or move into the repo if the user wants a permanent record) with the post-Step-C numbers alongside the original baseline. Include the gemma-stop-refusal observation as carried-over open work.
- [x] 4.2 Update the auto-memory `project_followup_canned_confirm_shortcircuit.md` to mark the canned-confirm short-circuit as landed (no longer "deferred lever") and reference this change.
- [ ] 4.3 Run `make test-all` to confirm UTM + local suites pass against the final state.
- [ ] 4.4 Open a PR (or mark for merge) once Steps A–C are all on the branch with their respective before/after measurements.
