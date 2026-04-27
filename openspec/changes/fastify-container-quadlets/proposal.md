## Why

Slice 3 left vm-service in a half-containerised state: Chromium runs in a Podman container inside `bbc`, but the Fastify control side still runs as a bare `node index.js` under a hand-written `.service` unit, and both `radiobox-gluetun` and `radiobox-bbc-chromium` are managed by hand-written wrapper units instead of Quadlets. This is the last structural step before slice 5 starts moving real services onto the VM as their target form. Containerising Fastify and translating the slice-2/3 units into Quadlet `.container` files makes the VM image-based throughout, gives every later slice (orchestrator, resolver, mpv, piper, wakeword) a single deploy mechanism to reuse, and finishes paying off the slice-3 hand-off note that this slice would inherit the established image-build/push pipeline.

This is part of Phase 2 (Reshape the VM to be Pi-shaped) and finishes the "VM as Pi-shaped dev environment" reshaping before slice 5 starts moving responsibilities onto it. No content tier changes — Tier 1/2/3 paths through Fastify and Chromium are preserved bit-for-bit.

## What Changes

- New `vm-service/Containerfile` that produces a Fastify-only image: Node 22 LTS slim base, the built `dist/` plus production `node_modules`, no Chromium, no Xvfb. Tagged on the same dated scheme as the Chromium image (`localhost/radiobox-vm-service:debian-trixie-<YYYYMMDD>`).
- New `deploy/satellite/build-and-push-vm-service.sh`, mirroring `build-and-push-chromium.sh`: builds locally, `podman save | ssh ... podman load`, idempotent skip if the dated tag already exists on the guest.
- Three Quadlet `.container` units installed under `/etc/containers/systemd/`:
  - `radiobox-gluetun.container` — replaces the hand-written `radiobox-gluetun.service`. Owns the `bbc` netns. Carries the same env file, the existing `127.0.0.1:9222:9222` port-map, `FIREWALL_INPUT_PORTS=9222`, kill-switch, and now also a `127.0.0.1:3000:3000` port-map so the future Fastify container can publish into root via the same canonical mechanism (kept consistent with the slice-3 contract: only Gluetun publishes ports out of `bbc`, even though Fastify itself sits in root in this slice — see Design for the rationale).
  - `radiobox-bbc-chromium.container` — replaces the hand-written `radiobox-bbc-chromium.service`. Joins Gluetun via `Network=container:radiobox-gluetun` (the Quadlet equivalent of `--network=container:gluetun`). Carries the existing `BindsTo=`/`PartOf=`/`ExecStartPre=podman rm -f` semantics expressed in Quadlet-native form.
  - `radiobox-vm-service.container` — new Fastify container in root netns. Publishes the existing port 3000 on `0.0.0.0:3000` (LAN-reachable from the laptop, unchanged contract). Mounts the BBC storage state directory from the host as a volume. Connects to Chromium at `http://127.0.0.1:9222` via the Gluetun port-map (the existing slice-3 CDP bridge is reused as-is — Fastify-in-container talks to root-host loopback via `--network=host` or an equivalent shape; see Design).
- `deploy/satellite/provision-guest.sh` rewritten to install Quadlet `.container` units in `/etc/containers/systemd/` and run `systemctl daemon-reload` to materialise the generated `.service` units, instead of writing `.service` files directly. The hand-written `radiobox-gluetun.service` and `radiobox-bbc-chromium.service` files are removed and the units they generate (now Quadlet-sourced) keep the same names so existing `systemctl` commands, journalctl filters, and verifier probes continue to work without rename churn.
- `deploy/vm/deploy.sh` collapses to: build the new vm-service image, `podman save | ssh ... podman load`, `systemctl restart radiobox-vm-service`. The legacy `dist/`-rsync, `npm install` on guest, `refresh_vm_service_unit`, and standalone `prepare_browser_runtime` paths are removed — all four were pre-Quadlet artefacts and lose their purpose once Fastify is image-based. `deploy/satellite/setup.sh` remains the canonical installer; `deploy/vm/deploy.sh` becomes the upgrade entry point.
- `deploy/satellite/verify.sh` adds three probes: (a) all three `.container` files are present in `/etc/containers/systemd/` with the canonical content, (b) all three generated units (`radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, `radiobox-vm-service.service`) are active and were generated from Quadlet sources (visible in `systemctl cat`), (c) `curl -sf http://<guest-lan-ip>:3000/health` succeeds against the new Fastify container with the existing slice-3 response shape.
- `deploy/satellite/README.md` gains an "Image build/push — vm-service" section and a "Quadlets" section explaining the unit-source layout and how to regenerate units after editing.
- **BREAKING (operator-visible only):** the hand-written `/etc/systemd/system/radiobox-gluetun.service`, `/etc/systemd/system/radiobox-bbc-chromium.service`, and `/etc/systemd/system/vm-service.service` files are deleted from the guest. Operators who have local edits to those files lose them; the new sources of truth are the Quadlet `.container` files. Unit names are unchanged so this is invisible to anything that uses `systemctl` by name.

## Capabilities

### New Capabilities
- `vm-service-packaging`: how the Fastify control side of vm-service is packaged, deployed, and lifecycle-managed as a Podman container. Covers the Containerfile contract (image content, base, no-Chromium-included), the dated-tag build/push flow, the Quadlet-managed unit shape, the root-netns placement, the port-3000 LAN exposure, and the CDP-to-Chromium connection path. Sibling to `vm-service-health` (which describes the `/health` endpoint shape, not the runtime).

### Modified Capabilities
- `network-isolation`: adds a requirement that the Gluetun and Chromium-in-`bbc` services are Quadlet-managed `.container` units (rather than hand-written `.service` units). The port-map, kill-switch, bind-mount, restart-cascade, and idempotency requirements are unchanged in behaviour but their satisfaction now flows through Quadlet. Adds a port-map entry for `127.0.0.1:3000:3000` to the Gluetun container so the canonical "only the netns owner publishes ports" pattern is preserved as future `bbc`-resident services need root reachability (forward-looking; not actually used by Fastify in this slice since Fastify stays in root).
- `browser-control`: the "Chromium runs in a Podman container" requirement is unchanged in intent; updates the lifecycle wording to reference the Quadlet-generated unit (still named `radiobox-bbc-chromium.service`) and adds a requirement that the unit's source of truth is `/etc/containers/systemd/radiobox-bbc-chromium.container`.

## Impact

- **Code:**
  - New `vm-service/Containerfile` and `vm-service/.dockerignore`.
  - `vm-service/src/index.ts` — confirm `HOST=0.0.0.0` and `PORT=3000` defaults still work inside the container (no behavioural change expected; just verifying).
  - `vm-service/src/browser.ts` — no logic change; `CDP_URL` already configurable via env. Default stays `http://127.0.0.1:9222`.
- **Provisioning:**
  - New `deploy/satellite/build-and-push-vm-service.sh`.
  - Three new `.container` files under `deploy/satellite/quadlets/` (or similar in-repo path), copied to `/etc/containers/systemd/` by `provision-guest.sh`.
  - `provision-guest.sh` rewritten to install Quadlet sources and remove the hand-written `.service` files. Idempotent (`write_if_different` pattern preserved).
  - `deploy/vm/deploy.sh` slimmed to image-build + image-load + `systemctl restart radiobox-vm-service`.
  - `deploy/satellite/verify.sh` gains the Quadlet-source and Fastify-LAN-reachability probes.
- **Dependencies:** Podman 4.4+ is required on the guest for Quadlet support. Ubuntu 24.04's stock Podman is 4.9+, so no upgrade needed on the current dev VM. No new host packages beyond what's already on the slice-3 guest.
- **Daily driver:** `radiobox play radio4` continues to work via the slice-2 SOCKS shim plus laptop-side `LocalMpv`. `/health`, `/status`, and all `/playback/*` endpoints keep their existing contracts. Tier 3 keeps working through Chromium.
- **Slice 5:** inherits a guest with Podman + Quadlet + a working three-container `.container` set, an image-build/push helper that's been used twice (Chromium and Fastify), and a `deploy/satellite/setup.sh` that is the only mechanism for provisioning. The orchestrator container in slice 5 is a fourth `.container` file installed the same way.
- **Operator workflow:** unchanged on the laptop. `deploy/satellite/setup.sh` provisions; `deploy/vm/deploy.sh` upgrades. The guest is now image-based throughout, but the verbs the operator runs are the same.
