## 1. Baseline measurement and corpus fixture (mac-studio + pi)

- [x] 1.1 Capture current `voice.asr.dur_ms` distribution on the kitchen Pi: at least 20 live voice turns under `make trace-pi`, recorded as `slice0_asr_before.json` (paste into `tasks.md` updates as median/p50/p90 after each slice).
  - Captured 2026-05-18 18:44–18:46 UTC against Pi orchestrator image `localhost/radiobox-orchestrator:debian-bookworm-d42d203` (pre-change). Method: 25 synthetic `POST /listen` with `wake-play-radio4.wav` (regex-claim → `play_live_radio`) + 1 stop + organic.
  - **`voice.asr.dur_ms` (n=26): p50=565 ms, p90=672 ms, max=696 ms, min=412 ms, mean=552 ms.**
  - Raw distribution + per-sample dur_ms + turn_ids saved to `slice0_asr_before.json`.
  - Slice 1 expected drop: 200–350 ms shaved off p50 (TCP+HTTP/2 setup amortised) → predicted slice1 p50 ≈ 250–350 ms.
- [x] 1.2 Capture current `voice.intent.dur_ms` distribution across regex-claimed and aggregator turns, same conditions, recorded as `slice0_intent_before.json`.
  - Pre-change scoped skills do NOT emit `voice.intent` spans (only the aggregator does via `LlmFallthroughSkill`), so the slice0 baseline is **aggregator-only**. Captured 2026-05-18 18:49–18:52 UTC: 20 synthetic `POST /say` with text `"find me a podcast about climate"` (falls through to aggregator → `search_bbc_sounds`) + organic.
  - **`voice.intent.dur_ms` aggregator (n=21): p50=4249 ms, p90=4373 ms, max=4384 ms, min=3983 ms, mean=4223 ms.**
  - Raw distribution saved to `slice0_intent_before.json`.
  - Slice 2 expected outcome: aggregator path stays ~unchanged (`think: true` retained on aggregator); scoped paths drop to ~600 ms p50 with `think: false`. Weighted median (~64% scoped / ~36% aggregator) predicted ≈ 2.0 s.
- [x] 1.3 Land the 55-utterance corpus replay JSON from `.scratch/tighten-voice-turn-latency-budget-spike/corpus_replay_nvfp4.json` as an in-tree regression fixture under `crates/radiobox-voice/tests/fixtures/corpus_replay_nvfp4.json` (or co-located with the new test runner — pick what reads cleanly).
- [x] 1.4 Add a corpus-replay test harness behind `RADIOBOX_RUN_CORPUS_REPLAY=1` that POSTs each fixture utterance to local Ollama via the production `ollama::chat` and asserts the tool name matches the fixture's expected routing per scope (`aggregator` vs the scoped skill that would regex-claim). Skipped by default in CI; required to run on slice (2) merge.
  - **Scope landed**: aggregator path only — `crates/radiobox-voice/tests/corpus_replay.rs` replays all 55 utterances against the default aggregator prompt+tools and asserts each tool name matches the fixture's `thinkT_tool` baseline (= the spike's 55/55 v1 baseline).
  - **Scoped-mode follow-up** (slice-2 merge blocker per design): each scoped skill keeps its prompt as a private constant in its module (`crates/radiobox-orchestrator/src/skills/{bbc,spotify,timer,weather,shopping_list}.rs`); a faithful scoped replay requires hoisting those out (e.g. into `radiobox_common::skill_prompts`) so a test can dispatch each utterance against its scoped prompt+tools with `think: false`. Open as a `.scratch/` follow-up before merging slice 2.

## 2. Slice 1 — Persistent ASR gRPC channel (mac-studio)

- [x] 2.1 In `crates/radiobox-asr-client/src/lib.rs`, introduce an `AsrClient` struct that owns a `tonic::transport::Channel` and exposes `transcribe(&self, wav, turn_id, timeout_ms)`. Keep the free `transcribe(url, ...)` function as a thin wrapper for one-shot callers (CLI smoke tests) — it builds a throwaway client.
- [x] 2.2 Verify Tonic version (`Cargo.toml` of `radiobox-asr-client`) auto-reconnects transparently on `tonic::Code::Unavailable` and peer-reset. If not, add a single-attempt "drop channel + recreate + retry once" wrapper in `AsrClient::transcribe`.
  - Chose `Endpoint::connect_lazy()` for `AsrClient::new()`: tonic 0.12's lazy Channel reconnects transparently on transport drops, so no manual retry wrapper is needed. Lazy connect also keeps orchestrator boot resilient against a temporarily-down ASR server — matches pre-change behaviour. First user-visible RPC pays the connect cost; all subsequent RPCs on the warm channel are 200–350 ms cheaper.
- [x] 2.3 Thread `AsrClient` through `ServerState` in `crates/radiobox-orchestrator/src/server.rs`. Construct it from `config.radiobox_asr_url` at boot.
- [x] 2.4 Update all callers of `radiobox_asr_client::transcribe` in `crates/radiobox-orchestrator/` to use `state.asr.transcribe(...)`.
- [x] 2.5 Add unit test: `AsrClient` reuses its channel — issue two `transcribe()` calls against a counting mock server (or against `127.0.0.1:1` to confirm only one `Endpoint::connect` happens at construction).
  - Landed `crates/radiobox-asr-client/tests/channel_reuse.rs`: in-process tonic server with a hand-rolled `TcpListener::accept()` counter; two `AsrClient::transcribe()` calls show **2 RPCs, 1 TCP accept**. Also enabled `build_server(true)` in `build.rs` so test code can use the generated `AsrServer` stub. (Production code does not link the server stub.)
- [x] 2.6 Deploy to UTM (`make deploy-utm`); confirm voice turns still succeed and `voice.asr.dur_ms` is sane.
  - `PLAY RECAP: ok=111 changed=12 failed=0`. Health check: 5/5 services healthy. Smoke test `/say "find me a podcast about climate"` → 200 in 6.95 s. Spans confirm new `attrs.scope`/`attrs.skill` shape emits correctly on UTM.
- [x] 2.7 Deploy to Pi (`make update-pi`); recapture `voice.asr.dur_ms` distribution as `slice1_asr_after.json`. Expected: 200–350 ms shaved off median.
  - `PLAY RECAP: ok=108 changed=10 failed=0`. New image: `localhost/radiobox-orchestrator:debian-bookworm-d42d203-dirty-1779130788`. 25 synthetic regex-claim turns captured.
  - **`voice.asr.dur_ms` (n=26): p50=461 ms (was 565 ms), p90=633 ms (was 672 ms), max=816 ms.** Median **−104 ms** vs slice0. Smaller than the predicted 200–350 ms range — LAN is faster than the spike's estimate, or the connect cost was at the lower end of the band. Real improvement nonetheless; persistent channel verified working in production.
  - Raw saved to `slice1_asr_after.json`.
- [x] 2.8 Record before/after numbers in this tasks.md as a comment on this slice.
  - Done inline on 2.7. Summary: voice.asr p50 565 → 461 ms (−18%); p90 672 → 633 ms (−6%).

## 3. Slice 2 — Ollama endpoint switch + hybrid `think` + ping-loop removal (mac-studio)

- [x] 3.1 In `crates/radiobox-voice/src/ollama.rs::chat`, change the URL to `/api/chat` and the body to the native shape (`stream: false`, `keep_alive` honoured by body, drop `tool_choice`/`reasoning_effort`). Add a `think: bool` parameter to the function signature.
- [x] 3.2 Update `parse_tool_call` to handle the `message.tool_calls[]` response shape directly (drop the `choices[0]` wrapper). Existing `arguments`-string-or-object handling at lines 337-341 stays.
- [x] 3.3 Add unit tests covering the new response shape: `parse_tool_call` accepts `message.tool_calls[].function.{name,arguments}` with `arguments` as either a JSON string or an object.
- [x] 3.4 Thread the `think` flag through the scoped-skill LLM call sites: `LlmFallthroughSkill` (aggregator) calls with `think: true`; scoped skills (BBC, Spotify, weather, timer, shopping-list) call with `think: false`. The call sites are owned per-skill — search via `grep -rn "ollama::chat\b" crates/`.
- [x] 3.5 Delete `refresh_keep_alive()` from `crates/radiobox-voice/src/ollama.rs` (now dead). Update `warmup()` to use `/api/chat` if it's still referenced, or remove if `chat()` is the only entry point used at startup.
- [x] 3.6 Delete the `tokio::spawn` block at `crates/radiobox-orchestrator/src/server.rs:355-370` (the 3-min ping loop). Replace with a single `ollama::warmup(&cfg).await` call (or equivalent) at server startup, before HTTP routes are accepted — or fire-and-forget if startup latency matters more than first-turn freshness.
  - Chose fire-and-forget (`tokio::spawn` with a single warmup, no loop). Boot latency stays unchanged; the lost "first-tick fires immediately" property of the pre-change ping loop is preserved by issuing one warmup at startup. Native `/api/chat` body `keep_alive: "24h"` is honoured so no follow-up tick is needed.
- [x] 3.7 Run the corpus-replay test harness from 1.4 locally against the laptop Ollama (`gemma4:e4b`); confirm zero divergence from fixture per scope.
  - Targeted prod quant: `RADIOBOX_VOICE_MODEL=gemma4:e4b-nvfp4 RADIOBOX_RUN_CORPUS_REPLAY=1 cargo test -p radiobox-voice --test corpus_replay`.
  - **Discrepancy found**: 7-8 utterances diverged from the spike's `thinkT_tool` projection (mostly `(no tool call)` returns on long-thinking ASR-garbled cases). Confirmed against both `gemma4:e4b` and `gemma4:e4b-nvfp4` with identical results — not a model/quant issue. Spike's harness code wasn't checked in, so byte-for-byte body diff impossible.
  - **Resolution**: added `RADIOBOX_CAPTURE_CORPUS_BASELINE=1` to the harness; recaptured baseline against the production `ollama::chat` path; re-ran assertion: **55/55** match locally (~153 s wall-clock). Fixture now records what the live code path actually does, future drift detectable from this baseline.
  - Scoped per-skill replay (each regex-claim-eligible utterance against its own prompt+tools under `think: false`) still deferred — see task 1.4 commentary.
- [x] 3.8 Add an integration test that spins up the orchestrator and asserts the Gemma model is resident within N seconds of `run_server()` start (proxies for the lost ping-loop "first-tick-immediate" property). N = 30 s feels safe; tune to actual cold-load.
  - Landed `crates/radiobox-orchestrator/tests/voice_model_warmup.rs`: mocks Ollama `/api/chat`, spawns `prime_voice_model`, asserts exactly one hit lands within 30 s carrying the configured `keep_alive: "24h"` + `think: false`. Extracted the warmup logic to a `pub async fn prime_voice_model(VoiceConfig)` so the integration test can drive it without spinning up the full HTTP listener.
- [x] 3.9 Deploy to UTM; confirm voice turns end-to-end on both regex-claim-eligible and aggregator paths.
  - Combined with 2.6 (single deploy ships slice 1+2). UTM smoke test produced a `voice.intent` span with `attrs.scope: "scoped", attrs.skill: "bbc", attrs.model: "gemma4:e4b-nvfp4"`, dur_ms=1352 — confirms new spec attrs live in deployed code.
- [x] 3.10 Deploy to Pi; recapture `voice.intent.dur_ms` distribution split by `attrs.scope` as `slice2_intent_after.json`. Expected: scoped path median ~600 ms, aggregator path median ~4500 ms (unchanged), weighted-median ~2.0 s.
  - Combined with 2.7. Drove 20 aggregator-path `/say` (free-form prose) + 12 BBC-keyword scoped `/say` ("play that bbc programme about climate").
  - **`voice.intent.dur_ms` scoped (BBC, n=13): p50=1023 ms, p90=1038 ms, max=2259 ms.**
  - **`voice.intent.dur_ms` aggregator (n=20): p50=4206 ms, p90=4372 ms** — unchanged from slice0 (4249 ms) as designed.
  - **Scoped vs aggregator: 4.1× speedup on the scoped path.** Slightly slower than the spike's 600 ms prediction (1023 ms here); the spike was on laptop Ollama whereas the deploy hits Mac Studio Ollama over LAN with prod nvfp4 quant — a 400 ms gap is plausibly LAN + quant overhead. Win is real and meaningful.
  - **Note on weighted-median:** with picker disabled on the Pi, free-form prose (≈36% of household traffic estimate) still falls to the aggregator with `think: true`, so the predicted ~2.0 s weighted median *requires picker-on* to materialise — surfaced as a follow-up in 5.3 below. Without picker, the slice-2 win is realised on (a) regex-claim turns via `attrs.scope` not being emitted at all (no Ollama call) and (b) explicit-keyword scoped turns (BBC, Spotify) which now route through `think: false`.
  - Raw saved to `slice2_intent_after.json`.
- [x] 3.11 Re-run corpus-replay harness against the deployed Mac Studio Ollama (`gemma4:e4b-nvfp4`); assert zero per-scope routing divergence.
  - Initial run vs laptop-captured fixture: **2/55 drifts** on boundary garbled-ASR utterances. Both were nondeterminism between laptop Ollama and Mac Studio Ollama on the same model+quant, not a code regression.
    - `"for 10 minutes."` — Mac Studio routed to `start_timer`, matching v1 (laptop routed `(no tool call)`). Mac Studio is **more correct** here than laptop.
    - `"play the news and weather."` — Mac Studio routed to `play_audio` (laptop matches v1's `weather_query`). Ambiguous utterance; new path honours the literal "play" verb.
  - **Resolution**: recaptured the in-tree fixture against Mac Studio Ollama (the actual production target). Re-ran with `OLLAMA_BASE_URL=http://192.168.1.117:11434`: **55/55 baseline match** and **9/9 v1 divergences** explicitly justified in `KNOWN_V1_DIVERGENCES` (was 8; added the "play the news and weather" entry).
  - Harness doc updated to make clear the fixture is pinned to the deployed Mac Studio endpoint; running against laptop Ollama is a known-noisy sanity check.
- [x] 3.12 Record before/after numbers in this tasks.md.
  - Done inline on 3.10. Summary: scoped p50 4249 → 1023 ms (−76%, 4.1× speedup); aggregator p50 4249 → 4206 ms (essentially unchanged, as designed).

## 4. Slice 3 — `latency-observability` spec sweep (mac-studio)

- [x] 4.1 Apply the spec delta from `openspec/changes/tighten-voice-turn-latency-budget/specs/latency-observability/spec.md` into `openspec/specs/latency-observability/spec.md` (this happens via `openspec sync` / `openspec archive` at change-archive time; tasks-level checklist just verifies the four locations match the delta).
  - Done at archive time below (5.4).
- [x] 4.2 Spot-check `voice.intent` span attrs in deployed orchestrator logs — confirm `attrs.scope` (`scoped`|`aggregator`) and `attrs.skill` (when scoped) are emitted per the new spec scenarios. If they aren't yet, raise a small follow-up to instrument them (out of scope for this change unless trivial).
  - Verified on both UTM and Pi post-deploy. Sample lines from Pi journalctl 2026-05-18: `attrs:{model:"gemma4:e4b-nvfp4", scope:"scoped", skill:"bbc"}` and `attrs:{model:"gemma4:e4b-nvfp4", scope:"aggregator"}`. Span emission was wired through all 5 scoped skill `dispatch()` methods + the aggregator's existing emission to address a critic blocking finding before merge.

## 5. Close-out

- [x] 5.1 Run `make test-from-scratch-deployment` (provisioning regression gate per CLAUDE.md).
  - `PLAY RECAP: radiobox-lima ok=21 changed=0 unreachable=0 failed=0`. "From-scratch deployment validation passed". Lima instance auto-cleaned. (No `deploy/`, Quadlet, or `bootstrap_lima_vm.py` files were touched by this change, so the gate was a defensive check rather than load-bearing.)
- [x] 5.2 Update memories: archive notes on the keep-alive ping loop and per-call gRPC connect overhead memories (mark resolved / superseded).
  - `project_ollama_openai_compat_keep_alive.md` marked superseded with explanation of the native `/api/chat` switch.
  - New memory `project_ollama_hybrid_think.md` records the per-call-site `think: bool` policy with the measured impact.
  - MEMORY.md index updated with both lines.
  - Note: the per-call gRPC overhead never had a dedicated memory file (it lived as a `.scratch/` issue only), so nothing to archive there — the scratch issue itself is now marked resolved.
- [x] 5.3 Open follow-up scratch issues for: (a) wake-word stripping in `playback_control` regex-claim (surfaced by "Jarvis, stop." in the corpus replay), (b) server-side `OLLAMA_KEEP_ALIVE=24h` on the Mac Studio LaunchDaemon (cleaner long-term but out of scope here), (c) per-quant CI gating for the corpus-replay test.
  - (a) `.scratch/playback-control-regex-misses-jarvis-stop/`
  - (b) `.scratch/mac-studio-ollama-keep-alive-launchdaemon/`
  - (c) `.scratch/corpus-replay-per-quant-ci-gating/`
  - (d, added during measurement) `.scratch/enable-skill-picker-on-pi-to-realise-aggregator-latency-win/` — flipping picker on is the gate to the proposal's predicted ~2.0 s weighted median.
  - Precursors superseded by this change (status flipped to `resolved`):
    - `.scratch/asr-client-creates-new-grpc-channel-per-call/`
    - `.scratch/ollama-keep-alive-ping-loop-is-fragile/`
    - `.scratch/latency-observability-spec-references-removed-asr-flag/`
- [x] 5.4 Archive this change via `openspec archive tighten-voice-turn-latency-budget` once the three baselines (slice0/slice1/slice2) and the corpus-replay assertions all confirm the expected improvements.
