# Aggregator prompt cold-prefill blows the intent deadline → "Sorry, I cannot understand speech right now"

Status: done (fix implemented 2026-09-15; on the Pi since the 2026-09-19 deploy, orchestrator 6eb4546; verified against Loki 2026-09-20)

## Symptom

Pi speaks "Sorry, I cannot understand speech right now" (`AppError::OllamaUnreachable`)
on some fallthrough turns. Reported 2026-09-15 as "the Mac Studio installed an update
and now radiobox complains of degraded understanding". `/health` shows Ollama reachable
and the ranker probe ok throughout; ASR spans ~0.7 s ok.

## Diagnosis

- Loki: every `ok:false` `orch.recv` span in 48 h is
  `route_path=aggregator_fallthrough outcome=ollama_unreachable dur_ms≈10.7–10.9 s`
  (07:20, 08:15, 17:03 on 2026-09-15).
- Mac Studio Ollama log for each: `cache hit … matched=7 … left=9755`, then
  `Prompt processing progress` at ~2048 tokens / 3 s, `/api/chat 500` at 10.0 s,
  `Request terminated: context canceled`. The aggregator prompt (LlmAggregate =
  every skill's prompt fragment + tool schemas) is ~9,750 tokens.
- Measured prefill on the M1 Max with gemma4:e4b-nvfp4: **766 tok/s** (Ollama 0.34.0);
  0.30.9 logs show the same rate. Cold prefill ≈ 13–14 s > 10 s
  `RADIOBOX_INTENT_LLM_DEADLINE_SECS` default.
- Turns only succeed when the runner's prefix cache still holds the previous
  aggregator prompt (~3 s). The 2-min `ollama::warmup` sends "ping" and warms no
  prefix; picker (~1.6k tokens) + ranker-probe prompts evict the entry.
- NOT caused by the updates: identical 10 s 500s in Ollama logs on 2026-09-04,
  09-05, 09-13, before the 09-14 reboot and the 09-15 Ollama.app auto-update
  (0.30.9 → 0.34.0, MLX 0.31.2 → 0.32.2). Note Ollama.app on the Studio
  auto-updates itself.
- The `VoiceConfig::for_intent` doc premise ("healthy calls ~0.9–1.5 s, 10 s only
  fires on runaways") was false for a cold aggregator turn.

## Fix (this change)

1. `ollama::warmup_prefix` + `LlmAggregate::warm_prefix()`: the recurring warm
   (and `POST /voice/warmup`) now sends the real aggregator system prompt + tools
   with `num_predict: 1`, so the prefix stays resident in Ollama's prefix cache.
2. `RADIOBOX_INTENT_LLM_DEADLINE_SECS` default 10 → 15 s as the backstop
   (satellite `/listen` read timeout is 30 s; 15 s + TTS headroom fits).

## Verification owed

- Deploy to Pi from a clean workspace, then watch Mac Studio `server.log` for
  aggregator turns showing `matched≈9745` and ≤3 s, and Loki for zero
  `ollama_unreachable` outcomes over a few days.
- Follow-up idea: shrink the aggregator prompt (9.7k tokens is the root cost).

## Comments

- 2026-09-20 (Claude): **verified.** The 2026-09-19 Pi deploy (weather fix) shipped
  orchestrator `6eb4546`, which includes `aba8926a` (this fix). Loki
  `{unit="radiobox-orchestrator.service"}` from 2026-09-19T15:00Z to 2026-09-20T07:00Z:
  0 matches for `OllamaUnreachable|ollama_unreachable|cannot understand speech`;
  3 `scope:"aggregator"` `voice.intent` spans at 923 / 1056 / 1449 ms (previously
  ~10 s → 500). The two `ok:false` spans are `outcome=no_speech` after
  `aggregator_fallthrough` — the model classifying a non-command, not a timeout.
  Not checked: the Mac Studio `server.log` `matched≈9745` line (ssh to the Studio
  timed out from the laptop). Small sample (3 aggregator turns); reopen if
  `ollama_unreachable` reappears. Residual idea stays open: shrink the 9.7k-token
  aggregator prompt.
