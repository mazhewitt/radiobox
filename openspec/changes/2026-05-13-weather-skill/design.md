## Context

Roadmap S5 was always going to be the first INFO-pattern skill, but the original framing (in ROADMAP.md) left two questions open: (1) whether the response would be templated English or LLM-composed prose, and (2) whether the skill needed its own user-scoped config or could lean on environment variables. Both questions are now resolved by what shipped, and this design captures the rationale so the same pattern can be reused for S6 (maths) and the eventual recipe-side queries.

The S2 skills-router slice ([archived 2026-05-12](../../changes/archive/2026-05-12-skills-router/)) deliberately introduced the seam this slice uses: a `Skill` implementation returns a `SkillOutcome`, and `dispatch_confirmation` is the single place where prose-or-canned routing happens. WeatherSkill is the first user of that seam for *variable-length* prose; ShoppingListSkill (which arrived in S2) speaks short fixed phrases that hit the canned short-circuit.

A second prior decision shapes this slice: [`project_dev_ollama_local`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_dev_ollama_local.md) and [`project_ollama_openai_compat_keep_alive`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_ollama_openai_compat_keep_alive.md) established that the orchestrator targets Gemma via Ollama's OpenAI-compatible endpoint with an explicit keep-alive ping cadence. The prose-composition call has to use the same client surface, not invent a new one — otherwise the warm-cache discipline is duplicated.

## Goals / Non-Goals

**Goals:**

- Answer weather phrasings ("today / tomorrow / this week" + "is it going to rain" + "how warm is it" + "what's the forecast") with a single short spoken sentence.
- Establish the INFO pattern (LLM-routed tool → external API → LLM-composed prose → fallback template) as a reusable shape — no new abstractions.
- Bound worst-case latency before the user hears something: 3s open-meteo timeout + 4s Gemma prose timeout, with a deterministic fallback at each step.
- Always speak something. A weather query that fails silently is a worse outcome than a slightly clipped template sentence — the user already asked a question.
- Default to Küsnacht ZH (the fixed household location — see [`project_deployment_single_household`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_deployment_single_household.md)) without requiring any deploy-side configuration; allow operator override via a JSON file at a known path.

**Architectural note (post-shipping pivot).** This slice was originally designed as a *closed-vocab regex* skill registered alongside Timer / PlaybackControl / etc. During the test-automation gap closure, the architecture was pivoted to a Gemma-routed tool (`weather_query(horizon)`) because the eval-corpus framework only sees the voice-layer (`intent()` → Gemma), not the orchestrator-side skill regex. Having weather be a regex skill made the corpus eval blind to weather utterances. Reframing it as a Gemma tool restored eval coverage and simplified the activations contract (one `intent.via = "llm"` per weather turn) at the cost of paying the Gemma tool-selection round-trip on every weather query — acceptable because Gemma is already warm.

The dispatch trampoline that used to live inside `BbcSkill` (`dispatch_resolved`) was lifted into a separate [`skills::llm_fallthrough`](../../../../crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs) module at the same time. `BbcSkill` shrank to a regex-only live-station fast path in the closed-vocab list; the new `LlmFallthroughSkill` is the router's fallthrough slot and the home of `dispatch_resolved`. Weather joins Timer / Shopping / Playback / NowPlaying / StopEverything as a per-variant `dispatch_*` function the trampoline delegates to.

**Non-Goals:**

- Multi-day deep dives ("hour-by-hour tomorrow"), weather alerts, air-quality, marine, or astronomy. ROADMAP S5 *Does not ship*.
- Multi-location support ("weather in London") or location auto-detection.
- ~~A new tool surface for Gemma.~~ *Revised:* `weather_query(horizon)` IS a Gemma tool. Gemma is invoked once per call for tool selection (with the full tool schema) and again for prose composition (with no tools attached). See the "Pivot to Gemma-routed dispatch" decision below.
- A client-side cache for open-meteo responses. The human-utterance cadence does not need it; revisit if a runaway loop ever materialises.
- Deploy-stack plumbing for `preferences.json`. Filed as a follow-up; first-boot uses the baked Küsnacht default and that is correct for the current household.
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

### Pivot to Gemma-routed dispatch (`weather_query` is a Gemma tool)

**Decision.** `weather_query(horizon: "today" | "tomorrow" | "this_week")` is the 14th Gemma tool registered in [`radiobox-common::tool_schemas`](../../../../crates/radiobox-common/src/tool_schemas.rs). Gemma picks it from the supported tool surface; the voice pipeline produces a `Command::WeatherQuery { horizon }` and the orchestrator's LLM-fallthrough dispatcher routes it to [`weather::dispatch_weather`](../../../../crates/radiobox-orchestrator/src/skills/weather.rs). There is no orchestrator-side regex fast path for weather.

**Rationale.**

- The eval corpus (`crates/radiobox-voice/src/eval.rs`) drives utterances through `intent()` → Gemma. An orchestrator-side regex skill is invisible to that path, which means a closed-vocab weather skill can never be validated by the standard corpus — defeating the §1 task in `tasks.md` that motivated the pivot.
- The activations contract simplifies: every weather turn carries `intent.via = "llm"`. There is no longer a regex-vs-LLM duality to disambiguate. The `weather` attribution flows through `SkillOutcome.attributed_skill` set by `dispatch_weather`.
- Latency cost: Gemma tool-selection round-trip per weather query. Gemma is always warm (the keep-alive cadence in [`project_ollama_openai_compat_keep_alive`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_ollama_openai_compat_keep_alive.md)) so this is the same shape as Timer / Shopping / Playback when LLM-routed; weather is no more expensive than they are.
- The "single source of truth" requirement in [`speech-understanding`](../../specs/speech-understanding/spec.md) (tool schema parity between voice bridge and MCP surface) now naturally covers `weather_query` — it is in the Gemma tool set and exposed via `GET /mcp/tools` like every other tool.

**Alternatives considered.**

- **Closed-vocab regex skill (the original v1 ship).** This is what was on the branch before the pivot. Rejected because the eval framework couldn't see it. Adding orchestrator-level eval scaffolding would have been a parallel-axis lift; pivoting to Gemma routing replaced one design with one already in use everywhere else.
- **Both regex and Gemma (regex as fast path, Gemma as backup).** Rejected as "two routes to the same end" — the activations buffer would need to distinguish them via `intent.via`, the spec would need to enumerate both, and the marginal latency win on the regex path (~1 Gemma round-trip) is small against the always-warm budget.

**Implication for the dispatch trampoline.** Moving weather to the LLM-routed set made weather the *sixth* non-BBC variant going through `BbcSkill::dispatch_resolved`. The misleading name compounded; the function was renamed and lifted into [`skills::llm_fallthrough`](../../../../crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs) at the same time. `BbcSkill` is now a regex-only live-station closed-vocab skill alongside Timer / PlaybackControl / etc.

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

### Voice system prompt lists weather as a supported tool

**Decision.** The Gemma system prompt SHALL list `weather_query` alongside the other supported tools, with examples mapping common phrasings to the three horizons. The earlier "refuse weather" carve-out is gone — replaced by tool-selection rules.

**Rationale.**

- Weather is no longer a refused topic; it is a supported tool. Telling the model to refuse it would directly conflict with telling it to call `weather_query`.
- Phrasings outside the documented set (e.g. "what's the weather like on Tuesday at 3pm", "will it rain on my walk") are still handled — Gemma maps them to the nearest documented horizon (probably `today`) and the orchestrator-side dispatch fetches a forecast and composes prose. The risk of "Gemma confabulates weather data" is mitigated by the fact that the prose composition call is fed structured open-meteo JSON, not free-form generation.

### Registration ordering

**Decision.** The skill router's closed-vocab list is `[StopEverythingSkill, TimerSkill, PlaybackControlSkill, NowPlayingSkill, ShoppingListSkill, BbcSkill]`, with `LlmFallthroughSkill` as the fallthrough. `WeatherSkill` no longer exists as a registered skill; weather is dispatched via `weather::dispatch_weather` from the LLM-fallthrough's `dispatch_resolved` trampoline.

**Rationale.**

- `BbcSkill` is reduced to a regex-only live-station fast path. It claims `"play radio 4"` / `"6 music"` / etc. before Gemma is invoked, preserving the concurrent-confirmation+resolver latency win for the high-frequency live-radio path.
- All other LLM-routed tools (including weather) land in `LlmFallthroughSkill` → `dispatch_resolved` → per-variant `dispatch_*`. First-match-wins discipline is preserved: each closed-vocab skill gets first dibs; whatever they don't claim flows to Gemma.
- The router's `attributed_skill` override (set by each `dispatch_*` function) keeps activation records reporting the *functional* skill (`bbc` / `timer` / `weather`) rather than the routing mechanism (`llm_fallthrough`).

## Risks / Trade-offs

- **Tool-selection accuracy on adjacent phrasings.** Gemma may pick `weather_query` for phrasings the household intends differently ("is it cold in here" — comfort question, not forecast — could plausibly route to weather_query). Mitigation: monitor the corpus and add disambiguation rules to the system prompt as adversarial phrasings emerge. The pivot to Gemma-routing trades a regex tail for a tool-selection tail; the failure mode is "Gemma claims weather for a non-weather utterance" rather than "Gemma refuses a weather utterance".
- **Piper-only response path.** Variable-length prose means every weather response renders through Piper TTS rather than the canned-WAV short-circuit. Piper failures (container down, slow render) become user-visible for weather queries where they wouldn't be for fixed-phrase skills. The mitigation is the same as for ShoppingListSkill: monitor Piper health, treat its failures as non-fatal to the rest of the system. No additional plumbing required here.
- **Default location lock-in.** Shipping with Küsnacht baked in is correct for the current single-household deployment; revisit only if the household ever moves. The follow-up to plumb `preferences.json` through the deploy stack is filed; for now the override path is "ssh in and write the file".
- **Gemma refusal on prose composition.** The prose system prompt is engineered to frame the task as data summarisation rather than weather forecasting, but a future model upgrade could regress this. The deterministic template catches the regression; we'd notice it as an uptick in `weather: Gemma prose call failed` warn logs.
- **open-meteo soft outages.** Free public APIs go down without notice. The error template handles this; no SLA expectation.

## Migration Plan

None. This is a pure addition: no existing code path changes behaviour. Activations produced before this change carry no weather entries (the skill didn't exist); activations produced after carry `intent.skill: "weather"` and the new `weather_query` command name. The `intent.skill` forward-compatibility clause in `activations-buffer` already permits this without consumer changes.

## Open Questions

- ~~Should the prose composition use a smaller / cheaper model than `gemma4:e4b`?~~ **Resolved: no.** Sticking with `gemma4:e4b`. A second model on the Mac Studio costs VRAM for negligible gain — the prose call piggy-backs on the already-warm tool-selection model and the keep-alive discipline ([`project_ollama_openai_compat_keep_alive`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_ollama_openai_compat_keep_alive.md)) covers it. Revisit only if Gemma's tool-selection latency regresses *and* the regression is traced to prose composition contending for context.
- Should weather have a hot-key shortcut in the canned-ack manifest for "preparing your forecast..." as immediate audible feedback? **Open — wait for measured per-turn latency on the Pi.** Not needed today on the median (sub-3-second) path; might be warranted if the open-meteo timeout branch (3s + Gemma prose + Piper) starts producing perceptible silence in real use. If we add it, the cue would render via the existing canned-ack pipeline at the moment the regex match fires, before the open-meteo call.
- ~~Should `preferences.json` be writeable from voice ("set my location to Bern")?~~ **Resolved: no.** The Pi lives in a fixed kitchen in Küsnacht; there is no second deployment site and no expected relocation. Voice-write would solve a problem we don't have. The operator-edit path (`ssh in, edit JSON, restart`) is sufficient for the rare case the household ever moves.
