## 1. Implementation

- [x] 1.1 Failing tests first (`satellite/tests/test_wakeword_vad_onset.py`): the onset latch, the tail still on `vad_threshold`, the config defaults/env, and window-1-only wiring
- [x] 1.2 `vad_endpointed_capture(onset_threshold=…)`; config knobs; `wake_turn` wiring (boundary relaxation keeps the shared threshold; tick-hold compares against the onset min)
- [x] 1.3 Satellite suite green; offline replay over 1,036 prod clips (`.scratch/family-voice-recognition-gap/01`)

## 2. Gate and deploy

- [x] 2.1 `make test-local`, then `make test-all` on the laptop (VM wakeword fixture legs) — green 2026-11-01 on the M5 Ultra Studio (first test-all run there: Fusion VM + dev ASR :8646; all VM legs pass, live-audio legs env-skipped)
- [x] 2.2 `make update-pi` from a clean workspace (Maz) — deployed 2026-11-01 21:56Z from the Studio main checkout (3f56a53d; all 8 images Studio-built and re-shipped; verify-pi 0 failed)
- [ ] 2.3 Live: a few of her commands; check `wake.capture` spans for `vad_no_speech_bailed` and `vad_speech_ms`
- [ ] 2.4 A week of turn audit: window-1 bail rate by pitch, and any early-endpoint cut-offs
- [ ] 2.5 Archive (diff `openspec/specs/` after archiving)
