# weather-forecast Specification

## Purpose
TBD - created by archiving change weather-skill. Update Purpose after archive.

## Requirements

### Requirement: Weather queries are routed via the `weather_query` Gemma tool

Weather queries SHALL be routed through Gemma's tool-selection surface — `weather_query(horizon: "today" | "tomorrow" | "this_week", heard_text)` — and dispatched by [`skills::weather::dispatch_weather`](../../../crates/radiobox-orchestrator/src/skills/weather.rs). There SHALL NOT be a closed-vocab regex pre-empt for weather phrasings; the LLM tool-selection path is the only route.

The Gemma tool schema (in [`radiobox-common::tool_schemas`](../../../crates/radiobox-common/src/tool_schemas.rs)) SHALL include `weather_query` as the 14th tool, with `horizon` constrained to the enum `["today", "tomorrow", "this_week"]`. The voice system prompt SHALL list weather alongside the other supported tools, with examples mapping common phrasings to the three horizons, and SHALL NOT carve weather out as a refused topic.

When Gemma emits a `weather_query` tool call, the voice pipeline SHALL produce a `Command::WeatherQuery { horizon, heard_text }` value, the `resolve` step SHALL pass it through as `ResolvedPlayable::WeatherQuery { horizon }`, and the orchestrator's LLM-fallthrough dispatch SHALL route it to `weather::dispatch_weather`.

The matched horizon SHALL be recorded in the activation record's `intent.args.horizon` field as one of the literal strings `"today"`, `"tomorrow"`, or `"this_week"`.

#### Scenario: "What's the weather" routes to weather_query(today)

- **WHEN** the user says "Hey Jarvis, what's the weather"
- **AND** the wake-phrase strip yields `"what's the weather"`
- **THEN** Gemma emits a tool call `weather_query(horizon="today")`
- **AND** the orchestrator dispatches via `weather::dispatch_weather`
- **AND** the activation record's `intent.skill` is `"weather"`
- **AND** `intent.via` is `"llm"`
- **AND** `intent.command` is `"weather_query"`
- **AND** `intent.args.horizon` is `"today"`

#### Scenario: "Is it going to rain tomorrow" routes to weather_query(tomorrow)

- **WHEN** the user says "is it going to rain tomorrow"
- **THEN** Gemma emits `weather_query(horizon="tomorrow")`
- **AND** the activation record's `intent.args.horizon` is `"tomorrow"`

#### Scenario: "What's the forecast for the week" routes to weather_query(this_week)

- **WHEN** the user says "what's the forecast for this week"
- **THEN** Gemma emits `weather_query(horizon="this_week")`
- **AND** the activation record's `intent.args.horizon` is `"this_week"`

#### Scenario: Non-weather utterances do not invoke `weather_query`

- **WHEN** the user says "play radio 4" / "stop everything" / "set a five minute timer" / "add bread to the shopping list" / "what's playing" / "pause"
- **THEN** Gemma SHALL emit the appropriate non-weather tool call (`play_live_radio`, `stop_everything`, `start_timer`, `add_to_shopping_list`, `now_playing`, `playback_control` respectively)
- **AND** `weather::dispatch_weather` SHALL NOT be invoked

### Requirement: Forecast is fetched from open-meteo with a 3-second hard timeout

The weather skill SHALL fetch the forecast from the open-meteo public API (`https://api.open-meteo.com/v1/forecast`) configured with `models=meteoswiss_icon_ch2` (MeteoSwiss ICON-CH) and a 3-second HTTP timeout.

Note: an earlier draft of this spec listed `models=icon_ch2,icon_ch1`. open-meteo renamed those identifiers (~2026-05) to the `meteoswiss_*` namespace, and the multi-model request shape does **not** mean "use the first, fall back to the second" — open-meteo returns both models' fields side-by-side with model-suffixed names, which the un-suffixed deserialiser cannot parse. The skill therefore requests exactly one model and lets the existing fetch-failure path handle the rare case where that model is unavailable. The skill SHALL request exactly the number of forecast days needed for the matched horizon: 1 day for `Today`, 2 days for `Tomorrow` (so the response includes today + tomorrow, from which the skill picks day index 1), and 5 days for `ThisWeek`.

The skill SHALL NOT route the open-meteo request through the SOCKS proxy, the resolver, or any UK-egress path. open-meteo is reachable from the root netns directly; no VPN dependency exists.

#### Scenario: Today horizon requests one forecast day

- **WHEN** the weather skill fetches a `Horizon::Today` forecast
- **THEN** the open-meteo request URL contains `forecast_days=1`
- **AND** the parsed `Forecast` contains exactly one `DayForecast` entry

#### Scenario: Tomorrow horizon requests two days and drops today

- **WHEN** the weather skill fetches a `Horizon::Tomorrow` forecast
- **AND** open-meteo returns two day entries `[today, tomorrow]`
- **THEN** the request URL contains `forecast_days=2`
- **AND** the resulting `Forecast.days` has one entry corresponding to tomorrow's date

#### Scenario: open-meteo timeout is hard-capped at 3 seconds

- **WHEN** the open-meteo HTTP request exceeds 3 seconds
- **THEN** the `WeatherClient::fetch` call returns an error
- **AND** the orchestrator does not block the user-facing response beyond that bound

### Requirement: Gemma composes spoken prose from the forecast within a 4-second soft timeout

On a successful open-meteo fetch, the weather skill SHALL invoke Gemma via `ollama::chat_text` (POST `/v1/chat/completions` with no `tools` and no `tool_choice`) using a system prompt that frames the task as one-sentence English summarisation of the forecast JSON. The call SHALL be wrapped in a 4-second `tokio::time::timeout`. The system prompt SHALL instruct Gemma to:

- Produce a single short spoken sentence (one or two clauses)
- Use British English
- Mention the location by name
- Avoid markdown, emoji, lists, and quotation marks
- Use "degrees" rather than "°C"
- Round numbers to whole values

The Gemma model id and `keep_alive` configuration used for the prose call SHALL be the same as those used for the tool-selection path, so the prose call does not evict the tool-schema cache and does not require its own keep-alive ping cadence.

#### Scenario: Successful Gemma prose is spoken verbatim

- **WHEN** the weather skill fetches the forecast and the Gemma prose call returns within 4 seconds with a non-empty content string
- **THEN** the orchestrator dispatches the prose to the satellite via `dispatch_confirmation`
- **AND** the response envelope's `result.spoken` field contains the Gemma-composed sentence verbatim
- **AND** `result.state` is `"ok"`

#### Scenario: The prose call carries no tools

- **WHEN** the weather skill invokes `ollama::chat_text` to compose prose
- **THEN** the outgoing HTTP request body contains no `tools` field and no `tool_choice` field
- **AND** the Gemma response is consumed as `choices[0].message.content`

### Requirement: Deterministic English template covers Gemma failures

When the Gemma prose call returns an error or exceeds the 4-second timeout, the weather skill SHALL fall back to a deterministic English template that summarises the same forecast data. The template SHALL be acceptable when spoken aloud (no markdown, no internal commas-of-disambiguation, no abbreviations) and SHALL include the location name, the relevant temperatures rounded to whole degrees, and a coarse description of conditions.

For the `Today` and `Tomorrow` horizons the template SHALL include both the high and low temperatures plus a precipitation-aware short description. For `ThisWeek` the template SHALL summarise the range as "highs around X, lows around Y" and append either `"with rain on some days"` (if any day's precipitation reaches 1.0 mm) or `"mostly dry"`.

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

#### Scenario: This-week template flags rain when any day exceeds 1mm

- **WHEN** the template renders a five-day forecast where at least one day has `precipitation_mm >= 1.0`
- **THEN** the rendered sentence includes the clause `"with rain on some days"`
- **AND** does NOT include the `"mostly dry"` clause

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
    "location": { "name": "Küsnacht", "lat": 47.31805, "lon": 8.58401 }
  }
}
```

A missing file SHALL be treated as "operator hasn't configured anything yet" — the orchestrator SHALL log an INFO and use the baked default (Küsnacht ZH). A malformed file (invalid JSON, missing required fields, deserialisation error) SHALL be treated as recoverable — the orchestrator SHALL log a WARN identifying the file path and the parse error, then use the baked default. The orchestrator SHALL NOT crash on a bad preferences file.

The preferences SHALL be loaded once at server startup and wrapped in an `Arc<Preferences>` shared with the skills that need it. Hot-reload is out of scope; an operator changing the file SHALL restart the orchestrator to pick up the new values.

The schema field `version` SHALL be the literal integer `1` for the schema described here. Future schema growth SHALL bump the version; consumers MAY treat unknown versions conservatively (fall back to defaults plus a WARN) rather than reject.

#### Scenario: Missing preferences file uses Küsnacht defaults

- **WHEN** the orchestrator starts and `$RADIOBOX_PREFERENCES_PATH` points to a non-existent file
- **THEN** the loaded `Preferences` equals `Preferences::default()`
- **AND** the default location's name is `"Küsnacht"`
- **AND** the default coordinates are `(47.31805, 8.58401)`
- **AND** the orchestrator logs an INFO indicating the preferences file was not found

#### Scenario: Valid preferences file overrides the default

- **WHEN** the preferences file contains a valid `version: 1` document with a different location
- **THEN** the loaded `Preferences` carries the file's location verbatim
- **AND** the weather skill fetches forecasts for that location's lat/lon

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
