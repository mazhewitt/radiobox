# Spotify stops mid-album after key starvation: driftwatch restores the device but nothing resumes playback

Status: ready-for-human (2026-09-28 — deployed 09-27; change `spotify-autoresume-after-driftwatch-restart` archived 2026-09-28 with task 3.3 carried here. Guard leg OBSERVED 09-28 09:38: driftwatch restarted librespot, notified the orchestrator, orchestrator logged `spotify.autoresume="skipped_guard" reason="provider_not_spotify"`. Resume leg awaits a natural drift during Spotify listening — four signature-C drifts since 09-25 (09-25 16:40, 09-26 04:45, 09-27 10:31, 09-28 09:38) all fell outside listening. Close on the first `spotify.autoresume=ok` with music audibly resuming) — was: ready-for-human (code landed 2026-09-27, Pi deploy + next-drift Loki confirmation outstanding — was: ready-for-agent (pause-guard mechanism decided 2026-09-23, Maz — orchestrator tracks its OWN wake-window pauses, see last Comment) — was: ready-for-agent (decided 2026-09-23, Maz — mechanism settled, see Comments: driftwatch POSTs a `restarted` event → orchestrator resumes via Web API transfer play:true when Spotify was playing ≤2 min before; ADDED requirement on `spotify-connect-drift-recovery`) — was: ready-for-human (decided 2026-09-21, Maz: resume-after-autonomous-restart is a **new requirement on `spotify-connect-drift-recovery`**, not its own change; still not loop-able — the mechanism is undesigned: which restart signal reaches the orchestrator (stamp / sentinel / `--onevent`), and resume-from-context vs position. Next step: `/opsx:propose` in a supervised session, satellite↔orchestrator signal is a cross-service change))
Reported: 2026-08-04
Reporter: mazda ("spotify on the pi suddenly stopped playing")
Epic: [[self-healing-unattended-operation]]
Related: this directory's `README.md` (the driftwatch tracker), spec `spotify-connect-drift-recovery`

## Summary

Music stopped mid-album on 2026-08-04 at 20:27Z and never came back. The
driftwatch worked exactly as specified — signature B (key starvation) fired and
restarted `radiobox-librespot`, so `Radiobox` was back in the device list ~12s
later. What is missing is the other half: **a watcher-initiated restart recovers
the *device* but not the *queue*.** Nothing re-issues a play, so from the
kitchen it presents as "Spotify just stopped".

This is the first production sighting of signature B firing end-to-end.

## Evidence (Loki, `radiobox-librespot.service` + driftwatch journal on the Pi)

All times UTC; the driftwatch journal is CEST (+2).

```
20:23:52  Loading <No Better Than Chance - Mixed> … (216891 ms)   ← last good track
20:26:22  WARN  librespot_core::session] Connection to server closed.
20:27:28  WARN  librespot_connect::spirc] unexpected shutdown
20:27:29  WARN  librespot] Spirc shut down unexpectedly
20:27:29  INFO  Authenticated as '1x4h…' / Connecting to AP "ap-gew4.spotify.com:4070"
20:27:29  INFO  Loading <Swing King - Mixed> …                    ← queue advanced
20:27:30  ERROR librespot_core::audio_key] Audio key response timeout
20:27:30  WARN  Unable to load key, continuing without decryption
20:27:33  ERROR Unable to read audio file: Symphonia Decoder Error: end of stream
22:27:31  driftwatch: drift signature B at 1785875250 — restarting radiobox-librespot
20:27:41  container died / re-created (SIGTERM → SIGKILL after 10s), librespot 0.8.0 back up
20:27:42  Authenticated as '1x4h…' — device registered, idle, nothing playing
```

Reading of the sequence: the previous track ended exactly on schedule
(20:23:52 + 216891 ms = 20:27:29). The queue advanced onto a dead channel — the
session had closed at 20:26:22 and spirc had just shut down — so the audio-key
request for the next track timed out and it decoded to nothing. **Audio had
already ceased before the restart**; the restart is the recovery, not the cause.
It just doesn't finish the job.

Post-restart state, confirmed 25 minutes later:
- `radiobox-librespot.service` — `active (running) since 22:27:41 CEST`, healthy.
- No `radiobox-orchestrator` / `radiobox-resolver` Spotify activity of any kind
  since 20:08. Nobody tried to resume.
- Orchestrator `/health`: `"spotify":{"configured":true,"degraded":false}` — the
  Web API token is fine. This is not the [[spotify-refresh-token-revoked]] path.
- `radiobox-gluetun` logged nothing around the drop (and librespot is outside
  gluetun's netns anyway — `Network=host`), so this is a plain Spotify AP
  disconnect, not a VPN event. `Country: "CH"` is the account, not an exit node.

## Frequency

The underlying session drop is routine — 7 days of Loki show
`Connection to server closed` / `Spirc shut down unexpectedly` roughly daily
(07-28, 07-29, 07-30 ×2, 07-31, 08-01 ×3, 08-03 ×2, 08-04 ×2). What makes this
one user-visible is that it landed *while the household was listening*, on a
track boundary. Expect it to recur at the same rate.

## The gap

`openspec/specs/spotify-connect-drift-recovery/spec.md` frames every recovery
scenario around the *next* user turn ("`Radiobox` is back in the kitchen
account's device list before the next user turn", "serves the next play
normally"). In-progress playback is out of scope everywhere:

- The **in-turn** recovery path (transfer-5xx → force-stop trigger → wait for
  the restart stamp → retry the play once) does resume, but only because the
  user is mid-turn asking for something.
- The **autonomous** driftwatch path has no equivalent. It restarts and stops.

Consequences worth confirming during any fix:

1. **No resume.** The obvious shape is: after a watcher-initiated restart,
   re-issue the play against the restarted device. The Web API surface already
   exists — `PUT /v1/me/player {device_ids:[id], play:…}` then
   `/v1/me/player/play` with `context_uri`
   (`crates/radiobox-orchestrator/src/spotify/playback.rs:40-110`). Open
   questions: does the orchestrator still know the context it started, or does
   it lean on Spotify's own last-played context; and does it resume at position
   or from the top of the context.
2. **No signal to hang a resume off.** The driftwatch deliberately writes no
   `librespot-restart.stamp` (the spec scopes the stamp to orchestrator-signalled
   restarts, and this restart isn't one — the stamp on the Pi is still from
   2026-07-31). So today the orchestrator has no way to learn that a restart
   happened. A resume needs *some* signal — stamp, sentinel in the other
   direction, or the `--onevent` hook.
3. **Stale `current_provider`.** The container was SIGKILLed, so
   `librespot-onevent.sh` never fired `stopped`. The orchestrator's notion of
   the current provider is likely still Spotify-playing after the music has
   stopped — worth checking what "resume" / a barge-in duck does in that state.

## Related observation, same evening (probably a different presentation)

Before this incident the session was already flaky — at 19:17 the Web API could
not see the device while librespot was, by its own journal, alive:

```
19:17:45 WARN spotify: listening_start: spotify pause failed … error=DeviceNotFound { name: "Radiobox" }
19:17:48 WARN spotify: spotify playback_control failed action="resume" error=spotify device "Radiobox" not found
19:18:02 INFO spotify search … hit=true      ← a fresh play re-established it
19:18:03 INFO spirc] session update: <Ok(NEW_SESSION)>
```

Same pattern at 18:23. Ducking calls are log-and-continue by design, so these
are cosmetic on their own — but they say the receiver was drifting on and off
the account's device list for at least an hour before the stop, and no signature
fired for that.

## Suggested next step

Triage decision needed on whether "resume in-progress playback after an
autonomous restart" is a new requirement on `spotify-connect-drift-recovery` or
a change of its own. It needs (2) before (1) is implementable.

## Comments

- 2026-08-04 — Filed from a live diagnosis ~15 min after the stop. Nothing was
  restarted or reset by hand during the investigation; the Pi is in its
  post-incident state (librespot up since 22:27:41 CEST, idle).

- 2026-09-21 (Maz, via scratch-loop): decided it belongs on the existing spec as an added requirement. Mechanism design (items 1–3 above) still open; promote via `/opsx:propose` with a human.

- 2026-09-23 (Maz, via Claude, triage Q&A): **mechanism decided — now ready-for-agent.**
  1. **Behaviour: resume where it was.** After an autonomous driftwatch restart, the
     orchestrator transfers playback back to `Radiobox` with `play:true`
     (`PUT /v1/me/player {device_ids:[<Radiobox id>], play:true}`, existing surface in
     `spotify/playback.rs`). Spotify's server-side state carries context + position; the
     orchestrator does NOT need to remember the context_uri and does NOT restart it from the top.
  2. **Guard: only if you were still listening.** Resume only when the orchestrator's Spotify
     state at the time of the signal is `playing`, or left `playing` ≤2 min before the signal
     — and never when the last transition was a user pause/stop (voice or app `paused`/`stopped`
     event). NB the 08-04 case: SIGKILL meant no `stopped` event, so state still read `playing`
     at restart time (last track load 4 min earlier) — that MUST qualify; the 2 min window is
     measured from leaving `playing`, not from the last track start. No quiet-hours rule.
  3. **Signal: driftwatch pushes.** After a successful `systemctl restart radiobox-librespot`,
     the driftwatch curls the existing orchestrator loopback endpoint
     `POST http://127.0.0.1:8080/spotify/event` with
     `{"event":"restarted","cause":"driftwatch"}` (same path `librespot-onevent.sh` uses;
     `--max-time 5`, fire-and-forget — a lost POST just means no resume). The orchestrator
     waits for `Radiobox` to re-appear in the device list (reuse the reclaim probe polling),
     then transfers. Also fixes the stale-`current_provider` consequence (3): the resume either
     succeeds (state stays playing) or gives up and clears to stopped.
  - Scope: ADDED requirement on `openspec/specs/spotify-connect-drift-recovery` via `/opsx:propose`
    (one change: driftwatch script + orchestrator handler). Tests: orchestrator — `restarted`
    event with state playing → transfer issued once device listed; paused-by-user → no call;
    left playing >2 min ago → no call; device never re-lists → gives up, state cleared, one WARN.
    Driftwatch — script test (deploy/_lib style, stub curl as exported bash fn per the
    macOS-fresh-exec memory) asserts the POST after restart and not on a failed restart.
    Then `make test-local` + `make test-all`. Emit a span/log marker
    (`spotify.autoresume=ok|skipped_guard|device_timeout`) so recurrences are countable in Loki.


- 2026-09-23 (Claude, Spotify-failure sweep): **fresh prod evidence. It's still the top
  Spotify failure.** Driftwatch restarted librespot 10 times in the 14 days to 09-23
  (9× signature C, 1× B). Most were overnight and harmless, but two hit active
  listening:
  - **09-20 18:57:10** (sig C): playing since 18:34. At 18:59:31 the voice turn's
    implicit unpause failed with `spotify device "Radiobox" not found`, and the
    music stayed stopped.
  - **09-21 18:26:48** (sig B, key starvation mid-track, the exact mechanism in this
    file): the music stopped, and mazda said "resume spotify" by hand at 18:27:23
    (it worked; the 403 was the benign kind).
  Both are the case this issue's decided mechanism covers (Spotify was playing
  ≤2 min before the restart). No new design input, just more reason to build it
  next.

- 2026-09-23 (Maz, via Claude, after the scratch-loop skipped this item): **pause-guard
  mechanism decided: the orchestrator tracks its own pauses.**
  - Why the loop skipped it: `post_spotify_event` (`crates/radiobox-orchestrator/src/http/listening.rs:153`)
    deliberately ignores `paused`/`stopped`, because it can't tell its own wake-window
    Web-API pause from a user pause. So after a user pause the orchestrator's state reads
    `playing` indefinitely. Built as written above, the guard would resume music the user had
    paused on the next (usually overnight) driftwatch restart.
  - Decision: the orchestrator records every Spotify pause it issues itself (the
    listening-window pause in `/listening/start` and any voice pause). A `paused`/`stopped`
    event from librespot that it did not cause (not within a short correlation window after its
    own pause call) counts as a **user pause**. That blocks auto-resume and stamps a
    "left playing at T" time. Every `paused`/`stopped` event stamps that time; the 2 min window
    in point 2 is measured from it. A later `playing` event clears it. The end-of-listen resume
    stays unchanged: its own pause must never count as a user pause (test this explicitly).
    No Spotify-side `GET /me/player` check.
  - Tests to add to the list above: own wake-window pause, then `restarted` → resumes (and
    end-of-listen resume still works); app pause (event with no preceding own call), then
    `restarted` → `skipped_guard`; app pause 3 min ago → `skipped_guard`; SIGKILL case (no
    event, state `playing`) → resumes.
  - Loop-ability criterion 4: the driftwatch POST reuses the existing loopback
    `/spotify/event` endpoint, which already accepts any `event` string. Adding the
    `restarted` value touches only the Pi host script, not the satellite, orchestrator or
    resolver services. Promote via `/opsx:propose` as the first task group, as recorded above.

- 2026-09-27 (workflow finish-spotify-autoresume: opus-implementer + adversarial-critic):
  **code landed** as `openspec/changes/spotify-autoresume-after-driftwatch-restart`
  (tasks 1.x, 2.x, 3.1 done; 3.2 Pi deploy and 3.3 Loki confirmation outstanding).
  What landed:
  - Driftwatch (`radiobox-librespot-driftwatch.sh`): after a successful restart, a
    fire-and-forget `curl --max-time 5` POST of `{"event":"restarted","cause":"driftwatch"}`
    to `http://127.0.0.1:8080/spotify/event`; nothing on a failed restart
    (`deploy/_lib/tests/test_librespot_driftwatch.py`, 37 OK).
  - Orchestrator (`spotify/autoresume.rs`): own-pause correlation — `SpotifyClient::pause()`
    stamps its own pauses (`OWN_PAUSE_CORRELATION`); a librespot `paused`/`stopped` event
    outside that window counts as a user pause and stamps left-playing-at; `playing` clears
    both. A failed voice Stop/Pause also sets the user-pause flag.
  - Guard on `restarted`: provider Spotify, intent playing (or left playing ≤2 min), no user
    pause. Listen-window deferral before AND after the device wait (a wake during the wait
    holds the transfer). Device wait reuses the reclaim poll budget, then
    `PUT /v1/me/player {device_ids, play:true}`.
  - Give-up is a compare-and-set (`note_playback_lost`): clears intent to Idle and provider
    back to Bbc only if (Spotify, expected intent) is still current, so a user action during
    the wait survives; one WARN either way.
  - Log marker `spotify.autoresume=ok|skipped_guard|device_timeout|transfer_failed` on every
    outcome (count recurrences in Loki).
  - Critic round: 4 findings, all valid, all fixed test-first (give-up clears provider;
    listen-window deferral after device wait; CAS give-up; failed voice stop blocks resume).
    20 mutations all observed. `make test-local` and `make test-all` (deploy-vm) exit 0.

- 2026-11-04 (Claude, live diagnosis): **resume leg observed twice. The close criterion is NOT met.**
  2026-10-10 14:48:45Z `spotify.autoresume=ok` and the music resumed (tracks advanced).
  2026-11-04 16:23:25Z `spotify.autoresume=ok` but librespot loaded the track and reported
  `paused`, and stayed silent. `ok` only means the transfer request was accepted (or hit the
  403-benign path). It never confirms playback. Filed as `02-autoresume-ok-but-silent.md`,
  which carries the close criterion from here on.
