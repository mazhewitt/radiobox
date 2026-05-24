## Why

Today `weather_query(horizon)` is location-blind on the wire — the forecast always targets the household default in `preferences.json` (Küsnacht). A common ad-hoc voice ask, "what's the weather in Flims" or "is it sunny in Lugano this weekend", silently returns Küsnacht's forecast instead. Per-query location override is a small, well-scoped addition that closes the most-asked gap surfaced in UTM manual validation (issue [`.scratch/weather-voice-location-override`](../../../.scratch/weather-voice-location-override/), 2026-05-13). The household is still fixed in Küsnacht (see [`project_deployment_single_household`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_deployment_single_household.md)); this change adds *one-shot* per-query location, not voice-writeable defaults.

Phase 3 (Quadlet-on-VM) work; no deployment-shape change. The weather skill is brain-side only — no Tier 2/3 surface involved.

## What Changes

- **Tool schema gains `location?: string`** on `weather_query`. Optional; omitted when the user doesn't name a place. Plumbed through `WeatherQueryArgs`, `Command::WeatherQuery`, `ResolvedPlayable::WeatherQuery`, and `dispatch_weather`.
- **New `Geocoder` helper** (sibling of `WeatherClient`, same module) calls open-meteo's geocoding API (`https://geocoding-api.open-meteo.com/v1/search`) with an in-memory `Mutex<HashMap<lowercased_name, GeocodeHit>>` cache pre-seeded with the household default. No persistence, no API key.
- **Geocode runs in parallel with the `weather_fetching` interstitial** so cold-cache lookup latency hides behind the existing pre-fetch acknowledgement.
- **Country-bias + global-fallback resolution policy**:
  1. No tool `location` → use `preferences.json` default (Küsnacht).
  2. Tool `location` set → `?name=X&count=5&language=en`. Pick the first result whose `country_code` is in the bias list; else pick `results[0]`; else (empty / HTTP error / timeout) speak `"I couldn't find <X>."` and continue with the normal failure-template path.
- **Bias list lives in `preferences.json`** as `geocode_country_bias`, defaulting to `["CH","DE","IT","FR","AT"]`.
- **Both weather prompts updated** — the aggregator's `WEATHER_PROMPT_FRAGMENT` *and* the picker-scoped `WEATHER_SCOPED_SYSTEM_PROMPT` — with the location-extraction rule plus an explicit "omit `location` when the user doesn't name a place" example. Both paths must reach the new behaviour.
- **Spoken prose uses the geocoder's canonical name**, not the user's spoken string. This corrects ASR mistranscriptions ("Loogarno" → "Lugano") at the cost of occasionally substituting "Flims-Dorf" for "Flims"; see [design.md](design.md) "canonical vs spoken name".
- **Outcome envelope** records the *served* location (canonical name) in both `result.location` and `activation_args.location`.
- **Picker corpus rows** for "weather in <place>" patterns are added so the classifier still routes location-bearing weather phrasings to the weather skill (coupled to the in-progress [`picker-classifier-corpus-growth`](../../../.scratch/picker-classifier-corpus-growth/) work). 2–3 named-location WAVs recorded for the eval corpus.

Out of scope:
- Voice-writeable default location ("set my default to Bern") — rejected by `weather-skill`'s design.md per single-household design.
- Persistent location alias list.
- Wider bias list (e.g. global) — handled by the global-fallback branch instead.

## Capabilities

### New Capabilities

(None.)

### Modified Capabilities

- `weather-forecast`: tool schema gains optional `location`; the orchestrator geocodes per-query location names and serves the forecast for the resolved coordinates; failure to resolve a named location speaks a "I couldn't find" template; default-location queries are unchanged.

## Impact

- **Code touched**:
  - [`crates/radiobox-common/src/tool_schemas.rs`](../../../crates/radiobox-common/src/tool_schemas.rs) — `WeatherQueryArgs::location: Option<String>`.
  - [`crates/radiobox-common/src/skill_prompts.rs`](../../../crates/radiobox-common/src/skill_prompts.rs) — `WEATHER_PROMPT_FRAGMENT` + `weather_query_schema()`.
  - [`crates/radiobox-voice/src/types.rs`](../../../crates/radiobox-voice/src/types.rs) — `Command::WeatherQuery` + `ResolvedPlayable::WeatherQuery` carry `location`.
  - [`crates/radiobox-voice/src/{resolve.rs,tools.rs}`](../../../crates/radiobox-voice/src/) — pass-through plumbing.
  - [`crates/radiobox-orchestrator/src/preferences.rs`](../../../crates/radiobox-orchestrator/src/preferences.rs) — `geocode_country_bias` field with serde default.
  - [`crates/radiobox-orchestrator/src/weather_client.rs`](../../../crates/radiobox-orchestrator/src/weather_client.rs) — new `Geocoder` type alongside `WeatherClient`.
  - [`crates/radiobox-orchestrator/src/skills/weather.rs`](../../../crates/radiobox-orchestrator/src/skills/weather.rs) — `WEATHER_SCOPED_SYSTEM_PROMPT`, `dispatch_weather`.
- **External dependencies**: open-meteo geocoding endpoint (`geocoding-api.open-meteo.com`). Same provider as the existing forecast call; no key required; no rate limit documented for non-commercial use.
- **Wire compat**: optional field; aggregator-routed weather without `location` continues to resolve to default. Picker-routed weather with `location` is a new path.
- **Tests**: extend [`crates/radiobox-voice/tests/corpus_replay.rs`](../../../crates/radiobox-voice/tests/corpus_replay.rs); new unit tests in `weather_client.rs` for the `Geocoder`; new integration tests in `skills/weather.rs` mock-test channel `Voice` with location override; new schema test in [`crates/radiobox-orchestrator/tests/http_tool_schemas.rs`](../../../crates/radiobox-orchestrator/tests/http_tool_schemas.rs) asserts the optional `location` field shape.
- **Activations**: existing weather activation records gain a `location` field; back-compat read code must tolerate older records without it. Not a wire-compat concern since activations are read-only file artefacts.
- **Latency**: cold geocode adds one HTTPS RTT (~150–600 ms LAN-to-internet) but executes in parallel with the existing interstitial dispatch, so user-perceived wall-clock is unchanged on the happy path.
