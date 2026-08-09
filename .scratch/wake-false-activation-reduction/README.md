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
| 02 | [Clip-corpus labelling + evaluation](02-clip-corpus-labelling-and-eval.md) | Use the new wake-clip corpus (commit 95c71ec) to auto-label true/false wakes and evaluate thresholds, verifiers, and alternative engines offline |
| 03 | [Custom verifier training](03-custom-verifier-training.md) | Train OpenWakeWord's per-environment second-stage verifier on the labelled corpus; shadow-mode rollout, retraining loop |

01 is shippable now with fixture tests. 02 unblocks ~2 weeks after the
corpus starts accumulating on the NAS (needs the wake-clips receiver built
there first — `deploy/nas/loki-grafana/README.md` §"Wake-clip corpus").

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
and fix in [02](02-clip-corpus-labelling-and-eval.md); 03 re-triaged
blocked.

Fix shipped: `RADIOBOX_WAKE_CLIP_PREROLL_MS=2000`, a corpus-only preroll
sliced independently of the (unchanged) ASR preroll. **Needs a Pi deploy,
then ~2 weeks of re-accumulation.** The replay harness itself exists and is
tested (`tools/turn_audit/src/wake_replay.py`); run its
`reproduction_report` as the go/no-go gate before any future sweep.

Still actionable now, on the existing labels: the false-wake taxonomy sweep
(`.scratch/wake-corpus-workflows/02`) and orchestrator-side mitigation —
neither needs detector audio.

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

Related: `.scratch/openwakeword-late-fire-tuning/` (same detector, latency
angle — patience in 01 interacts with late-fire, see that issue before
tuning). `.scratch/wake-corpus-workflows/` (2026-08-09) records which parts
of this programme are worth multi-agent workflows (label adjudication,
false-wake taxonomy, the recurring retrain loop) and which decidedly are
not (knob sweep, the implementation tasks, the ship decision) — read it
before orchestrating any of this.
