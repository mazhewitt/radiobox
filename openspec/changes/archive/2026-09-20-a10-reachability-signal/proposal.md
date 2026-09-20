## Why

When the A10's network module died in July 2026, every play logged a
per-call "A10 unreachable" warning and nobody noticed for days: a log-only
signal for a best-effort device is invisible. `.scratch/a10-eq-rearm-after-power-cycle`
decided (2026-09-20) to add a throttled WARN **and** an `a10` block on the
orchestrator `/health` response so the condition is visible to `health-check.sh`,
verify, and future alerting without ever affecting playback.

## What Changes

- **Add** a consecutive-failure counter around the EQ apply: reset on success,
  incremented on each failed attempt. Skipped applies (EQ disabled, living-room
  zone) are not attempts and never touch the counter.
- **Add** exactly one `WARN "A10 unreachable for N consecutive plays"` when the
  counter reaches the threshold (`RADIOBOX_A10_UNREACHABLE_PLAYS`, default 3),
  silence (debug) thereafter, and one INFO "A10 reachable again" on the success
  that ends a marked outage. The existing per-attempt warning is unchanged.
- **Add** `/health.a10 = {reachable, consecutive_failures, last_ok_at, last_error}`;
  `reachable` is false once the threshold is reached; before any attempt since
  boot it is true with `consecutive_failures: 0` (unknown is not unreachable).
  The block never changes the overall health status or HTTP code.
- **Add** `health-check.sh`: `a10_reachable` in the orchestrator detail and an
  " (A10 unreachable: <reason>)" annotation on the message; classification is
  unchanged (best-effort device).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `content-aware-eq` — a persistent-unreachable signal is surfaced on health.

## Impact

`crates/radiobox-orchestrator/src/eq.rs`, `server.rs`, `http/status.rs`;
`deploy/satellite/health-check.sh`. No cross-service contract change.
