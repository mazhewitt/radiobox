## 1. Implementation

- [x] 1.1 Failing tests: `decideLiveFeed` table (fresh GB, positive non-GB, timeout with recent/old/no good GB, 3 consecutive timeouts, `check_failed`); probe history (last good GB, consecutive-timeout count reset); single-flight; `/health` returns last known readiness without awaiting a hanging probe, first call awaits
- [x] 1.2 Failing tests: cascade resolves UK with `degraded: false` and `feed_basis: timeout_recent_gb` on the override; `forceFeed: ww` resolves WW with `feed_basis: uk_play_failed`
- [x] 1.3 Failing tests: `/play` replays an override-UK station on WW once when first-playing fails; a fresh-GB UK failure does not fall back; no second retry
- [x] 1.4 `vpn.ts`: single-flight refresh, `getLastKnownVpnReadiness`, probe history, `decideLiveFeed` (N=3, 10 min), `getLiveFeedDecision`; `health.ts` uses the last known readiness
- [x] 1.5 Cascade feed choice via `getLiveFeedDecision` (a required dep); `feed_basis` span attr; `/play` one-shot WW fallback
- [x] 1.6 Failing tests + fix (critic round): the timeout-rule UK choice skips MediaSelector; the replaced spawn's timer cannot kill the fallback spawn; the fallback time budget (≤ 22 s, including the property subscribe) is pinned and applied (6 s UK cap, WW returns once spawned); `getLiveFeedDecision` required

## 2. Verification

- [x] 2.1 `make test-local` — covered by the 2026-09-27 gates (`make test-local` per seam, then `make deploy-vm && make test-all` EXIT=0) on a tree containing this change
- 2.2 **NOT DONE — carried 2026-09-28 to `.scratch/health-hangs-during-vpn-readiness-timeout/01` (step 2)** so this change can archive with the code live: Fusion VM repro (health-hangs/01 step 2): make the readiness probe unreachable and `curl -m 10 -w '%{time_total}' :3000/health` in a loop; every request completes promptly with the last known `vpn` block
- [x] 2.3 Watched 2026-09-24→28 in the Pi journal: `feed_basis` = `probe_gb` ×5, zero `timeout_recent_gb` / `uk_play_failed` (no readiness timeout occurred in the window, so nothing to fault). Original: After deploy, watch `resolver.tier2` `feed_basis` in Loki: `timeout_recent_gb` and `uk_play_failed` counts
