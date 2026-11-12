## Why

"Play The World at One" routes to `b006qptc` as a `tier1` candidate (promoted at merge by the RSS HEAD probe), but the feed parses with zero items, so the Tier 1 path throws `tier_exhausted` and the turn fails although the programme is playable on BBC Sounds (.scratch/search-improvements/11, unit 1).

## What Changes

- A `tier1` candidate whose RSS feed is empty (`miss_reason=empty_feed`) or missing (`miss_reason=not_found`), played without an `episode_pid`, falls back to the programme's Sounds brand on Tier 3 (`/programmes` JSON brand → latest episode → Tier 2 MediaSelector). A brand-lookup miss fails with `tier_exhausted` listing `tier1` and `tier3`; the browser is not started.
- A pid-specific play (an `episode_pid` is supplied) never falls back: an empty feed stays 422 `tier_exhausted` and a missing feed stays 404 `unknown_entity`, because the brand's latest episode is not the episode that was asked for (cold resume, episode selector).
- Every other Tier 1 failure (`fetch_failed`, `http_error`, `body_read_failed`, `parse_failed`, `no_enclosure`, `unknown_episode`, untyped errors) keeps its current behaviour.
- No response shape changes.

This is a narrow exception to the "no tier fallback" / "definitive not-found does not fall back" premises. The deltas below state it as one ADDED requirement and carve it out of every main-spec requirement that said otherwise:

- `content-resolution`: MODIFIED "Tier ordering by content type" (chosen-candidate scenario), "Fallback behaviour" (not-found scenario), "Brand candidates resolve to a playable episode without a browser" (tier1 exclusion and no-browser on the fallback).
- `content-resolution-service`: MODIFIED "Tier ordering and fallback are owned by the resolver".
- `podcasts`: MODIFIED "Podcast name resolution" (the "no tier fallback by design" sentence and the brand-path scenario).

After `openspec archive`, diff `openspec/specs/` (the CLI replaces MODIFIED requirements wholesale).

## Impact

- `resolver/src/resolver/cascade.ts` (`resolveAudioByCandidate`, new `resolveViaTier3`).
