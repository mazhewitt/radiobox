# `resolveAudioBySearch` gates VPN and browser before any tier span — a search turn with a dead browser emits zero cascade spans

Status: done (implemented 2026-09-20)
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
search path runs them: tier1, tier2, tier3 — see the merged-search span
order in the neighbouring "audio_search" tests) and rethrows the same `ResolverError`.
Do not move the gates after any network call. Also note for the spec: the accreting
`skip_reason` vocabulary (`live_radio`, `tier1_path`, `vpn_unavailable`, `search_only`,
`catalog_short_circuit`, `tier3_browser_failed`, `tier3_candidate`, `browser_unavailable`)
is only partly listed at spec.md:373 — a doc-only delta listing them all would be a
cheap companion.

## Comments

- 2026-09-20 (scratch-loop, opus-implementer): **done.** The two gates in
  `resolveAudioBySearch` are wrapped; on `vpn_unavailable` / `browser_unavailable`
  the function emits tier1, tier2, tier3 each `{outcome:"skip", skip_reason:<kind>}`
  and rethrows the same error object. Three tests added to the `audio_search`
  describe (browser recovering; VPN disconnected; VPN connected but non-GB —
  the last documents that search still hard-gates where live radio degrades).
  RED `expected [] to deeply equal ['resolver.tier1', …]`; GREEN 27/27;
  mutation (delete the tier2 skip) → 3 failed. `make test-local` EXIT=0;
  `contracts/` unchanged. Correction to this file: the search path's span order
  is tier1, tier2, tier3 (not tier1, tier3, tier2). Verified: `searchAudio.ts`
  deliberately emits no spans (shared with `/resolve/candidates`), so no
  double emission. Residual, not filed: a throw from `getPage()`/`searchAudio`
  AFTER the gates still emits zero spans (upstream failure, not a gate) — file
  it if the archive ever needs it. The skip_reason vocabulary doc delta is
  still owed (spec.md:373 lists three of eight values).
