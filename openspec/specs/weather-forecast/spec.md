# weather-forecast Specification

## Purpose
TBD - created by archiving change weather-skill. Update Purpose after archive.
## Requirements
### Requirement: Weather queries are routed via the `weather_query` Gemma tool

Weather queries SHALL be routed through Gemma's tool-selection surface — `weather_query(horizon: "today" | "tomorrow" | "this_week", location?: string, heard_text)` — and dispatched by [`skills::weather::dispatch::dispatch_weather`](../../../crates/radiobox-orchestrator/src/skills/weather/dispatch.rs). There SHALL NOT be a closed-vocab regex pre-empt for weather phrasings; the LLM tool-selection path is the only route.

The Gemma tool schema (in [`radiobox-common::tool_schemas`](../../../crates/radiobox-common/src/tool_schemas.rs)) SHALL include `weather_query` with `horizon` constrained to the enum `["today", "tomorrow", "this_week"]` and `location` as an OPTIONAL string field. The schema description for `location` SHALL instruct the model to omit the field when the user does not name a place; both the aggregator's `WEATHER_PROMPT_FRAGMENT` and the picker-scoped `WEATHER_SCOPED_SYSTEM_PROMPT` SHALL carry at least one named-location example and at least one no-location example.

The voice system prompt SHALL list weather alongside the other supported tools, with examples mapping common phrasings to the three horizons (with and without named locations), and SHALL NOT carve weather out as a refused topic.

When Gemma emits a `weather_query` tool call, the voice pipeline SHALL produce a `Command::WeatherQuery { horizon, location, heard_text }` value, the `resolve` step SHALL pass it through as `ResolvedPlayable::WeatherQuery { horizon, location }`, and the orchestrator's LLM-fallthrough dispatch SHALL route it to `weather::dispatch_weather`. The `location` field SHALL be `Option<String>` end-to-end; absent in the tool call means `None` in the typed command.

The matched horizon SHALL be recorded in the activation record's `intent.args.horizon` field as one of the literal strings `"today"`, `"tomorrow"`, or `"this_week"`. When `location` is present in the tool call, `intent.args.location` SHALL be the user-supplied string (verbatim); when absent, `intent.args.location` SHALL carry the household default location name that was served (the `location` of the outcome's `activation_args`).

#### Scenario: "What's the weather" routes to weather_query(today) with no location

- **WHEN** the user says "Hey Jarvis, what's the weather"
- **AND** the wake-phrase strip yields `"what's the weather"`
- **THEN** Gemma emits a tool call `weather_query(horizon="today")` with no `location` field
- **AND** the orchestrator dispatches via `weather::dispatch_weather`
- **AND** the activation record's `intent.skill` is `"weather"`
- **AND** `intent.via` is `"llm"`
- **AND** `intent.command` is `"weather_query"`
- **AND** `intent.args.horizon` is `"today"`
- **AND** `intent.args.location` is the household default location name (e.g. `"Küsnacht"`), the served location recorded from the outcome's `activation_args`

#### Scenario: "Is it going to rain tomorrow" routes to weather_query(tomorrow)

- **WHEN** the user says "is it going to rain tomorrow"
- **THEN** Gemma emits `weather_query(horizon="tomorrow")` with no `location` field
- **AND** the activation record's `intent.args.horizon` is `"tomorrow"`

#### Scenario: "What's the forecast for the week" routes to weather_query(this_week)

- **WHEN** the user says "what's the forecast for this week"
- **THEN** Gemma emits `weather_query(horizon="this_week")` with no `location` field
- **AND** the activation record's `intent.args.horizon` is `"this_week"`

#### Scenario: "What's the weather in Flims" routes to weather_query(today, location=Flims)

- **WHEN** the user says "what's the weather in Flims"
- **THEN** Gemma emits a tool call `weather_query(horizon="today", location="Flims")`
- **AND** the orchestrator dispatches via `weather::dispatch_weather`
- **AND** the activation record's `intent.args.horizon` is `"today"`
- **AND** the activation record's `intent.args.location` is `"Flims"`

#### Scenario: "Is it raining in Lugano tomorrow" routes to weather_query(tomorrow, location=Lugano)

- **WHEN** the user says "is it raining in Lugano tomorrow"
- **THEN** Gemma emits `weather_query(horizon="tomorrow", location="Lugano")`
- **AND** the activation record's `intent.args.horizon` is `"tomorrow"`
- **AND** the activation record's `intent.args.location` is `"Lugano"`

#### Scenario: "Weather here" does not populate location

- **WHEN** the user says "what's the weather here" or "weather in town"
- **THEN** Gemma SHALL emit `weather_query(horizon="today")` with no `location` field
- **AND** the orchestrator serves the household default location
- **AND** the activation record's `intent.args.location` is the household default location name (e.g. `"Küsnacht"`), not a user-supplied string

#### Scenario: Non-weather utterances do not invoke `weather_query`

- **WHEN** the user says "play radio 4" / "stop everything" / "set a five minute timer" / "add bread to the shopping list" / "what's playing" / "pause"
- **THEN** Gemma SHALL emit the appropriate non-weather tool call (`play_live_radio`, `stop_everything`, `start_timer`, `add_to_shopping_list`, `now_playing`, `playback_control` respectively)
- **AND** `weather::dispatch_weather` SHALL NOT be invoked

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

On a successful open-meteo fetch, the weather skill SHALL invoke Gemma via `ollama::chat_text` (POST Ollama's native `/api/chat` with `think: false`, and no `tools` and no `tool_choice`) using a per-horizon system prompt. The call SHALL be wrapped in a 4-second `tokio::time::timeout`.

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
- **THEN** the outgoing request is a POST to Ollama's native `/api/chat` endpoint
- **AND** the request body contains no `tools` field and no `tool_choice` field
- **AND** the request body sets `think: false`
- **AND** the Gemma response is consumed as `message.content`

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
- **`ThisWeek`**: `"In <location> this week, highs around <X> degrees, lows around <Y>, <rain-clause>."` where `<rain-clause>` is `"with rain on some days"` if any day has `precipitation_mm >= 1.0`, otherwise `"mostly dry"`.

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
- **THEN** the rendered sentence has the shape `"In <location> this week, highs around <X> degrees, lows around <Y>, with rain on some days."`
- **AND** does NOT use the `"mostly dry"` clause

#### Scenario: This-week template uses the dry clause when all days are dry

- **WHEN** the template renders a five-day forecast where every day has `precipitation_mm < 1.0`
- **THEN** the rendered sentence ends with `"mostly dry."`
- **AND** does NOT use the `"with rain on some days"` clause

#### Scenario: Template ignores hourly and current_weather

- **WHEN** the template renders any horizon's prose
- **THEN** the rendered sentence does NOT depend on `Forecast.hourly` or `Forecast.current`
- **AND** is well-defined even when those fields are `None`

### Requirement: Fetch failure speaks an error template, not silence

When the open-meteo fetch fails — timeout, non-2xx response, or a malformed body — the weather skill SHALL dispatch a deterministic error template to the satellite (`"I couldn't reach the weather service for <location> just now."`) so the user always hears a response. The skill SHALL NOT invoke Gemma in this branch — the LLM has no data to summarise and inviting it to fill in a forecast would risk hallucination.

The activation record SHALL carry `state: "fetch_failed"` and SHALL include the underlying error message in a separate `error` field, so downstream tooling can distinguish fetch failures from successful (possibly templated) responses.

#### Scenario: Unreachable open-meteo speaks the error template

- **WHEN** the open-meteo HTTP request fails (connection refused, DNS failure, timeout)
- **THEN** the orchestrator speaks `"I couldn't reach the weather service for <location> just now."`
- **AND** does NOT invoke Gemma for prose composition
- **AND** the response envelope's `result.state` is `"fetch_failed"`
- **AND** `result.error` carries a short non-empty string

#### Scenario: open-meteo 5xx is treated as fetch failure

- **WHEN** open-meteo returns HTTP 500
- **THEN** the skill speaks the error template
- **AND** the activation record reflects `state: "fetch_failed"`

### Requirement: Default location lives in a versioned preferences JSON file

The orchestrator SHALL load user preferences from a JSON file at `$RADIOBOX_PREFERENCES_PATH` at startup, defaulting to `/var/lib/radiobox/preferences.json` when the env var is unset. The file SHALL conform to the schema:

```json
{
  "version": 1,
  "weather": {
    "location": { "name": "Küsnacht", "lat": 47.31805, "lon": 8.58401 },
    "geocode_country_bias": ["CH", "DE", "IT", "FR", "AT"]
  }
}
```

The `geocode_country_bias` field is OPTIONAL; if absent, the orchestrator SHALL apply the baked default `["CH", "DE", "IT", "FR", "AT"]`. The field SHALL be an array of ISO-3166-1 alpha2 country codes (case-insensitive on read; normalised to uppercase in memory). An empty array SHALL disable bias (equivalent to "always pick `results[0]`").

A missing file SHALL be treated as "operator hasn't configured anything yet" — the orchestrator SHALL log an INFO and use the baked default (Küsnacht ZH with the default bias list). A malformed file (invalid JSON, missing required fields, deserialisation error) SHALL be treated as recoverable — the orchestrator SHALL log a WARN identifying the file path and the parse error, then use the baked default. The orchestrator SHALL NOT crash on a bad preferences file.

The preferences SHALL be loaded once at server startup and wrapped in an `Arc<Preferences>` shared with the skills that need it. Hot-reload is out of scope; an operator changing the file SHALL restart the orchestrator to pick up the new values.

The schema field `version` SHALL be the literal integer `1` for the schema described here. Future schema growth SHALL bump the version; consumers MAY treat unknown versions conservatively (fall back to defaults plus a WARN) rather than reject.

#### Scenario: Missing preferences file uses Küsnacht defaults and default bias list

- **WHEN** the orchestrator starts and `$RADIOBOX_PREFERENCES_PATH` points to a non-existent file
- **THEN** the loaded `Preferences` equals `Preferences::default()`
- **AND** the default location's name is `"Küsnacht"`
- **AND** the default coordinates are `(47.31805, 8.58401)`
- **AND** the `geocode_country_bias` is `["CH", "DE", "IT", "FR", "AT"]`
- **AND** the orchestrator logs an INFO indicating the preferences file was not found

#### Scenario: Valid preferences file overrides the default

- **WHEN** the preferences file contains a valid `version: 1` document with a different location
- **THEN** the loaded `Preferences` carries the file's location verbatim
- **AND** the weather skill fetches forecasts for that location's lat/lon

#### Scenario: Bias list absent in preferences file falls back to the baked default

- **WHEN** the preferences file contains a valid `version: 1` document with a `weather.location` block but no `weather.geocode_country_bias` field
- **THEN** the loaded `Preferences.weather.geocode_country_bias` equals `["CH", "DE", "IT", "FR", "AT"]`

#### Scenario: Bias list explicitly set to empty disables country bias

- **WHEN** the preferences file sets `weather.geocode_country_bias` to `[]`
- **THEN** the geocoder SHALL pick `results[0]` for every query (no bias preference)

#### Scenario: Malformed preferences file falls back to defaults with a warning

- **WHEN** the preferences file contains invalid JSON (e.g. `{not json`)
- **THEN** the loaded `Preferences` equals `Preferences::default()`
- **AND** the orchestrator logs a WARN including the file path and the parse error
- **AND** the orchestrator continues to start successfully

#### Scenario: Partially-populated preferences file falls back to defaults

- **WHEN** the preferences file is valid JSON but missing the required `weather.location` block (e.g. `{"version": 1}`)
- **THEN** deserialisation fails
- **AND** the orchestrator falls back to `Preferences::default()` with a WARN

### Requirement: Weather responses use the existing confirmation dispatch seam

The weather skill SHALL deliver its spoken response by calling `dispatch_confirmation` directly with the rendered prose (Gemma-composed or template). The returned `SkillOutcome` SHALL set `confirmation: None` so the router does not double-speak.

Resume policy after the weather response SHALL be governed by the orchestrator's `PlaybackIntent` state machine (see `audio-duck-on-wake`): when `/listening/start` ducked a previously-playing provider, end-of-listen resumes via the provider-appropriate API; when the state is `UserStopped` (the user said "stop" earlier), no resume fires. The weather skill itself does not carry a per-skill `should_unpause_after` flag — that field was removed by the `playback-intent-state-machine` change.

Because weather responses are variable-length prose, no canned-WAV short-circuit applies — every weather response renders through Piper TTS. This SHALL NOT require any change to the spoken-response capability; weather is handled by the existing Piper-fallback branch.

#### Scenario: Skill speaks via dispatch_confirmation and returns confirmation: None

- **WHEN** the weather skill produces prose (Gemma-composed or template)
- **THEN** it calls `dispatch_confirmation` with the prose
- **AND** the returned `SkillOutcome.confirmation` is `None`
- **AND** the router does not invoke a second TTS render

#### Scenario: Radio resumes after the weather response when playback was ducked

- **WHEN** `/listening/start` ducked a previously-playing provider before the weather turn
- **AND** the weather skill returns a `SkillOutcome` after speaking
- **THEN** the orchestrator's end-of-listen path resumes playback via the provider-appropriate API
- **AND** `PlaybackIntent` transitions to `Playing`

#### Scenario: Radio stays stopped after the weather response when user previously stopped

- **WHEN** the user said "Jarvis, stop" on a prior turn (`PlaybackIntent == UserStopped`)
- **AND** the user then asks "what's the weather"
- **THEN** end-of-listen sees `UserStopped` and does NOT resume
- **AND** audio remains stopped after the weather TTS finishes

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

### Requirement: Per-query location names are resolved via the open-meteo geocoder

When a `weather_query` tool call carries a non-empty `location` string, the orchestrator SHALL resolve it to coordinates and a canonical name by calling the open-meteo geocoding API at `https://geocoding-api.open-meteo.com/v1/search` with `name=<location>&count=5&language=en`. The base URL SHALL be overridable for tests via the `OPEN_METEO_GEOCODING_BASE_URL` environment variable (mirroring the existing `OPEN_METEO_BASE_URL` test seam).

The geocoder SHALL use a 1-second HTTP timeout per attempt with one retry after a 300 ms sleep, matching the pattern in `WeatherClient::fetch`. The geocoder SHALL NOT route through the SOCKS proxy or the resolver; open-meteo is reachable from the root netns.

The geocoder SHALL maintain an in-memory cache keyed by the location name lowercased and trimmed. Cache values SHALL be `Option<GeocodeHit>` so that "no such place" results are negatively cached for the process lifetime. The cache SHALL be pre-seeded at construction with the household default location so default-location queries never incur a geocoder fetch.

#### Scenario: Cached location skips the network call

- **WHEN** the geocoder has previously resolved `"Lugano"` to `(46.0037, 8.9511, "Lugano")`
- **AND** a new query for `location="lugano"` arrives
- **THEN** the geocoder returns the cached hit without making an HTTP request
- **AND** the cache lookup is case-insensitive (the key is lowercased)

#### Scenario: Default location is pre-seeded into the geocoder cache

- **WHEN** the orchestrator constructs the `Geocoder` with preferences containing `location.name = "Küsnacht"` and `location.lat = 47.31805, location.lon = 8.58401`
- **THEN** the cache contains an entry for `"küsnacht"` mapping to `(47.31805, 8.58401, "Küsnacht")`
- **AND** a `weather_query(location="Küsnacht")` SHALL NOT issue a geocoder HTTP request

#### Scenario: Geocoder first-attempt transient failure is masked by the retry

- **WHEN** the first geocoder HTTP attempt fails (5xx / connection reset / timeout)
- **AND** the second attempt succeeds within 1 second
- **THEN** `Geocoder::resolve` returns `Ok(Some(hit))`

### Requirement: Country bias with global fallback governs result selection

When the geocoder receives multiple candidate results, it SHALL prefer the first result whose `country_code` matches an entry in `preferences.weather.geocode_country_bias` (case-insensitive comparison). When no result matches the bias list, the geocoder SHALL fall back to `results[0]` (open-meteo's population-ranked top result). When the bias list is empty, the geocoder SHALL always pick `results[0]`.

The resolved hit SHALL carry `(latitude, longitude, canonical_name)` taken from the selected result's `latitude`, `longitude`, and `name` fields. The `canonical_name` SHALL be used in spoken prose (via `Forecast.location_name`), NOT the user's spoken string.

#### Scenario: Bias hit wins over a higher-ranked global result

- **WHEN** `geocode_country_bias = ["CH","DE","IT","FR","AT"]`
- **AND** the geocoder query for `"Flims"` returns results `[{name: "Flims", country_code: "CH"}, {name: "Flimston", country_code: "GB"}]`
- **THEN** `Geocoder::resolve` returns the CH result

#### Scenario: Global fallback when no result is in the bias list

- **WHEN** `geocode_country_bias = ["CH","DE","IT","FR","AT"]`
- **AND** the geocoder query for `"London"` returns `[{name: "London", country_code: "GB", population: 9_000_000}, ...]`
- **THEN** `Geocoder::resolve` returns the GB result (the population-ranked top result)
- **AND** spoken prose says "in London ..." not "I couldn't find London"

#### Scenario: Global fallback for "New York"

- **WHEN** `geocode_country_bias = ["CH","DE","IT","FR","AT"]`
- **AND** the geocoder query for `"New York"` returns results with `country_code` values including `["US", "GB", "JM"]` but not in the bias list
- **THEN** `Geocoder::resolve` returns `results[0]` (New York, US)

#### Scenario: Empty bias list disables preference

- **WHEN** `geocode_country_bias = []`
- **AND** the geocoder query for `"Springfield"` returns `[{country_code: "US", population: 170_000}, {country_code: "US", population: 154_000}, ...]`
- **THEN** `Geocoder::resolve` returns `results[0]` regardless of country

#### Scenario: Canonical name corrects ASR mistranscriptions in prose

- **WHEN** the geocoder query for `"Loogarno"` returns `[{name: "Lugano", country_code: "CH"}]` via fuzzy match
- **AND** the result is in the bias list
- **THEN** `Forecast.location_name` is `"Lugano"` (canonical), NOT `"Loogarno"` (user's spoken string)
- **AND** the spoken prose contains `"Lugano"`

### Requirement: Geocode failure speaks "I couldn't find <name>" and records the failure

When the geocoder cannot resolve a non-empty `location` (empty results, all-failure HTTP responses, or timeout exhaustion), the orchestrator SHALL speak the deterministic template `"I couldn't find <name>."` using the user's spoken string in `<name>`. The string SHALL be dispatched via the same `dispatch_confirmation` seam as the success path on the Voice channel; `/say` and WhatsApp channels receive the string in their response body. The orchestrator SHALL NOT fall back to the household default location on geocode failure.

The outcome envelope SHALL set:

- `result.state = "geocode_failed"`
- `result.location_requested = "<name>"` (the user-supplied string)
- `result.spoken = "I couldn't find <name>."`
- `activation_args.location` is omitted (the user-supplied string is captured in `result.location_requested`, and `intent.args.location` already carries the verbatim user string).

The orchestrator SHALL log a WARN naming the underlying error chain (HTTP / timeout cause) using the anyhow alternate-Display format so log shippers see DNS / TLS / connection-reset causes.

#### Scenario: Empty geocoder results speak the not-found template

- **WHEN** `weather_query(location="Tweedlebumph")` is dispatched
- **AND** the geocoder returns `results: []`
- **THEN** the spoken response is `"I couldn't find Tweedlebumph."`
- **AND** the open-meteo forecast endpoint is NOT called
- **AND** `result.state` is `"geocode_failed"`
- **AND** `result.location_requested` is `"Tweedlebumph"`

#### Scenario: Two consecutive HTTP failures speak the not-found template

- **WHEN** `weather_query(location="Lugano")` is dispatched
- **AND** the geocoder's first attempt returns 503
- **AND** the geocoder's retry attempt also returns 503
- **THEN** the spoken response is `"I couldn't find Lugano."`
- **AND** the open-meteo forecast endpoint is NOT called
- **AND** the orchestrator logs a WARN containing the geocoder error chain

#### Scenario: Geocode failure does NOT fall back to the default location

- **WHEN** `weather_query(location="Tweedlebumph")` is dispatched
- **AND** the geocoder fails to resolve the name
- **THEN** the orchestrator SHALL NOT serve the household default forecast
- **AND** the response SHALL NOT mention Küsnacht

### Requirement: Geocode runs in parallel with the voice-channel interstitial

On the Voice channel, when a `weather_query` tool call carries a `location` field, the orchestrator SHALL dispatch the `weather_fetching` interstitial AND the geocoder lookup concurrently, then await both before issuing the open-meteo forecast fetch. The interstitial SHALL NOT block the geocoder, and the geocoder SHALL NOT block the interstitial.

On the `/say` and WhatsApp channels, no interstitial fires; the geocoder runs serially before the forecast fetch.

When `location` is absent (default-location path), no geocoder lookup runs; behaviour is unchanged from before this capability.

#### Scenario: Voice-channel location dispatch overlaps interstitial and geocode

- **WHEN** a Voice-channel `weather_query(location="Flims")` is dispatched
- **AND** the satellite's `/play-canned/weather_fetching` and the geocoder are both reachable
- **THEN** both calls are issued concurrently (overlap on the wire)
- **AND** the open-meteo forecast fetch begins only after both have completed

#### Scenario: Say-channel skips the interstitial; geocode runs serially

- **WHEN** a `/say` `weather_query(location="Flims")` is dispatched
- **THEN** no satellite `/play-canned/...` call is issued
- **AND** the geocoder runs serially before the open-meteo forecast fetch

### Requirement: Outcome envelope records the served canonical location

On successful per-query location override, the `SkillOutcome.result` JSON SHALL set:

- `location` — the canonical name from the geocoder (e.g. `"Lugano"`)
- `state = "ok"`
- `horizon` — the served horizon (subject to the existing late-evening fall-through rule)

The `SkillOutcome.activation_args` SHALL set:

- `horizon` — the user-requested horizon
- `location` — the canonical served name

For default-location queries (no `location` in the tool call), the envelope retains the existing shape with `result.location` set to the household default name (e.g. `"Küsnacht"`).

#### Scenario: Successful per-query override records canonical name

- **WHEN** `weather_query(horizon="today", location="Lugano")` succeeds
- **THEN** `result.location` is `"Lugano"` (canonical from geocoder)
- **AND** `activation_args.location` is `"Lugano"`
- **AND** `activation_args.horizon` is `"today"`

#### Scenario: Default-location query envelope is unchanged

- **WHEN** `weather_query(horizon="today")` (no `location` field) succeeds
- **THEN** `result.location` is `"Küsnacht"` (or whatever the preferences default is)
- **AND** `activation_args.location` is `"Küsnacht"`

