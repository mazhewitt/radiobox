# Play-time brand → episode resolution via the /programmes JSON API

## Why

A BBC **brand PID is not a playable address**. Measured against the dev VM's resolver on
2026-07-27 — VPN connected, `detected_country: GB`, Sounds session authenticated, browser
warm — `/sounds/brand/<pid>` resolved **1 time in 10 attempts**, failing identically for
news strands (`b006qskw` PM, `b006qj9z` Today, `p002vsmz` BBC News), documentaries
(`b08zxctj` Waco, `p0376pcf`), archive comedy (`b00cf9wv`) and weeklies (`m0025c0k`).
Every failure is the same navigation abort. Two hypotheses were tested and killed: a
geofence (the search path resolves fine through the same browser, VPN and session) and a
live/rolling-vs-discrete split (documentaries fail exactly like daily news). The
discriminator is URL shape — `/sounds/play/<vpid>` renders, `/sounds/brand/<pid>` does not.

This is **task zero** of `.scratch/search-improvements/07-sounds-exclusives-catalog`. That
issue's index is ~1,401 brands / 477 series across the sampled letters, and brand PIDs are
exactly what it would hand the resolver — including `PM`, `Today` and `The World This
Weekend`, the titles the index exists to supply. Importing them without this step fills the
catalog with entries that score 1.0 and then **fail the turn**, which is strictly worse
than not matching them: a no-match falls through to search, which works. Issue 07 is in
turn the gate on `provider-routing-index-probe`'s Spotify elimination default, so this
step gates the whole programme.

It also retires a workaround already shipped: `"play the news"` had to be retargeted from
the BBC News brand `p002vsmz` to the Global News Podcast series `p02nq0gn` precisely
because this step was missing.

## What Changes

- **New resolver module** `resolver/src/resolver/brandEpisode.ts`: given a brand PID,
  `GET /programmes/<pid>/episodes/last.json` → the latest broadcast's child episode, then
  `GET /programmes/<child>/playlist.json` → `defaultAvailableVersion.pid`, which is the
  VPID. Two requests, **no browser, no auth**. Every failure collapses to `null`.
- **Cascade wiring** in `resolver/src/resolver/cascade.ts`: for a `source: "tier3"`
  candidate whose href is `/sounds/brand/<pid>`, try this before browser VPID extraction.
  On success, go straight to Tier 2 MediaSelector, keeping the brand's `programme_id`. On
  any failure, fall through to today's browser path byte-for-byte.
- **Browser gating moves** to where the browser is used. A brand candidate no longer needs
  a ready browser; a `/sounds/play/…` candidate still does. VPN gating is unchanged — Tier
  2 needs UK egress either way.
- **Observability**: the `resolver.tier3` span is still emitted exactly once with
  `outcome: "win"`, now carrying `vpid_source: "programmes_json" | "browser"`. No new span
  name, so the "one tier1/tier2/tier3 span per cascade entry" requirement is untouched.

Measured live on 2026-07-27 while writing this proposal (all HTTP 200, no auth, no VPN):

```
b006qskw PM       → m002zhnx  avail_until 2026-08-26  msPCSD true  → playlist vpid m002zhnw
b006qj9z Today    → m002zhn4  avail_until 2026-08-26  msPCSD true
b00cf9wv Take It From Here → b0b0552g                 msPCSD true  → playlist vpid b0b053c9
b08zxctj Waco     → b08zfm04  avail_until null        msPCSD true   (null ≠ unavailable)
p0l26kml (an unavailable child) → playlist defaultAvailableVersion: null
zzzzzzzz (nonexistent) → HTTP 404 with a 118 KB HTML error body
```

Two of those shaped the rules: `available_until: null` means "no expiry", not
"unavailable", so it must not reject; and the 404 returns HTML, so status must be checked
before parsing.

## Capabilities

### Modified Capabilities
- `content-resolution`: adds the brand → playable-episode JSON path ahead of browser VPID
  extraction, and records how the VPID was obtained on the existing `resolver.tier3` span.

## Impact

- **Phase**: Phase 2. **Tiers**: Tier 3 candidate path (VPID acquisition) into Tier 2.
  **Targets**: dev VM for `make test-all`; resolver container in prod.
- Code: `resolver/src/resolver/brandEpisode.ts` (new), `resolver/src/resolver/cascade.ts`.
- **Deploy ordering**: resolver-only and purely additive. No orchestrator change, no
  cross-service contract change. An old resolver keeps today's behaviour (brand candidates
  usually fail); a new one strictly improves it, so either order is safe.
- Out of scope: the A–Z index itself (issue 07 proper), the elimination default
  (`provider-routing-index-probe`, separately gated), and retargeting the `"the news"`
  vocabulary entry back to a brand — there is no reason to change a working entry.
