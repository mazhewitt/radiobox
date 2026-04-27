## Why

Slice 2 moved BBC-bound egress into the `bbc` netns (Gluetun) and removed the on-device VPN from root. As a deliberate consequence, Playwright's Chromium — still launched in root netns by vm-service — lost its UK egress, so Tier 3 (browser-driven on-demand resolution and playback control) is broken. Slice 3 restores Tier 3 by moving Chromium into the `bbc` netns while keeping the Fastify HTTP API reachable from the laptop on the LAN.

## What Changes

- Chromium runs in a Podman container we build (`debian:trixie-slim` + `apt install chromium xvfb socat`), joined to Gluetun's network namespace via `--network=container:gluetun`. The container has no LAN route; egress only via Gluetun → NordVPN UK.
- Fastify HTTP server continues to run in root netns and continues to bind its existing LAN port; the laptop orchestrator's view of vm-service is unchanged.
- The CDP bridge from root to bbc is still a Gluetun port-map: `-p 127.0.0.1:9222:9222` on the Gluetun container exposes the Chromium container's CDP endpoint to root's loopback. Inside the Chromium container, Chromium binds CDP on loopback (`127.0.0.1:9223`) and a co-located relay exposes `0.0.0.0:9222` in the same netns. Playwright in root connects via `chromium.connectOverCDP('http://127.0.0.1:9222')` instead of `chromium.launch()`.
- A new systemd unit `radiobox-bbc-chromium.service` runs `podman run --network=container:gluetun ...` against the built image. The unit is `BindsTo=radiobox-gluetun.service` so it cycles with Gluetun. It is written as a thin wrapper around a single `podman run` invocation so slice 4's Quadlet translation is a syntax transform, not a rewrite.
- `deploy/satellite/setup.sh` (and its on-guest provisioner) is extended to install the new unit, the Gluetun port-map flag, `FIREWALL_INPUT_PORTS=9222` in Gluetun's env, and a small image-load step. A new helper builds the Chromium image on the laptop and ships it to the guest via `podman save | ssh ... podman load`.
- `deploy/satellite/verify.sh` gains probes that assert the Chromium container is running with `--network=container:gluetun`, that CDP is reachable from root on `127.0.0.1:9222`, that CDP is *not* reachable from the LAN, and that Chromium has no LAN egress.
- The slice-2 known-broken Tier 3 regression is closed: an on-demand programme resolution flow works end-to-end again from the laptop.
- Deferred to slice 4: containerising vm-service itself (Fastify side), Quadlet-everywhere adoption, migrating the slice-3 Gluetun and Chromium `.service` units to `.container` Quadlet form. This slice keeps the Fastify side as the existing bare `npm run` process and uses bare systemd `.service` units for the two containers it depends on.

## Capabilities

### New Capabilities
*(none)*

### Modified Capabilities
- `network-isolation`: adds a requirement that a CDP-style port-map bridge from `bbc` into root exists via Gluetun's port-publish, that this is the canonical pattern for crossing the namespace boundary, and that the browser process survives Gluetun cycles without manual intervention.
- `browser-control`: adds a requirement that Chromium runs in a Podman container joined to `bbc`; modifies the lifecycle, VPN dependency, restart determinism, runtime metadata, and binary-determinism requirements so the binary lives inside a pinned image rather than at a host path. The "VPN dependency" requirement is now satisfied by Gluetun terminating the tunnel in bbc, not by an on-device root-netns WireGuard interface.

## Impact

- **Code:** `vm-service/src/browser.ts` switches from `chromium.launch()` to `chromium.connectOverCDP()`; binary-readiness and codec probes move post-connect (binary now lives in the container image). Existing endpoints, request/response shapes, and tests' contract surfaces are unchanged.
- **Provisioning:** new `Containerfile` for the Chromium image; new image-build/push helper script; `deploy/satellite/provision-guest.sh` installs the Chromium systemd unit and adds the Gluetun port-map flag; `deploy/satellite/verify.sh` adds the new probes.
- **Dependencies:** Podman is already on the guest from slice 2. The Chromium image adds Debian's `chromium` and `xvfb` packages inside the image (not on the host). No new host packages.
- **Daily driver:** Tier 1/2 paths (including `radiobox play radio4` via the slice-2 SOCKS shim) are unaffected. Tier 3 transitions from intentionally-broken to working.
- **Slice 4:** scope is now (a) containerise Fastify, and (b) migrate the Gluetun and Chromium `.service` units to Quadlet `.container` form. Slice 4 inherits an established image-build/push pipeline and a working `--network=container:gluetun` pattern from slice 3.
