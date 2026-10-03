# NAS archives need a freshness alert: span-export was hung for 18 days and nothing said so

Status: code landed 2026-10-03, NAS deploy (with `docker compose up -d --build loki-span-export`) + fire drill outstanding (ready-for-human) — was: ready-for-agent (refined 2026-10-03, Maz — see "## Refinement 2026-10-03"; the agent part ends at landed code + green `make test-local`; the NAS deploy + fire drill is a ready-for-human tail) — was: needs-triage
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

## Refinement 2026-10-03 (Maz + Claude)

### Decisions

| # | Question | Decision |
|---|---|---|
| D1 | Wake-clips signal | **Use the Pi's existing log line.** No receiver code. `satellite/src/wake_clips.py` logs `wake_clips.uploaded clip=…` only after `raise_for_status()` passes, and the receiver calls `os.replace` before it answers. So "no `uploaded` lines for 48 h" covers the Pi stopping, the upload failing and the receiver wedging. It misses only a receiver that answers 2xx without writing. That is accepted. |
| D2 | Span-exporter signal | **Heartbeat into Loki + Docker healthcheck** (option 1 + 3). Two rules: heartbeat absent ≥ 1 h (hang), and newest exported span older than 36 h (alive but writing nothing). |
| D3 | Delivery | **Grafana alert state only**, the same as the four existing rules. Push delivery (ntfy) is already tracked as the blocker in `pi-wifi-dropoff-and-silence-alert/README.md` ("Blocker (2026-08-03)"). These rules join the list it will wire. Not in scope here. |
| D4 | Acceptance | **Agent:** textual guards in `make test-local`. **Human tail:** deploy to the NAS and run the fire drill. |

### What to build (agent)

New file `deploy/nas/loki-grafana/grafana/provisioning/alerting/nas-archive-freshness.yml`:
group `radiobox-nas-archives`, folder `Radiobox`, `interval: 5m`. Copy the
`pi-log-silence.yml` shape, including the replace-NoData-with-0 reduce. Absence
rules must fire on Loki's empty result, not sit in NoData. Write a header comment
on the incident, the thresholds and the "no contact point" note, like the other
files.

| uid | Query (sketch) | Fires when |
|---|---|---|
| `nas-span-export-heartbeat-absent-1h` | `sum(count_over_time({job="nas-archive", archive="spans"}[1h]))` → NoData→0 | `== 0` |
| `nas-span-archive-stale-36h` | `max_over_time({job="nas-archive", archive="spans"} \| logfmt \| unwrap newest_span_age_s [15m])` | `> 129600`. NoData → OK, because the heartbeat rule covers absence. |
| `wake-clips-uploads-absent-48h` | `sum(count_over_time({job="systemd-journal", unit="radiobox-wakeword.service"} \|= "wake_clips.uploaded" [48h]))` → NoData→0, `relativeTimeRange.from: 172800` | `== 0` |

`labels: service: radiobox, surface: nas-archive`. Each rule needs a `runbook`
annotation. Spans: `docker logs radiobox-loki-span-export`, then restart the
container, then backfill as in `wake-false-activation-reduction/03`. Clips:
check `pi-log-silence` first. If the Pi is alive, `journalctl -u
radiobox-wakeword | grep wake_clips.upload`, then the receiver's `/ready` on
`:3200`.

`deploy/nas/loki-grafana/span-export/export-spans.sh`:
- After each loop iteration (after `export_once` and the prune, whether the tick
  passed or failed), push **one** heartbeat to `${LOKI_URL}/loki/api/v1/push`.
  - Stream labels: `{job="nas-archive", archive="spans", host="aduki-nas"}`.
  - Line (logfmt): `nas_archive.heartbeat archive=spans newest_span_age_s=<int> tick_ok=<true|false>`.
  - `newest_span_age_s` = now − the cursor ns in `.export-state` (first field), in whole seconds. With no state file yet, use `-1`. The stale rule must treat `-1` as not stale, or the line must omit the field. Choose one and test it.
- The push curl has `--connect-timeout` and `--max-time` (≤ 30 s). A push failure
  logs one line to stderr and never exits the loop or skips the `sleep`.
- Touch a liveness file (e.g. `/tmp/span-export.alive`) at the end of every
  iteration. Don't use `.export-state`, because it is only rewritten when spans
  were appended. Quiet nights would turn the healthcheck unhealthy.

`deploy/nas/loki-grafana/compose.yml` → `loki-span-export`: add a `healthcheck`
that fails when the liveness file is missing or older than 15 min (3 ticks).
Busybox `find -mmin` or `stat` is fine. Check what the baked image has
(`span-export/Dockerfile`). No auto-restart: Docker doesn't act on `unhealthy`.
The `docker ps` signal plus the Grafana rule is the whole point.

`deploy/nas/loki-grafana/README.md`: a new section "Archive freshness alerts"
next to the other alert sections. Include the two signals, thresholds, a fire
drill (below) and a NoData note.

### Tests (agent, all in `make test-local`)

- `deploy/_lib/tests/test_alert_rules_provisioned.py`: assert the new file
  parses under the existing provisioning contract (the generic checks should pick
  it up). Add assertions that the three uids exist, the selectors are as above,
  the thresholds are `129600` and `== 0`, the 48 h rule's `relativeTimeRange.from`
  is `172800`, and the two absence rules carry the NoData→0 reduce.
- New `scripts/tests/test_export_spans_heartbeat.sh`, a textual guard like
  `test_export_spans_curl_timeout.sh` (the script is Alpine `sh` and can't run on
  the laptop). It checks:
  - a push to `/loki/api/v1/push` exists, with both curl timeouts;
  - the labels `job` `nas-archive` and `archive` `spans`;
  - the line carries `newest_span_age_s=` and `tick_ok=`;
  - the push and the liveness touch sit inside the `while true` loop, before
    `sleep`;
  - a failed push can't `exit`.
  Wire it into `deploy/test-all.sh local` next to the curl-timeout test. If the
  heartbeat is factored into a function that bash can source with a stubbed
  `curl`, a behavioural test is better than a textual one. Use the implementer's
  call.
- Compose healthcheck: a textual assertion (in the same shell test or the
  `_lib` tests) that `loki-span-export` has a `healthcheck` referencing the
  liveness file.
- Red first: each new assertion must fail on today's tree.

### Human tail (ready-for-human after the agent lands it)

1. Deploy the stack to the NAS (`deploy/nas/deploy-loki-grafana.sh` / DSM
   project rebuild of `loki-span-export`).
2. Explore `{job="nas-archive"}` in Grafana. A heartbeat should arrive every
   ~5 min with a sensible `newest_span_age_s`.
3. `docker kill -s STOP radiobox-loki-span-export` → within ~1 h
   `nas-span-export-heartbeat-absent-1h` fires and `docker ps` shows `unhealthy`.
   `docker kill -s CONT …` → both clear.
4. Clips rule: confirm it shows Normal against real data. Don't stage a 48 h
   outage. Instead, in the Grafana UI, duplicate the rule with a 30 m window and
   watch it fire during a quiet stretch with no wakes, then delete the copy.
   (The dev VM does not ship to this Loki, so it can't stand in for the Pi.)
5. Close the issue.

## Cross-references

- `deploy/nas/loki-grafana/span-export/export-spans.sh`, `wake-clips/receiver.py`
- `deploy/nas/loki-grafana/grafana/provisioning/alerting/rank-fallback.yml` (pattern)
- `.scratch/wake-false-activation-reduction/03` (incident write-up)
- `.scratch/self-healing-unattended-operation/` (epic this belongs under)
- memory `nas-loki-grafana-log-stack`, `wake-corpus-census-2026-10-01`

## Comments

### 2026-10-03 (scratch-loop, opus-implementer + adversarial-critic)

**Done.** Fixed all three critic retry items:
1. Inert test: `scripts/tests/test_export_spans_heartbeat.sh` now runs one real tick of `export-spans.sh` under `sh` with a stubbed `curl` (canned query response, records the push body) and asserts the pushed heartbeat line. The critic's mutation (drop `tick_ok=` from the line and `tick_ok=false;` from the loop) turns it red (4 failed); restored script is green (25/25).
2. `tick_ok` always true: `export_once` in `deploy/nas/loki-grafana/span-export/export-spans.sh` now returns 1 on no-response and non-success status, so the loop's `|| { tick_ok=false; ... }` fires. Two failure-case tests were red before the fix, green after.
3. Rebuild gap: README "Archive freshness alerts" gains "Rebuild the exporter when span-export/ changes" (script is baked into the image; deploy only rsyncs + restarts Grafana; `docker restart` reuses the old image). Fire drill step 0 is `docker compose up -d --build loki-span-export`; step 1 explains `tick_ok`. The `nas-span-export-heartbeat-absent-1h` runbook says to rebuild the image, not just restart it.

**Files:** export-spans.sh, compose.yml, README.md, grafana/provisioning/alerting/nas-archive-freshness.yml, deploy/_lib/tests/test_alert_rules_provisioned.py, deploy/test-all.sh, scripts/tests/test_export_spans_heartbeat.sh, openspec/changes/nas-archive-freshness-alert/.

**Tests added:** no Loki response -> `tick_ok=false`; Loki error status -> `tick_ok=false`; successful tick -> `tick_ok=true`; no state file -> `newest_span_age_s=-1` (all behavioural, stubbed curl); README tells the operator to rebuild loki-span-export; heartbeat runbook says rebuild the image.

**Mutation testing:** 6 mutations inside the diff, all red. **Gate:** `make test-local` exit 0.

**Critic findings rebutted:** none. All three were valid and fixed.

**Deferred:** the optional warning in `deploy-loki-grafana.sh` was not added. Human tail: deploy to the NAS (rebuild the exporter image) and run the fire drill.
