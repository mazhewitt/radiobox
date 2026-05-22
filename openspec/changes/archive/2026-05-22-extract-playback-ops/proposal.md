## Why

Provider-aware playback verbs (skip, restart, volume, back-to-live) are dispatched twice: once in the voice path under `skills/playback_control/{skip,restart,volume,back_to_live}.rs` and again in the MCP path under `http/playback.rs` (`dispatch_skip_mcp`, `dispatch_restart_mcp`, `dispatch_volume_mcp`, `dispatch_back_to_live_mcp`). Both adapters re-implement the same provider routing on top of `resolve::*` and `spotify_client.*`. The interface they want — *playback control that knows which provider owns playback* — exists nowhere, so every new verb has to be added in two places and kept in sync. `back-to-live` already drifted briefly between the two paths during live-radio rewind work.

This change extracts a `playback_ops` module that sits above `resolve::*` and the Spotify client, so the voice skill and the MCP handler become thin adapters over a single shared dispatcher. Phase 3 (Migration to on-VM containers) — no spec-level behavior change, purely an internal architecture refactor on the orchestrator (Rust, Mac Studio deployment target).

## What Changes

- Add a new orchestrator module `playback_ops` (located under `crates/radiobox-orchestrator/src/playback_ops/`) exposing provider-aware async functions: `skip(direction)`, `restart()`, `volume(delta)`, `back_to_live()`. Each reads `current_provider` from `ServerState` and dispatches internally to `spotify_client.*` or `resolve::*` (including `schedule_cache` lookups for BBC live rewind).
- Rewrite `skills/playback_control/{skip,restart,volume,back_to_live}.rs` to be thin adapters: they normalise the utterance, call `playback_ops::*`, then wrap the result in `SkillOutcome` (including the parallel Piper TTS the voice path uses for `back_to_live`).
- Rewrite the MCP dispatch functions in `http/playback.rs` (`dispatch_skip_mcp`, `dispatch_restart_mcp`, `dispatch_volume_mcp`, `dispatch_back_to_live_mcp`) to be thin adapters: call `playback_ops::*`, then shape the result into the MCP `Value` envelope.
- Move the existing provider-routing tests so they exercise `playback_ops::*` directly. Voice-adapter and MCP-adapter tests narrow to "does this adapter call the right `playback_ops` function and wrap the result correctly".
- No new user-facing capability. No change to MCP envelopes, voice outcomes, ALSA volume behavior, or BBC schedule-cache behavior.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `playback`: add a single requirement stating that voice and MCP playback control share one provider-routing implementation (no parallel re-implementation). This is the invariant the refactor is encoding so future drift is caught at review/archive time.

## Impact

- Affected code:
  - `crates/radiobox-orchestrator/src/playback_ops/` (new)
  - `crates/radiobox-orchestrator/src/skills/playback_control/{skip,restart,volume,back_to_live}.rs` (rewritten as adapters)
  - `crates/radiobox-orchestrator/src/http/playback.rs` (rewritten `dispatch_*_mcp` as adapters; `execute_playback_control` keeps its current shape)
  - `crates/radiobox-orchestrator/src/skills/playback_control/tests_common.rs` and per-verb test modules (tests move to the `playback_ops` seam)
- No changes to: MCP envelope shapes, voice `SkillOutcome` shapes, resolver HTTP surface, Spotify client surface, `current_provider` state semantics, schedule-cache contents, ALSA mixer call sites.
- No changes outside the orchestrator crate. No resolver, satellite, or deploy changes.
- Depends on / sequences with `.scratch/orchestrator-resolve-namespace-split/` (tidies `resolve::*` into `resolve::playback::*` etc.) — that change gives `playback_ops` a sane lower edge, but this refactor can land first against the flat `resolve::*` surface; the namespace split then rewrites `playback_ops`'s internals only.
