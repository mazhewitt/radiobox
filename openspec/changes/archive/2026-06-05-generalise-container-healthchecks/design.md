## Context

The Pi is a fixed, unattended kitchen install. Today eight of nine Quadlet units have **no** `HealthCmd`/`HealthOnFailure`; only `radiobox-wakeword` (from `2026-06-03-wakeword-self-healing-audio-loop`) self-heals. A container that wedges while still `active (running)` is never recycled — the only signal systemd has is process exit, which a hot-loop or logically-dead-but-alive process defeats.

Three layers exist but none closes the loop:
- `device-health` → `health-check.sh`: operator-pull, side-effect-free. Tells a human; doesn't act.
- `vm-service-health` → resolver `/health`: consumed by the orchestrator to gate Tier 2/3 routing. Not a recovery mechanism.
- `container-self-healing` (this change): podman-native healthcheck → kill → systemd `Restart=`. The missing closed loop.

The wakeword template is the reference implementation; this change replicates its `Health*` stanza onto the three remaining first-party HTTP services. All three already expose `/health`, and all five first-party templates already carry the `Restart=`/`StartLimit*` guards — so the per-service diff is one stanza, no `[Service]` edits, no code.

## Goals / Non-Goals

**Goals:**
- orchestrator, resolver, piper each carry a liveness healthcheck that flips the container unhealthy and lets systemd restart it within ~2 probe intervals.
- The pattern is uniform — same stanza, same knobs, only the port differs — so future services copy one block.
- No false restarts: a degraded-but-alive service (resolver on VPN/browser blip) must **not** restart-loop.

**Non-Goals:**
- audio-tee healthcheck (deprecated; replaced by `direct-48k`).
- librespot drift recovery (upstream image, orchestrator-reactive mechanism — separate change).
- gluetun (own internal healthcheck) and bbc-chromium (lifecycle owned by resolver).
- Any change to the `/health` payloads or the `device-health` / `vm-service-health` specs.
- New startup-probe machinery (`HealthStartup*`) — the three HTTP servers bind atomically, so `HealthStartPeriod=30s` suffices.

## Decisions

### D1 — Resolver probes `/health`, never `/status` (central correctness decision)
Resolver `/health` returns `getServiceHealth()` with no status override → **always HTTP 200 while the server is alive** ([resolver/src/index.ts:233](../../../resolver/src/index.ts#L233)); degraded VPN/browser state lives in the payload, by design, so the orchestrator can route on it. `/status`, by contrast, returns **503 when the browser is unavailable** ([resolver/src/index.ts:245](../../../resolver/src/index.ts#L245)).

A healthcheck must key off **liveness, not degraded-state**, or a VPN blip (cf. the 2h Nord DNS drop in `gluetun-tunnel-flapping`) would restart-loop the resolver and tear down a perfectly-running server. Therefore the resolver `HealthCmd` targets `/health`. **Alternative rejected:** probing `/status` or parsing the `/health` payload for `degraded` — both conflate "degraded" with "dead" and reintroduce the restart-loop this decision exists to prevent.

### D2 — In-command `curl --connect-timeout/--max-time` is load-bearing, not cosmetic
The stanza uses `curl -fsS --connect-timeout 3 --max-time 10`. The timeout must live **in the command**, not only in a declarative `HealthTimeout=`:
- The fault we recover from can hang the health handler itself (a wedged subsystem blocking the request). Without an in-command timeout, `curl` blocks forever, `podman healthcheck run` never completes, the timer never re-fires, and the unit stays "healthy" forever — verified on UTM 2026-06-03 for wakeword.
- An in-command timeout fast-fails regardless of podman version (older podman `HealthTimeout` enforcement is unreliable).

`--max-time 10` < `HealthInterval 15s` so each probe resolves within its window. **Alternative rejected:** relying on `HealthTimeout=` alone — version-fragile and does not guarantee the hung-probe carve-out.

### D3 — Keep `Restart=on-failure` (not `=always`)
All five first-party templates already use `Restart=on-failure` + `StartLimitIntervalSec=300s` + `StartLimitBurst=10`. We do **not** change `[Service]`. `on-failure` preserves the "settle to `failed` after the burst" behaviour: a genuinely-unrecoverable service stops thrashing and becomes observable to `device-health`/`health-check.sh`, rather than restarting forever. **Alternative rejected:** `Restart=always` (as in generic podman examples) — it would restart on a clean exit too and muddy the failed-state signal device-health depends on.

### D4 — `HealthOnFailure=kill` (Podman → systemd handoff)
`kill` makes Podman terminate the container on sustained-unhealthy; the primary PID dies, systemd registers a service failure, and the existing `Restart=on-failure` brings it back — a clean, native systemd restart cycle. **Alternative rejected:** `HealthOnFailure=restart` (Podman restarts internally, can drift from systemd's state tracking) and the default `none` (logs unhealthy, takes no action — no self-healing).

### D5 — One new capability, not three packaging-spec deltas
The requirement is identical across the three services, so it is expressed once as a new `container-self-healing` capability rather than duplicated into `orchestrator-packaging` / `resolver-packaging` / `tts-packaging`. This matches the epic's framing ("establish the pattern") and OpenSpec's "specs describe capabilities, not components."

## Risks / Trade-offs

- **[Risk] Probe target hangs and masks unhealthiness** → D2's in-command `--max-time` guarantees the probe resolves; covered by the wakeword precedent.
- **[Risk] Restart storm on a genuinely-broken service** → already mitigated stack-wide by `StartLimitIntervalSec`/`StartLimitBurst` (no change needed); the service settles `failed` and surfaces to device-health.
- **[Risk] Resolver false-positive restart on VPN/browser blip** → D1 (probe `/health`, never `/status`); add an explicit regression check (resolver in VPN-degraded state must stay running).
- **[Trade-off] `podman healthcheck` adds a `curl` exec every 15s per service** → negligible CPU; matches the cadence wakeword already runs in production.
- **[Risk] On-Pi podman doesn't honour `HealthOnFailure=kill`** → **resolved**: the wakeword unit proves it works on the deployed podman (recovered a real freeze 2026-06-03). No sidecar timer needed.

## Migration Plan

- Edit three `.container.j2` templates; deploy via the normal Quadlet path (`make deploy-utm` for dev, `make update-pi` for prod). Quadlet regenerates the units; `systemctl daemon-reload` + restart is handled by the existing deploy roles.
- **Validation**: on UTM, `podman healthcheck run radiobox-<svc>` returns success on each healthy container; induce unresponsiveness (e.g. `SIGSTOP` the server PID) and confirm the unit flips unhealthy and restarts within ~2 intervals; confirm resolver in a VPN-degraded state does **not** restart.
- **Gate**: `make test-from-scratch-deployment` (touches Quadlet templates).
- **Rollback**: removing the `Health*` stanza reverts to today's behaviour (no healthcheck); purely additive, no data or API migration.

## Open Questions

None blocking. The on-Pi `HealthOnFailure=kill` viability — the one question raised in the scratch issue — is answered by the shipped wakeword unit.
