## Why

When the host driftwatch restarts a drifted `radiobox-librespot` while the household is listening, the device comes back but the music does not. Nothing re-issues a play, so it presents as "Spotify just stopped" (2026-08-04 key starvation; 2026-09-20 and 2026-09-21 in the 14 days to 09-23). The drift-recovery spec only covers the *next* user turn. Source: `.scratch/librespot-connect-session-drift/01-key-starvation-stops-music-no-resume.md` (mechanism decided 2026-09-23, Maz; pause-guard mechanism decided 2026-09-23, Maz).

## What Changes

- After a successful autonomous restart, the driftwatch POSTs `{"event":"restarted","cause":"driftwatch"}` to the orchestrator's existing loopback `POST /spotify/event` (`--max-time 5`, fire-and-forget). No POST after a failed restart.
- The orchestrator records every Spotify pause it issues itself. A librespot `paused`/`stopped` event that does not follow one of its own pauses within a short correlation window is a **user pause**. Every `paused`/`stopped` event stamps a "left playing at" time; a later `playing` event clears both. `/spotify/event` stops ignoring `paused`/`stopped` (it records them; it still never changes the playback intent or provider on them).
- On `restarted`, the orchestrator resumes only when Spotify was the playing provider at the signal, or left playing no more than 2 min before it, and there was no user pause (app or voice). It waits for `Radiobox` to be listed again (reclaim poll budget), then transfers with `PUT /v1/me/player {device_ids:[id], play:true}`. Spotify's server state carries context and position.
- A `restarted` event during an open listen window waits for the window to close, then applies the guard to the post-turn state.
- The resume either succeeds or gives up (device never relisted, or the transfer fails), clears the playback intent to stopped and logs one WARN. Every outcome logs `spotify.autoresume=ok|skipped_guard|device_timeout|transfer_failed`.
- The end-of-listen resume is unchanged; the orchestrator's own wake-window pause never counts as a user pause.

## Impact

- Affected specs: `spotify-connect-drift-recovery` (ADDED "An autonomous driftwatch restart resumes in-progress Spotify playback"). The existing requirements stay true: they describe device recovery before the next turn, and this adds playback recovery.
- Affected code: `crates/radiobox-orchestrator/src/http/listening.rs` (`post_spotify_event`), `crates/radiobox-orchestrator/src/spotify/` (own-pause stamp in `pause()`, new `transfer_and_play`, new `autoresume` module), `crates/radiobox-orchestrator/src/conversation.rs` (a give-up transition to stopped); `deploy/ansible/roles/env_rendering/files/radiobox-librespot-driftwatch.sh` (task group 2).
- No satellite or resolver change: `/spotify/event` already accepts any `event` string, and it is loopback-only. No resolver contract fixture changes.
