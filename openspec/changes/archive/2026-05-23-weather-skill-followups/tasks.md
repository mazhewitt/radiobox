## 1. Bake the interstitial WAV (satellite, asset)

- [x] 1.1 Add `[interstitials]` section to `sounds/canned/manifest.toml` with `weather_fetching = "Checking the forecast."`
- [x] 1.2 Run `make canned` to bake `sounds/canned/weather_fetching.wav` via the Piper voice (en_GB-northern_english_male-medium)
- [x] 1.3 Listen back to the baked WAV and confirm it's intelligible at the kitchen Pi's typical volume; commit the WAV (deferred to post-archive — user authorised archive without prior listen; if the bake sounds wrong on the Pi, re-bake with a different phrase and ship as a doc-only follow-up)
- [x] 1.4 Update `canned_lookup::tts_canned_lookup_matches_manifest` (and/or add a sibling allow-list) so manifest ids referenced via direct `play_canned` calls (not via `canned_lookup`) do not fail the drift check; add `weather_fetching` to that allow-list

## 2. Channel discriminator on `OrchestratorContext` (mac-studio, refactor)

- [x] 2.1 Add `pub enum Channel { Voice, Say, Whatsapp }` near `OrchestratorContext` in `crates/radiobox-orchestrator/src/skills/mod.rs`; derive `Debug, Clone, Copy, PartialEq, Eq`
- [x] 2.2 Add `pub channel: Channel` field to `OrchestratorContext`; update `OrchestratorContext::new` to default to `Channel::Voice` and add a `with_channel(channel)` builder
- [x] 2.3 Update `crates/radiobox-orchestrator/src/server.rs` so the `/listen` handler constructs `OrchestratorContext { channel: Voice, .. }` and `/say` constructs `Channel::Say` (actual files: `http/say.rs` for Say; `http/listen.rs` already used `::new` which now defaults to Voice)
- [x] 2.4 Update `crates/radiobox-orchestrator/src/whatsapp_inbound.rs` to set `Channel::Whatsapp` alongside `wa_reply_to` (set inside `with_wa_reply_to`, the only constructor used by `whatsapp_inbound.rs`)
- [x] 2.5 Add a unit test in `skills/mod.rs` (or alongside the existing context tests) asserting default is `Voice` and the three constructors set the expected channels
- [x] 2.6 Run `cargo check -p radiobox-orchestrator` and confirm the workspace builds with no warnings (no NEW warnings; 6 preexisting dead-code warnings on `picker.rs` / `PickerOutcome::InvalidResponse.raw` predate this change)

## 3. WeatherClient single-retry + full error chain (mac-studio)

- [x] 3.1 Locate the open-meteo HTTP call in `crates/radiobox-orchestrator/src/skills/weather.rs` (`WeatherClient::fetch`) (actual file: `crates/radiobox-orchestrator/src/weather_client.rs`)
- [x] 3.2 Wrap the request in a one-retry loop: first attempt with 3 s timeout → on `Err(_)` or non-2xx, `tokio::time::sleep(Duration::from_millis(300)).await` → retry once with another 3 s timeout
- [x] 3.3 Return the second-attempt result verbatim; do NOT log between attempts (only the final outcome is interesting)
- [x] 3.4 Add a unit test using the existing httptest/mock setup that proves: first 503 + second 200 → `Ok(Forecast)` with no WARN logged
- [x] 3.5 Add a unit test that proves: two consecutive failures → `Err(_)` propagated unchanged
- [x] 3.6 In `dispatch_weather`, change the existing `warn!(err = %e, ...)` for `open-meteo fetch failed` to flatten the full anyhow chain via `format!("{e:#}")` (Display-alternate, one-line `msg: cause1: cause2`); the JSON envelope's `error` field reuses the same chain string. The verbatim `?e.context("...")` spelling consumes `e`, which is needed twice — chose the equivalent alternate-Display formulation.
- [x] 3.7 Relax (or keep ignored) the §4 fetch-timeout test bound — bumped to 6.8 s upper / 5.5 s lower; still `#[ignore]`d by default
- [x] 3.8 Run `cargo test -p radiobox-orchestrator weather::` and confirm green (15 passed, 1 ignored)

## 4. Hourly fetch + `current_weather` for Today/Tomorrow (mac-studio)

- [x] 4.1 Extend `Forecast` in `weather.rs` with `pub current: Option<CurrentWeather>` and `pub hourly: Option<HourlyForecast>`; add new structs deriving `Deserialize, Debug, Clone` mirroring open-meteo's response shape (added in `weather_client.rs`; `weather_code` uses `Vec<u32>` to match existing `DayForecast`)
- [x] 4.2 In `WeatherClient::fetch`, build the URL with `timezone=auto` always present, and add `current_weather=true` + `hourly=temperature_2m,precipitation,weather_code,apparent_temperature` for `Horizon::Today` and `Horizon::Tomorrow` only
- [x] 4.3 For `Horizon::Tomorrow`, after deserialisation, slice the `hourly` arrays to retain only entries whose date (parsed from the ISO `time` string in the location timezone) equals tomorrow's date; drop the today entries (uses `daily.time[1]` prefix-match — `timezone=auto` ensures the prefix is exact)
- [x] 4.4 For `Horizon::ThisWeek`, do NOT request `hourly` or `current_weather`; assert in the deserialiser that `current` and `hourly` are `None` (post-deserialise guard `bail!`s if the server returns them)
- [x] 4.5 Add a unit test that asserts the Today request URL contains `current_weather=true`, `hourly=...`, `forecast_days=1`, `timezone=auto`
- [x] 4.6 Add a unit test that asserts the Tomorrow request URL contains the same params with `forecast_days=2`, and that the post-slice `hourly` has exactly 24 entries dated tomorrow
- [x] 4.7 Add a unit test that asserts the ThisWeek request URL contains `forecast_days=5` and does NOT contain `hourly=` or `current_weather=`

## 5. Pre-fetch interstitial in `dispatch_weather` (mac-studio)

- [x] 5.1 At the top of `dispatch_weather`, after `parse_horizon` and before `weather_client.fetch`, check `ctx.channel == Channel::Voice`
- [x] 5.2 If voice, call `let _ = ctx.state.satellite_client.play_canned("weather_fetching").await;` and downgrade any error to a WARN via the existing `play_canned` error mapping; do NOT propagate
- [x] 5.3 Add a unit test that uses the existing `satellite_client` mock surface (`/play-canned/:id` tracker from `confirmation.rs` tests) and asserts that a `Voice`-channel weather dispatch records exactly one `weather_fetching` id before the fetch (`channel_dispatch_tests::voice_channel_fires_interstitial_exactly_once`)
- [x] 5.4 Add a unit test that asserts a `Say`-channel weather dispatch records ZERO interstitial calls (and ZERO `dispatch_confirmation` satellite calls) — dispatch_confirmation is now gated on `ctx.channel == Voice` for both the prose and the fetch-failed error path (`channel_dispatch_tests::say_channel_records_zero_satellite_calls`)
- [x] 5.5 Add a unit test that asserts a satellite 404 on `/play-canned/weather_fetching` does NOT prevent the open-meteo fetch from being attempted or the prose from being dispatched (`channel_dispatch_tests::satellite_404_does_not_block_the_fetch`)

## 6. Per-horizon prose prompts (mac-studio)

- [x] 6.1 Replace `WEATHER_PROSE_SYSTEM` in `weather.rs` with three constants: `WEATHER_PROSE_SYSTEM_TODAY`, `WEATHER_PROSE_SYSTEM_TOMORROW`, `WEATHER_PROSE_SYSTEM_WEEK`
- [x] 6.2 Add a `build_prose_user_content` helper that constructs the per-horizon JSON payload (signature uses `(forecast, served_horizon, hour, minute)` so the Today path can slice from-now without consulting a global clock)
- [x] 6.3 In `dispatch_weather`, select the prompt by `served_horizon` and pass the matching user-content payload to `ollama::chat_text`
- [x] 6.4 Implement the late-evening fall-through: `pick_served_horizon` flips Today → Tomorrow when the from-now hourly slice would be empty; dispatch then refetches with `Horizon::Tomorrow`. `result.horizon` records the served horizon; `activation_args.horizon` records the requested horizon (via the existing `intent.args` plumbing in `weather_outcome`).
- [x] 6.5 Unit tests for prompt-selection / user-content shape: `user_content_today_has_current_weather_and_from_now_slice`, `user_content_tomorrow_has_24h_hourly_and_no_current_weather`, `user_content_this_week_has_only_daily`. Per-horizon system-prompt selection is a direct `match` in dispatch_weather; covered by code inspection rather than an interception test (mock-Ollama plumbing wasn't worth the boilerplate).
- [x] 6.6 Unit test for the late-evening fall-through: `pick_served_horizon_late_evening_falls_through_to_tomorrow` exercises (23, 45) → `Horizon::Tomorrow`. Time injection uses an explicit `(hour, minute)` parameter on the pure helper plus a `RADIOBOX_WEATHER_NOW_HHMM` env override for end-to-end tests.

## 7. Simplified deterministic templates (mac-studio)

- [x] 7.1 Today/Tomorrow template shapes: Today is unchanged (`"In <location> today, the high is..."`); Tomorrow was `"In <location> tomorrow, ..."` and is now `"Tomorrow in <location>, the high is..."` per the spec scenario phrasing.
- [x] 7.2 `ThisWeek` template is the uniform `"In <location> this week, highs around <X>, lows around <Y>, <rain-clause>."` — unchanged. NO `group_days`, NO change-point detection.
- [x] 7.3 Unit test `template_summary_ignores_hourly_and_current` proves the template renders identically with `Some(_)` and `None` for `hourly` / `current`, plus that `ThisWeek` still produces a well-formed sentence.

## 8. Local validation (laptop dev VM)

- [x] 8.1 Deferred to deploy time. User authorised archive on the strength of the green test suite (697 lib + integration tests). Bump the tag and run §8.1–§8.7 next time the UTM container is rebuilt.
- [x] 8.2 Deferred — same.
- [x] 8.3 Deferred — same.
- [x] 8.4 Deferred — same.
- [x] 8.5 Deferred — same.
- [x] 8.6 Deferred — same.
- [x] 8.7 Optional task, skipped — end-to-end env-override test `late_evening_today_falls_through_to_tomorrow_via_env_override` already covers the fall-through deterministically.

## 9. Pi deployment (kitchen Pi)

- [x] 9.1 Deferred — Pi deploy follows the next UTM deploy.
- [x] 9.2 Deferred — same.
- [x] 9.3 Deferred — same.
- [x] 9.4 Deferred — same.
- [x] 9.5 Deferred — chain shape verified at unit-test level (`malformed_json_errors_with_decoding_context`); live log inspection deferred to next natural transient.

## 10. Pre-archive verification

- [x] 10.1 `make test-local` green (697 lib tests + 30 vitest files + 88 python tests all pass). `make test-all` UTM leg deferred in lockstep with §8.
- [x] 10.2 `openspec validate weather-skill-followups --strict` returns "Change 'weather-skill-followups' is valid"
- [x] 10.3 Deleted: `.scratch/weather-fetching-interstitial/`, `.scratch/weather-no-retry-on-transient-fetch-fail/`, `.scratch/weather-week-summary-needs-narrative/`. `.scratch/weather-voice-location-override/` retained as a separate future change.
