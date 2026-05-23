## ADDED Requirements

### Requirement: Voice-channel weather turns SHALL dispatch a pre-fetch interstitial

When `dispatch_weather` is invoked on a voice-channel turn (i.e. an audio turn originating from `/listen` / wakeword), the orchestrator SHALL dispatch a short canned interstitial WAV to the satellite *before* invoking `WeatherClient::fetch`, so the user hears acknowledgement within ~1s of the wake-ack rather than after ~9s of silence.

The interstitial SHALL be dispatched via the existing `satellite_client.play_canned(<id>)` seam. The phrase id `weather_fetching` SHALL be baked into `sounds/canned/manifest.toml` under a new `[interstitials]` section with text `"Checking the forecast."` (rendered by the same Piper voice as the rest of the canned manifest).

The interstitial dispatch SHALL be fire-and-forget: failure to reach the satellite, a 404 from an unknown id, or a 503 SHALL log a WARN and SHALL NOT prevent the rest of `dispatch_weather` from running. The full forecast prose plays via the existing `dispatch_confirmation` path some seconds later; the interstitial is acknowledgement noise and is NOT cancelled when the prose arrives.

The interstitial SHALL NOT fire on non-voice channels (`Channel::Say`, `Channel::Whatsapp`). Text-only `/say` callers and WhatsApp inbound callers receive their existing response shape with no satellite audio.

#### Scenario: Voice turn fires the interstitial before fetch

- **WHEN** a wakeword-driven `/listen` turn invokes `dispatch_weather` with any horizon
- **AND** the `OrchestratorContext.channel` is `Channel::Voice`
- **THEN** the orchestrator POSTs `/play-canned/weather_fetching` to the satellite before the open-meteo HTTP request is issued
- **AND** the open-meteo fetch proceeds in the usual way regardless of the interstitial dispatch outcome

#### Scenario: Text-only /say turn does NOT fire the interstitial

- **WHEN** an HTTP `/say` turn invokes `dispatch_weather`
- **AND** the `OrchestratorContext.channel` is `Channel::Say`
- **THEN** the orchestrator SHALL NOT call `play_canned` for the interstitial
- **AND** the satellite receives no audio for this turn
- **AND** the response body still carries the rendered prose verbatim

#### Scenario: WhatsApp inbound does NOT fire the interstitial

- **WHEN** a WhatsApp inbound turn invokes `dispatch_weather`
- **AND** the `OrchestratorContext.channel` is `Channel::Whatsapp`
- **THEN** the orchestrator SHALL NOT call `play_canned`
- **AND** the WhatsApp fan-out via `wa_reply_to` is unchanged

#### Scenario: Satellite 404 on the interstitial does NOT block the forecast

- **WHEN** the satellite returns 404 for `/play-canned/weather_fetching` (id missing from runtime image)
- **THEN** the orchestrator logs a WARN naming the id
- **AND** `WeatherClient::fetch` is still invoked
- **AND** the forecast prose is still dispatched via `dispatch_confirmation`

## MODIFIED Requirements

### Requirement: Forecast is fetched from open-meteo with a 3-second hard timeout

The weather skill SHALL fetch the forecast from the open-meteo public API (`https://api.open-meteo.com/v1/forecast`) configured with `models=meteoswiss_icon_ch2` (MeteoSwiss ICON-CH), `timezone=auto`, and a 3-second HTTP timeout per attempt.

The request shape varies by horizon:

- For `Horizon::Today`: `forecast_days=1`, `current_weather=true`, and `hourly=temperature_2m,precipitation,weather_code,apparent_temperature`. The response SHALL deserialise into a `Forecast` value carrying `current: Some(_)`, `hourly: Some(_)`, and `days` containing one daily entry.
- For `Horizon::Tomorrow`: `forecast_days=2`, `current_weather=true`, and `hourly=temperature_2m,precipitation,weather_code,apparent_temperature`. The skill SHALL slice the hourly array to tomorrow's 24 entries (by date-equality against the location-timezone date of tomorrow) and SHALL keep the daily entry for tomorrow (day index 1).
- For `Horizon::ThisWeek`: `forecast_days=5` only. No hourly block, no `current_weather`. The response deserialises into a `Forecast` with `current: None`, `hourly: None`, and `days` containing five entries.

On a failed first attempt (HTTP transport error, non-2xx response, or timeout), `WeatherClient::fetch` SHALL sleep approximately 300 ms and retry the request exactly once with another 3-second timeout. The success case (first attempt succeeds within 3 s) SHALL NOT incur the backoff or the retry. The total wall-clock budget for `WeatherClient::fetch` in the worst failure case is therefore approximately 6.3 s (3 s + 0.3 s + 3 s).

When both attempts fail, the skill SHALL log a single WARN naming the underlying error chain using the anyhow Debug-style alternate (e.g. `err = ?e.context("open-meteo fetch failed")`) so the full reqwest cause (TLS handshake / DNS / connection reset) is visible, not just the top-level Display. The error template branch then fires as before.

`timezone=auto` is REQUIRED on every request so open-meteo's hourly timestamps and "today/tomorrow" boundaries align with the location's wall clock; the orchestrator relies on this when slicing the hourly array.

The skill SHALL NOT route the open-meteo request through the SOCKS proxy, the resolver, or any UK-egress path. open-meteo is reachable from the root netns directly; no VPN dependency exists.

#### Scenario: Today horizon requests one forecast day with hourly and current_weather

- **WHEN** the weather skill fetches a `Horizon::Today` forecast
- **THEN** the open-meteo request URL contains `forecast_days=1`, `current_weather=true`, and `hourly=temperature_2m,precipitation,weather_code,apparent_temperature`
- **AND** the parsed `Forecast` contains exactly one `DayForecast` entry
- **AND** `Forecast.current` is `Some(_)`
- **AND** `Forecast.hourly` is `Some(_)` and contains 24 entries

#### Scenario: Tomorrow horizon requests two days with hourly, and the hourly is sliced to tomorrow

- **WHEN** the weather skill fetches a `Horizon::Tomorrow` forecast
- **AND** open-meteo returns two day entries `[today, tomorrow]` and 48 hourly entries
- **THEN** the request URL contains `forecast_days=2`, `current_weather=true`, and the hourly parameter
- **AND** the resulting `Forecast.days` has one entry corresponding to tomorrow's date
- **AND** `Forecast.hourly` is `Some(_)` and contains 24 entries all dated tomorrow in the location timezone

#### Scenario: ThisWeek horizon requests five days with NO hourly

- **WHEN** the weather skill fetches a `Horizon::ThisWeek` forecast
- **THEN** the open-meteo request URL contains `forecast_days=5`
- **AND** the URL does NOT contain `current_weather=true`
- **AND** the URL does NOT contain `hourly=`
- **AND** the parsed `Forecast.days` has five entries
- **AND** `Forecast.current` is `None`
- **AND** `Forecast.hourly` is `None`

#### Scenario: open-meteo timeout is hard-capped at 3 seconds per attempt

- **WHEN** an individual open-meteo HTTP attempt exceeds 3 seconds
- **THEN** that attempt's future returns an error
- **AND** the skill does NOT block the user beyond ~6.3 s including the retry

#### Scenario: First-attempt transient failure is masked by the retry

- **WHEN** the first open-meteo HTTP attempt fails (connection reset / 5xx / timeout)
- **AND** the second attempt succeeds within 3 seconds
- **THEN** `WeatherClient::fetch` returns `Ok(Forecast)`
- **AND** the user hears the normal forecast prose
- **AND** no WARN is logged for the masked failure

#### Scenario: Both attempts fail and the error chain is logged

- **WHEN** both open-meteo attempts fail
- **THEN** the skill logs a WARN whose `err` field contains the full anyhow context chain (top-level message plus the underlying reqwest cause)
- **AND** the error-template branch fires as defined in the fetch-failure requirement

### Requirement: Gemma composes spoken prose from the forecast within a 4-second soft timeout

On a successful open-meteo fetch, the weather skill SHALL invoke Gemma via `ollama::chat_text` (POST `/v1/chat/completions` with no `tools` and no `tool_choice`) using a per-horizon system prompt. The call SHALL be wrapped in a 4-second `tokio::time::timeout`.

The skill SHALL select exactly one of three system prompts based on the matched horizon:

- **`Horizon::Today`** uses `WEATHER_PROSE_SYSTEM_TODAY`, which instructs Gemma to tell a short story (two to four sentences) of the weather from now through the rest of today, starting with the current conditions and then describing what's expected through the rest of the day using relative phrasing (`this morning`, `this afternoon`, `this evening`, `overnight`). The user-content payload SHALL include the location name, the current local time as `HH:MM`, the `current_weather` block, and the hourly array sliced from the current hour through end-of-day in the location's timezone.
- **`Horizon::Tomorrow`** uses `WEATHER_PROSE_SYSTEM_TOMORROW`, which instructs Gemma to tell a short story (two to four sentences) of tomorrow's weather across morning, afternoon and evening, using relative phrasing rather than clock times. The user-content payload SHALL include the location name, tomorrow's weekday label, tomorrow's daily aggregates, and tomorrow's 24-hour hourly slice.
- **`Horizon::ThisWeek`** uses `WEATHER_PROSE_SYSTEM_WEEK`, which instructs Gemma to produce one short clause per day for the next five days, naming each weekday, with even taper across all days, one to three sentences total. The user-content payload SHALL include the location name, the weekday label of day 0, and the 5-day daily aggregates only.

All three prompts SHALL share these formatting constraints:

- Use British English
- Mention the location by name
- Avoid markdown, emoji, lists, and quotation marks
- Use "degrees" rather than "°C"
- Round numbers to whole values

The Gemma model id and `keep_alive` configuration used for the prose call SHALL be the same as those used for the tool-selection path, so the prose call does not evict the tool-schema cache and does not require its own keep-alive ping cadence.

When the user asks for `Horizon::Today` after the last hourly forecast slot for the day has passed (the sliced hourly array is empty), `dispatch_weather` SHALL fall through to the `Horizon::Tomorrow` prompt and dataset instead of asking Gemma to compose a story from no future data.

#### Scenario: Successful Gemma prose is spoken verbatim

- **WHEN** the weather skill fetches the forecast and the Gemma prose call returns within 4 seconds with a non-empty content string
- **THEN** the orchestrator dispatches the prose to the satellite via `dispatch_confirmation`
- **AND** the response envelope's `result.spoken` field contains the Gemma-composed sentence verbatim
- **AND** `result.state` is `"ok"`

#### Scenario: The prose call carries no tools

- **WHEN** the weather skill invokes `ollama::chat_text` to compose prose
- **THEN** the outgoing HTTP request body contains no `tools` field and no `tool_choice` field
- **AND** the Gemma response is consumed as `choices[0].message.content`

#### Scenario: Today prose carries current_weather and a from-now hourly slice

- **WHEN** the weather skill composes prose for `Horizon::Today` with `current_weather.time = 15:00` and a 24-hour hourly array
- **THEN** the user-content payload sent to Gemma contains the `current_weather` block
- **AND** the hourly slice in the payload contains only entries with `time >= 15:00` on today's date in the location timezone
- **AND** the `system` message is `WEATHER_PROSE_SYSTEM_TODAY`

#### Scenario: Tomorrow prose carries tomorrow's 24-hour slice and no current_weather

- **WHEN** the weather skill composes prose for `Horizon::Tomorrow`
- **THEN** the user-content payload contains tomorrow's 24-hour hourly slice
- **AND** the user-content payload does NOT include a `current_weather` block
- **AND** the `system` message is `WEATHER_PROSE_SYSTEM_TOMORROW`

#### Scenario: ThisWeek prose carries 5-day daily aggregates only

- **WHEN** the weather skill composes prose for `Horizon::ThisWeek`
- **THEN** the user-content payload contains a 5-entry daily array
- **AND** the user-content payload does NOT include any hourly or current_weather data
- **AND** the `system` message is `WEATHER_PROSE_SYSTEM_WEEK`

#### Scenario: Late-evening Today query falls through to Tomorrow

- **WHEN** the user asks for `Horizon::Today` at 23:45 local time
- **AND** the hourly slice from the current hour through end-of-day is empty (no remaining forecast hours)
- **THEN** the skill composes prose using `WEATHER_PROSE_SYSTEM_TOMORROW`
- **AND** the user-content payload contains tomorrow's 24-hour slice
- **AND** the activation record's `intent.args.horizon` remains `"today"` (the user's stated horizon)
- **AND** the response envelope's `result.horizon` is `"tomorrow"` (the served horizon)

### Requirement: Deterministic English template covers Gemma failures

When the Gemma prose call returns an error or exceeds the 4-second timeout, the weather skill SHALL fall back to a deterministic English template that summarises the same forecast data. The template SHALL be acceptable when spoken aloud (no markdown, no internal commas-of-disambiguation, no abbreviations) and SHALL include the location name and the relevant temperatures rounded to whole degrees.

The template SHALL NOT read the hourly block or `current_weather` — its job is to be intelligible from the daily aggregates alone, so a Gemma timeout never produces an empty or partial response.

Per-horizon template shapes:

- **`Today`**: `"In <location> today, the high is <hi> degrees, low <lo>, with <description>."`
- **`Tomorrow`**: `"Tomorrow in <location>, the high is <hi> degrees, low <lo>, with <description>."`
- **`ThisWeek`**: `"In <location> this week, highs around <X>, lows around <Y>, <rain-clause>."` where `<rain-clause>` is `"with rain on some days"` if any day has `precipitation_mm >= 1.0`, otherwise `"mostly dry"`.

The skill SHALL log a `weather: Gemma prose call failed` or `weather: Gemma prose call timed out` warning before falling back, so the rate of template-fallbacks is observable.

The activation record SHALL still carry `state: "ok"` when the template is used — the user heard a real forecast; the fallback is a quality decision, not an outcome decision.

#### Scenario: Gemma error falls back to the today template

- **WHEN** open-meteo succeeds and Gemma returns a 500
- **THEN** the orchestrator speaks a template sentence of the form `"In <location> today, the high is <hi> degrees, low <lo>, with <description>."`
- **AND** logs `weather: Gemma prose call failed, using template` at WARN
- **AND** the activation record's `result.state` is `"ok"`

#### Scenario: Gemma timeout falls back to the template

- **WHEN** Gemma takes longer than 4 seconds
- **THEN** the orchestrator does not block the user beyond that bound
- **AND** the template sentence is spoken instead
- **AND** the WARN log identifies the timeout case

#### Scenario: This-week template uses the uniform shape

- **WHEN** the template renders a five-day forecast where at least one day has `precipitation_mm >= 1.0`
- **THEN** the rendered sentence has the shape `"In <location> this week, highs around <X>, lows around <Y>, with rain on some days."`
- **AND** does NOT use the `"mostly dry"` clause

#### Scenario: This-week template uses the dry clause when all days are dry

- **WHEN** the template renders a five-day forecast where every day has `precipitation_mm < 1.0`
- **THEN** the rendered sentence ends with `"mostly dry."`
- **AND** does NOT use the `"with rain on some days"` clause

#### Scenario: Template ignores hourly and current_weather

- **WHEN** the template renders any horizon's prose
- **THEN** the rendered sentence does NOT depend on `Forecast.hourly` or `Forecast.current`
- **AND** is well-defined even when those fields are `None`
