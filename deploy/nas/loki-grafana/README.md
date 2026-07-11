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
├── grafana/provisioning/            # auto-wired Loki datasource + dashboard loader
├── grafana/dashboards/              # starter wake-confidence dashboard
└── span-export/                     # NAS-side span -> NDJSON archive + DuckDB recipe
```

## Ports & posture (LAN-only, no auth)

| Service | Port | Who connects |
|---|---|---|
| Loki    | `192.168.1.9:3100` | the Pi's Alloy (push) + Grafana (query) |
| Grafana | `192.168.1.9:3000` | the operator (browser) |
| Wake-clips receiver | `192.168.1.9:3200` | the Pi's wakeword service (PUT one WAV per wake) |

Loki runs with `auth_enabled: false` and **no TLS** — acceptable on the trusted
home LAN, where the only sender is the Pi. The Grafana login is the only gate on
the UI. **This is an explicit non-goal to revisit before any off-LAN exposure**
(see the change's `design.md`). Do not port-forward 3100/3000 to the internet.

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

See `span-export/confidence-bands.sql` for the worked confidence-band breakdown.
Archive retention matches Loki (`RETENTION_DAYS`, default 90) — the exporter
prunes `date=` partitions older than the cutoff each tick.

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
