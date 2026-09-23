# Satellite capture window closes at the pause after the wake phrase — real commands arrive truncated

Status: needs-info (measurement blocked 2026-09-22 — see Comments) — was: ready-for-agent (decided 2026-09-22, Maz: **option (a) as a measured sweep**; the loop runs the sweep and reports, Maz picks the value) — was: ready-for-human — design call needed before any code: (a) a longer post-wake no-speech grace for window 1 only vs (b) semantic endpointing (needs streaming ASR, not available), vs (c) accept and route to a re-prompt. Recommend (a) as a measured sweep: replay the NAS wake-clip corpus with `RADIOBOX_VAD_NO_SPEECH_MS` (window 1) at 500 / 800 / 1200 and count vad-bail vs added latency on true commands, then pick. Loop-able once the value is chosen.
Reported: 2026-09-20
Reporter: Maz + Claude (hoisted from `.scratch/m5-ultra-studio-upgrade/01`, "Not fixed by hardware")

## Symptom

The nightly turn audit (2026-08-10 → 2026-09-12, 698 turns) classified **33 turns
as `failure:vad-bail`**: both capture windows bailed on no-speech, yet the
large-v3 ground truth on the clip shows real speech. Example from the audit:
"put oatmeal on the shopping list" reached prod ASR as "jarvis" — the user
paused after the wake phrase, `vad_no_speech_ms` (500 ms, `satellite/src/config.py`
`DEFAULT_VAD_NO_SPEECH_MS`) expired, and the window closed before the command.

## What exists already

- `voice-reliability/02-vad-short-command-endpointing` (shipped) tuned the
  *start* of speech (`DEFAULT_VAD_MIN_SPEECH_MS`, the preroll-boundary relaxed
  gate) so short imperatives are not cut short. It did not touch the
  *no-speech bail* that fires when the user has not started yet.
- Window 2 (the late-boop retry) exists but bails the same way.
- The 2 s preroll clip corpus on the NAS (`wake-clips/`, replayable at 100 %
  since `RADIOBOX_WAKE_CLIP_PREROLL_MS=2000`) is the offline surface for a sweep.

## Why hardware does not fix it

The gap is on the Pi, between wake and first speech frame; ASR speed on the
Studio is irrelevant. The M5 note flagged it as worth doing regardless.

## Open questions for the human

1. Is a longer window-1 grace acceptable latency-wise? Every *false* wake
   (~3.7/day after VAD 0.5) then also holds the mic longer before bailing.
2. Should the grace apply to window 1 only (window 2 already follows a boop
   the user heard)?
3. What is the target: halve vad-bail (33 → ~16/month) at ≤ +300 ms p50 on
   true commands?

## Comments

- 2026-09-22 (Maz, via Claude, batch triage): **decision — option (a), sweep first, window 1 only.** Loop task: replay the NAS 2 s-preroll wake-clip corpus (the one `wake_replay` reproduces at 100 %; mount it as for `wake-false-activation-reduction/03`) through the satellite capture path with `RADIOBOX_VAD_NO_SPEECH_MS` at 500 (baseline), 800 and 1200 for window 1 only, and report per value: vad-bail count on labelled-true clips, added end-of-capture latency p50/p95 on true commands, and extra mic-hold on labelled-false clips. Write the table into this file's Comments and relabel `ready-for-human`; Maz picks the value against the target in open question 3 (halve vad-bail at ≤ +300 ms p50). If the offline replay cannot drive the VAD window (audio path not replayable), say so and stop rather than approximating. Shipping the chosen value is a second, trivially loop-able iteration.

- 2026-09-22 (scratch-loop, two independent measurers + reconciler): **measurement blocked — ok=false.**

  The offline replay cannot run the window-1 no-speech bail at 800 or 1200 ms. The corpus does not contain the audio those settings would listen to. Following the decision's rule, I stopped here and did not approximate.

  Why:
  1. What a clip holds. In satellite/src/wake_turn.py (around lines 204-219), clip_spool.save_async(preroll=<2 s clip preroll>, captured=captured, ...) saves the 2 s preroll plus only the frames that window 1 actually captured. In satellite/src/vad_capture.py (around lines 221-269), vad_endpointed_capture appends each frame to `captured` before it runs VAD, and returns as soon as chunks_seen >= no_speech_chunks while speech_seen is still false. So on a bailed wake, the clip ends at the 500 ms bail point.
  2. Measured on the NAS corpus (read-only). File sizes of 477 clips from date=2026-08-1*, 2026-08-2* and 2026-09-0* show a clear mode at 2.6 s (214 clips), with 2.4-2.7 s covering 257 of 477. That is 2.0 s preroll plus about 0.5-0.6 s of window 1, which is the bail cut. I checked the WAV header on one clip: 16 kHz, mono, 16-bit, so the size-to-duration conversion holds.
  3. Which clips could change. The no-speech check only applies while speech_seen is false. A clip that latched speech before 500 ms runs identically at 800 and 1200 ms. The only clips a longer grace could change are the bailed ones, and those are exactly the clips cut at 500 ms. If they were replayed at 800 or 1200 ms, the frame iterator would run out (StopIteration) about 300-700 ms before the new deadline. The result would be an end-of-stream return, not a bail or a speech onset. None of the three numbers (vad-bail on true clips, added latency p50/p95, extra mic-hold on false clips) can be computed without making up the missing audio.
  4. Other sources don't help. wake_replay.py replays only the OpenWakeWord detector. Window-2 audio is never saved. The turn-audit notes also say clips are "preroll + first capture window only".

  What would unblock it: record audio past the window-1 bail, for example a post-bail tail of 1.5 s or more in the clip, or saving the window-2 audio too. That is a satellite code change plus a Pi deploy, then a few weeks of new clips before the sweep can run. The other route is a live A/B on the device with the env var set per window. Either is a new decision for Maz.
  ---
  The offline replay cannot drive window 1 at 800 or 1200 ms. The corpus does not contain the audio that decides the outcome. Each NAS wake clip is `preroll.slice_from(wake_detect_ns - 2000 ms)` plus window 1's `captured` frames (satellite/src/wake_turn.py:208-219). `vad_endpointed_capture` (satellite/src/vad_capture.py:271-272) returns `captured` at the no-speech bail, when `chunks_seen >= no_speech_chunks`. So every clip that bailed ends 500 ms after capture opened. A replay at 800 or 1200 ms needs another 300 to 700 ms of mic audio after that point, and it was never saved. Window-2 audio is not saved either.

  The clips that did not bail are unaffected. Once `speech_seen` latches, the bail check never runs, so raising `no_speech_ms` changes nothing for them. That means the whole difference between 500, 800 and 1200 sits in audio that does not exist. The file sizes confirm this: the bail-point cluster (about 560 ms of audio after detection) holds 24 labelled-true and 117 labelled-false clips, and they all stop exactly at the bail. Padding them with silence or guessing where speech starts would be the approximation the decision forbids, so I stopped there.

  To unblock it, the clip spool needs to keep recording after the bail (for example, window 1 plus at least 1200 ms, or window-2 audio too), then about two weeks of clips have to build up before this sweep can be re-run. That is a satellite code change and a Pi deploy, which is Maz's call.
