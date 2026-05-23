## Why

The weather skill shipped in Phase 2 and is in daily use on the Pi and UTM mirror. Four friction points have surfaced from manual validation: (a) end-to-end latency is ~15s with no audible feedback between wake-ack and the forecast, so the user can't tell whether the system heard them; (b) a single open-meteo hiccup produces a spurious "I couldn't reach the weather service" because there is no retry layer above `WeatherClient::fetch`; (c) the `Today` and `Tomorrow` summaries are a single high/low/precip sentence and miss the intraday progression ("currently overcast, rain arriving this afternoon, clearing by evening") the user actually wants; (d) the `ThisWeek` summary collapses 5 days into one sentence and misses the per-day shape ("Monday rainy and 12, Tuesday clearing, Friday warm at 18"). None of these are capability changes — they're polish on the existing skill — and they share enough surface (one file, the dispatch path, the prose prompts, the open-meteo fetch shape) to ship as one change.

## What Changes

- **Pre-fetch interstitial**: `dispatch_weather` SHALL dispatch a short canned WAV ("Checking the forecast.") via the satellite `POST /play-canned/<id>` seam **before** invoking `WeatherClient::fetch`. The interstitial fires only on audio-channel turns (wakeword-driven) and never on `/say` text turns. The full forecast prose plays via the existing `dispatch_confirmation` path some seconds later.
- **Single-retry-with-backoff inside `WeatherClient::fetch`**: on a failed first attempt, sleep 300 ms and retry once with another 3s timeout. Total wall-clock for the failure case becomes ~6.3s; the happy path is unchanged.
- **Full anyhow chain in WARN logs**: the `weather: open-meteo fetch failed` log SHALL include the full error chain via `?e.context(...)` so future investigations can see DNS / TLS / connection-reset causes.
- **Hourly fetch for `Today` and `Tomorrow`**: `WeatherClient::fetch` SHALL request open-meteo's `hourly` block (temperature, precipitation, weather code, apparent temperature) plus `current_weather=true` when the horizon is `Today` or `Tomorrow`. `ThisWeek` continues to fetch the 5-day daily block only.
- **Per-horizon prose prompts (story shape)**: three distinct system prompts replace the single `WEATHER_PROSE_SYSTEM`:
  - **`Today`**: tells a story from *now* through the rest of the day, using relative phrasing ("this afternoon / this evening / overnight") rather than clock times. The orchestrator passes the local wall-clock time so Gemma can anchor the narrative on "from now".
  - **`Tomorrow`**: tells a whole-day story morning → afternoon → evening using relative phrasing.
  - **`ThisWeek`**: produces one short clause per day for all five days, even taper, naming each weekday.
- **Simpler deterministic template** per horizon: each horizon falls back to a single deterministic sentence based on the data already in `Forecast` (no hourly dependency, no grouping logic). The template is Plan B for Gemma-failure cases; the daily UX is shaped by the prose prompts.

Out of scope (explicitly): per-query location override ("weather in Flims"), client-side forecast caching, streaming TTS, severe-weather alerts, clock-time phrasing ("rain arriving at 4pm" instead of "this afternoon").

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `weather-forecast`: adds a pre-fetch interstitial requirement; extends the fetch shape to include open-meteo's `hourly` block and `current_weather` for `Today` and `Tomorrow`; relaxes the fetch path to permit one retry with backoff; replaces the single prose-prompt requirement with per-horizon prompts that produce intraday stories for Today/Tomorrow and an even per-day taper for ThisWeek; simplifies the deterministic template.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/skills/weather.rs` (dispatch flow, three per-horizon prose prompts, simplified per-horizon template), `WeatherClient::fetch` (hourly block + current_weather request shape, retry layer, new fields on `Forecast`).
- **Canned-WAV manifest**: a new entry `weather_fetching = "Checking the forecast."` in `sounds/canned/manifest.toml` and a baked WAV at `sounds/canned/weather_fetching.wav` (see [project_followup_canned_confirm_shortcircuit](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_canned_confirm_shortcircuit.md)).
- **Tests**: existing `weather.rs` test surface; the §4 fetch-timeout test bound becomes ~6.8s in the retry case (or stays ignored). New tests cover hourly deserialisation, per-horizon prompt selection, and Channel-gated interstitial dispatch.
- **No changes** to: Gemma tool schema (`weather_query` signature unchanged), voice system prompt (no new examples), eval corpus (utterances unchanged; only response shape varies), preferences schema, geocoder.
- **Deployment target**: Pi (production) and UTM (dev mirror) — both pick up the orchestrator container and the satellite canned-WAV addition. No VM-side change.
- **Phase**: Phase 3 follow-up polish on a Phase 2 skill.
