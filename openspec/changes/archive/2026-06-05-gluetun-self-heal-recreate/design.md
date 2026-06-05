## Context

`generalise-container-healthchecks` (archived 2026-06-05) closed the self-healing
loop for first-party HTTP containers (orchestrator, resolver, piper, wakeword):
`HealthCmd` probing `/health` + `HealthOnFailure=kill` + systemd `Restart=`.
Gluetun was explicitly excluded — it has no first-party `/health`, and
`podman healthcheck run radiobox-gluetun` returns 125 ("no defined healthcheck")
because it relies on its own internal health server.

Two failure modes are documented (`.scratch/gluetun-tunnel-flapping/`,
`.scratch/gluetun-deploy-health-wait-fails/`):

1. **DNS-through-tunnel flap** — tunnel reaches `Initialization Sequence
   Completed`, but DNS over the tunnel times out; gluetun's `HEALTH_RESTART_VPN=on`
   restarts only the OpenVPN *process*, which never clears the wedge, so it loops
   every ~7s indefinitely. A *container* restart recovers it (UTM 2026-06-05).
2. **Route-to-server wedge** — on restart, `Linux route add … status 2` leaves the
   netns with no path to the VPN endpoint (`Host is unreachable`); a plain restart
   does **not** clear it — only a recreate/reboot does (Pi 2026-06-04).

Crucially, `radiobox-gluetun.container` already carries `ExecStartPre` steps that
wipe the `/var/run/netns/bbc` pin and `podman rm -f` both gluetun and bbc-chromium
before each start. systemd re-runs `ExecStartPre` on every restart, so **a unit
restart of gluetun is already a full recreate + netns rebuild** — the exact action
the route wedge needs. This is the lever the design pulls.

Affected surface is all deploy-side: the Quadlet source-of-truth
(`deploy/satellite/quadlets/radiobox-gluetun.container`) and its ansible template
(`deploy/ansible/roles/quadlet_install/templates/…j2`), the gluetun env template
(`deploy/ansible/roles/env_rendering/templates/gluetun.env.j2`), and the deploy
gate (`deploy/ansible/roles/service_lifecycle/tasks/main.yml`). No code in
`crates/` or `resolver/` changes.

## Goals / Non-Goals

**Goals:**
- Gluetun recovers from both wedge sub-modes with no human in the loop.
- One recovery mechanism (unit restart → recreate) covers both sub-modes; no
  log-scraping or sub-mode detection.
- A transient gluetun warmup/hiccup no longer hard-fails an otherwise-good deploy.
- Reuse the shipped self-healing pattern and timing idiom as closely as the
  no-HTTP-`/health` shape allows.

**Non-Goals:**
- Diagnosing or fixing the *upstream* Nord-side DNS-port drop on `uk2961`
  (`[[project_nordvpn_bbc_block]]`) — that's a vendor issue; this change only makes
  the symptom self-heal.
- Pre-baking BBC hosts files or adding a host-egress fallback for BBC (rejected:
  BBC must route via gluetun, `[[feedback_bbc_calls_via_gluetun]]`).
- Healthchecks for bbc-chromium / librespot / whatsapp (out of scope; tracked
  separately).

## Decisions

### Decision 1: Probe gluetun's control-server health port, not a first-party /health
Add `HealthCmd=wget -qO- --timeout=5 http://127.0.0.1:9999/ >/dev/null 2>&1 || exit 1`.
- **Why `:9999`**: it is gluetun's internal health server and is already the exact
  probe the deploy gate uses (`service_lifecycle` + `verification`), so behaviour
  is consistent across deploy-time and runtime. `wget` is present in the image
  (the deploy gate `podman exec … wget`s it).
- **Why not `curl …/health`** (the first-party idiom): gluetun has no such
  endpoint and the image may lack curl. We deliberately diverge from the uniform
  stanza here because the container shape differs.
- **Alternative considered**: probe egress directly (`/v1/publicip/ip` non-empty
  via the `:3000` control API). Richer signal, but couples the healthcheck to
  publicip semantics and is slower. Deferred to the Open Question below — start
  with `:9999` parity and confirm on hardware it flips in *both* modes.

### Decision 2: `HealthOnFailure=kill` + existing `Restart=always` → recreate
Reuse the shipped recovery wiring verbatim. Because gluetun's `ExecStartPre`
rebuilds the netns and `rm -f`s the container, the kill→restart path is a full
recreate — so the *same* mechanism that fixes the cheap flap also clears the
route wedge. No new handler, no sub-mode branch.

### Decision 3: Generous warmup/retry timing (diverges from the 15s/2/30s idiom)
Use `HealthStartPeriod=120s`, `HealthInterval=30s`, `HealthRetries=3`.
- **Why**: OpenVPN reconnect + route setup legitimately takes tens of seconds; the
  deploy gate already allows 60×2s = 120s. Tight first-party timings (30s start,
  2 retries) would kill a container that is merely mid-warmup, risking a recreate
  storm that takes the whole `bbc` netns down repeatedly. 120s start + ~90s of
  sustained unhealth (3×30s) before a recreate is the conservative choice.
- `StartLimitBurst`/`StartLimitIntervalSec` (already governing the other units)
  ensure a genuinely unrecoverable gluetun settles in `failed` rather than
  thrashing — observable to the `device-health` pull checker.

### Decision 4: `HEALTH_RESTART_VPN=off`
Disable gluetun's internal VPN-only restart so it stops the 7s flap and stops
fighting the unit-level recreate. Gluetun still *reports* health on `:9999`
(which our `HealthCmd` reads); the unit owns recovery. Without this, the internal
loop churns OpenVPN while the unit-level timer is still counting down, muddying
the signal and prolonging the outage.

### Decision 5: Deploy gate recovers instead of hard-failing
In `service_lifecycle`, wrap the `Wait for Gluetun health endpoint` gate so that
on timeout it performs one `systemctl restart radiobox-gluetun` (= recreate) and
re-waits, and treats a *still*-degraded gluetun as a warning rather than
`failed=1` — mirroring the warmup-aware grace `verify.sh` already implements
(`gluetun_recently_activated`). The rest of the stack deploys fine without a
warm tunnel; BBC is the only degraded tier and it degrades gracefully.

## Risks / Trade-offs

- **Recreate drops the whole `bbc` netns** (resolver Tier 2/3, bbc-chromium,
  librespot share it) → brief BBC unavailability and a librespot Connect
  re-handshake. → Mitigation: generous `HealthStartPeriod`/retries so recreate
  fires only on genuine wedges, not warmup; dependents already carry their own
  restart policies; non-BBC paths (wake, Piper, local audio) are unaffected.
- **`:9999` may not flip unhealthy in the route-to-server-wedged mode** (only
  confirmed flapping in the DNS mode). → Mitigation: verify on hardware (Open
  Question); fall back to an egress probe (Decision 1 alternative) if it stays
  green while wedged.
- **Recreate storm if gluetun is genuinely unrecoverable** (e.g. credentials
  revoked). → Mitigation: `StartLimit*` settles the unit to `failed`; surfaced via
  `device-health`. Acceptable — matches the other self-healed units.
- **Divergence from the uniform healthcheck stanza** (port, probe tool, timings)
  weakens the "identical across services" property the prior change established.
  → Mitigation: documented inline in the quadlet with the rationale; gluetun is a
  genuinely different container shape (no HTTP /health, netns owner).

## Migration Plan

1. Edit quadlet source-of-truth + j2 template (Health stanza), env template
   (`HEALTH_RESTART_VPN=off`), and the deploy gate.
2. `make test-from-scratch-deployment` (mandatory — touches Quadlet units +
   provisioning path).
3. `make deploy-utm`; induce both modes if feasible (or wait for natural recur)
   and confirm unattended recovery; `verify` BBC probes A/R2/R3.
4. Deploy to Pi; confirm `podman healthcheck run radiobox-gluetun` now returns a
   status and `device-health` sees it.
- **Rollback**: revert the three files and redeploy; gluetun returns to its prior
  no-healthcheck + internal-restart behaviour. Config-only, no flash/state change.

## Open Questions

- Does gluetun's `:9999` health server report **unhealthy** in the
  route-to-server-wedged mode (`Host is unreachable`), or only in the DNS-flap
  mode? Determines whether the `:9999` probe alone covers both, or whether
  Decision 1's egress-probe alternative is needed. Resolve during step 3 on UTM.
  - **Strong evidence it covers both already**: `:9999` is gluetun's *health
    server*, distinct from the *control server* (`:8000`, which returned the
    misleading `{"status":"running"}` / `{"public_ip":""}` during the flap). Both
    documented wedge incidents surfaced as the deploy gate — which probes
    `:9999` — *hanging/failing* (`gluetun-tunnel-flapping`,
    `gluetun-deploy-health-wait-fails`). If `:9999` returned 200 while wedged that
    gate would have passed immediately, so the empirical record shows `:9999` does
    flip unhealthy in *both* modes. Hardware confirmation (4.3) is to close the
    loop, not because the mechanism is in doubt. Egress-probe
    (`:8000/v1/publicip/ip` non-empty) remains the documented fallback.
- Is `HealthStartPeriod=120s` enough headroom on the Pi (slower than UTM) for a
  cold OpenVPN bring-up, or should it track the deploy gate's full window?
  Measure cold-boot OpenVPN bring-up time on the Pi during 4.5; if it can exceed
  120s, raise `HealthStartPeriod` (a too-tight start period makes
  `HealthOnFailure=kill` recreate a merely-warming tunnel in a loop).

## BLOCKING finding (4.3, 2026-06-05): dependents don't recover after a runtime recreate

The runtime self-heal works for gluetun itself but leaves the BBC stack down.
Induced wedge on UTM (downed `tun0` in the `bbc` netns):

- `18:29:25Z` gluetun `(ignored) healthcheck failed` (HEALTH_RESTART_VPN=off → it
  does not self-restart the VPN — as intended).
- `18:29:32Z` `Main process exited … status=137` → **podman `HealthOnFailure=kill`
  fired** (SIGKILL), confirming the runtime mechanism.
- `18:29:38Z` systemd `Scheduled restart … counter is at 1` → gluetun recreated
  (`container remove`/`create`), tunnel back, `Public IP … United Kingdom` by
  `18:29:45Z`. Gluetun self-heal: ✅.
- **But** every dependent (`radiobox-bbc-netns`, `-bbc-socks`, `-bbc-socks-relay`,
  `-bbc-chromium`, `-bbc-cdp-relay`, `radiobox-resolver`) was stopped at
  `18:29:32` by its `BindsTo=radiobox-gluetun.service` and **never came back** —
  left `inactive`/`failed`, port 3000 dead. BBC tier stayed down. ❌

Root cause: dependents are `BindsTo=` + `PartOf=radiobox-gluetun.service`.
`BindsTo` *stops* them when gluetun dies; nothing *starts* them when gluetun
returns. `PartOf` only propagates a restart to units that are currently active —
once `BindsTo` has stopped them, an explicit `systemctl restart radiobox-gluetun`
does NOT bring them back either (verified). The deploy path only recovers them
because `service_lifecycle` **explicitly starts each unit in order**; there is no
systemd-native pull-up after a gluetun restart of any kind.

This falsifies the design's risk-mitigation ("dependents already carry their own
restart policies"). It is also a *pre-existing latent bug* (any gluetun crash
already orphaned the BBC stack); this change makes it routine, so it must be
fixed here for the self-heal to mean "BBC recovers unattended".

Candidate fixes (pending decision): (A) gluetun `Upholds=` the bbc-stack units
(systemd v249+; UTM/Pi OK) — declarative, covers all restart causes; (B) gluetun
`ExecStartPost=` that `systemctl start --no-block`s the stack — contained to the
gluetun unit; (C) split: ship gluetun-only self-heal + deploy-gate now, track
dependent-recovery as a follow-up.

### Option A (Upholds=) tested and REJECTED on hardware (2026-06-05)

Flat `Upholds=<6 bbc units>` on gluetun made things strictly worse — gluetun no
longer recovered at all. Induced-wedge run 2 on UTM:

- HealthOnFailure=kill fired (137), but the gluetun recreate then failed with
  podman `125`: `container <gluetun> has dependent containers which must be
  removed before it: <chromium>, <resolver>: container already exists`.
- Root cause: resolver and bbc-chromium run `Network=container:radiobox-gluetun`,
  so podman refuses to remove/recreate gluetun while they exist. `Upholds=`
  *eagerly* re-creates those netns-sharing containers the moment gluetun flickers
  active during its restart, so gluetun's own `ExecStartPre … podman rm -f` is
  blocked. The restarts came "immediately on client request" (deps' `Requires=`
  pulling gluetun, bypassing `RestartSec=5`), looped ~5× in <1s, tripped the
  now-effective `StartLimit`, and left gluetun wedged `failed` for minutes.
- Conclusion: `Upholds=` is fundamentally incompatible with the
  `Network=container:` topology — any mechanism that pulls the netns-sharing
  containers up *before* gluetun is cleanly recreated deadlocks the recreate. The
  recovery MUST be ordered: gluetun fully recreated first, THEN dependents
  started — exactly what `service_lifecycle` does at deploy time, and what option
  B (`ExecStartPost` start-after-up) does at runtime. Run 1 only worked because,
  without Upholds, `RestartSec=5` let `BindsTo` tear the dependent containers
  down before gluetun recreated. Reverted; recommending option B.

## Critic review #2 (final, pre-Pi, 2026-06-05) — dispositions

- **[blocking → resolving in 4.5] `HealthStartPeriod=120s` Pi adequacy.** Measure
  gluetun cold-start (container-start → first `:9999` healthy) on the Pi during
  the 4.5 deploy; if any observed cold start >100s, raise `HealthStartPeriod` to
  240s in both quadlet copies before declaring 4.5 done.
- **[blocking → check in 4.5] ExecStartPost scope on the Pi.** On UTM only
  bbc-netns/chromium/resolver `BindsTo` gluetun. Confirm on the Pi whether
  librespot/whatsapp `BindsTo` gluetun; if so, add them to the `ExecStartPost`
  list (UTM check said they don't, but the Pi must be confirmed).
- **[fixed] `gluetun_healthy` fact** — added `| int` for robustness.
- **[deferred → fleet-wide follow-up] verify assertions** for
  `HEALTH_RESTART_VPN=off` and `StartLimitIntervalUSec=300000000`. Valuable
  regression guards, but adding them to the verification role re-triggers the
  from-scratch gate and they belong with the fleet-wide `[Service]`-StartLimit fix
  (`.scratch/startlimit-misplaced-in-service-section/`, which already scopes the
  StartLimit assertion). Folded both into that issue; deferring keeps this change
  focused. The properties themselves are validated on hardware here (4.2/4.3).
- **[ack, expected] runtime recreate drops BBC audio (mpv) but not Spotify**
  (librespot `Network=host`, no BindsTo) — intended availability trade-off;
  observe during 4.5 smoke.
- **[out of scope] fleet-wide `[Service]` StartLimit, `FIREWALL_INPUT_PORTS`
  double-set, librespot verify-on-bare-Pi** — all pre-existing, tracked/noted.

## Validation findings (4.2, 2026-06-05)

- **`StartLimitIntervalSec` was placed in `[Service]` and silently ignored.**
  `systemctl show radiobox-gluetun` reported `StartLimitIntervalUSec=10s` (the
  `DefaultStartLimitIntervalSec`), not the intended 300s — confirmed on UTM, and
  confirmed to also affect every first-party unit (resolver shows the same).
  systemd reads `StartLimitIntervalSec` only from `[Unit]`. With effective
  interval 10s and `RestartSec=5` the burst of 10 can never be reached, so the
  storm guard never settles a unit — it loops forever. **Fixed for gluetun** by
  moving `StartLimitIntervalSec`/`StartLimitBurst` to `[Unit]` (re-verified:
  `StartLimitIntervalUSec=5min`). The identical fleet-wide misplacement on the
  first-party units (shipped by `generalise-container-healthchecks`) is logged as
  a separate follow-up: `.scratch/startlimit-misplaced-in-service-section/`.
- The "settle to failed" guarantee only applies to a **fast-crash loop**
  (container exits shortly after start). A *running-but-degraded* tunnel is
  recreated on the slow health-driven cadence and is intentionally not capped —
  spec scenario updated to say so.

## Critic review (addressed 2026-06-05)

- **[fixed] Deploy-gate recreate could itself abort the play.** The recreate task
  now runs `systemctl reset-failed` before `restart` (a fast crashloop can hit
  `StartLimitBurst` → `start-limit-hit`, where a plain `restart` errors) and
  carries `failed_when: false`, so a still-wedged gluetun reaches the warn step
  instead of failing the deploy.
- **[downgraded] `:9999` probe strength** — see Open Question above; empirical
  evidence shows it flips unhealthy in both modes; hardware-confirmed in 4.3.
- **[documented] `Restart=always` vs the first-party `on-failure`** — rationale
  now inline in the quadlet; StartLimit* caps thrash under either policy.
- **[out of scope] `FIREWALL_INPUT_PORTS` is set in both the env file and an
  `Environment=` line** (the latter wins) — pre-existing, not touched here.
- **[deferred to validation] verification role's gluetun check stays strict** —
  `verify.yml` is an explicit operator assertion (and `verify.sh` already has
  `gluetun_recently_activated` warmup grace); only the *deploy* gate is softened.
  If `make test-from-scratch-deployment` flakes on a Lima tunnel hiccup, revisit.
