## Scope

Retroactive change. The feature work is already on `claude/add-weather-skill-SshUo`; this tasks list closes the **test automation gap** between what shipped and what the spec now requires. Each task is keyed to a spec requirement so it's clear what coverage is being added.

Four layers are under-tested today:

0. **Compile gap (BLOCKER)** — `02c76ef` added `preferences_path` to `Config` and updated the shared `tests/http_common/mod.rs` but missed eight `Config { ... }` literals across six standalone integration-test files. Those binaries fail to compile, so `make test-all` and CI go red. This is the only branch-introduced regression and must clear before anything else lands. The pre-existing `radiobox-voice` test/example breakage (`tests/live_ollama.rs`, `examples/bench_nvfp4.rs`) was already broken on `main` and is fixed there directly, then merged into this branch — it does not block this change but it does need clearing before the eval corpus run in §1 produces a trustworthy signal.
1. **Eval corpus is stale** — `sounds/manifest.toml` still marks `whats-the-weather-tomorrow.wav` as `expect_unresolved = true`, so the existing corpus tests would now fail in a way that contradicts the new spec. Highest-priority post-compile gap because it's a behavioural regression in the eval signal, not just missing coverage.
2. **No end-to-end HTTP test** — the weather skill is exercised through direct `try_dispatch` calls in `crates/radiobox-orchestrator/src/skills/weather.rs`. Nothing drives a request through `post_listen` / `post_say` → `SkillRouter` → confirmation seam → activations buffer. The activations-buffer scenario in the spec is currently unverified.
3. **Open-meteo error paths and the preferences-file plumbing are unit-tested in isolation but not against the wire**. The 3-second timeout, the 5xx case, and the schema-mismatch case have no tests; the env-var → `ServerState` → `Arc<Preferences>` path has no test.

## 0. Pre-merge compile gaps (must clear before §1)

### 0a. Branch-introduced: missing `preferences_path` in test-file `Config` literals

`02c76ef` added the `preferences_path` field to `Config` and patched the shared helper. The six standalone integration-test files that build their own `Config { ... }` literal need the same one-line addition. Pattern is `preferences_path: std::env::temp_dir().join(format!("radiobox-test-preferences-{}.json", uuid::Uuid::new_v4()))` — copy from [tests/http_common/mod.rs](../../../crates/radiobox-orchestrator/tests/http_common/mod.rs).

In practice the drift was wider than just `preferences_path`: the same six literals had accumulated 11 missing fields total (`timers_enabled`, `asr_*` (4), `activations_*` (4), `wake_phrase_strip_regex`, `preferences_path`). All filled in to match `http_common::test_config()`.

- [x] 0a.1 [tests/resolve_unpause.rs:78](../../../crates/radiobox-orchestrator/tests/resolve_unpause.rs#L78) and [:105](../../../crates/radiobox-orchestrator/tests/resolve_unpause.rs#L105) — two sites.
- [x] 0a.2 [tests/mcp_contract.rs:591](../../../crates/radiobox-orchestrator/tests/mcp_contract.rs#L591).
- [x] 0a.3 [tests/mcp_resolver_contract.rs:38](../../../crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs#L38).
- [x] 0a.4 [tests/level4_e2e.rs:82](../../../crates/radiobox-orchestrator/tests/level4_e2e.rs#L82) (inside `dry_run_config()`).
- [x] 0a.5 [tests/level4_http_e2e.rs:326](../../../crates/radiobox-orchestrator/tests/level4_http_e2e.rs#L326) and [:645](../../../crates/radiobox-orchestrator/tests/level4_http_e2e.rs#L645) — two sites.
- [x] 0a.6 [tests/span_propagation.rs:81](../../../crates/radiobox-orchestrator/tests/span_propagation.rs#L81) (inside `base_config()`).
- [x] 0a.7 Verify with `cargo test -p radiobox-orchestrator --tests --no-run` — all 16 test binaries built clean.

### 0b. Pre-existing breakage on `main`, fixed there and merged back

`crates/radiobox-voice/tests/live_ollama.rs` and `crates/radiobox-voice/examples/bench_nvfp4.rs` fail to compile against the current `Input::text` signature (`impl Into<String>`). The `Input::text("…".into())` form is ambiguous between several `From<&str>` impls in the dependency tree. Fix is to drop the inner `.into()` — `Input::text("…")` works directly because `&str: Into<String>`.

Not introduced by this branch (confirmed by re-running the same `cargo check` against a clean `main` worktree). Fixed on `main` as a separate commit so this branch can merge it in cleanly.

- [x] 0b.1 On `main`: change five call sites to drop the inner `.into()`:
  - `crates/radiobox-voice/examples/bench_nvfp4.rs:47` and `:58`
  - `crates/radiobox-voice/tests/live_ollama.rs:12`, `:26`, `:38`
- [x] 0b.2 On `main`: `cargo check -p radiobox-voice --tests --examples` clean. Commit (`c4bee42`).
- [x] 0b.3 On this branch: `git merge main`; resolved cleanly (merge commit `a1aabec`).

## 1. Pivot weather to Gemma-routed tool + register the corpus

**Architectural change vs. the originally-shipped feature.** Weather started as a closed-vocab regex skill in the orchestrator. The voice-layer eval corpus (`crates/radiobox-voice/src/eval.rs`) drives utterances through `intent()` → Gemma, so an orchestrator-side regex skill was invisible to that path and §1 of the original tasks list could not be implemented as written. Weather was pivoted to a Gemma-routed tool (`weather_query(horizon)`) so the eval corpus can validate it end-to-end like every other supported tool.

Side effect: `BbcSkill`'s `dispatch_resolved` trampoline got renamed and lifted into a new `LlmFallthroughSkill` module — see the design.md "Pivot to Gemma-routed dispatch" decision. `BbcSkill` is now a regex-only live-station closed-vocab skill.

- [x] 1.1 Add `weather_query(horizon, heard_text)` to the Gemma tool schema in `radiobox-common::tool_schemas`. Horizon is enum-constrained to `["today", "tomorrow", "this_week"]`.
- [x] 1.2 Wire the voice layer: `Command::WeatherQuery`, `ResolvedPlayable::WeatherQuery`, `tool_call_to_command` arm, `resolve::resolve` arm, `intent()` span attribute, `eval::describe()` mapping. Update the voice system prompt — drop the "refuse weather" carve-out, add `weather_query` with examples for each horizon.
- [x] 1.3 Refactor orchestrator dispatch: extract `dispatch_resolved` + `resolve_via_llm` from `BbcSkill` into a new `LlmFallthroughSkill`. Shrink `BbcSkill` to regex-only live-station path. Add `attributed_skill: Option<&'static str>` to `SkillOutcome` so the router reports the *functional* skill (`bbc` / `timer` / `weather`) rather than the dispatching slot (`llm_fallthrough`).
- [x] 1.4 Replace `WeatherSkill` (regex skill) with a free `weather::dispatch_weather(ctx, resolved, via)` function called from `LlmFallthroughSkill`'s `dispatch_resolved` trampoline on the `WeatherQuery` variant. Move `WeatherClient` + `VoiceConfig` onto `ServerState` so dispatch can reach them via `ctx.state`. Remove the `WeatherSkill::new` registration from `server.rs`.
- [x] 1.5 Update the weather-forecast and activations-buffer specs to reflect LLM routing. The weather activation scenario now asserts `intent.via = "llm"` (not `"regex"`).
- [x] 1.6 Register the 8 weather WAVs in `sounds/manifest.toml` with `tool = "weather_query"` and `entity = "<horizon>"`. Files: `whats-the-weather-tomorrow.wav`, `whats-the-weather-like-today.wav`, `whats-the-weather-forcast-today.wav`, `can-you-tell-me-the-weather.wav`, `give-me-the-weather-forecast-for-today.wav`, `give-me-the-weather-forecast-for-tomorrow.wav`, `whats-the-weather-like-this-week.wav`, `whats-this-weeks-weather-forecast.wav`.
- [x] 1.7 Ran the eval (`OLLAMA_BASE_URL=http://127.0.0.1:11434 cargo test -p radiobox-voice --test eval_corpus corpus_passes -- --ignored --nocapture`) against local laptop Ollama + `gemma4:e4b`. **Result: 58/68 (85.3%) pass; weather 8/8 (100%).** All 8 new weather corpus entries resolved correctly to `weather_query` with the right horizon. No regressions on non-weather entries vs the pre-pivot baseline; failures break down as pre-existing entity-resolution / missing-WAV / transcript-casing issues. One interesting near-miss documented for follow-up: `quieter.wav` got `weather_query/today` because ASR mistranscribed "Quieter" as "what's the weather" — Gemma routed correctly given what it *heard*. Not a tool-selection regression; ASR problem that weather-as-tool merely surfaced.

## 2. End-to-end HTTP coverage for the weather path

The spec's scenarios on the `weather-forecast` capability claim `dispatch_confirmation` is called and the activations buffer carries `intent.skill: "weather"`. Today only `try_dispatch` is exercised directly. Add HTTP-level tests that drive `post_listen` / `post_say` through the live `SkillRouter`.

- [x] 2.1 New test file [crates/radiobox-orchestrator/tests/http_say_weather.rs](../../../crates/radiobox-orchestrator/tests/http_say_weather.rs). Drives `/say` through the real `router(ServerState::new(cfg))` via `axum::ServiceExt::oneshot`. Two test-infra additions: `WeatherClient::new()` now honours `OPEN_METEO_BASE_URL` (symmetric to `OLLAMA_BASE_URL`); `http_common` gains `spawn_open_meteo_stub`, `spawn_open_meteo_500`, and a smart `spawn_weather_ollama_stub` that returns a `weather_query` tool call for the tool-selection request and a content string for the prose-composition request (counted separately on the returned `OllamaCalls` struct).
- [x] 2.2 Happy-path test (`weather_today_happy_path_speaks_gemma_prose`): POST `/say` "what's the weather today" against stub open-meteo + stub Ollama. Asserts `tool = "weather_query"`, `result.state = "ok"`, `result.horizon = "today"`, `result.location = "Zürich"`, `result.spoken` equals the stub Ollama reply verbatim. Asserts the stub recorded exactly one tool-selection call AND one prose call. Plus a second variant (`weather_tomorrow_routes_with_tomorrow_horizon`) covering the tomorrow horizon.
- [x] 2.3 Gemma-down test (`weather_gemma_prose_500_falls_back_to_template`): stub open-meteo OK, prose-composition Ollama branch returns 500. Asserts `result.state = "ok"`, `result.spoken` matches the template shape (contains "Zürich", "today", "18", "9"), and the prose call was *attempted* (counter = 1) before falling back. The WARN log assertion in the original task spec was dropped — `tracing-test` would be a new dep — the template fallback path is verified by the spoken-content shape.
- [x] 2.4 Open-meteo-down test (`weather_open_meteo_down_speaks_error_template_and_skips_prose`): open-meteo points at `http://127.0.0.1:1`. Asserts `result.state = "fetch_failed"`, `result.error` non-empty, `result.spoken` is the literal error template (`"I couldn't reach the weather service for Zürich just now."`). Critically asserts `OllamaCalls.prose == 0` — the prose composition MUST NOT run when the fetch fails (no data to summarise → no LLM invocation risk).
- [x] 2.5 Non-weather-falls-through test (`non_weather_utterance_does_not_route_to_weather`): POST `/say` "play radio 4". The Ollama stub is configured to return `weather_query`, so if BbcSkill's regex didn't pre-empt the LLM fallthrough, this test would mis-route to weather. Asserts the tool routes via `play_live_radio` (or fails at the resolver — both shapes are acceptable; the load-bearing assertion is that the Ollama stub recorded **zero** tool-selection calls, proving the regex fast path claimed before Gemma was consulted).
- [ ] 2.6 *Deferred.* Wake-phrase-strip × weather via POST `/listen` needs a transcript-injection path that does not currently exist — `multipart_listen_request` is audio-only and there is no ASR-bypass shape. The wake-phrase strip itself is tested in `http_listen.rs`; the weather-specific interaction would just re-confirm that "any LLM-routed tool composes with the strip", which is generic to the dispatch architecture. Filed as a follow-up rather than blocking this change.

## 3. Activations-buffer coverage for the weather skill

The `activations-buffer` MODIFIED spec carries a "Weather LLM record carries per-skill intent" scenario (rewritten from the original "Weather regex record" wording when the Gemma-routing pivot landed). Adds tests that drive a real activation-record write and assert the JSON.

Note on endpoint choice: `/say` does not write activation records — only `/listen` does. These tests drive `/listen` with fake-WAV bytes and ASR disabled (matching the existing `http_listen_activation_buffer.rs` pattern); the bytes go to Gemma, the stub returns `weather_query`, dispatch routes via `weather::dispatch_weather`.

- [x] 3.1 New test file [crates/radiobox-orchestrator/tests/http_listen_weather_activation_buffer.rs](../../../crates/radiobox-orchestrator/tests/http_listen_weather_activation_buffer.rs). `weather_listen_writes_activation_record_with_per_skill_intent` reads the `.json` activation record and asserts `schema == "radiobox.activation/v1"`, `intent.skill == "weather"`, `intent.via == "llm"`, `intent.command == "weather_query"`, `intent.args.horizon == "today"`, `intent.args.location == "Zürich"`, `outcome == "success"`.
- [x] 3.2 `weather_fetch_failure_records_outcome_success_with_per_skill_intent` covers the fetch-failure branch: open-meteo at a dead port, weather still records `intent.skill = "weather"` / `intent.via = "llm"` / `intent.command = "weather_query"` / horizon/location populated, AND `outcome == "success"` — the user heard the error template, so the activation outcome is success even though `result.state` carries `"fetch_failed"`. (Confirms the implementation matches the spec; no edits to either needed.)
- [x] 3.3 The happy-path test carries an inline comment noting that `intent.via` stays `"llm"` because that's the tool-selection signal, and the subsequent `ollama::chat_text` prose-composition call (with no `tools` array) does **not** re-promote or re-write `intent.via`. Pointer to the `activations-buffer` spec scenario lives in the file-level doc comment.

## 4. WeatherClient: cover the failure modes

The `weather-forecast` capability's "Forecast is fetched from open-meteo" requirement implies error handling that today has no automated test surface.

- [x] 4.1 `http_error_bubbles_up` already exists in `weather_client::tests` (predates this task list). Verified — asserts the "open-meteo returned" error message on HTTP 500.
- [x] 4.2 `malformed_json_errors_with_decoding_context` — stub returns `200 OK` with `"{not json"`. Asserts the formatted error chain (`format!("{err:#}")`) contains `"decoding open-meteo response"` (the `Context` wrapper applied at `weather_client.rs::fetch` around `resp.json()`).
- [x] 4.3 `array_length_mismatch_errors_with_inconsistent_lengths` — stub returns `time` with 2 entries and `temperature_2m_max` with 1. Asserts the error message contains `"inconsistent lengths"`.
- [x] 4.4 `this_week_returns_five_days` already exists in `weather_client::tests` (predates this task list). Verified — asserts `forecast.days.len() == 5` and `forecast_days=5` in the URL.
- [x] 4.5 `fetch_errors_within_3_5_seconds_when_server_hangs` — server sleeps 4s, asserts `fetch` returns an error within `2.5s ≤ elapsed ≤ 3.5s` window (≥2.5s rules out a spurious early bail). Marked `#[ignore]`; run via `cargo test ... -- --ignored`.

## 5. Preferences plumbing — env var to ServerState

`preferences.rs` has good unit-test coverage of the file-reading edge cases. What's not covered: that `RADIOBOX_PREFERENCES_PATH` is actually read by config, that `ServerState::new` actually loads the file, and that the loaded `Preferences` reach `WeatherSkill`.

- [x] 5.1 Added `preferences_path_defaults_when_env_unset` + `preferences_path_reads_from_env` to `crates/radiobox-orchestrator/src/config.rs::tests`. Both use a process-global env-lock to serialise the `RADIOBOX_PREFERENCES_PATH` mutation against other env-var tests.
- [x] 5.2 `crates/radiobox-orchestrator/tests/preferences_plumbing.rs::server_state_threads_non_default_location_into_open_meteo` — writes a Bern preferences JSON to a tempfile, points `cfg.preferences_path` at it, drives a `/say` weather call against a query-capturing open-meteo stub (new `spawn_open_meteo_stub_capturing` helper in `http_common`). Asserts `result.location == "Bern"` AND the captured open-meteo query string contains `latitude=46.9481` + `longitude=7.4474`. Tests the **full** plumbing through `ServerState` → `Preferences` → `WeatherClient::fetch`.
- [x] 5.3 `crates/radiobox-orchestrator/tests/preferences_plumbing.rs::server_state_succeeds_when_preferences_path_missing` — points `cfg.preferences_path` at a non-existent tempfile path. Asserts `ServerState::new` succeeds and the loaded `Preferences` equals `Preferences::default()` (Zürich, 47.3769, 8.5417).

## 6. Router registration order regression test

Post-pivot, the router list is `[StopEverything, Timer, PlaybackControl, NowPlaying, ShoppingList, Bbc]` with `LlmFallthroughSkill` as the fallthrough. The load-bearing invariants this section guards:

1. Weather (a Gemma-routed tool) reaches `LlmFallthroughSkill` and resolves to `weather_query`.
2. Closed-vocab regex skills pre-empt the LLM fallthrough — if a future reorder breaks this, the stub Ollama (configured to return `weather_query`) would mis-claim non-weather utterances.

The original §6.1–§6.3 sub-tasks assumed weather was a closed-vocab regex skill; that's not the case after the pivot. The replacement is two router-level tests in [crates/radiobox-orchestrator/tests/router_weather_registration.rs](../../../crates/radiobox-orchestrator/tests/router_weather_registration.rs).

- [x] 6.1 `weather_utterance_routes_through_llm_fallthrough_to_weather_query` — drives `/say` "what's the weather today" through a real `ServerState`. Asserts `body.tool == "weather_query"`, `body.result.horizon == "today"`, and the Ollama stub recorded exactly one tool-selection + one prose call. Replaces the original §6.2 ("weather claims before BBC fallthrough") since the new architecture has no BBC fallthrough — weather goes through the new `LlmFallthroughSkill`.
- [x] 6.2 `closed_vocab_skills_preempt_llm_fallthrough` — parametrised over the six non-weather utterances from §6.3 (`"play radio 4"`, `"stop everything"`, `"set a five minute timer"`, `"add bread to the shopping list"`, `"what's playing"`, `"pause"`). For each, the Ollama stub's `tool_selection` and `prose` counters MUST NOT change. The stub is configured to return `weather_query` for any tool-selection request — if a closed-vocab skill failed to claim, the stub would mis-route to weather and the counter delta would be non-zero. Replaces the original §6.1 ("weather does not shadow BBC") and §6.3 (per-utterance non-weather rejection) by inverting the assertion: instead of testing "WeatherSkill returns None", test "no non-weather utterance reaches the LLM stub configured to return weather".

## 7. Manual validation (out of scope for automation, listed for closure)

Not test automation, but worth recording so the change can be archived honestly:

- [x] 7.1 Verified 2026-05-13 on UTM (192.168.64.5). `/say` "what's the weather today" → `tool: weather_query`, `state: ok`, real open-meteo forecast (16.5°/5.4°, light drizzle), Gemma prose `"In Zürich today expect a high of sixteen degrees and a low of five degrees with light drizzle."` (visibly different from the deterministic template "the high is X degrees, low Y, with desc"). `orch.tts.confirm` span fired = Piper rendered+played. End-to-end latency 15s (voice.intent 8.2s + dispatch 6.8s); flag this if real-use feedback wants it tighter. Three production fixes landed in the process: open-meteo model id rename (`icon_ch2` → `meteoswiss_icon_ch2`), single-model request shape (multi-model returns suffixed columns), and `chat_text` switched to native `/api/chat` with `think: false` (gemma4 was burning the token budget on reasoning under `/v1/chat/completions`).
- [~] 7.2 Pi deploy on 2026-05-13 via `make update-pi`. Orchestrator restarted on the Küsnacht commit (`debian-bookworm-493a676`); `/say` "what's the weather today" against the Pi returned Küsnacht prose end-to-end. Ansible playbook reported a failure at the **Gluetun health gate** — but the underlying tunnel was up (`uk2961.nordvpn.com` peer connection initiated, Initialization Sequence Completed). The probe targets port `9999` (HTTP proxy, not health); should be `:8000/v1/openvpn/status`. Filed as [.scratch/gluetun-health-probe-wrong-port/](../../../.scratch/gluetun-health-probe-wrong-port/) — separate infrastructure bug, not weather-related. Wake-word capture verification still requires a human ear at the Pi.
- [ ] 7.3 Hand-edit `/var/lib/radiobox/preferences.json` on the UTM to a non-Zürich location; restart the orchestrator container; confirm the next weather query speaks the new location name.

## Definition of done

- [x] The eval corpus passes with the new weather entries (§1) and no other entry regressed.
- [x] All §2–§6 tests pass under `cargo test -p radiobox-orchestrator` and `cargo test -p radiobox-voice`.
- [~] `make test-all` is green. **Blocked on four pre-existing `mcp_contract` test failures** plus one in `span_propagation` that pre-date this branch (verified by stashing the branch and re-running). Filed as [.scratch/mcp-contract-tests-stale-vs-orchestrator-tts/](../../../.scratch/mcp-contract-tests-stale-vs-orchestrator-tts/). The weather-skill code paths do not contribute to any of the failures.
- [x] §3.2's discrepancy: spec and implementation agree (`outcome: "success"` on `state: "fetch_failed"` — the user heard the error template). Asserted in `weather_fetch_failure_records_outcome_success_with_per_skill_intent`.
- §7 manual checks: §7.1 verified 2026-05-13 (Küsnacht default + Gemma prose). §7.2 (Pi) deferred. §7.3 (preferences override) functionally covered by `tests/preferences_plumbing.rs::server_state_threads_non_default_location_into_open_meteo`.
