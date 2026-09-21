# VPN geo-block is invisible: everything reports healthy while all BBC audio is dead

Status: ready-for-human (both signal options shipped 2026-09-20; live proof owed: point the resolver at a non-UK exit / observe the next geo-block, watch both rules; then close)
Reported: 2026-08-06
Reporter: agent (found while diagnosing `01-nord-uk-pool-blacklisted.md`)

## What

When BBC blacklisted the VPN exit IP on 2026-08-06, **nothing noticed**. The
box stayed green from every angle for ~7.5 hours and the only detector was a
human speaking to it and getting an error:

```
radiobox-gluetun    Up 33 hours (healthy)
radiobox-resolver   Up 33 hours (healthy)
systemctl --failed  0 loaded units listed
```

Meanwhile `resolver /health` had the answer the whole time and nobody was
reading it:

```json
{"vpn":{"connected":false,"detected_country":"GB", ...}}
```

This is another instance of the alive-but-dead health-probe gap: every probe in
the system answers "is the process up", none answers "can it do its job".

## Why the two existing probes miss it

Both are correct as written — do not "fix" either one:

- **gluetun** (`radiobox-gluetun.container.j2:55`) probes its own control-server
  port `:9999`. That is a liveness/DNS check. The tunnel genuinely *was* up, so
  it correctly reported healthy. It has no concept of what BBC thinks of the
  exit IP.
- **resolver** (`radiobox-resolver.container.j2:74`) probes `/health`, which
  returns 200 whenever the process is alive. This is a **deliberate** decision
  (design D1, documented in the template at line 61): gating container health on
  VPN state would restart-loop the resolver on every VPN blip and tear down a
  working browser session.

So the gap is not a broken probe. It is that **no detector exists at the
"degraded but correctly running" layer**, which is exactly the layer this
failure lives in.

## Fix

Add a Grafana alert rule that fires when the resolver reports the VPN as not
UK-usable. Do **not** turn this into a container healthcheck — that would
violate D1 and cause restart loops.

Precedent to copy: `deploy/nas/loki-grafana/grafana/provisioning/alerting/`
already holds `pi-log-silence.yml` and `rank-fallback.yml`. Mirror their shape.

Signal options, in preference order:

1. **`resolver.tier2` skips with `skip_reason="vpn_unavailable"`** — already in
   Loki today, needs no code change, and is what a user actually hit. Fires only
   when someone asks for BBC audio, so it detects impact rather than cause.
2. **A periodic readiness log line** — the resolver already computes VPN
   readiness on a 10 s cache (`resolver/src/vpn.ts:1`) but only on demand, so
   there is no steady-state signal to alert on. Emitting one line per interval
   with `connected` + `detected_country` would let an alert fire *before* anyone
   speaks to the box, and would distinguish the two known failure modes:
   `connected:false, detected_country:"GB"` = blacklisted;
   `connected:false, detected_country:null` = tunnel/auth down.

Recommend doing both: (1) is nearly free and impact-accurate, (2) gives the
proactive detector.

### Known blocker — notification delivery

Alert *delivery* is unresolved repo-wide: see
`.scratch/pi-wifi-dropoff-and-silence-alert/README.md`, where the channel was
decided (ntfy) but no ntfy instance exists anywhere in the repo for a Grafana
webhook to point at. This issue inherits that blocker for the notification hop.
The alert rule itself is still worth provisioning — it is visible in Grafana and
becomes wired up for free once the channel lands. **Do not treat "no contact
point" as a reason to skip the rule.**

## Test surface

- The alert rule is provisioning YAML — validate it loads (mirror whatever
  check `rank-fallback.yml` / `pi-log-silence.yml` already have).
- If option 2 is implemented, the unit under test is the resolver's readiness
  emitter: assert one line per interval carrying `connected` and
  `detected_country`, and assert the two failure modes are distinguishable.
  `clearVpnCache()` (`resolver/src/vpn.ts:81`) already exists for test isolation.

## Where it lives

- `deploy/nas/loki-grafana/grafana/provisioning/alerting/` — new rule
- `resolver/src/vpn.ts` — readiness computation and its cache
- `resolver/src/health.ts:28` — where readiness is already surfaced

## Related

- `01-nord-uk-pool-blacklisted.md` — the incident that exposed this
- `.scratch/pi-wifi-dropoff-and-silence-alert/README.md` — the delivery-channel
  blocker, and the nearest precedent for a silence/degradation alert
- `.scratch/self-healing-unattended-operation/` — D1 (health probes must not
  restart on degraded-but-running) comes from that epic

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): **both options shipped.**
  (1) `alerting/vpn-geo-blocked.yml`, group `radiobox-vpn-exit`, two rules:
  `vpn-geo-blocked-impact-1h` — resolver tier spans with `"vpn_unavailable"` OR
  `"degraded":true` in the last 1 h (since the 2026-08-08 degraded mode, live
  radio substitutes the WW feed and marks `degraded:true` instead of skipping
  with `vpn_unavailable`, so the second leg is what makes a live-radio
  geo-block visible); `vpn-exit-not-uk-15m` — readiness lines with
  `"connected":false` ≥1 and `"connected":true` ==0 in 15 m. (2)
  `resolver/src/vpn.ts` `startVpnReadinessLog`: one pino line `vpn readiness`
  per interval (default 60 s, `RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS`, 0
  disables, timer unref'd) with `connected`/`detected_country`/`reason`,
  started from `index.ts` `start()`. Cost (critic): each tick is a live
  `userinfo` request ON TOP of the container healthcheck's existing ~15 s live
  poll (`/health` → `getVpnReadiness`, TTL 10 s) — ~+1 req/min, accepted and
  documented in vpn.ts/README/proposal. Tests: `vpnReadinessLog.test.ts` (5,
  fake timers, RED first, mutation RED), `test_alert_rules_provisioned.py`;
  vitest 620 passed, tsc clean, contracts unchanged. Spec: two ADDED
  requirements in `openspec/changes/degradation-alerts/` (validate ok).
  Delivery blocker unchanged (Grafana alert state only).
- 2026-09-21 (Claude, Pi deploy): the `vpn readiness` line is arriving in Loki
  from prod (`{"msg":"vpn readiness","connected":true,"detected_country":"GB"}`),
  so the proactive rule has its signal. Still owed: watch a real geo-block (or a
  forced non-UK exit) fire both rules, then close.
