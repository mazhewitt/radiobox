## Why

Roadmap slice **S5 — Weather skill** (see [design/ROADMAP.md](../../../design/ROADMAP.md#L141)). The first INFO-pattern skill in Radiobox: closed-vocab regex match → external API → **Gemma composes a free-form prose response** rather than emitting a tool call. Until now Gemma's role has been "pick a tool, fill its arguments"; this slice opens a second role for the model — turn structured data into one short spoken sentence — and establishes the pattern that future INFO skills (maths, recipe queries) will reuse.

It also retires "what's the weather" as the canonical example of an unresolvable utterance. The system prompt's "refuse weather" clause is kept as defence-in-depth for any phrasing the skill regex misses, but the user-visible behaviour for the documented phrasings is now "speak the forecast", not "I couldn't understand".

Written retroactively against the implementation that shipped on `claude/add-weather-skill-SshUo`. Tasks list omitted intentionally — the work is done; this change exists for the spec record.

## What Changes

- **NEW** `WeatherSkill` ([crates/radiobox-orchestrator/src/skills/weather.rs](../../../crates/radiobox-orchestrator/src/skills/weather.rs)) registered in the `SkillRouter` ahead of `BbcSkill` so closed-vocab weather phrasings never reach the BBC LLM fallthrough.
  - Anchored regex routes for `what'?s the weather (like)? (today|tomorrow|this week)`, `weather (today|tomorrow|...)`, `is it going to rain (today|tomorrow)`, `how warm is it (today)`, `what'?s the forecast (today|tomorrow|this week)`. `try_dispatch` returns `None` for anything outside this surface, so the router keeps falling through.
  - No new entries in Gemma's tool surface. The skill is regex-routed start-to-finish; the LLM is invoked only to compose prose from already-fetched data.
- **NEW** `WeatherClient` ([crates/radiobox-orchestrator/src/weather_client.rs](../../../crates/radiobox-orchestrator/src/weather_client.rs)) talks to open-meteo's free public API with `models=meteoswiss_icon_ch2,meteoswiss_icon_ch1` (MeteoSwiss ICON-CH, with the older variant as automatic fallback). Hard 3-second HTTP timeout. The call runs in the root netns — no SOCKS proxy, no resolver involvement, no UK VPN dependency.
- **NEW** prose-composition path in `radiobox-voice`: [`ollama::chat_text`](../../../crates/radiobox-voice/src/ollama.rs) is a sibling of `ollama::chat` that POSTs to `/v1/chat/completions` with no `tools`/`tool_choice` and returns the model's `content` string verbatim. Reuses the existing `keep_alive` and model configuration so the warm-cache discipline established in `project_ollama_openai_compat_keep_alive` is preserved.
- **NEW** `Preferences` JSON file ([crates/radiobox-orchestrator/src/preferences.rs](../../../crates/radiobox-orchestrator/src/preferences.rs)) at `$RADIOBOX_PREFERENCES_PATH` (default `/var/lib/radiobox/preferences.json`). Schema is versioned (`version: 1`). Holds the default weather location only for now; future user-scoped preferences live here too. Missing or malformed file → log a warn and use defaults — same policy as the timer state file. Default ships as Zürich (47.3769, 8.5417).
- **NEW** orchestrator config field `preferences_path` plumbed from `RADIOBOX_PREFERENCES_PATH`; loaded once at server start, wrapped in `Arc<Preferences>` and passed to `WeatherSkill::new`.
- **MODIFIED** [crates/radiobox-orchestrator/src/server.rs](../../../crates/radiobox-orchestrator/src/server.rs) — `ServerState` builds the `WeatherClient` and loads `Preferences` at startup; the skill router constructs `WeatherSkill` between `ShoppingListSkill` and `BbcSkill`.
- **MODIFIED** activations buffer: `intent.skill: "weather"` is now a recognised value alongside the existing per-skill ids. `intent.via` is `"regex"` (the skill matched via its regex; the LLM call for prose composition is not a tool-selection LLM call and so does not promote the via to `"llm"`).
- **MODIFIED** system prompt's "refuse weather" clause is intentionally kept. The regex skill claims well-formed weather questions before the prompt ever sees them; the clause remains as defence-in-depth for phrasings the regex misses (so the fall-through is "polite refusal", not "the LLM invents a forecast"). This is a deliberate redundancy.
- **MODIFIED** [design/ROADMAP.md](../../../design/ROADMAP.md#L141) status line for S5 notes the LLM-prose composition pattern.

### Failure modes and fallback

The skill always speaks something. The decision tree is:

1. open-meteo fetch fails (timeout, non-2xx, malformed response) → speak a deterministic English error template (`"I couldn't reach the weather service for <location> just now."`) and record `state: "fetch_failed"` with the error in the activation. No Gemma call is made.
2. open-meteo succeeds but Gemma errors or exceeds the **4-second soft timeout** for prose composition → fall back to a deterministic English template summarising the same forecast (e.g. `"In Zürich today, the high is 18 degrees, low 9, with mostly sunny."`). Record `state: "ok"` with the template prose in `spoken`.
3. Both succeed → speak the Gemma-composed prose.

The 4-second prose timeout is deliberately tight: the user is waiting for a spoken reply, and the deterministic template is acceptable. The 3-second open-meteo timeout sits inside that budget so the worst-case latency before the user hears anything is bounded.

### Spoken-response path

The skill speaks the prose directly via `dispatch_confirmation` (the same seam introduced by S2 / skills-router and used by `ShoppingListSkill`). `SkillOutcome.confirmation` is `None` so the router doesn't double-speak. `should_unpause_after` is `true` so the radio resumes once the spoken reply finishes — consistent with the skills-router convention.

Variable-length prose means **Piper TTS** renders every weather response; no canned-WAV short-circuit applies (the satellite manifest has no `weather_*` entries and adding them is impossible by construction — the prose is generated per-call). This is the first non-trivial Piper-only confirmation path in production.

## Capabilities

### New Capabilities

- **`weather-forecast`** — the user can ask Radiobox for the current or near-future weather forecast and hear a short spoken sentence summarising it. Closed-vocab today; multi-day deep dives, weather alerts, and air-quality are explicitly out of scope (see ROADMAP S5 *Does not ship*).

### Modified Capabilities

- **`speech-understanding`** — the "no tool matches" scenario can no longer use `"What's the weather tomorrow"` as its canonical unresolvable example, since well-formed weather phrasings now resolve to `weather_query`. Delta swaps that example for a phrasing that genuinely has no skill (`"What's the meaning of life"`).
- **`activations-buffer`** — adds `weather` to the recognised set of `intent.skill` values; the forward-compatibility clause already covers it, but the recognised-list enumeration is updated for documentation parity with `WeatherSkill` shipping.

## Impact

- **Code**: ~1100 LOC added (skill + client + preferences + tests); ~150 LOC of preference plumbing in `config.rs` + `server.rs`. No code removed — this is a pure addition.
- **Wire format**: existing HTTP endpoints unchanged. New `result` envelope shape on the orchestrator's `/listen` and `/say` responses when the weather skill claims: `{ command: "weather_query", state: "ok" | "fetch_failed", horizon, location, spoken, forecast }`. The `weather_query` tool name is internal — it's never registered with Gemma (the skill is regex-routed) and isn't part of the MCP tool surface. It exists only as the `intent.command` value in activation records and the `tool` field in the response envelope.
- **Configuration**: one new env var `RADIOBOX_PREFERENCES_PATH` (optional; default `/var/lib/radiobox/preferences.json`). No new secrets.
- **External dependencies**: open-meteo is a free public API with no authentication, no per-key quotas (community-soft-limited), and no terms requiring a UK egress. The skill runs in the root netns, so the NordVPN constraint that gates BBC content does not apply.
- **Deployment**: no Quadlet changes; the orchestrator container picks up the new module on next image rebuild. The `preferences.json` file is **not** shipped by the deploy stack — first-boot falls through to the baked Zürich default. Deploy plumbing for an operator-overridable `preferences.json` is a follow-up.
- **Latency**: warm path is bounded by open-meteo (≤3s) + Gemma prose (≤4s) + Piper TTS for the resulting sentence. Worst-case before first audio: ~7s in the timeout-fallback branch (where Gemma was about to time out and we render the template via Piper instead). Expected median is well under 3s.
- **Risk**: Low.
  - The skill is registered before `BbcSkill`, so a regex misfire would shadow a legitimate BBC query. Mitigation: anchored regexes (`^…$`) plus the `rejects_non_weather` unit test that pins `"play radio 4"`, `"stop everything"`, `"set a five minute timer"`, etc. as non-matches.
  - open-meteo soft rate limit could throttle in pathological loops. Mitigation: the human-utterance cadence is not pathological; no client-side cache yet.
  - The Gemma "refuse weather" prompt clause could theoretically refuse our prose-composition request. Mitigation: the prose call uses `chat_text` with a fresh system prompt that frames the task as "summarise this JSON for a household assistant" — different role, no refusal observed in testing, and the deterministic template kicks in if the model returns empty or errors.
- **Architectural decisions captured**:
  - First evidence that the post-S2 skill seam scales to the INFO pattern as designed.
  - Establishes `Preferences` as a separate runtime concern from `Config` (immutable env-derived) and from per-feature state files (`timer_state.json` etc.) — user-scoped config that the operator can edit lives here.
- **Out of scope**: deploy stack changes for `preferences.json`, multi-location support, weather alerts, air-quality, hourly granularity, location auto-detection.

## Phase

Phase 3 (on-host containers). Pure orchestrator addition; no satellite, resolver, or wakeword changes.
