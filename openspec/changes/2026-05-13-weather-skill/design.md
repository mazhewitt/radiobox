## Context

Roadmap S5 was always going to be the first INFO-pattern skill, but the original framing (in ROADMAP.md) left two questions open: (1) whether the response would be templated English or LLM-composed prose, and (2) whether the skill needed its own user-scoped config or could lean on environment variables. Both questions are now resolved by what shipped, and this design captures the rationale so the same pattern can be reused for S6 (maths) and the eventual recipe-side queries.

The S2 skills-router slice ([archived 2026-05-12](../../changes/archive/2026-05-12-skills-router/)) deliberately introduced the seam this slice uses: a `Skill` implementation returns a `SkillOutcome`, and `dispatch_confirmation` is the single place where prose-or-canned routing happens. WeatherSkill is the first user of that seam for *variable-length* prose; ShoppingListSkill (which arrived in S2) speaks short fixed phrases that hit the canned short-circuit.

A second prior decision shapes this slice: [`project_dev_ollama_local`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_dev_ollama_local.md) and [`project_ollama_openai_compat_keep_alive`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_ollama_openai_compat_keep_alive.md) established that the orchestrator targets Gemma via Ollama's OpenAI-compatible endpoint with an explicit keep-alive ping cadence. The prose-composition call has to use the same client surface, not invent a new one — otherwise the warm-cache discipline is duplicated.

## Goals / Non-Goals

**Goals:**

- Answer the documented weather phrasings ("today / tomorrow / this week" + "is it going to rain" + "how warm is it" + "what's the forecast") with a single short spoken sentence.
- Establish the INFO pattern (closed-vocab regex → external API → LLM-composed prose → fallback template) as a reusable shape inside the existing `Skill` trait — no new abstractions.
- Bound worst-case latency before the user hears something: 3s open-meteo timeout + 4s Gemma prose timeout, with a deterministic fallback at each step.
- Always speak something. A weather query that fails silently is a worse outcome than a slightly clipped template sentence — the user already asked a question.
- Default to Zürich (the current household location) without requiring any deploy-side configuration; allow operator override via a JSON file at a known path.
- Preserve the system prompt's "refuse weather" clause as defence-in-depth. The regex skill is the primary path; the prompt is the safety net for phrasings the regex misses.

**Non-Goals:**

- Multi-day deep dives ("hour-by-hour tomorrow"), weather alerts, air-quality, marine, or astronomy. ROADMAP S5 *Does not ship*.
- Multi-location support ("weather in London") or location auto-detection.
- A new tool surface for Gemma. The skill is regex-routed; Gemma is invoked once per call for prose composition, with no tools attached.
- A client-side cache for open-meteo responses. The human-utterance cadence does not need it; revisit if a runaway loop ever materialises.
- Deploy-stack plumbing for `preferences.json`. Filed as a follow-up; first-boot uses the baked Zürich default and that is correct for the current household.
- TTS pipeline changes. ROADMAP S5 floated streaming TTS for variable-length prose; not needed yet — the average Gemma response is one sentence and renders inside the 1-second Piper budget without streaming.

## Decisions

### LLM-composed prose, with deterministic template as fallback

**Decision.** Gemma composes the spoken response from open-meteo's structured forecast. A deterministic English template is reserved for the fallback path (Gemma errors, times out, or open-meteo is unreachable).

**Rationale.**

- Gemma already produces clean British English for tool-call `heard_text` and ShoppingListSkill responses; the same path applies here with a system prompt scoped to "summarise this JSON". The prose quality difference between template and LLM is large for a one-sentence response — the template has to handle weather codes, multi-day ranges, and rain-vs-snow disambiguation, all of which Gemma does for free.
- The deterministic template is still required as the failure-mode floor. Without it, "I couldn't reach the weather service" becomes the only fallback, which masks the case where open-meteo succeeded but Gemma stalled. The template summarises real data; the error string admits no data.
- A separate cost question — does this burn the Ollama warm cache — is handled by reusing the same model id and keep-alive that the existing tool-selection path uses. The prose call shares the same model context, so it does not evict the tool-schema cache. (Confirmed by no observable regression in tool-selection latency after the skill shipped.)

**Alternatives considered.**

- **Template-only.** Originally floated in ROADMAP S5. Rejected after the first prototype produced an awkward sentence for the "this week" horizon — combining 5 days of structured data into one acceptable English sentence is harder than the deterministic template can carry, and Gemma does it cleanly. The template stays as the fallback path only.
- **Stream the Gemma response token-by-token to Piper.** Rejected for v1: the median response is one short sentence, well inside Piper's render budget. Reconsider if multi-day responses get longer in a future slice.
- **Compose locally with a small Markov / handlebars template engine.** Rejected — adds a dependency for marginal prose quality compared to "use the LLM we already have warm in memory".

### The 3 / 4 second timeout split

**Decision.** Open-meteo gets a 3-second hard HTTP timeout inside `WeatherClient`. The Gemma prose call sits inside a 4-second `tokio::time::timeout`. If either fires, the deterministic template path runs.

**Rationale.**

- 3 seconds is the open-meteo p99 from informal sampling on the laptop and Pi. Anything slower than that is not "slow API" — it's "API is down or rate-limited", and the user should hear the template rather than waiting.
- 4 seconds for Gemma is the warm-prose budget. The keep-alive ping every 4 minutes keeps the model warm; a cold first-prose call is a known cost that pre-empts the template anyway.
- Total worst-case before first audio: open-meteo timeout (3s) → never happens in success path → Gemma timeout (4s) → template renders → Piper. In the fully-degraded path, the user hears the error template after ~3 seconds. In the degraded-Gemma path, the user hears the template after ~4 seconds plus Piper. Both are acceptable for a question the user knowingly asked.

**Alternatives considered.**

- **No timeout on Gemma (let keep-alive carry it).** Rejected — cold-start observability ([`project_latency_observability`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_latency_observability.md)) shows Gemma cold starts can exceed 6s on the Pi. The user asking "weather today" doesn't care whether the latency is open-meteo or Gemma; both deserve a bounded wait.
- **Wrap the entire skill in one 5s outer timeout.** Rejected — the inner timeouts let each failure mode produce a *different* fallback (error template vs forecast template). One outer timeout would collapse both into "I couldn't reach the weather service" and lose information.

### `weather_query` is an internal tool name, not a Gemma tool

**Decision.** The activation record's `intent.command` and the `/listen` response envelope's `tool` field carry the literal string `"weather_query"`. This string is **not** registered as a Gemma tool, **not** exposed via `GET /mcp/tools`, and **not** part of the MCP tool surface.

**Rationale.**

- Activation records have a `command` field that downstream tooling reads. The weather skill produces a command for the same reasons every other skill does: the activation record needs a stable identifier for the action taken.
- Registering a Gemma tool would imply Gemma can call it — but the regex skill claims well-formed weather utterances before Gemma sees them, and the prose composition call uses `chat_text` with no tools. A tool that Gemma can call but shouldn't is a worse design than a non-tool internal identifier.
- The "single source of truth" requirement in [`speech-understanding`](../../specs/speech-understanding/spec.md) (tool schema parity between voice bridge and MCP surface) is unaffected — that requirement covers tools Gemma can call, and `weather_query` is not in that set.

**Alternatives considered.**

- **Register `weather_query` as a Gemma tool for symmetry.** Rejected — would force the MCP surface to grow and Gemma's prompt to mention a tool it has no business calling (the skill regex claims it first). This would actively harm tool-selection accuracy on adjacent phrasings.
- **Use the existing `search` tool name with a "weather" entity.** Rejected — `search` is for BBC Sounds catalog searches. Reusing it would muddy the activation log for a downstream replay tool.

### `Preferences` is a user-scoped JSON file, separate from `Config`

**Decision.** Introduce `Preferences` as a new runtime concept: a JSON file at `$RADIOBOX_PREFERENCES_PATH` (default `/var/lib/radiobox/preferences.json`) loaded once at startup into `Arc<Preferences>` and threaded into the skills that need it. The schema is versioned (`version: 1`). The file may be absent or malformed — in both cases, log a warn and use defaults.

**Rationale.**

- `Config` (the env-derived struct in [`config.rs`](../../../crates/radiobox-orchestrator/src/config.rs)) is the wrong home for user-editable settings. It is set at deploy time, requires a container restart to change, and lives in Ansible variables. A user changing their default location should not be a deploy.
- A versioned JSON file is the simplest user-editable surface that survives schema growth. We can add `version: 2` later and migrate cleanly; until then, the orchestrator reads `version: 1` and ignores unknown fields (serde default).
- The fail-safe-to-defaults policy mirrors how the timer state file behaves: a corrupted state file should never crash the orchestrator. Same principle here — preferences are user data and the system has to be resilient to a hand-edited file with a missing comma.

**Alternatives considered.**

- **Store the location in env vars (`RADIOBOX_DEFAULT_LOCATION_LAT` / `_LON` / `_NAME`).** Rejected — three env vars for one tuple, and adding the next preference (e.g. preferred radio station, default timer duration) repeats the pattern. A JSON file scales; env vars don't.
- **Store preferences in the timer state file or alongside it.** Rejected — timer state is a transient runtime artefact (the timer is gone after it fires); preferences are user intent that survives restart. Conflating the two would make the timer file's lifecycle harder to reason about.
- **Encode preferences inside the activations buffer or a sqlite DB.** Rejected as over-engineering. There's one preference today (default location); the next two are obvious (preferred TTS voice, default radio station); a JSON file handles all three without ceremony. Revisit if the preference surface ever grows past ~10 fields or gains write-from-voice semantics.

### No client-side cache for open-meteo

**Decision.** Every weather utterance results in a fresh open-meteo call.

**Rationale.**

- Human-utterance cadence (a few times a day, max) is far below the open-meteo soft rate limit. There is no operational pressure for a cache.
- A cache adds two concerns we don't currently have: invalidation rules (forecast staleness vs current-conditions freshness) and persistence across orchestrator restarts. Both are real design problems that don't earn their complexity yet.
- The 3-second timeout bounds the user-perceived cost.

**Revisit when.** If open-meteo ever returns a 429 in normal usage, or if a future automation (e.g. a daily 7am weather morning brief) introduces machine-scale call volume.

### The "refuse weather" prompt clause stays

**Decision.** The Gemma system prompt continues to instruct the model to refuse weather questions and respond with the unresolvable error. The regex skill claims well-formed phrasings before Gemma sees them; the prompt clause remains as defence-in-depth.

**Rationale.**

- If a user asks "What's the weather like on Tuesday at 3pm" or "Will it rain on my walk", the regex doesn't match, the BBC fallthrough fires, Gemma is invoked with the full tool surface, and we'd rather Gemma refuse (returning the unresolvable error) than hallucinate a weather answer or call `search`/`play_audio` with weather-shaped arguments.
- The clause costs nothing — it's already in the prompt — and removing it would create a new failure mode (Gemma confabulates weather data) the moment a user phrases something the regex misses.

**Alternatives considered.**

- **Replace the prompt clause with "try the weather skill's regex via Gemma".** Rejected — the regex IS the routing; routing Gemma to the regex is a layer cycle.
- **Add a "natural-language weather" Gemma tool that calls the WeatherClient.** Rejected for v1: it doubles the surface (regex skill + LLM tool both calling open-meteo) for the marginal benefit of handling phrasings the regex doesn't. Re-evaluate in a future slice if logs show a meaningful tail of unhandled weather phrasings.

### Registration ordering

**Decision.** `WeatherSkill` is registered **before** `BbcSkill` (the fallthrough) and **after** the other closed-vocab skills (`TimerSkill`, `PlaybackControlSkill`, `StopEverythingSkill`, `NowPlayingSkill`, `ShoppingListSkill`).

**Rationale.**

- Anchored regexes mean order matters only for utterances that match more than one skill. "Weather" is not a homonym for any of the existing skills' regexes (verified by the `rejects_non_weather` test, which probes the inverse: that the *weather* regex doesn't claim non-weather phrasings).
- Placing WeatherSkill before BbcSkill ensures the BBC LLM fallthrough never sees a documented weather phrasing — which is the whole point of registering it as a skill.
- The first-match-wins discipline established by the skills-router is preserved.

## Risks / Trade-offs

- **Regex tail.** Users will phrase weather questions in ways the regex doesn't match ("is it cold out", "do I need a jacket", "what's it doing outside"). These fall through to BbcSkill → Gemma → refusal. Mitigation is incremental regex expansion as we observe real utterances in the activation logs. Not in scope here.
- **Piper-only response path.** Variable-length prose means every weather response renders through Piper TTS rather than the canned-WAV short-circuit. Piper failures (container down, slow render) become user-visible for weather queries where they wouldn't be for fixed-phrase skills. The mitigation is the same as for ShoppingListSkill: monitor Piper health, treat its failures as non-fatal to the rest of the system. No additional plumbing required here.
- **Default location lock-in.** Shipping with Zürich baked in is correct for the current household but wrong for any future household. The follow-up to plumb `preferences.json` through the deploy stack is filed; for now the override path is "ssh in and write the file".
- **Gemma refusal on prose composition.** The prose system prompt is engineered to frame the task as data summarisation rather than weather forecasting, but a future model upgrade could regress this. The deterministic template catches the regression; we'd notice it as an uptick in `weather: Gemma prose call failed` warn logs.
- **open-meteo soft outages.** Free public APIs go down without notice. The error template handles this; no SLA expectation.

## Migration Plan

None. This is a pure addition: no existing code path changes behaviour. Activations produced before this change carry no weather entries (the skill didn't exist); activations produced after carry `intent.skill: "weather"` and the new `weather_query` command name. The `intent.skill` forward-compatibility clause in `activations-buffer` already permits this without consumer changes.

## Open Questions

- ~~Should the prose composition use a smaller / cheaper model than `gemma4:e4b`?~~ **Resolved: no.** Sticking with `gemma4:e4b`. A second model on the Mac Studio costs VRAM for negligible gain — the prose call piggy-backs on the already-warm tool-selection model and the keep-alive discipline ([`project_ollama_openai_compat_keep_alive`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_ollama_openai_compat_keep_alive.md)) covers it. Revisit only if Gemma's tool-selection latency regresses *and* the regression is traced to prose composition contending for context.
- Should weather have a hot-key shortcut in the canned-ack manifest for "preparing your forecast..." as immediate audible feedback? **Open — wait for measured per-turn latency on the Pi.** Not needed today on the median (sub-3-second) path; might be warranted if the open-meteo timeout branch (3s + Gemma prose + Piper) starts producing perceptible silence in real use. If we add it, the cue would render via the existing canned-ack pipeline at the moment the regex match fires, before the open-meteo call.
- ~~Should `preferences.json` be writeable from voice ("set my location to Bern")?~~ **Resolved: no.** The Pi lives in a fixed kitchen in Küsnacht; there is no second deployment site and no expected relocation. Voice-write would solve a problem we don't have. The operator-edit path (`ssh in, edit JSON, restart`) is sufficient for the rare case the household ever moves.
