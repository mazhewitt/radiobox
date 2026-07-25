## 1. Bare "play spotify" resume/clarify (TDD)

- [x] 1.1 Write failing wiremock tests in new
  `crates/radiobox-orchestrator/src/skills/spotify_bare_play_tests.rs`
  (registered in `skills/mod.rs`), driving the real `resolve_and_play`
  composition through `dispatch_play_spotify`:
  `bare_play_with_live_session_warm_resumes_and_confirms`,
  `bare_play_with_no_live_session_but_local_memory_cold_replays_on_kitchen_device`,
  `bare_play_with_no_session_clarifies_not_validation_error`,
  `play_with_real_entity_is_unaffected_by_bare_play_handling`,
  `bare_play_api_5xx_during_resume_check_keeps_existing_error_mapping`.
  Verified red against the pre-change `resolve_and_play` (unconditional
  `Validation` failure on empty query): 4/5 failed with the expected
  `SkillFailure { kind: Validation, message: "validation", .. }` /
  outcome mismatches; the real-entity regression test passed unchanged on
  both old and new code, confirming it isolates the empty-query branch.
- [x] 1.2 `crates/radiobox-orchestrator/src/skills/spotify.rs`:
  `resolve_and_play`'s `q.is_empty()` branch now calls a new
  `try_resume_bare_play(ctx, spotify) -> Result<Option<String>,
  SkillFailure>` (warm resume via `SpotifyClient::resume`, then cold
  replay of `ServerState::last_spotify` via `replay_context` on a 404,
  else `Ok(None)`; superseded in task 3.1 to route the cold-replay leg
  through `lookup_device_and_play` for reclaim/drift-recovery parity),
  and branches: `Ok(Some(_))` → resume, speak
  `SPOTIFY_RESUME_CONFIRMATION` ("Resuming Spotify."), flip
  `current_provider`; `Ok(None)` → new
  `spotify_bare_play_clarify_outcome(via, heard_text)` (a successful
  `ClarificationKind::RepeatThat` follow-up, mirroring
  `skills/bbc.rs`'s `bbc_clarify_outcome`); `Err(failure)` → propagated
  (already mapped via `map_spotify_error_ctx` inside the helper).
- [x] 1.3 `cargo test -p radiobox-orchestrator --lib
  spotify_bare_play_tests` green (5/5).

## 2. OpenSpec change

- [x] 2.1 `proposal.md` — Why (F10), the resume/clarify/error-mapping
  decision, why it rides the existing `resume_spotify` client calls
  rather than a new resumability probe, explicit non-goals (F6 untouched).
- [x] 2.2 `specs/spotify-playback/spec.md` delta — MODIFIED
  "Voice-initiated Spotify track, album, artist, and playlist playback"
  requirement: document the bare-play resume/cold-replay/clarify/
  error-mapping behaviour, plus four new scenarios.
- [x] 2.3 `openspec validate spotify-bare-play-resume`.

## 3. Critic review follow-ups

- [x] 3.1 (Blocker) `spotify-speaker-reclaim`'s requirement scope ("a
  user-initiated `play_spotify`", not narrowed to entity-ful plays) was
  unmet on the cold-replay leg — extracted `lookup_device_and_play(ctx,
  spotify, search, label)` from `resolve_and_play`'s prior inline device-
  lookup/reclaim/transfer+play/drift-recovery steps and had
  `try_resume_bare_play`'s cold-replay leg call it too, so a hijacked or
  drifted kitchen device recovers identically for bare and entity-ful
  plays. `try_resume_bare_play`'s return type changed to
  `Result<Option<String>, SkillFailure>` (was `SpotifyError`) so the
  warm-resume error arm and the cold-replay leg's already-spoken failures
  compose without a second mapping pass. Added
  `bare_play_cold_replay_device_miss_triggers_reclaim_and_retried_play_succeeds`
  and `bare_play_cold_replay_transfer_500_recovers_via_drift_and_retries`
  (mirroring `spotify_drift_tests.rs`'s wiring shape). Verified red on the
  pre-fix shape (cold-replay leg calling `replay_context` directly, no
  `lookup_device_and_play`): exactly these two tests failed
  (`spotify_no_active_session` / `spotify_unreachable`, no reclaim/
  force-stop signalled) while the other five bare-play tests stayed
  green, isolating the gap before restoring the real fix (green).
- [x] 3.2 (Should-fix) Documented the `try_resume_bare_play` /
  `resume_spotify` warm/cold/seek duplication in `proposal.md` as an
  accepted trade-off (different error types across the voice-skill vs
  MCP-JSON layers) rather than extracting a shared helper; noted
  `resume_spotify`'s own cold replay still lacks reclaim/drift recovery
  as a pre-existing, not-fixed-here gap.
- [x] 3.3 (Should-fix) `proposal.md` — added the cold-replay staleness
  trade-off (`last_spotify` is process-lifetime, never expires, always
  replays from position 0) as an accepted limitation.
- [x] 3.4 (Should-fix) Added a `wiremock::matchers::body_string("")`
  assertion to `bare_play_with_live_session_warm_resumes_and_confirms` so
  the "no body/context" claim about the warm-resume PUT is actually
  tested.
- [x] 3.5 (Should-fix) `spotify_bare_play_clarify_outcome` now takes
  `heard_text` and threads it into `Clarification::original_query`,
  `result`, and `activation_args` — parity with `bbc_clarify_outcome` for
  the nightly turn audit.
- [x] 3.6 Added a one-line note in `proposal.md` that the no-session
  clarify branch depends on follow-up capture, which issue 02 records as
  fragile (VAD bails on short replies) — accepted, tracked there, not a
  new risk.
- [x] 3.7 `cargo test -p radiobox-orchestrator --lib` green (full lib
  suite, no regressions) after all of the above.
- [x] 3.8 `openspec validate spotify-bare-play-resume --strict`.

## 4. Verify

- [x] 4.1 `make test-local` — full local gate, exit 0. — Done 2026-07-25, exit 0.
- [x] 4.2 `make test-all` (local + Fusion VM) before calling this done,
  per repo convention. — Done 2026-07-25 (end-of-loop gate): make test-all green — local leg + VM e2e make-exit=0.
