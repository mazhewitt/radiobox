# 165 audited turns have no orchestrator activity for their turn_id — join gap or dropped turns?

Status: needs-info — one Loki/DuckDB query decides which it is before anyone sizes a fix (query written below; run it from the NAS or the Pi — the laptop cannot reach Loki :3100 reliably, 2026-09-20).
Reported: 2026-09-20
Reporter: Maz + Claude (hoisted from `.scratch/m5-ultra-studio-upgrade/01`, "Not fixed by hardware")

## Symptom

`tools/turn_audit/src/classify.py:176` files a turn as
`non_command: "no orchestrator activity recorded for this turn_id"` when the
satellite emitted `wake.capture` spans that did NOT bail but no `orch.recv`
span shares the `turn_id`. 165 rows all-time (50 dates / 1,157 turns) — 14 %.
Either (a) the satellite POSTed `/listen` and the orchestrator never logged a
turn (dropped request, orchestrator down/restarting, `X-Radiobox-Turn` not
forwarded), or (b) the orchestrator did log it and the audit's join missed it.

## Candidate causes, cheapest first

1. **Loki `query_range` 5000-entry cap** (`tools/turn_audit/src/loki_client.py:21`,
   surfaced as `loki_truncated` in `metrics.py`). Busy days truncate; orchestrator
   spans arrive later in the day than satellite ones, so they are what gets cut.
   Check: are the 165 rows concentrated on dates with `loki_truncated=true`?
2. **Two span line formats** (memory `nas-loki-grafana-log-stack`): orchestrator
   spans are ANSI-prefixed `INFO radiobox.span: {…}`; if the audit's selector
   anchors on `^\{` like the archive exporter does, every orchestrator span is
   invisible to it — but then has_recv would be false for *all* turns, which it
   is not. Still worth a one-line check of the query in `loki_client.py`.
3. **Orchestrator restarts / deploys** — turns during `make update-pi` windows.
   Check: cluster the 165 by hour vs deploy timestamps in the Pi journal.
4. **Genuine drops** — `/listen` timed out on the satellite side before the
   orchestrator opened `orch.recv`. Would show as satellite `listen.post` spans
   with `ok=false` and no orchestrator lines at all.

## The query

```sql
-- from the NAS: DuckDB over the span archive
WITH sat AS (SELECT DISTINCT turn_id, min(coalesce(ts::TIMESTAMP, to_timestamp(t_start_unix_ns/1e9))) t0
             FROM read_json_auto(getenv('RADIOBOX_SPANS')||'/date=*/spans.ndjson', hive_partitioning=true, union_by_name=true)
             WHERE component='satellite' AND stage='wake.capture' GROUP BY turn_id),
     orc AS (SELECT DISTINCT turn_id FROM read_json_auto(getenv('RADIOBOX_SPANS')||'/date=*/spans.ndjson', hive_partitioning=true, union_by_name=true)
             WHERE component='orchestrator')
SELECT date_trunc('day', t0) d, count(*) missing FROM sat WHERE turn_id NOT IN (SELECT turn_id FROM orc) GROUP BY d ORDER BY d;
```
NB the archive excludes ANSI-prefixed orchestrator spans by design (`^\{` selector), so if `orc` is empty the archive is the wrong source and the check must run against Loki directly with `{unit="radiobox-orchestrator.service"} |= "<turn_id>"`.

## Comments
