# utility-domains-spike — design

This is a measurement spike, not a delivery slice. The design here is "how do we get clean numbers" rather than "what do we build for production". No production code paths change.

## What we are measuring

Two latencies, against the same 50-utterance audio corpus plus ~12 new utility-domain fixtures:

```
                       audio path                   utility path
                     (today's prompt vs.          (Gemma vs. parallel
                      grown prompt)                STT-router)
                              │                          │
                              ▼                          ▼
                   regression budget?           is the race worth it?
                       ≤ 100 ms                    > 100 ms saved on
                       (ship as tools)            closed-set commands?
```

The audio-path measurement decides whether the parallel router is even needed. The utility-path measurement decides whether the parallel router actually pays off if it is.

## Prompt configurations

All three configurations use Template B from `pi-asr-spike` (user-said-line + audio in a single user message).

| Config | Tools declared | Few-shot block |
|---|---|---|
| **A — today** | `play_live_radio`, `playback_control`, `play_audio` | Existing audio few-shots only |
| **B — tools added** | A + `set_timer` + `add_to_shopping_list` | Existing audio few-shots only |
| **C — tools + examples** | A + `set_timer` + `add_to_shopping_list` | A's few-shots + 2 timer + 2 shopping examples |

Tool schemas come from a draft JSON-schema kept in the spike binary, not the orchestrator. Few-shot examples are written by hand and committed in the binary's source so the report can reference them verbatim.

The audio corpus must produce the same `tool_call` (correct tool + entity) across A/B/C — if accuracy degrades when tools are added, the regression isn't just latency and the report must call that out.

## Parallel race binary

```
                 captured WAV (existing fixture)
                            │
              ┌─────────────┴─────────────┐
              ▼                           ▼
   ┌──────────────────────┐     ┌──────────────────────┐
   │ Moonshine Base       │     │ Ollama gemma4:e4b    │
   │ (ONNX, host-local)   │     │ (Mac Studio,         │
   │                      │     │  Template B)         │
   │ + regex grammar      │     │                      │
   │ → tool_call or miss  │     │ → tool_call          │
   └──────────┬───────────┘     └──────────┬───────────┘
              │                            │
              └────────► tokio::select! ◄──┘
                            │
                            ▼
                  log winner + time + loser fate
```

**Grammar coverage** (regex over Moonshine transcript):
- Live stations: `radio (1|2|3|4|5)`, `radio (4 ?extra|5 ?live(?: sports extra)?|6 ?music)`, `1 ?xtra`, `asian network`
- Playback verbs: `stop`, `pause`, `resume`, `(louder|turn it up)`, `(quieter|softer|turn it down)`
- Timer: `(set|start) (?:a |the )?timer for (\d+|one|two|three|...|sixty) (second|minute|hour)s?`
- Shopping: `(add|put) (.+?)(?: to(?: the)?(?: shopping)? list)?$`
- Word-number conversion handled in code (1..60).

**Cancellation semantics**: when one branch wins, the loser's future is dropped. Ollama doesn't honour HTTP cancellation reliably mid-inference, so its request continues server-side and the response is discarded — measured as wasted Mac Studio cycles, not as latency. The report notes this cost.

**No production wiring**: the binary is `cargo run --example router_race -- <wav>`. It does not call `/listen` or `/dispatch`. `voice.intent` stays exactly as it is today.

## Moonshine on Mac Studio

Run the binary **on Mac Studio** (`MazdasMacStudio` per `reference_mac_studio` memory) over SSH from the laptop, not from the laptop pulling Mac Studio for inference. The deployed shape is "STT next to Ollama"; the spike measures that shape directly.

- Model file: `~/.cache/radiobox/moonshine-base/encoder.onnx` + `decoder.onnx` on Mac Studio. Gitignored. Downloaded manually once.
- Invocation: shell out to `python -m useful_moonshine_onnx.cli` from the Rust binary, reusing the `satellite/spike/run_moonshine.py` invocation pattern. Avoids introducing `onnxruntime-rs` as a Rust dep for throwaway code.
- Cold-load cost is measured separately (first invocation) from warm cost (subsequent invocations within the same process). The previous spike saw 24 s cold on UTM aarch64 — Mac Studio numbers are unknown.

## Decision matrix

| Audio-path regression (B vs A) | Moonshine warm on Mac Studio | Recommendation |
|---|---|---|
| ≤ 100 ms | (irrelevant) | **Add as tools** |
| 100–300 ms | < 400 ms warm | **Parallel router** |
| 100–300 ms | ≥ 400 ms warm | Judgment call — report makes it |
| ≥ 300 ms | < 400 ms warm | **Parallel router** |
| ≥ 300 ms | ≥ 400 ms warm | **Abandon** |

The 400 ms warm threshold for Moonshine comes from: Gemma audio-to-tool_call is 1.9–3.4 s warm (Template B, previous spike). To meaningfully beat that on closed set, Moonshine needs to land < 1 s end-to-end including regex; with a ~600 ms regex+grammar headroom that gives ~400 ms for inference. Mac Studio should comfortably beat UTM aarch64's 597 ms median, but this is the threshold the report measures against.

## Open questions for the spike to answer in passing

These are not exit-criterion questions but things the report should note for the follow-up change:

- Does Moonshine Base on Mac Studio reliably transcribe "two and a half minutes" or does the spike need to constrain timer durations to integer minutes/hours/seconds?
- Does the regex grammar's shopping-list capture group misfire on conjunctions? ("add spaghetti and tomatoes" — one item or two?)
- Are there courtesy prefixes the previous spike didn't see ("could you", "please", "would you mind") that show up in the new corpus and break first-word routing?
- What's the cold-load gap on Mac Studio specifically, and what's the cheapest keep-warm signal (an idle ping every N minutes? warm on orchestrator startup? wait for first-command and accept the cost)?

## Cleanup posture

Same as `pi-asr-spike`:
- Spike code lives under `crates/radiobox-voice/examples/` and `crates/radiobox-voice/spike/router_race/`. Removed at archive time if the recommendation is "abandon"; harvested into a slice if not.
- New corpus fixtures in `sounds/` are kept regardless — they're useful test material.
- No container images rebuilt from spike code.
- `voice.intent` production path untouched throughout.
