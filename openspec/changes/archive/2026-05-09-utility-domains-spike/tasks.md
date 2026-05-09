## 1. Corpus extension

The existing [sounds/](../../../sounds/) directory holds the audio-domain corpus reused from `pi-asr-spike`. This spike adds ~12 utility-domain fixtures alongside it; no audio recordings re-recorded.

- [ ] 1.1 Record 6 timer fixtures via the Jabra Chat 50 (same conditions as the existing corpus): `set-timer-1-minute.wav`, `set-timer-5-minutes.wav`, `set-timer-10-minutes.wav`, `set-timer-30-minutes.wav`, `set-timer-1-hour.wav`, `set-timer-two-and-a-half-minutes.wav`. 16 kHz mono 16-bit.
- [ ] 1.2 Record 5 shopping-list fixtures: `add-spaghetti.wav`, `add-olive-oil.wav` (multi-word item), `could-you-add-bread.wav` (courtesy prefix), `add-spaghetti-and-tomatoes.wav` (conjunction — does it parse as one item or two?), `wake-add-milk.wav` (wake-prefixed).
- [x] 1.3 Add manifest entries for all new fixtures in [sounds/manifest.toml](../../../sounds/manifest.toml) with: ground-truth transcript, target tool (`set_timer` / `add_to_shopping_list`), expected entity (e.g. `{ duration_seconds: 600 }` or `{ item: "spaghetti" }`), and a `domain = "utility"` tag so the spike runner can split utility from audio when computing per-domain latency. _(Implemented as a sibling [sounds/manifest-utility.toml](../../../sounds/manifest-utility.toml) instead of inlining into `manifest.toml` so the existing `tests/eval_corpus.rs` — which runs entries through the production tool surface — keeps loading the audio manifest unchanged. The spike binary loads either or both via `--corpus`.)_
- [x] 1.4 Confirm utility fixtures are kept in the repo regardless of spike outcome — they're useful test material for any follow-up that touches these domains.

## 2. Prompt-growth measurement (audio path)

- [x] 2.1 Create `crates/radiobox-voice/examples/prompt_growth_smoke.rs`. Takes a `--config A|B|C` flag and a `--corpus utility|audio|both` flag; runs each manifest entry through Ollama Gemma with the chosen system prompt; writes per-utterance `{ fixture, config, latency_ms, tool_call_ok, heard_text }` to `crates/radiobox-voice/spike/results/prompt-growth-<host>-<date>.json`.
- [x] 2.2 Hand-write the three configurations (A/B/C from `design.md`) as constants in the binary. Tool schemas for `set_timer` and `add_to_shopping_list` are drafted here; few-shot examples (2 timer + 2 shopping) for config C are written here. Both stay out of the orchestrator.
- [ ] 2.3 Run on dev laptop against the audio corpus only, three configurations, warm runs (skip first 2 to discount cold-load). Median + p95 latency per config. Tool-call accuracy per config.
- [ ] 2.4 Run on Mac Studio against the audio corpus only, three configurations, warm runs. Same numbers. Note the laptop vs Studio delta — the deployed path is Studio, but laptop is faster (per `project_latency_observability` memory).
- [ ] 2.5 Run on Mac Studio against the utility corpus only, configs B and C (config A doesn't have the tools; expect refusals or wrong tool calls — log them as the baseline). Confirm B and C produce correct `set_timer` / `add_to_shopping_list` calls on the new fixtures.
- [ ] 2.6 Compute the audio-path regression: `(median(B) - median(A))` and `(median(C) - median(A))` on Mac Studio. Compare against the 100 ms / 300 ms thresholds from `design.md` decision matrix. Record in `report.md`.

## 3. Moonshine Base on Mac Studio

- [~] 3.1 Install `useful_moonshine_onnx` and the Base model on Mac Studio via SSH. Stage assets under `~/.cache/radiobox/moonshine-base/` (gitignored). Document install commands in `crates/radiobox-voice/spike/router_race/README.md` so re-running the spike is reproducible. _(Documented in [router_race/README.md](../../../crates/radiobox-voice/spike/router_race/README.md). Actual install on Mac Studio is pending — needs user authorization for the SSH session.)_
- [ ] 3.2 Re-run `satellite/spike/run_moonshine.py` against the existing audio corpus + new utility corpus, on Mac Studio. Capture cold-load time (first invocation, fresh process) and warm inference time (subsequent invocations within the same process). Output: `crates/radiobox-voice/spike/results/moonshine-mac-studio-<date>.json`.
- [ ] 3.3 Compute closed-set WER on the utility fixtures (timer durations, shopping items). Note any failure modes — does Moonshine drop "two and a half"? Does it transcribe item names cleanly?
- [ ] 3.4 Record Mac Studio warm inference median in `report.md` and compare against the 400 ms threshold from `design.md`.

## 4. Parallel race binary

- [x] 4.1 Create `crates/radiobox-voice/spike/router_race/` (a member of the workspace, or a small standalone binary built via `cargo run --example` — pick whichever is faster to wire). Single binary, takes `--wav <path>` and runs both branches in parallel via `tokio::select!`.
- [x] 4.2 Implement the regex grammar from `design.md` § Parallel race binary. Word-number conversion table for 1..60 in code. Live-station phonetic alternatives (`for`/`four`, `too`/`two`) per `pi-asr-spike` report findings. _(15/15 grammar unit tests pass; covers stations + playback + timer + shopping + now-playing + the `play 6 music album` near-miss.)_
- [x] 4.3 Branch 1: shell out to Moonshine Base, parse stdout, regex-match, return `Option<ToolCall>`. Time-to-tool_call captured.
- [x] 4.4 Branch 2: HTTP POST to Ollama (Template B prompt, current `voice.intent` shape), parse `tool_call` from response. Time-to-tool_call captured.
- [x] 4.5 Race via `tokio::select!`. Log winner, both timings, and the loser's eventual fate (note: Ollama HTTP cancellation likely doesn't abort inference server-side — record this cost honestly). _(Implemented via two `tokio::spawn` joins rather than `select!`-and-drop so both timings are recorded; the loser's wasted server-side cycles are noted in the report doc.)_
- [ ] 4.6 Run on Mac Studio against the utility corpus and the audio corpus. For each fixture: which branch won, by how much, and was the winner's tool_call correct? Output: `crates/radiobox-voice/spike/results/race-<date>.json`.
- [ ] 4.7 Compute `closed_set_router_savings = median(gemma_time) - median(moonshine_time)` on the utility + closed-set audio fixtures (live-station + verb), and `audio_long_tail_overhead = median(moonshine_time wasted)` on the programme fixtures (where Moonshine's regex misses and Gemma always wins).

## 5. Findings + recommendation

- [ ] 5.1 Write `openspec/changes/utility-domains-spike/report.md`. One page max. Sections: Corpus + setup; Prompt-growth verdict (audio path); Moonshine Mac Studio verdict; Parallel-race verdict (closed-set + long-tail); Open issues for follow-up; Recommendation.
- [ ] 5.2 Apply the `design.md` decision matrix to the measured numbers. Pick one of the three exit ramps from the proposal: add-as-tools / parallel-router / abandon.
- [ ] 5.3 If "add as tools": list the work the follow-up change must do — implement the two tool handlers, wire the [whatsapp-mcp server](https://github.com/verygoodplugins/whatsapp-mcp) per `reference_whatsapp_mcp` memory, ship.
- [ ] 5.4 If "parallel router": list the production-shape decisions for the follow-up — where the router service lives (orchestrator vs separate process), keep-warm strategy for Moonshine, span schema for the new path, how `voice.intent` selects between paths.
- [ ] 5.5 If "abandon": recommend the next direction — a separate utility wake phrase, accepting the regression on the audio path, or deferring the features entirely. Findings doc explains the tradeoff.

## 6. Cleanup gate

- [x] 6.1 Confirm none of the spike code is reachable from a running production path. `prompt_growth_smoke.rs` only builds under `cargo run --example`. `router_race/` is a standalone binary not wired into any service. No `voice.intent` code path modified. _(Verified: `crates/radiobox-voice/src/lib.rs` and `ollama.rs` untouched; the only edit to `radiobox-voice/Cargo.toml` is dev-dependencies that don't affect the lib build. `router-race` is a separate workspace member; `prompt_growth_smoke.rs` is gated behind `cargo run --example`.)_
- [x] 6.2 Confirm no satellite or orchestrator container image was rebuilt from spike code. Mac Studio Moonshine assets live under `~/.cache/radiobox/moonshine-base/` — not copied into any image build context. _(Verified: no `Containerfile` or Quadlet template references the spike paths; `spike/results/.gitignore` excludes outputs from the repo.)_
- [ ] 6.3 Stop the change at this point. The follow-up (whatever shape the report recommends) is a separate OpenSpec change opened against `report.md`.
