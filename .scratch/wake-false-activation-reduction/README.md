# Wake false-activation reduction

43 % of "hey jarvis" activations are false (no human follow-up within 20 s),
~5.9/day at the production 0.72 confidence gate. The confidence dial cannot
fix this: true/false confidence distributions overlap almost completely
(AUC 0.639 over 26 days of span data, 2026-06-15 → 2026-07-11; false wakes
reach 0.97+). Full analysis in the 2026-07-11 session; key numbers repeated
in the issue files.

Two workstreams, ordered:

| # | File | What |
|---|------|------|
| 01 | [Detector config hardening](01-detector-config-hardening.md) | Free OpenWakeWord false-positive defences we currently leave off: patience, pre-trigger VAD gate, speex noise suppression |
| 02 | [Clip-corpus labelling + evaluation](../archive/wake-false-activation-reduction/02-clip-corpus-labelling-and-eval.md) | Use the new wake-clip corpus (commit 95c71ec) to auto-label true/false wakes and evaluate thresholds, verifiers, and alternative engines offline |
| 03 | [Custom verifier training](03-custom-verifier-training.md) | Train OpenWakeWord's per-environment second-stage verifier on the labelled corpus; shadow-mode rollout, retraining loop |
| 04 | [Verifier experiment 1](../archive/wake-false-activation-reduction/04-verifier-experiment-1-frozen-encoder-lr.md) | Day-one plan (2026-10-01): oww embedding window at the replayed fire instant → logistic regression, whole days held out, pre-registered go/partial/no-go bar. **Done 2026-10-01: GO** (97.4 % false rejected @ 1.2 % true loss on held-out days) |
| 05 | [Ship the verifier — enforce](05-ship-verifier-enforce.md) | ready-for-agent: numpy scorer in `detect_loop`, reject below 0.62 with a `wake.verifier_rejected` span + clip, `.npz` via host volume; **no shadow week** (Maz, 2026-10-01) |

01 is shippable now with fixture tests. 02 unblocks ~2 weeks after the
corpus starts accumulating on the NAS (needs the wake-clips receiver built
there first — `deploy/nas/loki-grafana/README.md` §"Wake-clip corpus").

**State 2026-08-30: the corpus is UNBLOCKED.** The 2000 ms-preroll fix is
confirmed live on the Pi (`RADIOBOX_WAKE_CLIP_PREROLL_MS=2000` in
`/etc/radiobox/wakeword.env`) and **325 clips have accumulated 2026-08-10 →
08-30** (21 days, ~15.5/day). Replaying all 325 at the production config
(hey_jarvis @ 0.72, no patience/VAD/speex) **reproduces 325/325 = 100 %** of
their own detections, median peak **0.977** (was 0.354), peak at a median
2000 ms into the clip with **0/325 peaking inside the old 600 ms window**.
The `reproduction_report` go/no-go gate is therefore PASSED — a knob sweep on
this corpus measures detector behaviour, not clip truncation.

A second blocker surfaced and was fixed the same day: every clip the NAS
receiver ever wrote landed `-rw------- root root`
(`tempfile.NamedTemporaryFile` creates at 0600, `os.replace` preserves it), so
the tar-over-ssh pull could not read any of them — the pre-08-09 clips only
worked because they had been hand-chmod'd. `receiver.py` now chmods to 0644
before the atomic replace, guarded by
`deploy/_lib/tests/test_wake_clips_receiver.py`; the backlog was chmod'd and
the container rebuilt.

**Labelling is DONE (same day).** `labels.csv` = 325 rows, **137 true / 188
false = 57.8 % false, 9.0 false wakes/day**; label_source 194 heuristic-agree,
122 agent (Gemini 3.7 Flash on the 131 disagreements), 9 human; human queue
empty. On the NAS at `wake-clips/labels-2026-08-30/` — a NEW dated directory,
with the Aug-9 486-clip `labels.csv` left untouched beside it.

The honest false rate is therefore **worse than the 44 % of June/August**, not
better. Most likely a better measurement rather than a real regression (the
old corpus was labelled partly on truncated audio), but either way nothing has
improved and the confidence dial still cannot fix it — plenty of the confirmed
false wakes fire at 0.90+.

Policy set 2026-08-30: a clip where the phrase is genuinely uttered while
quoting ("He's like, 'Hey, Jarvis…'") counts as **true_wake** — the definition
is "the phrase was uttered in the room", not "the speaker meant to address the
device". The verifier must accept these, so they must not become negatives.

Remaining before 03 can train: 03's independent `get_reference_clip_features`
defect (it only harvests frames scoring ≥ 0.5). 01's knob sweep is now
unblocked and has a valid corpus to sweep against.

**State 2026-08-09 (late):** Labels are DONE and final — 486 clips, 274
true / 212 false, human queue empty, on the NAS. Honest false rate **44 %
of fires (~7.9/day)**, statistically unchanged from June's 43 %: the box
never improved, the "14 %" was the span heuristic going blind to
media-speech dispatches.

But the detector-audio workstreams are **blocked on re-collection**. The
clips were saved with 600 ms of pre-detection preroll while OpenWakeWord
classifies a ~1.4 s window and fires *after* the phrase ends, so the wake
phrase is truncated: replaying the corpus at the production config
reproduces only 36 % of true fires and 3 % of false ones. That kills the
knob sweep (it would measure truncation) and verifier training (62 % of
positives yield no features; train/inference alignment differs). Evidence
and fix in [02](../archive/wake-false-activation-reduction/02-clip-corpus-labelling-and-eval.md); 03 re-triaged
blocked.

Fix shipped: `RADIOBOX_WAKE_CLIP_PREROLL_MS=2000`, a corpus-only preroll
sliced independently of the (unchanged) ASR preroll. **Needs a Pi deploy,
then ~2 weeks of re-accumulation.** The replay harness itself exists and is
tested (`tools/turn_audit/src/wake_replay.py`); run its
`reproduction_report` as the go/no-go gate before any future sweep.

Still actionable now, on the existing labels: the false-wake taxonomy sweep
(`.scratch/wake-corpus-workflows/02`) and orchestrator-side mitigation —
neither needs detector audio.

**State 2026-09-13 (triage sweep):** 02 is **done** (receiver, 2 s clip
preroll deployed, labels, replay harness, and the 2026-08-30 offline sweep —
results in 01). 01 is `ready-for-human`: one decision, ship
`RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD=0.5` (−59 % false wakes for 2.2 % true
loss) — **the knob is still OFF in prod** (`group_vars/all.yml`, Pi
`wakeword.env`). 03 is `ready-for-agent`: the re-collected corpus replays at
100 %, so verifier training is unblocked; exclude the 9 `human-queue/QUEUE.md`
clips until mazda calls them.

**State 2026-08-09 (evening, superseded):** 02's labelling side is DONE — corpus
labelled end-to-end (455 clips: 254 true / 201 false, 31-clip human queue,
all on the NAS beside the clips); honest false rate ≥41 % of fires, worse
than any span-only estimate. Next: replay harness + offline knob sweep
(02), then verifier training (03, now ready-for-agent).

**State 2026-08-09 (morning):** 01 plumbing deployed, knobs still OFF in group_vars.
02 is UNBLOCKED (486 clips on the NAS since 2026-07-11; 496 true/136 false
by span heuristic) and re-triaged ready-for-agent. Sequencing inverted:
02's labelling + replay harness comes first, 01's knobs get chosen from the
offline sweep (one live confirmation week instead of a week per knob), then
03's verifier trains on the same labels. Rates last two weeks: ~3.0
false/day (14 %) — better than June's 5.9/43 % but the auto-label
undercounts (noise-dispatch and retry-burst cases label TRUE; see 02
comments), the 05:00 cluster persists, and user experience remains
"several boops per hour" on bad days, occasionally self-triggering
voice-help.

Related: `.scratch/archive/openwakeword-late-fire-tuning/` (same detector, latency
angle — patience in 01 interacts with late-fire, see that issue before
tuning). `.scratch/wake-corpus-workflows/` (2026-08-09) records which parts
of this programme are worth multi-agent workflows (label adjudication,
false-wake taxonomy, the recurring retrain loop) and which decidedly are
not (knob sweep, the implementation tasks, the ship decision) — read it
before orchestrating any of this.
