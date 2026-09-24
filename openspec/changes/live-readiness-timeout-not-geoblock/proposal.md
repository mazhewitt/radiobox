## Why

On 2026-09-23 a Wi-Fi blip made one VPN readiness probe time out. The resumed Radio 4 `/play` read that `connected: false, reason: check_timeout` as a geo-block, resolved the degraded WW feed, and the session stayed on WW (nothing moves a session back). The resume also waited ~5 s on the probe. The same inline probe made resolver `/health` take up to 5 s, and concurrent stale callers each started their own probe. Sources: `.scratch/bbc-live-stall-recovery/03-transient-readiness-timeout-pins-ww-feed.md` (decided 2026-09-23, Maz: option 1) and `.scratch/health-hangs-during-vpn-readiness-timeout/01-health-requests-never-complete.md` (decided: fix now, bundled).

## What Changes

- Live radio separates "timeout" from "not UK". A `check_timeout` keeps the UK feed while the last positive UK answer is at most **10 min** old and fewer than **3** consecutive probes have timed out. A positive non-UK answer, `check_failed`, the 3rd consecutive timeout, or an older good answer still select WW (degraded).
- The raw readiness value is unchanged: `/health`'s `vpn` block and the periodic `vpn readiness` log line still report `connected: false, reason: check_timeout`. Only the live-radio feed choice uses the new rule. The on-demand gate stays strict.
- When the cached readiness is stale and its last answer is already a covered timeout, a live-radio play resolves UK without waiting on a new probe (the refresh runs in the background). A stale good UK answer still waits for a fresh probe, so the normal path is unchanged.
- A UK choice on the timeout rule takes the deterministic UK URL and skips MediaSelector (an unbounded fetch over the tunnel that just timed out, whose failure would pre-empt the fallback) and the cookie fetch.
- A live `/play` whose UK feed was chosen on the timeout rule and that fails first-playing within 6 s is re-resolved on WW and spawned once (`feed_basis: uk_play_failed`, `degraded: true`); `/play` returns once WW has spawned. A UK play chosen on a positive UK answer does not fall back and keeps the 10 s first-playing window.
- `startPlaybackBody` disarms the previous spawn's 15 s spawn-to-playing timer. Before, a replaced spawn still in `loading` (the UK attempt) fired its teardown against the next one (the WW fallback). This also applies to any back-to-back `/play`.
- `resolver.tier2` spans for live radio carry `feed_basis` (`probe_gb` | `timeout_recent_gb` | `not_uk` | `uk_play_failed`).
- Readiness probes are single-flight. `/health` returns the last known readiness at once and refreshes in the background; only the first call with no answer waits.

## Impact

- Affected specs: `live-radio` (MODIFIED "Play a live radio station by name"), `content-resolution-service` (MODIFIED "VPN readiness pre-flight is internal to the resolver", "Resolver `/health` reports tier-level readiness"), `content-resolution` (MODIFIED "Resolver validates VPN before Tier 2 API access"), `vm-service-health` (MODIFIED "Report service infrastructure health": `last_check` age bound, timeout visible on the next response).
- Not modified: `container-self-healing` "The resolver healthcheck keys off liveness, not degraded dependencies" (`/health` still returns 200 whenever the process is alive; it now answers faster).
- Affected code: `resolver/src/vpn.ts`, `resolver/src/liveFeedDecision.ts`, `resolver/src/liveFallbackBudget.ts`, `resolver/src/health.ts`, `resolver/src/resolver/cascade.ts`, `resolver/src/resolver/index.ts`, `resolver/src/tiers/tier2MediaSelector.ts`, `resolver/src/playRoute.ts`, `resolver/src/spawnPlayback.ts`, `resolver/src/types.ts`, `resolver/src/index.ts` (plus exported constants in `mpvProcess.ts`, `mpvIpc.ts`).
- No resolver response shape changes; `contracts/resolver/` is untouched.
- Worst-case fallback `/play` duration, resolver ceilings only (zone/AirPlay setup excluded): 5 s probe + 5.3 s UK spawn (2 s kill grace, 0.3 s settle, 2 s IPC connect, 1 s property-subscribe timeout) + 6 s UK first-playing + 5.3 s WW spawn = 21.6 s ≤ 22 s. An mpv that answers every observe_property just under its 1 s timeout is excluded, like zone setup (`resolver/src/liveFallbackBudget.ts`, pinned by a test). The orchestrator's resolver client allows 30 s (`crates/radiobox-orchestrator/src/config.rs:630`), and the satellite's 30 s `/listen` budget also covers ASR and intent.

## Known risk

- If the exit is geo-blocked AND probes time out, a live play tries UK first and only reaches WW after the 6 s UK first-playing window fails.
- A healthy but slow UK start on the timeout rule (over 6 s to advance) falls back to WW unnecessarily, and that session stays on WW.
- The WW fallback's `/play` answers `loading`, not `playing`. The orchestrator's live path records the envelope and does not gate on `state`.
- The fallback covers `/play` only. A stall-watchdog respawn later in the session reuses the session's URL and never switches feed.
