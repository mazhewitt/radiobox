## Why

The Raspberry Pi satellite logs everything (wake confidence, routing errors, health transitions, `radiobox.span/v1` lines) to journald, but Raspberry Pi OS ships `Storage=volatile` (RAM-only, ~4h, wiped on reboot) to spare the SD card. A recent change made journald persistent for ~30 days on-box, which unblocked a one-off false-wake confidence analysis — but the data still lives only on the Pi's SD (single point of failure, extra SD wear) and is only reachable via ad-hoc `journalctl`/grep. Recurring tuning work (wake-confidence bands, routing-error rates, reboot-resolved health incidents) needs durable, queryable, off-box history. This is operational hardening for the Phase 2 fixed-kitchen install.

## What Changes

- Add **Grafana Alloy** as a new Quadlet container on the Pi (`radiobox-alloy`) that tails the system journal (`loki.source.journal`) and pushes to Loki over HTTP. Captures all units, not just wakeword.
- Stand up **Loki + Grafana** in Synology Container Manager (Docker) on `aduki-nas` (192.168.1.9), with Loki storing data on a NAS volume and ~90-day retention.
- Provision the Pi side through the existing Ansible model: new Quadlet template, `env_rendering` template + vars (`loki_endpoint`, image tag, retention/label config), image delivery, and a `verification` check that asserts Alloy is reaching Loki.
- Ship the NAS stack as a `deploy/nas/loki-grafana/compose.yml` plus a README documenting Container Manager import (Synology projects are set up via DSM, not Ansible).
- Route `radiobox.span/v1` JSON lines to a **structured archive on the NAS** (NDJSON/Parquet on a shared folder) in parallel with the Loki push, so an agent can run plain SQL analytics (DuckDB) over typed fields with no LogQL/regex — the recurring confidence-band/rate analysis surface.
- **No Pi application code changes.** Confidence (`confidence=0.873`) and `span.py` JSON are already in the journal; human-facing fields are extracted at query time via LogQL, and span fields are already clean JSON for the archive.

## Capabilities

### New Capabilities
- `log-aggregation`: Durable, queryable off-box retention of system logs from radiobox hosts — journald is shipped to a central Loki store and surfaced through Grafana, surviving reboots and SD-card loss.

### Modified Capabilities
<!-- None. Distinct from latency-observability (span timing) and device-health (live health state); this adds off-box log durability/queryability, not new in-process telemetry or health semantics. -->

## Impact

- **Deployment targets:** Pi (new Quadlet + Ansible role wiring), aduki-nas (new Docker stack via Container Manager). No VM/Mac Studio changes in this change, though Alloy on those hosts is a natural follow-up.
- **New infra:** Grafana Alloy (Pi, upstream image), Loki + Grafana (NAS). All free/open-source, ARM-compatible.
- **Content tiers:** none (operational/observability only).
- **Deploy process:** adds a new Quadlet `.container`, so this is a structural change requiring `make test-from-scratch-deployment` (per CLAUDE.md), not just `make test-all`.
- **Resource cost:** modest extra Pi RAM/CPU for Alloy; NAS disk for Loki (~3–4 GB/month at current journal volume, well within NAS capacity).
- **Network:** Pi → NAS :3100 (Loki push) on the LAN; Grafana :3000 on the NAS for the operator.
