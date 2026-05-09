## Why

Two new feature requests have arrived: timers ("Hey Jarvis, set a timer for ten minutes") and a WhatsApp shopping list ("Hey Jarvis, add spaghetti to the shopping list"). Neither has anything to do with audio playback, but both go through the same multimodal `voice.intent` path that today drives gemma4:e4b with Template B (audio + transcript hint, established by [pi-asr-spike report](../archive/2026-05-07-pi-asr-spike/report.md)).

The audio path is currently in a "good enough" latency band — 2.0–2.2 s warm on Mac Studio, with the [wake-vad-endpoint](../archive/2026-05-08-wake-vad-endpoint/proposal.md) and [satellite-local-ack](../archive/2026-05-08-satellite-local-ack/proposal.md) changes having reclaimed 2–3 s of fixed-window capture and ~1 s of orchestrator-routed Piper ack. That budget is fragile: every new tool in the system prompt and every new few-shot example grows the per-turn cost on a path users notice. Adding `set_timer` and `add_to_shopping_list` naively could regress the audio path that has nothing to do with these features.

The [pi-asr-spike report](../archive/2026-05-07-pi-asr-spike/report.md) explicitly deferred a closed-set fast path: "Re-evaluate only if, after VAD endpointing and the planned Piper 'thinking phrase', the warm wake-to-music latency still feels unacceptable." VAD endpointing and the satellite-local ack have both shipped; before deciding whether to revive that fast path *or* to just bolt the new domains onto the multimodal prompt, three concrete numbers are needed.

Two open questions (WhatsApp send is **not one of them** — solved infrastructure via the [whatsapp-mcp server](https://github.com/verygoodplugins/whatsapp-mcp), which slots into the orchestrator's MCP tool surface like any other tool):

1. **What is the prompt-growth cost on the audio path?** If we declare `set_timer` and `add_to_shopping_list` as ordinary tools (with or without illustrative few-shot examples), how much does median/p95 audio-to-tool_call latency move on the existing 50-utterance corpus? Is the regression sub-100 ms (acceptable, ship it) or sub-second (unacceptable, find another shape)?
2. **If we need a parallel STT router, where does it run and is it actually faster than just letting Gemma do it?** Mac Studio Moonshine Base warm latency is unmeasured; UTM aarch64 was 597 ms median in the previous spike. Pi-local was ruled out for ASR (1.2–2.4 s extrapolated). Mac Studio next to the Ollama call is the natural place — but does the parallel race save enough on closed-set commands to justify the build cost, post-VAD?

This is a throwaway-grade spike whose single deliverable is a written report ending with one of: "add as ordinary tools, prompt growth is fine"; "add via parallel STT router, here's the shape"; or "abandon — neither delivery shape preserves the audio path's latency".

## What Changes

- **NEW:** `crates/radiobox-voice/examples/prompt_growth_smoke.rs` — measures audio-to-tool_call latency on the existing 50-utterance corpus across three system-prompt configurations: (A) today's prompt unchanged, (B) today's prompt + `set_timer` and `add_to_shopping_list` declared as tools, no new few-shot, (C) configuration B + two illustrative few-shot examples per new domain. Outputs CSV with median/p95 per configuration plus tool_call accuracy on the closed-set audio fixtures (which must stay green across configurations or the regression isn't just latency).
- **NEW:** `crates/radiobox-voice/spike/router_race/` — standalone Rust binary that takes a captured WAV and fires two coroutines in parallel: (1) Moonshine Base via `onnxruntime` plus a small regex grammar covering live stations, playback verbs, timer durations, and shopping list adds; (2) the existing Ollama Gemma call. Logs which path produced a valid tool_call first, the time-to-tool_call for each, and what happens to the loser (cancel, discard, await). No service wiring; measurement only.
- **NEW:** Moonshine Base on Mac Studio — the spike installs the model under a gitignored `~/.cache/radiobox/moonshine-base/` path and runs warm/cold inference timing on the dev laptop and on Mac Studio (when reachable on the LAN per `reference_mac_studio` memory). Reports cold-load and warm-inference numbers per host.
- **NEW (corpus):** ~12 utterances added to `sounds/` and `sounds/manifest.toml` covering the new domains — timer durations (1/5/10/30 minutes, 1 hour, "two and a half minutes"), shopping adds (single item, multi-word item, "could you" courtesy prefix, conjunction "spaghetti and tomatoes"), and a wake-prefixed variant. Recorded on the Jabra Chat 50, same conditions as the existing corpus.
- **NEW:** `openspec/changes/utility-domains-spike/report.md` — written at the end, with: the prompt-growth table, the parallel-race table broken out by closed-set vs long-tail utterances, and a recommendation for the follow-up change's shape.

**Non-goals (deferred to whichever change picks up the recommendation):**

- The actual `set_timer` / `add_to_shopping_list` implementations — handler logic, timer alarm sound, persistence, MCP wiring, Quadlet packaging.
- Wiring up the [whatsapp-mcp server](https://github.com/verygoodplugins/whatsapp-mcp) — known infrastructure, picked up by the follow-up change once the spike has decided the delivery shape.
- Production wiring of any STT router. The spike's measurements run from `examples/` and a standalone binary, not from `voice.intent`.
- Satellite changes — the wake/VAD/ack path stays as it is today.
- Container packaging or deployment of Moonshine.
- Reading shopping-list state back to the user (i.e. inbound WhatsApp / list summary).
- Ollama keep-warm tuning — the spike notes cold vs warm separately but does not propose a fix.

## Capabilities

No spec changes in this slice. The spike's output is a report that informs the follow-up change's spec edits (likely on `speech-understanding`, possibly a new `home-utility-commands` capability, decided by findings).

## Impact

- **Code:** Throwaway examples under `crates/radiobox-voice/examples/` and `crates/radiobox-voice/spike/`. No production code paths modified.
- **APIs / external surface:** None.
- **Tests / fixtures:** ~12 new WAV fixtures kept regardless of spike outcome — useful test material for any future change that touches timers or list-adds.
- **Deployment:** None. Spike runs from a developer checkout against local Ollama (`127.0.0.1:11434` per `project_dev_ollama_local`) and a local Moonshine model file. Mac Studio inference is run over SSH against the existing `MazdasMacStudio` host; no new services installed there.
- **Dependencies:**
  - Add (spike scope only, gitignored): Moonshine Base ONNX assets (~200 MB), `onnxruntime` (already present in `satellite/uv.lock`; new for `crates/radiobox-voice` if used in Rust — the spike may shell out to `python` to reuse `satellite/spike/run_moonshine.py`-style invocation rather than introduce an `onnxruntime-rs` dep).
  - Remove: none.
- **Risk:**
  - Spike shows "just add as tools" gives ≤ 100 ms regression and accuracy holds → simplest delivery wins; parallel router is unjustified architecture work.
  - Spike shows tool addition meaningfully regresses (≥ 300 ms) the audio path → parallel router becomes the recommended shape; follow-up builds it as a production component on Mac Studio.
  - Mac Studio Moonshine cold-load is multi-second and there's no cheap keep-warm → cold-first-command-of-session penalty needs scoping; spike notes a recommended mitigation (idle ping vs accept it).
  - Audio-path regression with new tools is large *and* parallel router doesn't beat it post-VAD → both delivery shapes fail; recommendation is "abandon, the latency cost isn't worth the feature".

## Exit criterion

The spike is done when `report.md` is committed and recommends one of:

1. **Add as ordinary tools.** Audio-path latency regression ≤ 100 ms with tools added (configuration B or C), tool_call accuracy on the audio fixtures unchanged. Follow-up change is small: implement the two tool handlers, wire the whatsapp-mcp into the orchestrator's MCP tool surface, ship.
2. **Add via parallel STT router.** Audio-path regresses meaningfully when tools are added; Moonshine Base on Mac Studio is fast enough warm; parallel race is the cleanest way to add domains without inflating the audio prompt. Follow-up builds the router as a production component, with the new domains living entirely on the STT branch.
3. **Abandon.** Both delivery shapes regress the audio path beyond tolerance. Findings doc explains why and proposes an alternative direction (e.g. wake-word variants, a separate utility wake phrase, or accepting the regression).
