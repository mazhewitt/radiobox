# Weather for any location outside Switzerland fails: the pinned ICON-CH2 model has no data there

Status: code landed 2026-10-27 — open until deployed to the Pi and a non-Swiss query is heard (openspec/changes/weather-non-swiss-model-fallback task 1.5)
Priority: medium (every non-Swiss weather query answers with the error template)
Reported: 2026-10-27
Reporter: Claude (14-day Pi log review with Maz)

## What happened

Turn `0d9ab139-e9fa-4c9d-8fc0-0167db0a44c0`, 2026-10-23 11:42 UTC (Pi). Clip
ground truth (whisper-large): "Hey Jarvis, what's the weather like in Madrid
this week?". Routing and intent were correct; the fetch failed:

```
WARN skills::weather::dispatch: weather: open-meteo fetch failed
  err=open-meteo returned 400 Bad Request: {"error":true,"reason":"No data is available for this location"}
  horizon="this_week" location=Madrid
```

## Cause

`crates/radiobox-orchestrator/src/weather_client.rs` `build_url` pins
`models=meteoswiss_icon_ch2`, a regional model whose domain is Switzerland and
the Alps. Outside it Open-Meteo answers 400. Reproduced 2026-10-27:

- `…/v1/forecast?latitude=40.4165&longitude=-3.7026&daily=temperature_2m_max&models=meteoswiss_icon_ch2&forecast_days=5&timezone=auto` → 400 "No data is available for this location"
- same URL without `models=` → 200, full daily block (single unpinned model → unsuffixed field names, same shape we parse today)

Related: archived `weather-icon-ch2-horizon-null/01` fixed the same pin's
~120 h horizon and listed "fall back to the unpinned model" as a follow-up.

## Fix

Keep ICON-CH2 for Swiss locations (it is the better model at home). When the
pinned request answers 400 with Open-Meteo's "No data is available for this
location" reason, retry once without `models=` and use that forecast. Any
other failure keeps today's behaviour (error template). Do not add a bounding
box — Open-Meteo's own 400 is the domain test, so the rule cannot drift from
the model's real coverage.

Mind the module-level comment in `weather_client.rs` about multi-model
`models=a,b` returning suffixed columns — the fallback must drop the
parameter entirely, not list two models.

## Tests

- Mock open-meteo (see `skills/weather/channel_mocks.rs`): pinned request →
  400 no-data body, unpinned request → valid body ⇒ forecast is served and
  spoken; exactly two requests, second has no `models=`.
- Pinned request → 400 with a different reason, or 500 ⇒ no retry, error
  template (pins current behaviour).
- Swiss happy path unchanged: one request, `models=meteoswiss_icon_ch2`.

## Comments

**2026-10-27 — scratch-loop (opus-implementer, one critic-driven retry).**
Promoted to `openspec/changes/weather-non-swiss-model-fallback/` because the
main spec required `models=meteoswiss_icon_ch2` (MODIFIED requirement copies the
whole current requirement + all scenarios; critic diffed it — nothing dropped).
Archive after the prod check, and diff `openspec/specs/` after archiving.

- `weather_client.rs`: a 400 whose JSON `reason` contains "No data is available
  for this location" (from either pinned attempt) is `OutsideModelDomain`; it
  skips the same-URL retry and refetches with the pinned URL minus
  `&models=meteoswiss_icon_ch2` (normal retry-once). INFO log
  `weather: location outside ICON-CH2 domain; using open-meteo default model`.
  Other failures unchanged. Swiss URLs char-identical to before (critic compiled
  old vs new `format!` for all horizons).
- In-process memo (`outside_domain`, lat/lon rounded to 2 dp): a known
  out-of-domain coordinate goes straight to the unpinned URL, so the
  late-evening "today" refetch and repeat queries don't pay the doomed call.
- Worst case: ~6.3 s Swiss/memoised; ~12.6 s for a newly-seen out-of-domain
  location with a transient blip on top (stated in the delta).
- Verified against the real API 2026-10-27: unpinned Madrid Today/Tomorrow/
  ThisWeek → unsuffixed daily keys, 1/2/5 days, no nulls, hourly 24/48/0.
- Tests in `weather_client_retry_tests.rs` (+ two existing retry tests moved there
  to keep `weather_client.rs` under its size budget) and a dispatch-level
  Madrid test in `location_override_tests.rs`. Mutation-tested M1–M11 plus
  memoise-on-success (`swiss_coordinates_are_never_memoised` RED). `make test-local` green.

Follow-ups noted by the critic (not done):
- `skills/weather/clock.rs` compares the Zurich wall clock with open-meteo's
  `timezone=auto` timestamps; far-timezone locations (Tokyo, New York) are now
  reachable, so the late-evening "today" fall-through can misfire there.
- A 200 with all-null days near the ICON-CH2 domain edge would still error
  ("no daily entries") rather than fall back — unproven, deliberately out of scope.
