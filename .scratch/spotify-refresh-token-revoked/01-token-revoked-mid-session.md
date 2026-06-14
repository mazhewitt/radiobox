# Spotify refresh token gets revoked mid-session → orchestrator can't stop/pause/play

Status: split (triaged 2026-06-14) — bug #2 (degraded-stop fallback) PROMOTED to `openspec/changes/stop-speaker-when-spotify-degraded/` (proposal drafted, `openspec validate` green); bug #1 (root-cause revocation) = needs-info (Pi-side investigation)

## Triage (2026-06-14)

Confirmed against code:
- `SpotifyError::Degraded` is defined at `spotify/types.rs:17` and raised from the
  token path (`spotify/token.rs:75,109,136,161`) when the refresh fails with
  `invalid_grant`. The skill's degraded branch is `skills/spotify.rs:761`. So the
  issue's diagnosis holds: when Degraded, every Web API stop/pause 500s before
  leaving the box and the speaker keeps playing.
- The privilege-separated host-trigger the issue wants to reuse is real and proven:
  `crates/radiobox-orchestrator/src/reclaim.rs` (`ReclaimClient` drops a sentinel)
  + `deploy/.../radiobox-librespot-reclaim.path.j2` (watches it) +
  `radiobox-librespot-reclaim.service.j2` + `radiobox-librespot-reclaim.sh`
  (oneshot → credential restore + `systemctl restart radiobox-librespot`).

**Bug #2 — degraded-stop fallback → ready-for-agent.** Feasible and well-scoped, but
note the reclaim oneshot also does a *credential restore*, which is wrong for a plain
force-stop. The clean shape is to reuse the **pattern** (cooldown-guarded sentinel +
`.path` + oneshot) with a NEW dedicated force-stop unit that just runs
`systemctl restart radiobox-librespot` (restart drops the Connect session — exactly
the documented manual workaround). Hook point: the stop / `stop_everything` handler
(`skills/spotify.rs:1050` area) — "if Spotify is Degraded, signal the force-stop
trigger instead of letting the Web API call no-op." Blast radius: orchestrator
(new trigger client + degraded-stop branch) + deploy (new sentinel/path/oneshot
units) + Pi verify. Moderate; promote to an OpenSpec change (it extends the
privilege-separation surface).

**Bug #1 — unexplained recurring revocation → needs-info.** Root cause not pinnable
from the laptop; needs the Pi-side investigation already enumerated under
"Investigation leads" (second/stray token consumer, shared client_id with
librespot `--enable-oauth`, dev orchestrator sharing the same refresh token).

This is the highest-value Spotify item — a confirmed, reproducible "can't stop my
own kitchen speaker" outage. Bug #2 is the recommended next knock-off of the trio.

## Symptom

Voice "stop" (and pause / play) to a Spotify track on the Radiobox does nothing —
the music keeps playing and the orchestrator appears unresponsive. Observed live on
the Pi on 2026-06-13: a voice-started Billie Eilish album kept auto-advancing and
could not be stopped by voice.

## Root cause (confirmed on the Pi, 2026-06-13)

The orchestrator's Spotify **Web API refresh token is revoked**, so `SpotifyClient`
is in its `Degraded` state and every Web API call (pause / stop / play / transfer)
fails before leaving the box:

```
WARN spotify: refresh HTTP 400 Bad Request: {"error":"invalid_grant","error_description":"Refresh token revoked"}
WARN spotify: listening_start: spotify pause failed; capture proceeds with music at full volume error=Degraded { reason: "... Refresh token revoked" }
WARN spotify: implicit unpause (spotify) failed; audio may remain paused error=spotify degraded: ... Refresh token revoked
```

librespot (the Connect receiver) keeps playing autonomously because playback doesn't
need the orchestrator once a context is loaded — so the speaker is "stuck on" with no
voice recourse.

## Timeline / evidence

- Token last minted/persisted: `obtained_at` = 2026-06-13T06:57:05Z (08:57 CEST);
  `spotify-token.json` mtime matches.
- Playback was **voice-started** while the token was still valid (play succeeded), then
  librespot auto-advanced the album (tracks loading every few minutes in the librespot
  journal: "everything i wanted" → "bad guy" → … → "BITTERSUITE").
- First `Refresh token revoked` error: 2026-06-13T08:24:24Z (10:24 CEST), on the
  "stop" attempt. **No refresh happened on the box between 08:57 and 10:24** (nothing
  rotated the token locally) — so the revocation was **server-side / external**.
- **The user did NOT re-authorize or touch the Spotify account.** So this is a genuine,
  unexplained revocation, not a self-inflicted re-auth.

## Why this matters / two distinct bugs

1. **Unexplained recurring revocation (primary).** Something revokes the kitchen
   account's refresh token without the orchestrator rotating it. The orchestrator uses
   a *rotating* PKCE refresh token; the classic trigger is a **second consumer of the
   same refresh token** (a dev orchestrator / a stray process / `spotify_auth` tool)
   rotating it elsewhere, which revokes the Pi's copy on next use. Other candidates:
   the kitchen account re-authing the app from elsewhere, or librespot's `--enable-oauth`
   interacting with the same app/account. Root cause not yet pinned.

2. **Voice "stop" cannot halt the speaker when Spotify is `Degraded` (UX/robustness).**
   When the token is dead, the user has *no* way to stop their own kitchen speaker by
   voice — "stop" silently fails and the music plays on. A degraded-Spotify stop should
   fall back to halting the speaker directly (e.g. bounce `radiobox-librespot` via a
   host trigger — the same privilege-separated sentinel + oneshot mechanism built for
   `reclaim-kitchen-spotify-speaker` could be reused as a "force stop" fallback).

## Relation to the `reclaim-kitchen-spotify-speaker` change

Distinct failure mode. That change handles **device takeover** (`DeviceNotFound` — the
device is absent from the kitchen account's device list). This is **token revocation**
(`Degraded`). Reclaim restores *librespot's* credentials, not the orchestrator's Web API
token, and auto-reclaim only fires on `DeviceNotFound`, not `Degraded` — so reclaim would
not have helped here.

## Investigation leads (next session)

- [ ] Check the Pi for a second/stray Spotify token consumer or duplicate orchestrator
      process; confirm only one process holds this refresh token.
- [ ] Confirm whether any dev/laptop orchestrator shares the same `spotify-token.json`
      (same refresh token used from two hosts → mutual revocation).
- [ ] Check whether librespot's `--enable-oauth` uses the same Spotify app/client_id as
      the orchestrator's PKCE app (client_id tail `7da5b0`); a shared app could cross-revoke.
- [ ] Inspect `token.rs` rotation-persist path for any window where a rotated token is
      used but not persisted (would self-revoke on next refresh) — though logs show no
      local refresh between mint and revocation, so this is lower-probability.
- [ ] Decide on the degraded-stop fallback (bug #2): reuse the reclaim host-trigger to
      force-stop librespot when Spotify is `Degraded`.

## Immediate workaround (applied / documented)

- To stop stuck music now: `sudo systemctl restart radiobox-librespot` on the Pi (drops
  the Connect session; the device re-registers and stays usable). Done on 2026-06-13.
- To recover Spotify control: re-mint on the laptop (`make spotify-auth`, browser login as
  the kitchen account), deploy the new `spotify-token.json` to the Pi, then
  `sudo systemctl restart radiobox-orchestrator` (the client caches the token in memory at
  boot and won't re-read the file, so a restart is required even with a fresh token on disk).

## Comments

- 2026-06-13: Filed from a live incident. Music stopped via librespot restart. Parked to
  finish the in-flight `reclaim-kitchen-spotify-speaker` change first, then pick this up.
