# Radiobox central log store — Loki + Grafana on aduki-nas

Durable, queryable, off-box retention of the radiobox hosts' system journals.
The Pi runs Grafana Alloy (provisioned by `deploy/ansible`) which tails its
journal and pushes every unit's logs to **Loki** here on the NAS; **Grafana** is
the human browsing/dashboard surface; a small **span-archive exporter** turns
the structured `radiobox.span/v1` events into a DuckDB-queryable archive for
agent/SQL analytics.

This stack runs in **Synology Container Manager** (Docker). Synology projects
are managed through DSM, not Ansible, so this directory is the *source of truth*
and the import is a documented click-path rather than an automated deploy.

```
deploy/nas/loki-grafana/
├── compose.yml                      # Loki + Grafana + span exporter
├── loki/loki-config.yml             # single-binary, filesystem, ~90d retention
├── grafana/provisioning/            # auto-wired Loki datasource + dashboard loader + alert rules
├── grafana/dashboards/              # wake-confidence, health-errors, on-demand-ranking dashboards
└── span-export/                     # NAS-side span -> NDJSON archive + DuckDB recipe
```

## Ports & posture (LAN-only; Loki unauthenticated, ntfy deny-all)

| Service | Port | Who connects |
|---|---|---|
| Loki    | `192.168.1.9:3100` | the Pi's Alloy (push) + Grafana (query) |
| Grafana | `192.168.1.9:3000` | the operator (browser) |
| Wake-clips receiver | `192.168.1.9:3200` | the Pi's wakeword service (PUT one WAV per wake) |
| ntfy    | `192.168.1.9:3300` | Grafana (publish, in-project as `http://ntfy`) + the phone (subscribe, over WireGuard) |

Loki runs with `auth_enabled: false` and **no TLS** — acceptable on the trusted
home LAN, where the only sender is the Pi. The Grafana login is the only gate on
the UI. **This is an explicit non-goal to revisit before any off-LAN exposure**
(see the change's `design.md`). Do not port-forward 3100/3000/3300 to the internet.

ntfy is the one service with auth: `auth-default-access: deny-all`, a
write-only `grafana` publisher and a read-only `phone` subscriber on topic
`radiobox-alerts`. No `upstream-base-url` (no ntfy.sh relay) — see
§"Push alerts (ntfy)".

## Import on aduki-nas (Container Manager)

1. Copy this `loki-grafana/` directory to a NAS shared folder, e.g.
   `/volume1/docker/radiobox-loki-grafana/`.
2. **Create the span-archive shared folder** the exporter writes to: a DSM
   shared folder named `radiobox-logs`. `compose.yml` bind-mounts
   `/volume1/radiobox-logs/spans` into the exporter by default — this is what
   makes the archive reachable by DuckDB from other LAN hosts over SMB/NFS.
   If your share lives elsewhere (e.g. `/volume2/...`), edit that one volume
   line before importing.
3. DSM → **Container Manager → Project → Create**.
   - Project name: `radiobox-loki-grafana`
   - Path: the folder from step 1
   - Source: **Use existing docker-compose.yml** → select `compose.yml`
   - The `loki-span-export` service is **built** from `span-export/Dockerfile`
     (curl/jq/GNU date baked in); Container Manager builds it during project
     creation. No internet is needed at container start.
4. **Set a real Grafana admin password — do not ship the default.** The compose
   default is `radiobox` (fine only because this is a closed LAN). Add
   `GRAFANA_ADMIN_PASSWORD=<something>` to the project's environment in the DSM
   import wizard, or edit the `grafana` service env before building.
5. Build & start the project.

### Confirm it's up

- Loki ready: `curl http://192.168.1.9:3100/ready` → `ready` (HTTP 200).
- Grafana: browse `http://192.168.1.9:3000`, log in, confirm **Connections →
  Data sources → Loki** is present (green "Data source is working"), and the
  **Radiobox → Wake Confidence** dashboard loads.
- Once the Pi's Alloy is deployed (`deploy/ansible`), logs appear under
  `{job="systemd-journal"}` and the dashboard populates.

## Retention & disk bounds

Retention is **~90 days**, enforced inside Loki by the compactor
(`retention_enabled: true`, `retention_period: 2160h` in `loki/loki-config.yml`).
Disk growth is bounded two ways: time-based retention reclaims old chunks, and
the `limits_config` ingest-rate/stream caps stop a runaway Pi log loop from
flooding the volume before retention catches up. Size the `loki-data` volume
with headroom over the steady state (~3–4 GB/month observed journal volume).

The on-Pi journal stays as the fast ~30-day local fallback (commit `8c91aa4`);
this store is the durable off-box copy (survives reboot and SD-card loss).

## Querying (Grafana / LogQL)

All units land under `{job="systemd-journal"}`, labelled by `host` and `unit`.

```logql
# All wakeword logs
{job="systemd-journal", unit="radiobox-wakeword.service"}

# Per-unit error filtering (e.g. orchestrator routing errors)
{job="systemd-journal", unit="radiobox-orchestrator.service"} |= "ERROR"

# Wake confidence over time (free-text line: "wake detected … confidence=0.873 …")
{job="systemd-journal", unit="radiobox-wakeword.service"}
  |= "wake detected"
  | regexp "confidence=(?P<confidence>[0-9.]+)"
  | unwrap confidence

# Structured span fields. Anchor on `^{` so only the satellite's bare-JSON
# spans match (excludes Ansible deploy-noise lines that merely mention the
# string, and the orchestrator's ANSI-prefixed `INFO radiobox.span: {…}` lines).
{job="systemd-journal"} |~ `^\{.*radiobox\.span/v1` | json
  | stage="wake.capture" | attrs_wake_confidence > 0.72
```

> **Two span formats.** The satellite services (`radiobox-wakeword`,
> `radiobox-resolver`, via `span.py`) emit **bare-JSON** `radiobox.span/v1` lines
> (these carry `wake_confidence`). The Rust orchestrator emits spans through its
> `tracing` logger as `… INFO radiobox.span: {json}` — a prefixed, ANSI-coloured
> line. Both are in Loki; the **span archive (and the `^{`-anchored selector)
> captures only the bare-JSON satellite spans**, which is where the
> wake-confidence analytics live. To grep orchestrator spans in Loki, drop the
> `^\{` anchor: `{unit="radiobox-orchestrator.service"} |= "radiobox.span/v1"`.

The starter **Wake Confidence** dashboard graphs each detection against the
production gate (0.72) and tails recent wake lines.

## Span archive (agent / SQL analytics surface)

LogQL is great for tailing and dashboards but clunky for analytical group-by
(e.g. false-wake rate bucketed by confidence band over weeks). The
`radiobox.span/v1` events are already clean JSON, so the `loki-span-export`
service queries them back out of Loki on a schedule (`EXPORT_INTERVAL_SECONDS`,
default 5 min) and appends a **date-partitioned NDJSON archive**:

```
<share>/spans/date=YYYY-MM-DD/spans.ndjson
```

> **Why export from Loki rather than fork in Alloy?** Grafana Alloy's Loki
> pipeline has no local-file sink (it terminates at `loki.write` → remote Loki
> or `loki.echo` → stderr). The spans are already in Loki, and exporting here
> keeps the Pi side journal→Loki only (no Pi application changes).

The exporter resumes on an inclusive timestamp cursor with a skip-count for the
boundary ns, so no span is dropped or duplicated across windows even when
multiple spans share an exact Loki timestamp. It writes the cursor only after a
successful append, and tolerates Loki being unreachable (logs and retries next
tick). The archive lands under `/volume1/radiobox-logs/spans` on the NAS (the
`radiobox-logs` share, mounted at `/spans` in the container).

Query it with **DuckDB** — zero service, typed columns, plain SQL:

```sh
export RADIOBOX_SPANS=/Volumes/radiobox-logs/spans   # your NAS-share mount
duckdb -c ".read deploy/nas/loki-grafana/span-export/confidence-bands.sql"
```

```sql
-- Ad-hoc: typed access to nested attrs, no regex / no LogQL
SELECT ts, attrs.wake_confidence AS conf, attrs.wake_model AS model
FROM read_json_auto(getenv('RADIOBOX_SPANS') || '/date=*/spans.ndjson',
                    hive_partitioning = true, union_by_name = true)
WHERE stage = 'wake.capture'
ORDER BY ts DESC
LIMIT 20;
```

Bare `ts` is safe here only because `wake.capture` is satellite-only. For any
query spanning components, filter and order on
`coalesce(ts::TIMESTAMP, to_timestamp(t_start_unix_ns / 1e9))`: resolver rows
archived before 2026-09-20 have no `ts` at all, and a NULL silently fails the
predicate under `union_by_name` (`.scratch/archive/span-archive-resolver-rows-lack-ts/`).

See `span-export/confidence-bands.sql` for the worked confidence-band breakdown.
Archive retention matches Loki (`RETENTION_DAYS`, default 90) — the exporter
prunes `date=` partitions older than the cutoff each tick.

## On-demand ranking alert (rank_path fallback rate)

The orchestrator logs exactly one `rank_path` per on-demand resolve
(`crates/radiobox-orchestrator/src/on_demand.rs`). Ollama failure degrades
*silently* to "play deterministic index 0", so a totally dead ranker looks
healthy everywhere else — this hid a month-long outage (2026-06/07, see
`.scratch/search-improvements/01-verify-ranker-live-in-prod.md`).
Two provisioned surfaces make it visible (openspec:
`add-rank-fallback-alerting`):

- **Alert rule** `On-demand ranker persistently failing`
  (`grafana/provisioning/alerting/rank-fallback.yml`, folder Radiobox,
  evaluated every 15 min): fires when, over a rolling 24 h window, **≥ 3
  LLM-branch outcomes occurred and all of them are failures**
  (`fallback_no_opinion | fallback_low_confidence | llm_invalid`, vs
  successes `llm_ranked | llm_none`). Ratio 1.0 by design — on-demand traffic
  is a few turns/day and the ranker's own retry absorbs blips, so anything
  less than "never succeeds" would false-positive. `deterministic_clear` /
  `low_confidence` turns never invoke the LLM and count on neither side.
- **Dashboard** `Radiobox — On-demand Ranking`
  (`grafana/dashboards/radiobox-on-demand-ranking.json`): failure/success
  stats, per-outcome `rank_path` breakdown over time, raw decision lines, and
  an alert-list panel showing the rule's state.

**Delivery surface:** pushed to the phone via the default notification policy
(see §"Push alerts (ntfy)"), and visible as Grafana alert state — the
dashboard's alert-list panel and the Alerting page. Do not wire a per-rule
receiver.

> **LogQL matching gotcha:** the orchestrator's tracing output is
> ANSI-coloured, so `rank_path="x"` is *not* a contiguous string in the raw
> line (escape codes surround the `=`). Both the rule and the dashboard match
> the quoted outcome value (e.g. `"fallback_no_opinion"`) scoped by
> `|= `on-demand ranked``, and the breakdown panel extracts the label with
> `regexp `rank_path\S*?"(?P<rank_path>[a-z_]+)"``.
>
> **Renamed 2026-07-28** (openspec: `resolution-verdict-and-confirm`, group 3):
> `fallback_deterministic` → `fallback_no_opinion`. A pure rename — same
> condition (Ollama errored while ≥ 1 candidate cleared `MIN_PLAUSIBLE`), same
> membership of the failure set, same cardinality. The same lines now also carry
> an orthogonal `confirm_trigger` attribute (`no_opinion | phonetic | none`)
> saying *why* a turn wants spoken confirmation. **The alert deliberately does
> not read it**: a `phonetic` confirm fires on turns where the ranker was alive
> and picked (`rank_path="llm_ranked"`), so counting it would bias the rule
> toward firing under healthy traffic. Note the failure regex requires the
> `fallback_` prefix *inside* the quotes, which is exactly what stops it matching
> `confirm_trigger="no_opinion"`.

**Fire drill / verification:** the rule should be exercised against real
data. If the Pi has recent real fallback lines the rule fires on its own;
otherwise push a synthetic burst of ≥ 3 fallback lines into Loki and watch
the rule fire within one 15-min evaluation, e.g.:

```sh
# one synthetic failure line (repeat 3×, vary the ts)
TS=$(date +%s%N)
curl -s -H 'Content-Type: application/json' http://192.168.1.9:3100/loki/api/v1/push -d @- <<EOF
{"streams":[{"stream":{"job":"systemd-journal","host":"radiobox-pi","unit":"radiobox-orchestrator.service","synthetic":"fire-drill"},"values":[["${TS}","INFO radiobox_orchestrator::on_demand: on-demand ranked: candidate selected rank_path=\"fallback_no_opinion\" chosen_programme_id=m001n1q3 chosen_title=PM chosen_index=0 below_min_plausible=false confirm_trigger=\"no_opinion\" llm_reason=None ollama_err=Some(\"connection refused\") query=fire drill"]]}]}
EOF
```

The field list mirrors what `on_demand.rs` actually emits (pinned by
`level4_http_e2e::on_demand_rank_path_log_contract_is_unchanged`); keep them in
step, because a fixture that no longer looks like real traffic would "pass" a
drill against a rule that matches nothing in production — worse than no drill.

**Negative half of the drill.** Two lines, testing two different things. Run both
once after the rename.

**N1 — a healthy-ranker confirm must count as a success, not a failure.** Real
traffic: the ranker was reached and picked, and the turn wants confirming only
because the match was made by sound.

```sh
TS=$(date +%s%N)
curl -s -H 'Content-Type: application/json' http://192.168.1.9:3100/loki/api/v1/push -d @- <<EOF
{"streams":[{"stream":{"job":"systemd-journal","host":"radiobox-pi","unit":"radiobox-orchestrator.service","synthetic":"fire-drill"},"values":[["${TS}","INFO radiobox_orchestrator::on_demand: on-demand ranked: candidate selected rank_path=\"llm_ranked\" chosen_programme_id=p02nrss1 chosen_title=More or Less chosen_index=0 below_min_plausible=false confirm_trigger=\"phonetic\" llm_reason=Some(\"closest match\") ollama_err=None query=fire drill phonetic"]]}]}
EOF
```

Expected: the **success** count goes up, the failure count does not. The ranker was
alive and picked; the confirmation is about the *match*, not about ranker health.
This is a semantic check, **not** a regex near-miss — neither `llm_ranked` nor
`phonetic` appears anywhere in the failure alternation, so it cannot match by
construction. It is here to catch someone deciding a confirmed turn is a failure.

**N2 — the actual regex near-miss: a bare `"no_opinion"` with no `fallback_`
prefix.** The failure regex is `` `"(fallback_no_opinion|…)"` ``, and the *only*
thing stopping it matching the new `confirm_trigger="no_opinion"` attribute is that
required prefix inside the quotes. This line proves it:

```sh
TS=$(date +%s%N)
curl -s -H 'Content-Type: application/json' http://192.168.1.9:3100/loki/api/v1/push -d @- <<EOF
{"streams":[{"stream":{"job":"systemd-journal","host":"radiobox-pi","unit":"radiobox-orchestrator.service","synthetic":"fire-drill"},"values":[["${TS}","INFO radiobox_orchestrator::on_demand: on-demand ranked: candidate selected rank_path=\"deterministic_clear\" chosen_programme_id=b006qnmr chosen_title=Desert Island Discs chosen_index=0 below_min_plausible=false confirm_trigger=\"no_opinion\" llm_reason=None ollama_err=None query=fire drill prefix probe"]]}]}
EOF
```

Expected: **neither** count moves. `deterministic_clear` is on neither side of the
ratio, so this line isolates the one question being asked — does the bare substring
`"no_opinion"` trip the failure regex? If the failure count moves, someone has
loosened the regex to something like `` `"(no_opinion|…)"` `` and every
Ollama-unreachable *and* every no-opinion-confirmed turn is now being counted twice,
or worse, unrelated lines are being counted at all.

This combination (`deterministic_clear` with a `confirm_trigger`) is **not a shape
production emits** — the fast path never evaluates a trigger, and `no_opinion` only
ever accompanies `rank_path="fallback_no_opinion"`. That unreality is deliberate: it
is a probe for the regex, not a simulation of traffic, and picking a `rank_path` on
neither side of the ratio is what makes the result unambiguous.

The `synthetic="fire-drill"` label keeps drill lines distinguishable from
real traffic. Recovery: once a real turn logs `"llm_ranked"` (or a synthetic
success line is pushed), the rule returns to Normal at the next evaluation.
Provisioned alert rules load at Grafana startup — restart the `grafana`
container (or POST `/api/admin/provisioning/alerting/reload` as admin) after
changing the YAML.

## Ranker liveness probe alert (degraded synthetic probe)

The 24 h fallback-rate rule above needs ≥ 3 LLM-branch outcomes before it may
fire, so on a quiet day a totally dead ranker is indistinguishable from *no
on-demand traffic*. The orchestrator's synthetic probe closes that gap: every
15 min it runs a fixed two-candidate list through the real `rank_candidates`
(`crates/radiobox-orchestrator/src/ranker_probe.rs`) and caches the outcome on
`/health.ranker`. Nothing watched that cache
(`.scratch/inference-liveness-probes/01-grafana-alert-on-degraded-ranker-probe.md`).

- **Alert rule** `Ranker liveness probe degraded`
  (`grafana/provisioning/alerting/ranker-probe-degraded.yml`, folder Radiobox,
  group `radiobox-ranker-liveness`, evaluated every 5 min): fires when, over
  the last **30 min** (two probe intervals), ≥ 1 `ranker liveness probe
  DEGRADED` line appeared and **zero** `ranker liveness probe ok` lines did.
  It is complementary to — not a replacement for — the 24 h rule; keep both.

> **Why two counts and not "the latest probe"?** Loki has no "latest line
> wins" primitive, so "the most recent probe was degraded" is expressed the
> same way `rank-fallback.yml` does it: count failures (A) and successes (B)
> over one window and fire on `A ≥ 1 && B == 0`. The probe logs both outcomes
> at a level prod ships — the healthy path is
> `info!(target: "ranker_probe", …, "ranker liveness probe ok")` and the
> orchestrator runs at `RUST_LOG=info` — so both series reach Loki. The rule
> therefore fires within one probe interval (≤ ~15 min) of a degradation *and*
> clears within one probe interval of a recovery: the first healthy probe
> zeroes the `B == 0` leg. Don't shorten the window below two probe intervals;
> a single missed scrape would leave both counts at 0, which reads as healthy
> (deliberately — a dead orchestrator is a different alert's job).
>
> Same ANSI gotcha as above: the rule matches the message text, never
> `reason=…`.

**Delivery surface:** ntfy push via the default policy plus Grafana alert
state — see §"Push alerts (ntfy)".

## VPN exit alerts (geo-block / tunnel down)

When BBC blacklisted the VPN exit IP on 2026-08-06 nothing noticed for ~7.5
hours: gluetun healthy (it probes its own control port), resolver `/health`
healthy (200 whenever the process is alive — deliberate, design D1, so a VPN
blip cannot restart-loop the browser), `systemctl --failed` empty. `/health`
had `{"vpn":{"connected":false,"detected_country":"GB"}}` the whole time and
nobody was reading it
(`.scratch/bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md`).
`grafana/provisioning/alerting/vpn-geo-blocked.yml` (folder Radiobox, group
`radiobox-vpn-exit`, evaluated every 5 min) provisions two rules:

- **`VPN geo-block hit a listener`** (impact, 1 h window): fires on ≥ 1
  `resolver.tier*` span in the last hour carrying `skip_reason
  "vpn_unavailable"` (on-demand audio refused) **or** `"degraded":true` on
  `resolver.tier2` (live radio silently substituted with BBC's international
  WW feed). The WW substitution says nothing to the listener by design, so
  this alert is the only notice anyone gets — do not drop that leg.
- **`VPN exit is not UK-usable`** (proactive, 15 m window): fires when ≥ 1
  `vpn readiness` line reports `"connected":false` **and** zero report
  `"connected":true`. The resolver emits one such line per interval (default
  60 s, `RADIOBOX_VPN_READINESS_LOG_INTERVAL_MS`, `0` disables; each tick is one live `bbc.co.uk/userinfo` request on top of the container healthcheck's existing ~15 s live poll, i.e. ~+1 request/min;
  `resolver/src/vpn.ts`), so this fires about a minute after the exit goes bad
  and clears about a minute after it recovers, whether or not anyone spoke to
  the box. The lines distinguish the two known modes: `detected_country:"GB"`
  with `connected:false` = BBC re-scored the exit IP; `detected_country:null`
  = tunnel/auth down or the check failed.

Resolver logs are pino JSON, so `key:value` *is* contiguous in the raw line —
the ANSI gotcha applies to the orchestrator only.

Do **not** promote either rule into a container healthcheck: that violates D1
and restart-loops the resolver on every VPN blip.

**Delivery surface:** ntfy push via the default policy plus Grafana alert
state — see §"Push alerts (ntfy)".

**Reloading:** provisioned alert rules load at Grafana startup — restart the
`grafana` container (or POST `/api/admin/provisioning/alerting/reload` as
admin) after changing the YAML.

## Archive freshness alerts (span archive / wake clips)

The span exporter hung in a timeout-less curl on 2026-09-13 and wrote nothing
for 18 days while the container showed "Up" and every Loki-reading alert stayed
green (`.scratch/nas-archive-freshness-alert/01`). The on-disk archives are now
watched directly by `grafana/provisioning/alerting/nas-archive-freshness.yml`
(folder Radiobox, group `radiobox-nas-archives`, every 5 min):

- **`nas-span-export-heartbeat-absent-1h`** — `export-spans.sh` pushes one
  line per tick to `{job="nas-archive", archive="spans", host="aduki-nas"}`:
  `nas_archive.heartbeat archive=spans newest_span_age_s=<s> tick_ok=<bool>`.
  Zero heartbeats in 1 h = the loop is hung or the container is gone.
- **`nas-span-archive-stale-36h`** — max `newest_span_age_s` (now minus the
  export cursor in `.export-state`) over 15 min `> 129600`. Before the first
  export the field is `-1`, which never fires. NoData → OK (the heartbeat rule
  owns absence).
- **`wake-clips-uploads-absent-48h`** — zero `wake_clips.uploaded` lines from
  `radiobox-wakeword.service` in 48 h. The Pi logs that only after the
  receiver answers 2xx (it writes before answering), so this covers the Pi,
  the upload and a wedged receiver. No receiver code involved.

The absence rules use the replace-NoData-with-0 reduce (like `pi-log-silence`)
so Loki's empty result fires instead of sitting in NoData. The exporter also
touches `/tmp/span-export.alive` every tick and compose healthchecks it
(unhealthy after 15 min); Docker does not restart on unhealthy — it is a
`docker ps` signal only. Delivery is ntfy push via the default policy plus
Grafana alert state (§"Push alerts (ntfy)").

**Rebuild the exporter when `span-export/` changes.** `export-spans.sh` is
baked into the `radiobox-loki-span-export:local` image, and
`deploy/nas/deploy-loki-grafana.sh` only rsyncs the tree and restarts Grafana.
Run alone, it loads these rules while the old exporter keeps running without
heartbeats, so `nas-span-export-heartbeat-absent-1h` fires within the hour.
`docker restart` reuses the old image and cannot clear it. Recreate without
`--build` and the healthcheck runs against the old script, which never touches
the liveness file, so the container goes `unhealthy`.

**Fire drill:**

0. With or before the Grafana restart, rebuild and recreate the exporter on
   the NAS: `docker compose up -d --build loki-span-export` in the project
   directory (or DSM → Container Manager → Project → Build).
1. Explore `{job="nas-archive"}`: a heartbeat every ~5 min with a sensible
   `newest_span_age_s` and `tick_ok=true` (`false` = that tick's Loki query
   failed).
2. `docker kill -s STOP radiobox-loki-span-export` → within ~1 h the heartbeat
   rule fires and `docker ps` shows `unhealthy`; `docker kill -s CONT
   radiobox-loki-span-export` → both clear.
3. Clips: confirm Normal on real data; do not stage a 48 h outage — duplicate
   the rule in the UI with a 30 m window, watch it fire in a quiet stretch,
   delete the copy.

## Push alerts (ntfy)

Every provisioned rule is delivered by **one** default notification policy
(`grafana/provisioning/alerting/contact-point-ntfy.yml`) to the webhook
contact point `radiobox-ntfy` → `http://ntfy/radiobox-alerts?template=grafana`
(compose service name; ntfy's built-in `grafana` template renders title +
summary for firing **and** resolved alerts instead of raw JSON). New rule files
need no wiring — do not add `notification_settings` to a rule.
`deploy/_lib/tests/test_ntfy_contact_point_provisioned.py` (in `make
test-local`) checks receiver → contact point → compose `ntfy` service, the
pinned image tag, and the deny-all server config.

ntfy (`binwiederhier/ntfy:v2.37.2`, current stable at implementation; declarative
auth and the `grafana` template exist since v2.14.0) reads `ntfy/server.yml`
read-only; the auth DB and message cache live on the `ntfy-data` volume.
LAN-only: the phone reaches it over WireGuard; no port forward, no ntfy.sh. If the NAS itself is down, Synology's
own email alerts are the backstop.

**Human set-up (once, not done by any script):** add to the Container Manager
project `.env` (never commit these):

```sh
# bcrypt hashes: docker run --rm -it binwiederhier/ntfy:v2.37.2 user hash
# token:         docker run --rm binwiederhier/ntfy:v2.37.2 token generate
#                ('tk_' + 29 chars; any other shape is rejected at startup)
NTFY_AUTH_USERS='grafana:<bcrypt>:user,phone:<bcrypt>:user'
NTFY_AUTH_TOKENS='grafana:tk_<29 chars>:grafana-contact-point'
NTFY_GRAFANA_TOKEN=tk_<same 29 chars>
```

Compose interpolation eats `$`: write each `$` in a bcrypt hash as `$$`, or
keep the single-quoted form above in the `.env`. The ACL
(`grafana:radiobox-alerts:wo`, `phone:radiobox-alerts:ro`) is declared in
`server.yml`. Re-import/redeploy the project, then subscribe the phone's ntfy app
to `http://192.168.1.9:3300/radiobox-alerts` as user `phone`. Check:
`curl -fsS http://192.168.1.9:3300/v1/health`, and an unauthenticated
`curl -d test http://192.168.1.9:3300/radiobox-alerts` must be refused (403).
Fire drill: use the ranker-probe drill or the archive-freshness drill below and
confirm the firing and the resolved message both arrive as readable text.

## Wake-clip corpus (wake-model evaluation surface)

The `wake-clips` service is an HTTP PUT sink for the satellite's wake-clip
spool (`satellite/src/wake_clips.py`): every wake detection on the Pi uploads
the audio the detector fired on (preroll wake phrase + first capture window)
as one WAV. Clips land on the same `radiobox-logs` share as the span archive:

```
<share>/wake-clips/date=YYYY-MM-DD/<UTCts>_<turn_id>_c<confidence>.wav
```

The `turn_id` in the filename joins each clip to its `wake.capture` span, so
the 20-second-follow-up heuristic (follow-up = command or retry ⇒ true wake;
none ⇒ false wake) auto-labels the corpus — the input for evaluating wake
models, thresholds, and second-stage verifiers offline against real household
audio. The partition date comes from the filename timestamp, so clips retried
after a NAS outage still file under the day they were recorded.

Posture and retention match the span archive: LAN-only, no auth, `date=`
partitions pruned after `RETENTION_DAYS` (default 90). The satellite's local
spool is byte-bounded (`RADIOBOX_WAKE_CLIPS_MAX_MB`, default 100), keeps
clips only until a PUT succeeds, and retries the backlog on the next wake —
a NAS outage loses nothing until the spool budget overflows (oldest first).

Apply on the NAS: re-import/build the project (the service builds from
`wake-clips/Dockerfile`, stdlib-only). Confirm with
`curl http://192.168.1.9:3200/ready` → `ok`.

> **Synology firewall:** the DSM firewall allows 3100 via the "loki" rule
> but blocks new ports by default — verified 2026-07-11: the Pi got 200
> from :3100 while :3200 timed out until a rule was added. When adding any
> service port here, mirror the loki rule for it (Control Panel → Security
> → Firewall → allow custom TCP 3200 from the LAN). Test reachability
> **from the Pi**, not the laptop — rule scopes differ per source subnet.
