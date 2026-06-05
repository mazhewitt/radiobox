## Why

Gluetun wedges in two distinct ways during long uptimes and on deploy-time
restarts, and neither self-recovers today: a *DNS-through-tunnel flap* (tunnel
up, gluetun's own VPN-only restart loops every ~7s forever) and a
*route-to-server wedge* (`route add … status 2` → `Host is unreachable` from
inside the netns). Both have required a human — a `systemctl restart` or, worse,
a full Pi reboot — and the route wedge also turns an otherwise-good deploy into a
hard `failed=1`. This was the explicit follow-up left open when gluetun was
excluded from `generalise-container-healthchecks` (it has no podman `HealthCmd`),
and recurred on UTM as recently as 2026-06-05.

This is Phase 3 work (on-VM container self-healing), affecting Tier 2/3 (the BBC
UK-egress path) on both deployment targets (Pi prod, UTM dev).

## What Changes

- Add a Quadlet-level `HealthCmd` to `radiobox-gluetun` that probes gluetun's
  own control-server health endpoint (`127.0.0.1:9999`, already used by the
  deploy gate), with `HealthOnFailure=kill` so systemd's existing
  `Restart=always` recovers it — closing the self-healing loop for the one
  long-running container that was left out.
- Exploit the fact that gluetun's quadlet `ExecStartPre` already wipes the
  `bbc` netns pin and `podman rm -f`s the container: a unit restart is therefore
  a **full recreate**, so one recovery action covers **both** wedge sub-modes
  (the flap *and* the route wedge) with no sub-mode detection.
- Set `HEALTH_RESTART_VPN=off` so gluetun's *internal* VPN-only restart (proven
  insufficient — it flaps indefinitely) stops fighting the unit-level recreate;
  gluetun reports health, the unit owns recovery.
- Make the deploy-time gluetun health gate robust: on timeout, recreate-then-retry
  (or warn-not-fail) instead of hard-failing an otherwise-good deploy, mirroring
  the warmup grace `verify.sh` already has.
- Add an `ExecStartPost` to the gluetun unit that restarts the netns-dependent
  bbc stack (`bbc-netns`, `-socks`, `-socks-relay`, `-chromium`, `-cdp-relay`,
  `resolver`) after gluetun comes up — without it the runtime self-heal recovers
  gluetun but leaves the BBC tier down, because those dependents `BindsTo` gluetun
  and nothing restarts them on a systemd auto-restart. (`Upholds=` was tried and
  rejected: it deadlocks the `Network=container:gluetun` recreate.)

## Capabilities

### New Capabilities
<!-- none -->

### Modified Capabilities
- `container-self-healing`: extend the self-heal loop to cover a VPN/netns
  container that has no first-party HTTP `/health` endpoint — probe the
  control-server health port, recover via recreate (not just in-process
  restart), and disable the container's own insufficient internal restart.
- `network-isolation`: the deploy-time gluetun health gate SHALL recover a
  wedged gluetun by recreate-then-retry rather than hard-failing the deploy,
  and SHALL NOT fail an otherwise-good deploy on a transient VPN warmup.

## Impact

- `deploy/satellite/quadlets/radiobox-gluetun.container` and
  `deploy/ansible/roles/quadlet_install/templates/radiobox-gluetun.container.j2`
  — add the `Health*` stanza.
- `deploy/ansible/roles/env_rendering/templates/gluetun.env.j2` — add
  `HEALTH_RESTART_VPN=off`.
- `deploy/ansible/roles/service_lifecycle/tasks/main.yml` — recreate-then-retry /
  warn-not-fail around the `Wait for Gluetun health endpoint` gate.
- Behavioural: when gluetun is killed the whole `bbc` netns drops momentarily
  (resolver Tier 2/3, bbc-chromium, librespot share it); they recover via their
  own restart policies. BBC content is briefly unavailable during a recreate;
  wake loop, Piper, local audio, and Spotify-Connect-after-recovery are
  unaffected. Requires `make test-from-scratch-deployment` (touches Quadlet
  units + provisioning).
