## Why

Two alive-but-dead failures are invisible to every surface the household has.

A dead on-demand ranker: `/health.ranker` flips to `degraded` within 15 min of
Ollama going wrong, but nothing watches it, and the only provisioned alert —
the 24 h `rank_path` fallback-rate rule — needs ≥ 3 LLM-branch outcomes before
it may fire, so on a quiet day a dead ranker is indistinguishable from no
traffic (`.scratch/inference-liveness-probes/01-grafana-alert-on-degraded-ranker-probe.md`).

A geo-blocked VPN exit: on 2026-08-06 BBC blacklisted the exit IP and the box
stayed green for ~7.5 hours — gluetun healthy, resolver `/health` 200,
`systemctl --failed` empty — while `/health` carried
`{"vpn":{"connected":false,"detected_country":"GB"}}` the whole time and
nobody was reading it. The only detector was a human speaking to the box
(`.scratch/bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md`). Since live
radio degrades silently to the international feed, the listener is not even
told.

## What Changes

- **Add** a provisioned Grafana alert rule `Ranker liveness probe degraded`
  (`deploy/nas/loki-grafana/grafana/provisioning/alerting/ranker-probe-degraded.yml`)
  firing on any `ranker liveness probe DEGRADED` line in the last 20 min (one
  probe interval + slack). The existing 24 h rule stays — they are
  complementary.
- **Add** a provisioned rule `VPN geo-block hit a listener` (impact, 1 h):
  resolver tier spans with `skip_reason "vpn_unavailable"` or `"degraded":true`
  on `resolver.tier2`.
- **Add** a provisioned rule `VPN exit is not UK-usable` (proactive, 15 m):
  `vpn readiness` lines reporting `connected:false` with none reporting
  `connected:true`.
- **Add** a periodic VPN readiness log line in the resolver — one structured
  pino line per interval (default 60 s, `RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS`,
  `0` disables) carrying `connected`, `detected_country`, `reason` — so the
  proactive rule has a steady-state signal and the two failure modes
  (BBC-rescored exit vs dead tunnel) are distinguishable in Loki.

Delivery is Grafana alert state only: no contact point exists in this stack
(the ntfy decision has no instance to point at). That blocker is inherited,
not a reason to skip the rules.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `log-aggregation` — operator-visible provisioned alerts for a degraded
  ranker probe and a non-UK-usable VPN exit, and the periodic resolver
  readiness line they consume.

## Impact

`deploy/nas/loki-grafana/` (two new alerting YAML files + README),
`resolver/src/vpn.ts` (readiness emitter) and `resolver/src/index.ts` (starts
it, `unref`'d). No HTTP contract change: `contracts/` is untouched. The
emitter performs one `bbc.co.uk/userinfo` request per interval, because the
readiness cache TTL (10 s) is shorter than the interval — that is the point:
a cache-only emitter is silent exactly when nobody is listening.
Note this is on top of the resolver container healthcheck, which already
forces a live `userinfo` fetch roughly every 15 s (`HealthInterval=15s`,
`/health` → `getVpnReadiness`, cache TTL 10 s); the emitter adds about one
request per minute to that baseline. Accepted deliberately: the marginal
request-rate risk to the exit IP's BBC scoring is small next to the existing
poll, and the line survives a stalled healthcheck.
