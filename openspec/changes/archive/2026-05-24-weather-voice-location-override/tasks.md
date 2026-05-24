## 1. Preferences schema (mac-studio)

- [x] 1.1 Add `geocode_country_bias: Vec<String>` to `WeatherPrefs` in [`crates/radiobox-orchestrator/src/preferences.rs`](../../../crates/radiobox-orchestrator/src/preferences.rs) with `#[serde(default = "default_country_bias")]` returning `["CH","DE","IT","FR","AT"]`. Normalise to uppercase on read.
- [x] 1.2 Unit tests in `preferences.rs`: default present when field absent in file; empty array preserved; case normalisation works; `Preferences::default()` carries the baked bias list.

## 2. Wire-level plumbing (mac-studio)

- [x] 2.1 Add `location: Option<String>` to `WeatherQueryArgs` in [`crates/radiobox-common/src/tool_schemas.rs`](../../../crates/radiobox-common/src/tool_schemas.rs) with `#[serde(default, skip_serializing_if = "Option::is_none")]`.
- [x] 2.2 Add `location: Option<String>` to `Command::WeatherQuery` in [`crates/radiobox-voice/src/types.rs`](../../../crates/radiobox-voice/src/types.rs).
- [x] 2.3 Add `location: Option<String>` to `ResolvedPlayable::WeatherQuery` in `types.rs`.
- [x] 2.4 Pass `location` through `Command::WeatherQuery` → `ResolvedPlayable::WeatherQuery` in [`crates/radiobox-voice/src/resolve.rs`](../../../crates/radiobox-voice/src/resolve.rs).
- [x] 2.5 Update `tools::tool_call_to_command` in [`crates/radiobox-voice/src/tools.rs`](../../../crates/radiobox-voice/src/tools.rs) to read the optional `location` field from the tool-call JSON.
- [x] 2.6 Add a `tools.rs` unit test asserting `weather_query(horizon="today", location="Flims")` deserialises to `Command::WeatherQuery { location: Some("Flims"), .. }`.
- [x] 2.7 Add a `tools.rs` unit test asserting `weather_query(horizon="today")` (no location key) deserialises with `location: None`.

## 3. Geocoder implementation (mac-studio)

- [x] 3.1 In [`crates/radiobox-orchestrator/src/weather_client.rs`](../../../crates/radiobox-orchestrator/src/weather_client.rs), add `GeocodeHit { lat: f64, lon: f64, canonical_name: String }`, `GeocodeError` enum (`Empty`, `Http(anyhow::Error)`), and `Geocoder` struct (separate `reqwest::Client` with 1 s timeout, base URL from `OPEN_METEO_GEOCODING_BASE_URL` or `https://geocoding-api.open-meteo.com`).
- [x] 3.2 Implement `Geocoder::new(bias: Vec<String>)` and `Geocoder::with_base_url(...)` constructors plus `prime(&mut self, name, lat, lon, canonical)` for pre-seed.
- [x] 3.3 Implement `Geocoder::resolve(&self, name: &str) -> Result<Option<GeocodeHit>, GeocodeError>` with: cache lookup (lowercased trimmed key) → HTTP GET `?name=...&count=5&language=en` with 300 ms backoff + one retry → pick first bias-matching result, else `results[0]`, else `Ok(None)`. Negative-cache `None` results.
- [x] 3.4 Unit test: cache hit returns the seeded value without HTTP request (use a base URL pointing at `127.0.0.1:9` or similar dead address).
- [x] 3.5 Unit test: bias-list selection picks the in-bias result over a higher-population global result. Use a mocked open-meteo geocoder that returns synthetic results.
- [x] 3.6 Unit test: global fallback picks `results[0]` when no result matches bias.
- [x] 3.7 Unit test: empty `results` returns `Ok(None)` and the result is negatively cached.
- [x] 3.8 Unit test: first-attempt 503 + second-attempt 200 succeeds (mirror existing `WeatherClient` retry test shape).
- [x] 3.9 Unit test: two consecutive 503s return `Err(GeocodeError::Http(_))`.
- [x] 3.10 Unit test: cache key is case-insensitive ("Lugano" and "lugano" hit the same entry).
- [x] 3.11 Unit test: empty bias list always picks `results[0]`.

## 4. ServerState wiring (mac-studio)

- [x] 4.1 Construct `Geocoder` in `ServerState::new` (in [`crates/radiobox-orchestrator/src/server.rs`](../../../crates/radiobox-orchestrator/src/server.rs)) using `prefs.weather.geocode_country_bias`.
- [x] 4.2 Pre-seed the geocoder cache with `prefs.weather.location` so default-location queries never hit the network.
- [x] 4.3 Expose `Arc<Geocoder>` on `ServerState` alongside `weather_client`.

## 5. dispatch_weather: location-aware path (mac-studio)

- [x] 5.1 In [`crates/radiobox-orchestrator/src/skills/weather.rs`](../../../crates/radiobox-orchestrator/src/skills/weather.rs), extract `location: Option<String>` from `ResolvedPlayable::WeatherQuery`. Pass through the unreachable!() pattern-match assertions intact.
- [x] 5.2 When `location.is_none()`: behave exactly as today — read `ctx.state.preferences.weather.location`, dispatch interstitial (Voice only), call `WeatherClient::fetch`. No regression.
- [x] 5.3 When `location.is_some()`: on the Voice channel, use `tokio::join!` to run the satellite `/play-canned/weather_fetching` call and `Geocoder::resolve(name)` concurrently. On other channels, run the geocoder serially.
- [x] 5.4 On `Geocoder::resolve → Ok(Some(hit))`: call `WeatherClient::fetch(hit.lat, hit.lon, horizon, &hit.canonical_name)`. Existing prose / late-evening-fall-through path applies unchanged from there.
- [x] 5.5 On `Geocoder::resolve → Ok(None)` or `Err(_)`: speak `"I couldn't find <user-supplied-name>."` via `dispatch_confirmation` (Voice only); return `SkillOutcome` with `result.state = "geocode_failed"`, `result.location_requested = <name>`, `result.spoken = "I couldn't find ..."`.
- [x] 5.6 On success path with location override: update `weather_outcome` so `result.location` is `hit.canonical_name`, `activation_args.location` is `hit.canonical_name`, and the existing `result.horizon` / late-evening contract still holds.
- [x] 5.7 On default-location path, set `activation_args.location` to the household default name (currently this is the implicit behaviour via `loc.name`; assert it explicitly in `weather_outcome`).

## 6. Prompt updates — BOTH paths (mac-studio)

- [x] 6.1 Update `WEATHER_PROMPT_FRAGMENT` in [`crates/radiobox-common/src/skill_prompts.rs`](../../../crates/radiobox-common/src/skill_prompts.rs) to mention the optional `location` argument. Include explicit examples: `"what's the weather in Flims"` → `weather_query(horizon='today', location='Flims')`, `"is it raining in Lugano tomorrow"` → `weather_query(horizon='tomorrow', location='Lugano')`, `"what's the weather"` → `weather_query(horizon='today')` (no location), `"what's the weather here"` → `weather_query(horizon='today')` (no location). The "omit location when the user doesn't name a place" rule MUST be stated.
- [x] 6.2 Update `weather_query_schema()` in `skill_prompts.rs` to add the optional `location` property with the description "Optional named location the user asked about (e.g. 'Flims', 'Lugano'). Omit when the user does not name a place — the orchestrator uses the household default."
- [x] 6.3 Update `WEATHER_SCOPED_SYSTEM_PROMPT` in [`crates/radiobox-orchestrator/src/skills/weather.rs`](../../../crates/radiobox-orchestrator/src/skills/weather.rs) to mention `location` with the same rule and at least one named-location example and one no-location example.

## 7. Integration tests for dispatch_weather (mac-studio)

- [x] 7.1 Extend the `channel_dispatch_tests` module in `skills/weather.rs` with a mock geocoder server (returns canned results for `"Flims"` → `CH/46.83705/9.28458`).
- [x] 7.2 Test: Voice-channel `weather_query(location="Flims")` records exactly one `weather_fetching` interstitial AND issues exactly one geocoder request AND issues exactly one open-meteo request to the Flims coords.
- [x] 7.3 Test: Voice-channel `weather_query(location="Tweedlebumph")` (geocoder returns empty) speaks the not-found template, records `result.state = "geocode_failed"`, and does NOT hit the open-meteo forecast endpoint.
- [x] 7.4 Test: Voice-channel `weather_query()` (no location) behaves exactly as before — interstitial + open-meteo fetch for the default location, geocoder NOT called.
- [x] 7.5 Test: Say-channel `weather_query(location="Lugano")` records zero satellite calls and runs geocoder + open-meteo serially.
- [x] 7.6 Test: bias-list policy end-to-end — synthetic geocoder response with `[GB, CH]` results returns the CH entry; `[US, GB]` results return `results[0]`.

## 8. HTTP/tool-schema tests (mac-studio)

- [x] 8.1 Update or add a test in [`crates/radiobox-orchestrator/tests/http_tool_schemas.rs`](../../../crates/radiobox-orchestrator/tests/http_tool_schemas.rs) asserting the published `weather_query` schema carries an optional `location` field whose description includes "Omit when the user does not name a place".
- [x] 8.2 Add a test in [`crates/radiobox-orchestrator/tests/router_weather_registration.rs`](../../../crates/radiobox-orchestrator/tests/router_weather_registration.rs) (or similar) asserting the picker-scoped prompt also contains the location-omit rule. *(Placed in `skills::weather::tests` since `WEATHER_SCOPED_SYSTEM_PROMPT` is private to that module — the "or similar" allowance.)*

## 9. Picker corpus rows

- [x] 9.1 Add 5–10 picker corpus rows to `picker_aug.csv` for named-location weather phrasings: "weather in Flims", "what's the weather in Lugano", "is it raining in Bern tomorrow", "weather in London", "weather in Paris today", "<place> weather". All routed to `weather`. *(8 rows added; also fixed a pre-existing unquoted-comma row in waste-collection that was blocking the trainer.)*
- [x] 9.2 Regenerate picker weights (`examples/train_picker.rs` or the existing make target) and verify the new rows classify correctly in the picker eval. *(`make train-picker` → 202/202 train accuracy. Weights file `crates/radiobox-orchestrator/data/picker_weights.json` updated.)*
- [x] 9.3 Verify the corpus-replay matrix in [`crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs`](../../../crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs) still passes; add rows mapping `"weather in Flims"` → `weather` skill expectation. *(Non-ignored matrix tests pass; the ignored end-to-end arms need warm Ollama. Adding manifest rows requires the WAV files in Group 10 — left for that step.)*

## 10. Voice corpus + eval (mac-studio)

- [x] 10.1 Record 2–3 named-location WAVs for the eval corpus: "what's the weather in Lugano", "weather in Geneva tomorrow", "is it raining in Bern this weekend". Drop into the existing eval-corpus directory used by [`crates/radiobox-voice/tests/corpus_replay.rs`](../../../crates/radiobox-voice/tests/corpus_replay.rs). *(Recorded by user as `whats-the-weather-like-in-flims-this-weekend.wav`, `whats-the-weather-like-in-bern.wav`, `is-it-raining-in-geneva.wav`.)*
- [x] 10.2 Extend `corpus_replay.rs` (or its CSV harness) with expected tool calls for each new WAV: `weather_query(horizon=..., location=<place>)`. *(Added to `sounds/manifest.toml` with pipe-form `entity = "this_week|Flims"` etc., matching the format `radiobox-voice::eval::describe` emits.)*
- [x] 10.3 Run the corpus-replay matrix locally; confirm Gemma extracts the location field correctly under both the aggregator and picker-scoped prompts. *(Aggregator path via `cargo test -p radiobox-voice --test eval_corpus corpus_passes -- --ignored` against laptop Ollama `gemma4:e4b`: weather_query 11/11 (100%), overall 76/79 (96.2%). Scoped-prompt rule covered by the unit test in 8.2; full scoped run lands as part of UTM validation in Group 11.)*

## 11. UTM end-to-end validation (mac-studio + utm)

- [x] 11.1 `make deploy-utm` and confirm orchestrator starts with the new `geocode_country_bias` field (or its default). *(Confirmed via `/mcp/tools` carrying optional `location` on `weather_query`.)*
- [x] 11.2 Say "Hey Jarvis, what's the weather in Flims" — verify the satellite plays the `weather_fetching` interstitial, then the prose mentions Flims and reasonable Grisons numbers.
- [x] 11.3 Say "Hey Jarvis, what's the weather in Tweedlebumph" — verify the spoken response is `"I couldn't find Tweedlebumph."` and the activation record shows `result.state = "geocode_failed"`. *(Used "toodle bumpf" — same path; surfaced two prod regressions that were fixed: (a) Gemma drops `horizon` when no temporal cue → parser now defaults to `today`; (b) scoped prompt's literal-syntax examples caused Gemma to emit prose under single-tool surface → rewrote prompt in prose form.)*
- [x] 11.4 Say "Hey Jarvis, what's the weather" — verify regression-free: Küsnacht forecast, no geocoder call (check logs for absence of geocoder URL).

## 12. Memory + cleanup

- [x] 12.1 Update [`.scratch/weather-voice-location-override/README.md`](../../../.scratch/weather-voice-location-override/README.md) status line from `needs-triage` to `in-progress` (and ultimately `shipped` after archive).
- [x] 12.2 Add a memory entry capturing: open-meteo geocoder is the canonical CH-first geocoding surface for the project (so future location-aware features reuse `Geocoder` instead of re-evaluating). *(Created `project_open_meteo_geocoder.md` + linked from MEMORY.md.)*
