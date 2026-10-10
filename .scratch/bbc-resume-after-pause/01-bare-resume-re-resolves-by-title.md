# Bug: bare "resume" on BBC re-resolves by title (404) instead of unpausing

Status: done (implemented 2026-10-10) — was: ready-for-agent
Priority: high
Reported: 2026-10-10
Reporter: mazda (prod incident, turn `0905f29e-c7c8-4742-889c-a3fa6bf3d81f`)

## Symptom

With an on-demand BBC episode paused (FOOC `b006qjlq` / `m0032qlf`, paused by
voice at 15:36:51), "hey jarvis, resume" at 16:30:01 spoke an error and
played nothing.

```
orch     playback_control provider branch action="resume" provider=Bbc
resolver POST /play  -> 404 (responseTime 2.9 ms)
orch     span orch.resolve endpoint=/play ok=false
orch     span orch.recv outcome=unknown_entity route_path=claimed ok=false
wakeword dispatch ... returned HTTP 404: {"ok":false,"tool":"playback_control",...}
```

## Root cause

`crates/radiobox-orchestrator/src/http/playback/mod.rs`,
`execute_playback_control_with_delta`, the `PlaybackControlRequestAction::Resume`
arm. It never unpauses. It takes `now_playing.title` and calls
`resolve::play(ContentType::Audio | LiveRadio, title)`, which is the resolver's
**name-search** `POST /play`. An on-demand episode title is not a searchable
name, so the resolver returns 404 `unknown_entity`. Even when the search does
hit, this path restarts the content from the top and throws away the paused
mpv's position.

The voice path (`skills/playback_control/mod.rs::dispatch_playback`, which
calls `execute_playback_control` for `Pause | Resume | Stop` when
`current_provider != Spotify`) and the MCP `playback_control {action:"resume"}`
path share this arm.

**Provider-named** resume ("resume the BBC") already does this correctly.
`crates/radiobox-orchestrator/src/playback_ops/resume.rs::resume_bbc` handles:

- **On-demand:** a warm unpause (`resolve::unpause`) when resolver `/state` is
  `paused | playing`. Otherwise a cold replay of the exact episode through
  `resolve::play_chosen(programme_id, episode_pid)`, plus a seek to the
  resolver's stored `resume_from_s`. Only legacy/Tier 3 entries with no
  recorded identity fall back to the title re-resolve.
- **Live:** always a fresh resolve to the live edge, never a warm unpause. A
  paused live HLS position falls out of the sliding window.

## Decision

When `current_provider == Bbc`, bare Resume SHALL use the same BBC routing
as provider-named resume.

- Make `playback_ops::resume::resume_bbc` (or a thin wrapper around it)
  `pub(crate)`. Call it from the `Resume` arm of
  `execute_playback_control_with_delta` with `state.playback.last_bbc()`.
  Do **not** call `resume_provider` wholesale: per `openspec/specs/playback`
  §"current_provider" (line 44), bare resume SHALL NOT write
  `current_provider`. `resume_provider` also defensively pauses Spotify and
  switches the provider, and neither belongs on the bare path.
- `last_bbc() == None` keeps today's error: `AppError::PlaybackFailed {
  message: "no previous playback to resume" }`.
- Keep the envelope shape. The arm must still produce the same
  `PlaybackEnvelope` JSON that MCP and the voice `result["playback"]` return
  today, and it must still feed `update_now_playing`. For example, read
  `resolve::playback_state` after `resume_bbc` succeeds, or use the
  `/unpause` response on the warm path. The implementer chooses; the shape
  must not change.
- Keep the voice confirmation text ("Resumed playback") and the
  `note_provider_playing(Provider::Bbc)` transition in `dispatch_playback` as
  they are.
- The Spotify branch of bare resume is untouched.
- `resume_bbc`'s errors are `PlaybackOpsError`. Map them to `AppError` the
  way `resume_provider.rs` (the voice adapter) already does, so a failed
  resume still speaks an error.

No OpenSpec change. No spec requirement describes bare BBC resume today, and
`provider-named-resume` already specifies the warm/cold routing being reused.
Record the behaviour in this issue's Comments when landing.

## Test surface

- Orchestrator integration tests against a stub resolver. See
  `crates/radiobox-orchestrator/tests/resolve_unpause.rs`,
  `http/playback/resume_provider_mcp_tests.rs` and
  `skills/playback_control/tests_common.rs` for existing harnesses. Resolver
  bodies come from `resolve::contracts::contract("<route>/<case>")` (see
  CLAUDE.md, "Resolver ↔ orchestrator contract"). Never hand-type a resolver
  body.
- Failing tests first:
  1. On-demand BBC paused (`last_bbc` on-demand with `programme_id` +
     `episode_pid`, resolver `/state` = `paused`): bare resume POSTs
     `/unpause` and **never** POSTs `/play`. This fails today.
  2. On-demand, resolver `/state` = `idle` (mpv gone): bare resume POSTs
     `/play/chosen` with the recorded `episode_pid`, then `/seek` to the
     listing's `resume_from_s`. No `/play`.
  3. Live (`last_bbc.kind == Live`): bare resume POSTs `/play` with
     `kind: live_radio` and the station. This is unchanged behaviour; a
     regression guard.
  4. `current_provider` is unchanged by a bare resume, and Spotify pause is
     not called.
- `cargo test -p radiobox-orchestrator`, then `make test-local`.

## Out of scope

- "resume for my own correspondent" (16:30:13) fell to the LLM with no tool
  call. "resume <programme>" is a separate vocabulary gap. If it shows up
  again, file it separately.

## Comments

### 2026-10-10 — scratch-loop (opus-implementer + adversarial-critic)

**Done.** Bare `Resume` in `execute_playback_control_with_delta` now routes
through `playback_ops::resume::resume_bbc_bare` (pub(crate)), which calls
`resume_bbc(last_bbc)` (warm → `/unpause`; cold on-demand → `/play/chosen` by
`episode_pid` + `/seek` to `resume_from_s`; live → `/play` by station) and then
reads resolver `/state` to build the same `PlaybackEnvelope` as before.
`last_bbc == None` still returns PlaybackFailed "no previous playback to
resume". `PlaybackOpsError` maps to `AppError::PlaybackFailed`. The bare path
never writes `current_provider` and never touches Spotify. This retry added the
cold-path and provider-invariance tests the critic asked for, and dropped a
vacuous `current_provider == Bbc` assertion from the warm test.

**Files:** `crates/radiobox-orchestrator/src/playback_ops/resume.rs`,
`src/http/playback/mod.rs`, `src/http/playback/resume_mcp_tests.rs` (new),
`src/skills/playback_control/mod.rs`,
`src/skills/playback_control/bare_resume_tests.rs` (new).

**Tests added:**
- `http::playback::resume_mcp_tests::warm_on_demand_bare_resume_unpauses_without_re_resolving`
- `http::playback::resume_mcp_tests::cold_on_demand_bare_resume_replays_episode_by_pid_and_seeks`
- `http::playback::resume_mcp_tests::live_bare_resume_rejoins_live_edge_by_station`
- `http::playback::resume_mcp_tests::bare_resume_without_last_bbc_fails`
- `http::playback::resume_mcp_tests::bare_bbc_resume_leaves_current_provider_and_spotify_untouched`
- `skills::playback_control::bare_resume_tests::voice_bare_resume_warm_on_demand_unpauses`

All stub resolver bodies come from contract fixtures.

**Mutation testing:** 6 mutations inside the diff, all red (incl. routing
`resume_bbc_bare` through `resume_provider(state, ResumeTarget::Bbc)` → provider
test fails on the `current_provider` assertion).

**Gate:** `make test-local` exit 0.

**Critic findings rebutted:** none — the missing cold-path and
provider-invariance tests were accepted and added.

**Deferred:** nothing. No OpenSpec or contract change. No audio clips involved
(nothing sent to Gemini). "resume <programme>" vocabulary gap remains out of
scope as noted above.
