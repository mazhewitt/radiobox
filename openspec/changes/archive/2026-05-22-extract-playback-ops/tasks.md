## 1. Scaffold `playback_ops` module (mac-studio / orchestrator crate)

- [x] 1.1 Create `crates/radiobox-orchestrator/src/playback_ops/mod.rs` with `PlaybackOpsError` enum (6 variants with exact MCP-contract Display strings). Per-verb outcome enums and function signatures deferred to their respective groups — `mod.rs` declares the four submodules and they exist as empty placeholders.
- [x] 1.2 Wire `pub mod playback_ops;` into `crates/radiobox-orchestrator/src/lib.rs` (alphabetical position between `on_demand` and `playback_intent`). `cargo check -p radiobox-orchestrator` is green.
- [x] 1.3 Add `crates/radiobox-orchestrator/src/playback_ops/{skip.rs, restart.rs, volume.rs, back_to_live.rs}` as placeholder files (doc-comment only, no signatures yet — signatures land with their outcome enums in groups 2/4/6/8). Declared module-private from `mod.rs`.

## 2. Skip — move provider routing into `playback_ops::skip`

- [x] 2.1 Define `SkipDirection { Next, Previous }` and `SkipOutcome { SpotifyOk, BbcNotSupported }` in `playback_ops/skip.rs`.
- [x] 2.2 Port the Spotify branch (degraded check → `spotify_client.next()` / `previous()` → map `SpotifyError` into `PlaybackOpsError`) and the BBC graceful-refusal branch from `http/playback.rs::dispatch_skip_mcp` into `playback_ops::skip`.
- [x] 2.3 Add `#[cfg(test)]` unit tests in `playback_ops/skip.rs` covering: BBC → `BbcNotSupported`; Spotify degraded → `PlaybackOpsError::SpotifyUnauthorised`; Spotify OK → `SpotifyOk`; Spotify `NoActiveSession` → `PlaybackOpsError::SpotifyNoActiveSession`; Spotify generic err → `PlaybackOpsError::SpotifySkipFailed`.

## 3. Skip — narrow voice and MCP adapters

- [x] 3.1 Rewrite `crates/radiobox-orchestrator/src/skills/playback_control/skip.rs` so its Next/Previous handlers call `playback_ops::skip(state, SkipDirection::*)`, then map `SkipOutcome` / `PlaybackOpsError` into the existing `SkillOutcome` / `SkillFailure` shapes. No `current_provider` branch, no `spotify_client.*` or `resolve::*` call.
- [x] 3.2 Rewrite `dispatch_skip_mcp` in `crates/radiobox-orchestrator/src/http/playback.rs` to call `playback_ops::skip`, then map `SkipOutcome` into the existing `json!({ "action": ..., "provider": ..., "status": ... })` envelopes and `PlaybackOpsError` into `AppError::PlaybackFailed` with the existing `spotify_unauthorised:` / `spotify_no_active_session:` / `spotify_skip_failed:` prefix strings.
- [x] 3.3 Move provider-routing test cases out of `skills/playback_control/router_tests.rs` (or per-verb test modules) for skip. Adapter tests narrow to "calls `playback_ops::skip` with the right `SkipDirection`" + "wraps `SkipOutcome` correctly".
- [x] 3.4 Run `cargo test -p radiobox-orchestrator` and confirm the migrated skip tests pass.

## 4. Volume — collapse the single `resolve::host_volume` call site into `playback_ops::volume`

Volume is not provider-routed in the tree today (§D9 — both providers go through `resolve::host_volume`; the Spotify Web API volume endpoint is forbidden and asserted `.expect(0)` in tests). It lives in `playback_ops` for discoverability — playback controls belong together — but the shape is a straight pass-through, not a provider branch.

- [x] 4.1 Define `VolumeDelta` (i32, signed) and `VolumeOutcome { volume_percent: u8, clamped: bool }` in `playback_ops/volume.rs`. No per-provider variants — the adapter labels the envelope from `current_provider`.
- [x] 4.2 Implement `playback_ops::volume(state, VolumeDelta)` as a thin call into `resolve::host_volume(&state.config, delta)`, mapping `Ok` to `VolumeOutcome` and `Err` to `PlaybackOpsError::ResolverVolumeFailed`. The ±10 default delta lives in the adapter (chosen from `VolumeUp` / `VolumeDown`), not here.
- [x] 4.3 Unit test for the happy path (wiremock resolver, asserts the single `POST /volume/host` call shape) and the error path (resolver 5xx → `PlaybackOpsError::ResolverVolumeFailed`).

## 5. Volume — narrow voice and MCP adapters

- [x] 5.1 Rewrite `skills/playback_control/volume.rs` to call `playback_ops::volume`, then wrap into `SkillOutcome` (preserving the existing silent-success / `speak_error` failure behavior and the `provider: "spotify"|"bbc"` envelope label).
- [x] 5.2 Rewrite `dispatch_volume_mcp` in `http/playback.rs` to call `playback_ops::volume`. Preserve the existing JSON envelope shape including the `provider` label.
- [x] 5.3 Move the host-volume HTTP-shape tests under `playback_ops/volume.rs`. Adapter tests narrow to "wraps `VolumeOutcome` into the expected `SkillOutcome` / JSON envelope" and "labels the envelope from `current_provider`".

## 6. BackToLive — move provider routing into `playback_ops::back_to_live` (split precheck + seek)

BackToLive does a single `seek(LiveEdge)` — no schedule lookup, no programme resolution (those belong to restart). The voice path fires a parallel Piper TTS *only during the seek* to cover mpv's kill-and-respawn audible gap; early-exit refusals (Spotify, on-demand, idle, resolver-unavailable) must NOT trigger the TTS. To preserve that timing while sharing provider routing, `playback_ops` exposes two functions instead of one: a precheck that classifies eligibility, and a seek that does the side effect. Voice adapter `tokio::join!`s the seek with TTS; MCP adapter calls them sequentially.

- [x] 6.1 Define `BackToLivePrecheck { LiveReady, NotApplicableSpotify, ResolverUnavailable, NothingPlaying, OnDemandNoOp }` and `BackToLiveSeekOutcome { Ok { swapped: bool }, NothingPlaying, OutOfBuffer }` in `playback_ops/back_to_live.rs`. Seek-call failures map to `PlaybackOpsError::ResolverSeekFailed`.
- [x] 6.2 Port the dispatch logic from `http/playback.rs::dispatch_back_to_live_mcp` into two functions:
  - `playback_ops::back_to_live_precheck(state)` — Spotify check → resolver `/state` → returns `LiveReady` if BBC live, otherwise the appropriate refusal variant.
  - `playback_ops::back_to_live_seek(state)` — Calls `seek(LiveEdge)` and maps `SeekOutcome` to `BackToLiveSeekOutcome` or `PlaybackOpsError::ResolverSeekFailed`. Does NOT invoke Piper TTS (that stays in the voice adapter).
- [x] 6.3 Unit tests for precheck (Spotify → `NotApplicableSpotify`; resolver `/state` Err → `ResolverUnavailable`; idle/stopped → `NothingPlaying`; no stationId → `OnDemandNoOp`; live → `LiveReady`) and for seek (`Ok { swapped: true }`, `Ok { swapped: false }`, `NothingPlaying` from NoActiveLivePlayback, `OutOfBuffer` defensive arm, resolver 5xx → `ResolverSeekFailed`).

## 7. BackToLive — narrow voice and MCP adapters

- [x] 7.1 Rewrite `skills/playback_control/back_to_live.rs` to: (1) call `playback_ops::back_to_live_precheck` and short-circuit refusal paths with the existing spoken phrases; (2) on `LiveReady`, `tokio::join!(playback_ops::back_to_live_seek(state), dispatch_confirmation(state, "returning to live"))` — preserves parallel TTS-with-seek timing exactly as today; (3) map `BackToLiveSeekOutcome` into the existing envelope (`swapped`, `kind: "live"`, `provider: "bbc"`, TTS diagnostic in `result["tts"]`, `note_provider_playing(Bbc)` on success). On `ResolverSeekFailed`, surface the TTS diagnostic in `result["tts"]` and suppress the duplicate refusal confirmation.
- [x] 7.2 Rewrite `dispatch_back_to_live_mcp` in `http/playback.rs` to call `back_to_live_precheck` then (on `LiveReady`) `back_to_live_seek` sequentially — no TTS — mapping to the existing JSON envelope shapes (`status: "not_applicable"` for Spotify/on-demand / `"resolver_unavailable"` / `"nothing_playing"` / `"seek_failed"` for OutOfBuffer / success with `swapped`). Seek 5xx → `AppError::PlaybackFailed` with `resolver_seek_failed:` prefix.
- [x] 7.3 Add an adapter-level test asserting the voice path invokes the TTS scheduler exactly once on `BackToLiveSeekOutcome::Ok`, zero times on early-exit refusals, and the MCP path never touches the TTS scheduler.
- [x] 7.4 Migrate back-to-live routing tests under `playback_ops/back_to_live.rs`.

## 8. Restart — move provider routing into `playback_ops::restart` (largest port)

- [x] 8.1 Define `RestartOutcome { SpotifyOk, BbcOnDemandOk, BbcLiveOk { rewound_s, programme_title }, NothingPlaying, ResolverUnavailable, ScheduleUnavailable, RewindOutOfBuffer, OnDemandSeekFailed }` in `playback_ops/restart.rs`.
- [x] 8.2 Port the Spotify branch (`spotify_client.restart_track()` with degraded / no-active-session / generic mapping) from both `http/playback.rs::dispatch_restart_mcp` and `skills/playback_control/restart.rs` into `playback_ops::restart`.
- [x] 8.3 Port the BBC on-demand branch (resolver `/state` → no `stationId` → `seek(absolute, 0)` with all `SeekOutcome` cases) into `playback_ops::restart`.
- [x] 8.4 Port the BBC live branch (resolver `/state` → `stationId` → schedule-cache read → schedule fetch on miss → today / yesterday programme resolution → `seek(RelativeBackFromLive, delta_s)` with all `SeekOutcome` cases) into `playback_ops::restart`. Preserve the exact cache write semantics.
- [x] 8.5 Unit tests covering each `RestartOutcome` variant plus the today / yesterday schedule fallback (constructed `schedule_cache` with a programme spanning midnight UTC).
- [x] 8.6 Unit test asserting two back-to-back restart calls on the same live station make exactly one `resolve::schedule` call (the second hits the cache).

## 9. Restart — narrow voice and MCP adapters

- [x] 9.1 Rewrite `skills/playback_control/restart.rs` (currently ~790 lines) to call `playback_ops::restart`, then map `RestartOutcome` into `SkillOutcome` + the existing spoken-confirmation text. Remove all `current_provider` branching and direct `spotify_client.*` / `resolve::*` calls from this file.
- [x] 9.2 Rewrite `dispatch_restart_mcp` in `http/playback.rs` to call `playback_ops::restart`, then map `RestartOutcome` into the existing JSON envelopes (preserving every `status` string: `"nothing_playing"`, `"resolver_unavailable"`, `"schedule_unavailable"`, `"rewind_out_of_buffer"`, `"seek_failed"`, success shapes with `rewound_s` + `programme_title` for live, `kind: "on_demand"` for on-demand).
- [x] 9.3 Migrate restart routing tests under `playback_ops/restart.rs`. Adapter tests narrow to "calls `playback_ops::restart`" + "wraps outcome correctly".

## 10. Error-string preservation gate

- [x] 10.1 Focused test `playback_ops_error_to_app_error_mapping::every_variant_preserves_its_mcp_contract_prefix` lives in `http/playback.rs` and asserts the exact `AppError::PlaybackFailed.message` for every `PlaybackOpsError` variant: `spotify_unauthorised:`, `spotify_no_active_session:`, `spotify_device_not_found:`, `spotify_skip_failed:`, `spotify_restart_failed:`, `resolver_seek_failed:`, `resolver_volume_failed:`. Per-verb adapter tests in `skip_mcp_tests` / `volume_mcp_tests` / `restart_mcp_tests` cover the end-to-end pipeline for the variants reachable from each verb.

## 11. Anti-drift gate (spec scenario 1)

- [x] 11.1 Implemented as `playback_ops::tests::adapters_do_not_call_forbidden_provider_apis_directly` in `playback_ops/mod.rs`. Reads each adapter file, strips everything from the first `#[cfg(test)]` onwards, applies the regex `spotify_client\.(next|previous|restart_track)|resolve::(seek|playback_state|schedule)\b`, asserts zero matches.
- [x] 11.2 Test runs as part of `cargo test -p radiobox-orchestrator --lib` and passes.

## 12. Integration verification

- [x] 12.1 `make test-local` passes (implied by 12.2 also passing).
- [x] 12.2 `make test-all` (local + UTM) passes.
- [x] 12.3 `make deploy-utm` passes.

## 13. Documentation

- [x] 13.1 Added module doc-comment at the top of `crates/radiobox-orchestrator/src/playback_ops/mod.rs` summarising what the module owns, plus the `back_to_live` precheck/seek split rationale.
- [x] 13.2 Updated `crates/radiobox-orchestrator/src/skills/playback_control/mod.rs` head-of-file doc comment to point at `playback_ops` as the dispatch owner for skip / restart / volume / back-to-live (replaces the previous per-verb sub-module descriptions with a single line pointing at the seam).
- [ ] 13.3 Once the change archives, delete `.scratch/orchestrator-playback-ops-above-resolve/` (the original triage note).
