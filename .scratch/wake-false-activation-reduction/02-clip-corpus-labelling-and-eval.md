# Clip-corpus auto-labelling + offline wake-model evaluation

Status: needs-info (re-triaged 2026-07-21) — blocked on ~2 weeks of clip accumulation + the NAS wake-clips receiver being deployed; re-triage once the corpus exists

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
