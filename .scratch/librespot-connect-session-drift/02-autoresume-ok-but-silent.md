# Auto-resume logs `ok` but the music never comes back (librespot sits paused)

Status: ready-for-human
Reported: 2026-11-04
Reporter: mazda ("what happened to Spotify on the pi, it just stopped")
Epic: [[self-healing-unattended-operation]]
Related: `01-key-starvation-stops-music-no-resume.md` (built the auto-resume; its close
criterion is "first `spotify.autoresume=ok` with music audibly resuming"), spec
`openspec/specs/spotify-connect-drift-recovery`, archived change
`2026-09-28-spotify-autoresume-after-driftwatch-restart`

## Summary

Spotify stopped mid-playlist on 2026-11-04 at 16:23Z. Driftwatch caught it
(signature B) and restarted librespot. The orchestrator then ran the auto-resume
and logged `spotify.autoresume="ok"`, **but the music did not come back.**
librespot loaded the right track and reported `paused`, then sat idle. The Pi was
left in that state for diagnosis.

The detection and restart (from 01) worked. The gap is that `ok` means only
"Spotify's transfer request returned success". Nothing checks that playback
actually started, so a silent failure is logged as success.

## Evidence (Pi journal, times UTC; CET = +1)

```
16:18:22  Loading <On My Love - Extended Version> (286829 ms)   ← plays to 16:23:09
16:19:08  ERROR librespot_core::session] Connection to server closed.
          (track fully buffered, so audio continued for ~4 min)
16:23:09  WARN spirc] unexpected shutdown
16:23:09  Loading <On My Love - Live Acoustic>                  ← next track, on the dead session
16:23:09  ERROR session] Broken pipe (os error 32)
16:23:10  Authenticated as '1x4h…' (reconnect)
16:23:11  ERROR audio_key] Audio key response timeout          ← SILENCE FROM HERE
16:23:11  driftwatch: drift signature B — restarting radiobox-librespot
16:23:21  container SIGKILLed after 10 s, new container started
16:23:22  Authenticated as '1x4h…', "active device is <> with session <924f5ac0…>"
16:23:25.178  orchestrator: spotify.autoresume="ok"
16:23:25  Loading <On My Love - Extended Version>               ← the right track came back…
16:23:27  <On My Love - Extended Version> (286829 ms) loaded
16:23:27.257  resolver POST /spotify/event, responseTime 0.43 ms
          …then nothing. No further librespot lines, no next-track load.
```

Confirmed at 16:26–16:28Z:
- `wpctl status` in `radiobox-pipewire`: the only stream is the wakeword mic
  capture. **There is no librespot stream at all.**
- No next-track `Loading` line, although the track would have ended by then.
- Orchestrator `/status`: `spotify: {configured: true, degraded: false}`. The
  token is fine, so this is not the [[spotify-refresh-token-revoked]] path. The
  VPN was healthy throughout and isn't relevant (librespot runs with `Network=host`).

### The post-resume event was `paused` (inferred)

Neither `/spotify/event` handler logs the event name. But the resolver's
`handleSpotifyPlayerEvent` (`resolver/src/zone.ts`) returns without awaiting
anything **only** for `paused` (it arms a grace timer). `playing` awaits
`prepareZoneForPlayback` + a stream move, and `stopped` awaits a serialised
teardown. Earlier events that day took ~25 ms (16:16:00, 16:18:52); this one took
0.43 ms. Together with the missing PipeWire stream, `paused` is the only reading
that fits.

## Why `ok` is wrong

`autoresume::attempt` returns `Ok` once `SpotifyClient::transfer_and_play`
returns `Ok(())` (`crates/radiobox-orchestrator/src/spotify/playback.rs:161`).
That happens on either of:
1. any 2xx from `PUT /v1/me/player {device_ids, play:true}`. That only means
   Spotify *accepted* the request; the device carries it out asynchronously.
2. a **403 "Restriction violated"** (`is_benign_restriction`, line 15), which is
   treated as success. On a resume this usually means "Spotify thinks it's already
   playing", which is exactly when the device may not be.

The status code isn't logged, so we can't tell which one happened on 11-04.

## Candidate causes (not yet distinguished)

- **H1: 403 "Restriction violated" taken as success.** The Spotify server still
  had `Radiobox` as the active device on the same session (`924f5ac0…`, logged on
  reconnect), so a transfer to "itself" may be refused as a restriction. If so, no
  play was ever issued; librespot picked up the cluster state and stayed paused.
- **H2: 2xx, but librespot honoured a paused restore state.** The old session died
  with the track at its very end (it played out to 16:23:09). librespot 0.8's
  dealer transfer handling may have restored the state paused, or the
  position ≈ duration case may have left it parked instead of advancing.
- **H3: the transfer raced the new librespot's dealer registration.** The
  transfer landed 3 s after authentication. `wait_for_device` can match a device
  entry before the new process is ready for commands.

For comparison: the only previous `ok`, on **2026-10-10 14:48:45Z** (also
signature B), did resume (tracks kept advancing through 14:53). So this fails
some of the time, not always.

## Frequency / context

- Driftwatch restarts on the Pi: 23 in the 30 days to 11-04. 7 of them were in
  the 30 h from 11-03 15:22 to 11-04 17:23 CET, which is higher than the earlier
  rate.
- Autoresume outcomes over the same 30 days: `ok` ×2 (10-10 good, 11-04 silent),
  `skipped_guard` ×21 (mostly `provider_not_spotify`, 2× `user_stopped` on 10-10,
  2× `user_paused` on 11-03 15:22 and 16:57). The two 11-03 `user_paused` skips
  haven't been checked against what the household was actually doing.
- WiFi: wlan0 re-associated to the same BSSID at 16:13:19Z, 6 min before the drop,
  and the signal was −60 dBm afterwards ([[pi-wifi-marginal-winerack]]). Not
  clearly causal.

## Proposed fix (for triage)

Confirm playback rather than assume it. All of it is orchestrator-side, and the
`playing`/`paused` events already reach `PlayerActivity::note_event`.

1. After `transfer_and_play` returns, wait up to N s (suggest 5 s) for a librespot
   `playing` event, observed via `PlayerActivity`.
2. If `paused` arrives, or nothing does: issue **one** `PUT /v1/me/player/play`
   with `device_id` (a resume with no body, so Spotify keeps context and position),
   then wait again.
3. Outcome markers: `ok` only on a confirmed `playing`. Add
   `spotify.autoresume=not_playing` (WARN) when the retry still doesn't produce
   `playing`, and clear state through the existing `note_playback_lost` CAS, like
   `device_timeout`.
4. Diagnostics, needed regardless of the fix:
   - log the transfer HTTP status (and whether the 403-benign path was taken) on
     the autoresume path;
   - log the event name in both `/spotify/event` handlers (orchestrator
     `http/listening.rs::post_spotify_event`, resolver `zoneRoutes.ts`), so the
     next incident doesn't depend on inferring from response latency.

Watch out:
- The retry `play` must not stamp `note_own_pause`, and a `paused` arriving
  *between* the transfer and the confirmation must not be counted as a user pause
  that blocks the retry. The own-pause correlation as it stands would mark it
  `user_paused`. Decide whether events inside the confirmation window are
  attributed to the resume.
- The confirmation wait has to respect the listen-window deferral like the rest of
  `attempt` (a wake during the wait owns the turn).

Tests (orchestrator, `spotify/autoresume_tests.rs` against the mock Spotify):
transfer 2xx + `playing` event → `ok`, no retry; transfer 2xx + `paused` → one
`/play` retry, then `playing` → `ok`; transfer 2xx + silence → retry → silence →
`not_playing` + state cleared; transfer 403-restriction + no `playing` → retry
issued (H1). Then `make test-local` + `make test-all`.

Close criterion (replaces 01's): an `ok` on the Pi followed within seconds by a
`playing` event and the next-track loads in the librespot journal.

## Comments

- 2026-11-04: Filed from a live diagnosis ~5 min after the stop. Nothing was
  restarted, resumed or reset during the investigation. Spotify was not queried
  directly: the access token lives only in orchestrator memory, and a manual
  refresh would rotate the refresh-token family (replay hazard, see
  [[spotify-refresh-token-revoked]]).
- 2026-11-05: Implemented as proposed in c807a258 (`fix(orchestrator): confirm Spotify
  auto-resume actually plays before logging ok`), main spec updated. Two adversarial
  critic rounds:
  - Round 1 found a confirm-baseline race: a `playing` during the transfer PUT was
    missed, giving a false `not_playing`. It also found an untested echo gate, a
    retry that wasn't re-guarded after a wake, a confirm-window flag shared across
    attempts, a stale spec, and lost logging. All fixed.
  - Round 2 found the retry re-guard untested and transfer-failure status at DEBUG.
    Both fixed.
  - Every new test was mutation-checked. `make test-local` is green.
  - Owed (human): `make test-all` on the Studio, deploy to the Pi from a clean
    workspace, then the live close criterion above.
