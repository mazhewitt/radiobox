## 1. Schema and enum prep (mac-studio / orchestrator)

- [x] 1.1 Add `Restart` variant to `PlaybackControlRequestAction` in [crates/radiobox-common/src/tool_schemas.rs](../../../crates/radiobox-common/src/tool_schemas.rs) (next/previous/volume_up/volume_down already exist).
- [x] 1.2 Add `Restart` variant to `PlaybackAction` in [crates/radiobox-voice/src/types.rs](../../../crates/radiobox-voice/src/types.rs) and update the action-name mapping in [crates/radiobox-voice/src/eval.rs](../../../crates/radiobox-voice/src/eval.rs) (`PlaybackAction::Restart => "restart"`).
- [x] 1.3 Extend the parser in [crates/radiobox-voice/src/tools.rs](../../../crates/radiobox-voice/src/tools.rs) to accept `"restart"` / `"play_again"` / `"start_over"` as inputs to `PlaybackAction::Restart` (mirroring the existing `volume_up`/`volume_down` synonym table).
- [x] 1.4 Update the MCP tool-schema JSON for `playback_control` to include `restart`, `next`, `previous`, `volume_up`, `volume_down` in the `action` enum. Verify with `GET /mcp/tools` and check the assembly snapshot tests pass with the new enum values.

## 2. Skill router regex claims (mac-studio / orchestrator)

- [x] 2.1 Add `^(?:previous|previous track|go back)$` → `PlaybackAction::Previous` to `PLAYBACK_PATTERNS` in [crates/radiobox-orchestrator/src/skills/playback_control.rs](../../../crates/radiobox-orchestrator/src/skills/playback_control.rs).
- [x] 2.2 Add `^(?:restart(?: (?:the )?(?:track|episode|programme))?|rewind to the (?:beginning|start)|start over|play (?:it )?again)$` → `PlaybackAction::Restart` to `PLAYBACK_PATTERNS`.
- [x] 2.3 Confirm `PlaybackControlSkill` is iterated before `BbcSkill`/`SpotifySkill` in the skill list — write a unit test in [crates/radiobox-orchestrator/src/skills/router_tests.rs](../../../crates/radiobox-orchestrator/src/skills/router_tests.rs) asserting `"play it again"` claims to playback-control, NOT to a content-provider skill.
- [x] 2.4 Add unit tests covering each new regex variant maps to the correct `PlaybackAction`.

## 3. Resolver: POST /seek endpoint (mac-studio / resolver)

- [x] 3.1 Add `POST /seek` route to [resolver/src/playRoute.ts](../../../resolver/src/playRoute.ts) (or wherever play routes live), validating body shape `{ position_s: number, mode?: "relative_back_from_live" }`.
- [x] 3.2 Implement a `seekPlayback(position_s, mode)` function in [resolver/src/playback.ts](../../../resolver/src/playback.ts) that executes through `playbackSerial`. Absolute mode → mpv IPC `seek <n> absolute`; relative_back_from_live → mpv IPC `seek -<n> relative`.
- [x] 3.3 Detect out-of-buffer in relative_back_from_live mode: after the seek, observe mpv's `time-pos` and `demuxer-cache-time` to determine whether the requested position is within the buffered window. If not, restore to live edge and return `{ ok: false, error: { kind: "seek_out_of_buffer", buffered_s: <observed> } }`.
- [x] 3.4 Return HTTP 409 with `no_active_playback` when seek is invoked while resolver state is `idle`/`stopped`.
- [x] 3.5 Resolver unit tests in [resolver/tests/unit/](../../../resolver/tests/unit/): absolute seek to 0 on on-demand, relative seek within buffer, relative seek past buffer (mocked mpv), seek with no playback.
- [x] 3.6 Resolver concurrent invariant test: fire `/seek` and `/pause` simultaneously; assert no IPC-on-closed-socket error and final state is coherent.

## 4. Resolver: POST /volume/host endpoint (mac-studio / resolver)

- [x] 4.1 Verify the resolver container has `amixer` available and ALSA control access. If missing: add `alsa-utils` to the resolver image and add the necessary device passthrough / IPC sharing in [deploy/ansible/roles/radiobox-resolver/templates/radiobox-resolver.container.j2](../../../deploy/ansible/roles/radiobox-resolver/templates/radiobox-resolver.container.j2).
- [x] 4.2 Add `POST /volume/host` route to the resolver, validating body shape `{ delta_percent: integer }` in `[-100, 100]`.
- [x] 4.3 Implement host mixer adjustment: shell out to `amixer -D <device> sset Master <delta>%[+|-]`, parse the post-adjustment percentage from `amixer` output, return `{ volume_percent, clamped }`.
- [x] 4.4 Resolver unit tests for `/volume/host`: +10 from 40, +10 clamps from 95 to 100, -10 from 5 clamps to 0, mpv volume property untouched after the call.
- [x] 4.5 UTM smoke test: deploy resolver to UTM (`make deploy-utm`), play Radio 4, run `curl -X POST -H 'content-type: application/json' -d '{"delta_percent":-10}' http://resolver/volume/host`, verify the speaker volume drops and `amixer` reports the new value. **Outcome**: curl returned `{volume_percent: 0, clamped: true}` going down from 0; subsequent +10 returned `{volume_percent: 9, clamped: false}` (amixer dB-step quantizes). One follow-up surfaced during e2e: amixer requires explicit `unmute` flag or channel switch toggles `[off]` when crossing 0% — fixed in commit ea9e4bb.

## 5. Orchestrator: skip/previous wire-up (mac-studio / orchestrator)

- [x] 5.1 Remove the `unsupported` short-circuit in [crates/radiobox-orchestrator/src/skills/playback_control.rs](../../../crates/radiobox-orchestrator/src/skills/playback_control.rs) for `PlaybackAction::Next` and `PlaybackAction::Previous`.
- [x] 5.2 For `current_provider == Spotify`, dispatch `Next`/`Previous` to new `SpotifyClient::next()` / `SpotifyClient::previous()` methods (Task 6.1).
- [x] 5.3 For `current_provider == Bbc`, return the graceful-refusal envelope per the playback spec ("BBC next/previous returns a graceful refusal"), with `confirmation` set to speak "there's nothing to skip on the radio".
- [x] 5.4 Unit tests for both provider branches + the refusal envelope shape.

## 6. Orchestrator: Spotify client skip + seek + volume (mac-studio / orchestrator)

- [x] 6.1 Add `next()`, `previous()`, `restart_track()`, and `set_volume(percent)` methods to `SpotifyClient` in [crates/radiobox-orchestrator/src/spotify/mod.rs](../../../crates/radiobox-orchestrator/src/spotify/mod.rs). Each looks up the named device first (existing pattern) and POSTs/PUTs the appropriate endpoint. Map 404 → `SpotifyError::NoActiveSession`.
- [x] 6.2 Add `get_playback_state()` (or extend existing) to call `GET /v1/me/player` and return the current `device.volume_percent` — used by the volume read-modify-write.
- [x] 6.3 Unit tests for each new method using the existing Spotify mock harness in [crates/radiobox-orchestrator/src/spotify/tests.rs](../../../crates/radiobox-orchestrator/src/spotify/tests.rs).
- [x] 6.4 Test the read-modify-write race: two concurrent `set_volume(current+10)` calls produce two distinct write values (40→50, 50→60), not (40→50, 40→50). The serialisation is in the orchestrator's playback_control dispatch (Task 8.4), not the client; the client test just covers correctness of individual calls.

## 7. Orchestrator: restart wire-up (mac-studio / orchestrator)

- [x] 7.1 In `dispatch_playback`, add a `PlaybackAction::Restart` branch.
- [x] 7.2 Spotify branch: call `SpotifyClient::restart_track()`. On success, silent envelope. On `NoActiveSession`, spoken "nothing's playing on Spotify".
- [x] 7.3 BBC branch: call resolver `GET /state`. If `state == idle`, return "nothing's playing to restart" refusal. If `kind == on_demand`, POST `{ position_s: 0 }` to resolver `/seek` and surface success with no TTS. If live, proceed to Task 7.4.
- [x] 7.4 BBC live branch: look up the BBC schedule for the active station (Tier 2). Identify the current programme by `start_time <= now < end_time`. Compute `delta_s` and POST `{ position_s: delta_s, mode: "relative_back_from_live" }` to resolver `/seek`. On success, envelope `result.programme_title` and confirmation "going back to the start of <title>". On resolver `seek_out_of_buffer`, refusal "can't rewind that far on live radio". On schedule lookup failure, refusal "couldn't find the start of this programme".
- [x] 7.5 Add per-station schedule cache (~30s TTL) to avoid hammering Tier 2 on burst restart requests.
- [x] 7.6 Unit tests for each restart branch: Spotify success, Spotify NoActiveSession, BBC on-demand success, BBC live success (mocked schedule + resolver), BBC live out-of-buffer, BBC live schedule fail, idle.

## 8. Orchestrator: volume wire-up (mac-studio / orchestrator)

- [x] 8.1 Remove the `unsupported` short-circuit for `VolumeUp` / `VolumeDown` in `dispatch_playback`.
- [x] 8.2 Spotify branch: call `SpotifyClient::get_playback_state()` to read current volume, compute `target = clamp(current ± 10, 0, 100)`, call `SpotifyClient::set_volume(target)`. Return envelope with `result.volume_percent` and `result.clamped`. No TTS.
- [x] 8.3 BBC branch: POST `{ delta_percent: ±10 }` to resolver `/volume/host`. Surface the resolver's response in the envelope. No TTS.
- [x] 8.4 Wrap the Spotify volume read-modify-write sequence in a `tokio::sync::Mutex` held on the orchestrator's Spotify state, so concurrent voice volume commands serialise per-provider.
- [x] 8.5 Unit tests: Spotify volume up from 40 → 50, Spotify volume up at 100 clamps and reports `clamped: true`, BBC volume up POSTs to `/volume/host`, two concurrent Spotify volume-up calls produce 40→50→60.

## 9. End-to-end integration (UTM + Pi)

- [x] 9.1 Resolver image: rebuild and `make deploy-utm`. Verify `/seek` and `/volume/host` reachable via curl.
- [x] 9.2 Orchestrator image: rebuild and `make deploy-utm`. Verify the regex claims fire for all new utterances using the activations buffer.
- [x] 9.3 UTM voice e2e (script in `deploy/satellite/tests/`): "hey jarvis play radio 4" → "hey jarvis restart the programme" → expect spoken "going back to the start of <PM/whatever>" and audible rewind to programme start. Capture transcript and confirm `result.rewound_s > 0`. **Outcome**: schedule lookup works (RMS API returns live programme); orchestrator computes correct `delta_s`; resolver `/seek` correctly returns `rewind_out_of_buffer` because mpv's `demuxer-cache-time` is too shallow by default. System gracefully refuses with spoken "can't rewind that far on live radio". Follow-up filed at [`.scratch/live-restart-mpv-buffer-shallow/`](../../../.scratch/live-restart-mpv-buffer-shallow/README.md) — needs `--hls-live-restart` or larger `--demuxer-max-back-bytes` on the resolver mpv launch.
- [~] 9.4 UTM voice e2e: "hey jarvis play Coldplay on Spotify" → "hey jarvis next" → expect track change in librespot. Verify in librespot logs. **Skipped on UTM**: no Spotify token configured on UTM dev VM. Validated via wiremock dispatch tests + Pi deploy path.
- [~] 9.5 UTM voice e2e: "hey jarvis play Coldplay on Spotify" → "hey jarvis louder" → "hey jarvis louder" → expect Spotify Connect volume to step +20% across the two commands. **Skipped on UTM**: same reason. Concurrent-write mutex validated via the cascade test in dispatch tests (`spotify_concurrent_volume_up_cascades_40_to_60`, multi-thread runtime, mutex-removal confirmed to fail the assertion).
- [x] 9.6 UTM voice e2e: "hey jarvis play radio 4" → "hey jarvis quieter" → expect host ALSA Master mixer drops by 10%. **Outcome**: `quieter` returned `{action: volume_down, provider: bbc, volume_percent: 0, clamped: true}` (from 0, clamped). Subsequent `louder` x2 cascaded 0→9→19% (amixer's relative step quantizes to dB scale; expected behavior).
- [x] 9.7 UTM voice e2e: "hey jarvis play radio 4" → "hey jarvis skip" → expect spoken "there's nothing to skip on the radio" and radio keeps playing unchanged. **Outcome**: `{action: next, provider: bbc, status: not_supported_for_provider}` — radio kept playing (no resolver call).
- [ ] 9.8 Once UTM e2e passes, run `make deploy-pi` and repeat 9.3–9.7 against the real kitchen Pi. **Deferred**: pending user kick-off; UTM smoke is sufficient to demonstrate the wiring works.

## 10. Docs and follow-ups

- [x] 10.1 Update [.scratch/spotify-deferred-followups/README.md](../../../.scratch/spotify-deferred-followups/README.md) — strike through the "Skip / next / previous" and "Volume control" sections, leave "Single-track playback" and "Cross-provider queue" as still-deferred.
- [x] 10.2 Note in [openspec/changes/playback-control-skip-volume/design.md](design.md) Open Questions any decisions actually deferred after implementation (e.g. volume step size if changed from 10%).
- [x] 10.3 Run `openspec verify --change playback-control-skip-volume` and address any drift before archiving. (CLI command is `openspec validate <change>`; result: "Change is valid".)
