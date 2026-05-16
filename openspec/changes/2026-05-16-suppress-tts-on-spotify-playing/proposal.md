## Why

`dispatch_spotify_now_playing` in `crates/radiobox-orchestrator/src/skills/now_playing.rs` unconditionally calls `dispatch_confirmation` on every branch — Idle and Playing alike — and attaches the TTS diagnostic to the response envelope. The Playing-branch call has two problems:

1. **Audio collision on UTM.** UTM, 2026-05-15: voice "what's playing on spotify" returned the correct envelope (`state=playing`, title, artist, source=spotify), but piper failed with `aplay: Device or resource busy` because librespot was holding the ALSA `default` device exclusively. The Pi is unaffected because both containers share `plug_C50` via dmix (memory `project_alsa_dmix_ipc_namespace`); UTM has no equivalent shared sink configured in `deploy/ansible/inventory/group_vars/laptop_vms.yml`. Whichever process opens `default` first locks the other out.

2. **Product UX even where ALSA mixes cleanly.** When Spotify is actively playing music, the song itself is the user-perceptible answer to "what's playing." Speaking "Now playing &lt;title&gt;" over the music is unwelcome talkover. The structured `now_playing` envelope already carries `title`, `artist`, `source`, `position_s`, and `duration_s`, so MCP and text clients still see the answer; only the spoken stream needs to be suppressed.

This change picks **option B** from `.scratch/spotify-tts-alsa-collision-on-utm/README.md`: suppress the spoken confirmation when the Spotify branch reports `state == "playing"`. It does **not** ship option A (baking a dmix-wrapped ALSA alias on UTM via `laptop_vms.yml`); that is a separate parity workstream parked as a follow-up, and option B drops the collision rate to near zero on the only voice flow where TTS-during-Spotify-playback realistically fires today.

This is a Phase 3 change. Orchestrator-only. The BBC branch in `dispatch_now_playing` is intentionally untouched — whether BBC-during-live-playback should also suppress TTS is a separate UX question, deferred to post-merge critic review and possibly a future scratch issue.

The source ticket `.scratch/spotify-tts-alsa-collision-on-utm/` is promoted into this change and will be deleted on archive per `docs/agents/issue-tracker.md`.

## What Changes

- **NON-BREAKING.** The MCP envelope shape for Spotify-Playing `now_playing` remains identical (state, title, artist, source, position_s, duration_s). The only observable change is the absence of the `tts` diagnostic and the absence of a spoken confirmation when state is `playing`.
- Gate the `dispatch_confirmation` call inside `dispatch_spotify_now_playing` on a new predicate `should_speak_now_playing(result: &Value) -> bool` that returns `false` iff `result["state"] == "playing"`. Predicate is pure and unit-testable; lives alongside `now_playing_confirmation_text`.
- Spotify Idle branch (the `SpotifyNowPlaying::Idle` arm building `{"state": "idle", "source": "spotify"}`) **still speaks** — unchanged. So does the spotify-API-blip fallback path that calls `attach_idle_confirmation`.
- BBC branch in `dispatch_now_playing` is **not** touched.
- No change to `dispatch_confirmation` in `crates/radiobox-orchestrator/src/confirmation.rs`, to `tts.rs`, or to the aggregator's tool union.
- Add a unit-test block exercising the predicate across four shapes (playing-spotify, idle-spotify, missing-state, playing-bbc-shaped) to document its general contract.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `playback`: the existing "now_playing reads from current_provider" requirement at `openspec/specs/playback/spec.md:111` is narrowed with an additional clause — when the Spotify branch returns `state == "playing"`, the orchestrator SHALL NOT speak a TTS confirmation and SHALL NOT attach a `tts` diagnostic to the envelope. The existing Spotify and idle scenarios are preserved verbatim; one new scenario covers the Playing-no-TTS case.

## Impact

**Code**
- `crates/radiobox-orchestrator/src/skills/now_playing.rs` — add `should_speak_now_playing` predicate (~5 lines); wrap the existing TTS dispatch block at lines 224–229 in a single `if should_speak_now_playing(&result) { … }` guard.

**Tests**
- `crates/radiobox-orchestrator/src/skills/now_playing.rs` — extend the existing `#[cfg(test)] mod tests` block with four predicate unit tests.
- No new integration tests. The `dispatch_spotify_now_playing` path has no integration coverage today and standing up a fake `OrchestratorContext` + stub `SpotifyClient` for a one-line gate is wasteful. The predicate's unit tests carry the regression contract.

**Specs**
- `openspec/specs/playback/spec.md` — one requirement modified (existing scenarios kept, one scenario added).

**Deployment / runtime**
- No deployment change. No env-var change. No image change.
- Runtime behaviour change is observable: on UTM, the `aplay: Device or resource busy` error stops appearing for the Spotify `now_playing` flow. On Pi (where dmix already mixes cleanly), the user no longer hears talkover during "what's playing on spotify."

**Phase / tier / target**
- Phase 3. Orchestrator container on Mac Studio (and UTM dev mirror). No VPN dependency.

**Risk**
- Minimal. The change is one branch in one file. The Spotify Idle branch and the spotify-API-blip Idle fallback both continue to speak; nothing silences the "Nothing is playing." case. BBC is unchanged.
- Worst case: a hypothetical MCP client that asserts the presence of a `tts` field on every `now_playing` response. No such test exists in the current suite — the `tts` field is already conditional on `dispatch_confirmation` returning `Some(_)` (it's already absent when TTS is disabled or the satellite is offline), so any reader that requires `tts` is already broken.

**Source ticket lifecycle**
- `.scratch/spotify-tts-alsa-collision-on-utm/` is the source of this change. Per `docs/agents/issue-tracker.md`, the scratch directory is deleted as part of the implementation tasks (Task 4). The promotion is one-way; the scratch directory does not survive.

**Out of scope**
- Option A from the scratch README: baking a dmix-wrapped ALSA alias for piper+librespot on UTM. Parked as a future `.scratch/utm-alsa-dmix-parity/` issue if any non-`now_playing` TTS path hits the same collision.
- Whether the BBC branch should also suppress TTS during live BBC playback. Deferred to critic review.
- Adding `play_spotify` to the aggregator's tool union — that is `spotify-in-aggregator-tool-union`, a separate larger change.
- Any change to `dispatch_confirmation` or `tts.rs`.
