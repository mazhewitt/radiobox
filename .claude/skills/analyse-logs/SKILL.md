---
name: analyse-logs
description: Find and analyse Radiobox logs — both diagnosing issues (errors, failed turns, health transitions, reboot-resolved incidents) and log analytics (wake-confidence bands, false-wake rate, per-unit error rates, latency spans). Use when asked to "look at the logs", "why did X fail", "what's the wake confidence trend", "how often does it false-wake", or to investigate a past incident. IMPORTANT — the Pi ships to Loki on the NAS; the dev VM does NOT, so for the VM read its journal directly.
---

# Analyse logs

Two jobs: **diagnose** (what went wrong) and **analytics** (trends over time). Both
start by going to the right log store for the host. For a hard bug, pair this with
the `diagnose` skill — this skill tells you *where the evidence lives and how to
query it*; `diagnose` is the reproduce→isolate→fix discipline.

## Where the logs live (go to the right store FIRST)

| Host | Store | How to read |
|---|---|---|
| **Pi** (`radiobox-pi`, prod) | **Loki + Grafana on aduki-nas** (durable, ~90d) | LogQL via Grafana `http://192.168.1.9:3000` or the Loki API `http://192.168.1.9:3100`; structured analytics via the **DuckDB span archive** |
| **Dev VM** (`radiobox-vm`, Fusion) | **NO Loki — not shipped** | Read the VM journal directly: `make trace-vm`, or `ssh radiobox-vm 'journalctl …'` |
| **Mac Studio** (ASR/Ollama) | macOS unified log / LaunchDaemon | `make trace-pi`/`make trace-vm` fold in the ASR LaunchDaemon line; otherwise `log show`/the plist stderr path |

> **The dev VM has no Loki.** Log shipping is gated on `log_shipping_enabled`, which
> is `false` for `laptop_vms`/`ci_vms` and only `true` on the Pi. So Grafana/LogQL/the
> span archive cover the **Pi only**. For anything on the VM, go to the VM's own
> journal — do not look for VM logs in Loki, they aren't there. The on-Pi persistent
> journal (`journalctl` on the Pi, ~30d, commit 8c91aa4) is also still available as a
> fast local fallback if the NAS is down.

Pi units you'll filter by: `radiobox-orchestrator`, `radiobox-wakeword`,
`radiobox-resolver`, `radiobox-piper`, `radiobox-pipewire`, `radiobox-gluetun`,
`radiobox-bbc-chromium`, `radiobox-librespot`, `radiobox-airplay`,
`radiobox-whatsapp`, `radiobox-alloy` (the log shipper itself). In Loki every line
carries `job="systemd-journal"`, `host`, and `unit`.

## Diagnosing issues (Pi → Loki)

Query Grafana **Explore** (pick the Loki datasource) or the API. Quick API helper —
`start`/`end` are unix-nanoseconds:

```sh
LOKI=http://192.168.1.9:3100; NOW=$(date +%s)
q() { curl -sG "$LOKI/loki/api/v1/query_range" \
      --data-urlencode "query=$1" \
      --data-urlencode "start=$(( (NOW-${2:-3600}) ))000000000" \
      --data-urlencode "end=${NOW}000000000" --data-urlencode "limit=${3:-200}" \
      | jq -r '.data.result[]?.values[]? | .[1]'; }
```

- **Errors for one unit (last hour):** `q '{unit="radiobox-orchestrator.service"} |= "ERROR"'`
- **All errors across the host:** `q '{job="systemd-journal"} |~ "(?i)error|panic|fatal|traceback"'`
- **Trace one voice turn end-to-end:** find the `turn_id` (spans carry it), then
  `q '{job="systemd-journal"} |= "<turn_id>"'` — joins wakeword → orchestrator →
  resolver → piper for that turn. (Live, on the Pi: `make trace-pi`.)
- **Health transitions / "alive but dead" wedges:** `q '{unit=~"radiobox-.+"} |~ "degraded|unhealthy|HealthOnFailure|stalled|503"'`.
- **Reboot-resolved incidents** (the classic "fixed by a reboot" — now you can see
  what preceded it): widen the time range in Grafana around the reboot; look for the
  last lines before the gap and the first lines after. Boot boundaries show as a
  cluster of unit (re)starts.
- **Is shipping itself healthy?** `q '{unit="radiobox-alloy.service"} |~ "error|retry"'`
  — `"error sending batch, will retry"` means the NAS/Loki was unreachable and Alloy
  is buffering (bounded WAL); it back-fills on reconnect. Confirm freshness: the newest
  line for any unit should be seconds old. If Loki is down, fall back to the Pi journal.

### Diagnosing on the dev VM (no Loki!)

```sh
make trace-vm                                   # stream one turn, all units merged
ssh radiobox-vm 'journalctl -u radiobox-orchestrator.service -n 200 --no-pager'
ssh radiobox-vm 'journalctl -u radiobox-resolver.service --since "-15 min" | grep -iE "error|panic"'
ssh radiobox-vm 'journalctl -b -1 --no-pager'   # previous boot (reboot diagnosis)
```

The VM journal may be volatile/short — capture what you need promptly; there is no
durable off-box copy for the VM.

## Log analytics (Pi)

Two surfaces, pick by question:

**LogQL / Grafana** — quick visual trends, ad-hoc filtering, dashboards. The
provisioned **"Radiobox — Wake Confidence"** dashboard already plots each detection
against the 0.72 gate. Free-text wake confidence:
`{unit="radiobox-wakeword.service"} |= "wake detected" | regexp "confidence=(?P<c>[0-9.]+)" | unwrap c`.

**DuckDB span archive** — the right tool for group-by / aggregation / weeks of history.
The exporter writes date-partitioned NDJSON to `/volume1/docker/radiobox-logs/spans`
on aduki-nas; spans are typed (`stage`, `dur_ms`, `ok`, `turn_id`, `attrs.*`). Mount
the share (or copy the partitions down) and:

```sh
export RADIOBOX_SPANS=/path/to/spans           # the NAS share, mounted/copied
duckdb -c ".read deploy/nas/loki-grafana/span-export/confidence-bands.sql"   # worked false-wake analysis
```

```sql
-- e.g. per-stage latency p50/p95 over the last week
SELECT stage, count(*) n,
       quantile_cont(dur_ms,0.5) p50, quantile_cont(dur_ms,0.95) p95
FROM read_json_auto(getenv('RADIOBOX_SPANS')||'/date=*/spans.ndjson',
                    hive_partitioning=true, union_by_name=true)
WHERE coalesce(ts::TIMESTAMP, to_timestamp(t_start_unix_ns / 1e9)) >= now() - INTERVAL 7 DAY
GROUP BY stage ORDER BY n DESC;
```

Always filter time through `coalesce(ts, to_timestamp(t_start_unix_ns / 1e9))`,
not bare `ts` — see the span-shapes note below.

Common analytics: false-wake rate by confidence band (`confidence-bands.sql`),
per-unit error counts over time (LogQL `count_over_time`), turn latency by stage
(span `dur_ms`), `ok=false` span rates.

**Wake-clip corpus** — alongside the span archive, every Pi wake detection
uploads its audio (preroll wake phrase + first capture window) to
`/volume1/docker/radiobox-logs/wake-clips/date=YYYY-MM-DD/<ts>_<turn_id>_c<conf>.wav`
(receiver on `192.168.1.9:3200`). The `turn_id` in the filename joins each clip
to its `wake.capture` span; the 20 s-follow-up heuristic (follow-up = command
or retry ⇒ true wake) auto-labels clips true/false for wake-model, threshold,
and verifier evaluation against real household audio. See
`deploy/nas/loki-grafana/README.md` §"Wake-clip corpus".

> **Span shapes — matters for any span query.** Since 2026-07-21 every component
> (satellite `span.py`, Rust orchestrator, resolver) emits `radiobox.span/v1` as
> **bare JSON** starting with `{` (the orchestrator no longer goes through
> `tracing`), and the archive holds all three, joined by `turn_id`. Wrinkles:
> - Resolver rows arrive **pino-wrapped** (`{"level":30,"time":…,…span fields…}`).
>   Those emitted **before 2026-09-20** carry **no `ts`** (fixed in `span.ts`,
>   `.scratch/archive/span-archive-resolver-rows-lack-ts/`); with `union_by_name` a NULL
>   `ts` fails a bare `WHERE ts >= …` silently and every `resolver.*` stage
>   vanishes. Hence the `coalesce(ts, to_timestamp(t_start_unix_ns/1e9))` rule —
>   `t_start_unix_ns` is on every row of every component; pino's `time` is not.
> - `ts` is **start time** for satellite and resolver rows but **emission time**
>   (start + `dur_ms`) for orchestrator rows (`crates/radiobox-common/src/span.rs`).
>   Fine for day-grained filters; for cross-component ordering inside a turn use
>   `t_start_unix_ns`, never `ts`.

## Access notes

- **Loki/Grafana API** are reachable from the LAN with no auth (`192.168.1.9:3100/:3000`);
  Grafana login is admin + the password in the NAS `.env`
  (`/volume1/docker/radiobox-loki-grafana/.env`, root-only).
- **NAS shell / containers:** `ssh adukiman@aduki-nas.local`. It runs the **legacy
  Synology Docker package** — `docker` needs sudo (not passwordless) and
  `docker-compose` is v1 (`export PATH=$PATH:/usr/local/bin; docker-compose -f
  compose.yml …`). To inspect/restart the stack:
  `cd /volume1/docker/radiobox-loki-grafana`.
- Full LogQL + DuckDB recipe reference: **`deploy/nas/loki-grafana/README.md`**.
- Capability + topology background: `CONTEXT.md` → "Observability — off-box log
  aggregation"; spec at `openspec/specs/log-aggregation/spec.md`.
