## 1. Evidence (done 2026-11-01, on the M5 Ultra)

- [x] 1.1 Build the prod-corpus ASR eval (`radiobox-asr-eval`, `tools/turn_audit`); human-label the 100-clip holdout and the 206-clip dev review queue
- [x] 1.2 Measure medium.en / large-v3 / turbo × prompt variants, and non-whisper candidates, on all 805 labelled clips
- [x] 1.3 Measure large-v3 latency quiet and under a concurrent gemma decode (247/302, 281/345 ms p50/p95)

## 2. Implementation

- [x] 2.1 Fuzzy wake-prefix entry `thank you jarvis`, test first (`wake_phrase.rs`, `turn_decision_tests.rs`); mirrored in the eval scorer
- [x] 2.2 Model pins → `ggml-large-v3` in `mac_studios.yml`; sha256 checked against HuggingFace's LFS oid
- [x] 2.3 `deploy/asr-vocabulary.txt` → the evaluated `sentence4` prompt
- [x] 2.4 Dev parity: `make asr-server-dev`, `deploy/fusion/setup-host.sh`; download timeout 1800 s
- [x] 2.5 `make test-local` green

## 3. Gate and deploy (laptop)

- [x] 3.1 Laptop: download `ggml-large-v3.bin` to `~/.cache/radiobox/models/`, start `make asr-server-dev`
- [x] 3.2 `make test-all`; on a shape-coupling failure, prefer a deterministic pre-claim over prompt hardening (green 2026-11-01, no fixes needed)
- [x] 3.3 `make deploy-macstudio` from a clean workspace; confirm the plist names `ggml-large-v3` and the first transcript arrives — deployed 2026-11-01 19:26Z from the Studio; sha256 verified, plist + prompt confirmed, 6 eval clips reproduce the eval transcripts exactly (p50 287 ms)
- [ ] 3.4 Watch a few days of the nightly turn audit for asr-divergence and misroute counts; check "The World This Weekend" still resolves
- [ ] 3.5 Archive this change (diff `openspec/specs/` after archiving)
