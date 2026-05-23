## Context

The weather skill landed via `2026-05-13-weather-skill` and has been running in production on the Pi (kitchen install) and the UTM dev mirror since 2026-05-13. The Phase 2 dispatch path is:

1. Wakeword → ASR → `/listen` turn submitted to orchestrator
2. Gemma tool-selection emits `weather_query(horizon, heard_text)` (~8 s)
3. `dispatch_weather` calls `WeatherClient::fetch` against `api.open-meteo.com` (~1 s success; 3 s timeout)
4. Gemma prose composition via `ollama::chat_text` with `WEATHER_PROSE_SYSTEM` and a 4 s timeout (~5 s)
5. Piper TTS renders the prose, satellite plays it (~1 s)

Total ~15 s wall-clock from wake-ack to first phoneme of the forecast. Three friction points from manual validation drive this change — captured in the scratch issues under `.scratch/weather-fetching-interstitial/`, `.scratch/weather-no-retry-on-transient-fetch-fail/`, and `.scratch/weather-week-summary-needs-narrative/`.

The relevant code is concentrated in [`crates/radiobox-orchestrator/src/skills/weather.rs`](../../../crates/radiobox-orchestrator/src/skills/weather.rs) (≈ 520 lines), with the canned-WAV satellite seam in [`crates/radiobox-orchestrator/src/satellite_client.rs`](../../../crates/radiobox-orchestrator/src/satellite_client.rs) (`play_canned`), the canned-id lookup in [`crates/radiobox-orchestrator/src/canned_lookup.rs`](../../../crates/radiobox-orchestrator/src/canned_lookup.rs), and the baked manifest at [`sounds/canned/manifest.toml`](../../../sounds/canned/manifest.toml).

## Goals / Non-Goals

**Goals:**

- Cut perceived silence on the weather turn from ~9 s (post-ack to first prose phoneme) to ≤ 1 s via a canned interstitial dispatched at the start of `dispatch_weather`.
- Convert single transient open-meteo failures from user-visible "couldn't reach" errors into successful responses by retrying once with a short backoff inside `WeatherClient::fetch`.
- Surface the full underlying error chain in WARN logs so future investigations see the DNS/TLS/connection-reset cause, not the truncated top-level Display.
- Replace the single-sentence `Today` and `Tomorrow` responses with intraday "story" narratives that name what the weather is doing now (Today) or across the morning/afternoon/evening (Tomorrow), using relative time phrasing.
- Replace the flat one-sentence `ThisWeek` summary with a per-day clause-per-day shape, even taper across all five days.

**Non-Goals:**

- Per-query named-location override ("weather in Flims"). Tracked separately in [`.scratch/weather-voice-location-override/`](../../../.scratch/weather-voice-location-override/README.md) because it introduces a new tool-schema field and a geocoder.
- Client-side forecast cache. Design.md of the original change rejected this for cadence reasons; it remains rejected — the retry layer is the correct response to transient hiccups.
- Streaming TTS or partial-prose dispatch. Heavier-lift alternative; non-goal for now.
- Clock-time phrasing ("rain arriving at 4pm"). The user prefers relative phrasing ("rain arriving this afternoon"); clock times can be revisited later if relative phrasing feels too vague.
- Severe-weather alerts and minute-by-minute precipitation nowcasts.
- A "preparing your forecast" hot-key in voice prompts — the interstitial is post-tool-selection, not pre-tool-selection.
- Deterministic per-day narrative grouping. The previous draft proposed a `group_days` change-point helper; that work is replaced by letting Gemma shape the prose from the raw forecast.

## Decisions

### Decision 1 — Interstitial trigger seam: inside `dispatch_weather`, before `WeatherClient::fetch`

Rationale: the original design.md "Open Question #2" floated three trigger points (post-tool-selection ≈ 8 s in; every `/listen` turn generically; or inside dispatch). The first is too late (8 s of silence already burned); the second is too eager (non-weather turns shouldn't say "fetching the weather"); the third is the only seam that fires *after* the turn has been routed to weather but *before* the next ~6 s of network and LLM work. The scratch issue (`weather-fetching-interstitial/README.md`) explicitly endorses option 3.

Implementation: at the top of `dispatch_weather`, after the horizon parse and before `weather_client.fetch`, fire `state.satellite_client.play_canned("weather_fetching")` as fire-and-forget (the existing `play_canned` returns immediately on 202; failures map to a WARN, never propagate).

### Decision 2 — Interstitial fires only on the audio channel

Rationale: the acceptance criteria in the scratch issue and the `/say` integration tests expect text-only callers to be unaffected. WhatsApp inbound (`wa_reply_to: Some(_)`) also must not trigger satellite audio — it's a non-audio channel. Today the `OrchestratorContext` has only `wa_reply_to` as a channel discriminator; `/say` and `/listen` both leave it `None`. That's not enough to tell voice from text.

Chosen mechanism: introduce a `Channel` discriminator on `OrchestratorContext`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// Wakeword → ASR → /listen. Speaks via satellite canned WAVs + Piper.
    Voice,
    /// HTTP /say (test harness, scripted utterances). Renders prose to the
    /// response body; satellite is silent.
    Say,
    /// WhatsApp inbound. Fans out reactions + reply to `wa_reply_to`.
    Whatsapp,
}
```

The `/listen` handler constructs `OrchestratorContext { channel: Voice, .. }`; `/say` constructs `Say`; `whatsapp_inbound.rs` constructs `Whatsapp` and continues to set `wa_reply_to`. `dispatch_weather` checks `ctx.channel == Channel::Voice` before firing the interstitial.

Alternatives considered:
- *Detect by inspecting `state.satellite_client` for a real backend* — fragile; the test harness mocks the satellite and would falsely register as audio. Rejected.
- *Use `wa_reply_to.is_some()` only, treat the rest as audio* — silently fires satellite audio during `/say` integration tests; surprising for any future non-voice channel. Rejected.
- *Pass a per-skill `audio_capable: bool` flag through the resolver* — entangles routing with channel; the channel is a turn-level fact, not a skill-level one. Rejected.

The `Channel` discriminator is small (one field, one enum, three callsites in `server.rs` for `/listen`, `/say`, `whatsapp_inbound`) and replaces an implicit invariant with an explicit one. Future skills that want audio-only behaviour reuse the same field.

### Decision 3 — Canned phrase id `weather_fetching`, baked text "Checking the forecast."

Rationale: short (≈ 1.0 s rendered through Piper en_GB-northern_english_male-medium), unambiguous, doesn't sound like an ack ("right you are") that could be confused for a complete response. Picked over "Let me check the weather." (longer, more conversational) and "Just a moment." (too generic) because it names the task without the conversational "let me" filler. Confirmed with the user 2026-05-23.

The id goes in a new `[interstitials]` section of `sounds/canned/manifest.toml` (consistent with the `[markers]` / `[acks]` / `[playback]` grouping). `canned_lookup::build_lookup` does NOT add a row — `canned_lookup` is for `dispatch_confirmation` short-circuits where the orchestrator hands a string and the lookup picks the id. The interstitial is dispatched by id directly via `satellite_client.play_canned("weather_fetching")`, so it doesn't need a row in the lookup table. The manifest-drift test (`tts_canned_lookup_matches_manifest`) must be updated to allow ids that are referenced via direct `play_canned` calls — see Task list.

Alternatives considered:
- *Reuse an existing ack ("Searching.")* — too vague for weather, and `[markers]/searching` is already used by other skills. Rejected.
- *Bake several variants and pick at random* — over-engineering; one is enough. Rejected per [`feedback_no_overengineering`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_no_overengineering.md).

### Decision 4 — Retry policy: one retry, 300 ms backoff, inside `WeatherClient::fetch`

Rationale: matches scratch issue's recommendation. Cheap (10 lines), bounded (worst-case wall-clock 3 + 0.3 + 3 = 6.3 s, still inside the 4 s prose budget *that runs afterward* — total turn budget grows but the prose-comp timeout is independent). Caters for the most common open-meteo hiccup (single TLS retry succeeds).

Implementation sits inside `WeatherClient::fetch`, not at the dispatch level, so all callers (current + future) benefit and the dispatch-level state machine stays simple. The retry triggers on any `reqwest::Error` and on non-2xx status codes (i.e. exactly what currently maps to `Err(_)` at the dispatch site).

Alternatives considered:
- *Two retries* — pushes worst-case to 9.6 s; into territory where the user re-asks. Rejected.
- *Exponential backoff* — adds complexity for no real benefit at the one-retry budget. Rejected.
- *Per-host cooldown / circuit breaker* — over-engineered for a free public API with sporadic hiccups; revisit only if measured failure rate justifies it. Rejected.

### Decision 5 — Log shape: `err = ?e.context("open-meteo fetch failed")` (full anyhow chain)

Rationale: scratch issue. The current `warn!(err = %e, ...)` truncates to the top-level Display; the underlying reqwest cause (TLS/DNS/reset) is lost. Switching to the `Debug`-style alternate (`{e:#}`) or `?e.context(...)` surfaces the full chain. Pick `?e.context("...")` over `format_args!("{e:#}")` because it composes with `anyhow::Context` already present in the codebase and produces a structured WARN field that downstream log shippers parse uniformly.

### Decision 6 — Fetch hourly data for `Today` and `Tomorrow`; keep daily-only for `ThisWeek`

Rationale: the "tell me a story" UX for `Today` and `Tomorrow` needs intraday resolution — what is it doing *now*, what's coming next, when does the rain arrive. Open-meteo's `hourly` block (`temperature_2m`, `precipitation`, `weather_code`, `apparent_temperature`) plus `current_weather=true` provides exactly this, in the same response as the daily block. For `Today` we use `current_weather` for "currently" and slice the hourly array from the user's current local hour onward. For `Tomorrow` we slice the hourly array for tomorrow's 24 hours (no anchoring — whole day). For `ThisWeek` hourly data is unnecessary (one clause per day; daily aggregates are enough) and adds ~5× payload, so the request stays daily-only.

Request shape:

```
GET https://api.open-meteo.com/v1/forecast
  ?latitude=47.31805&longitude=8.58401
  &timezone=auto
  &models=meteoswiss_icon_ch2
  &current_weather=true                  ← Today / Tomorrow only
  &hourly=temperature_2m,precipitation,weather_code,apparent_temperature  ← Today / Tomorrow only
  &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum
  &forecast_days=1                       ← Today
  &forecast_days=2                       ← Tomorrow
  &forecast_days=5                       ← ThisWeek
```

`timezone=auto` is essential: it makes open-meteo return hourly timestamps and "today/tomorrow" boundaries in the location's timezone, so the orchestrator's local-hour slice operation lines up with the user's wall clock.

Alternatives considered:
- *Always fetch hourly* — wasted bytes on the ThisWeek path, and the ThisWeek prompt would need to ignore hourly anyway. Rejected.
- *Use a separate `minutely_15` block for sub-hour precipitation* — too fine-grained for relative phrasing ("this afternoon"); doesn't change the response shape. Rejected.
- *Fetch hourly only for Today, not Tomorrow* — but the user explicitly asked for a story for tomorrow too. Rejected.

The `Forecast` struct gains an optional `hourly: Option<HourlyForecast>` field and an optional `current: Option<CurrentWeather>` field. Tomorrow's hourly slice is computed from the hourly array at decode time using the `time` array's date-equality check against tomorrow's local date. The existing `forecast_days` and daily fields are unchanged.

### Decision 7 — Per-horizon prose prompts; pass current local time to Gemma for Today

Rationale: the user wants three distinct response shapes. The previous draft proposed one shared prompt with horizon-driven length variation; the new UX is more divergent than that — Today needs "from-now" anchoring with hourly detail, Tomorrow needs whole-day morning/afternoon/evening shape, ThisWeek needs even per-day taper. Three explicit prompts (`WEATHER_PROSE_SYSTEM_TODAY`, `WEATHER_PROSE_SYSTEM_TOMORROW`, `WEATHER_PROSE_SYSTEM_WEEK`) are cleaner than one prompt with branchy instructions.

All three prompts share the existing "British English, no markdown, no quotes, 'degrees' not '°C', round numbers, mention the location by name" rules.

Per-horizon delta:

- **`Today`**: "Tell a short story of the weather from now through the rest of today. Start with the current conditions, then describe what's expected through the rest of the day using relative phrasing (this morning, this afternoon, this evening, overnight). Mention temperature trends and any precipitation timing. Two to four sentences."
  - The user-content message includes: the location, the current local time (e.g. `15:42`), `current_weather` from open-meteo, and the hourly array sliced from the current hour to end-of-day. Gemma sees only future hours, so the narrative can't accidentally talk about earlier-today weather.
- **`Tomorrow`**: "Tell a short story of tomorrow's weather across morning, afternoon and evening, using relative phrasing rather than clock times. Mention temperature highs and lows and any precipitation timing. Two to four sentences."
  - The user-content message includes the location, the date label (e.g. `Saturday`), tomorrow's daily summary, and tomorrow's 24-hour hourly slice.
- **`ThisWeek`**: "Produce one short clause per day for the next five days, naming each weekday. Keep each day's clause short — a precipitation hint and the high temperature is enough. Even taper across all days. One to three sentences total."
  - The user-content message includes the location, the date label of day 0, and the 5-day daily aggregates.

The "current local time" for the Today prompt is computed by the orchestrator from `chrono::Local::now()` (the Mac Studio's clock + the location's `timezone=auto` from the open-meteo response; in practice these coincide because both the Mac Studio and the kitchen Pi run on Europe/Zurich, per [`project_deployment_single_household`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_deployment_single_household.md)).

Alternatives considered:
- *Single prompt with horizon as a structured field* — produces less predictable output across three quite different shapes. Rejected.
- *Embed the slicing logic in the prompt and pass the full hourly array* — wastes tokens and lets Gemma drift; pre-slicing is deterministic and cheaper. Rejected.

### Decision 8 — Deterministic template fallback: simple per-horizon shapes, no grouping

Rationale: the previous draft proposed a deterministic `group_days` helper for ThisWeek change-point narration. That's gone — the user opted for "let Gemma decide" on grouping, so the template doesn't need to mirror Gemma's output. The template is Plan B for Gemma failures (rare); its job is to be intelligible, not match the prose shape.

Per-horizon template shapes (unchanged from the original 2026-05-13 weather-skill ship, except for the unified one-sentence `ThisWeek` line):

- **`Today`**: `"In <location> today, the high is <hi> degrees, low <lo>, with <description>."`
- **`Tomorrow`**: `"Tomorrow in <location>, the high is <hi> degrees, low <lo>, with <description>."`
- **`ThisWeek`**: `"In <location> this week, highs around <X>, lows around <Y>, <rain-clause>."` where `<rain-clause>` is `"with rain on some days"` if any day has `precipitation_mm >= 1.0`, otherwise `"mostly dry"`.

The template never reads the hourly block; it ignores it. The §4 unit tests cover these shapes already (modulo the now-removed grouping work).

## Risks / Trade-offs

- **Risk: canned-WAV manifest drift between dev and Pi.** The bake step (`scripts/bake-canned.sh`) must run and the new `sounds/canned/weather_fetching.wav` must be committed before the orchestrator deploy lands. → Mitigation: include `make canned` in the task list and commit the WAV. The Quadlet deploy ships the satellite container with the baked sounds dir; no separate fan-out.
- **Risk: interstitial fires but the prose then arrives < 1 s later** (open-meteo cache hit + Gemma cache hit), and the user hears two overlapping speakers. → Mitigation: the canned-ack ALSA sink is independent of the prose Piper sink ([`project_pi_audio_three_sinks`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_pi_audio_three_sinks.md)); overlap is audible but brief (~1 s) and rare. Not worth a serialisation barrier; revisit if user reports.
- **Risk: retry pushes the §4 fetch-timeout test from 3.5 s upper bound to ~6.8 s.** → Mitigation: relax the bound (cheap), or keep the test ignored as it is today (scratch issue notes both options are acceptable).
- **Risk: `Channel` enum becomes a sprawling per-skill flag set.** → Mitigation: keep the enum narrow (three values only) and reject growth without a concrete second user. Document the channel-level contract in `OrchestratorContext`'s doc-comment.
- **Trade-off: the interstitial says "let me check the weather" even when the eventual outcome is `fetch_failed` ("I couldn't reach the weather service…").** That sequence sounds slightly odd but is honest. Mitigation: none — fixing it would require knowing the fetch outcome at interstitial dispatch time, which defeats the whole point.

## Risks / Trade-offs (additions for the story-prose UX)

- **Risk: Gemma takes longer than the 4 s prose-comp timeout on the Today/Tomorrow story prompts** (more input tokens from hourly array + longer expected output). → Mitigation: the hourly array for Today is sliced to ≤ 24 entries (and shrinks as the day progresses); the template fallback exists for genuine timeouts. If timeout rate spikes, revisit the prose-comp budget separately; do not raise it speculatively here.
- **Risk: relative phrasing ("this evening") becomes ambiguous when the user asks at 11pm.** → Mitigation: the Today prompt is anchored on the orchestrator's current hour, and the hourly slice is "from now onward". When that slice is empty (asked after the last forecast hour), `dispatch_weather` SHALL skip Today and call the Tomorrow path instead. Captured in the spec.
- **Risk: timezone mismatch between Mac Studio clock and open-meteo's `timezone=auto`.** → Mitigation: rely on `current_weather.time` from the response (open-meteo's view of "now") rather than the orchestrator's local clock, so anchoring is consistent with the data even on clock skew.

## Migration Plan

1. Land the canned-manifest addition + `make canned` run + committed WAV first (independent commit so the satellite has the asset before the orchestrator references it).
2. Land `Channel` enum on `OrchestratorContext` + callsite updates in `server.rs` (`/listen` → `Voice`, `/say` → `Say`, `whatsapp_inbound.rs` → `Whatsapp`). This is a pure refactor; no behaviour change.
3. Land `WeatherClient::fetch` retry + log-chain change. Independent of (1) and (2); deploy and observe failure rate.
4. Land the hourly + `current_weather` fetch shape and the `Forecast` struct additions. Pure data-layer change; no UX impact yet.
5. Land `dispatch_weather` interstitial dispatch (depends on 1 + 2).
6. Land the three per-horizon prose prompts + user-content building (depends on 4).
7. UTM smoke pass per [`reference_utm_deploy`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/reference_utm_deploy.md), then Pi.

Rollback: revert the orchestrator container tag (per [`feedback_image_tag_pinned_in_group_vars`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_image_tag_pinned_in_group_vars.md)) — none of these changes touch persistent state or schemas.

## Open Questions

None — design is fully resolved.
