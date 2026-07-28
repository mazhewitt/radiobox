# Librespot drifts off Spotify Connect after hours; needs auto-recovery

Status: ready-for-human (live drift observation — watch Loki for the next natural drift: the watcher restart should fire before any failed user turn, or the reactive transfer-500 path should recover within the turn; then close this issue). The OpenSpec change `librespot-drift-auto-recovery` was archived 2026-07-25 with its task 5.3 transferred HERE — this scratch issue is now the sole tracker for the observation. Prod verified 2026-07-12: verify-pi green, driftwatch live, manual force-stop wrote the restart-completion stamp (10:38, ~11s restart); task groups 1–4 complete. The 2026-07-11 facets are folded in: host journal-signature driftwatch (proactive), restart-completion stamp gating the reclaim probe (zombie-re-registration race), transfer-500 retry within the reclaim window, and listed-but-500 recovery via the restart-only force-stop trigger.

Accepted gaps from critic review (watch for these during the live observation, task 5.3):
- The driftwatch restart deliberately writes NO completion stamp (spec scopes the stamp to orchestrator-signalled restarts). A driftwatch restart racing a mid-turn reclaim/force-stop wait is safe by argument (the orchestrator's own trigger still fires and stamps), but is untested; if both restarts land in one turn the recovery can exceed the 20s window.
- Recovery keys on the *transfer* step 5xx (`PUT /v1/me/player` → `TransferFailed`). A drifted session that instead 5xxs on the *play* step (`PUT /v1/me/player/play` → `Unreachable`) still gets the immediate terminal error — deliberate, per spec wording; revisit if the field shows that presentation.
Reported: 2026-06-01
Reporter: mazda (via reliability theme triage)
Epic: [[self-healing-unattended-operation]]

> **Finding 2026-06-04 (explore session, while promoting #3).** This issue does
> **not** fit the podman in-container `HealthCmd` pattern that the generalised
> container-healthcheck change (archived `2026-06-05-generalise-container-healthchecks`)
> establishes, despite the epic filing it as "rides #3's pattern":
> - librespot is an **upstream `giof71/librespot` image** we don't control — we
>   can't add a `/health`, a heartbeat file, or a self-exit watchdog to it.
> - the only **authoritative drift signal** (a `transfer` command returning 500)
>   is observable **only through the orchestrator's Spotify Web API session**,
>   not from inside the container. A loopback HealthCmd literally cannot see
>   drift — the process is fine and the device stays *listed*.
> - the orchestrator already experiences it: transfer failures surface as
>   `SpotifyError::DeviceNotFound` / `transfer HTTP {}` at
>   `crates/radiobox-orchestrator/src/spotify/playback.rs:58-64`.
>
> So recovery is **orchestrator-reactive** (on transfer-500 → restart the
> sibling librespot unit), a different mechanism with two genuine unknowns to
> pin down at promotion: (a) how the orchestrator restarts a *sibling container*
> (host hook? `systemctl --user`?), and (b) how to reproduce drift on demand.
> Keep this as its own change; it was excluded from
> `generalise-container-healthchecks`.

## Problem

After hours of uptime the librespot Connect receiver on the Pi drifts out of
the Spotify Connect session: the device still appears in
`/v1/me/player/devices`, but a `transfer`/playback command **500s**. Playback
silently stops working until someone runs `systemctl restart radiobox-librespot`.

This is a documented, recurring failure (see memory: *Long librespot session
drifts from Spotify Connect*). Like the wakeword freeze
([[wakeword-frozen-loop-watchdog]]), the unit stays `active (running)` the whole
time, so neither systemd nor `health-check.sh` has a signal to act on — and on a
fixed kitchen Pi nobody is going to SSH in to recycle it.

## Why this matters

- Spotify is a primary content source; "say play X on spotify → nothing
  happens" is a hard user-facing outage indistinguishable from a broken skill.
- It self-inflicts over *time*, so it tends to hit first thing in the morning
  after an idle overnight — exactly when no one wants to debug.

## Proposed shape

Fits the generalised container-healthcheck pattern (archived `2026-06-05-generalise-container-healthchecks`): give the
librespot container a healthcheck whose probe detects "present but not
transferable", then let restart-on-unhealthy recycle it.

Open design choices (decide during promotion):

1. **Liveness signal.** Options, cheapest first:
   - Probe the librespot event/metadata socket or its local API for session
     state, if it exposes one.
   - Periodic check that the Connect device is not just listed but *accepts* a
     no-op control call — risk: must not disrupt active playback.
   - Heartbeat from librespot's own event log (a "session lost" / reconnect
     marker we can `grep` via a sidecar) → restart on that marker.
2. **Restart safety.** Don't restart mid-playback unless actually broken; guard
   with `StartLimitBurst` so a Spotify-side outage doesn't thrash the unit.
3. **Verification surface.** Hard to repro on demand (drift takes hours). Need a
   way to force/observe the drifted state — investigate whether killing the
   session server-side (e.g. transferring playback away then back) reproduces it
   faster, or instrument and wait on UTM/Pi.

## Relationship to other work

- generalised container-healthcheck pattern (archived `2026-06-05-generalise-container-healthchecks`) — provides the
  healthcheck/restart mechanism this rides on. This issue owns the
  librespot-specific *probe* and the restart-safety nuance.
- [[self-healing-unattended-operation]] — parent epic.

## Triage note

Marked `ready-for-agent` for the *mechanism* (healthcheck + restart), but the
**probe definition** carries genuine unknowns (what state distinguishes
drifted-but-listed from healthy, and how to repro). Pin those down in the
proposal/design step before implementation, or split a `needs-info`
investigation task off the front.

## Comments

- 2026-07-11: **Recurrence captured live in Loki** (all times UTC; user-facing
  symptom: "Sorry, Spotify isn't reachable right now" on "play charlie xcx on
  spotify"). This is drift, NOT the revoked-token bug — the orchestrator's
  refresh token rotated successfully at 15:43:46 the same afternoon
  (`spotify: rotated refresh_token persisted`), and there is no
  `invalid_grant`/`Degraded` in the 48h window. (A Degraded client also speaks
  "isn't authorised", not "isn't reachable" — `skills/spotify.rs:762,857-859`.)

  Timeline:
  - librespot had been churning for days: `Connection to server closed` 07-09
    15:57, 07-10 05:09, 07-11 01:06 and 10:23, with periodic re-auths, on a
    long-lived container.
  - 15:43:47–15:47:38 — librespot stuck in a reconnect loop: re-`Authenticated`
    every ~6 s, `dealer: Wasn't able to reply to dealer request: channel
    closed`, `couldn't load context info: context is not available`, spirc
    reporting stale session `d64299b1…` with `active device is <>`.
  - 15:47:29 — turn "play charlie xcx on spotify" claimed by the spotify skill.
  - 15:47:31 — device lookup missed → `reclaim: signalled host reclaim trigger`.
  - 15:47:32 — `reclaim: Radiobox re-registered after reclaim` — **race**: the
    750 ms device-list poll (`reclaim.rs`) was satisfied by the OLD wedged
    librespot re-registering in its reconnect loop; the reclaim oneshot's
    `systemctl restart radiobox-librespot` had only just sent SIGTERM, which
    the wedged process ignored (podman: `StopSignal SIGTERM failed … resorting
    to SIGKILL` at 15:47:42).
  - 15:47:33 — transfer retry against that zombie device →
    `transfer HTTP 500 Internal Server Error` → `SpotifyError::Unreachable` →
    spoken error (`skills/spotify.rs:798-807`).
  - 15:47:42–44 — old container SIGKILLed, fresh librespot up,
    `session update: <Ok(NEW_SESSION)>`, track loads fine. Self-healed ~10 s
    AFTER the user already heard the failure.

  **New facet for the design:** drift can present as device-ABSENT (not just
  listed-but-500), so the existing DeviceNotFound auto-reclaim does fire — but
  its "re-registered" probe can't distinguish the dying old process from the
  restarted one, and a wedged librespot ignores SIGTERM so the restart takes
  the full 10 s kill timeout, losing the race with the 20 s reclaim window's
  transfer retry. Fixes worth folding in: (a) treat a transfer-500 after
  reclaim as "keep polling until the restart completes, retry once more"
  rather than terminal; (b) have the probe require a *new* librespot session
  (or wait for the unit restart to finish) before declaring re-registered;
  (c) the original ask — proactive drift detection so it never reaches a user
  turn. Repro unknown from the original filing is now partly answered: the
  drift signature in logs is the dealer-channel-closed reconnect loop.

- 2026-07-18 (housekeeping sweep, task 5.3 check): NO natural drift yet.
  Loki shows the driftwatch unit running continuously since 2026-07-12 11:02
  ("watching radiobox-librespot journal threshold=3 window=90s cooldown=600s")
  with zero drift-trigger/restart events, and no transfer-500 / force-stop /
  reclaim lines in the orchestrator in the same 6-day window. Keep waiting —
  historical inter-drift gaps were hours-to-days, so a quiet week is plausible
  but getting long; if nothing by ~2026-07-26 consider closing on the strength
  of the manual force-stop validation alone.

- 2026-07-28: **Natural drift finally observed — and driftwatch did NOT fire.**
  User report: "spotify is broken on the pi". Diagnosed live on the Pi.

  This is drift, NOT the revoked-token bug: Web-API searches succeeded
  throughout (`spotify search attempt ... hit=true` at 21:21), `/health`
  reported `spotify: {configured: true, degraded: false}`, and the last
  `token-events.jsonl` entry is a clean `rotated` on 07-12.

  **New presentation — key starvation.** The container had been up 28h
  (since 07-27 17:14). librespot accepted the transfer and *loaded* the
  track, so neither DeviceNotFound-reclaim nor the transfer-500 path was
  reached — the failure is one step further in:
  - 21:21:04 `Loading <party 4 u>`
  - 21:21:05 `unexpected shutdown` / `Broken pipe (os error 32)` /
    `Spirc shut down unexpectedly` → reconnect, ONE `Authenticated as`
  - 21:21:06 `Audio key response timeout` → `Unable to load key, continuing
    without decryption`
  - 21:21:25 `Unable to read audio file: Symphonia Decoder Error: end of
    stream` → `Skipping to next track`

  The audio-key request is issued on the channel that just died, so the
  track decodes to nothing. User-facing symptom is silence, and the
  orchestrator reports success (`state: playing`) — worse than an error,
  because nothing surfaces. Two turns failed this way (19:38, 21:21).

  **Why the watcher missed it:** signature A needs >=3 re-auths in 90s plus
  a dealer channel-closed. This presentation re-auths exactly ONCE per play
  attempt, so the threshold was never approached; driftwatch logged nothing
  in 2 days. The wedge persisted until a manual
  `systemctl restart radiobox-librespot` (21:37), after which the SAME track
  loaded cleanly (`<party 4 u> (296653 ms) loaded`).

  **Fixed:** driftwatch signature B — an `Audio key response timeout` within
  the window of a session drop (`Spirc shut down unexpectedly` /
  `Broken pipe`). Fixture is the live capture above; a negative fixture
  guards the lone-unplayable-track case (region lock also ends in
  "end of stream" but has neither half). `make test-all` green.

  Residual: signature B is still *reactive* — it fires on the failed turn
  and restarts, so the NEXT turn works but the triggering one is still lost
  (silently). Proactive detection (the original ask) remains open; a probe
  that notices the receiver has been up N hours with a dropped spirc, before
  a user asks, is the shape worth exploring.
