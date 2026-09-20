# `resolveAudioBySearch` gates VPN and browser before any tier span — a search turn with a dead browser emits zero cascade spans

Status: ready-for-agent — same fix family as `01`, larger gap: emit all three tier spans as skips (`skip_reason: "vpn_unavailable"` / `"browser_unavailable"`) before rethrowing, keeping the HTTP kind/status byte-identical. Test surface: `resolver/tests/unit/resolverModule.test.ts` "audio_search" describe (`buildResolver({ browserState: 'recovering' })` fixture; add a VPN-not-ready sibling using whatever the fixture exposes for `getVpnReadiness`). No contract change.
Reported: 2026-09-20
Reporter: critic agent, reviewing `01`

## What

`resolver/src/resolver/cascade.ts:87-101` (`resolveAudioBySearch`): `await ensureVpnReady(deps)`
then `ensureBrowserReady(deps)` both run **before `resolver.tier1` is opened**. Either
throw (`vpn_unavailable`, `browser_unavailable`) leaves the cascade entry with **no
spans at all** — worse than `01`, where two of three were emitted.

## Spec

`openspec/specs/content-resolution/spec.md:371` — one tier1 + one tier2 + one tier3
span "for every cascade entry, regardless of which HTTP endpoint initiated it".
`skip_reason: "vpn_unavailable"` is already a spec'd example value for tier 3 / on-demand
tier 2 skips.

## Fix shape

Wrap the two gates so that on throw the function emits
`tier1 {skip, <reason>}`, `tier2 {skip, <reason>}`, `tier3 {skip, <reason>}` (order as the
search path would have run them: tier1, tier3, tier2 — check the merged-search span
order in the neighbouring "audio_search" tests) and rethrows the same `ResolverError`.
Do not move the gates after any network call. Also note for the spec: the accreting
`skip_reason` vocabulary (`live_radio`, `tier1_path`, `vpn_unavailable`, `search_only`,
`catalog_short_circuit`, `tier3_browser_failed`, `tier3_candidate`, `browser_unavailable`)
is only partly listed at spec.md:373 — a doc-only delta listing them all would be a
cheap companion.

## Comments
