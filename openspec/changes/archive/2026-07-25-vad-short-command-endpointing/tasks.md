## 1. Offline replay (empirical, red state)

- [x] 1.1 Build `satellite/tools/replay_vad.py`: feeds each clip's
  post-preroll audio (skip `preroll_bytes`) through the real
  `vad_endpointed_capture`, chunked like the live capture loop, against
  caller-supplied VAD config. `--corpus-dir` / `RADIOBOX_CLIP_CORPUS_DIR`.
- [x] 1.2 Run against the 2026-07-24 corpus (30 clips, local scratchpad
  copy — never committed, per the corpus privacy posture) with production
  config defaults. Confirmed all 3 failing clips (`911ce25a`, `0b112f9a`,
  `4acf1229`) reproduce `no_speech_bailed=True, speech_ms=0` — matches the
  prod Loki evidence exactly.
- [x] 1.3 Per-chunk VAD probability trace investigation: established the
  root cause is the live capture VAD being cold-reset right at window 1's
  open, discarding recurrent state for any utterance already in progress
  across the preroll/capture boundary (measured: `0b112f9a`'s first 3
  post-wake chunks score 0.94/0.83/0.56 primed vs. 0.08/0.07/0.02 cold on
  the SAME audio) — NOT (as first hypothesised) simply "the threshold is
  too strict".

## 2. Fix (TDD)

- [x] 2.1 `satellite/src/wakeword.py`: `prime_vad_with_preroll(vad,
  preroll_slice)` — feeds preroll audio through the live `vad` instance
  before window 1 opens, no `vad.reset()` in between.
- [x] 2.2 `preroll_tail_has_speech(preroll_slice, *, threshold,
  boundary_ms)` — independent throwaway-VAD check (warm+reset convention,
  matching `run_loop`'s main `vad` construction) of whether the last
  `boundary_ms` of preroll is continuously VAD-positive. Used to relax
  window 1's `min_speech_ms` to 0 for that call only.
- [x] 2.3 New `Config` fields `vad_preroll_boundary_ms` (default 96,
  env `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS`) and `vad_prime_from_preroll`
  (default True, env `RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL`) — both
  escape-hatch knobs, not spec-pinned defaults.
- [x] 2.4 Wire both into `run_loop`'s window-1 driver; new `wake.capture`
  span attr `preroll_boundary_speech`.
- [x] 2.5 Re-run `replay_vad.py` (green state): `911ce25a` and `0b112f9a`
  now `speech_seen=True`; `4acf1229` still bails (investigated — see
  proposal's "What doesn't fix 4acf1229" — a whole-preroll evidence rule
  loose enough to admit it is also loose enough to admit false-wake clip
  `613149f3`, which has a stronger/longer preroll speech run; rejected).
- [x] 2.6 Full corpus replay (all 30 clips): false-wake corpus (6 clips)
  0/6 regression (verified: zero post-wake VAD-positive chunks in every
  one, so the relaxed gate has nothing to latch onto regardless of
  `boundary_speech`). Contrast/already-passing real-command clips (13)
  unaffected or improved. Bare-wake-only clips (5): 2 flip to dispatch
  (`eb87a8c3`, `cdbef4f0`), 3 unaffected (`9b6bf646`, `74907a9e`,
  `edf8a90e` — zero post-wake VAD-positive chunks even primed). Numbers
  recorded in `proposal.md`'s before/after table.

## 3. Double no-speech bail speaks a cue

- [x] 3.1 `play_didnt_catch_that()` — mirrors `play_late_boop`'s failure
  tolerance (missing manifest entry → WARN once, never crash;
  fire-and-forget background thread when present).
- [x] 3.2 Wired into `_run_second_window`'s terminal give-up branch,
  before the existing `/listening/cancel`.
- [x] 3.3 Confirmed `sounds/canned/i-didnt-catch-that.wav` and its
  manifest entry (`[timers_fixed]`) already exist, committed and baked —
  no new baking or manifest change needed. This is the first live call
  site to read it (previously orphaned since the 2026-05-10 voice-timers
  Gemma-tool-dispatch cutover retired the pre-parser reject path that
  originally used it).
- [x] 3.4 Fixture-mode silence verified by construction: the second window
  (and therefore this branch) is never opened in `fixture` input mode —
  `decide_after_first_window` returns `NOTHING` directly for fixture-mode
  no-speech, never `OPEN_SECOND_WINDOW`.

## 4. Tests

- [x] 4.1 `satellite/tests/test_wakeword_preroll_boundary.py`:
  `preroll_tail_has_speech` (tone-reaches-boundary=True, silence-at-
  boundary=False — the `4acf1229` shape, all-silence=False — the
  false-wake shape, boundary_ms<=0 disables, empty/short preroll=False),
  `prime_vad_with_preroll` (primed > cold on the same trailing audio,
  no-op on empty preroll, swallows VAD errors with a WARN), `load_config`
  defaults + env overrides for both new knobs, `run_loop` integration
  (min_speech_ms=0 passed when boundary speech present / configured value
  passed when absent; priming skipped when the knob is off),
  `play_didnt_catch_that` (WARN when asset missing, background dispatch
  when present), double-bail integration (cue fires exactly once on a
  genuine double bail, never on a normal single-window dispatch).
- [x] 4.2 No new `satellite/src/*.py` module added (only `wakeword.py`
  edited) — the `py-modules` packaging-manifest guard test
  (`test_packaging_manifest.py`) does not need updating. `replay_vad.py`
  lives under `satellite/tools/`, outside the packaged `src/` tree.
- [x] 4.3 `cd satellite && uv run pytest tests/ -q` — 240 tests green
  (17 new + 223 pre-existing, no regressions).

## 5. OpenSpec change

- [x] 5.1 `proposal.md` — Why (Loki + corpus evidence), the two-mechanism
  decision, the full before/after replay table, the honest "what doesn't
  fix 4acf1229" investigation, and the double-bail spoken-cue decision.
- [x] 5.2 `specs/wake-word-loop/spec.md` delta — MODIFIED "Wake event
  triggers a VAD-endpointed capture" (new mechanism + 2 new scenarios) and
  "Late-boop cue and boop-then-listen second window" (double-bail spoken
  cue replacing the silent-return text + updated scenario).
- [x] 5.3 `openspec validate vad-short-command-endpointing --strict`.

## 6. Verify

- [x] 6.1 `cd satellite && uv run pytest tests/ -q` (repeat, final) — 240
  passed.
- [x] 6.2 `make test-local > <scratchpad>/test-local-02.txt 2>&1; echo
  "exit=$?"` — exit=0, full local gate (Rust workspace, resolver vitest,
  satellite pytest 240, deploy/_lib python 133, xvf_flash gate 7) all
  green.
- [x] 6.3 `make test-all` (local + Fusion VM) — not run in this session
  (agent turn scope, no live Fusion VM reachable from here). Not a
  per-change blocker: the scratch-loop runs `test-all` as its own final
  gate before landing/deploying, downstream of this task. — Done 2026-07-25 (end-of-loop gate): make test-all green — local leg + VM e2e make-exit=0.

## 7. Critic review follow-ups

- [x] 7.1 (Blocker) The 2 flipping bare-wake clips' downstream orchestrator
  path was hand-waved ("most likely speaks some form of error"). Traced
  precisely instead: `short_circuit_empty_turn`
  (`crates/radiobox-orchestrator/src/http/listen/mod.rs:45-96`, reached via
  the `StrippedEmpty` branch at `:275-293`) plays exactly one boop via
  `/play-canned/boop` and ends the turn — same cue as today, but
  orchestrator-round-tripped (added ASR-round-trip latency before the boop
  plays) instead of local-and-immediate, and critically the after-boop
  second window (and the new double-bail spoken cue, which only fires from
  that window's give-up branch) is never reached. Investigated option (a)
  first (scope the relaxed-gate acceptance to require >= N ms of window-1
  speech): rejected on replay evidence — the 3 target clips' window-1
  `speech_ms` (`911ce25a`=32, `0b112f9a`=96) are EXACT ties with the 2
  flipping bare-wake clips' (`cdbef4f0`=32, `eb87a8c3`=96), so no threshold
  separates them. Went with option (b): precise disclosure in
  `proposal.md` (new "Rejected mitigation" + "What actually happens"
  paragraphs, replacing the hand-wave) and a new spec-delta scenario ("A
  wake-word-only utterance whose trailing decay crosses the boundary also
  dispatches, ending the turn without a second window").
- [x] 7.2 (Should-fix 1) Added
  `test_window1_priming_invoked_when_enabled` — the positive-path mirror
  of the existing disabled-case test; without it an inverted/dead
  condition in the driver would still have passed the file.
- [x] 7.3 (Should-fix 2) `preroll_tail_has_speech` now accepts an optional
  `probe_vad` parameter; `run_loop` constructs one loop-lifetime
  `boundary_probe_vad` (warmed once, `.reset()` — not reconstructed —
  before each wake event) instead of a fresh `SileroVoiceActivityDetector`
  (new ONNX session) per wake. Added
  `test_preroll_tail_has_speech_reuses_supplied_probe_vad` (asserts zero
  constructor calls, exactly one `.reset()` call). Documented the removed
  per-wake cost in `proposal.md`'s Latency bullet.
- [x] 7.4 (Should-fix 3) Both mechanisms scoped behind `if cfg.input_mode
  == "alsa":` in the driver — fixture mode's `preroll_boundary_speech`
  stays `False` and `window1_min_speech_ms` stays `cfg.vad_min_speech_ms`
  unconditionally, regardless of incidental fixture-WAV content flowing
  through the same `PrerollBuffer.append` call. Added
  `test_fixture_mode_never_invokes_preroll_boundary_check_or_priming`
  (asserts both new functions are never called in fixture mode) and a
  matching spec-delta scenario. Went with alsa-only scoping (the
  recommended option) — it did not break any existing test.
- [x] 7.5 (Should-fix 4) `proposal.md` Impact section: added a "Rollback"
  bullet spelling out the combined recipe (BOTH
  `RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL=false` AND
  `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS=0` needed for a full revert to
  today's behaviour) and warning that setting only one is a partial,
  unverified combination. `replay_vad.py`'s `--preroll-bytes` argument now
  carries a comment cross-referencing it to `DEFAULT_PREROLL_MS=600` in
  `wakeword.py` (clip-format constant vs. live-config default — they can
  drift independently if the live default ever changes).
- [x] 7.6 Re-ran `uv run pytest tests/ -q` (243 passed, +3 from the new
  should-fix tests), the full corpus replay (unchanged results — the
  should-fix changes are refactors/scoping, not behaviour changes for the
  alsa-mode clips the corpus consists of), `make test-local` (exit 0), and
  `openspec validate vad-short-command-endpointing --strict` (clean).
