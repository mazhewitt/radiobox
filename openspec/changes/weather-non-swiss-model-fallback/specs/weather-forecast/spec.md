## MODIFIED Requirements

### Requirement: Forecast is fetched from open-meteo with a 3-second hard timeout

The weather skill SHALL fetch the forecast from the open-meteo public API (`https://api.open-meteo.com/v1/forecast`) configured with `models=meteoswiss_icon_ch2` (MeteoSwiss ICON-CH) for the first request, `timezone=auto`, and a 3-second HTTP timeout per attempt.

ICON-CH2 only covers Switzerland and the Alps. When either pinned attempt (the first request or its retry) answers HTTP 400 with a body whose `reason` contains open-meteo's `No data is available for this location`, `WeatherClient::fetch` SHALL issue the same request once more with the `models` parameter omitted entirely (open-meteo's default model) and SHALL serve that response. It SHALL NOT list several models (`models=a,b`), because open-meteo then returns model-suffixed columns. Open-meteo's own no-data 400 is the domain test; the skill SHALL NOT use a bounding box. A pinned-request failure that is not that no-data 400 (a 400 with a different reason, a 5xx, a transport error, a timeout) SHALL NOT by itself trigger the unpinned request; it follows the retry policy below, and only a no-data 400 on the retry falls back. The client SHALL remember, in process, the coordinates (rounded to 2 decimal places) that produced a no-data 400, and later fetches for those coordinates SHALL go straight to the unpinned request; a coordinate the pinned model served is never remembered.

The request shape varies by horizon:

- For `Horizon::Today`: `forecast_days=1`, `current_weather=true`, and `hourly=temperature_2m,precipitation,weather_code,apparent_temperature`. The response SHALL deserialise into a `Forecast` value carrying `current: Some(_)`, `hourly: Some(_)`, and `days` containing one daily entry.
- For `Horizon::Tomorrow`: `forecast_days=2`, `current_weather=true`, and `hourly=temperature_2m,precipitation,weather_code,apparent_temperature`. The skill SHALL slice the hourly array to tomorrow's 24 entries (by date-equality against the location-timezone date of tomorrow) and SHALL keep the daily entry for tomorrow (day index 1).
- For `Horizon::ThisWeek`: `forecast_days=5` only. No hourly block, no `current_weather`. The response deserialises into a `Forecast` with `current: None`, `hourly: None`, and `days` containing five entries.

On a failed first attempt (HTTP transport error, non-2xx response, or timeout), `WeatherClient::fetch` SHALL sleep approximately 300 ms and retry the request exactly once with another 3-second timeout. The success case (first attempt succeeds within 3 s) SHALL NOT incur the backoff or the retry. The total wall-clock budget for `WeatherClient::fetch` in the worst failure case is therefore approximately 6.3 s (3 s + 0.3 s + 3 s). The no-data 400 is deterministic, so it SHALL NOT be retried against the pinned URL; the unpinned request gets the same retry-once policy (attempt, ~300 ms, attempt), so for a location outside the ICON-CH2 domain the worst case is approximately 12.6 s (pinned 3 s + 0.3 s + no-data 400 on the retry ≤3 s, then unpinned 3 s + 0.3 s + 3 s); once the coordinates are remembered, the ~6.3 s budget applies again. The skill SHALL log at INFO when it falls back to the default model.

When both attempts fail (for an out-of-domain location: both unpinned attempts), the skill SHALL log a single WARN naming the underlying error chain using the anyhow Debug-style alternate (e.g. `err = ?e.context("open-meteo fetch failed")`) so the full reqwest cause (TLS handshake / DNS / connection reset) is visible, not just the top-level Display. The error template branch then fires as before.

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
- **AND** the skill does NOT block the user beyond ~6.3 s including the retry for a location the pinned model serves (or one already remembered as outside its domain)
- **AND** for a location newly found outside the ICON-CH2 domain, not beyond ~12.6 s including the unpinned fallback and its retry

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

#### Scenario: Location outside the ICON-CH2 domain is served by the default model

- **WHEN** the pinned request (`models=meteoswiss_icon_ch2`) answers HTTP 400 with `{"error":true,"reason":"No data is available for this location"}`
- **AND** the same request without `models=` succeeds
- **THEN** `WeatherClient::fetch` returns `Ok(Forecast)` built from the unpinned response
- **AND** exactly two requests were made: the pinned one, then one with no `models` parameter
- **AND** the pinned request was not retried
- **AND** the unpinned request URL equals the pinned one with only the `models` parameter removed
- **AND** the user hears forecast prose, not the error template

#### Scenario: Other pinned-request failures do not fall back

- **WHEN** the pinned request answers HTTP 400 with a different `reason`, or HTTP 5xx
- **THEN** `WeatherClient::fetch` retries the pinned request once as before
- **AND** no request without `models=` is made
- **AND** when the retry also fails, the error-template branch fires as defined in the fetch-failure requirement

#### Scenario: A no-data 400 on the pinned retry still falls back

- **WHEN** the first pinned attempt fails transiently (5xx / timeout)
- **AND** the pinned retry answers the no-data 400
- **AND** the unpinned request succeeds
- **THEN** `WeatherClient::fetch` returns `Ok(Forecast)` after three requests: pinned, pinned, unpinned

#### Scenario: Coordinates outside the domain skip the pinned request next time

- **WHEN** a fetch for coordinates outside the ICON-CH2 domain has fallen back once
- **AND** the same client fetches those coordinates again
- **THEN** the second fetch makes only the unpinned request
- **AND** coordinates the pinned model served keep using the pinned request
