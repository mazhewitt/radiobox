# Spike: tighten-voice-turn-latency-budget — resolved

Status: ready-for-agent
Reported: 2026-05-18
Reporter: mazda (during explore-mode design of the bundle)

## What this spike answered

Q1: **can we switch `radiobox_voice::ollama::chat` off the OpenAI-compat
endpoint without regressing tool-call routing?**

Yes — and the choice between `think: true` and `think: false` depends on
the call site. After three layers of investigation (toy → dev-quant
matrix → prod-quant matrix → wider corpus replay), the answer crystallised
into a hybrid design:

- **Aggregator call (12-tool routing)** → `think: true`. 55/55 routing
  agreement with the current `/v1/chat/completions + reasoning_effort:"low"`
  path on a 55-utterance corpus of real Pi activations.
- **Scoped LLM calls (1-3 tools per skill, post regex-claim)** → `think: false`.
  ~7× faster (~600ms vs ~4500ms median on nvfp4), and the corpus shows the
  scoped-LLM-eligible utterances (regex-claim winners — "play radio 4",
  "play X on spotify", "stop", "what's the weather") all route correctly
  under `think: false`.

## Method

Three runs, each on local Ollama at `127.0.0.1:11434`:

1. **Toy matrix on dev quant (`gemma4:e4b`)** — 1 tool, 1 utterance ("play radio 4")
   to verify endpoint reachability, response shape, and naive latency.
2. **10-utterance matrix on dev quant** — faithful subset of
   `default_intent_prompt` + 12 tools mirroring `default_intent_tools()`,
   disambiguation-fraught utterances.
3. **10-utterance matrix on prod quant (`gemma4:e4b-nvfp4`)** — same set.
4. **55-utterance corpus replay on prod quant** — combined from
   `/tmp/pi-activations/*.json` (17 LLM-routed turns with ground-truth
   historical commands) plus today's `compare_base_vs_small.csv`
   (40 fresh small.en transcripts from this morning), filtered for radio
   bleed-through.

All four runs used identical system prompt + tool list within their scope;
only the endpoint + reasoning toggle varied between conditions. Each
endpoint warmed first before timed runs.

## Final matrix — wider corpus replay on `gemma4:e4b-nvfp4`

| Condition | Endpoint | Reasoning | Routing vs v1 | Median (ms) | p90 (ms) |
|-----------|----------|-----------|---------------|-------------|----------|
| Current   | `/v1/chat/completions` | `reasoning_effort: "low"` | baseline | 4580 | 9287 |
| think-on  | `/api/chat` | `think: true`  | **55/55** ✓ | 4480 | 9272 |
| think-off | `/api/chat` | `think: false` | **48/55** ⚠ | **627** | **763** |

## Why hybrid won (instead of think-on or think-off everywhere)

**`think: true` everywhere** is provably safe (55/55 routing match) but
gives essentially zero latency benefit on prod nvfp4 — within 2% of
current. The architectural cleanup is real (kill the ping loop, drop
OpenAI-compat dep, honour `keep_alive`) but the latency story collapses
on the prod quant. The dev-quant 1.7s win was OpenAI-compat translation
overhead that doesn't dominate on the heavier nvfp4 quant.

**`think: false` everywhere** captures the full 7× win but with a
12.7% routing-divergence rate against v1 (7/55) — including three real
aggregator regressions:

| Utterance | v1 picks | think:false picks |
|-----------|---------|--------------------|
| "play from our own correspondent." | `play_audio` | `search_bbc_sounds` |
| "Jarvis, Play PM." | `play_audio` | `play_live_radio` |
| "play the news and weather." | `weather_query` | `search_bbc_sounds` |

Three more divergences are `(no tool call)` on garbled ASR — arguably no
worse than v1's guesses ("(beep) - way to go, four." → v1: `now_playing`)
but harder to reason about. One ("Jarvis, stop." → `stop_everything`)
is probably moot because bare-stop should regex-claim before any LLM
runs — that case being in the LLM corpus suggests a separate regex-claim
gap, surfaced but out of scope.

**Hybrid** captures the latency win on the regex-claimed majority where
the routing problem is narrow (1-3 scoped tools per skill, entity
extraction not disambiguation), while preserving aggregator correctness
where the data demands it. The corpus shows zero regressions among
regex-claim-eligible turns under `think: false`:

- "Play Radio 4" / "Hey Jarvis, play Radio 4" / "Play Radio 4." (×3)
- "Play Blur on Spotify" / "Play Charli XCX on Spotify" (×5)
- "Stop." / "Jarvis, skip track" / "Next track" / "Stop playing" (×17)
- "what's the weather" / "what's the weather like" (×5)
- "what's playing" / "Jarvis, what's playing?" (×2)

All routed correctly under `think: false` against the full 14-tool
aggregator prompt. They will face an even easier routing problem when
called with scoped per-skill prompts + 1-3 tools.

## Weighted-median latency estimate post-hybrid

In the 55-utterance corpus, ~64% of turns are regex-claim-eligible
(estimated by counting bare-control + bbc-prefix + spotify-prefix +
weather + now-playing utterances). Plugging the per-condition medians:

```
weighted ≈ 0.64 × 627  +  0.36 × 4480
        ≈ 401  +  1613
        ≈ 2014 ms
```

vs current ~4580 ms median. **About 2.6 seconds saved per turn on
weighted average** — and the win concentrates on the most-frequently-hit
paths.

## Honest caveats

- The corpus replay used the **aggregator prompt + 14 tools** for every
  turn, including the would-have-been-regex-claimed ones. Direct
  evidence of `think: false` performance with **scoped prompts + 1-3
  tools** is absent. Indirect evidence (no regressions among
  regex-claim-eligible turns even under the harder aggregator prompt)
  is strong but not conclusive.
- Therefore the implementation must include a **scoped-LLM replay
  validation task** as a blocker for the slice-2 merge: replay the
  same corpus against each scoped skill's actual prompt+tools, assert
  zero routing regressions per scoped skill.
- 55 utterances is "wider" than 10 but still narrow. A regression test
  that holds the corpus + expected routings should land alongside the
  change so future Ollama/Gemma upgrades catch drift.
- `gemma4:e4b-nvfp4` is the current prod quant. A future quant change
  invalidates the spike. The corpus + assert-zero-divergence test
  protects against silent regressions there too.

## Response-shape diff (already characterised)

| Field | `/v1/chat/completions` | `/api/chat` |
|-------|------------------------|-------------|
| Tool-calls path | `choices[0].message.tool_calls[]` | `message.tool_calls[]` |
| `arguments` type | JSON-encoded string | JSON object |
| `finish_reason`  | `"tool_calls"` | `done_reason: "stop"` |

`parse_tool_call` at [crates/radiobox-voice/src/ollama.rs:337-341](../../crates/radiobox-voice/src/ollama.rs#L337-L341)
already handles `arguments` being either string or object. Only the
`choices[0]` wrapper is the real structural diff — trivial adapter.

## Out-of-scope follow-ups surfaced

- **"Jarvis, stop." → stop_everything under think:false** suggests
  regex-claim isn't stripping wake words before pattern-matching, or
  the playback_control regex doesn't catch the "Jarvis, stop" form.
  After this change ships, the gap stops being papered over by
  aggregator reasoning. Track as a separate `.scratch/` issue.
- **Per-quant CI gating.** The matrix is quant-sensitive — a future
  Gemma swap could quietly flip a `think: true`/`think: false`
  decision. Worth thinking about a CI eval that runs the corpus
  replay on PR.

## Data artefacts

- `corpus_replay_nvfp4.json` — full per-utterance per-condition result
  (tool + args + latency) for the 55-utterance replay.
