## Context

Provider-aware playback verbs in the orchestrator live in two parallel dispatchers:

- **Voice path** — `crates/radiobox-orchestrator/src/skills/playback_control/{skip,restart,volume,back_to_live}.rs`. Each module reads `*state.current_provider.read().await`, branches on `Provider::{Spotify, Bbc}`, and calls either `spotify_client.*` or `resolve::*`. `restart.rs` (~790 lines) also drives the BBC `schedule_cache` for live-radio rewind. The skill wraps the result in `SkillOutcome` and may schedule a parallel Piper TTS (used by `back_to_live`).
- **MCP path** — `crates/radiobox-orchestrator/src/http/playback.rs`. `execute_playback_control` keeps direct `resolve::*` calls for pause / stop / resume, but delegates skip / restart / volume / back-to-live to `dispatch_skip_mcp` / `dispatch_restart_mcp` / `dispatch_volume_mcp` / `dispatch_back_to_live_mcp`. Each of these re-implements the same provider branches as the corresponding voice module, then shapes a `Value` envelope.

The duplicated decision is "given `current_provider`, what should this verb actually do?" The duplicated state read is `state.current_provider`. The duplicated downstream calls are `spotify_client.{next, previous, restart_track}`, `resolve::{seek, playback_state, schedule}`, and the host-volume HTTP call. `back-to-live` already drifted briefly between the two paths during live-radio rewind work — the kind of bug a single seam would have made impossible.

This change extracts that shared decision into `playback_ops::*` and turns both paths into thin adapters. No spec-level observable behavior changes; the refactor encodes a single new internal invariant (specs/playback/spec.md): the two paths share one provider-routing implementation.

## Goals / Non-Goals

**Goals:**

- Single owner of provider-aware dispatch for skip, restart, volume, back-to-live: `crates/radiobox-orchestrator/src/playback_ops/`.
- Voice skill and MCP handler become thin adapters: they translate input shapes (utterance vs `PlaybackControlRequestAction`), call `playback_ops::*`, and shape output (`SkillOutcome` vs `Value` envelope). Neither branches on `current_provider` for these verbs.
- Provider-routing tests move next to `playback_ops::*` so coverage doesn't depend on which adapter is being exercised.
- No change to: MCP envelope JSON shapes, voice `SkillOutcome` shapes, ALSA mixer call sites, resolver HTTP surface, Spotify client surface, `current_provider` write rules, schedule-cache semantics, the Piper TTS the voice path schedules for `back_to_live`.

**Non-Goals:**

- Refactoring pause / stop / resume. These either don't branch on provider in the same way (pause/stop go through `resolve::*` directly for BBC and `pause_resume_stop.rs` for Spotify), or the voice path already delegates to `execute_playback_control` for the BBC branch (mod.rs line 27: `use crate::http::execute_playback_control`). They can be folded into `playback_ops` later if it pays off, but they are not the source of the drift problem.
- Touching the `resolve::*` module surface. The companion `.scratch/orchestrator-resolve-namespace-split/` change does that; `playback_ops` is designed to absorb that rename without leaking it to the adapters.
- Adding new playback verbs or changing the matrix of which (verb, provider) pairs are supported.
- Changing the `Provider` enum, `current_provider` read/write rules, or activations-buffer recording.

## Decisions

### Decision 1: Module shape — `playback_ops/` directory, one file per verb

Use a `playback_ops/mod.rs` plus `playback_ops/{skip.rs, restart.rs, volume.rs, back_to_live.rs}` rather than a single `playback_ops.rs`. Rationale: `restart.rs` in particular pulls in `schedule_cache`, the today/yesterday programme-resolution logic, and three distinct `SeekOutcome` shapes — splitting matches the existing per-verb split in `skills/playback_control/`. The public surface from `mod.rs` is:

```rust
pub async fn skip(state: &Arc<ServerState>, dir: SkipDirection) -> Result<SkipOutcome, PlaybackOpsError>;
pub async fn restart(state: &Arc<ServerState>) -> Result<RestartOutcome, PlaybackOpsError>;
pub async fn volume(state: &Arc<ServerState>, delta: VolumeDelta) -> Result<VolumeOutcome, PlaybackOpsError>;
pub async fn back_to_live(state: &Arc<ServerState>) -> Result<BackToLiveOutcome, PlaybackOpsError>;
```

Alternative considered: single `playback_ops.rs` with all four functions. Rejected because `restart` alone is ~200 lines (live-radio schedule lookup, fallback to yesterday, three `SeekOutcome` cases) and would dominate the file.

### Decision 2: Return a structured outcome, not pre-shaped `Value` or `SkillOutcome`

`playback_ops::*` returns a verb-specific enum (e.g. `RestartOutcome::SpotifyOk`, `RestartOutcome::BbcLiveOk { rewound_s, programme_title }`, `RestartOutcome::NothingPlaying`, `RestartOutcome::ResolverUnavailable`, `RestartOutcome::ScheduleUnavailable`, `RestartOutcome::RewindOutOfBuffer`, `RestartOutcome::OnDemandSeekFailed`) plus an error type for genuine errors. The voice adapter maps the outcome into `SkillOutcome` + optional TTS; the MCP adapter maps the outcome into a `Value` envelope.

Rationale: the two adapters need different wrappings (voice TTS strings vs JSON status strings) but they need *the same* set of distinct outcomes. Pushing a `Value` up to the voice adapter would force it to re-parse JSON, and pushing a `SkillOutcome` up to the MCP adapter would force it to unwrap a voice-specific envelope. A typed outcome enum lets each adapter pattern-match exhaustively, which the compiler will check.

Alternative considered: return `Value` and have the voice adapter pattern-match on `status` strings. Rejected because it's stringly-typed and loses exhaustiveness checks. Alternative considered: return `SkillOutcome` and have the MCP adapter strip it. Rejected because it couples the dispatcher to voice concerns (TTS strings).

### Decision 3: Errors via a dedicated `PlaybackOpsError`, mapped at the adapter edge

`playback_ops::*` returns `Result<_, PlaybackOpsError>` for the genuinely-erroring paths (Spotify degraded / no active session / API failure; resolver seek failure). The MCP adapter maps `PlaybackOpsError` into `AppError::PlaybackFailed { tool: Some("playback_control"), message: ... }`, preserving the exact `spotify_unauthorised: ...`, `spotify_no_active_session: ...`, `spotify_skip_failed: ...`, and `resolver_seek_failed: ...` strings already in `http/playback.rs`. The voice adapter maps `PlaybackOpsError` into `SkillFailure` with the kind it already uses today.

Rationale: keeping the error type out of `AppError` and `SkillFailure` lets `playback_ops` live without depending on either adapter's error type. The string format is preserved because tests and downstream MCP consumers may assert on those substrings.

Alternative considered: return `AppError` directly. Rejected because `AppError` is an HTTP-layer concern and would make `playback_ops` depend on the HTTP module.

### Decision 4: Test placement — provider-routing tests under `playback_ops/`, adapter tests narrowed

The cases currently in `skills/playback_control/router_tests.rs` (and any per-verb modules) that exercise *provider routing* (Spotify-degraded short-circuit, BBC live restart with schedule-cache hit/miss, BBC on-demand restart, etc.) move under `crates/radiobox-orchestrator/src/playback_ops/<verb>.rs#[cfg(test)]` and call `playback_ops::*` directly with a constructed `ServerState`.

Adapter tests are reduced to two narrow concerns per adapter:
1. Did the adapter call the right `playback_ops::*` function with the right inputs?
2. Did the adapter wrap the outcome correctly (correct `SkillOutcome` for voice / correct JSON envelope for MCP)?

Rationale: today's coverage runs the full provider routing through the skill router or HTTP layer, which is slow and ties the test to the adapter's input/output format. Moving the routing tests down to `playback_ops` makes them fast and adapter-agnostic.

Alternative considered: leave tests at the adapter level and add a thin layer of `playback_ops` unit tests on top. Rejected because that keeps the slow tests and duplicates coverage.

### Decision 5: Land before `resolve::*` namespace split

The companion `.scratch/orchestrator-resolve-namespace-split/` change reorganises `resolve::*` into `resolve::playback::*` etc. This refactor lands first against the current flat `resolve::*` surface. After the namespace split lands, only `playback_ops/*.rs` imports need updating — the adapters never see the change.

Rationale: the namespace split is independent. Sequencing this one first proves the `playback_ops` boundary is the right one (the adapters genuinely don't need to know about `resolve::*` names).

Alternative considered: wait for the namespace split. Rejected because it adds an unnecessary dependency between two refactors that don't share code.

## Risks / Trade-offs

- **[Risk] Error-string drift on the MCP path** → Mitigation: a `PlaybackOpsError` → `AppError::PlaybackFailed` mapping test asserting the exact prefix strings (`spotify_unauthorised:`, `spotify_no_active_session:`, `spotify_skip_failed:`, `spotify_restart_failed:`, `resolver_seek_failed:`) lands alongside the refactor. The MCP envelope's `message` field is observable to clients and must not change.
- **[Risk] BackToLive Piper TTS regression** → Mitigation: the voice adapter for `back_to_live` keeps the parallel `tts.speak(...)` call it has today; an integration test under the voice adapter asserts that on a successful `BackToLiveOutcome::Ok` the TTS scheduler is invoked once. The MCP path keeps its "no TTS" behavior — a parallel test asserts the MCP adapter does not touch the TTS scheduler.
- **[Risk] Schedule-cache double-population** → Mitigation: the cache write on a miss lives in `playback_ops::restart`, called exactly once per restart attempt. A unit test asserts that two restart calls back-to-back (first one populates the cache, second one hits it) make exactly one `resolve::schedule` call.
- **[Trade-off] `playback_ops` returns verb-specific enums, not a uniform `Outcome`** → Each verb has different success/failure shapes (`restart` distinguishes live vs on-demand and carries `rewound_s`; `skip` is uniform Ok/refusal; `volume` carries the new level). A unified enum would either be a sum-of-all-variants (loose typing) or a generic with phantom data (over-engineered). Per-verb enums match how the adapters need to pattern-match anyway.
- **[Trade-off] Two-adapter shape preserved** → A reasonable alternative is to collapse the voice adapter and MCP adapter into a single one that returns "a thing the voice path wraps as `SkillOutcome` and the MCP path wraps as `Value`." That's `playback_ops` itself — and the wrapping logic genuinely differs (TTS for voice, no TTS for MCP). Keeping two adapters is the lowest-friction shape.
