## 1. NAS log store (aduki-nas, Container Manager)

- [x] 1.1 Create `deploy/nas/loki-grafana/compose.yml` with Loki (single-binary filesystem mode) + Grafana, Loki data on a named NAS volume, ports 3100 (Loki) and 3000 (Grafana)
- [x] 1.2 Add Loki config with retention ~90d + compactor and a disk-usage cap so it cannot exhaust the NAS
- [x] 1.3 Provision Grafana with the Loki datasource and a starter wake-confidence dashboard (LogQL: filter wake lines, regexp-extract confidence, graph over time)
- [x] 1.4 Write `deploy/nas/loki-grafana/README.md` documenting Container Manager project import, volume setup, and the LAN-only/no-auth posture
- [x] 1.5 Imported the project on aduki-nas (legacy Docker pkg, `docker-compose -f compose.yml up -d --build`); Loki `/ready`=200 & healthy, Grafana datasource "successfully connected", dashboard loaded, exporter querying Loki cleanly. (Fixed a deploy-found bug: brace-containing `${SPAN_SELECTOR:-…}` default corrupted the LogQL query.)

## 2. Pi shipping agent (Grafana Alloy via Quadlet/Ansible)

- [x] 2.1 Add Alloy config + endpoint vars to `group_vars/all.yml` (image vars, default-off flag) + `group_vars/pi.yml` (`loki_endpoint: http://192.168.1.9:3100`, default-on flag, label/max-age knobs)
- [x] 2.2 Create the Alloy River config template (`config.alloy.j2`: `loki.source.journal` reading `/var/log/journal`, `loki.relabel` keeping `host`+`unit`, `loki.write` → Loki with bounded WAL/retry)
- [x] 2.3 Add `roles/env_rendering/templates/alloy.env.j2` (+ `config.alloy.j2`) and wire it into `env_rendering` (render tasks gated on `log_shipping_enabled` + `restart alloy` handler)
- [x] 2.4 Create `roles/quadlet_install/templates/radiobox-alloy.container.j2` (+ `radiobox-alloy-data.volume.j2`) — `Network=host`, ro mounts of `/var/log/journal`, `/run/log/journal`, `/etc/machine-id`, `Restart=on-failure` + StartLimit storm-guard; install + teardown-when-disabled tasks + handler
- [x] 2.5 Wire the upstream `grafana/alloy` image into `image_delivery` (pull + tag local, gated on `log_shipping_enabled`)

## 3. Structured span archive (agent/SQL analytics surface)

> Mechanism revised during apply: Alloy's Loki pipeline has **no local-file sink**, so the archive is exported **from Loki on the NAS** (a scheduled `loki-span-export` Compose service), not forked inside Alloy. Pi side stays journal→Loki only. See design.md "Dual sink".

- [x] 3.1 Add a NAS-side exporter (`span-export/export-spans.sh`, `loki-span-export` service in `compose.yml`) that queries Loki `query_range` for `radiobox.span/v1` lines each window and dedupes by Loki entry timestamp
- [x] 3.2 Append those span records to a NAS shared folder as date-partitioned NDJSON (`spans/date=YYYY-MM-DD/spans.ndjson`); prune partitions older than `RETENTION_DAYS` (default 90, matching Loki)
- [x] 3.3 Confirmed DuckDB (v1.5.3) reads the live NAS archive via `read_json_auto(... hive_partitioning=true)` with `attrs.wake_confidence` as a native DOUBLE, `ok` boolean, `dur_ms` int64 — no regex/LogQL. `confidence-bands.sql` ran green (band 0.85–0.90, 100% above the 0.72 gate). **Deploy-found fix:** the loose `|= "radiobox.span/v1"` selector also matched Ansible deploy-noise and the orchestrator's ANSI-prefixed `tracing` span lines; tightened to anchored `|~ \`^\{.*radiobox\.span/v1\`` (bare-JSON satellite spans only) across exporter/compose/verification/README, and cleaned the pre-fix pollution from the archive.
- [x] 3.4 Capture a worked confidence-band query (the false-wake analysis) as a reusable DuckDB SQL snippet (`span-export/confidence-bands.sql`)

## 4. Verification & deploy

- [x] 4.1 Add `roles/verification` tasks asserting Alloy active, Loki `/ready` reachable from the Pi, AND a recent host log line queryable in Loki (fail the deploy otherwise); add `radiobox-alloy` to the storm-guard `guarded_units`
- [x] 4.2 Extend verification with the span-archive precondition — assert `radiobox.span/v1` lines are queryable in Loki *(the NDJSON-file + DuckDB-readable confirmation runs on the NAS, README §"Span archive"; out of scope for the Pi-side role)*
- [x] 4.3 Ran `make test-from-scratch-deployment` — bootstrap play fully green (`failed=0`), all structural probes (Quadlet sources present + units resolve) passed. The only red is the known pre-existing **Probe ZW4** (Lima null-audio `/listening/start` Spotify-branch shape, `.scratch/lima-from-scratch-zw4-listening-start/`), unrelated to log shipping (all Alloy additions are gated off on the Lima host) and green on the real Pi.
- [x] 4.4 Deployed via `make update-pi` (ok=157, changed=10, failed=0): Alloy image pulled+tagged, config rendered, Quadlet + WAL volume installed, `radiobox-alloy` active. Loki shows `host=radiobox-pi` and `unit` labels for every radiobox service; fresh orchestrator lines queryable by unit. (Spans flow per voice turn — confirmed at 3.3.)
- [x] 4.5 Rebooted radiobox-pi (back in ~55s, new boot_id). `radiobox-alloy` auto-started (`active`); the PRE-REBOOT marker shipped before the reboot remained queryable in Loki afterward (off-box durability); a POST-REBOOT marker shipped on the new boot (Alloy resumed).
- [x] 4.6 Validated: stopped the NAS Loki container (`Exited`, API unreachable), wrote 3 marker lines on the Pi *during* the outage. Alloy stayed `active` (0 restarts), retried with exponential backoff (`"error sending batch, will retry"`), WAL bounded at 19M, Pi disk flat. After `docker start radiobox-loki`, all **3/3 outage markers were delivered from the WAL — no loss, no gap.**

## 5. Docs

- [x] 5.1 Document the LogQL recipes (wake-confidence band analysis, span fields, per-unit error filtering) and the DuckDB SQL recipe (§3.4) in the NAS README (`deploy/nas/loki-grafana/README.md`)
- [x] 5.2 Update CONTEXT.md with the `log-aggregation` capability, the Pi→NAS log path, and the dual Loki/span-archive surfaces
