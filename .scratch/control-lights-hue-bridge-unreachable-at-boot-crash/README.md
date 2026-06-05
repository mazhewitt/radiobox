# control_lights still crashes boot when Hue app_key is present but the bridge is unreachable with no cache

Status: needs-triage
Reported: 2026-06-05
Reporter: claude (surfaced by critic during generalise-container-healthchecks)
Epic: [[self-healing-unattended-operation]]

## Problem

The 2026-06-05 degrade fix (`generalise-container-healthchecks`, task 3.2) made a
**missing/unparseable** Hue app_key non-fatal — `init_lights_runtime` now skips
Hue zones and boots degraded. But it only covers the *missing-key* case.

A second boot-abort path remains: when the app_key file **is** present and parses,
but the Hue bridge is **unreachable AND there is no groups cache**,
`hue::build_groups_map(...).await?` propagates `Err`, `init_lights_runtime`
returns it, and the orchestrator `?`-exits before binding 8080 — the exact
"box looks dead and isn't" failure the epic targets, just via a different door.

See `crates/radiobox-orchestrator/src/skills/control_lights/mod.rs` (the
`HueAppKey::load` Ok-arm calls `build_groups_map(...).await?`) and the deliberate
fatal policy documented at `control_lights/hue.rs:~225` (4xx fatal; 5xx + no
cache fatal).

## Why it usually doesn't bite (and when it would)

The Hue groups cache is bind-mounted at `/var/lib/radiobox/hue:Z`
(`radiobox-orchestrator.container.j2`), so once **one** successful pairing +
discovery has run, the cache persists across restarts and a briefly-unreachable
bridge at boot is tolerated. The exposed window is a **fresh Pi**: `make pair-hue`
has written the app_key but no discovery has ever cached the groups, and the
bridge is briefly unreachable at first boot → orchestrator refuses to start.

## Proposed shape (decide at triage)

Extend the degrade policy: treat **Hue unreachable-at-boot with no cache** the
same as missing-key — skip Hue zones, log a warning, boot degraded; let the
existing recovery/refresh path pick the bridge up later. Keep the genuinely-fatal
cases fatal (malformed lights.yaml, ambiguous room/zone name, 4xx auth errors —
those are real misconfigurations, not transient unavailability).

Open question: is there a lights-refresh-on-demand path that would re-discover
Hue groups after a degraded boot, or does degraded mean "no Hue until restart"?
If the latter, pair the degrade with a periodic re-discovery so an unattended
box self-heals its Hue zones once the bridge returns.

## Relationship to other work

- Born out of [[service-healthcheck-auto-restart-all-containers]] /
  `generalise-container-healthchecks` (the from-scratch gate exposed the
  missing-key crash; this is the sibling case left deliberately out of that fix
  to keep scope tight — user approved the missing-key degrade only).
- Same epic philosophy as [[librespot-connect-session-drift]]: a single
  dependency's transient unavailability should not leave the fixed kitchen Pi
  in a permanent dead state.
