# Orchestrator: extract `playback_ops` above resolve for shared voice + MCP dispatch

Status: needs-triage
Reported: 2026-05-21
Reporter: mazda (via improve-codebase-architecture review)

## What's there now

Playback verbs (skip, restart, volume, back-to-live) have two
parallel dispatchers that re-implement the same provider routing
on top of low-level `resolve::*` functions:

- **Voice path**: `src/skills/playback_control/{skip,restart,volume,
  back_to_live}.rs`. The skill reads `current_provider`, branches on
  Spotify vs BBC, calls `spotify_client.*` or `resolve::*`.
- **MCP path**: `src/http/playback.rs` — `dispatch_skip_mcp`,
  `dispatch_restart_mcp`, `dispatch_volume_mcp`. Same branches, same
  decisions, separately authored.

Both paths handle:

- Provider-aware skip (Spotify next/previous vs BBC refusal).
- Provider-aware restart (Spotify seek-to-0 vs BBC schedule lookup
  + seek; the latter goes through `schedule_cache`).
- Volume control with provider-aware deltas.

## Why this is friction

- "Two adapters = real seam" (LANGUAGE.md). The interface they want
  — *playback control that knows which provider owns playback* —
  exists nowhere, so it gets re-implemented twice.
- Every new playback verb has to be added in two places and kept in
  sync. The `back-to-live` verb already drifted briefly between the
  voice and MCP paths during live-radio rewind work.
- Provider-routing tests have to run through either the skill router
  or the HTTP layer to cover the logic.

## Proposed shape

A `playback_ops` module sitting above `resolve::*` and `spotify_client`:

```rust
// src/playback_ops.rs (sketch)
pub async fn skip(state: &ServerState, dir: SkipDirection) -> Result<...>;
pub async fn restart(state: &ServerState) -> Result<...>;
pub async fn volume(state: &ServerState, delta: VolumeDelta) -> Result<...>;
pub async fn back_to_live(state: &ServerState) -> Result<...>;
```

Reads `current_provider`, dispatches to Spotify client or `resolve::*`
internally. Both `playback_control` skill and the MCP handler become
thin adapters.

## Depends on / sequences with

- Sits cleanly on top of `.scratch/orchestrator-resolve-namespace-split/`
  — that one tidies `resolve::*` into `resolve::playback::*` etc.,
  which gives `playback_ops` a sane lower edge.

## Tests that should survive the refactor

- All `skills/playback_control/router_tests.rs` cases.
- The MCP-path tests in `http/playback.rs` (if any) — if none, this
  refactor is also the moment to add them at the `playback_ops` seam.

## Why this matters for adding skills

If any new skills control playback, they get `playback_ops::*` as a
narrow interface instead of "read `current_provider`, branch, pick
from 27 `resolve::*` functions."
