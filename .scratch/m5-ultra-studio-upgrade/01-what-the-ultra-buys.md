# M5 Ultra Mac Studio (96 GB): what it buys for "the family can't make it understand them"

Status: ready-for-human — planning note (triaged 2026-09-20: the three "Not fixed by hardware" items hoisted into `satellite-post-wake-endpointing/`, `courtesy-phrase-turns/`, `turn-audit-orchestrator-join-gap/`); revisit when the Ultra arrives
~October 2026. Items 1 and 2 below can be prepared on the current M1 Max
Studio so they switch on the day the new machine lands.

## The problem, measured

Family report: the box still often fails to understand them. The nightly
turn audit (`openspec/specs/turn-audit`, reports on the NAS under
`turn-audit-reports/date=*/`) covers 50 dates / 1,157 turns since
2026-07-24. Last month (2026-08-10 → 2026-09-12, 698 turns):

| bucket | turns |
|---|---|
| success | 354 |
| non_command (false wake, "thank you") | 166 |
| failure:skill-error (almost all `outcome=no_speech` after a false wake) | 85 |
| failure:asr-divergence | 51 |
| failure:vad-bail (command clipped) | 33 |
| failure:misroute | 9 |

Two clusters dominate:

1. **False wakes on TV/radio speech.** Most of `non_command` and
   `skill-error` is the box waking on media, then either doing nothing or
   acting on media speech. Matches [[wake-corpus-labelled-state]]: the real
   false-wake rate on the labelled corpus is ~44%.
2. **Real family commands mangled by the production ASR** (whisper.cpp
   `ggml-medium.en` on the M1 Max). Ground truth in the audit is whisper
   `large-v3` (mlx), which got every one of these right:

   | ground truth (large-v3) | prod transcript (medium.en) |
   |---|---|
   | Hey Jarvis, volume up. | my job is fully up. |
   | Hey Jarvis, add honey. | your job is at honey. |
   | 8 o'clock. | stop. |
   | Hey Jarvis, put oatmeal from the shopping list. | jarvis |
   | Hey Jarvis, put... | good job |

   The last two are capture-window truncation (VAD closed at the pause
   after the wake phrase), not an ASR-model problem — see "not fixed by
   hardware" below.

## What the Ultra buys, ranked by payoff

### 1. Whisper large-v3 (turbo) as the production ASR

`medium.en` was chosen because the M1 Max needs ~600 ms warm p50 for it
(`asr-server` spec: p50 574 / p95 666 ms, 3000 ms deadline + one retry).
The Ultra should run `large-v3-turbo` inside that budget, so the deadline
pressure and the undiagnosed medium.en compute regression
(`.scratch/whisper-medium-en-compute-regression/`) stop mattering.

- Gate the swap with the existing `eval-asr` harness + 30-clip household
  corpus; capture a fresh corpus from the audit's asr-divergence rows.
- Expect transcript-shape coupling ([[asr-model-bump-llm-decider-coupling]]):
  rerun the picker corpus and follow-up-clarify legs before deploy, and
  prefer deterministic regex pre-claims over prompt hardening.
- Can be prepared now on the M1 Max (correctness), deployed when latency
  is affordable.

### 2. Server-side wake verification on the preroll clip

Pi detector fires → 2 s preroll clip already goes to the Studio → run a
second-stage check ("did a human say the wake phrase?") before the turn
proceeds. Attacks the largest bucket directly. The 486-clip labelled corpus
on the NAS (`wake-clips/labels.csv`) is the training/eval set; with 96 GB
the verifier can be a small trained classifier or an audio-capable LLM,
either way well under 100 ms on the Ultra.

- Still blocked on the preroll fix reaching the Pi
  (`RADIOBOX_WAKE_CLIP_PREROLL_MS=2000`, [[wake-clip-preroll-too-short]])
  and ~2 weeks of re-accumulated clips — deploy that first.
- Never name the wake phrase in an LLM judge prompt (priming;
  [[wake-corpus-labelled-state]]).

### 3. A bigger intent model, kept resident

Every LLM landmine in memory comes from `gemma4:e4b-nvfp4` (4B-effective,
4-bit): the famous-programme hallucination
([[gemma-nvfp4-think-false-hallucination]]), JSON fencing
([[gemma-nvfp4-json-fencing]]), the on-demand ranker timing out while it
thinks ([[on-demand-llm-ranker-dead-timeout]]), temp-0 flips
([[ollama-kv-cache-session-nondeterminism]]). With 96 GB the largest Gemma 4
at 8-bit fits alongside ASR + TTS with room to spare:

- ranker can afford real thinking inside its 8 s budget;
- nothing gets evicted, which also removes the Ollama rewarm stalls that
  caused ASR deadline misses (`.scratch/asr-deadline-miss-during-ollama-rewarm/`);
- rerun `corpus-replay-per-quant-ci-gating` legs for the new quant before
  switching prod.

### 4. Better TTS

Piper → a neural voice on MLX (e.g. Kokoro). Experience quality, not
understanding; lowest priority here.

## Not fixed by hardware

- **VAD-bail / truncation.** "put oatmeal on the shopping list" arriving as
  "jarvis" is the satellite's capture window closing at the pause after the
  wake phrase. Needs endpointing work on the Pi (longer post-wake grace,
  or semantic endpointing once streaming ASR exists). Worth doing
  regardless of the new machine.
- Courtesy-phrase turns ("thank you") — cheap to special-case in the
  orchestrator, unrelated to compute.
- "no orchestrator activity recorded for this turn_id" rows (165 all-time)
  — audit join gap or dropped turns; needs its own look.

## Practical notes for the new machine

- Fresh install: drop the Ollama 0.30.8 pin (needed 0.31 for larger models
  per [[laguna-21-vs-qwen-implementer]]); 0.31.1 still needs the
  `keep_alive:0` flush workaround for temp-0 determinism.
- `make deploy-macstudio` targets the Studio by hostname/IP in
  `deploy/ansible/inventory/group_vars/mac_studios.yml` and
  `group_vars/pi.yml` (`radiobox_asr_url`, `ollama_base_url` →
  192.168.1.117) — re-point when the Ultra takes over.
- Turn audit LaunchDaemon (`macstudio_turn_audit` role) moves with it;
  remember the launchd PATH landmine ([[launchd-login-shell-no-homebrew-path]]).

## Comments

- 2026-09-20 (Maz, via Claude): triaged. The three hardware-independent items now
  have their own directories: `.scratch/satellite-post-wake-endpointing/01`
  (ready-for-human, design call + sweep), `.scratch/archive/courtesy-phrase-turns/01`
  (ready-for-agent, deterministic pre-claim), `.scratch/turn-audit-orchestrator-join-gap/01`
  (needs-info, query written). This note stays as the plan for the machine
  itself; items 1–2 (large-v3 benchmark, verifier training — see
  `wake-false-activation-reduction/03`) can be prepared on the M1 Max now.

- 2026-09-21 (Maz, via scratch-loop): **`timer-improvements/02` (TTS engine swap) is now gated on this.** Plan is a streaming TTS model served from the Studio; its traps (canned re-bake in the same change, streaming supersede gate, cancel-ack suppression, network-hop timeout/warm strategy) are recorded in that file.


- 2026-09-27 (Maz, via Claude): ANE angle for items 1 and 4 written up in
  `02-ane-for-whisper-and-tts.md` — whisper.cpp CoreML encoder is a flag we
  never enabled (Cargo.toml has `metal` only despite DESIGN.md saying
  Metal + CoreML); the win is GPU isolation from gemma, not speed; the
  Ultra's "32 ANE cores" are two independent 16-core engines, so no
  single-call speed-up. Ordered measurement plan in that file.

- 2026-09-30: `kev-decision-model/01` (Kev pointer-head ranker, spiked on the laptop) is blocked on this machine — its latency is to be measured on the Ultra, not the M1 Max, before the ranker-only integration is decided.
