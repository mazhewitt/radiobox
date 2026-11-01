# Speech-to-text eval built from the production wake-clip corpus

Status: ready-for-human — design (2026-11-01, Maz + Claude, on the M5 Ultra Studio).
Decisions needed before implementation are listed at the end.

## Why

Every ASR decision so far (`pi-asr-spike`, `whisper-asr-server`, `bump-asr-to-small-en`,
`bump-asr-to-medium-en`) was made on `sounds/` (one speaker, Jabra close-mic, 91
clips) plus 37 production captures from 2026-05-18. On the M5 Ultra, latency no
longer limits model choice: large-v3-turbo costs +10–18 ms p50 over medium.en and
its p95 is *lower* ([[large-v3-turbo-latency-on-ultra]] in memory, measured
2026-11-01). So accuracy on real family far-field audio is now the gate. That
corpus exists. It just isn't an eval yet.

Candidates to revisit or try for the first time (availability on Apple Silicon to
be confirmed per adapter):

| candidate | runtime | history |
|---|---|---|
| whisper medium.en | whisper.cpp (our server) | **control: prod today** |
| whisper large-v3-turbo | whisper.cpp | measured 2026-11-01 on old corpus only |
| whisper large-v3 | whisper.cpp / mlx-whisper | turn-audit reference model (see circularity below) |
| distil-large-v3 | whisper.cpp | disqualified 2026-07-25: hung at load in whisper-rs 0.16 |
| whisper small.en / base.en | whisper.cpp | previous prod models, regression floor |
| Moonshine base / medium-streaming | moonshine-voice (ONNX) | rejected 2026-05: WER 14–32%, empty output on short verbs, on UTM/laptop |
| SenseVoice-Small | funasr / sherpa | rejected 2026-05: 10% WER, 4.3 s cold load |
| Parakeet TDT 0.6B (v2 en / v3) | parakeet-mlx | never tried |
| Gemma audio (`gemma_audio` fallback path) | Ollama | the ASR-down fallback; never scored as an ASR |

Each whisper candidate runs with both prompt variants: the current word list in
`deploy/asr-vocabulary.txt`, and the sentence-style prompt that added 6–7 clips on
2026-11-01.

## Corpus: what exists (measured 2026-11-01 on the Studio)

The nightly turn audit already keeps everything locally:

- `/usr/local/var/radiobox/turn-audit/clips/date=*/` holds **1,585 clips**,
  2026-07-24 → 10-31, 16 kHz mono int16. Filenames are
  `<ts>_<turn_id>_c<conf>.wav`.
- `clips/transcripts-cache.json` has a mlx-whisper large-v3 transcript per clip.
- `reports/date=*/turns.ndjson` has **1,903 turn records**: `bucket`,
  `ground_truth`, `prod_raw_transcript`, `wake_confidence`, `skill`, `outcome`.
  The buckets are success 986, non_command 508, skill-error 210,
  **asr-divergence 104**, vad-bail 67, misroute 28. 1,165 turns carry both a prod
  transcript and a clip.
- NAS `wake-clips/labels.csv` has human true/false-wake labels for 887 clips
  (382 true / 180 false in the post-preroll-fix set). These separate commands from
  media speech.

### The clip is not the audio prod ASR heard

The satellite saves the clip with `wake_clip_preroll_ms` = **2000 ms** of
pre-detection audio, but dispatches to ASR with `preroll_ms` = **600 ms**. Both
carry the same `captured` frames after that (`satellite/src/wake_turn.py`,
`dispatch.preroll_plus_capture_wav`). So:

- **Prod's exact ASR input = clip minus its first 1,400 ms**, for every clip saved
  after the 2000 ms clip preroll reached the Pi (mid-August; clip median length
  jumps 1.4 s → 2.6 s between July and August). Find the cutover day from the
  per-day median clip length, then confirm it against the deploy history. Earlier
  clips already *are* prod's input.
- The eval runs every model on the **reconstructed prod input**, not the raw clip.
  Otherwise it scores models on audio prod never sees: the extra 1.4 s is often
  trailing media or the tail of a previous sentence.
- Side finding (hypothesis, check while building this): the audit transcribes the
  *full* clip as ground truth and compares it to prod's transcript of the shorter
  audio. That mismatch may inflate the `asr-divergence` bucket. Prod and the
  reference agree exactly (normalised) on only 293 / 1,165 turns.
- Exclude turns where window 1 bailed and window 2 recaptured. The clip holds
  window 1 only, and prod transcribed window 2, which isn't stored.

## Reference transcripts: a human-verified gold set

large-v3 cannot serve as ground truth. It is one of the candidates, so it would
score itself perfect and bias the comparison toward its own family. So:

1. **Draft references by consensus.** Transcribe the reconstructed audio with three
   families: whisper large-v3, Parakeet, and Gemma audio. If all three agree after
   normalisation, the draft is pre-accepted (still spot-checked). If not, the clip
   goes to the human queue with all three drafts shown.
2. **Human pass.** Play the clip and accept or edit the draft. Use a local HTML page
   served from the Studio. Family voice audio does not get published as an
   artifact. About 400 clips at about 10 s each is roughly an hour of listening.
3. **Labelling convention** (write it down once and apply it identically):
   - Transcribe what was said, including the wake phrase as spoken.
   - Use orchestrator-canonical spellings: "radio 4", "6 music", "1xtra",
     "Charli XCX".
   - `[media]` marks TV/radio speech that wasn't addressed to the box.
   - `[inaudible]` marks a span a human can't resolve. Exclude it from WER.

**Strata** for the ~400-clip sample, drawn from human-labelled true wakes unless
noted:

| stratum | why | target n |
|---|---|---|
| asr-divergence turns | where prod is known to have failed | all ~100 |
| short commands (stop, next, pause, resume, louder, quieter) | the Moonshine-style empty-output failure | ~60 |
| entity commands (station, artist, programme, shopping item) | proper nouns, prompt sensitivity | ~120 |
| ordinary successes | guards against a model that fixes failures but breaks what works | ~80 |
| human-labelled false wakes (media speech) | hallucinated-command rate | ~40 |

**Split by date, not at random.** Use clips up to 2026-10-10 as **dev** (prompt
tuning, normaliser fixes) and later clips as **test** (touched once per decision).
The 2026-11-01 sentence-prompt result already shows that a prompt tuned on the eval
clips flatters the score.

Freeze the set on the NAS as `asr-eval-set/` (audio + `gold.csv`), outside
wake-clip retention, like `wake-training-set/`. Do not commit the family audio to
git.

## Metrics

Primary metric, which decides the gate:

1. **Command-equivalence rate** on true-wake test clips. Normalise the transcript
   and the gold the same way the orchestrator does: wake-strip, digit/word
   canonicalisation, punctuation and case. Then check whether they match. Phase 2
   upgrades this to **route-equivalence**: run both transcripts through the
   orchestrator's deterministic pre-claims offline (needs a tiny orchestrator
   bin), so a harmless difference like "charlie xcx" vs "charli xcx" only counts
   when it changes what the box does.

Secondary metrics:

2. Normalised WER, per stratum.
3. Entity hit rate on the terms in `deploy/asr-vocabulary.txt`.
4. Short-command recall: the share of short commands that come back empty or as
   wake-phrase only.
5. Hallucinated-command rate on false wakes: transcripts that contain a command
   keyword absent from the gold.
6. Latency, for candidates that clear accuracy only:
   - p50/p95 quiet and under a concurrent gemma decode, cold start, RSS. This is
     the 2026-11-01 method.
   - Measure through the same serving path as prod. In-process Python numbers for
     non-whisper.cpp runtimes are indicative only. A non-whisper winner needs a
     serving plan before its latency counts.

## Harness

`tools/asr_eval/` is a uv project beside `tools/turn_audit/`. It reuses the audit's
clip-cache and turns.ndjson readers. It has three stages, each idempotent and
cached like the audit:

1. `build` turns clips + turns.ndjson + labels.csv into the frozen set:
   reconstructed audio, `manifest.csv` (clip, turn_id, date, stratum, split), and
   draft references.
2. `run --model <adapter> --prompt <variant>` writes
   `results/<model>__<prompt>.jsonl` (clip, transcript, latency_ms, error). It has
   one adapter per runtime:
   - `whisper-grpc` talks to a `radiobox-asr-server` on a side port. It is the same
     binary and protobuf as prod, so whisper.cpp results transfer directly.
   - `mlx-whisper`, `parakeet-mlx`, `moonshine`, `sensevoice`, `ollama-audio` run
     in-process.
3. `score` reads gold + results and writes a markdown report: a per-model ×
   per-stratum table plus a diff list of the clips where models disagree with gold.

Adding a model means writing one adapter. Re-scoring after a gold correction never
re-runs a model.

## Gate (proposal)

A candidate replaces medium.en when, on the **test** split:

- command-equivalence beats medium.en by a margin larger than the run-to-run
  noise;
- it has no regression on short commands or the ordinary-success stratum;
- warm p95 under gemma load stays ≤ 500 ms, with plenty of room inside the 3,000 ms
  ASR deadline.

After the gate, the usual transcript-shape checks run before deploy: picker corpus
and follow-up-clarify legs (`asr-model-bump-llm-decider-coupling`).

## Decisions needed (Maz)

1. Who labels gold, and is ~400 clips (about an hour) the right size?
2. Is the gate margin and the 500 ms p95 ceiling right, or is a tighter latency
   bound wanted?
3. Is the NAS `asr-eval-set/` storage outside retention OK, and is committing gold
   *transcripts* (text only, family speech) to git acceptable or does it stay on
   the NAS?
4. Phase 2 route-equivalence: is it worth the small orchestrator bin up front, or
   only if command-equivalence leaves the decision close?

## Comments

- 2026-11-01 (Maz, via Claude): **Labeller pilot: Gemma rejected as gold labeller.** 40
  post-cutover prod clips (15 asr-divergence + 25 others), audio rebuilt as prod
  heard it (first 1.4 s trimmed; preroll cutover was 2026-08-09). Strict
  transcription system prompt, temp 0, think off
  (scratchpad `pilot/gemma_asr.py`):
  - gemma4:12b returned empty or `<none>` on **29/40**. That includes 7 of the 15
    clips that large-v3 and prod both hear as clear commands ("Hey Jarvis, stop").
    It refused twice ("I am a text-based AI and cannot process … audio"). Without
    the system prompt it *answers* the command ("I'll put on Radio 4 for you").
    Fine on clean close-mic `sounds/` clips; poor on far-field audio.
  - gemma4:e4b almost never leaves a clip empty (1/40), but writes "Jarvis" as
    "job is / java / javier" on every clear command (0/15 with "Jarvis") and garbles
    media speech freely.
  - Normalised agreement with large-v3: 12b 6/40, e4b 1/40. Neither can act as an
    independent "third family" for consensus; a vote would mostly flag noise.
  - gemma4:26b-a4b has no audio capability (`ollama show`).
  Consequence: the draft-reference step drops Gemma. Candidates for a second
  opinion are Parakeet (local) or the existing Gemini path in
  `tools/turn_audit/src/wake_labels_cli.py` (cloud; it already receives
  wake clips). Gemma audio stays in the eval as a *candidate*, where these results
  predict it will score poorly. Also seen: the pilot did not yet exclude
  window-2 recaptures (e.g. prod "play radio 4." vs large-v3 "job"). `build` must
  filter them using the capture spans.

- 2026-11-01 (Maz, via Claude): **Labelling decided; `build` + `draft` + `label` implemented**
  in `tools/turn_audit` (`radiobox-asr-eval`, modules `asr_eval*.py`, tests
  `tests/test_asr_eval.py`). Decisions: Maz hand-labels **100** clips; the second
  draft opinion is **Gemini** (Gemma failed the pilot above).
  - **Change from the design: the holdout is a stratified random sample, not a
    date split.** After 2026-10-10 there are only 129 command turns and 8
    asr-divergence turns, too few to fill the strata. The protection that
    matters is that prompt tuning never touches the holdout clips, and a fixed
    holdout list (seed 20261101) gives that.
  - **Labelling is blinded.** Drafts (large-v3, Gemini, prod) appear as
    unnamed, deduplicated options in a per-clip random order, with nothing
    prefilled. Prod's medium.en is the control, so a labeller who knows which
    text is prod's would bias the gold toward it.
  - Build result (`/usr/local/var/radiobox/turn-audit/asr-eval/`): **805 usable
    clips** (holdout 100 = divergence 40 / short 25 / entity 35; dev 705).
    Excluded 780: no prod transcript 360, window 1 bailed 202, no
    `wake.capture` span 167 (all 2026-07-24 → 08-03, past Loki's retention, and
    those were the truncated 600 ms-preroll clips anyway), no audit record 26,
    cutover day 25.
  - Spans come via `curl`, not the uv Python. On the Studio, macOS Local
    Network privacy blocks the uv interpreter's LAN sockets ("No route to
    host"); launchd's nightly audit is unaffected.
  - Next: Gemini drafts once `GEMINI_API_KEY` is available; Maz labels the
    holdout; then the `run` + `score` stages.

- 2026-11-01 (Maz, via Claude): **First results on the 100-clip human-gold holdout**
  (Maz labelled all 100: 84 commands, 16 media, every media clip in the
  asr-divergence stratum). `run`/`score`/`preroll-variant` added. Command
  match = same command after prod's wake strip (ported from
  `wake_phrase.rs`) + normalisation, out of 84:

  | config (same rebuilt prod audio) | match | p50/p95 ms |
  |---|---|---|
  | medium.en, word-list prompt (= prod today) | 53 | 157/208 |
  | **medium.en, sentence prompt** | **69** | 145/211 |
  | medium.en, word-list, 1000 ms ASR preroll | 65 | 155/210 |
  | medium.en, sentence, 1000 ms preroll | 69 | 145/204 |
  | large-v3, sentence | 65 | 247/337 |
  | large-v3-turbo, sentence | 64 | 160/175 |
  | large-v3-turbo, word list | 52 | 160/176 |
  | small.en, word list | 53 | 57/87 |

  Paired exact tests: list→sentence prompt 3 vs 19 discordant (p=0.001);
  600→1000 ms preroll with the list prompt 5 vs 17 (p=0.017); preroll with the
  sentence prompt 1 vs 1 (no effect); medium.en vs large-v3 / turbo (sentence)
  7–8 vs 3, n.s. and in medium.en's favour.
  - **The prompt is the lever, not the model.** The sentence prompt
    ("Hey Jarvis, play Radio 4. …") supplies the wake-phrase context that the
    600 ms ASR preroll clips off (Maz: clips start "ey jarvis" / "i jarvis" /
    "Jarvis"; gold has 20/84 bare "jarvis"). A longer preroll fixes the same
    thing with the old prompt, but adds nothing once the prompt is fixed, and
    1400/2000 ms add leading junk (WER up).
  - **No bigger model on this evidence.** large-v3 and turbo don't beat
    medium.en once prompts are equal.
  - The "prod (live)" row is not a clean control: medium.en re-run on the
    rebuilt audio matches prod's live transcript on only 43/100 clips. Some
    prod transcripts come from audio the clip doesn't hold (e.g. a re-prompt
    window: prod "add parmesan to the shopping list" vs clip "hi, jarvis.").
    The control is `medium.en__list` on the same audio.
  - Caveats: the sentence prompt names entities that also appear in the
    holdout (Radio 4, Spotify), so confirm on dev before shipping;
    "media → command" is 15–16/16 for every model (that's the wake verifier's
    job, not ASR's); the large-v3 labeller draft alone matched gold on only
    50/84, so human gold was necessary.

- 2026-11-01 (Maz, via Claude): **Gemini drafts + gold corrections.** Gemini
  (`gemini-3.7-flash`, key from `~/projects/shoebox/secrets/shoebox.sops.yaml`)
  drafted all 100 holdout clips. Five clips where Gemini and a whisper model
  agreed against gold were re-listened by Maz; all five were labelling slips
  and were corrected (backup: `gold.before-slip-fixes.csv`). Rescored, out of 84:
  current prod config (medium.en, word list) 52; **medium.en + sentence
  prompt 69**; large-v3 + sentence 69; turbo + sentence 67; Gemini as a
  transcriber 72; large-v3 labeller draft 49. The conclusion stands: fix the
  prompt, keep medium.en. Labeller finding for the dev set: where Gemini and
  medium.en+sentence agree (63/84 clips), the agreed answer matched gold
  62/63, and the miss was one of the slips. So the dev set can be auto-labelled
  on agreement, with the ~25% disagreements going to a human queue. Bias note:
  that auto-gold favours medium.en, so use dev for prompt-regression checks,
  not model choice.

- 2026-11-01 (Maz, via Claude): **Dev set fully labelled; prompt chosen.** Gemini
  drafted all 705 dev clips. `autogold` accepted 499 (Gemini agrees with any of
  medium.en list/sentence, large-v3 sentence or turbo no-prompt, and the
  transcript carries a wake phrase). Maz labelled the other 206 on the page,
  served to the LAN for phone use (93 ok, 109 media, 4 none). Commands right, all
  labelled clips (holdout 84 + dev 592 = 676):

  | medium.en prompt | holdout | all 676 | command-shaped prompt echoes |
  |---|---|---|---|
  | word list (prod today) | 52 | 416 | 17, mostly "the weeknd placebo blur daily mix" |
  | example commands | 69 | 580 | 4× "play the bbc world service", "add 5 minutes", "play your daily mix" |
  | example commands, reordered, ends "What's the weather like in Flims?" | 66 | 563 | 22, 7× the Flims line on TV/silence |
  | **example commands + "Thank you."** | 68 | 577 | 1× "play the bbc world service"; 2 TV clips → harmless "thank you" |

  - list → example commands on dev: 156 commands fixed, 9 broken (p≈1e-35).
  - **Whisper echoes the prompt's last sentence on near-silence**, so the tail
    must be harmless. "Thank you." is a courtesy phrase the orchestrator
    ignores. This is the shipped prompt (`deploy/asr-vocabulary.txt`).
  - large-v3 vs medium.en (both example prompts) on the 177 human-labelled
    commands: 19 vs 9, p=0.09. Not significant, and large-v3 echoes the prompt
    far more (29) and costs about 100 ms, so it isn't pursued now.
  - Every prompt mis-spells the BBC programme "The World This Weekend" as
    "weeknd" because "The Weeknd" is in the vocabulary. Check whether the BBC
    resolver still finds it.
  - `run` now starts its own server (`--model`, `--prompt-file`); prompts live
    in `asr-eval/prompts/`. A rerun reproduced earlier transcripts 100/100.

- 2026-11-01 (Maz, via Claude): **Non-whisper candidates (Maz asked for Parakeet v2,
  FluidAudio, Granite 5.0; Moonshine and SenseVoice came free with mlx-audio).**
  Added `run-mlx` (in-process mlx-audio adapter; run with
  `uv run --with mlx-audio --with jinja2`). FluidAudio ran through a throwaway
  Swift batch runner (scratchpad, not committed). All 805 labelled clips.
  "human 177" = commands Maz labelled by hand. This is the fair column, since the
  auto-labels came from Gemini agreeing with *whisper* setups. "content" = gold
  command contained in the output, i.e. right words even if a garbled "Jarvis"
  survives the wake strip:

  | model | human 177 | content | all 676 | p50/p95 ms (in-process unless noted) |
  |---|---|---|---|---|
  | **medium.en + example prompt (shipping)** | **116** | **127** | **577** | 148/192 (gRPC) |
  | large-v3 + example prompt | 129 | 134 | 606 | 247/309 (gRPC) |
  | large-v3-turbo + example prompt | 119 | 129 | 566 | 160/174 (gRPC) |
  | medium.en + word list (prod today) | 83 | 116 | 416 | 156/203 (gRPC) |
  | Granite Speech 5.0 2B + keyword biasing | 84 | 111 | 470 | 102/141 |
  | Granite Speech 5.0 2B | 64 | 103 | 366 | 88/127 |
  | Granite Speech 5.0 470m TurboCTC | 80 | 105 | 445 | 6/6 |
  | Parakeet TDT 0.6B v3 (MLX) | 78 | 101 | 405 | 20/23 |
  | Parakeet TDT 0.6B v2 (MLX) | 70 | 101 | 370 | 19/23 |
  | Parakeet TDT 0.6B v2 (FluidAudio, CoreML/ANE, default int8 encoder) | 63 | — | 332 | 35/38 |
  | SenseVoice-Small | 58 | 90 | 312 | 11/12 |
  | Moonshine base | 32 | 65 | 152 | 17/33 |

  - No non-whisper model reaches medium.en with the example prompt, even on
    "content" (which forgives the wake phrase): they hear fewer of the family's
    far-field words, not just "Jarvis". Prompt context is whisper's edge here.
  - Granite's keyword biasing is worth +20 human-labelled commands, but only
    gets it to the old word-list level.
  - Parakeet and Granite TurboCTC are 10–25× faster, but latency isn't the
    constraint (medium.en p95 192 ms against a 3,000 ms deadline).
  - FluidAudio's ANE build is *less* accurate than the MLX build of the same
    weights (agrees on 501/805 commands) and slower per clip here (35 vs 19 ms).
    That's likely its default int8 encoder; not pursued.
  - large-v3 + example prompt leads the human column (129 vs 116), but it
    echoes the prompt about 3× more and costs about 100 ms. It's the only
    candidate worth a future look, with its own prompt-tail tuning.

- 2026-11-01 (Maz, via Claude): **large-v3 with its own prompt.** large-v3 +
  the shipping prompt ("…Thank you."): 130/177 human-labelled, 605/676, vs
  medium.en 116 / 577. Paired: 21 vs 7 on the human set (p=0.013), 46 vs 18 on
  all (p=0.001). But large-v3 echoes the prompt's middle ("play the bbc world
  service" on 3 TV clips) and glues the tail onto real commands ("thank you
  jarvis stop"). `sentence4` drops the World Service command sentence ("BBC
  World Service" kept in a name list): 129 / 595, command-shaped echoes 5 (same
  as medium.en), with 3 commands still prefixed "thank you jarvis …". The
  orchestrator wake strip doesn't remove that prefix. Other "thank you" outputs
  are on TV/silence clips (harmless courtesy phrase). Cost: p50/p95 254/317 ms
  vs 148/192 (deadline 3,000 ms), 3.1 GB weights vs 1.5 GB.
