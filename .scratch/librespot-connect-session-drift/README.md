# Librespot drifts off Spotify Connect after hours; needs auto-recovery

Status: ready-for-agent (own change — does NOT ride #3's in-container pattern)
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
