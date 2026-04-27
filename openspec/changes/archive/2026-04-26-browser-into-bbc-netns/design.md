## Context

Slice 2 ([archived 2026-04-25-bbc-netns-gluetun](../archive/2026-04-25-bbc-netns-gluetun/)) introduced a `bbc` network namespace owned by a Gluetun container that terminates a NordVPN UK WireGuard session. Root nordlynxd was removed. As a deliberate consequence, Tier 3 — Playwright-driven Chromium launched by vm-service — lost UK egress and is currently broken. Tier 1/2 paths remain working via the slice-2 bbc-side SOCKS shim.

Today vm-service launches Chromium *as a child of the Fastify Node process* via `chromium.launch()` ([vm-service/src/browser.ts:41-55](../../../vm-service/src/browser.ts)). Both processes live in root netns. CDP is exposed on `127.0.0.1:9222` for development access. Slice 3 must:

1. Move Chromium into `bbc` so its egress is UK-routed via Gluetun.
2. Keep Fastify in root so the laptop orchestrator's LAN-reachable HTTP surface is unchanged.
3. Bridge CDP across the namespace boundary so Playwright in root can drive Chromium in bbc.

A spike against the Ubuntu 24.04 dev VM revealed that the host's available Chromium is Snap-confined and binds CDP to loopback inside `bbc` despite `--remote-debugging-address=0.0.0.0`, making Gluetun's port-map unreachable from root. Switching to a real `/usr/bin/chromium` from Debian was considered but would require migrating the dev VM off multipass (which is Ubuntu-only) onto lima or similar — substantial tooling work that slice 4 obsoletes anyway when it containerises Chromium. The cleaner move is to **pull just the Chromium-in-container piece of slice 4 forward into slice 3**, leaving Fastify-containerisation and Quadlet adoption as slice 4's remaining scope.

Real guest validation against the Debian Chromium container then showed that Chromium still served DevTools on loopback only even when launched with `--remote-debugging-address=0.0.0.0 --remote-allow-origins=*`: the browser advertised `ws://127.0.0.1:9222/...`, loopback worked inside `bbc`, bridge-IP access failed, and root access via the Gluetun port-map failed. The adopted fix is an **in-container relay**: Chromium keeps its CDP listener on `127.0.0.1:9223`, a sibling `socat` process exposes `0.0.0.0:9222` inside the same netns, and Gluetun's port-map remains the only cross-namespace bridge.

The constraint that shapes everything else is slice 4 ([TODO.md:111-126](../../../TODO.md#L111-L126)): vm-service itself becomes a Quadlet `--network=container:gluetun` container, and the *only* way for ports to leave Gluetun's netns at that point is via Gluetun's own port-map. Whatever we do in slice 3 should anticipate that future state, not divert from it.

## Goals / Non-Goals

**Goals:**
- Chromium runs inside `bbc` (Gluetun's netns) with no LAN route; its CDP endpoint is reachable from root via a single Gluetun port-map on `127.0.0.1:9222`.
- Chromium runs in a Podman container we build, so the runtime is fully under our control (binary version, launch flags, bind address) and independent of the host's chromium packaging.
- Fastify in root continues to serve all existing endpoints on the existing LAN port; no operator-visible API change.
- The Chromium container + Gluetun port-map together form the canonical "expose a port out of `bbc`" pattern that slice 4 inherits unchanged.
- Tier 3 end-to-end works again from the laptop (an on-demand programme resolution flow that was broken between slices 2 and 3 succeeds).
- `deploy/satellite/verify.sh` proves the namespace placement, the kill-switch invariant (Chromium has no LAN reachability), and CDP reachability from root.

**Non-Goals:**
- Containerising the Fastify side. That stays in slice 4.
- Migrating Gluetun + the new Chromium container into Quadlet `.container` units. Also slice 4. The slice-3 Chromium unit is a bare systemd `.service` running `podman run`, written in a forward-compatible shape so the slice-4 Quadlet translation is mechanical.
- Retrofitting the slice-2 SOCKS shim onto a port-map (see Decisions §4).
- Changing any vm-service HTTP endpoint shape, request body, or response body.
- Touching the orchestrator (it talks to Fastify; Fastify's contract is unchanged).
- Resolving the host-chromium runtime question. The container makes it moot.

## Decisions

### 1. CDP bridge: Gluetun port-map with an in-container relay

Add `-p 127.0.0.1:9222:9222` to the Gluetun container so CDP traffic crosses the namespace boundary via Podman's port-publish machinery — the same mechanism slice 4 will use to publish vm-service's HTTP port. Because Chromium itself remains loopback-only on the current runtime, the Chromium container also runs a tiny co-located relay that forwards `0.0.0.0:9222` to Chromium's loopback listener on `127.0.0.1:9223`.

**Why this relay shape:**
- The only cross-namespace traffic is still the Gluetun port-map. Slice 4 inherits the exact same host-to-`bbc` exposure mechanism.
- The workaround is contained inside the Chromium container rather than becoming a root-side daemon, namespace-entering helper, or shared-filesystem bridge.
- The real-guest spike showed Chromium's direct bind flags were insufficient on this runtime, including with `--remote-allow-origins=*`, so a root-free in-container relay is the smallest viable correction.

**Trade-off accepted:** changing the port-map requires restarting the Gluetun container, which cycles the VPN tunnel. The CDP port (9222) is static infrastructure; the cost is paid roughly once.

### 2. Chromium runs in a Podman container joined to Gluetun's netns

The container approach replaces the earlier "bare systemd unit running host chromium" sketch. The container:

- Is built from `debian:trixie-slim` + `apt install --no-install-recommends chromium xvfb socat ca-certificates`. We control the binary version via the base-image apt snapshot pin and the image tag.
- Joins Gluetun's netns via `--network=container:gluetun`. This is the canonical Podman pattern for sharing a netns with another container; slice 4's Quadlets will use the same flag.
- Inside that shared netns, Chromium binds CDP on `127.0.0.1:9223` and a co-located relay binds `0.0.0.0:9222`. This keeps the runtime-specific Chromium loopback behavior contained inside the container while preserving the Gluetun port-map architecture outside it.
- `--mount type=tmpfs,destination=/data` for `--user-data-dir`; wiped on every container start so there's no leaked profile state across cycles.
- Gluetun's env file explicitly includes `FIREWALL_INPUT_PORTS=9222` so the published CDP port is accepted by Gluetun's own firewall after the container restart.
- No host filesystem requirements beyond the image being loaded. Persistent BBC ID storage state stays in vm-service's working directory and is loaded into the browser context over CDP by Playwright.

A new systemd unit `radiobox-bbc-chromium.service` runs `podman run --rm --replace --name radiobox-bbc-chromium --network=container:gluetun ...`. Lifecycle binding:

- `BindsTo=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service` — when Gluetun cycles, Chromium cycles. The container join via `--network=container:gluetun` means the netns is automatically the right one as soon as Gluetun comes back, so we do *not* depend on the slice-2 `/var/run/netns/bbc` bind-mount being current. That bind-mount remains useful for `ip netns exec bbc ...` debugging probes but is no longer load-bearing for Chromium starting cleanly.
- `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10` — generous limits so a Gluetun cycle doesn't park the unit as `failed`.
- `ExecStartPre=-/usr/bin/podman rm -f radiobox-bbc-chromium` to clear orphan state from any prior unclean stop.

**Xvfb leakage no longer applies.** The container is its own filesystem; `xvfb-run`'s lock files in the container's `/tmp` get torn down with the container. The cleanup helper from the earlier sketch is no longer needed.

**Future-work note:** Chrome's `--headless=new` mode would eliminate Xvfb entirely. It is not adopted in this slice because the existing browser-control spec ([Supported Tier 3 browser runtime](../../../openspec/specs/browser-control/spec.md)) fixed a Chrome-family runtime fingerprint without `HeadlessChrome` in UA precisely to dodge BBC's bot detection. Switching to `--headless=new` is a separate slice that revisits the fingerprint requirements with empirical evidence against BBC Sounds.

### 3. vm-service switches from `chromium.launch()` to `chromium.connectOverCDP()`

[browser.ts:45-55](../../../vm-service/src/browser.ts#L45-L55) becomes `chromium.connectOverCDP('http://127.0.0.1:9222')`. The existing `assertBinaryReady()` logic ([browser.ts:27-39](../../../vm-service/src/browser.ts#L27-L39)) is removed entirely — the binary lives inside the container image we build, so Node has nothing to assert about it. Node-side keeps a connect-time probe that surfaces `browser.binary.path` / `browser.binary.version` from a CDP `Browser.getVersion` call so the existing `/status` contract ([browser-control spec, "Runtime binary metadata"](../../../openspec/specs/browser-control/spec.md)) is preserved; `binary.path` reports the in-container path (still `/usr/bin/chromium` because that's where Debian's chromium package installs).

Crash/restart model:
- Chromium container crash → its systemd unit restarts (the `podman run --rm` invocation re-creates it); Node observes a CDP `disconnected` event and exits, matching today's behaviour ([browser.ts:63-71](../../../vm-service/src/browser.ts#L63-L71)). Systemd restarts the Node unit, which re-runs `connectOverCDP` and either succeeds (Chromium back up) or retries with back-off.
- Node crash → Chromium container keeps running. New Node instance reconnects to the live CDP endpoint.
- Gluetun crash → `BindsTo` cycles the Chromium container with it; Node observes disconnect and the chain above plays out.

This is the same lifecycle decoupling slice 4's Quadlet model will have, so the failure modes carry forward without change.

**Defensive configuration against the cascading-crash trap.** Routine VPN events (Gluetun key-rotation or server cycle) become Node-side restarts under this model. systemd's defaults (`StartLimitIntervalSec=10s`, `StartLimitBurst=5`) will permanently flag the unit as `failed` if Node restarts faster than Chromium boots back up. Two-layer mitigation:

- *Application-layer first:* Node's `connectOverCDP` call is wrapped in an internal retry loop (~30s budget, exponential back-off) before it gives up and exits. One Node process tolerates a slow Chromium boot (container start + Chromium warmup) without involving systemd.
- *systemd second:* the Node unit sets `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`. With the application-layer retry absorbing normal Chromium-boot latency, this gives the unit ~10 genuine crashes per 5-minute window before it's parked.

### 4. The slice-2 SOCKS shim is *not* retrofitted to a port-map

Architectural consistency would prefer it. Slice 7 ([TODO.md:171-182](../../../TODO.md#L171-L182)) deletes the entire SOCKS shim — microsocks-in-bbc, the socat relay, the laptop `ssh -L`, and `LocalMpv` itself — when mpv moves into bbc. Retrofitting a working, validated, daily-driver-path bridge to a slightly-cleaner shape that gets deleted four slices later is replacing dying code with slightly-different dying code.

The slice-2 SOCKS bridge stays as it is. This design accepts a finite-window architectural inconsistency (one bridge via port-map, one via socat relay) on the grounds that slice 7 enforces the principle by removal, not replacement.

### 5. Edits to the slice-2 Gluetun unit are additive only

The Gluetun `ExecStart=` in [provision-guest.sh:246-255](../../../deploy/satellite/provision-guest.sh#L246-L255) gains a single `-p 127.0.0.1:9222:9222` flag. No other change. The slice-2 idempotency test ([deploy/satellite/tests/idempotency.sh](../../../deploy/satellite/tests/idempotency.sh)) must continue to pass; the second run on a slice-3-provisioned host should report the unit as unchanged.

### 6. Pull Chromium-in-container forward from slice 4; redraw the slice-4 boundary

The original slice-3 / slice-4 split planned host-chromium for slice 3 and full containerisation for slice 4. The spike showed host-chromium has runtime portability issues (Snap-vs-Debian; bind-address hardening) that don't carry forward — they're paid in slice 3 and discarded in slice 4. Pulling just the Chromium container forward avoids that throwaway work *and* establishes the build/push/run pipeline that slice 4 needs anyway.

**Slice-4 scope after this redraw:**
- Containerise Fastify (Node + Playwright dependencies in an image; storage-state file mount; LAN HTTP exposure pattern).
- Migrate the slice-3 bare `.service` units (Gluetun and Chromium) to Quadlet `.container` files; this is a syntax transform, not a rewrite, because slice 3 is written as a thin systemd wrapper around a single `podman run` invocation.
- Retire the slice-2 systemd unit shape entirely.

Slice 4 retains its identity as the Quadlet-everywhere change; it loses the "containerise Chromium for the first time" piece because that lands here.

**Why this isn't a slice-3+4 collapse:** Fastify-in-container has different unknowns (dev iteration loop becomes container-build instead of `npm run`; storage-state mounts; LAN HTTP exposure shape), and Quadlets are a cross-cutting refactor. Keeping the Tier-3-restoration change small and the Quadlet refactor separate keeps blast radius down on each.

## Risks / Trade-offs

- **[Risk] CDP-over-port-map sensitivity to Playwright's timeouts.** Long-lived WebSocket through Podman's userland proxy is the supported path but this is the project's first use of it for control-plane traffic. The earlier host-chromium spike never reached the point of testing this end-to-end because Chromium's own bind was wrong.
  → **Mitigation:** §1 of tasks.md is a container-based spike that exercises exactly this: build the image, run it via Gluetun port-map, drive it from a Playwright script in root for many iterations. If buffering/disconnect/timeout symptoms appear, the documented fallback is a `socat`-bridged unix socket for slice 3 only.

- **[Risk] Image distribution becomes load-bearing in slice 3.** Slice 4 originally owned the `podman save | ssh ... podman load` pattern. Pulling it forward means slice 3 carries it for one image now and slice 4 inherits it for the second.
  → **Mitigation:** the build/push pipeline is small and well-understood (Podman's save/load is a stable supported feature). Document it in `deploy/satellite/README.md` as part of the slice-3 deliverable. The complexity is in *establishing* the pattern, not in scaling it.

- **[Risk] Slice-2 unit edit destabilises a working daily driver.** Adding `-p` to the Gluetun ExecStart= triggers a container recreate on the next provisioning run. If Gluetun fails to come back, the SOCKS bridge (and `radiobox play radio4`) goes with it.
  → **Mitigation:** the change is one additive flag. The existing verify.sh probes A/B/C/D/E catch a broken Gluetun before any work depends on Chromium being up.

- **[Risk] Slice-2 bind-mount race surfaces under heavier restart traffic.** The slice-3 spike confirmed `radiobox-bbc-netns.service` can race a Gluetun replacement and remain failed even after the container comes back. Chromium-in-container does not depend on this bind-mount (it joins the netns via Podman, not via `NetworkNamespacePath=`), so the slice-3 happy path is unaffected. But verify.sh's `ip netns exec bbc ...` probes do depend on it.
  → **Mitigation:** small hardening in tasks.md to make the bind helper poll for a live replacement container PID before declaring success. Lower priority than slice-2 considered it; bounded scope.

- **[Risk] Relay exposes CDP on `0.0.0.0:9222` inside bbc.** A theoretical other process in bbc could reach it.
  → **Mitigation:** bbc has only Gluetun and the Chromium container as tenants in slice 3. Re-evaluate if/when slice 6 collapses the resolver into bbc.

- **[Trade-off] No Tier 3 path during the rollout window.** Tier 3 stays broken between slice-2 land and slice-3 land. Already accepted by slice 2's design.

## Migration Plan

1. **Spike** — build the Chromium container image; bring up Gluetun with `-p 127.0.0.1:9223:9222` (9223 to avoid colliding with the live root chromium); run the Chromium container against it; drive it from a Playwright script in root. Real-guest validation decides whether direct Chromium binding is enough or whether the container needs the co-located relay.
2. **Provisioner** — `provision-guest.sh` gains the permanent Gluetun `-p 127.0.0.1:9222:9222` flag, the new `radiobox-bbc-chromium.service` unit, and a small bind-mount-helper hardening for verify.sh's benefit. Idempotency preserved.
3. **Image build/push pipeline** — `deploy/satellite/build-and-push-chromium.sh` (or equivalent) builds the image on the laptop, saves it, ssh-loads it on the VM. Tag captures date for traceability.
4. **vm-service** — `browser.ts` switches to `connectOverCDP`. `assertBinaryReady` removed. Codec probe relocated to post-connect. `/status` continues to report `browser.binary.{path,version}`. Cutover is atomic: stop vm-service, publish `9222` on Gluetun, start the Chromium container, then start vm-service in CDP mode.
5. **verify.sh** — new probes: Chromium container is running with `--network=container:gluetun`; CDP reachable on `127.0.0.1:9222` from root; CDP NOT reachable from LAN; Chromium has no LAN route; Gluetun cycle returns CDP to reachable.
6. **Live validation** — laptop runs `setup.sh` against the dev VM; runs verify.sh; runs `radiobox play radio4` (Tier 1/2 unchanged, daily driver invariant); runs the Tier 3 regression that was documented as broken-until-slice-3 in slice 2's PR.

**Rollback:** revert the provisioner change and re-run `setup.sh`. Chromium unit + image are removed; Gluetun loses the port-map flag on the next run; vm-service revert restores `chromium.launch()`. The slice-2 SOCKS shim is untouched throughout, so the daily driver stays up for the rollback path.

## Open Questions

- *None blocking.* Resolved during proposal/design discussion: bridge mechanism (port-map), slice-2 retrofit (no), Chromium runtime control (container we build), Xvfb placement (inside container), slice-4 boundary (Fastify + Quadlets only).
