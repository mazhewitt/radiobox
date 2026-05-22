## ADDED Requirements

### Requirement: Voice and MCP playback control share a single provider-routing implementation

The orchestrator SHALL implement provider-aware playback verbs (skip / next, previous, restart, volume up / down, back-to-live) in exactly one module — `crates/radiobox-orchestrator/src/playback_ops/` — that reads `current_provider` from `ServerState` and dispatches internally to the Spotify client or to `resolve::*` (including any `schedule_cache` lookups required for BBC live rewind).

The voice path (`skills/playback_control/*`) and the MCP path (`http/playback.rs`'s `execute_playback_control` + its `dispatch_*_mcp` helpers) SHALL both call into `playback_ops::*` for these verbs, and SHALL NOT re-branch on `current_provider` or re-call `spotify_client.*` / `resolve::*` for skip, restart, volume, or back-to-live themselves. Voice-specific concerns (e.g. the parallel Piper TTS used on `back_to_live`) and MCP-specific concerns (e.g. shaping the result into the MCP envelope) MAY live in their respective adapters, but the provider-routing decision SHALL NOT.

This requirement does not change any externally observable behavior: MCP envelopes, voice `SkillOutcome` shapes, ALSA volume call sites, resolver HTTP calls, Spotify client calls, and `current_provider` write semantics are all preserved.

#### Scenario: Provider-aware verbs route through playback_ops, not direct provider calls

- **WHEN** an operator runs `git grep -nE 'spotify_client\.(next|previous|restart_track)|resolve::(seek|playback_state|schedule)\b' crates/radiobox-orchestrator/src/` excluding the `playback_ops/` directory and `#[cfg(test)]` modules
- **THEN** there are no matches in `crates/radiobox-orchestrator/src/skills/playback_control/{skip,restart,volume,back_to_live}.rs`
- **AND** there are no matches in `crates/radiobox-orchestrator/src/http/playback.rs` for the skip / restart / volume / back-to-live branches of `execute_playback_control`

#### Scenario: Voice skip on Spotify and MCP skip on Spotify produce the same provider call

- **GIVEN** `current_provider == Spotify` and `spotify_client.is_degraded()` returns `None`
- **WHEN** the voice path invokes `PlaybackAction::Next` via the playback_control skill
- **AND** an MCP client POSTs `{ "action": "next" }` to `/mcp/tools/playback_control`
- **THEN** both paths call `spotify_client.next()` exactly once via `playback_ops::skip(SkipDirection::Next)`
- **AND** neither adapter calls `spotify_client.next()` directly

#### Scenario: Voice restart on BBC live and MCP restart on BBC live share the schedule-cache lookup

- **GIVEN** `current_provider == Bbc` and resolver `/state` reports a live `stationId`
- **WHEN** the voice path invokes `PlaybackAction::Restart` via the playback_control skill
- **AND** an MCP client POSTs `{ "action": "restart" }` to `/mcp/tools/playback_control`
- **THEN** both paths perform the schedule-cache lookup, the "today / yesterday fallback" programme resolution, and the `RelativeBackFromLive` seek through a single call to `playback_ops::restart()`
- **AND** the schedule-cache write (on a miss) happens exactly once per call

#### Scenario: Adding a new provider-aware verb only requires editing playback_ops

- **GIVEN** a new provider-aware playback verb is added to `PlaybackControlRequestAction`
- **WHEN** the verb is implemented in `playback_ops::*` and the voice and MCP adapters are updated to call it
- **THEN** no `current_provider` branch is added to either `skills/playback_control/*` or `http/playback.rs` for that verb
- **AND** the provider-routing tests for the verb live next to `playback_ops::*`, not next to the adapters
