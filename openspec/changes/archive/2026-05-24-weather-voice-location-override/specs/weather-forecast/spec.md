## MODIFIED Requirements

### Requirement: Weather queries are routed via the `weather_query` Gemma tool

Weather queries SHALL be routed through Gemma's tool-selection surface — `weather_query(horizon: "today" | "tomorrow" | "this_week", location?: string, heard_text)` — and dispatched by [`skills::weather::dispatch_weather`](../../../crates/radiobox-orchestrator/src/skills/weather.rs). There SHALL NOT be a closed-vocab regex pre-empt for weather phrasings; the LLM tool-selection path is the only route.

The Gemma tool schema (in [`radiobox-common::tool_schemas`](../../../crates/radiobox-common/src/tool_schemas.rs)) SHALL include `weather_query` with `horizon` constrained to the enum `["today", "tomorrow", "this_week"]` and `location` as an OPTIONAL string field. The schema description for `location` SHALL instruct the model to omit the field when the user does not name a place; both the aggregator's `WEATHER_PROMPT_FRAGMENT` and the picker-scoped `WEATHER_SCOPED_SYSTEM_PROMPT` SHALL carry at least one named-location example and at least one no-location example.

The voice system prompt SHALL list weather alongside the other supported tools, with examples mapping common phrasings to the three horizons (with and without named locations), and SHALL NOT carve weather out as a refused topic.

When Gemma emits a `weather_query` tool call, the voice pipeline SHALL produce a `Command::WeatherQuery { horizon, location, heard_text }` value, the `resolve` step SHALL pass it through as `ResolvedPlayable::WeatherQuery { horizon, location }`, and the orchestrator's LLM-fallthrough dispatch SHALL route it to `weather::dispatch_weather`. The `location` field SHALL be `Option<String>` end-to-end; absent in the tool call means `None` in the typed command.

The matched horizon SHALL be recorded in the activation record's `intent.args.horizon` field as one of the literal strings `"today"`, `"tomorrow"`, or `"this_week"`. When `location` is present in the tool call, `intent.args.location` SHALL be the user-supplied string (verbatim); when absent, the field SHALL be omitted from `intent.args`.

#### Scenario: "What's the weather" routes to weather_query(today) with no location

- **WHEN** the user says "Hey Jarvis, what's the weather"
- **AND** the wake-phrase strip yields `"what's the weather"`
- **THEN** Gemma emits a tool call `weather_query(horizon="today")` with no `location` field
- **AND** the orchestrator dispatches via `weather::dispatch_weather`
- **AND** the activation record's `intent.skill` is `"weather"`
- **AND** `intent.via` is `"llm"`
- **AND** `intent.command` is `"weather_query"`
- **AND** `intent.args.horizon` is `"today"`
- **AND** `intent.args.location` is absent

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
- **AND** the activation record's `intent.args.location` is absent
- **AND** the orchestrator serves the household default location

#### Scenario: Non-weather utterances do not invoke `weather_query`

- **WHEN** the user says "play radio 4" / "stop everything" / "set a five minute timer" / "add bread to the shopping list" / "what's playing" / "pause"
- **THEN** Gemma SHALL emit the appropriate non-weather tool call (`play_live_radio`, `stop_everything`, `start_timer`, `add_to_shopping_list`, `now_playing`, `playback_control` respectively)
- **AND** `weather::dispatch_weather` SHALL NOT be invoked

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

## ADDED Requirements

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

#### Scenario: First-attempt transient failure is masked by the retry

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
