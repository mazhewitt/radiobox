## Why

Phase 2 needs to reshape the dev VM into the two-namespace target shape so later slices (browser-into-bbc, containerise vm-service, resolver consolidation, mpv container) have a stable foundation. Today the VM is single-netns with NordVPN as its system-wide default route — every service is coupled to the UK tunnel and there is no structural guarantee that BBC-touching code can't leak around the VPN.

This change introduces the `bbc` netns by running a **Gluetun** container that terminates a single NordVPN WireGuard session with kill-switch on, and bind-mounting its container netns into `/var/run/netns/bbc`. Two earlier architectures were tried and rejected before landing on Gluetun: cloning the live NordLynx session (server-side key dedup), and macvlan + UCG-routed VPN (UniFi can't bridge a WG VPN Server peer to a WG VPN Client). Gluetun is network-independent, provider-agnostic, and matches the slice 4 container shape — it's the same scaffolding the Pi gets in slice 10. See [DESIGN.md §Network isolation](../../../DESIGN.md) and memory `project_ucg_routing_constraint` for the rationale trail.

## What Changes

- Add `deploy/satellite/setup.sh` v1 — laptop-run orchestrator (mirrors `deploy/vm/deploy.sh` shape, sources `deploy/lib/remote.sh`) that provisions a Ubuntu ARM guest over multipass/ssh transport. Idempotent.
- Add `deploy/satellite/provision-guest.sh` — runs as root on the guest. Installs Podman, starts a Gluetun container configured for NordVPN UK with kill-switch enabled, bind-mounts Gluetun's container netns into `/var/run/netns/bbc`. **Stops and disables `nordlynxd` in root netns** (single Nord session policy).
- Update `deploy/satellite/verify.sh` — Probe D's interface check changes from `wg0` to whatever interface Gluetun exposes inside its netns (likely `tun0`); add a fifth probe asserting the Gluetun container is `Connected` and the in-container kill-switch firewall is active.
- Add a small **bbc-side SOCKS proxy** (single Quadlet-launched container or systemd unit attached to `/var/run/netns/bbc`) so the laptop's `LocalMpv` can still reach UK-routed egress after root nordlynxd is gone.
- Update the laptop-side `LocalMpv` invocation to wrap its SOCKS connection in `ssh -L <local>:localhost:<bbc-socks>` to the VM (one-line change in [crates/radiobox-orchestrator/src/playback/local_mpv.rs](../../../crates/radiobox-orchestrator/src/playback/local_mpv.rs) or whichever module currently spawns the proxy/tunnel — to be located during implementation). This is a transitional shim, retired in slice 7 alongside `LocalMpv` itself.
- Wire `deploy/vm/deploy.sh` to invoke `deploy/satellite/verify.sh` as a prerequisite check (already implemented for the previous architecture; verify it still works for Gluetun).
- Operator prerequisite: a NordVPN access token (or WireGuard credentials per Gluetun's NordVPN config) supplied via env file consumed by the Gluetun container. Document expected env keys in `deploy/satellite/README.md`.
- **Known regression accepted in this slice:** vm-service Tier 3 (Chromium) loses UK egress because root nordlynxd is removed. Tier 3 is fallback-only — slice 1 made the daily driver `radiobox play radio4` pure Tier 2, so it stays green. Tier 3-dependent flows (some on-demand programmes) are documented as known-broken until slice 3 moves Chromium into `bbc`.

## Capabilities

### New Capabilities

- `network-isolation`: The host provides a `bbc` network namespace whose only network interface is the WireGuard tunnel terminated by a Gluetun container, configured for a UK NordVPN exit with an in-container kill-switch firewall. The namespace is bind-mounted into `/var/run/netns/bbc` so `ip netns exec bbc …` and systemd's `NetworkNamespacePath=/var/run/netns/bbc` both work. Services that need UK-routed, LAN-blind network access run (in later slices) inside `bbc`.

### Modified Capabilities

- None. No existing spec's requirements change; vm-service spec stays the same (its Tier 3 regression is a known transient, not a contract change).

## Impact

- New files: `deploy/satellite/setup.sh`, `deploy/satellite/provision-guest.sh`, `deploy/satellite/README.md`, plus a small SOCKS-proxy artefact (probably a Quadlet unit + container reference, depending on how compact the bbc-side proxy ends up).
- Existing kept files (architecture-agnostic, already extracted in earlier passes): `deploy/lib/remote.sh`, `deploy/satellite/verify.sh` (probes A/B/C unchanged; D rewritten; E added), `deploy/satellite/tests/idempotency.sh`, `deploy/vm/deploy.sh` lib refactor.
- vm-service runtime: no code changes, but its Tier 3 path becomes a known-broken regression until slice 3.
- Laptop-side: the orchestrator's LocalMpv path gains an `ssh -L` wrapper around its SOCKS connection. One-line change in the LocalMpv invocation.
- Operator surface: provide NordVPN credentials via env. The UCG / household router needs no configuration of any kind.
- DESIGN.md target state already reflects the Gluetun architecture (updated in the same session); this change implements that target for the dev VM.
- Daily-driver path (`radiobox play radio4` via `LocalMpv`) stays working through the new SOCKS shim.
