## 1. Implementation

- [x] 1.1 Default `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` 800 + inventory + wakeword.env.j2 line (no default filter)
- [x] 1.2 Wake clip tail: 1500 ms past window 1 via ClipSpool.tee_frames; window-1 end in ICMT
- [x] 1.3 Tail stays continuous across the per-turn capture flush (flushed audio fed to the pending tail in order)
- [x] 1.4 turn_audit consumers (ground truth, ASR eval trim_wav, wake replay) cut clips at `window1_end_samples`; shared fixture pinned by the satellite writer
- [x] 1.5 Satellite + deploy-guard + turn_audit tests (default, env read, patience unchanged, tail, flush continuity, dispatch/window-2 run before the clip write by call order; mutation-checked)

## 2. Verify (human)

- [ ] 2.1 After Pi deploy: `/health` reports `vad_no_speech_ms: 800`
- [ ] 2.2 New NAS clips ~1.5 s longer and carry `window1_end_samples`
- [ ] 2.3 Compare vad-bail rate with the step-0 baseline over 2 weeks. Use the
      `wake.capture` span `vad_no_speech_bailed` rate (clip-shape independent);
      if comparing turn-audit `failure:vad-bail` counts, only with a
      turn_audit that cuts tail-bearing clips at window 1 (this change) so
      old and new clips are judged on the same audio
