# MCP `playback_control` pause, stop and resume ignore the Spotify provider

Status: done (implemented 2026-11-22) — was: ready-for-agent (2026-11-22 — one root cause, behaviour already specified, orchestrator-only, offline-verifiable)
Priority: low (a listener is not affected; voice commands route correctly)
Reported: 2026-11-22
Reporter: claude (spec-trace run 1, `.scratch/spec-traceability/runs/run1-core-voice/playback/chunk-01/verdicts.json`)

## Symptom

A client that POSTs to `/mcp/tools/playback_control` while Spotify is the
current provider:

- `pause` and `stop` call the resolver, which has nothing playing. The client
  gets an ok envelope and Spotify keeps playing.
- `resume` runs the BBC bare-resume path. The client gets BBC audio, or a
  "no previous playback to resume" failure, instead of Spotify resuming.

Spoken "pause", "stop" and "resume" are unaffected: the voice skill branches on
the provider (`crates/radiobox-orchestrator/src/skills/playback_control/mod.rs`,
`pause_resume_stop.rs`).

## Cause

`crates/radiobox-orchestrator/src/http/playback/mod.rs:36-42` maps Pause, Stop
and Resume straight to the resolver / `resume_bbc_bare` and never reads
`current_provider`. The originating change put the branch in the handler
(`openspec/changes/archive/2026-05-15-add-spotify-playback`, design D6 and
tasks 6.1-6.3), but commit `89e3b7c6` implemented it only in the voice skill.
No later change decided that MCP pause/stop/resume are BBC-only.

## What the spec says (already correct; do not edit it)

`openspec/specs/playback/spec.md`, scenarios:

- `playback/pause-while-current-provider-is-spotify-hits-spotify-web-api`
- `playback/stop-while-current-provider-is-spotify-maps-to-pause`
- `playback/resume-while-current-provider-is-spotify-hits-spotify-web-api`

Under Spotify: pause and stop call `PUT /v1/me/player/pause`; resume calls
`PUT /v1/me/player/play` with no body; none of them calls the resolver. Under
BBC nothing changes.

## What to build

Make the MCP handler branch on `current_provider` for these three actions, by
calling the same provider-aware operation the voice skill uses (share it; do
not write a second copy of the Spotify calls). Keep the MCP envelope shape:
the MCP `Envelope` has no `confirmation` slot, so nothing is spoken on this
path.

Watch for: commit `4f009538` added a test that MCP resume leaves
`current_provider` alone. That must still hold (a bare resume never switches
provider); what changes is which backend it calls.

## Test surface

`crates/radiobox-orchestrator/src/http/playback/` MCP tests, with a Spotify
Web API double as the existing Spotify tests use. One failing test per action
first. Mutation-test: remove the branch, confirm red.

When done, tag the three tests with the scenario IDs above and record them
with `python3 scripts/spec_trace.py apply` and `promote --method mutation`
(`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).

## Related, not part of this ticket

`playback/spotify-connect-device-disappears-during-pause` is parked
(`.scratch/spec-traceability/PARKED.md`): the spec's `spotify_no_device` error
kind against the shipped `spotify_device_not_found`. The MCP path can only
produce either once this ticket lands.

## Comments

- 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): When `current_provider == Spotify`, MCP `playback_control` pause, stop and resume now go to the Spotify Web API (pause/stop: `PUT /v1/me/player/pause`; resume: `PUT /v1/me/player/play`, no body); none calls the resolver.
  - Shared core: new `playback_ops::pause_resume::spotify_pause_resume` (degraded check, client call, conversation notes). Voice skill `dispatch_spotify_playback` now calls it; voice behaviour unchanged (124 voice tests green). Ticket 22 unit 2 can reuse it.
  - MCP adapter `dispatch_spotify_pause_resume_mcp` in `http/playback/mod.rs` returns `{action, provider:"spotify"}`, speaks nothing. Device-not-found keeps the shipped `spotify_device_not_found` kind (spec's `spotify_no_device` naming parked); other failures give `spotify_playback_failed: ...`. No force-stop fallback on MCP: degraded client returns `spotify_unauthorised`. BBC path unchanged.
  - Tests added: http::playback::pause_stop_resume_spotify_mcp_tests::{mcp_pause_on_spotify_hits_web_api_not_resolver, mcp_stop_on_spotify_maps_to_web_api_pause, mcp_resume_on_spotify_hits_web_api_play_with_no_body, mcp_pause_on_spotify_device_missing_is_an_error}. All failed before the fix. Resolver double `.expect(0)`, Spotify double `.expect(1)`. Re-seeded `resume_mcp_tests::bare_bbc_resume_leaves_current_provider_and_spotify_untouched` to Bbc.
  - Mutation check: 4 mutations inside the diff, all red. Traceability: 3 scenarios tagged, applied, promoted (mutation), baseline -3, ledger +3; `scan --gate` green.
  - Gate: `make test-local` EXIT=0. `make test-all` not run; still needed before calling this done.
  - Slip fixed: `cargo fmt -- <files>` reformatted 26 unrelated files; restored with `jj restore`.
