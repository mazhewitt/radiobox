## Context

The dev VM today is a Multipass Ubuntu 24.04 guest where NordVPN's CLI sets the system default route to a UK NordLynx tunnel. Every service shares that tunnel; there is no structural way to keep some traffic off the VPN or to guarantee that BBC code can't leak around it. The target shape (DESIGN.md §Network isolation) is two namespaces — `root` for orchestrator/Ollama/MCP/Piper/wakeword/SSH/mDNS, `bbc` for resolver/Chromium/mpv with a single UK egress and no LAN reachability.

Slice 2 lands the foundation: the namespaces exist, are validated, and the daily driver continues to work. Three architectures were explored:

1. **On-device WireGuard cloned from NordLynx.** Extracted the live `nordlynx` config and tried to bring up `wg0` in `bbc` from it. WireGuard handshake completed but no traffic returned (`0 B received`). NordVPN's server deduplicates per private key — the second peer using the same key was silently dropped. Memory: `project_nordlynx_key_rotation` (now retired).
2. **macvlan + UCG-routed NordVPN VPN Client.** Created a macvlan child of `eth0` with a distinct MAC, moved it into `bbc`, configured the UCG to policy-route that MAC through a NordVPN VPN Client. Tested with a UCG WireGuard server peer — WG tunnel between VM and UCG worked end-to-end (handshake, bytes flowing), but the UCG cannot policy-route traffic from a WG VPN Server peer through a WG VPN Client interface. Egress fell through to the household WAN. Memory: `project_ucg_routing_constraint`.
3. **Gluetun container.** A long-running Gluetun container terminates a single NordVPN WireGuard session inside its own netns, with an in-container kill-switch firewall. The container netns is bind-mounted into `/var/run/netns/bbc` so it shows up as a named netns to the host (lets services join via `NetworkNamespacePath=` and lets verifier probes use `ip netns exec bbc …`). The preferred image source is `ghcr.io/qdm12/gluetun:<tag>` with `docker.io/qmcgaw/gluetun:<tag>` as a documented fallback. This is the architecture this change implements.

A constraint inherited from the third architecture: a single NordVPN session per public IP. Root netns currently runs `nordlynxd` (slice 1's daily driver depends on it for vm-service Tier 3 + the laptop's LocalMpv SOCKS path). Adding a second Nord session via Gluetun while root nordlynxd is still up would either dedup on Nord's side or fight for routing; either way it breaks. Slice 2 therefore stops and disables `nordlynxd` and replaces the LocalMpv path with a bbc-side SOCKS proxy reached over `ssh -L` (Option B from the design pivot — the cheapest move that preserves the daily driver while honouring the single-Nord-session constraint).

## Goals / Non-Goals

**Goals:**
- After `deploy/satellite/setup.sh` runs against the dev VM, `/var/run/netns/bbc` exists, is the Gluetun container's netns, and from inside it the egress IP geolocates to UK.
- Gluetun's in-container firewall kill-switch is verified active by the verifier — if the Nord tunnel drops, bbc traffic is dropped, not leaked.
- Root netns retains the LAN default route and reaches the inference host (Ollama on Mac Studio); no on-device VPN runs there.
- `radiobox play radio4` from the laptop continues to play through the new bbc-side SOCKS proxy reached via `ssh -L`. Daily driver invariant preserved.
- `deploy/satellite/setup.sh` is idempotent — re-running on a provisioned host is a no-op (Gluetun container already running, netns already bind-mounted, root nordlynxd already disabled).
- `deploy/vm/deploy.sh` invokes `deploy/satellite/verify.sh` as a prerequisite check and fails loudly if the bbc netns is missing.

**Non-Goals:**
- Moving Chromium or any other vm-service component into `bbc`. That is slice 3.
- Adopting Quadlets across the container surface. Slice 2 introduces Podman for one container; the broader Quadlet adoption stays in slice 4.
- Containerising the bbc-side SOCKS proxy "properly". A small systemd-managed unit attached to the bbc netns is sufficient; this is transitional infrastructure that is deleted in slice 7 alongside LocalMpv.
- Restoring vm-service Tier 3 in this slice. Tier 3 is documented as known-broken until slice 3.
- Pi hardware. That is slice 10 — but slice 10 inherits this Gluetun setup unchanged.
- Provisioning a NordVPN server, generating Nord credentials, or rotating keys. The operator supplies a NordVPN access token (or per-Gluetun-config WG private key) via env file.

## Decisions

### Decision: Gluetun in `bbc` netns, not on-device WireGuard or upstream-router VPN

A long-running Gluetun container terminates a single WireGuard session to NordVPN UK with kill-switch on. Its container netns is bind-mounted into `/var/run/netns/bbc`. From the host's perspective, `bbc` is a normal named netns; from the container model's perspective, future containers join via `--network=container:gluetun`. The provisioner pulls `ghcr.io/qdm12/gluetun:<tag>` first, falls back to `docker.io/qmcgaw/gluetun:<tag>` on failure, and retags whichever source succeeds to a local alias so the systemd unit is registry-agnostic.

**Why:**
- Gluetun is a mature, single-purpose container that handles auth, server selection, key rotation, and the in-container kill-switch firewall. Provider concerns become a few env vars instead of bespoke scripting.
- **Network-independent.** No household-router config required; the same setup works on any network with internet (home, mobile hotspot, friend's house). Slice 10 (Pi bringup) needs zero per-network configuration.
- **Provider portability.** Switching from NordVPN to Mullvad/Proton/IVPN/etc. later is an env-var change, not an architectural rewrite.
- **Single Nord session avoids per-key dedup.** Gluetun obtains its own credentials (independent device slot under the user's Nord account); the per-key dedup that broke architecture #1 doesn't apply because there's only one session.
- **Same shape on dev VM and Pi.** One provisioning script covers both targets.
- **Registry resilience.** GHCR has been more reliable for Gluetun pulls than Docker Hub, while Docker Hub remains a valid fallback if GHCR is unavailable.

**Alternatives considered:**
- *On-device WireGuard cloning the live NordLynx session.* Architecturally tested and rejected — Nord deduplicates per key.
- *macvlan + UCG-routed NordVPN VPN Client.* Architecturally tested and rejected — UCG cannot bridge WG-server peers to WG-client egress.
- *Mullvad / WireGuard-native provider on the device.* Works but adds a paid subscription on top of the existing Nord one; rejected for cost.
- *Self-hosted wg-easy on a UK VPS.* Works but adds a VPS subscription and operational burden; over-engineered for a personal project.
- *Docker Hub as the only image source.* Works when the registry is healthy, but Docker Hub has shown intermittent manifest-fetch failures and unauthenticated pull limits, so GHCR is preferred with Docker Hub retained as fallback.

### Decision: bind-mount Gluetun's container netns into `/var/run/netns/bbc`

Gluetun runs as a regular container with its own private netns. The host then `mkdir -p /var/run/netns; touch /var/run/netns/bbc; mount --bind /proc/<gluetun-pid>/ns/net /var/run/netns/bbc`, which makes the container's netns appear as a named netns to `ip netns` and to systemd's `NetworkNamespacePath=`.

**Why:**
- Lets verifier probes use the standard `ip netns exec bbc curl …` pattern — same probe shape that worked in earlier iterations.
- Lets future bare-metal services (slice 3 Chromium) attach via systemd's `NetworkNamespacePath=/var/run/netns/bbc` without needing to know it's container-backed.
- Lets future containers (slices 4, 6, 7) attach via `--network=container:gluetun` — the canonical container model.
- One namespace serves both worlds.

**Alternatives considered:**
- *Create an empty `/var/run/netns/bbc` first, have Gluetun join it.* Doable with `--network=ns:/var/run/netns/bbc` on Podman, but Gluetun's start-up order and image expectations don't always line up; the bind-mount approach is what most production Gluetun setups use.
- *Run Gluetun with no Linux netns at all and use Podman's networking only.* Would force every probe and every future service to go through the Podman network model; loses the `ip netns exec` ergonomics that the verifier and slice 3 systemd units depend on.

**Risk:** the bind-mount is lost on reboot if the Gluetun container restarts under a new PID. **Mitigation:** the bind-mount is set up by a systemd `ExecStartPost=` on the Gluetun unit that re-binds whenever the container starts. Alternatively, a separate `bbc-netns-bind.service` with `BindsTo=` and `After=` the Gluetun unit ensures the bind is always current.

### Decision: stop and disable root `nordlynxd`; bridge LocalMpv through bbc via root loopback relay (Option B)

Root nordlynxd is removed. A small SOCKS proxy runs inside `bbc` on `127.0.0.1:1080` and a root-netns `socat` relay listens on root `127.0.0.1:1080`, forwarding each connection into `bbc` with `ip netns exec bbc nc 127.0.0.1 1080`. The laptop swaps the old `ssh -D 1080 -N user@vm` operator step for `ssh -L 1080:localhost:1080 -N user@vm`; from LocalMpv's perspective the contract stays unchanged because `SOCKS_PROXY=socks5://localhost:1080` still points at a working SOCKS5 server.

**Why:**
- Two NordVPN sessions on one VM (root nordlynxd + Gluetun) means same-account, same-public-IP, simultaneous Nord connections. Likely deduped on Nord's side; even if not, fighting routes is bad form.
- The Option B shim is small (one bbc-side SOCKS unit, one root-side relay, and one laptop-side `ssh -L` wrapper). Both guest-side units are deleted in slice 7 when LocalMpv itself is retired.
- vm-service Tier 3 (Chromium) loses UK egress. Slice 1 made the daily driver pure Tier 2 — `radiobox play radio4` doesn't hit Tier 3 on the happy path. Tier 3 is fallback-only. The regression is real but bounded; slice 3 restores it by moving Chromium into bbc.

### Decision: bridge SSH local forwarding into `bbc` with a root-side relay, not Rust code changes

The diagnosis is simple: `ssh -L 1080:localhost:1080 user@vm` lands on loopback in the guest root namespace, not loopback inside `bbc`. Slice 2 resolves that structurally on the guest instead of in Rust. A `microsocks` service listens inside `bbc` on `127.0.0.1:1080`, and a root-netns `socat` relay listens on root `127.0.0.1:1080`, forwarding each inbound connection into `bbc` with `ip netns exec bbc nc 127.0.0.1 1080`.

**Why:**
- Keeps the existing laptop-side `SOCKS_PROXY=socks5://localhost:1080` contract intact. No Rust changes are needed in `local_mpv.rs`, config loading, or SOCKS plumbing.
- Keeps the relay private to root loopback on the guest. The SOCKS bridge is not LAN-reachable; SSH local forwarding remains the only remote access path.
- Fits the slice-2 goal of landing the cheapest possible daily-driver bridge while deferring the real end-state to later slices.

**Alternatives considered:**
- *Teach LocalMpv to shell out to `ssh -L` itself.* Works, but adds Rust code, tests, and temporary config surface for a bridge that slice 7 deletes.
- *Expose the bbc-side SOCKS port directly on the LAN.* Rejected: wrong trust boundary and unnecessary when root loopback plus SSH already solves it.
- *Use a container image for the bbc-side SOCKS service.* Viable, but Ubuntu 24.04 ships `microsocks`, so a small systemd unit is cheaper and avoids depending on an unverified third-party image name for this transitional bridge.

**Alternatives considered:**
- *Option A — keep root nordlynxd, accept two Nord sessions.* Avoids the LocalMpv shim and Tier 3 regression, but pretends the architectural cleanup happened when it hasn't. Root nordlynxd remains a transitional artifact that has to be torn down later anyway.
- *Option C — slice 2 absorbs slice 3 (containerise vm-service into Gluetun's netns now).* Cleanest end-state but ~3x the work; loses incremental risk management.

**Risk:** `ssh -L` introduces an extra hop with its own failure modes (key auth, port collisions, SSH config drift). **Mitigation:** the wrapper is small, easy to debug, and explicitly transitional — slice 7 deletes it. If `ssh -L` ergonomics prove painful in practice, fall back to a small TCP relay in root netns that forwards to the bbc-side proxy via a unix socket.

### Decision: install Podman in slice 2 (was slice 4), but only narrowly

Slice 2 needs Podman to host the Gluetun container. Slice 4 was the originally-planned home for Podman + Quadlet adoption across the whole image set. Slice 2 introduces Podman as a runtime dependency for one container (Gluetun) with a hand-written systemd unit; full Quadlet adoption stays in slice 4.

**Why:** Gluetun is the right answer for the foundation, and Gluetun ships as a container. Punting Podman to slice 4 would mean slice 2 is structurally unimplementable in the chosen architecture.

**Trade-off:** slice 2 grows by an apt install, an image pull, and a small systemd unit. Slice 4 still does the heavy lift of containerising vm-service and migrating to Quadlets.

## Risks / Trade-offs

- **[Risk]** NordVPN's API rate-limits or fails to authenticate Gluetun on first start. **Mitigation:** the operator supplies a NordVPN access token (long-lived, generated from the dashboard, per their official manual setup flow). Gluetun's NordVPN integration is well-trodden; failures surface in `podman logs gluetun` and the verifier reports the container as not-Connected.
- **[Risk]** Gluetun's image trust and registry availability. We're pulling a third-party image from a public registry. **Mitigation:** use the maintainer-published Gluetun image pinned to a specific version tag, preferring `ghcr.io/qdm12/gluetun` and falling back to `docker.io/qmcgaw/gluetun`; retag locally after pull so runtime no longer depends on the source registry.
- **[Risk]** Tier 3 regression breaks an in-progress test or development workflow that depends on browser-based on-demand resolution. **Mitigation:** documented in tasks (group 8) and in the slice-2 done-when criteria; slice 3 is the natural follow-up. Tier 1/2 paths (which cover live radio and most podcasts) are unaffected.
- **[Risk]** Bind-mount of Gluetun's netns becomes stale if the Gluetun container is restarted out-of-band (e.g. `podman restart gluetun` from a shell). **Mitigation:** the bind-mount is owned by a systemd unit with `BindsTo=container-gluetun.service` so any container restart triggers a re-bind. Verifier asserts the bind-mount points at the live container's netns (compare inode of `/var/run/netns/bbc` with `/proc/$(podman inspect -f '{{.State.Pid}}' gluetun)/ns/net`).
- **[Trade-off]** The `ssh -L` shim for LocalMpv is operational debt — known-deletable in slice 7, but adds one moving piece on the laptop side and one root-netns relay on the guest until then. Acceptable because the alternative is breaking the daily driver.
- **[Risk]** Podman's rootful vs rootless mode for Gluetun. Rootful is simpler for the bind-mount + privileged operations Gluetun needs (NET_ADMIN, etc.); rootless adds friction for both. **Decision:** run Gluetun rootful in slice 2 via a systemd `[Service] User=root` unit. Slice 4's Quadlet adoption can revisit if rootless becomes worth the trouble.
