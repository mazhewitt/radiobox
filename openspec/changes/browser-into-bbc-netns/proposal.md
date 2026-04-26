## Why

Slice 2 moved BBC-bound egress into the `bbc` netns (Gluetun) and removed the on-device VPN from root. As a deliberate consequence, Playwright's Chromium — still launched in root netns by vm-service — lost its UK egress, so Tier 3 (browser-driven on-demand resolution and playback control) is broken. Slice 3 restores Tier 3 by moving Chromium into the `bbc` netns while keeping the Fastify HTTP API reachable from the laptop on the LAN.

## What Changes

- vm-service launches Chromium inside the `bbc` netns (which is Gluetun's netns from slice 2) via a systemd sub-unit using `NetworkNamespacePath=/var/run/netns/bbc`. Chromium has no LAN route; egress only via Gluetun → NordVPN UK.
- Fastify HTTP server continues to run in root netns and continues to bind its existing LAN port; the laptop orchestrator's view of vm-service is unchanged.
- A CDP bridge connects root-netns Fastify/Playwright to bbc-netns Chromium. The bridge mechanism is one of:
  - **(a)** Gluetun started with a port-map exposing the CDP port back into root (the same pattern slice 4's containers will use to expose ports out of bbc), or
  - **(b)** A small `socat`/`nc` relay that bridges a root unix socket (or loopback port) into a loopback address inside bbc.
  The choice between (a) and (b) is the structural decision in this slice and is left for design.md.
- `deploy/satellite/setup.sh` (and its on-guest provisioner) is extended to install the Chromium-in-bbc systemd unit and the CDP bridge.
- `deploy/satellite/verify.sh` gains a probe that asserts Chromium runs in `bbc` (`ip netns identify $(pgrep chromium)` returns `bbc`) and that the CDP bridge is reachable from root.
- The slice-2 known-broken Tier 3 regression is closed: an on-demand programme resolution flow works end-to-end again from the laptop.
- Deferred to slice 4: containerising vm-service itself (Fastify side), Quadlet-everywhere adoption, and migrating the Chromium-in-bbc unit into a Quadlet `.container` joining `--network=container:gluetun`. This slice keeps the Fastify side as the existing bare `npm run` process and uses a plain systemd `.service` unit for Chromium.

## Capabilities

### New Capabilities
*(none)*

### Modified Capabilities
- `network-isolation`: adds a requirement that `/var/run/netns/bbc` is a stable bind mount targetable by systemd `NetworkNamespacePath=` for non-Gluetun processes, and that a documented CDP-style loopback bridge exists between root and `bbc` for vm-service's use.
- `browser-control`: adds a requirement that the Chromium process runs in the `bbc` namespace with no LAN egress, while the Fastify HTTP API remains in root and continues to bind the existing LAN port; clarifies that the "VPN dependency" requirement is now satisfied by Gluetun terminating the tunnel in bbc, not by an on-device root-netns WireGuard interface.

## Impact

- **Code:** `vm-service/` startup is split: Fastify boots in root as today; Chromium launches via a systemd unit (or a child supervised by Fastify with `nsenter`) that joins `bbc`. Playwright's CDP connection in Fastify points at the bridge endpoint instead of `localhost:9222`.
- **Provisioning:** `deploy/satellite/provision-guest.sh` installs the Chromium-in-bbc unit and the CDP bridge; `deploy/satellite/setup.sh` orchestrates the rollout; `deploy/satellite/verify.sh` adds the new probes.
- **Dependencies:** depending on the bridge choice, may add `socat` to the guest package list (already present from slice 2's SOCKS relay) or rely on Gluetun's port-map config (no new package).
- **Daily driver:** Tier 1/2 paths (including `radiobox play radio4` via the slice-2 SOCKS shim) are unaffected. Tier 3 transitions from intentionally-broken to working.
- **Slice 4:** the Chromium-in-bbc systemd unit and the CDP bridge are interim; both fold into the Quadlet `--network=container:gluetun` model when vm-service itself is containerised. Choosing the bridge mechanism with that future migration in mind is a constraint on this slice's design.
