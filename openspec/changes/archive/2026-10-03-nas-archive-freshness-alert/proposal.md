## Why

The span exporter hung for 18 days (2026-09-13 → 10-01) with the container "Up" and every alert green; nothing watched the on-disk archives' age. The wake-clip corpus had the same blind spot. Source: `.scratch/nas-archive-freshness-alert/01-archive-freshness-alert.md`.

## What Changes

- Span exporter pushes a per-tick heartbeat to Loki and touches a liveness file; compose healthchecks it.
- Three provisioned Grafana rules: exporter heartbeat absent ≥ 1 h, newest exported span > 36 h, no Pi `wake_clips.uploaded` line for 48 h. Delivery is Grafana alert state only.

## Capabilities

### Modified Capabilities
- `log-aggregation`: adds archive-freshness alerting.
