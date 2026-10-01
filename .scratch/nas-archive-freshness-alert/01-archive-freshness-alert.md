# NAS archives need a freshness alert: span-export was hung for 18 days and nothing said so

Status: needs-triage
Reported: 2026-10-01
Reporter: mazda (found by Claude while pulling spans for the wake-corpus labelling run)

## What happened

`radiobox-loki-span-export` on aduki-nas stopped writing `spans/date=*` at
2026-09-13 11:29 UTC and nobody noticed until 2026-10-01. The container was
"Up" the whole time (Docker's view), `restart: unless-stopped` never fired
(the process was alive, just blocked in a `curl` with no timeout), the Grafana
alerts kept evaluating happily (they read Loki, which was fine), and the
nightly turn audit pulls its spans from Loki too, so it was green as well. The
only thing that was broken was the on-disk archive, and nothing looks at its
age. Root cause fixed in `export-spans.sh` (`--connect-timeout 10 --max-time
120`, guard test `scripts/tests/test_export_spans_curl_timeout.sh`), archive
backfilled from Loki; details on `wake-false-activation-reduction/03`.

The same blind spot covers the **wake-clips receiver** (`radiobox-wake-clips`):
if the Pi stopped uploading, or the receiver wedged, the corpus would silently
stop growing and the next person to notice would be whoever runs the next
labelling pass weeks later. Today the clip corpus is the training set for the
wake verifier, so a silent stall costs real data.

## What "fresh" means for each archive

| Archive | Writer | Healthy cadence | Stale after |
|---|---|---|---|
| `/volume1/docker/radiobox-logs/spans/date=*` | span-export, 5-min ticks | a span within minutes of any voice turn | newest partition > 36 h old (two quiet days back-to-back is unusual — the one empty day in 90 is 08-07) |
| `/volume1/docker/radiobox-logs/wake-clips/date=*` | Pi wakeword → receiver PUT | ~15–18 clips/day | newest clip > 48 h old |

Both thresholds should tolerate a day away from home; a week away will fire,
which is fine — one alert, acknowledged.

## Options

1. **Heartbeat into Loki, alert in Grafana (recommended).** Each exporter tick
   (and each receiver PUT) pushes one tiny log line to Loki
   (`/loki/api/v1/push`, label `job="nas-archive"`, `archive="spans"|"wake-clips"`)
   carrying the newest partition date and line/clip count. A provisioned
   Grafana rule next to `rank-fallback.yml` fires when the heartbeat is absent
   for 1 h (exporter) / when the reported newest-partition age exceeds the
   thresholds above. Lands in the existing alert surface (Grafana alert list on
   the NAS dashboard), no new machinery, and it alerts on the hang class
   directly: a hung exporter stops heartbeating.
2. **Turn-audit check from the laptop.** The nightly `radiobox-turn-audit`
   already talks to the NAS; add an archive-age check and push it as a metric
   / fail the run. Cheaper, but the laptop is often asleep or away, and the
   audit's own failures have gone unnoticed for 30 nights before
   (`launchd-login-shell-no-homebrew-path`).
3. **Docker healthcheck on the exporter** (fail when `.export-state` is older
   than N hours). Catches a hung exporter but not a dead Pi uploader, and Docker
   healthchecks don't notify anyone on their own.

Recommendation: 1, with 3 added for free (a hung exporter also stops its own
healthcheck, so `docker ps` at least shows `unhealthy`). The receiver is Python,
so its heartbeat is one `urllib` POST after each successful `os.replace`.

## Acceptance

- Kill `-STOP` the exporter container's process on the NAS → Grafana alert
  within ~1 h; `-CONT` → resolves.
- Stop the Pi wakeword service for a weekend-length window in the dev VM
  (`fusion-vm-as-pi-systemd-proxy`) or set the threshold low for the test →
  wake-clips alert fires.
- `--fire-drill` style check documented in `deploy/nas/loki-grafana/README.md`
  alongside the existing alerts.

## Cross-references

- `deploy/nas/loki-grafana/span-export/export-spans.sh`, `wake-clips/receiver.py`
- `deploy/nas/loki-grafana/grafana/provisioning/alerting/rank-fallback.yml` (pattern)
- `.scratch/wake-false-activation-reduction/03` (incident write-up)
- `.scratch/self-healing-unattended-operation/` (epic this belongs under)
- memory `nas-loki-grafana-log-stack`, `wake-corpus-census-2026-10-01`

## Comments
