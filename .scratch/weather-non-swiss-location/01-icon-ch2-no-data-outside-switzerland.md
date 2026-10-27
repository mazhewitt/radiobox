# Weather for any location outside Switzerland fails: the pinned ICON-CH2 model has no data there

Status: ready-for-agent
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
