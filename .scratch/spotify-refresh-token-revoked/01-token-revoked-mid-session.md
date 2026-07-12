# Spotify refresh token gets revoked mid-session → orchestrator can't stop/pause/play

Status: bug #1 OPEN — bug #2 (degraded-stop fallback) **SHIPPED + archived** (`openspec/changes/archive/2026-06-15-stop-speaker-when-spotify-degraded/`); bug #1 (root-cause revocation) = **investigated 2026-06-15, mechanism confirmed + 4 candidates eliminated, exact trigger still unpinned** (system healthy, evidence rotated away — needs a captured recurrence). This file now tracks bug #1 only.

## Bug #1 investigation (2026-06-15)

Code-audited the rotation/persist path and probed laptop + Pi. Findings:

**Mechanism CONFIRMED.** The orchestrator uses a *rotating* PKCE refresh token
(`spotify/token.rs:120-141`: every refresh may return a new refresh_token; the old
one is then dead). Spotify rotating tokens implement **reuse-detection**: replaying
an already-used token from a family makes Spotify revoke the **entire family**
server-side. That is exactly "the Pi's live token dies with no local refresh on the
box" — the 2026-06-13 symptom.

**Eliminated (4 candidates):**
- *Routine deploy clobbering the Pi token* — `env_rendering/tasks/main.yml:261-269`
  initializes the prod token `force: false` (only if absent). Deploys never overwrite
  the Pi's rotated token. RULED OUT.
- *Dev VM cross-revoke* — dev writes a dummy `client_id: dev-mock-client-id` and the
  mock `/api/token` echoes the token unchanged (never rotates the real family).
  RULED OUT.
- *Native laptop orchestrator reading the repo token* — `config.rs:452` defaults
  `RADIOBOX_SPOTIFY_TOKEN_PATH` to the **absolute** `/var/lib/radiobox/spotify-token.json`
  (absent on macOS), so a stray `cargo run` does NOT auto-read the repo-root copy.
  No automatic laptop replay. RULED OUT (as an *automatic* trigger).
- *librespot `--enable-oauth` shares the app* — librespot's cache is `auth_type: 1`
  (stored Spotify AP credentials = a different auth domain from the Web-API OAuth),
  and librespot's OAuth client_id is its own (keymaster), not the orchestrator's
  `7167…da5b0`. It never touches the Web-API refresh-token family. RULED OUT.

**Healthy now.** Pi token `obtained_at = 2026-06-15T05:16:16Z`, file mtime matches to
the second → the Pi orchestrator's rotate-and-persist works in place (no restart in
7 days; rotates the long-lived in-memory token and atomically rewrites disk). Same
`client_id 7167…da5b0` as the laptop copy.

**HAZARD found — stale laptop token (replay landmine).** `make spotify-auth` writes
`./spotify-token.json` in the repo root (default `--out`) *and* scp's a copy to the
Pi. The laptop copy is never advanced (`obtained_at = 2026-06-13T08:48:17Z`, the
post-incident re-mint), so it still holds the **initial, now-used** refresh token of
the current family. It is gitignored (not committed) and not auto-read, but ANY
process explicitly pointed at it that calls refresh would replay a used token →
reuse-detection → revoke the Pi's live token. `make spotify-auth` re-creates this
landmine every run.

**DIAGNOSTIC GAP.** Pi journald retains only ~1h (`radiobox-orchestrator` earliest
entry 2026-06-15T07:46, 712 lines) and the rotation log is `debug!`-level under
`RUST_LOG=info`. The 06-13 evidence is gone and a recurrence won't be captured —
so the exact 06-13 trigger cannot be pinned retroactively.

**LATENT CODE BUG.** `token.rs:131-137`: if the atomic disk write of a rotated token
fails (transient I/O), the server has already rotated the family but disk keeps the
dead old token → the box is permanently degraded until a manual re-mint. Distinct log
`persist rotated refresh_token: …` (not seen in the 06-13 incident, so not the cause,
but a real fragility).

**Remaining live candidates for the 06-13 trigger** (cannot distinguish without a
captured recurrence): (a) the stale laptop/other-host token replayed explicitly, or
(b) a Spotify account-side event (password change / "sign out everywhere" /
app de-authorization in account settings).

**Recommended remediations:**
- A. Remove the replay landmine: delete the laptop `./spotify-token.json`, and change
  `make spotify-auth` to scp from a temp path and not leave a persistent repo-root copy.
- B. Make a recurrence diagnosable: emit a durable token-event record (rotation +
  revocation with timestamps) and/or bump rotation logging to `info` + persistent
  journald retention.
- C. Harden `token.rs` disk-write-fail path (retry / louder degrade) — TDD.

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

- [x] Check the Pi for a second/stray Spotify token consumer or duplicate orchestrator
      process — `lsof` on the token file shows no extra holder; 0 restarts in 7d, one
      long-lived process rotating in place. No duplicate consumer on the Pi.
- [x] Confirm whether any dev/laptop orchestrator shares the same `spotify-token.json` —
      dev VM uses `dev-mock-client-id`; native laptop orchestrator defaults to the
      absolute `/var/lib/radiobox/spotify-token.json` (absent on mac), so the repo-root
      copy is not auto-read. RULED OUT as an automatic trigger. BUT a stale repo-root
      `./spotify-token.json` (same `client_id 7167…da5b0`) is a manual replay landmine.
- [x] librespot `--enable-oauth` — uses a separate auth domain (`auth_type: 1` stored AP
      creds) and its own keymaster client_id, not `7167…da5b0`. Does not touch the
      Web-API refresh-token family. RULED OUT.
- [x] `token.rs` rotation-persist — rotate-and-persist verified healthy on the Pi
      (atomic write, persist-before-acknowledge). Found a latent disk-write-fail
      fragility (131-137) but no use-without-persist window. Not the 06-13 cause.
- [x] Degraded-stop fallback (bug #2) — IMPLEMENTED + deployed (the
      `stop-speaker-when-spotify-degraded` change).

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
- 2026-07-08: **Recurrence captured** — the `token-events.jsonl` audit log paid off.
  Timeline: last healthy rotation 2026-06-27 19:08 CEST; first
  `invalid_grant: Refresh token revoked` 2026-06-27 23:14 CEST (~4h later); 88 revoked
  refresh attempts through 2026-07-08. The log pins *when* the family died but carries
  no *why* — the Jun-27 journal had rotated out by diagnosis time, so the external
  trigger (stale-token replay vs account-side event) remains unpinned. Note the
  laptop repo-root token was re-minted 2026-07-06 (overwriting whatever copy sat there
  on Jun 27), so the replay-landmine evidence is destroyed for this recurrence too.
  Follow-ups filed from this incident: `02-degraded-not-surfaced-on-health-or-verify.md`
  (11 days undetected) and `03-spotify-auth-recovery-footgun.md` (re-auth ran Jul 6
  without `PI_HOST`; token stranded on laptop, Pi never healed).
- 2026-07-12: **Hardening batch landed** (pending prod deploy). Remediation A was
  already shipped earlier (spotify-auth stages in a tempfile, no local copy on
  delivery) and remediation C likewise (`write_token_with_retry` + `persist_failed`
  event). New today: `/health` + verify-pi surface Degraded (see `02-…`, FIXED),
  and the client self-heals from a newer on-disk token without a restart, with
  Pi delivery now the `make spotify-auth` default (see `03-…`, FIXED). Net: the
  next revocation is detected at the next deploy/verify and recovery is one
  `make spotify-auth`. Bug #1's exact external trigger REMAINS unpinned — still
  needs a captured recurrence; `token-events.jsonl` (now also recording
  `reloaded_from_disk`) is the evidence source. Note the "restart is required
  even with a fresh token on disk" statement in the workaround section above is
  obsolete as of today.
