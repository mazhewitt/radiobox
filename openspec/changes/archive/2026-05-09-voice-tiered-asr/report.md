# voice-tiered-asr — Phase 0 report (parked)

Status: **parked with measurement data on file**. Phase 0 ran 2026-05-09 on
the dev laptop (M4 Pro). Phases 1–3 deferred. Conditions for re-opening
listed at the end.

## Headline

| Metric | Today (Gemma) | Tiered (Moonshine + rule) | Change |
|---|---|---|---|
| Closed-set median | 658 ms | **~100 ms** | **−560 ms, 6.5× faster** |
| Closed-set p95 | ~700 ms | ~160 ms | −540 ms |
| Closed-set wrong-tool rate | (Gemma baseline) | **0%** added | — |
| Long-tail (`search` / programme `play_audio`) p95 | 2085 ms | unchanged | falls through to Gemma |

**The architectural upside is concrete, not speculative.** Whether it's
worth building right now is judgement; see the recommendation section.

## Why this change is being parked, not implemented

The companion [`utility-domains-spike`](../2026-05-09-utility-domains-spike/)
already cleared the immediate trigger: adding `set_timer` and
`add_to_shopping_list` to today's prompt costs ~32–37 ms median (well under
the 100 ms "ship as tools" threshold). With that question answered the
felt-bad pressure to re-architect dropped, even though the architecture
itself does buy real latency on closed-set commands.

The other reason: the long-tail p95 (search, programme `play_audio`) — which
the prompt-growth measurement showed inflates to 2.8 s in Config C — is
**not** improved by the tiered architecture. Open-vocabulary arguments fall
through to Gemma in either design (Moonshine Base WER on open-vocab text is
not recoverable by regex; per [`pi-asr-spike` report](../2026-05-07-pi-asr-spike/report.md)
no per-token confidence score is exposed). So the rebuild only helps
closed-set verbs, which already feel fast enough.

If real-mic usage shows the closed-set median feels slow despite the VAD
endpoint and satellite-local ack, this report is the basis for re-opening
without re-running Phase 0.

## Phase 0 measurement

### Setup

- **Host:** Mazda's MacBook Pro 3 (M4 Pro, macOS).
- **Model:** `mlx-community/moonshine-medium-streaming-fp16` — same Medium
  Streaming architecture as in the original spike proposal, served via the
  `moonshine-voice` PyPI package's C bindings (Apple Silicon native, ONNX
  Runtime backend).
- **Corpus:** `sounds/manifest.toml` — 51 entries with ground-truth
  transcripts. 3 warm runs per fixture, median over warm runs reported.
- **Result file:** [`results/medium-laptop-20260509T162703Z.json`](results/medium-laptop-20260509T162703Z.json).
- **Reproducibility:**
  ```sh
  uv run --with moonshine-voice --python 3.12 -- \
      python3 scripts/spike-moonshine-medium.py --runs 3 --verbose
  ```

### Latency

153 warm-run measurements across 51 fixtures:

| Stat | Value |
|---|---|
| min | 55 ms |
| **p50** | **100 ms** |
| p95 | 160 ms |
| max | 191 ms |

Phase 0 gate (`p50 ≤ 200 ms`) — **PASS** with 100 ms of headroom.
Cold-load + warm-up: 21 s once, including model file downloads on first run
(weights cache to `~/.cache/moonshine/...`). Subsequent process starts:
~1–2 s.

### Accuracy — raw closed-set WER

14.17 % (17 edits / 120 reference tokens). Phase 0 gate (`WER ≤ 5%`) —
**FAIL** as a literal metric. Failure modes:

| Class | Examples | Recoverable by rule? |
|---|---|---|
| Digit ↔ word substitution | "5 Live" → "five live"; "Radio 4" → ground truth has digit, heard has word, or vice versa | **yes** — phonetic alternatives |
| Disfluency prefixes | "Yeah. Hey Jarvis Louder" | yes — extend prefix non-capturing group |
| Bare "Hey," (not "Hey Jarvis,") | "Hey, Radio 4." | yes — small grammar tweak |
| 1Xtra → "one extra" | `play-1xtra.wav`, `play-radio-1xtra.wav` | **yes** — already in `router_race` grammar |
| Negative case | "Play Station Xyzzy" → "Playstation" | n/a — `expect_unresolved=true` |

### Tiny-killer verdicts

The fixtures that silently emptied on Moonshine Tiny in
[`pi-asr-spike`](../2026-05-07-pi-asr-spike/report.md):

| Fixture | Transcript | Verdict |
|---|---|---|
| `resume.wav` | "Resume." | **PASS** |
| `quieter.wav` | "Quieter" | **PASS** |
| `play-1xtra.wav` | "Play one extra" | **PASS** (rule grammar matches `1xtra\|one extra`) |
| `play-radio-1xtra.wav` | "Play radio one extra" | **PASS** |

Tiny → Medium retired the silent-empty failure mode entirely.

### Practical: rule routing on actual transcripts

Raw WER is a poor proxy for whether the rule layer routes correctly. Feeding
each Moonshine transcript through the existing `router_race` grammar
(15/15 unit tests passing in
[`crates/radiobox-voice/spike/router_race`](../../../../crates/radiobox-voice/spike/router_race/)):

| Closed-set entries (37, excluding `expect_unresolved=true`) | Count | % |
|---|---|---|
| Rule routes to **correct** tool | **32** | **86.5%** |
| Rule miss → falls through to Gemma | 5 | 13.5% |
| Rule routes to **wrong** tool | **0** | **0%** |

Two of the five "misses" are negative cases where rule-miss is correct
behaviour (`whats-the-weather-tomorrow`, the existing
`set-a-timer-for-10-minutes` `expect_unresolved` entry). So real rule
coverage is **32 / 35 = 91.4%**, with the three remaining misses
(`Hey, Radio 4`, `Put the world service on`, `Yeah. Hey Jarvis Louder`)
being small grammar gaps fixable in <30 LoC.

This is the number the architectural decision rests on:
**~91% of real closed-set commands route in ~100 ms total** with no
wrong-tool false positives. The remaining ~9% fall through to Gemma at
today's latency — not a regression.

## Architectural-cost re-think

The original proposal scoped Phase 2.A.3 as "port Moonshine forward-pass to
`mlx-rs` (~1-day spike, fall back to Python sidecar if it stalls)". Phase 0's
implementation reality undermines that scoping:

- `moonshine-voice` is a finished, on-PyPI C-bindings package with built-in
  ONNX-Runtime acceleration. Apple Silicon native, 100 ms p50 in our run.
- The voice-tiered-asr Phase 2.B sidecar pattern (FastAPI + `POST /transcribe`)
  is essentially free with this package — a 50-line wrapper, no model porting.
- The whole "orchestrator goes Mac-native via launchd" justification was
  Phase 2.A's `mlx-rs` in-process requirement. With a sidecar, the
  orchestrator can stay on the Pi (or wherever) and call the Mac sidecar
  over loopback or LAN.

So the realistic rebuild scope, if re-opened, is:

1. **`asr-sidecar/`** — Python service wrapping `moonshine_voice.Transcriber`
   behind `POST /transcribe` (audio in, transcript out). Runs alongside
   Ollama on the Mac Studio.
2. **`crates/radiobox-voice/src/rule.rs`** — port the regex grammar from
   `router_race` (already battle-tested, just needs to live in the lib crate).
3. **`crates/radiobox-voice/src/lib.rs::intent()`** — branch:
   `Input::Audio` → ASR sidecar → rule → matched ? dispatch : existing Gemma path.
4. **No mlx-rs work, no `radiobox-asr` crate, no Mac-native launchd, no
   Pi inventory changes.**

That's a ~1–2 day implementation, not the ~3–5 day rebuild the original
proposal projected.

## When to re-open

Refined from the prior parking note. Re-open if any of these hold:

1. **Real-mic warm closed-set wake-to-music feels slow.** The 658 ms median
   we measured against fixtures may not be what users feel after VAD,
   ack-from-satellite, and TTS confirmation chain. If it does feel slow,
   tiered architecture buys 560 ms median on the hot path.
2. **Closed-set traffic dominates real use.** If logs show users mostly
   issue "Play Radio 4" / "Stop" / "Quieter", the median is what matters
   and the rebuild pays off. If long-tail (programme play, search) usage
   dominates, neither architecture wins and the rebuild isn't worth it.
3. **MCP / utility tool surface grows past ~3 new domains** and Gemma's
   long-tail p95 starts crossing a felt-bad threshold (~3 s) in real use.
   Won't be solved by the tiered design but signals broader latency stress
   that may justify a wider re-look.

## Files retained / removed at archive time

- **Kept:** `scripts/spike-moonshine-medium.py` — works against the current
  `moonshine-voice` PyPI package, reproducible at any time. Updated to
  reference this archive in its docstring.
- **Kept:** `scripts/README.md` § `spike-moonshine-medium.py` — points to
  the archived change.
- **Kept:** `results/medium-laptop-20260509T162703Z.json` — moved with this
  change to the archive directory (the data behind every number above).
- **Not built:** `radiobox-asr` crate, rule matcher in the lib, `intent()`
  branching, sidecar service, launchd unit, Mac-native deployment.
