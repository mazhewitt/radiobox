## Why

`.scratch/weather-non-swiss-location/01`: every weather query for a location outside Switzerland speaks the error template. The fetch pins `models=meteoswiss_icon_ch2`, whose domain is Switzerland and the Alps, and open-meteo answers `400 {"reason":"No data is available for this location"}` elsewhere (Pi turn `0d9ab139…`, Madrid, 2026-10-23). The same request without `models=` returns a normal, un-suffixed daily block.

## What Changes

- Keep ICON-CH2 as the first request (it is the better model at home).
- On a 400 whose `reason` is open-meteo's no-data message, re-request once with the `models` parameter dropped entirely and serve that forecast. No bounding box: open-meteo's 400 is the domain test.
- The no-data 400 skips the same-URL 300 ms retry; the unpinned request gets the normal retry-once policy. A no-data 400 on the pinned retry (after a transient first failure) also falls back, so the out-of-domain worst case is ~12.6 s.
- Out-of-domain coordinates (2 dp) are remembered in process, so later fetches — including the late-evening Today→Tomorrow refetch in the same turn — skip the doomed pinned request.
- Every other failure keeps today's behaviour (retry once, then the error template).

## Impact

- `crates/radiobox-orchestrator/src/weather_client.rs` (+ tests). Orchestrator-only; no resolver or satellite change.
