## Why

The `remove-voice-intent-audio-path` change (archived 2026-05-18) made ASR mandatory on `/listen` and reduced the intent path to text-only. That removal exposed two structural workarounds and three pieces of stale prose, all sitting on the voice-turn hot path:

- The orchestrator's ASR client opens a fresh gRPC channel on every `transcribe()` — 200–350 ms of TCP+HTTP/2 setup over a warm LAN, dominating Whisper's own 150–270 ms server cost.
- The orchestrator runs a 180-second `/api/generate` background ping loop just to keep the Gemma model resident, because Ollama's OpenAI-compat `/v1/chat/completions` silently drops the body `keep_alive` field.
- `openspec/specs/latency-observability/spec.md` still references `RADIOBOX_ASR_ENABLED`, which the parent change removed.

A multi-stage spike documented in `.scratch/tighten-voice-turn-latency-budget-spike/README.md` shows that switching `radiobox_voice::ollama::chat` to Ollama's native `/api/chat` is safe (response shape is one trivial adapter away) and unlocks per-call-site control of reasoning via the `think` toggle. The corpus-replay layer of the spike (55 real Pi activations against the prod `gemma4:e4b-nvfp4` quant) showed two crisp findings:

- `think: true` on `/api/chat` is **identical** to the current `/v1/chat/completions + reasoning_effort:"low"` path on routing (55/55 agreement) — but offers essentially no latency benefit on the prod quant (4480 vs 4580 ms median).
- `think: false` on `/api/chat` is **~7× faster** (627 ms median, p90 763 ms) and produces no routing regressions on the regex-claim-eligible majority of household traffic ("play radio N", "stop", "play X on spotify", "what's the weather", "what's playing"). The 7 disagreements it does produce are concentrated in the aggregator path, where multi-tool ambiguity needs reasoning.

That partition tells us where the latency win lives:

- **Aggregator path** (12 tools, full ambiguity, ~36% of corpus traffic): must keep reasoning → `think: true`.
- **Scoped-skill LLM calls** (1-3 tools, post regex-claim, ~64% of corpus traffic): entity extraction only → `think: false` is enough.

Weighted estimate: voice-LLM median drops from ~4.6 s to ~2.0 s, with the win concentrating on the most-frequently-hit kitchen turns. The change also collapses two fragile components (3-min ping cadence two minutes inside a 5-min server TTL; per-call gRPC connect overhead that consumed half the client timeout budget the parent change just bumped) into single clean equivalents.

Phase 3 (on-VM containers) is the active phase. This is a Pi-orchestrator hot-path optimisation; nothing in the deployment shape changes.

## What Changes

- **Persistent ASR gRPC channel.** Convert `crates/radiobox-asr-client/src/lib.rs::transcribe` from a connect-per-call free function to a persistent `tonic::transport::Channel` held in orchestrator state. Per-call timeout stays via `tonic::Request::set_timeout`. Tonic's built-in reconnect handles transient drops (to be verified against the in-use Tonic version).
- **Switch the intent path to Ollama's native `/api/chat`.** `radiobox_voice::ollama::chat` (the one remaining `/v1/chat/completions` caller after `remove-voice-intent-audio-path`) targets `/api/chat`. Body includes `keep_alive: "24h"` (now honoured by the body field). Update `parse_tool_call` for the `message.tool_calls[]` shape (drop the `choices[0]` wrapper). Argument-as-string-or-object handling already exists at lines 337-341.
- **Hybrid reasoning: per-call-site `think` toggle.** `ollama::chat` grows a `think: bool` parameter (or equivalent — two thin variants is also fine; design.md picks). Aggregator call site (`LlmFallthroughSkill`) passes `think: true`. Scoped-skill LLM call sites pass `think: false`. **Scoped-LLM replay validation is a blocking task** before slice (2) merges: replay the same corpus against each scoped skill's prompt+tools and assert zero routing regressions per skill.
- **Delete the 3-min keep-alive ping loop.** [crates/radiobox-orchestrator/src/server.rs:355-370](../../../crates/radiobox-orchestrator/src/server.rs#L355-L370) goes away. Replaced by a single startup warmup call so the post-deploy "first turn isn't cold" property is preserved.
- **Sweep stale `RADIOBOX_ASR_ENABLED` clauses from `latency-observability`.** Three spec locations (lines 96, 98, 112-113, 161). `voice.asr` becomes unconditional; `voice.intent` becomes "emitted on any path that reaches `ollama::chat` (aggregator or scoped LLM)"; the scenario AND-clause referencing the flag drops.

Deployment target: orchestrator on the Mac Studio (running on Pi+UTM via the Quadlet stack). No content-tier change; no VPN/IP-routing change.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `latency-observability`: emission conditions for the `voice.asr` and `voice.intent` spans change — `voice.asr` is now unconditional on every `/listen`; `voice.intent` is emitted on any path that reaches `ollama::chat` (aggregator OR scoped LLM). The set of spans is unchanged. The implementation paths feeding these spans become cheaper (persistent ASR channel; native Ollama endpoint; hybrid reasoning) but the spec contract is the emission rules, which are what need rewording.

## Impact

**Affected code**
- `crates/radiobox-asr-client/src/lib.rs` — `transcribe` signature and call-site plumbing.
- `crates/radiobox-orchestrator/src/server.rs` — ASR channel ownership in `ServerState`; removal of the periodic keep-alive task; addition of a one-shot startup warmup.
- `crates/radiobox-voice/src/ollama.rs` — `chat()` endpoint + body; `think` parameter; `parse_tool_call` response-shape adapter; `refresh_keep_alive()` deletion or repurpose; `warmup()` unification onto the native endpoint.
- `crates/radiobox-voice/src/skill.rs` and `crates/radiobox-orchestrator/src/skills/*.rs` — scoped-skill LLM call sites pass `think: false`; the aggregator (`LlmFallthroughSkill`) passes `think: true`.

**Affected specs**
- `openspec/specs/latency-observability/spec.md` — three text locations cited above.

**Affected runtime dependencies**
- Local Ollama (laptop dev) and Mac Studio Ollama (prod) — no version requirement change; both endpoints exist on every Ollama version we support.
- Mac Studio whisper.cpp ASR LaunchDaemon — no change.

**Tests**
- `parse_tool_call` unit tests need the new `message.tool_calls[]` shape covered alongside the existing `choices[0].message.tool_calls[]` shape.
- New integration test: orchestrator startup primes the model within N seconds (covers the lost ping-loop "first tick immediate" property).
- New regression test: corpus replay (55 real activations) held in-tree as a checked-in fixture, asserting zero routing divergence per scoped skill under `think: false` and per aggregator under `think: true`.

**Non-impact**
- No change to `speech-understanding` spec — ASR endpoint and Ollama endpoint are implementation details below the capability surface; mandatory-ASR + text-only-intent (the user-visible contract) is unchanged.
- No change to deployment topology, container layout, or VPN routing.
- No model swap. `gemma4:e4b` (dev) / `gemma4:e4b-nvfp4` (prod) stay the resident voice model.
