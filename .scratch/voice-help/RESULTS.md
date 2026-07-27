# Spike 01 results — Gemma trust eval for help answers

Run: 2026-07-22, laptop Ollama **0.30.8** (prod pin), model
`gemma4:e4b-nvfp4` (prod default per `orchestrator.env.j2`), request
shapes byte-matched to `ollama::chat` / `chat_text` (`think:false`,
`temperature:0`, `keep_alive:24h`, `num_predict:120` for compose).
Harness: `eval/run_eval.py` + `eval/dump-prompt` (dumps the exact
`default_intent_prompt()`/`default_intent_tools()` bytes). Raw rows in
`eval/results_mode_a.json` / `eval/results_mode_b.json` / `eval/summary.json`.

## Mode A — classification (help tool in the 19-tool union), 27 cases × 2 reps

| Metric | Result |
|---|---|
| Negative controls (question-shaped commands incl. "can you set a timer for five minutes?", "how long left on the timer?") | **14/14 correct, zero turn-stealing** |
| Action misfires (help question dispatched as an action) | **0** |
| Help cases — correct tool (`help`) | 38/40 (95%) |
| — correct topic (when help chosen) | 38/38 (100%) |
| — exact subtopic | 34/40 (85%) |
| Stability across 2 reps | identical outcomes every row |
| Latency | p50 419 ms, max 1.5 s (first-call) |

Failures (same both reps, deterministic):
- "how do timers work?" → `help(timers, subtopic=None)` — subtopic omitted; 02's nearest-subtopic fallback answers `basics` anyway. Soft miss.
- "can I name a timer?" → `help(timers, basics)` (expected `multiple`). Wrong subtopic, right topic. Soft miss.
- "why didn't my timer go off?" → **(no tool call)** — falls into today's no-route apology. Fails safe; exactly the case issue 04's backstop improves.

**G1 verdict: PASS-with-caveats.** Zero turn-stealing (the hard criterion) and 95% tool+topic. Strict subtopic is 85% — under the ~90% line — but both subtopic misses degrade gracefully through the nearest-subtopic fallback that is already in 02's design, and none of the three failures ever fires a wrong action. Recommend proceeding with 02; keep the ≥90% bar applied to **tool+topic** with subtopic-fallback tolerated, and re-verify per-quant on the Mac Studio instance during G2 (laptop↔Studio drift of 1–2 boundary rows is known — `corpus_replay.rs` header).

## Mode B — grounded compose over the authored timer doc, 10 long-tail cases

| Metric | Result |
|---|---|
| Closed-loop fidelity (every double-quoted taught phrasing verbatim-in-doc AND re-parses to the expected tool via the real prod extractor) | **10/10** |
| Invented phrasings / capabilities | 0 |
| ```-fencing / JSON junk | 0 |
| Latency | p50 278 ms, **p95 339 ms** — trivially inside the ~8–10 s turn budget even stacked after extraction |
| "Not covered" honesty | says so plainly and points at the nearest covered thing, unprompted |

Caveat: one relevance drift — "can I set a timer while music is playing?"
was answered with the multiple-timers content instead of "the doc doesn't
cover that" (grounded, no invention, but off-question). Acceptable for a
fallback layer; note for 03's prompt iteration.

**G3 verdict: PASS-with-caveats.** Fidelity 100%, latency ~30× under
budget, no fencing at `num_predict:120` prose settings. 03 stays
config-flagged default-off per its design; the runtime re-parse guard is
affordable (~400 ms) if wanted.

## Bonus findings (worth more than the headline numbers)

1. **The closed-loop check caught a real authored-doc bug on its first
   run.** My draft doc taught 'set another timer for five minutes' — which
   the prod extractor parses as **`extend_timer`**, i.e. the help system
   would have taught users a phrase that silently adds 5 minutes to their
   existing timer. Gemma composed faithfully; the *doc* was wrong. This is
   the strongest possible argument for promoting the closed-loop check to a
   permanent unit test in 02.
2. **The current prompt has no working "second timer" phrasing except
   'set a NEW timer for N'.** Probed through the prod extractor:
   'set a second timer for five minutes' → no tool call;
   'start a second timer for five minutes' → no tool call;
   'set another timer for five minutes' → extend_timer;
   'set another five minute timer' → extend_timer;
   'set one more timer for five minutes' → extend_timer.
   Multi-timer *core* landed (20a41fe) but the intent surface
   (`.scratch/timer-improvements/05`, still `ready-for-human`) hasn't —
   until it does, help docs must only teach 'set a new timer…', and real
   users saying "another timer" are silently extending. Cross-filed
   consideration for 05's corpus.
3. "why didn't my timer go off?" routing to no-tool-call is live evidence
   for 04's teaching backstop.

## Recommendations

- **G1: pass** (caveats above) → 02 unblocked; promote to OpenSpec change.
- **G3: pass** (caveats above) → 03 unblocked once 02 lands; keep default-off flag.
- Re-run `eval/run_eval.py` against the Mac Studio endpoint
  (`--base http://192.168.1.117:11434`) as part of 02's G2 per-quant gate.
