## Why

"Play the world at one" misses the catalog probe and falls to the picker, which mis-routes it to live radio: the probe scores only the podcast directory, and `b006qptc` lives only in the programmes index ("World War One" wins at 0.667). Same scorer, different corpora (.scratch/search-improvements/11, unit 2; decisions 2026-11-11 and 2026-11-14).

## What Changes

- `GET /catalog/match` scores the programmes index as well as the directory (separately, never merged; best of both; an equal score goes to the directory) and adds `source: "directory" | "programmes_index"` to a hit.
- A confident hit (single 0.9 threshold, unchanged) from either corpus means "BBC on-demand programme" (sounds-programmes-index task 4.7). Routing on a hit is unchanged: `BbcSkill` on-demand by title.
- `orch.catalog_probe` records `attrs.source`.
- A bare stepping phrase ("play the next episode") skips the probe in every playback state; losing the programme "The Next Episode" by that bare name is accepted (Maz, 2026-11-14).
- The Spotify elimination default stays OFF; a turn that misses the probe is unchanged.

## Impact

- `resolver/src/mergedSearch.ts` (`catalogMatch`), `contracts/resolver/catalog-match/*` (new).
- `crates/radiobox-orchestrator/src/resolve/catalog_probe.rs`, `skills/mod.rs` (phase 1.5 guard + span attr).
- Specs: `content-resolution-service`, `skill-routing`, `latency-observability` (MODIFIED).
