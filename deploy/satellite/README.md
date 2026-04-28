# deploy/satellite

Canonical deploy directory for the `bbc` network-isolation foundation. Run the laptop-side entrypoint from the repo root:

```bash
bash deploy/satellite/setup.sh
```

This slice provisions the guest so `/var/run/netns/bbc` is backed by a Gluetun container that owns the UK-routed VPN session. Re-run checks at any time with:

```bash
bash deploy/satellite/verify.sh
```

The target architecture is described in [DESIGN.md](../../DESIGN.md) under `Network isolation`.

The canonical laptop guest for this flow is now a Lima-managed Debian arm64 VM. For the audio-capable path use `VM_TYPE=qemu`, because Lima `vz` on the MacBook does not expose a guest ALSA device.

## Operator flow

1. Fill in `resolver/.env` from `resolver/.env.example`.
2. Supply a real `NORDVPN_ACCESS_TOKEN`.
3. Keep `NORDVPN_CONNECT_GROUP=uk` unless you need a different CLI target.
4. Keep `GLUETUN_VPN_COUNTRIES=United Kingdom`.
5. Keep `GLUETUN_FIREWALL=on`.
6. Choose one Ollama routing mode:
	- Direct mode: set `OLLAMA_BASE_URL` in `resolver/.env` to a VM-reachable endpoint (prefer a LAN IP; avoid `.local` mDNS names).
	- Bridge mode: set `OLLAMA_LAN_BRIDGE_ENABLED=1` (and optionally `OLLAMA_LAN_BRIDGE_PORT` / `OLLAMA_LAN_BRIDGE_TARGET_URL`) so `setup.sh` starts/reuses a laptop-side bridge and injects a VM-reachable `OLLAMA_BASE_URL` automatically.
7. Run `bash deploy/satellite/setup.sh` from the laptop.
8. Re-run `bash deploy/satellite/verify.sh` after any guest restart, VPN change, or provisioning retry.

`deploy/vm/` remains in place until slice 10. It continues to own resolver provisioning and deployment; `deploy/satellite/` now owns the network-isolation foundation that resolver depends on.

## Slice 3 — Chromium in `bbc`

Slice 3 adds a dedicated Chromium runtime inside the Gluetun-backed `bbc` namespace.

- `radiobox-bbc-chromium.service` runs the image built from `resolver/chromium/Containerfile` with `--network=container:gluetun`, so Chromium shares Gluetun's namespace instead of root netns.
- Inside the container, Chromium listens on `127.0.0.1:9223` and `resolver/chromium/entrypoint.sh` starts a co-located `socat` relay on `0.0.0.0:9222`.
- Gluetun publishes `-p 127.0.0.1:9222:9222`, which makes `http://127.0.0.1:9222/json/version` the canonical root-netns debug probe while keeping the CDP port closed on the guest LAN address.
- The Fastify side of resolver still runs from `deploy/vm/`; it now uses `chromium.connectOverCDP('http://127.0.0.1:9222')` and exits on disconnect so systemd can restart it.
- Tier 3 is restored on top of this bridge: BBC Sounds search/play-page resolution happens in the Chromium session inside `bbc`, and MediaSelector calls that need BBC auth cookies are fetched from that browser context instead of the laptop SOCKS client.

## Image build/push

Build and ship the Chromium image from the laptop with:

```bash
bash deploy/satellite/build-and-push-chromium.sh
```

What the helper does:

- Builds `resolver/chromium/Containerfile` locally with Podman if `localhost/radiobox-bbc-chromium:$CHROMIUM_IMAGE_TAG` is not already present.
- Defaults the tag to `debian-trixie-YYYYMMDD` when `CHROMIUM_IMAGE_TAG` is not already set.
- Persists the chosen `CHROMIUM_IMAGE_TAG` back into `resolver/.env`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load` (or `limactl copy` during Lima bootstrap before steady-state SSH takes over).
- Verifies the guest can see the same image tag before exiting.

Re-run it when:

- `resolver/chromium/Containerfile` changes.
- `resolver/chromium/entrypoint.sh` changes.
- You want to roll a new dated tag after updating the Chromium runtime packages.

## Image build/push — orchestrator

Build and ship the Radiobox orchestrator binary image from the laptop with:

```bash
bash deploy/satellite/build-and-push-orchestrator.sh
```

What the helper does:

- Builds `crates/radiobox-orchestrator/Containerfile` locally with Podman using the full repo root as the build context.
- Defaults the tag to `debian-bookworm-YYYYMMDD` when `ORCHESTRATOR_IMAGE_TAG` is not already set.
- Persists the chosen `ORCHESTRATOR_IMAGE_TAG` back into `resolver/.env`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load`.
- Verifies the guest can see the same image tag before exiting.

Re-run it when:

- Any Rust source in `crates/` changes.
- `crates/radiobox-orchestrator/Containerfile` changes.
- You want to roll a new dated tag.

For a combined build-push-restart-verify loop use:

```bash
bash deploy/push-orchestrator.sh
```

This also SSHes into the guest, restarts `radiobox-orchestrator.service`, and polls `/health` on port 8080 before returning.

`deploy/satellite/setup.sh` and `deploy/vm/deploy.sh` both consume the persisted `CHROMIUM_IMAGE_TAG`; they do not rebuild the image themselves.

### resolver

Build and ship the resolver image from the laptop with:

```bash
bash deploy/satellite/build-and-push-resolver.sh
```

What the helper does:

- Builds `resolver/Containerfile` locally with Podman if `localhost/radiobox-resolver:$RESOLVER_IMAGE_TAG` is not already present.
- Defaults the tag to `debian-trixie-YYYYMMDD` when `RESOLVER_IMAGE_TAG` is not already set.
- Persists the chosen `RESOLVER_IMAGE_TAG` back into `resolver/.env`.
- Streams the image to the guest with `podman save | ssh ... sudo podman load` (or `limactl copy` during Lima bootstrap before steady-state SSH takes over).
- Verifies the guest can see the same image tag before exiting.

For a combined build-push-restart-verify loop use:

```bash
bash deploy/push-resolver.sh
```

This also SSHes into the guest, syncs the environment, restarts `radiobox-resolver.service`, and polls `/health` on port 3000 before returning.

## Quadlets

Slice 4 uses in-repo Quadlet sources as the unit source of truth:

- `deploy/satellite/quadlets/radiobox-gluetun.container`
- `deploy/satellite/quadlets/radiobox-bbc-chromium.container`
- `deploy/satellite/quadlets/radiobox-resolver.container`

`deploy/satellite/setup.sh` copies these to `/etc/containers/systemd/` on the guest and runs `systemctl daemon-reload`, which generates the canonical service units:

- `radiobox-gluetun.service`
- `radiobox-bbc-chromium.service`
- `radiobox-resolver.service`

Image tags are injected at install time via placeholder tokens in the source files:

- `__GLUETUN_IMAGE_TAG__`
- `__CHROMIUM_IMAGE_TAG__`
- `__RESOLVER_IMAGE_TAG__`

After editing any `.container` source, re-run:

```bash
bash deploy/satellite/setup.sh
```

Do not hand-edit generated unit files under `/run/systemd/generator/`.

## Env keys

The laptop-side source of truth remains `resolver/.env`.

Required for Gluetun-based provisioning:

- `NORDVPN_ACCESS_TOKEN`: used on the guest to log in to NordVPN and derive a live NordLynx WireGuard config for Gluetun.
- `NORDVPN_CONNECT_GROUP=uk`: CLI target used to establish the temporary NordLynx session before Gluetun takes over.
- `GLUETUN_VPN_COUNTRIES=United Kingdom`: pins the Gluetun container to UK egress.
- `GLUETUN_FIREWALL=on`: leaves Gluetun's in-container kill-switch enabled.

`GLUETUN_WIREGUARD_PRIVATE_KEY` is no longer required for this flow.

Existing VM targeting keys are reused unchanged:

- `VM_PROVIDER`
- `VM_INSTANCE_NAME`
- `VM_HOST`
- `VM_USER`
- `VM_DEPLOY_PATH`

For the canonical Lima laptop path, use `VM_PROVIDER=lima` with `VM_INSTANCE_NAME=<instance>` during bootstrap. `deploy/satellite/verify.sh` now includes a fail-fast ALSA probe for Lima guests, so a qemu guest that has not been moved off the Debian cloud kernel will fail before playback validation.

Optional runtime credentials that stay in the same env file:

- `BBC_ID_EMAIL`
- `BBC_ID_PASSWORD`
- `BROWSER_BINARY_PATH`
- `CDP_URL`
- `RESOLVER_URL`

## Laptop-side configuration

The guest bridge keeps the existing LocalMpv SOCKS endpoint unchanged from the laptop's perspective.

1. Start the guest-side bridge with `bash deploy/satellite/setup.sh`.
2. Open the SSH local forward from the laptop:

```bash
ssh -L 1080:localhost:1080 -N "$VM_USER@$VM_HOST"
```

3. Leave `SOCKS_PROXY=socks5://localhost:1080` unchanged for LocalMpv and Tier 2 probes.

The orchestrator now upgrades `socks5://...` to remote-DNS `socks5h://...` internally before making BBC requests, so the legacy env value remains valid. Setting `socks5h://localhost:1080` explicitly is also fine.

This replaces the older `ssh -D 1080 -N ...` operator step. The forwarded port now lands on the guest root loopback relay, which forwards the connection into the `bbc` namespace's `microsocks` service on `127.0.0.1:1080`.

## Notes

- `deploy/satellite/setup.sh` is intended to be safe to re-run on an already-provisioned guest.
- `deploy/satellite/verify.sh` is the standalone health check and should be the first thing to run when debugging guest network isolation.
- If anything BBC-facing needs a UK IP during validation, ensure the guest can still reach NordVPN and that the VM-side environment points at the correct target.

## Manual idempotency check

CI does not currently provide a netns-capable, container-capable VM target for this slice, so re-run safety stays manual.

From the repo root on the laptop:

```bash
bash deploy/satellite/tests/idempotency.sh
```

The helper runs `deploy/satellite/setup.sh` twice and expects the second guest-side pass to contain only `✓ skipped` markers, with no mutating guest log lines such as `→ installing`, `→ starting`, or `→ binding`.