# Kev decision model for the classification-shaped LLM calls

Status: ready-for-human (integration decided 2026-11-24, Maz — see "## Refined 2026-11-24"; the work is now the OpenSpec change `openspec/changes/kev-ranker/`, proposal drafted for Maz's review) — was: ready-for-human (2026-11-11 Studio measurement DONE — **verdict: GO, Kev-4B, ranker only**; every bar passed by a wide margin, see "## Results (2026-11-11, Studio M5 Ultra)". Next: Maz asks for the integration refinement (the outline under "After a Go")) — was: ready-for-agent (refined 2026-11-11, Maz — **measure on the prod Studio, go/no-go bar fixed; unit 1 is evidence only**, see "## Refined 2026-11-11" at the bottom) — was: ready-for-human — blocked on the M5 Ultra Mac Studio (`m5-ultra-studio-upgrade/01`, ~October 2026): re-run `spike/run_spike.py` against a Kev server on the Ultra to get prod-hardware latency, then decide the ranker-only integration (recommendation below). Decided with Maz 2026-09-30.
Reported: 2026-09-30
Reporter: mazda (spotted https://github.com/jaredpalmer/kev; write-up + spike by Claude)

## What

[Kev](https://github.com/jaredpalmer/kev) is a family of small "decision
models": a rank-16 LoRA adapter plus a pointer head on a Qwen3.5/3.8 base.
You POST a text (`state`) and a set of questions — yes/no (`noul`),
multiple-choice (`choice`) or rating (`score`) — and get calibrated
probabilities back from one forward pass. Nothing is generated: no thinking,
no JSON to parse, no sampling temperature. Apache-2.0, runs on Apple Silicon
through MLX, serves plain HTTP (`POST /v1/systemone`).

The question for Radiobox: should the calls where we ask Gemma to *pick one
of N* move to a model built to do only that?

## Why it is worth a look

Every one of these has bitten us on a classification-shaped Gemma call:

- temp-0 decisions that flip with Ollama session state
  (memory `ollama-kv-cache-session-nondeterminism`; the clarify e2e flushes
  the model with `keep_alive:0` before each leg to stay green);
- decisions that flip with transcript casing/punctuation after an ASR model
  bump (memory `asr-model-bump-llm-decider-coupling`);
- nvfp4 ignoring `response_format` and fencing its JSON
  (memory `gemma-nvfp4-json-fencing`);
- the ranker timing out on unbounded thinking, prod then blind-playing
  index 0 (memory `on-demand-llm-ranker-dead-timeout`);
- no usable confidence: the ranker answers index-or-null, so the
  confirm-or-play verdict has nothing to threshold on.

A pointer head over a fixed option list removes the parse, think and sampling
failure classes by construction. Whether it also *decides better* on our
inputs is what the spike measures.

## Where it would fit

| Site | Today | As a Kev question |
|---|---|---|
| Follow-up decider — `crates/radiobox-orchestrator/src/follow_up.rs` (`GemmaDecider`) | `pick_skill` (temp 0, `num_predict: 16`), leading-token parse | `choice`: each candidate id / `command` / `unrelated` |
| On-demand ranker — `crates/radiobox-voice/src/ranker.rs` | `/api/chat` `think:false`, JSON `{index, reason}`, 8 s timeout, one retry | `choice` over the titles plus a `none` option |
| Skill picker, LLM leg — `crates/radiobox-orchestrator/src/skills/picker.rs` | prod is `hybrid`: TF-IDF+LR first, Gemma `pick_skill` below confidence 0.7 | `choice` over the 7 picker classes with their descriptions |

## Where it does not fit

Extraction, tool calls and prose stay on Gemma: the scoped intent calls, the
aggregator, weather phrasing. So Kev is a *second* resident model and a new
Python (uv + MLX) service next to Ollama on the Mac Studio, not a
replacement.

## Known caveats going in (from Kev's README, not yet measured here)

- Mac latency is hundreds of ms, not tens: Kev-4B 721 ms for five questions
  on a new ~270-token text on an M5 (136 ms when the text repeats), Kev-0.8B
  149 ms / 28 ms. Prod inference is an M1 Max until the M5 Ultra lands
  (`m5-ultra-studio-upgrade/01`).
- Zero-shot accuracy on unseen sources: Kev-4B ≈ 0.82, Kev-0.8B ≈ 0.65. The
  README's own advice is that a short fine-tune on your labels beats prompt
  changes (~$1 on a rented H100).
- Option order can change the answer.
- The repo is 13 days old (created 2026-09-17), single author, pushed daily.

## Spike

Goal: decide whether this deserves a fine-tune + integration design, or
gets parked. Laptop only (M5 Max, MLX); nothing deployed, no product code
changed. Harness and case files live in `spike/` beside this file; the Kev
checkout is disposable (pinned to `0fe8fc97`).

Arms — each run through Kev and through a replica of the production Gemma
request (`gemma4:e4b-nvfp4`, local Ollama):

1. **Follow-up decider.** Open (`RepeatThat`) and closed (`PickFrom`)
   prompts. Each reply is also replayed in transcript-shape variants
   (lowercase, no trailing punctuation, stray comma) to measure flips.
2. **Ranker.** The Pi asked-vs-served table
   (`search-improvements/README.md`) and the `eval_corpus.rs` prod cases,
   including the must-refuse ones. Candidate order permuted.
3. **Picker (LLM leg).** `sounds/picker_aug.csv` and the activations corpus
   transcripts, labelled by the `train_picker` tool→class mapping.

Measures: agreement with the label, flip rate across shape variants,
order sensitivity, warm per-call latency, and for Kev whether confidence
separates right from wrong answers.

Criteria, fixed before the first run:

- **Go to a fine-tune step** if Kev zero-shot is at least as accurate as
  Gemma on two of three arms, flips no more often than Gemma, and its warm
  call is no slower than the Gemma call it would replace.
- **Park** if it is clearly less accurate on the decider and ranker arms, or
  slower with no stability gain.
- Anything in between: report and let Maz decide.

Honest limits: the decider and ranker case sets are small (tens of cases)
and the decider cases are authored for the spike from the documented
contract, not harvested from prod. The numbers can show a large gap or a
failure class; they cannot show a two-point accuracy difference. The picker
arm is the only one with >100 labelled rows, and those labels are partly
"what the system did at the time".

## Results (2026-09-30, laptop M5 Max 128 GB)

Setup: Kev-4B (`jaredpalmer/kev-4b`, MLX bf16, fitted temperature 2.41)
served by `kev.serve` at commit `0fe8fc97`; Gemma = `gemma4:e4b-nvfp4` on
laptop Ollama 0.34.4 through the harness's replica of each prod request.
Raw rows: `spike/results/kev-4b/*.jsonl`; run with
`python3 spike/run_spike.py --arm all --out results/kev-4b`. Both models were
warm; wall times are loopback round trips as seen by the caller.

### Ranker — clear Kev win

22 queries (6 with the real Pi candidate lists, 5 real queries with authored
lists, 11 authored), 4 candidate orders each = 88 calls per model.

| | Kev-4B `choice`+`none` | Kev-4B one `noul` per title | Gemma replica |
|---|---|---|---|
| right, original order | 20/22 (91%) | 19/22 (86%) | 16/22 (73%) |
| right, all orders | 84/88 (95%) | 76/88 (86%) | 62/88 (70%) |
| must-refuse cases refused | 18/20 (90%) | 12/20 (60%) | **2/20 (10%)** |
| a wrong programme would play | 2/88 (2%) | 12/88 (14%) | **26/88 (30%)** |
| cases whose pick changes with order | 3/22 | 0/22 | 4/22 |
| wall p50 / p90 | 115 / 194 ms | 119 / 136 ms | 715 / 830 ms |

Gemma's failure is the one the prod table already shows: it will not say
null. "miles david" → Front Row, "nioni." → Nihal Arthanayake, "taylor
swift" → Swift Justice, "something nice" → Nice Work. Kev refuses all of
those. Kev's two misses: "more or less" → none in one order (0.26 for the
title vs 0.34 for none; right in the other three orders) and "definitely not
a show" → Not the Nine O'Clock News in two orders. The per-title `noul`
shape is order-proof but refuses too little; the `choice`+`none` shape is
the one to take forward.

### Follow-up decider — a wash zero-shot, and Kev knows when it is unsure

34 replies (13 open-prompt, 21 closed-prompt), each in up to 5 transcript
shapes (casing, trailing punctuation, stray comma) = 169 calls per model per
pass, 2 passes.

| | Kev-4B | Gemma replica |
|---|---|---|
| right, canonical shape | 30/34 (88%) | 28/34 (82%) |
| right, all shapes | 282/338 (83%) | 282/338 (83%) |
| cases whose decision changes across shapes | **8/34** | 1/34 |
| calls differing between the two passes | 0/169 | 0/169 |
| unparseable | 0 | 0 |
| wall p50 / p90 | 157 / 194 ms | 111 / 168 ms |
| p(top) when right / when wrong (median) | 0.80 / 0.50 | — |

Every miss for both models is a `command` reply classed `unrelated` (Gemma
also once classed "Add milk to the shopping list" as an answer). Neither
model ever mis-answered an `answer:<id>` or `unrelated` case in any shape.

Kev's shape flips are all on the command/unrelated boundary with p(top) in
0.49–0.75 — the model is telling you it does not know what Radiobox means
by "command" (that a bare programme name on the open prompt is one is a
house convention, which is exactly what a fine-tune would teach). Gemma
was stable across shapes in this session; the prod flips on record were
session-state driven and did not reproduce here for either model.

### Picker (LLM leg) — tie on accuracy, Kev slower, Kev's confidence is usable

159 utterances (123 `picker_aug.csv`, 36 activations with a transcript and
a command), 8 options with the prod descriptions.

| | Kev-4B | Gemma replica |
|---|---|---|
| right | 141/159 (89%) | 142/159 (89%) |
| right, `picker_aug` / activations | 89% / 89% | 88% / 94% |
| wall p50 / p90 | 310 / 343 ms | 125 / 164 ms |
| at Kev p(top) ≥ 0.7 (the prod hybrid threshold) | 112/159 covered, 106/112 (95%) right | — |

Most misses are shared and are label-convention rows: the `help` rows
("How do I set a timer?") are labelled `llm_fallthrough` because help routes
through the aggregator, and both models send them to `timer`. Kev is
slower here because the state plus eight long option descriptions is a
bigger prefill than the picker's one-token Gemma answer. Prod runs the
TF-IDF classifier first, so this leg only matters below confidence 0.7.

### Against the criteria set above

- Accuracy at least Gemma's on two of three arms: **yes** (ranker clearly;
  decider and picker level).
- Flips no more often than Gemma: **no** on the decider (8 vs 1 cases),
  though all inside Kev's own low-confidence band.
- Warm call no slower than the Gemma call replaced: ranker **6× faster**,
  decider and picker slower by 50–190 ms.

So: in between, per the plan. Recommendation below.

### Recommendation

1. **Take the ranker forward now, as it is.** It is the site with the worst
   prod history (dead ranker → index 0, wrong serves), the win is not
   marginal (30% → 2% wrong programme played on these cases), and it sits
   behind one seam (`RankDecision::LlmNeeded` → `rank_candidates`). Kev
   returns a probability, so the confirm-or-play verdict gets a real
   threshold instead of index-or-null. Needs: a Kev service on the Studio
   (uv + MLX, `--host 0.0.0.0`, own launchd/quadlet unit), a small Rust
   client for `POST /v1/systemone`, a `/health` probe like the ranker's,
   and the cases above turned into a replayable fixture.
2. **Do not move the decider zero-shot.** Same accuracy, more shape
   flips. If it moves at all it is after a fine-tune on our own replies
   (the harness already emits the right JSONL shape; Kev's `kev-finetune`
   recipe is ~$1 on a rented H100), and the 0.5–0.7 band should map to
   "unsure → fall through", which the 2026-09-22 unrelated-falls-through
   change already made cheap.
3. **Leave the picker alone.** Tie, slower, and the classifier already
   provides the confidence gate.

Open before any integration: latency and memory on the prod Studio next to
the resident Gemma. Decision 2026-09-30: do not measure on the M1 Max; wait
for the M5 Ultra and measure there (`spike/run_spike.py --kev http://<studio>:8009`).

### What is in a Kev call (asked 2026-09-30)

Not model loading. Weights load once at startup (the first request took
3.1 s; the process then sits at ~9.8 GB RSS) and `load_model` is only in
the constructor. Wall ≈ server-side model time + ~6 ms of HTTP. The time is
one prefill pass over state + question, and it scales with the tokens in
the *question*, which the prefix cache does not cover:

| Picker question shape | input tokens | model ms (new state / repeated state) |
|---|---|---|
| 8 ids + prod descriptions | 239 | 136 / 137 |
| 8 ids + one-line descriptions | 107 | 67 / 82 |
| 8 bare ids | 60 | 66 / 64 |

Same picks on the 4 utterances tried (not the corpus). Identical requests
jitter ~2× on the laptop (136 → 170–260 → 304 ms across batches); neither an
interleaved Gemma call nor an idle gap explains it consistently, so single
numbers are ±2× until measured on the Studio in isolation. Consistent with
the author's M5 figure (721 ms for five question-rows on a ~270-token
text). Levers if it ever matters: shorter option text, or Kev-0.8B.

### Kev-0.8B, same harness (`spike/results/kev-0.8b/`, one decider pass)

| arm | Kev-0.8B | Kev-4B | Gemma replica |
|---|---|---|---|
| ranker right, all orders | 72/88 (82%) | 84/88 (95%) | 62/88 (70%) |
| ranker must-refuse refused | 20/20 | 18/20 | 2/20 |
| ranker wrong programme would play | **0/88** | 2/88 | 26/88 |
| ranker wall p50 | 34 ms | 115 ms | 715 ms |
| decider right, canonical | 19/34 (56%) | 30/34 (88%) | 28/34 (82%) |
| picker right | 112/159 (70%) | 141/159 (89%) | 142/159 (89%) |

The 0.8B is useless for the decider and picker but interesting for the
ranker: it never plays a wrong programme, at the cost of refusing four real
titles it should have found ("the today programme", "more or less",
"kermode and mayo", "woman's our" — all at p(top) 0.47–0.68, so a
lower-confidence "ask" band would catch them). On an M1 Max that is the
size that will certainly fit and stay fast. Worth carrying both sizes into
the fixture and deciding on prod-hardware latency.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **Measure on the prod Studio** (the M5 Ultra at `.117`, live since 2026-10-28), next to the
  resident prod Gemma. Maz cleared it as a quiet time on 2026-11-11. Stop the Kev server
  afterwards; nothing gets installed as a service.
- **The go/no-go bar, fixed before the run:**
  - **Go, Kev-4B, ranker only:**
    - Kev-4B ranker p95 ≤ **500 ms** with Gemma resident and warm;
    - Gemma's own ranker-replica latency during the run is not measurably worse than a baseline
      taken with no Kev process (p50 within +10 %, p95 within +20 %);
    - memory headroom is fine: no swap growth and no Ollama eviction of Gemma during the run.
  - **Kev-0.8B instead** if 4B misses the bar and 0.8B meets it. Its four false refusals must
    then land in an "ask" band, not a refusal.
  - **Park** if neither meets the bar.
- The decider and picker recommendations stand: neither moves.

### Facts checked 2026-11-11

- This machine is the Studio. It has 96 GB of RAM. Resident now:
  - Ollama ~9.6 GB (Gemma);
  - the Fusion dev VM ~17 GB;
  - ASR ~3.4 GB.

  Kev-4B adds ~9.8 GB, so it fits.
- `uv` is at `/opt/homebrew/bin/uv`. There is no Kev checkout on the Studio yet. The laptop spike
  pinned Kev at `0fe8fc97`.
- `spike/run_spike.py` takes these options:
  - `--arm all|ranker|decider|picker`
  - `--kev` (default `http://127.0.0.1:8009`)
  - `--ollama` (default `http://127.0.0.1:11434`, which is prod Ollama on this machine)
  - `--gemma`, `--passes`, `--orders`, `--out`

  It reports p50/p90 only. Compute p95 from the `results/*/*.jsonl` rows.

### Unit 1: prod-hardware measurement (evidence only, no product code)

1. Clone Kev at `0fe8fc97` into a disposable directory outside the repo, then `uv sync`. Serve
   with `kev.serve` on **127.0.0.1:8009** (loopback only). If the pinned commit no longer
   builds, use the nearest commit that does and record it.
2. **Baseline:** with no Kev process running, run the Gemma replica of the ranker arm against
   prod Ollama. Record the p50/p95 of the Gemma rows. If the harness can't run Gemma-only,
   add a `--gemma-only` flag in `spike/`; the harness is spike code, so this is fine.
3. **Kev-4B:** run `--arm all --out results/studio-kev-4b`. Record p50/p95 per arm, plus:
   - the Gemma replica's p50/p95 in the same run;
   - Kev RSS after load;
   - `vm_stat` swap-ins before and after;
   - `ollama ps` before and after, which must show Gemma still loaded.
4. **Contention probe:** fire 20 Kev ranker calls while a Gemma ranker-replica request is in
   flight. This is a small script in `spike/`. Report the Kev p95 under overlap.
5. **Kev-0.8B:** run `--arm ranker --out results/studio-kev-0.8b`, with the same latency and
   memory rows.
6. Stop the Kev server. Confirm the following:
   - `ollama ps` still shows Gemma;
   - the Pi's `/health` reports `ollama.reachable=true`;
   - one `/say` smoke on the VM, or a prod health check, is green.
7. **Accuracy cross-check:** the ranker right/refused/wrong-play counts should match the laptop
   tables above. The weights are the same, so any difference is a finding; write it down.
8. Write a `## Results (2026-11-xx, Studio M5 Ultra)` section in this file:
   - a table against the bar;
   - the verdict: Go 4B, Go 0.8B, or Park.

   Then relabel: Go → `ready-for-human`, with "write the integration change" as the next step.
   Park → `wontfix (parked)`, with the numbers.

Do it at a quiet hour: no household turn in the last 10 min according to Loki. If a household
turn arrives during the run, note it. Don't abort.

### After a Go: integration outline (not decided; refine it then)

- A Kev service on the Studio: a uv + MLX launchd unit, serving on the LAN for the VM and the
  Pi, plus a `/health` probe.
- A Rust client in `crates/radiobox-voice/src/ranker.rs` behind
  `RankDecision::LlmNeeded`. It asks a `choice` over the titles plus `none`.
- Probability bands map to play, ask or refuse.
- A replayable fixture built from the spike cases.
- Open questions for that refinement:
  - What happens when Kev is unreachable: fall back to the Gemma ranker, or to ask?
  - The band thresholds.
  - Whether it should be an OpenSpec change. It probably should: it adds a new service and a
    new capability-visible behaviour, "ask" on a mid-confidence match.

## Results (2026-11-11, Studio M5 Ultra)

Run by Claude on the prod Studio, 15:37–15:43 UTC (16:37 CET). No household turn happened in
the 15 min before or during the run (Loki). The Kev checkout was `0fe8fc97`, as pinned, served
loopback-only and stopped afterwards; the weights came from the HF cache under
`/Volumes/Technical/.cache/huggingface`. Gemma was `gemma4:e4b-nvfp4` on prod Ollama 0.40.15,
resident throughout. Raw rows are in `spike/results/studio-baseline/`, `studio-kev-4b/` and
`studio-kev-0.8b/`. The new probe script is `spike/studio_probe.py` (Gemma-only baseline, and
the overlap probe).

### Against the bar

| Bar | Result | |
|---|---|---|
| Kev-4B ranker p95 ≤ 500 ms, Gemma resident | **p50 33 ms / p95 52 ms** (max 144) | pass, 10× under |
| Gemma not slower with Kev loaded (p50 +10 %, p95 +20 %) | baseline with no Kev: p50 218 / p95 284 ms → with Kev: **p50 204 / p95 261 ms** | pass (no slowdown) |
| Overlap: Kev called while a Gemma request is in flight (20 calls) | Kev **p50 37 / p95 66 ms**; Gemma p50 208 / p95 268 ms | pass |
| Memory headroom | Kev-4B process RSS **9.3 GB**. Swap-ins/outs **unchanged** across the whole run (16 835 300 / 25 299 177; swap used 442 MB, before and after). `ollama ps` showed Gemma loaded before, during and after. | pass |
| Prod unaffected | after stopping Kev: Pi `/health` `ollama.reachable=true`, Gemma still resident | pass |

**Verdict: GO, Kev-4B, ranker only.** Kev-0.8B isn't needed. It's the fallback if memory ever
gets tight.

### Accuracy cross-check (same weights, so it must match the laptop)

| Ranker, 88 calls | Studio Kev-4B | Laptop Kev-4B | Studio Gemma |
|---|---|---|---|
| right, all orders | 84/88 (95 %) | 84/88 | 62/88 (70 %) |
| must-refuse refused | 18/20 | 18/20 | 2/20 |
| a wrong programme would play | **2/88** | 2/88 | **26/88** |

Identical to the laptop, so there's no hardware-dependent drift. The decider (Kev 30/34
canonical vs Gemma 28/34) and the picker (Kev 141/161 vs Gemma 143/161) also reproduce the
laptop numbers. The recommendation to leave both on Gemma stands.

### Other numbers worth keeping

- **Gemma itself is about 3.5× faster on the Ultra than on the laptop:** ranker-replica p50
  204–218 ms, vs 715 ms on the M5 Max. Gemma's speed was never the ranker's real problem; its
  accuracy is (26/88 wrong plays).
- **Kev-0.8B ranker on the Studio:**
  - p50 12 / p95 18 ms;
  - 72/88 right, 20/20 refusals, **0/88 wrong plays**;
  - false refusals: kermode and mayo, more or less, the archers, the today programme, today,
    woman's our.

  The same pattern as the laptop.
- Ollama's reported size for Gemma grew 12 → 15 → 22 GB during the run. That's its context/KV
  allocation growing with use, not Kev. It's worth knowing for the memory budget, but swap
  never moved.
- Not captured: the 0.8B process's RSS. The probe read the `uv` wrapper's RSS by mistake. It
  doesn't matter for the verdict.

### Next

Refine the integration from "After a Go: integration outline" above. Its open questions:
- what happens when Kev is unreachable;
- the play/ask/refuse probability bands;
- the OpenSpec change;
- running Kev as a launchd service on the Studio.

## Refined 2026-11-24 (Maz + Claude) — integration decisions

Facts added today, from `spike/results/studio-kev-4b/ranker.jsonl` (88 rows; the
laptop file gives the same numbers):

- The rows carry the top choice and its probability only (`kev_choice`,
  `kev_choice_p`); there is no runner-up score. The server temperature is 2.41
  (`summary-all.json`), so the probabilities are compressed and any threshold is tied
  to that setting.
- Wrong plays: both are "definitely not a show" → "Not the Nine O'Clock News", at
  0.517 and 0.576.
- Correct plays (58): lowest 0.476, 5th percentile 0.545, 25th 0.734, median 0.855.
- False refusals: "more or less" (`none` at 0.415) and "kermode and mayo" (`none` at
  0.489). Correct refusals (26): lowest 0.381, 25th percentile 0.525, median 0.609.

| play at or above / ask at or above | correct plays | wrong plays | asks, top right | asks, top wrong | false refusals |
|---|---|---|---|---|---|
| 0.5 / 0.4 | 56 | 2 | 2 | 0 | 2 |
| 0.6 / 0.4 | 54 | 0 | 4 | 2 | 2 |
| 0.6 / 0.5 | 54 | 0 | 2 | 2 | 4 |
| 0.7 / 0.4 | 46 | 0 | 12 | 2 | 2 |
| 0.8 / 0.4 | 37 | 0 | 21 | 2 | 2 |

- Asking already exists: an `Ambiguous` verdict becomes `PlayOutcome::Ask`, and the BBC
  skill speaks "I'm not sure. Did you mean A, B, or C?" and opens a `PickFrom` window
  (`skills/bbc.rs`, `on_demand.rs`). A ranker error with a plausible candidate already
  takes that path; with none it refuses. Where no window may open (a non-window
  channel, or a turn that is itself a follow-up) the code refuses instead. No code
  reads a ranker probability today.

### Decisions (Maz)

- **Kev unreachable: keep the existing error path, with Kev in Gemma's place.** Ask when
  a plausible candidate exists, refuse otherwise. Never fall back to the Gemma ranker
  (26 of 88 wrong plays). Add a health probe and an alert so an outage is noticed.
- **Bands: play at p ≥ 0.6, ask from 0.4 up to 0.6, refuse below.** Both are settings,
  the server temperature is pinned, and the probability is logged on every ranker span
  so the bands can be re-cut from real turns. The evidence is thin (two wrong plays
  from one query); expect to move them.
- **A weak `none` stays a refusal in the first version.** Every ask opens a follow-up
  window, and those windows are where cross-talk is run as a command
  (`.scratch/follow-up-cross-talk-run-as-command/01`). Log the probability and revisit
  with prod data.
- **Where no follow-up window can open, a mid-band match is refused**, as the code does
  today for `Ambiguous`. Two of the six mid-band matches in the spike were wrong.
- **One Kev instance on the Studio**, shared by prod and by `make test-all`. It is
  stateless, about 33 ms a call, and the overlap probe showed no slowdown.
  `make test-local` uses a replayable fixture and needs no Kev.
- **It is an OpenSpec change** (`kev-ranker`): it adds a service, a probe, and the rule
  for when the box asks instead of plays.
- Kev-4B, ranker only; the decider and the picker stay on Gemma (unchanged from
  2026-11-11).

## Comments

- 2026-11-24 (Maz): the proposal's open questions are answered with its proposed
  defaults, recorded in `openspec/changes/kev-ranker/design.md` ("Decided 2026-11-24"):
  the Gemma ranker stays behind a rollback setting for two weeks of prod data; an
  answer to "did you mean" skips the ranker; the code default is `gemma` until the
  change is archived; the dashboard panels are added now. Two facts are left to tasks
  1.1 and 1.4 (Kev's health route and flags; which address the dev VM uses).
  `kev-ranker` task 1.1 is the next step and needs no human.
