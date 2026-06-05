# Quadlet healthcheck + auto-restart for every long-running container

Status: implemented + validated (2026-06-05) → `openspec/changes/generalise-container-healthchecks` (awaiting archive)

> **Implemented + validated 2026-06-05.** All three units carry the `Health*`
> stanza; UTM shows all `healthy`, an induced freeze → kill → systemd restart in
> ~2 probe intervals, and the resolver-degraded regression guard holds
> (`/health` 200, not restarted). From-scratch gate green. Critic caught two
> blockers fixed in-flight: `curl` was absent from the orchestrator
> (debian-slim) and resolver (node-slim) images — the in-container probe execs
> it — and the orchestrator `/health` probed its deps serially (could exceed
> `--max-time` and false-kill); now concurrent (`tokio::join!`). The piper image
> had a divergent baked `HEALTHCHECK`; removed in favour of the canonical Quadlet
> stanza. **Spin-off:** the from-scratch gate exposed an unrelated pre-existing
> orchestrator boot crash (control_lights fatal on missing Hue app_key); fixed to
> degrade — see [[librespot-connect-session-drift]]'s sibling note and the epic.
Reported: 2026-06-01
Reporter: mazda (via reliability theme triage)

> **Promoted 2026-06-04 (explore session).** Scoped to the three first-party
> HTTP services only — orchestrator (:8080), resolver (:3000), piper (:8091) —
> copying the shipped wakeword `Health*` stanza, port-swapped. Findings that
> reshaped the scope:
> - **Guards already exist stack-wide.** `Restart=on-failure` + `StartLimit*`
>   are present on all five first-party templates today; only the `Health*`
>   stanza is new. Q4 (restart-storm guard) and Q1 in the open-questions list
>   were already solved.
> - **Resolver: probe `/health`, never `/status`.** `/health` is always-200-
>   while-alive (degraded state in the payload); `/status` 503s on browser-
>   unavailable. Elevated to a normative requirement + regression scenario so a
>   VPN blip can't restart-loop the resolver. This is the central correctness
>   decision.
> - **audio-tee dropped.** Deprecated — `direct-48k` xvf_audio_profile is
>   replacing it. No healthcheck on a daemon being removed.
> - **librespot dropped to its own change.** Does NOT fit the in-container probe
>   pattern (upstream image; drift only observable via the orchestrator's
>   Spotify Web API). See `[[librespot-connect-session-drift]]`.
> - On-Pi `HealthOnFailure=kill` viability (open Q1 below) is **answered** by
>   the shipped wakeword unit — no sidecar timer needed.
Epic: [[self-healing-unattended-operation]]

## Problem

**No `.container` template uses `HealthCmd` / `HealthOnFailure` anywhere.**
Verified 2026-06-01 across all nine Quadlet templates in
`deploy/ansible/roles/quadlet_install/templates/`:

```
radiobox-audio-tee / bbc-chromium / gluetun / librespot / orchestrator /
piper / resolver / wakeword / whatsapp  — zero HealthCmd, zero HealthOnFailure
```

So a container that wedges while still `active (running)` under systemd is
**never recycled automatically**. The only signal systemd has is process exit;
a hot-loop or a logically-dead-but-alive process defeats it entirely. The Pi
is a fixed, unattended kitchen install — there is no operator to notice and
`systemctl restart`.

This is the *systemic* version of the two wakeword freeze issues
([[wakeword-frozen-loop-watchdog]], [[wakeword-capture-thread-wedges-under-load]]):
those fix one service; this establishes the **pattern** so every service can
self-recover, and applies it across the stack.

## Relationship to existing health infrastructure

We already have two health *layers*, but neither closes the loop:

- `device-health` spec → `deploy/satellite/health-check.sh`: an **operator-pull**,
  side-effect-free checker. Tells a human the box is sick; doesn't fix it.
- `vm-service-health` spec → resolver `/health`: consumed by the **orchestrator**
  to gate Tier 2/3. Routing input, not a recovery mechanism.

This issue adds the missing **self-healing** layer: podman-native healthchecks
wired to restart-on-unhealthy, reusing the `/health` endpoints those specs
already define where they exist.

## Scope

Add a podman healthcheck to each long-running service's Quadlet unit:

```ini
[Container]
HealthCmd=curl -fsS http://127.0.0.1:<port>/health
HealthInterval=15s
HealthRetries=2
HealthOnFailure=kill      # systemd then restarts the unit per its Restart= policy
```

Per service:

| Service       | Health signal today                              | Work |
|---------------|--------------------------------------------------|------|
| orchestrator  | `/health` exists                                 | wire HealthCmd |
| resolver      | `/health` exists (vpn/browser readiness)         | wire HealthCmd; **HTTP 200 even when degraded** — see caveat |
| piper         | `/health` exists                                 | wire HealthCmd |
| wakeword      | `/health` gains 503-on-stall via [[wakeword-frozen-loop-watchdog]] | wire HealthCmd (that issue owns the wakeword unit edit; this issue is the template/pattern + the other services) |
| audio-tee     | no HTTP server — Rust daemon                      | needs a cheap liveness probe (heartbeat file / tiny loopback) before it can be healthchecked |
| librespot     | Connect device presence drifts                    | covered by [[librespot-connect-session-drift]] |
| gluetun       | has its own internal healthcheck (`HEALTH_*`)     | ~~leave as-is / out of scope here~~ → **DONE** in `gluetun-self-heal-recreate` (2026-06-05): podman `HealthCmd` on `:9999` + `HealthOnFailure=kill` → unit recreate; `HEALTH_RESTART_VPN=off`; `ExecStartPost` restores the netns-dependent bbc stack |
| bbc-chromium  | lifecycle managed by resolver                     | likely out of scope |
| whatsapp      | MCP bridge                                         | evaluate; lower priority |

### Caveat: don't conflate "degraded" with "dead"

`vm-service-health` deliberately returns **HTTP 200 even when the VPN is down or
the browser crashed** — degraded state is in the payload, not the status code,
so the orchestrator can make routing decisions. A naive `curl -fsS .../health`
healthcheck therefore must **NOT** treat resolver-degraded as unhealthy, or
we'll restart-loop the resolver every time the VPN blips (cf.
[[gluetun-tunnel-flapping]], where a 2h Nord-side DNS drop would have triggered
endless restarts). The healthcheck for resolver must key off *liveness*
(server responds at all) and let the existing degraded-routing path handle
VPN/browser state. This is the central design decision for this issue.

## Why this matters

- Converts "voice surface dead until someone SSHes in" into "self-recovers in
  ~30 s" for the whole stack, not just wakeword.
- One reviewed pattern + per-service application is far cheaper than
  rediscovering the healthcheck design once per future freeze.
- Mirrors cleanly to UTM (dev) and Pi (prod) — single deployment shape.

## Open questions (resolve in design)

1. Does the on-Pi podman version honour `HealthOnFailure=kill` such that the
   systemd unit actually restarts? If not, fall back to a per-service sidecar
   timer that probes `/health` and `systemctl restart`s on failure. (Same
   question [[wakeword-frozen-loop-watchdog]] raises — answer once, here.)
2. audio-tee liveness probe shape: heartbeat file + a `test -f / -newermt`
   HealthCmd, or add a tiny loopback HTTP endpoint? The daemon already logs a
   periodic stats line — reuse that cadence.
3. Restart storm guard: pair `HealthOnFailure` with `StartLimitIntervalSec` /
   `StartLimitBurst` so a genuinely-broken service backs off instead of
   thrashing (and surfaces as failed to `health-check.sh`).

## Acceptance

- Each in-scope service's Quadlet template carries a healthcheck; `podman
  healthcheck run <unit>` returns success on a healthy container.
- Inducing a freeze (STOP the worker / stall the loop) flips the container
  unhealthy and systemd restarts it within ~2 probe intervals, verified on UTM.
- Resolver in VPN-degraded state does **not** restart-loop (regression guard
  for the caveat above).
- `make test-from-scratch-deployment` passes (touches Quadlet templates).

## Out of scope

- The wakeword audio-loop liveness signal itself ([[wakeword-frozen-loop-watchdog]]).
- The capture-thread root-cause fix ([[wakeword-capture-thread-wedges-under-load]]).
- librespot drift detection ([[librespot-connect-session-drift]]).
