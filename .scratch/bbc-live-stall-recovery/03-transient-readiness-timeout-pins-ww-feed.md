# One transient VPN readiness timeout pins the whole live session to the degraded WW feed

Status: done (2026-09-28 — deployed 09-27, change `live-readiness-timeout-not-geoblock` archived 2026-09-28; the timeout rule has not fired live yet (`feed_basis` = `probe_gb` only, 09-24→28), so nothing to do until it does: the next readiness timeout during live radio should show `feed_basis: timeout_recent_gb` on the `resolver.tier2` span and a UK feed — reopen if it shows WW. The `/health` VM repro lives in `health-hangs-during-vpn-readiness-timeout/01`) — was: code landed 2026-09-24; Pi rollout + verification (openspec change live-readiness-timeout-not-geoblock tasks 2.x) outstanding, then archive the change — was: ready-for-agent (decided 2026-09-23, Maz — option 1, bundled with the `/health` fix from health-hangs-during-vpn-readiness-timeout/01; see Comments) — was: needs-triage
Reported: 2026-09-23
Reporter: Claude (from the 2026-09-23 Radio 4 incident, see README)

## What happened

The resume `/play` at 18:48:04 ran right after the 18:47:53 readiness probe had
failed with `connected:false reason:check_timeout`. `resolveLiveRadio` in
`resolver/src/resolver/cascade.ts:54` made one `getVpnReadiness()` call, got
`connected:false`, and resolved `feed:ww degraded:true`. By 18:48:48 readiness
was back to `connected:true detected_country:GB`, but the session stayed on the
international feed. Nothing in the code switches back, so it stays on `ww`
until the next explicit `/play`. Listeners get WW rights
substitutions for the rest of the session, with no sign anything changed
(decision 2 of `bbc-vpn-uk-exit-blocked/03`: degraded mode stays silent).

The resume also spent about 5 s waiting on the readiness check (tier1 at
18:48:04.29, tier2 at 18:48:09.29) before it even started resolving.

## Why

Degraded mode (`bbc-vpn-uk-exit-blocked/03`) was built for a **geo-block**: a
persistent state where the exit IP is not UK. `check_timeout` is a different
thing, a transient network failure. The cascade treats both the same.
`liveFeedOfUrl` deliberately keeps a session on one feed (rewinds must not mix
feeds), so nothing ever moves the session back.

## Options (decide in triage)

1. **Separate "timeout" from "not UK".** A `check_timeout`, with the last good
   result being GB and recent enough, resolves UK. Only a positive non-GB answer
   (or N consecutive timeouts) goes to WW. Cheapest change, and it also removes
   most of the 5 s wait. Risk: if the exit really is geo-blocked and also
   timing out, the UK URL 403s. That case should fall back to WW on the play
   error rather than going silent.
2. **Upgrade in the background.** While on `ww` for live radio, once readiness
   reports GB for M consecutive checks, reopen on the UK feed at the live edge,
   the same mechanism as the live-shim reopen (`liveShimReopen.ts`). Costs a
   short audible gap and cuts across the one-feed-per-session rule, so it needs
   a decision.
3. Both of the above.

Suggest option 1 first.

## Test surface

`cascade.ts` gets readiness through `deps.getVpnReadiness()`, so a unit test
with a stubbed readiness of `{connected:false, reason:'check_timeout'}` plus a
last-known GB answer can pin the feed choice. The resolver contract fixtures
don't change, since the feed is internal to the resolver.

## Comments


- 2026-09-23 (Maz, via Claude, batch triage): **decision: option 1, a timeout is not the same as not-UK.** Option 2 (background upgrade from WW back to UK) is not being done.
  - `check_timeout` with a last good answer of GB that is still recent resolves **UK**. Only a positive non-GB answer, or N consecutive timeouts, resolves WW. The agent picks N and the recency window and records the constants in the commit. Suggested: N=3, 10 min.
  - If the UK URL then fails to play (403 or no first-playing), fall back to WW on that play error instead of going silent.
  - **Bundled:** `.scratch/health-hangs-during-vpn-readiness-timeout/01` goes in the same change, because it touches the same `getVpnReadiness()` path. Readiness gets a cached last-known result, single-flight refresh, and `/health` returning the last known answer immediately while the refresh runs in the background. The "last good GB" state above is the same cache.

- 2026-09-24 (scratch-loop, opus-implementer + adversarial-critic, one retry + resolution check): **landed as OpenSpec change `openspec/changes/live-readiness-timeout-not-geoblock/`.** It has MODIFIED blocks in live-radio, content-resolution-service (×2), content-resolution and vm-service-health, each copied in full and diffed against main. `--strict` is valid.
  - The pure rule `decideLiveFeed` (`resolver/src/liveFeedDecision.ts`) covers these cases. A fresh GB answer gives UK. A `check_timeout` within `LIVE_TIMEOUT_GRACE_MS` = 10 min of the last good GB answer, and fewer than `LIVE_TIMEOUT_MAX_CONSECUTIVE` = 3 timeouts in a row, gives UK with basis `timeout_recent_gb`. A positive non-GB answer, `check_failed`, an old or missing good GB answer, or 3 timeouts in a row give WW. Raw readiness (`getVpnReadiness`, `/health`'s vpn body, the periodic readiness log) still reports the timeout truthfully. `ensureVpnReady` (the on-demand gate) stays strict. The `getLiveFeedDecision` dependency is required, so leaving it out fails the typecheck.
  - On the timeout basis the UK URL is the deterministic `deterministicLiveDashUrl(stationId,'uk')`: no MediaSelector fetch over the failing tunnel and no cookie. mpv never gets the cookie on `/play` anyway. UK first-playing is capped at 6 s on that basis. If it fails, `/play` re-resolves WW once and returns when WW spawns. A fresh-GB UK failure keeps today's loud path. Worst case for the resolver's own steps on the fallback path is 21.6 s ≤ 22 s (`resolver/src/liveFallbackBudget.ts`, each row tied to its real constant by a test). The main loop raised the ceiling from 20 s to 22 s after the resolution check found the uncounted 1 s property-subscribe timeout per spawn. The other option, cutting the UK cap to 4 s, would push more healthy UK starts onto WW.
  - `startPlaybackBody` now clears the previous spawn's 15 s timer. Before this, a replaced spawn's timer killed the next `loading` spawn, which would have killed the WW fallback, and double-counted booked stall respawns.
  - Critic round 1 found 5 majors: unbounded MediaSelector, stale spawn timer, over budget, a missing content-resolution delta, optional wiring. The retry fixed all five, and the resolution check confirmed 4 FIXED and 1 partly open (the subscribe row, fixed inline as above).
  - Tests: `liveFeedDecision.test.ts`, `healthNonBlocking.test.ts`, `spawnTimeoutAcrossPlays.test.ts`, `liveFallbackBudget.test.ts`, plus additions to the cascade/playRoute/tier2 tests. 24 implementer mutations and 1 main-loop mutation, all red. Resolver 797 passed. `make test-local` EXIT=0.
  - Known risks (proposal.md): a healthy UK start on the timeout basis that takes over 6 s drops to WW for that session. `/play` answers `state: loading` on the fallback, but the orchestrator only checks the HTTP status (it already accepted `state: error`). Not implemented: treating `check_failed` (e.g. ECONNRESET under the same Wi-Fi loss) like a timeout. The implementer thinks it probably should count, but the decision names timeouts only, so it needs a decision first.
