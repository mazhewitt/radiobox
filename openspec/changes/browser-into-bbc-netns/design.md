## Context

Slice 2 ([archived 2026-04-25-bbc-netns-gluetun](../archive/2026-04-25-bbc-netns-gluetun/)) introduced a `bbc` network namespace owned by a Gluetun container that terminates a NordVPN UK WireGuard session. Root nordlynxd was removed. As a deliberate consequence, Tier 3 — Playwright-driven Chromium launched by vm-service — lost UK egress and is currently broken. Tier 1/2 paths remain working via the slice-2 bbc-side SOCKS shim.

Today vm-service launches Chromium *as a child of the Fastify Node process* via `chromium.launch()` ([vm-service/src/browser.ts:41-55](../../../vm-service/src/browser.ts)). Both processes live in root netns. CDP is exposed on `127.0.0.1:9222` for development access. Slice 3 must:

1. Move Chromium into `bbc` so its egress is UK-routed via Gluetun.
2. Keep Fastify in root so the laptop orchestrator's LAN-reachable HTTP surface is unchanged.
3. Bridge CDP across the namespace boundary so Playwright in root can drive Chromium in bbc.

The latest spike also exposed an environment prerequisite on the current Ubuntu 24.04 dev VM: it does **not** provide a real `/usr/bin/chromium` package. `apt-cache policy chromium` returns no candidate, while `chromium-browser` resolves to the `1snap1` transitional package and `/snap/bin/chromium`. That means the dev VM cannot currently satisfy the design's explicit `/usr/bin/chromium` runtime requirement without an additional packaging step outside the default Ubuntu repo path.

The constraint that shapes everything else is slice 4 ([TODO.md:111-126](../../../TODO.md#L111-L126)): vm-service itself becomes a Quadlet `--network=container:gluetun` container, and the *only* way for ports to leave Gluetun's netns at that point is via Gluetun's own port-map. Whatever we do in slice 3 should anticipate that future state, not divert from it.

## Goals / Non-Goals

**Goals:**
- Establish a real `/usr/bin/chromium` runtime on the dev VM (or fail clearly before slice-3 rollout) so the permanent runtime requirement is actually satisfiable on the target host.
- Chromium runs inside `bbc` with no LAN route; its CDP endpoint is reachable from root via a single Gluetun port-map on `127.0.0.1:9222`.
- Fastify in root continues to serve all existing endpoints on the existing LAN port; no operator-visible API change.
- The Chromium-side systemd unit and the Gluetun port-map together form the canonical "expose a port out of `bbc`" pattern that slice 4 inherits unchanged.
- Tier 3 end-to-end works again from the laptop (an on-demand programme resolution flow that was broken between slices 2 and 3 succeeds).
- `deploy/satellite/verify.sh` proves the namespace placement (`ip netns identify $(pgrep chromium) == bbc`), the kill-switch invariant (Chromium has no LAN reachability), and CDP reachability from root.

**Non-Goals:**
- Containerising the Fastify side. That is slice 4.
- Migrating Gluetun + Chromium into Quadlet `.container` units. Also slice 4.
- Retrofitting the slice-2 SOCKS shim onto a port-map (see Decisions §4).
- Changing any vm-service HTTP endpoint shape, request body, or response body.
- Touching the orchestrator (it talks to Fastify; Fastify's contract is unchanged).

## Decisions

### 1. CDP bridge: Gluetun port-map, not socat

Add `-p 127.0.0.1:9222:9222` to the Gluetun container so CDP traffic crosses the namespace boundary via Podman's port-publish machinery — the same mechanism slice 4 will use to publish vm-service's HTTP port.

**Why over socat-relay:**
- One mechanism, used twice. Slice 4 needs the port-map pattern regardless; proving it now means slice 4 inherits a tested foundation rather than re-inventing it.
- No extra supervised daemon, no additional log surface, no relay-side timeouts to tune. Podman's userland proxy is purpose-built for long-lived TCP/WebSocket forwarding.
- CDP is a long-lived WebSocket carrying a chatty, latency-sensitive control protocol. Adding a userland socat hop introduces buffering and frame-boundary failure modes that are notoriously hard to diagnose against Playwright's already-brittle timeouts.

**Trade-off accepted:** changing the port-map requires restarting the Gluetun container, which cycles the VPN tunnel. The CDP port (9222) is static infrastructure; the cost is paid roughly once.

### 2. Chromium runs as a separate systemd unit, not a Node child

Today `chromium.launch()` makes Chromium a child of Node. Node lives in root; for slice 3, Chromium must live in `bbc`. The two cannot share a process tree across that namespace boundary cleanly without `nsenter`, `CAP_SYS_ADMIN`, and significant fragility.

Introduce a new unit `radiobox-bbc-chromium.service`:

- `NetworkNamespacePath=/var/run/netns/bbc` — kernel-level placement into the Gluetun-owned netns.
- `BindsTo=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service` — when Gluetun cycles, Chromium cycles. Same pattern as the existing `radiobox-bbc-netns.service` ([provision-guest.sh:273-289](../../../deploy/satellite/provision-guest.sh#L273-L289)).
- `ExecStart=` runs Chromium directly with `--remote-debugging-port=9222 --remote-debugging-address=0.0.0.0` plus the existing args from [browser.ts:48-54](../../../vm-service/src/browser.ts#L48-L54).
- Chromium's `--user-data-dir` lives under `RuntimeDirectory=radiobox-bbc-chromium` (tmpfs, wiped on restart). Persistent BBC ID storage state stays in vm-service's working directory and is loaded into the browser context over CDP by Playwright (no shared filesystem requirement beyond what already exists on the same VM).
- Xvfb supervision: today the existing vm-service unit launches `xvfb-run` as a wrapper around Node, so Xvfb is owned by the Node-side unit. Move Xvfb under the new Chromium unit via `xvfb-run -a /usr/bin/chromium ...` in `ExecStart=`. Node-side no longer needs Xvfb because it no longer spawns a browser process.
  - **Defensive cleanup:** `BindsTo=radiobox-gluetun.service` will SIGTERM-cascade Chromium whenever Gluetun cycles. `xvfb-run` frequently leaks `/tmp/.X11-unix/X<n>` and `/tmp/.X<n>-lock` on abrupt termination, exhausting display slots over enough VPN rotations. Add `ExecStopPost=/usr/local/lib/radiobox-bbc-netns/xvfb-cleanup.sh` that sweeps stale lock + socket files for displays whose owning PID is no longer alive. Run with `KillSignal=SIGTERM`, `TimeoutStopSec=10s` so cleanup has a window to execute even on a forced cycle.
  - **Future-work note:** Chrome's `--headless=new` mode would eliminate Xvfb and the leakage class entirely. It is *not* adopted in this slice because the existing browser-control spec ([Supported Tier 3 browser runtime](../../../openspec/specs/browser-control/spec.md)) fixed a Chrome-family runtime fingerprint without `HeadlessChrome` in UA and `navigator.webdriver === false` precisely to dodge BBC's bot detection. Switching to `--headless=new` reopens that runtime decision; it is a separate slice that revisits the fingerprint requirements with empirical evidence against BBC Sounds.

### 2a. Runtime prerequisite: the host must provide a real `/usr/bin/chromium`

The permanent slice-3 design remains pinned to `/usr/bin/chromium`; Snap Chromium is not accepted as an alternative runtime. The dev VM spike showed Ubuntu 24.04 only exposes the Snap-backed `chromium-browser` transitional package by default, so slice 3 must treat installation of a real `/usr/bin/chromium` binary as an explicit prerequisite rather than an assumed ambient property of the host.

**Implication:** if the host cannot provide `/usr/bin/chromium`, the slice must fail before the permanent cutover. That is a runtime-availability problem, not a CDP bridge decision.

### 3. vm-service switches from `chromium.launch()` to `chromium.connectOverCDP()`

[browser.ts:45-55](../../../vm-service/src/browser.ts#L45-L55) becomes `chromium.connectOverCDP('http://127.0.0.1:9222')`. The existing `assertBinaryReady()` logic ([browser.ts:27-39](../../../vm-service/src/browser.ts#L27-L39)) moves to the Chromium-side systemd unit (a `ExecStartPre=` that probes the binary and `--version`); Node-side keeps a connect-time probe that surfaces `browser.binary.path` / `browser.binary.version` from a CDP `Browser.getVersion` call so the existing `/status` contract ([browser-control spec, "Runtime binary metadata"](../../../openspec/specs/browser-control/spec.md)) is preserved.

Crash/restart model:
- Chromium crash → its systemd unit restarts (with `Restart=on-failure`); Node observes a CDP `disconnected` event and exits, matching today's behaviour ([browser.ts:63-71](../../../vm-service/src/browser.ts#L63-L71)). Systemd restarts the Node unit, which re-runs `connectOverCDP` and either succeeds (Chromium back up) or fails fast with back-off (Chromium still down).
- Node crash → Chromium keeps running. New Node instance reconnects to the live CDP endpoint.
- Gluetun crash → `BindsTo` cycles Chromium with it; Node observes disconnect and the chain above plays out.

This is the same lifecycle decoupling slice 4's container model will have, so the failure modes carry forward.

**Cutover sequencing constraint.** The permanent slice-3 rollout must not try to coexist with the slice-2 root-netns Chromium on port `9222`. Publishing `127.0.0.1:9222:9222` out of Gluetun and leaving vm-service configured to launch a root-netns Chromium creates an avoidable port collision and a misleading failure mode. The provisioner therefore needs to perform the cutover as one transaction: stop vm-service, reconfigure Gluetun to publish `9222`, bring up Chromium-in-`bbc`, and only then start vm-service in `connectOverCDP()` mode. The spike is allowed to use `9223` specifically so this cutover constraint can be tested separately from the CDP-over-port-map question.

**Defensive configuration against the cascading-crash trap.** Routine VPN events (Gluetun key-rotation or server cycle) become Node-side restarts under this model. systemd's defaults (`StartLimitIntervalSec=10s`, `StartLimitBurst=5`) will permanently flag the unit as `failed` if Node restarts faster than Chromium boots back up — turning a 10-second VPN blip into a manually-revivable outage. Two-layer mitigation:

- *Application-layer first:* Node's `connectOverCDP` call is wrapped in an internal retry loop (~30s budget, exponential back-off) before it gives up and exits. One Node process tolerates a slow Chromium boot without involving systemd. Slow boot is the common case; process death is the exception.
- *systemd second:* the Node unit sets `Restart=on-failure`, `RestartSec=5s`, `StartLimitIntervalSec=300s`, `StartLimitBurst=10`. With the application-layer retry absorbing normal Chromium-boot latency, this gives the unit ~10 genuine crashes per 5-minute window before it's parked — well above any plausible legitimate cycle rate but still tight enough that a real loop (e.g. config-broken Chromium) is caught.

### 4. The slice-2 SOCKS shim is *not* retrofitted to a port-map

Architectural consistency would prefer it. Slice 7 ([TODO.md:171-182](../../../TODO.md#L171-L182)) deletes the entire SOCKS shim — microsocks-in-bbc, the socat relay, the laptop `ssh -L`, and `LocalMpv` itself — when mpv moves into bbc. Retrofitting a working, validated, daily-driver-path bridge to a slightly-cleaner shape that gets deleted four slices later is replacing dying code with slightly-different dying code.

The slice-2 SOCKS bridge stays as it is. This design accepts a finite-window architectural inconsistency (one bridge via port-map, one via socat relay) on the grounds that slice 7 enforces the principle by removal, not replacement. Revisit only if slice 7 slips materially past its current position in the roadmap.

### 5. Edits to the slice-2 Gluetun unit are additive only

The Gluetun `ExecStart=` in [provision-guest.sh:246-255](../../../deploy/satellite/provision-guest.sh#L246-L255) gains a single `-p 127.0.0.1:9222:9222` flag. No other change. The slice-2 idempotency test ([deploy/satellite/tests/idempotency.sh](../../../deploy/satellite/tests/idempotency.sh)) must continue to pass; the second run on a slice-3-provisioned host should report the unit as unchanged.

## Risks / Trade-offs

- **[Risk] CDP-over-port-map sensitivity to Playwright's timeouts.** Long-lived WebSocket through Podman's userland proxy is the supported path but this is the project's first use of it for control-plane traffic.
  → **Mitigation:** the first task in tasks.md is a CDP-port-map spike: bring up Gluetun with the port-map, run Chromium-in-bbc by hand, run a small Playwright script from root that opens a CDP connection, navigates, and snapshots a page repeatedly. Surface buffering, disconnect, or latency issues *before* sinking time into the systemd-unit work. If the spike fails, fall back to socat (Option B from the discussion) for slice 3 only and revisit when slice 4 forces the issue.

- **[Risk] Xvfb relocation breaks the existing display fingerprint Chromium expects.** Today Xvfb is wrapped around Node by `xvfb-run`. Moving it under the Chromium unit changes the DISPLAY allocation timing and may surface in tests.
  → **Mitigation:** keep the same `xvfb-run` invocation, just relocated. Verify with the existing browser-runtime probes (UA string, `navigator.webdriver`, `canPlayType`) that the runtime fingerprint is unchanged.

- **[Risk] Xvfb lock-file leakage on cascade restart.** `BindsTo=radiobox-gluetun.service` causes a SIGTERM cascade on every Gluetun cycle; `xvfb-run` is known to leave `/tmp/.X11-unix/X<n>` and `/tmp/.X<n>-lock` behind on abrupt termination, eventually exhausting display slots and producing opaque "cannot open display" failures.
  → **Mitigation:** dedicated `ExecStopPost=` cleanup script that removes lock+socket pairs whose owning PID is dead, with `TimeoutStopSec=10s` so the cleanup runs before the cascade SIGKILLs everything. Verify-script gains a probe asserting `/tmp/.X11-unix/` contains at most one live entry after a forced Gluetun restart.

- **[Risk] Slice-2 unit edit destabilises a working daily driver.** Adding `-p` to the Gluetun ExecStart= triggers a container recreate on the next provisioning run. If anything goes wrong, the SOCKS bridge (and thus laptop `radiobox play radio4`) goes with it.
  → **Mitigation:** the change is one additive flag. The idempotency check catches drift. Operator runs `setup.sh` once during the slice-3 rollout; if Gluetun fails to come back, the existing verify.sh probes A/B/C/D/E flag it before any work depends on Chromium being up.

- **[Risk] Slice-2 bind-mount and restart-readiness are too fragile under restart churn.** The current `radiobox-bbc-netns.service` can race a Gluetun replacement and remain failed even if the container comes back seconds later; Gluetun can also spend part of its restart window flapping on DNS-based startup checks before reaching a stable public-IP-confirmed state. Slice 3 is the first tenant that depends on these restart paths being deterministic rather than merely eventually recoverable.
  → **Mitigation:** add explicit hardening tasks before the permanent cutover: make the bind helper poll for a live replacement container PID and verify the re-bound inode before declaring success, and make the Gluetun restart validation tolerant of warm-up while still requiring the existing public-IP-through-tunnel marker before the stack is treated as healthy.

- **[Risk] The target Ubuntu 24.04 VM does not natively satisfy the `/usr/bin/chromium` runtime requirement.** The default repo path yields only the Snap transitional package, so the design's deterministic-runtime requirement is currently unsatisfied on the actual dev box.
  → **Mitigation:** add explicit prerequisite tasks to prove a real `/usr/bin/chromium` binary is present before continuing the permanent slice-3 rollout, and add verification that fails loudly if the host only exposes Snap Chromium.

- **[Risk] CDP exposed on `0.0.0.0:9222` inside bbc.** A theoretical other process in bbc could reach it.
  → **Mitigation:** bbc has no other tenants in slice 3 (Gluetun + Chromium only). Re-evaluate if/when slice 6 collapses the resolver into bbc.

- **[Trade-off] No Tier 3 path during the rollout window.** Tier 3 stays broken between slice-2 land and slice-3 land. Already accepted by slice 2's design.

## Migration Plan

1. **Runtime prerequisite** — establish a real `/usr/bin/chromium` binary on the target VM, or fail the slice before any permanent cutover work.
2. **Spike** — manual CDP-port-map test on root-loopback `9223` to factor out the existing `9222` collision. Pass/fail decides whether to proceed with port-map or escalate to fallback.
3. **Hardening** — make the `bbc` bind-mount and Gluetun restart-readiness deterministic enough that a Gluetun restart reliably returns the stack to a verified slice-2 state without manual helper restarts.
4. **Provisioner** — `provision-guest.sh` gains the permanent Gluetun `-p 127.0.0.1:9222:9222` flag, the new `radiobox-bbc-chromium.service` unit, and the restart hardening above. Idempotency preserved.
5. **vm-service** — `browser.ts` switches to `connectOverCDP`. `assertBinaryReady` and codec probe migrate to the Chromium-side unit's `ExecStartPre=` plus a Node-side CDP version probe. `/status` continues to report `browser.binary.{path,version}`. The cutover is atomic: stop vm-service, publish `9222`, start Chromium-in-`bbc`, then start vm-service in CDP mode.
6. **verify.sh** — new probes: Chromium PID is in `bbc` (`ip netns identify`), CDP reachable on `127.0.0.1:9222` from root, Chromium has no LAN route, and the runtime path is `/usr/bin/chromium` rather than the Snap shim. Existing probes A/B/C/D/E still pass.
7. **Live validation** — laptop runs `setup.sh` against the dev VM; runs verify.sh; runs `radiobox play radio4` (Tier 1/2 unchanged, daily driver invariant); runs the Tier 3 regression that was documented as broken-until-slice-3 in slice 2's PR.

**Rollback:** revert the provisioner change and re-run `setup.sh`. Chromium unit is removed; Gluetun loses the port-map flag on the next run; vm-service revert restores `chromium.launch()`. The slice-2 SOCKS shim is untouched throughout, so the daily driver stays up for the rollback path.

## Open Questions

- *None blocking.* Resolved during proposal/design discussion: bridge mechanism (port-map), slice-2 retrofit (no), Chromium lifecycle (separate unit), Xvfb placement (with Chromium).
