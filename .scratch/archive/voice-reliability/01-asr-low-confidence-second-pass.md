# ASR: small.en garbles commands that large-v3 hears perfectly — upgrade or second-pass

Status: DONE — deployed and verified deployed 2026-08-02 (reconciliation pass). The Studio's ASR LaunchDaemon runs
`RADIOBOX_ASR_MODEL_PATH=/usr/local/var/radiobox/models/ggml-medium.en.bin`
(`RADIOBOX_ASR_MODEL_ID=whisper.cpp/ggml-medium.en`). Closeable.

Triage 2026-07-24: measured on the Studio 2026-07-25 (results below);
**decision: option 1, straight upgrade to ggml-medium.en.** Second-pass
architecture not needed at these latencies; distil-large-v3 is
disqualified (won't load in the deployed whisper-rs binary — hangs at
model load, port never binds — would need a whisper.cpp version bump).

## Measurement (2026-07-25, M1 Max Studio, prod binary + prod vocab prompt, 30-clip 2026-07-24 corpus via eval-asr)

| model | p50 | p95 | timeouts @1500ms |
|---|---|---|---|
| small.en (prod) | 311ms | 429ms | **3/30** (incl. F7's clip) |
| medium.en | 574ms | 666ms | 0/30 |
| distil-large-v3 | — | — | server never came up |

- small.en blowing the 1500ms ceiling on 10% of real household clips is
  itself a failure mode the upgrade removes.
- medium.en keeps the command words intact on every key failure clip
  ("increase volume", "resume playing", "play spotify") where small.en
  destroyed them; wake word still fuzzed on ~half ("your job is…") —
  that residue is exactly issue 03's fuzzy strip. Medium + 03 together
  cover the misroute cluster; neither alone does.
- Raw runs: scratch session files `bench-{small-en,medium-en}.txt`;
  bench leftovers on the Studio in `~/asr-bench/` (reusable for the
  final eval; delete when done).

## Implementation notes

- Config-only switch: `deploy/ansible/inventory/group_vars/mac_studios.yml`
  (model filename/id/url/sha256) + `make deploy-macstudio`; keep the
  small.en file on disk for one-revert rollback, as was done for base.en.
- Also update `make asr-server-dev` / laptop dev model so dev and prod
  don't drift.
- Before calling it done: run the full eval-asr gate (sounds/manifest +
  bump-asr-to-small-en manifest) per Acceptance below, not just the
  clip corpus.

## Problem

Prod ASR is `whisper.cpp/ggml-small.en` (via `crates/radiobox-asr-server`,
timeout 1500ms, observed ~280–580ms server time). On 2026-07-24 it produced:

- "Jarvis, resume" → `my job is resume.` (F2 — unknown_entity error)
- "Jarvis, resume playing" → `my job is resume playing.` (F3 — answered by
  now-playing skill)
- "Jarvis, increase volume" → `great jarvis, increased volume.` (F7 —
  misrouted to bbc skill)
- "forward … 25 minutes" → `forward wine, 25 minutes.` (fed F4's phantom
  timer)

Ground truth: whisper **large-v3** (mlx, run offline over the same wake-clip
audio) transcribed every one of these correctly. The information is in the
audio; small.en throws it away, and everything downstream (strip, picker,
Gemma) inherits the garbage. This is the single highest-yield fix from the
audit: directly kills 3/10 failures and starves the misroute cluster.

## Constraints / headroom

- Budget: 1500ms orchestrator timeout; small.en uses ~350ms of it on the
  Studio. Real headroom exists for a bigger model.
- `IMPL_NOTES.md` in the asr-server crate has the measurement history
  (base.en: 43ms M4 Pro / 159ms M1 Max; hardware factor ~4x, not 1.25x —
  re-measure, don't extrapolate).

## Options (decide at triage)

1. **Straight model upgrade** — small.en → medium.en / distil-large-v3 GGML
   on the Studio. Simplest; measure p50/p95 on prod hardware first.
2. **Low-confidence second pass** — keep small.en for the fast path; when
   avg token logprob / no-speech prob is poor, re-transcribe with a large
   model before routing. Keeps latency for the 90% case, spends budget only
   on the turns that need it.
3. Both: upgrade one notch + second-pass for the tail.

## Acceptance

- Replay the 2026-07-24 clip set (NAS corpus, `date=2026-07-24`) through the
  candidate: the four transcripts above must come out clean.
- p95 ASR span latency on the Pi stays under the 1500ms timeout with margin.
- Eval-corpus WER gate in the asr-server tests still passes.

## Comments

- 2026-07-25 (scratch-loop, sonnet implementer + critic pass): implemented as
  OpenSpec change `openspec/changes/bump-asr-to-medium-en/` — group_vars
  four-var swap to ggml-medium.en (sha256 verified against the benchmarked
  file), `make asr-server-dev` dev default moved in lockstep,
  `install_model.yml` download timeout 300→900 s for the 1.5 GiB file,
  spec delta re-baselines latency budget to p50<1100/p95<1400 (measured
  574/666). Eval gates vs the Studio bench server: archive manifest
  p50=537/p95=620, 0/37 timeouts; household corpus p50=572/p95=671, 0/30.
  `make test-local` green. Honest acceptance note (from critic review):
  medium.en recovers the command words on every replayable failure clip and
  removes F7's timeout, but the wake-prefix garble persists — misroute
  residue is carried by issue 03; F4's corpus clip holds only the wake
  phrase so that utterance can't be replayed. Cold-start bounds are carried
  forward from small.en unverified; first deploy is the first real test
  (rollback = one-commit group_vars revert). Deploy + `~/asr-bench/`
  cleanup deferred to the end-of-loop deploy step per the run plan.
