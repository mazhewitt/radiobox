## Why

The on-demand audio path correctly identifies the right brand for non-curated queries (verified against UTM 2026-05-06: "play the kitchen cabinet" → `b01klvhq`, "play PM" → `b006qskw`, both `rank_path: llm_ranked`) but fails to play them. The resolver's `resolveChosenCandidate` calls MediaSelector with a VPID extracted from the brand page; MediaSelector returns `selectionunavailable` because brand pages have no single playable VPID and on-demand episode VPIDs require auth the resolver doesn't carry.

Empirical RSS sampling shows a clean split among popular BBC brands. RSS-having brands (In Our Time, Desert Island Discs, Woman's Hour, The Food Programme, The Kitchen Cabinet) can be addressed by a small fix — probe `<id>.rss` at merge time, promote successful brands to `source: "tier1"`. But daily speech programmes (PM, Today, More or Less, FOOC, The Rest is History) all 404 on RSS and need a different answer.

Two candidate answers exist: (B) wire the resolver's existing browser-playback path into the audio resolution flow as a fallback for non-RSS brands; (C) extract the authenticated session's auth token and use it with MediaSelector so the mpv pipeline works for everything. C is cleaner if it works, but prior work on cookie-jar-based auth in mpv produced ongoing pain — the operator wants a clean header-only path or nothing. This spike resolves whether C is viable without the cookie-jar pain.

## What Changes

- Run a 4-step spike against the UTM resolver's authenticated browser session to determine whether MediaSelector accepts a single `Authorization: Bearer <token>` header (no cookies on mpv) and whether the resulting stream URL is anonymously fetchable.
- Capture findings in `design.md`: which auth surface BBC uses (JWT in localStorage, session cookies, custom header), whether the token is replayable from the server, whether segments fetch without cookies.
- Decide between option B (browser-playback fallback for non-RSS brands) and option C (header-auth MediaSelector for everything). Document the decision and follow-up scope.
- Update `content-resolution` spec with whichever rule is chosen; the current spec describes only the case where MediaSelector works without auth, which we now know fails for most on-demand brands.

## Capabilities

### New Capabilities

_None._

### Modified Capabilities

- `content-resolution`: the on-demand chosen-candidate playback rule needs an extension for brand candidates that fail MediaSelector — either RSS promotion plus browser-playback fallback (option B), or header-authenticated MediaSelector (option C). Spec delta lands after the spike concludes; this change ships the spike and the eventual delta in two phases against the same change name.

## Impact

- **Code**: none for the spike itself; the spike uses existing `/evaluate` and `/navigate` endpoints on the deployed resolver. Code changes are scoped into a follow-on change once a direction is chosen.
- **APIs / external surface**: none for the spike. The decision determines whether the resolver later carries an `Authorization` header (option C) or an additional browser-playback exit path (option B).
- **Tests / fixtures**: none for the spike. Eval-corpus cases for "play PM" and "play the kitchen cabinet" join in the follow-on change so the chosen path has a regression target.
- **Deployment**: runs against UTM's existing authenticated browser session — no new deploys, no service restarts.
- **Dependencies**: builds on `unify-play-tools` (the merged-search shape). No new dependencies introduced.
