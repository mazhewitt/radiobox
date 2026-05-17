# Orchestrator integration tests blocked by pre-existing test Config break

Status: needs-triage
Filed: 2026-05-18
Source: §14.3 of `openspec/changes/playback-control-skip-volume`

## What

Every integration test under `crates/radiobox-orchestrator/tests/` that
constructs a `Config { ... }` literal fails to compile with:

```
error[E0063]: missing fields `control_group_jid` and `whatsapp_inbound_lru_size`
              in initializer of `Config`
```

Confirmed identical on `main` via `git stash` 2026-05-17 — pre-existing,
not introduced by `playback-control-skip-volume`. Affects (incomplete list):

- `tests/mcp_contract.rs`
- `tests/mcp_spotify_contract.rs`
- `tests/mcp_resolver_contract.rs`
- `tests/level4_e2e.rs`
- `tests/level4_http_e2e.rs`
- `tests/http_listen*.rs`
- `tests/http_say_*.rs`
- `tests/http_tool_schemas.rs`
- `tests/preferences_plumbing.rs`
- `tests/corpus_routing_matrix.rs`
- `tests/router_weather_registration.rs`
- `tests/http_common/mod.rs`

## Why it matters

`playback-control-skip-volume` §14 surfaced a real production bug: the
HTTP success handler in `crates/radiobox-orchestrator/src/http.rs` was
silently ignoring `outcome.confirmation`, so several `playback_control`
refusal branches went mute (BBC skip refusal, restart refusal, live
restart success). The lib unit tests asserted the outcome's shape
(`.confirmation.is_some()`) but no integration test asserted that TTS
actually fired from a real HTTP request. The bug would have been caught
by `mcp_contract.rs` if it compiled.

## Fix

Update each broken test file to populate the two new `Config` fields
(`control_group_jid: String::new()` and `whatsapp_inbound_lru_size: 256`
match the existing test defaults in `playback_control.rs`'s
`test_config()`). Then add the §14.3 regression:

> Posting a "skip" utterance to `/listen` with `current_provider=Bbc`
> SHALL produce an HTTP response whose `result.tts.confirmation` is
> populated (canned or Piper diagnostic), proving the orchestrator
> actually dispatched the refusal phrase.

Same pattern would also re-cover the BBC live-restart success TTS and
the restart_refusal_envelope helper.

## Out of scope for `playback-control-skip-volume`

The §14 code fix is shipped and validated end-to-end against the kitchen
Pi (§12.7 + §12.8 passed audibly). The missing integration-test gate is
a separate concern about the orchestrator's test infrastructure, not the
dispatch path.
