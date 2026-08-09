# Clip-corpus auto-labelling + offline wake-model evaluation

Status: ready-for-agent (re-triaged 2026-08-09) — unblocked: the NAS receiver is
deployed and the corpus exists (486 clips over 27 day-partitions since
2026-07-11, still flowing at ~15–25/day). Span join over the same period gives
496 true / 136 false — both classes comfortably above the verifier-training
floor.

Blocked on: corpus accumulation (~2 weeks of clips) + the NAS wake-clips
receiver being built (`deploy/nas/loki-grafana/README.md` §"Wake-clip
corpus" — one sudo docker-compose command on aduki-nas).

## Context

Commit 95c71ec ships the collection side: every Pi wake detection uploads
its audio (preroll wake phrase + first capture window) to
`/volume1/docker/radiobox-logs/wake-clips/date=YYYY-MM-DD/<ts>_<turn_id>_c<conf>.wav`.
This issue is the *consumption* side: turn those clips into a labelled
dataset and an evaluation harness, so wake-model decisions stop being
guesswork.

At the current false-wake rate (~5.9/day) a month of data ≈ 180 false +
230 true clips — a genuinely useful corpus for a single acoustic
environment.

## Work

1. **Auto-labelling script** (`deploy/nas/loki-grafana/span-export/` or
   `scripts/`): join each clip's `turn_id` against the span archive; label
   TRUE if within 20 s of `wake.capture` there was captured speech
   (`vad_endpointed` / `vad_speech_ms > 0`), a `wake.dispatch` /
   `follow_up.capture`, or a retry wake; else FALSE. (Same heuristic and
   join as the 2026-07-11 threshold analysis — the classifier logic exists
   in that session's scratchpad script `wake_threshold.py` and needs a
   permanent home here.) Output: `labels.csv` next to the corpus.
2. **Replay harness**: run any candidate detector over the labelled WAVs
   (frame-by-frame, same 80 ms chunking as production) and emit a proper
   ROC — not the confidence-only AUC 0.639 dead end.
3. **Candidates to evaluate**, in order of effort:
   - current `hey_jarvis` + the 01 knobs (patience / vad_threshold / speex)
     — quantifies 01's real effect;
   - OpenWakeWord **custom verifier** trained on the labelled corpus, run
     as a second stage on the detection audio — training + deployment is
     its own workstream, see [03](03-custom-verifier-training.md);
   - **microWakeWord** `hey_jarvis`;
   - **Porcupine** "Jarvis" (licensing: free personal tier — decide posture
     before depending on it);
   - custom-trained OpenWakeWord model with our false clips folded in as
     adversarial negatives.

## Success criteria

A decision memo backed by ROC curves on ≥ 2 weeks of household audio:
either "keep OpenWakeWord + verifier at threshold X" or "switch engine to
Y", with expected false/day and missed-wake % at the chosen operating
point. Promotion to an OpenSpec change happens at that point, not before.

## Privacy note

Clips contain household speech. They stay on the NAS (LAN-only posture,
90-day retention, same as the span archive); anything that leaves the NAS
(e.g. training a custom model in the cloud) needs an explicit decision
first.

## Comments

**2026-08-09 (corpus re-check + labelling caveats):** Corpus confirmed live on
the NAS: 486 WAVs, `date=2026-07-11` → `date=2026-08-09`. Span-heuristic rates
for the last two weeks: 288 wakes, 40 false (14 %, ~3.0/day) — down from the
June 43 %/5.9-day baseline, but the 05:00-hour cluster persists (8 of the 40)
and confidence still doesn't separate (recent false median 0.876 vs true
median 0.943, false p90 0.981).

Two known weaknesses in the 20 s-follow-up auto-label to fix while building
the labelling script — both inflate "true":

1. **Dispatch ⇒ true is wrong when the dispatch was noise.** A false wake
   whose captured noise gets transcribed and routed (worst case: triggers
   voice-help, which then speaks at length — user-reported 2026-08-09) is
   labelled TRUE by the heuristic. These are exactly the most annoying false
   wakes.
2. **Retry ⇒ true mislabels bursts.** Noise that fires several wakes inside
   20 s labels every wake but the last TRUE via the retry rule.

Fix for both: second labelling signal from the clip audio itself — run
mlx-whisper (large, per [voice-turn-audit-workflow] — avoid the CLI batch
mode, the `_c<conf>` filename suffix breaks it) over each clip and check for
a fuzzy "jarvis" match in the transcript. Span-heuristic and clip-ASR
agreement ⇒ auto-label; disagreement ⇒ small human review queue (expect
~tens of clips). Output stays `labels.csv` next to the corpus.

Also note for the replay harness: the corpus only contains audio that ALREADY
fired at ≥0.72, so it can measure how many true/false fires each candidate
config rejects, but says nothing about wakes the current gate misses. That is
the right bias for this issue (the complaint is false accepts), just keep the
ROC axes honest: "of the fires we had, which would each config have kept?"

**2026-08-09 (labelling script SHIPPED + first full extraction):** The
labelling side of this issue is implemented in `tools/turn_audit/`
(`wake_labels.py` logic + `wake_labels_cli.py` extract/enrich/merge; unit
tests in the package suite, which `make test-local` runs). Transcription =
mlx-whisper large with 1 s silence padding (bare whisper returns empty on a
meaningful share of ~1.2 s clips); `enrich` adds an UNPRIMED local Gemma
(gemma4:12b via Ollama, audio through the `images` field) description per
disagreement clip.

First extraction over all 486 clips: **284 agreed (179 true / 105 false),
202 disagreements** — 3× the expected queue. The (span=True, jarvis=False)
bucket (198 clips) is dominated by **media speech**: TV/film dialogue
(including foreign-language lines) that kept VAD busy or got dispatched, so
the 20 s heuristic called it TRUE. Consequence: every historical span-based
false-rate (43 % June, 14 % recent) is an UNDERCOUNT; the real figure waits
on adjudication of the 202.

Two landmines for anyone touching this pipeline:
- whisper sometimes renders the wake phrase as "Hey, Travis" — the fuzzy
  matcher deliberately does NOT stretch to it (adjudication rescues those;
  widening the matcher would drag in real names). whisper-LARGE also
  garbles truncated "jarvis" into "job is" ("the job is resumed" = "hey
  jarvis, resume") — the old small.en-only lore is wrong.
- do NOT name the wake phrase in any audio second-opinion prompt: naming it
  primed Gemma into hallucinating "hey jarvis" in a clip it had described
  unprimed as metal clinking (see GEMMA_PROMPT comment in the CLI).

**2026-08-09 (LABELLING 100 % DONE — corpus fully adjudicated):**
Adjudication + same-day human review of the 31-clip queue (Mazda listened
to every clip: 20 yes / 11 no, zero left uncertain — "the yes ones are
super clear"). Final: `wake-clips/labels.csv` = **486 clips, 274 true /
212 false**, `label_source` ∈ heuristic-agree|agent|human, human queue
empty. Honest false rate over the corpus period: **212/486 = 44 %** of
fires (~7.9/day) — right back at the June "43 %" number, meaning the
apparent improvement to 14 % was PURELY the span heuristic going blind to
media-speech dispatches, not the box getting better. Note the agents'
uncertain bucket ran 65 % true — the asymmetric refuter design pushed
borderline real wakes to human review instead of into the negatives,
exactly as intended.

Remaining in this issue: the **replay harness + knob sweep** (work item 2
in the list above) — labels.csv is its ground truth now. Then the decision
memo. 03 (verifier training) is UNBLOCKED on data.

**2026-08-09 (STOP — the corpus is not replayable; clip preroll too short):**
Building the replay harness turned up a collection defect that invalidates
work item 2 *and* issue 03 on the corpus as collected. Replaying all 486
labelled clips through the production detector (`hey_jarvis` @ 0.72, oww
0.6.0) reproduces almost none of the fires it is supposed to explain:

| replayed at prod config | n | re-fires | median peak |
|---|---|---|---|
| true_wake | 274 | 100 (36 %) | 0.350 |
| false_wake | 212 | 7 (3 %) | 0.007 |

Cause: `wake_turn.py` saved the clip from `wake_detect_ns - preroll_ms`,
i.e. **600 ms** of pre-detection audio — the ASR preroll. But OpenWakeWord
classifies a **~1.4 s context window** and fires 96–700 ms *after* the
phrase ends (`.scratch/openwakeword-late-fire-tuning/`), so the phrase
starts ~900–1500 ms before the fire and was systematically truncated out of
the saved clip. Confirmed by peak position: on true clips that DO re-fire,
the score peaks 640–1040 ms into the clip (median 880 ms, i.e. ~280 ms
*after* the detection instant) and **0 of 21** peak inside the 600 ms
preroll. Priming with silence does not help (0/1000/2000 ms give the same
rate) — this is missing audio, not a cold buffer.

Consequences:
- **Knob sweep is meaningless on this corpus.** A sweep asks "which fires
  would config X have rejected?", but the baseline config already fails to
  reproduce 64 % of true and 97 % of false fires. Any ROC would be
  measuring clip truncation.
- **03 is blocked by the same defect** — see that issue for the mechanism
  (`get_reference_clip_features` only harvests frames scoring ≥ 0.5, which
  38 % of our positives ever reach).
- **The labels are NOT wasted.** They stay valid ground truth for the
  transcript/description-driven work: the false-wake taxonomy sweep
  (`.scratch/wake-corpus-workflows/02`), the media-speech finding, and any
  orchestrator-side mitigation. Only detector-audio work needs re-collection.

**Fix shipped (same session):** clip preroll is now its own knob,
`RADIOBOX_WAKE_CLIP_PREROLL_MS` (`config.DEFAULT_CLIP_PREROLL_MS = 2000`),
sliced separately from the ASR preroll, which is byte-for-byte unchanged
(`slice_from` filters on timestamp; the ring buffer is simply sized to the
larger of the two). Tests in `satellite/tests/test_wakeword_clips.py`.
Plumbed through `wakeword.env.j2` + `group_vars/all.yml`. **Needs a Pi
deploy, then ~2 weeks of re-accumulation before the sweep can run.**

Harness status: `tools/turn_audit/src/wake_replay.py` (unit-tested, pure,
injected `predict_fn`) ships the frame-by-frame replay and the production
fire gate incl. patience. Its `reproduction_report` is the **gate to run
first on any future corpus**: if the true-wake re-fire rate at the prod
config isn't high, do not sweep. NB `wake_replay.fires()` duplicates
`detect_loop.run_loop`'s gate — keep them in sync.
