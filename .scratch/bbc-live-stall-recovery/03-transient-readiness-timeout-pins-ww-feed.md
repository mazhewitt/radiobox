# One transient VPN readiness timeout pins the whole live session to the degraded WW feed

Status: ready-for-agent (decided 2026-09-23, Maz — option 1, bundled with the `/health` fix from health-hangs-during-vpn-readiness-timeout/01; see Comments) — was: needs-triage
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
