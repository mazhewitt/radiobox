# Weather "this week" fails: ICON-CH2 pads days past its horizon with null

Status: done (fix implemented 2026-09-17; deployed to Pi 2026-09-19)

## Symptom

"What's the weather like in Flims this week?" → spoken weather fallback.
Loki 2026-09-17 13:18 (twice):
`weather: open-meteo fetch failed err=decoding open-meteo response: invalid type: null, expected f64 at line 1 column 454 horizon="this_week" location=Flims`

## Cause

`WeatherClient::build_url` pins `models=meteoswiss_icon_ch2` and asks
`forecast_days=5` for ThisWeek. ICON-CH2 only runs ~120 h ahead, so once the
current model run is a few hours old the fifth day comes back as `null` in
every daily field (reproduced 2026-09-17 15:21 CEST: day 5 of 5 null; 1- and
2-day requests fine; the unpinned default model returns 7 full days).
`OpenMeteoDaily` declared `Vec<f64>`, so serde rejected the whole body.
"Today" and "tomorrow" are unaffected. The failure is time-of-day dependent,
which is why "this week" sometimes worked (e.g. 2026-09-15 20:14).

Unrelated: 2026-09-16 19:49 weather `voice.intent ok:false` was the garbled
transcript "it's dalton" misrouted to weather by the classifier — not this bug.

## Fix (this change)

`weather_client.rs`: daily arrays deserialize as `Vec<Option<_>>`; a day with
any null is dropped before the length/emptiness checks (all-null still errors
"no daily entries"); the Tomorrow `remove(0)` guards against a dropped today.
Tests: `this_week_drops_days_the_model_horizon_left_null`,
`a_partially_null_day_is_skipped_not_fatal`, `all_days_null_is_an_error`.

## Follow-ups

- "This week" now speaks 4 days when CH2 is short. If 5 is wanted, request
  `forecast_days=6` (harmless with the null-drop) or fall back to the
  unpinned model for ThisWeek.
