## 1. Orchestrator

- [x] 1.1 Failing tests (orchestrator): `restarted` with Spotify playing → transfer `play:true` once the device is listed; own wake-window pause then `restarted` → resumes, and the end-of-listen resume still works; app pause (event with no preceding own pause) then `restarted` → `skipped_guard`; app pause 3 min ago → `skipped_guard`; left playing >2 min ago → no call; SIGKILL case (no event, state playing) → resumes; device never relists → gives up, intent cleared, one WARN; `restarted` during an open listen window is deferred until the window closes
- [x] 1.2 Own-pause tracking: `SpotifyClient::pause()` stamps its own pauses; `OWN_PAUSE_CORRELATION` constant
- [x] 1.3 User-pause detection: `/spotify/event` records `paused`/`stopped` (left-playing stamp, user-pause flag) and `playing` clears them
- [x] 1.4 `restarted` handler: 200 at once, background resume task; guard (provider, intent, user pause, 2 min window); listen-window deferral
- [x] 1.5 Device wait (reclaim poll budget) + `PUT /v1/me/player {device_ids, play:true}` transfer
- [x] 1.6 Give-up: intent cleared to stopped, one WARN
- [x] 1.7 `spotify.autoresume=ok|skipped_guard|device_timeout|transfer_failed` log marker on every outcome

## 2. Driftwatch

- [x] 2.1 Failing script test (`deploy/_lib/tests/test_librespot_driftwatch.py`, curl stubbed as an exported bash function): a successful restart POSTs `{"event":"restarted","cause":"driftwatch"}` to `http://127.0.0.1:8080/spotify/event`; a failed restart POSTs nothing
- [x] 2.2 `radiobox-librespot-driftwatch.sh`: fire-and-forget `curl --max-time 5` POST after a successful restart

## 3. Rollout and verification

- [x] 3.1 `make test-local`, then `make test-all` (both green 2026-09-27)
- [x] 3.2 Deploy to the Pi from a clean workspace; confirm the driftwatch restarted with the new script
- 3.3 **PARTIAL — carried 2026-09-28 to `.scratch/librespot-connect-session-drift/README.md`**: four natural signature-C drifts since 09-25 (09-25 16:40, 09-26 04:45, 09-27 10:31, 09-28 09:38), none during Spotify listening; on 09-28 09:38 the driftwatch→orchestrator notification fired and the orchestrator logged `spotify.autoresume="skipped_guard" reason="provider_not_spotify"` — the guard leg works, the resume leg awaits a drift mid-listen. Original: On the next natural drift during listening, confirm in Loki a `spotify.autoresume` marker follows the driftwatch restart and the music resumes; check whether librespot emitted `paused`/`stopped` before the restart (would read as a user pause)
