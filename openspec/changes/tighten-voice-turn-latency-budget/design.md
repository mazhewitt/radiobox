## Context

`remove-voice-intent-audio-path` (archived 2026-05-18) made ASR mandatory on `/listen` and reduced the intent path to text-only. That removed the only reason `radiobox_voice::ollama::chat` was pinned to `/v1/chat/completions` (the OpenAI-compat endpoint that historically accepted `input_audio` content parts). Three workarounds and one piece of stale prose are now visible on the voice-turn hot path:

1. `radiobox-asr-client::transcribe` constructs a fresh `tonic::transport::Endpoint`, dials it, issues one RPC, and drops the channel on every call. Live Pi measurement: 200–350 ms TCP+HTTP/2 setup over a warm LAN on top of Whisper's 150–270 ms server cost. Five of the last 20 turns exceeded the 500 ms client timeout; the parent change bumped Pi `radiobox_asr_timeout_ms` to 1500 ms as a workaround — but the underlying overhead is what consumed the budget.

2. The orchestrator's `run_server` spawns a 180-second background task that POSTs to `/api/generate` to keep the Gemma voice model resident, because Ollama's OpenAI-compat handler silently drops the body `keep_alive` field (memory `project_ollama_openai_compat_keep_alive`). The interval was tightened from 4 min → 3 min after a 28 s cold-reload was observed mid-voice-test. Two-minute eviction safety margin inside Ollama's 5-min server TTL.

3. `radiobox_voice::ollama::chat` itself targets `/v1/chat/completions` with `reasoning_effort: "low"` to keep latency in the 700–1200 ms warm band (the design-time intent). Inspecting actual responses shows `reasoning_effort: "low"` does NOT suppress chain-of-thought — Gemma still emits 50–60 reasoning tokens per call. Native `/api/chat` has a different mechanism (`think: true`/`think: false`) that DOES gate reasoning at production.

4. `openspec/specs/latency-observability/spec.md` lines 96, 98, 112-113, 161 still cite `RADIOBOX_ASR_ENABLED`, which the parent change removed. Prose-only drift.

**Spike summary** (see `.scratch/tighten-voice-turn-latency-budget-spike/README.md` for the full data):

A 55-utterance corpus replay against the prod `gemma4:e4b-nvfp4` quant, drawn from real Pi activations (17 LLM-routed turns from `/tmp/pi-activations/` with ground-truth historical commands + 40 fresh small.en transcripts from today's ASR analysis), against three conditions:

| Condition | Routing vs current | Median (ms) | p90 (ms) |
|-----------|--------------------|-------------|----------|
| `/v1/chat/completions + reasoning_effort:"low"` (current) | baseline | 4580 | 9287 |
| `/api/chat + think: true` | **55/55 ✓** | 4480 | 9272 |
| `/api/chat + think: false` | 48/55 (7 disagreements) | **627** | **763** |

Where the `think: false` disagreements concentrate matters: 3 are aggregator-disambiguation regressions ("play from our own correspondent" → `search_bbc_sounds` instead of `play_audio`; "Jarvis, Play PM" → `play_live_radio` instead of `play_audio`; "play the news and weather" → `search_bbc_sounds` instead of `weather_query`), 3 are `(no tool call)` on garbled ASR, 1 is a wake-word-not-stripped artefact that should regex-claim before any LLM runs.

**Crucially: zero regressions among the regex-claim-eligible turns** in the corpus — "play radio 4" (×3), "play Charli XCX on spotify" (×5), "stop"/"stop playing"/"skip track" (×17), "what's the weather" (×5), "what's playing" (×2). All routed correctly under `think: false` even against the full 14-tool aggregator prompt.

## Goals / Non-Goals

**Goals**

- Eliminate the per-call 200–350 ms gRPC connect overhead on the ASR client by holding a persistent `tonic::transport::Channel` in orchestrator state.
- Switch `ollama::chat` to `/api/chat` so body `keep_alive: "24h"` is honoured. Delete the 3-min `/api/generate` ping loop. Replace with one startup warmup call to preserve the post-deploy "first turn isn't cold" property.
- Capture the latency win where the spike showed it is safe: scoped-skill LLM calls run under `think: false`. The aggregator runs under `think: true` and stays at parity with the current path.
- Sweep the four `RADIOBOX_ASR_ENABLED` references out of `latency-observability/spec.md`.
- Land a regression-test fixture (the 55-utterance corpus + expected routings per condition) so future Ollama/Gemma upgrades catch silent routing drift.

**Non-Goals**

- Server-side `OLLAMA_KEEP_ALIVE=24h` on the Mac Studio LaunchDaemon. Cleaner architecturally but couples to Mac Studio config and changes residency for every model on that host; per-call body field is sufficient.
- Prompt-tuning to make `think: false` viable on the aggregator. Could shave another ~3 s p90 if it worked, but the spike showed real disambiguation regressions that aren't trivially recoverable. Future change.
- Replacing Tonic / gRPC for ASR transport.
- Mac Studio Ollama LaunchDaemon-autostart (memory `project_followup_ollama_macstudio_autostart`).
- Fixing the regex-claim wake-word-stripping gap surfaced by "Jarvis, stop." in the spike. Track separately; it stops being papered over by aggregator reasoning after this change but the right fix lives in `playback_control_skill.claim`, not here.
- Per-quant CI eval of the corpus replay. The regression-test fixture lands in-tree but is run locally / on demand; wiring it into CI is a follow-up once we know what cadence makes sense.

## Decisions

### D1 — Persistent ASR channel held in `ServerState`

**Decision.** Add an `asr_channel: tonic::transport::Channel` (or `Option<Channel>` lazy-init) field to `ServerState`. Construct on first use, reuse across calls. Let Tonic's built-in HTTP/2 connection management handle keepalive and reconnect on transport drops.

**Alternatives considered.**

- *Static `OnceCell<Channel>` keyed by `asr_url`*. Avoids threading state into call sites, but makes per-test override painful and ties channel lifecycle to the process rather than the orchestrator. Rejected.
- *`Arc<Mutex<Option<Channel>>>` with manual reconnect logic.* Tonic's `Channel` is already `Clone` + internally pool-aware; rebuilding what it provides is waste. Rejected.
- *Pool of N channels keyed by URL.* The orchestrator currently talks to exactly one ASR URL (`radiobox_asr_url` config). Pool of 1 = single channel. Defer pooling until multi-host ASR is a real requirement.

**Rationale.** Single `Channel` cached in `ServerState`, passed by clone into each `transcribe()` call. Per-call timeout still wired through `tonic::Request::set_timeout` so server-side stalls remain bounded. Connect-time `Endpoint::connect_timeout` becomes irrelevant after the first call (no further connects under steady state).

**Tonic reconnect verification (validation task).** Confirm the in-use Tonic version reconnects transparently on `tonic::Code::Unavailable` and peer-reset scenarios. If not, add a one-line "drop channel on Unavailable; recreate on next call" wrapper in the channel accessor — but don't pre-build this until the verification says it's needed.

### D2 — Native `/api/chat` endpoint with per-call-site `think` toggle

**Decision.** `radiobox_voice::ollama::chat` targets `/api/chat`. Add a `think: bool` parameter to its signature (or split into `chat_aggregator(...)` / `chat_scoped(...)` thin wrappers — the apply phase picks the form, the contract is the same). Aggregator call site (`LlmFallthroughSkill::dispatch` or equivalent) passes `think: true`. Scoped-skill LLM call sites pass `think: false`.

**Alternatives considered.**

- *`think: true` everywhere.* Safe (55/55 routing match on prod quant). Zero latency win on prod. Discarded — leaves a 2.6 s/turn weighted-average win on the table.
- *`think: false` everywhere + prompt-tuning to recover aggregator regressions.* High risk — spike's aggregator regressions are real disambiguation calls ("PM" the programme vs PM the station, "our own correspondent" as named programme) that aren't trivially recoverable via prompt examples. Discarded.
- *Endpoint switch only; reasoning toggle deferred to a follow-up.* Tempting for a smaller change, but the toggle is the latency lever — splitting the change just delays the win without making either half cheaper.

**Rationale.** The corpus replay's regression pattern is structural: aggregator-style 12-tool ambiguity needs reasoning; narrow 1-3 tool scoped-skill routing is entity extraction and doesn't. A per-call-site `think` toggle aligns the cost with the work. The implementation cost is small: one parameter threaded through 1 aggregator call site + N scoped call sites (BBC, Spotify, weather, timer, shopping-list — each already a known seam from the skill-routing refactor).

**Response-shape adapter.** `parse_tool_call` at [crates/radiobox-voice/src/ollama.rs:337-341](../../../crates/radiobox-voice/src/ollama.rs#L337-L341) already handles `arguments` being either a JSON string or a JSON object. The only structural diff is `choices[0].message.tool_calls[]` → `message.tool_calls[]`. Drop the `choices[0]` wrapper.

### D3 — Delete the keep-alive ping loop, replace with one-shot startup warmup

**Decision.** Remove the `tokio::spawn` block at [crates/radiobox-orchestrator/src/server.rs:355-370](../../../crates/radiobox-orchestrator/src/server.rs#L355-L370). Replace it with a single `ollama::warmup(&cfg).await` call at orchestrator boot, before the HTTP router accepts requests (or fire-and-forget if we want the listener up fast — pick at apply time, the test asserts model-resident-within-N-seconds either way).

**Alternatives considered.**

- *Server-side `OLLAMA_KEEP_ALIVE=24h` on the Mac Studio LaunchDaemon.* Removes the per-call body field requirement and architecturally cleanest. Rejected for this change because it couples voice-stack residency to global Mac Studio Ollama config; affects every model on that host. Open follow-up.
- *Keep the periodic ping; just point it at `/api/chat`.* Defeats the purpose — the whole reason it existed was the OpenAI-compat keep_alive bug. With body `keep_alive` honoured on `/api/chat`, the loop is redundant.
- *Demand-only refresh (lazy `refresh_keep_alive` before any turn quiet >4 min).* Adds a timing-sensitive branch on the hot path; the body `keep_alive: "24h"` per call already addresses the cold-eviction risk uniformly.

**Rationale.** With `keep_alive: "24h"` honoured on every `chat()` body, the model's residency window is refreshed by actual use. The only property the periodic loop provided that pure-on-demand loses is the post-deploy first-turn-not-cold guarantee. One startup warmup call covers that without the ongoing fragility (3-min cadence inside 5-min server TTL).

### D4 — Spec sweep limited to `latency-observability` text

**Decision.** Update lines 96, 98, 112-113, 161 of `openspec/specs/latency-observability/spec.md` only. No other spec touched.

**Why not also `speech-understanding`?** The ASR endpoint shape and Ollama endpoint shape are implementation details below the capability surface. The user-visible contract ("ASR is mandatory; intent path is text-only") was set by the parent change and isn't moving.

**Why not add new spans?** The set of spans (`voice.asr`, `voice.regex_match`, `voice.intent`, ...) is unchanged. Only the emission-condition prose for `voice.asr` and `voice.intent` is stale.

The three locations and their replacements:
- L96 "Emitted on every `/listen` when `RADIOBOX_ASR_ENABLED=true`" → "Emitted on every `/listen`."
- L98 disjunction citing the flag → "Emitted on any path that reaches `ollama::chat` (i.e. when `voice.regex_match.matched=false` and the aggregator runs, OR when a scoped skill makes its own LLM call). The regex-fast-path SHALL NOT emit `voice.intent`."
- L112-113 scenario AND-clause → dropped.
- L161 ASR-fallback prose → updated to reflect that the production `error` fallback short-circuits before any LLM, so the only path where `voice.intent` follows an `ok=false` `voice.asr` is the `RADIOBOX_ASR_FALLBACK=gemma_text` test opt-in.

## Risks / Trade-offs

- **Tonic reconnect on transport drop** → Verification task before slice (1) commits to the persistent design. If Tonic's auto-reconnect doesn't cover Mac Studio reboots / mid-session peer reset, add a `Code::Unavailable` retry wrapper. Mitigated cheaply if needed; not a deal-breaker.
- **`think: false` on scoped LLMs is corpus-indirect** → The 55-utterance corpus shows zero regressions among regex-claim-eligible turns under the aggregator's 14-tool prompt. Direct evidence of scoped prompts + 1-3 tools is absent. Mitigation: scoped-LLM replay validation is a blocking task before slice (2) merges — replay the same corpus through each scoped skill's actual prompt+tools and assert zero routing divergence per skill.
- **First-turn-cold-after-deploy** → Periodic ping loop's first-tick-immediate property goes away. Mitigation: one-shot startup warmup. Integration test asserts the model is resident within N seconds of `run_server()`.
- **Quant sensitivity** → The hybrid decision is keyed on prod `gemma4:e4b-nvfp4` behaviour. A future Gemma quant change could invalidate either the `think: true` parity or the `think: false` correctness on scoped paths. Mitigation: the 55-utterance corpus + expected routings becomes a checked-in regression fixture; rerunning it on a quant swap is a hard gate.
- **Aggregator latency unchanged** → On nvfp4, `think: true` and the current path are within 2% — so the ~36% of voice turns that reach the aggregator see no improvement. Honest framing in the proposal: weighted-median improvement is real (~2.6 s/turn) but bimodal, not flat.
- **Surfacing the "Jarvis, stop." regex-claim gap** → After this change, bare-stop variants that weren't stripping wake words before pattern match stop being papered over by aggregator reasoning under `think: true` (which agreed with v1) — but if a similar variant escapes to `think: false` via a scoped path, it could misroute. The corpus didn't show this for scoped paths in practice; flag and add to the regression fixture if it appears.

## Migration Plan

Bundled into one OpenSpec change; three implementation slices land sequentially with measurements between each.

1. **ASR persistent channel** → land first, measure `voice.asr.dur_ms` distribution on the Pi before/after via `make trace-pi`. Expected: 200–350 ms shaved off median.
2. **Ollama endpoint switch + hybrid `think` + ping-loop removal** → land second, measure `voice.intent.dur_ms` distribution before/after, plus run the 55-utterance corpus replay against each scoped skill's actual prompt+tools to verify no per-skill regressions before merge.
3. **Spec sweep** → no-code, lands last.

Shared baseline = current `make trace-pi` numbers on the kitchen Pi. After-numbers per slice recorded in `tasks.md`.

**Rollback.** Each slice is independently revertable. Slice (1) revert restores the connect-per-call path (the 1500 ms timeout is enough to absorb the overhead). Slice (2) revert restores `/v1/chat/completions` + the ping loop; the OpenAI-compat code is small and easy to reinstate. Slice (3) is doc-only.

## Open Questions

- **`refresh_keep_alive()` and `warmup()` deduplication.** Two existing functions overlap with the new startup warmup. Apply-phase question: collapse into one helper on `/api/chat`, or keep them as is and just stop calling `refresh_keep_alive`? Lean toward collapse, but no decision needed at proposal time.
- **`think` parameter API shape.** `chat(..., think: bool)` vs two thin variants `chat_aggregator(...)` / `chat_scoped(...)`. Either works; pick at apply time based on how it reads at the call sites.
- **Corpus regression fixture location.** Likely `crates/radiobox-voice/tests/fixtures/corpus_replay_nvfp4.json` (or similar) with a Rust test that POSTs to Ollama when `RADIOBOX_RUN_CORPUS_REPLAY=1` is set. Exact path is an apply-phase call.
