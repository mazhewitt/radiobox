# Satellite: turn_policy is a thin slice of the real policy; config has four layers and import-time env reads

Status: ready-for-agent (2026-09-27 — S8 knob layers is the next seam; 7 seams landed via workflow, one commit each: S1 shared tests/conftest.py 6da0d03af8a5; S2 one play_cue + cue_available 0add4d2b47eb; S3 warm-up flag from Config + single manifest parse 7618a9db8ac8; S4 first-window policy takes raw facts 9edd32594b0d; S5 plan_second_window a89b91b227ed; S6 follow-up rules pure + one per-turn cleanup dedc5e1b37c8; S7 follow_up_step + injected wake WAV source 48c08c9125c3. None escalated. make test-local GREEN (EXIT=0, no load flakes). `make test-all` EXIT=0 2026-09-27 (deploy-vm + full VM e2e). Next: S8 knob layers, see the last Comment) — was: ready-for-agent (greenlit 2026-09-27, Maz — §1, §2 (warm-up dual flag + single manifest load only), §4, §5 run as a workflow, one seam per commit; §3 template defaults and the device/dir constants in §2 await a separate decision) — was: ready-for-human (triaged 2026-09-13)
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high (the project's flagship deep module owns less than it claims)

## 1. Decision logic still living in the drivers

`turn_policy.py` (151 lines, 2 functions) decides only dispatch/second-window/
give-up + tick/ack flags. Branches of the same decision tree hand-inlined
elsewhere:
- `wake_turn.py:225` — `relaxed_gate_only = preroll_boundary_speech and
  speech_ms < cfg.vad_min_speech_ms`: policy computed in the driver and passed
  in pre-digested, so `test_turn_policy.py` can never exercise the threshold.
- `wake_turn.py:150` — window1 min-speech zeroing + the `input_mode=="alsa"`
  gate on the boundary/priming mechanism.
- `windows.py:158-172` — second-window sizing and boop/gate-wait/drain
  sequencing (long tuning rationale in comments, no pure function).
- `windows.py:330-400` — the entire follow-up window state machine interleaved
  with `requests` calls.
- `dispatch.py:135` — `_declines_reprompt` (the one-hop rule) in the I/O module.
- `detect_loop.py:160-190` — arm-supersession + reprompt-vs-clarification.
- `follow_up.py:70-100` — signal precedence/validity rules.

The tell: 13 of 25 test files drive `run_loop` end-to-end (~5,300 lines of
loop-driving tests) vs 228 lines against turn_policy. The deep module isn't
where the behaviour is. Also `turn_policy.py:13-16` names `wakeword.py` as the
driver — stale since run_loop moved to `detect_loop.py` (one-line doc fix, but
it's the file held up as the model of good design). And
`dispatch._execute_dispatch` (205-260) claims to "only enact" yet branches on
`cfg.input_mode == "fixture"`, reads WAVs from disk, and re-implements
`_dispatch_and_arm` inline — mode is a hidden second input to TurnAction.

**Direction:** widen the fact set (raw speech_ms/min_speech_ms, window sizing,
follow-up outcome) so drivers pass facts not decisions; add a third pure
function for the follow-up window step; make sync-vs-async dispatch a caller-
injected function.

## 2. Config: ten settings bypass Config and are read at import time

`audio_playback.py:21,34`, `chime.py:29-43`, `canned.py:21`,
`wakeword.py:35,57`, `wake_clips.py:182-190` — ACK_DEVICE, AUDIO_OUT,
CHIME_*, WARMUP_*, CANNED_DIR are module-level constants. `warmup_enabled`
exists in BOTH `Config` (config.py:135) and `chime.WARMUP_ENABLED`, parsed
from the same env var by two parsers. Result: `test_wakeword_warmup.py` needs
68 `monkeypatch.setattr` calls for a 148-line module. `canned.py` parses
manifest.toml twice at import into two parallel views and swallows failures
with `except (FileNotFoundError, Exception): return {}`.

**Direction:** fold into Config (or a small AudioConfig) and pass it; one
manifest load with two views.

## 3. Four-layer knob definitions (the asr_timeout_ms failure mode, unfixed for ~15 knobs)

Every wakeword knob is defined in code defaults (`config.py`),
`wakeword.env.j2` `| default(...)`, `group_vars/all.yml`, and host_vars — and
they already disagree (confidence: 0.5 / 0.5 / 0.72). `group_vars/all.yml`
carries a written post-mortem of exactly this ("diverged four ways…") fixed for
one variable only.

**Direction:** drop `| default(...)` from `wakeword.env.j2` so group_vars is
the single authority for anything Ansible renders.

## 4. Test-infrastructure debt

No `conftest.py`: 13 test files each re-implement a fake wake model; ~20 build
their own Config; no autouse reset for the module-level mutable globals
(`ack._pending_ack_timer`, `follow_up._pending_follow_up`,
`audio_playback._active_epoch`, `chime._chime_*`, `warmup._warmup_*`,
`capture._capture_queue`) — cross-test leakage guarded only by convention.
Plus six copies of the `try: from span import X / except ImportError:
from src.span import X` shim, and the hand-maintained `py-modules` list in
pyproject (guard test exists, but the flat-module layout is what forces both).

**Direction:** conftest with cfg factory + fake model + autouse reset; make
src/ a real package to kill the shims and the manifest.

## 5. canned.py cue triplication

`play_canned_by_id` / `play_late_boop` / `play_didnt_catch_that` are the same
15 lines three times with per-cue `_MISSING_WARNED` globals; `ack.play_tick`
is a fourth variant with volume scaling. Only boop has an `available()` probe,
so policy can gate on one missing asset but not others.
**Direction:** one `play_cue(phrase_id, *, volume_db=0)` + `cue_available()`.

## Comments

- 2026-09-27 (Claude, re-verification against HEAD 5ccc7d8f): **still valid; the satellite has not changed since Aug 30** (`git diff 1ce73f7b..HEAD -- satellite/` = 3 comment-only lines; `satellite/tests` untouched). Where a line number below differs from the note, the note was wrong when written — nothing drifted.
  - **§1 holds.** `turn_policy.py` 151 lines, 2 pure fns (`decide_after_first_window` :95, `decide_after_second_window` :139); docstring :14-15 still names `run_loop` in `wakeword.py` — the real callers are `wake_turn.py:258` and `windows.py:191`. Inline policy located: `relaxed_gate_only` **wake_turn.py:250**; alsa gate + min-speech zeroing **wake_turn.py:152-167**; boop/gate-wait/drain **windows.py:122-134**, second-window sizing **:137-150**; follow-up state machine **windows.py:265-346** (file is 346 lines — the note's 330-400 ran past EOF); `_declines_reprompt` **dispatch.py:134**; arm supersession **detect_loop.py:122-162**; signal precedence **follow_up.py:55-82**. `_execute_dispatch` (dispatch.py:201-261) still branches on `input_mode == "fixture"` at :228 and re-implements `_dispatch_and_arm` at :234-240. Test balance: **13 of 24** test files call `detect_loop.run_loop`, **5,520 lines**, vs `test_turn_policy.py` 228 lines / 15 tests.
  - **New inline policy not in the note:** `wake_turn.py:236-243` recomputes `on_no_speech_path` (duplicating the policy's own bail test); `windows.py:345` has another `input_mode == "alsa"` branch (alongside wake_turn.py:86/:153 and dispatch.py:228); `reprompt` is a mode flag inside `_run_second_window` changing cue, gate-wait (:122-127) and `allow_reprompt` (:214) without going through `turn_policy`; per-turn cleanup (model/AEC/streak reset + queue flush) is duplicated at `detect_loop.py:166-171` and `:243-254` while the comment at :239 claims it was consolidated.
  - **§2 partly wrong on "import-time".** Genuinely module-level: **9 reads in 3 modules** (`canned.py:21`; `audio_playback.py:21,34`; `chime.py:29,30,33,39,42,43`). `wake_clips.py:182-190` is inside `from_env()` and `wakeword.py:35,57` inside `main()` — run-time, but still bypassing Config. Dual `warmup_enabled` holds (`config.py:158/277` vs `chime.py:39`, used at chime.py:138/243 and chime_control.py:35) and **is live in prod**: `group_vars/pi.yml:125` sets `warmup_enabled: true` (an agent pass claimed warm-up is off everywhere — falsified against pi.yml). Exactly **68** `monkeypatch.setattr` in `test_wakeword_warmup.py`. manifest.toml parsed twice at import (`canned.py:57`, `:84`); `except (FileNotFoundError, Exception): return {}` at :71.
  - **§3 holds and a second knob has diverged.** `wakeword.env.j2` (roles/env_rendering) has **24** `| default(`. Confidence: config.py 0.5 / template 0.5 / group_vars 0.72 / host_vars unset. **Detector VAD: config.py:173 `0.0` / template `default('0')` / group_vars/all.yml:131 `"0.5"` (the 2026-09-20 change) / host_vars unset.**
  - **§4 mostly holds; "no autouse reset" too strong.** No `conftest.py`; 13 files define a fake `predict`; 18 files call `Config(` directly (8 with their own `_cfg` helper). Six files have per-file autouse resets (ack timer, capture queue, active epoch ×2, warmup, health); **`follow_up._pending_follow_up` and `chime._chime_*` have none anywhere.** 6 import shims (3 `span`, 3 `turn_policy`) in dispatch.py, wake_turn.py, windows.py. py-modules list (20 entries) + guard `test_packaging_manifest.py` hold.
  - **§5 mostly holds.** Three same-shape play fns (`canned.py:87-107`, `:120-145`, `:160-186`); only **two** warn-once globals (`_BOOP_MISSING_WARNED`, `_DIDNT_CATCH_THAT_MISSING_WARNED`; `play_canned_by_id` just returns False); `ack.play_tick` (ack.py:92-109) a fourth variant; only boop has `late_boop_available` (:148). A third warn-once global lives in `warmup.py:31`.

- 2026-09-27 (Maz, via Claude): **decision — GO for §1, §2 (part), §4, §5, run as a sequential workflow ahead of 08.** Scope per seam: (S1) `tests/conftest.py` with a `cfg` factory, a fake wake model fixture and an autouse reset of every module-level mutable global, absorbing the six per-file autouse resets; (S2) one `play_cue(phrase_id, *, volume_db=0)` + `cue_available(phrase_id)` in `canned.py`, the three play fns and `ack.play_tick` become thin callers, one warn-once map; (S3) drop `chime.WARMUP_ENABLED` in favour of `cfg.warmup_enabled` (the live dual flag on the Pi) and load `manifest.toml` once; (S4) `turn_policy` takes raw facts for the first window (`speech_ms`, `vad_min_speech_ms`, `preroll_boundary_speech`, `input_mode`) and decides `relaxed_gate_only` / `on_no_speech_path` / window-1 min-speech zeroing — plus the stale driver name in `turn_policy.py:14-15` and `test_turn_policy.py:14`; (S5) `plan_second_window(...)` pure function for `windows.py:122-150` sizing + reprompt cue/gate-wait + `allow_reprompt`; (S6) `_declines_reprompt`, `parse_follow_up_signal` precedence and the `detect_loop.py:122-162` arm-supersession rule as pure functions, and the duplicated per-turn cleanup at `detect_loop.py:166-171` / `:243-254` collapsed; (S7) the follow-up window state machine (`windows.py:265-346`) as a pure step function with `requests`/dispatch injected. Rules as for 05: no behaviour change; the 13 `run_loop`-driving test files are the regression oracle and their assertions are not edited (fixture plumbing may move to conftest); table tests + mutation check per seam; `uv run pytest tests/ -q` green per commit; `make test-local` once at the end of the programme; `make test-all` at the final gate. **Out of scope until decided:** §3 (drop `| default(...)` from `wakeword.env.j2`) and moving `ACK_DEVICE` / `AUDIO_OUT` / `CHIME_DIR` / `CANNED_DIR` into Config.

- 2026-09-27 (Claude, seam S1 landed): `satellite/tests/conftest.py` adds `make_cfg` fixture / `build_cfg(**overrides)` (baseline = the 10 required Config fields every file hand-rolled), a `fake_wake_model` fixture (`FakeWakeModel(confidences, default=0.0)`), and an autouse `_reset_module_globals` that resets every module-level mutable in `src/*.py` before and after each test (ack timer/fire_ts/turn_id, audio_playback epoch + result handles, canned warn-once flags, capture queue + `_aec_residual`, all `chime._chime_*`, `follow_up._pending_follow_up` + `_current_listen_token`, health liveness, warmup handle + warn-once). The six per-file autouse resets are deleted; 25 hand-rolled `Config(...)` constructions across 16 files now go through `build_cfg` (kept only their non-baseline kwargs). No assertions edited. `tests/test_conftest_hygiene.py` proves the reset (test A pollutes `follow_up._pending_follow_up` / `chime._chime_process` / `chime._chime_sd_active`, test B sees them reset). `uv run pytest tests/ -q`: 255 → 259 passed; size gate green. Mutation: commenting out the `_pending_follow_up` reset line turned the hygiene test red; restored byte-identically, green. Nuance: capture_flush/health resets used to *restore the pre-test value* afterwards; conftest resets to the pristine value instead (suite green). **Deferred:** migrating the 13 files' hand-rolled `_OneShotWakeModel`-style fakes to `fake_wake_model` (none were one-line swaps — several are class-level lambdas in `monkeypatch.setattr(detect_loop, "Model", ...)`); `test_span_propagation.py` (unittest + sys.path shim) still builds `Config` directly; module-load data (`canned._CANNED_BY_ID`, `_CANNED_PHRASES`) is not reset — tests mutate it only via `monkeypatch`.

### 2026-09-27 — S2 landed: one `play_cue` + `cue_available` in canned.py

- `canned.play_cue(phrase_id, *, volume_db=None, request_epoch=None, warn_if_missing=True, thread_name=None) -> bool` and `cue_available(phrase_id)` replace the three same-shape bodies; `play_canned_by_id` / `play_late_boop` / `play_didnt_catch_that` / `late_boop_available` are thin wrappers. `_BOOP_MISSING_WARNED` + `_DIDNT_CATCH_THAT_MISSING_WARNED` → one `_CUE_MISSING_WARNED` set keyed by phrase id (bespoke WARN texts preserved in `_CUE_MISSING_MESSAGES`).
- `ack.play_tick` now calls `canned.play_cue("tick", volume_db=...)`; the dB-scaling player moved to `canned._play_cue_scaled_blocking` and `ack._play_tick_blocking` is an alias of it (log text `tick.playback_failed` unchanged via `path.stem`).
- Deviation from spec signature: `volume_db` defaults to `None`, not `0.0`, because the oracle pins the tick thread target to the scaled player even at 0 dB while boop/didnt-catch go straight to `_play_wav_blocking` without the try/except. `warn_if_missing` / `request_epoch` / `thread_name` knobs keep canned-by-id and tick silent-on-missing, result tracking, and thread names byte-identical.
- Oracle edits are plumbing only: dropped the two now-nonexistent flag `setattr`s in test_wakeword_boop.py / test_wakeword_preroll_boundary.py (conftest autouse reset clears the map).
- Tests: new tests/test_canned_cue.py (13 cases); satellite suite 272 passed; size gate green. Mutation: warn-once made always-warn → `test_unknown_id_returns_false_and_warns_once` RED; restored byte-identically → green.

- 2026-09-27 (S3 landed): `chime.WARMUP_ENABLED` removed; the chime backends (`_play_chime_via_sounddevice`/`_aplay`, `chime_control._play_chime_via_pwplay`, `play_chime_blocking`) take keyword `warmup_enabled` (default False = the old unset-env value) and `http_server` passes `cfg.warmup_enabled` — same truthy set `{1,true,yes,on}` as the old chime parse, so prod (`warmup_enabled: true`) is unchanged. `canned._load_manifest_views` parses manifest.toml once into `_CANNED_PHRASES` + `_CANNED_BY_ID`; `except` narrowed to FileNotFoundError / OSError / UnicodeDecodeError / TOMLDecodeError (UnicodeDecodeError+OSError kept on purpose: tomllib raises UnicodeDecodeError, not TOMLDecodeError, on non-UTF-8 bytes, and dropping either would crash import where it used to fall back). Tests: new tests/test_warmup_flag_and_manifest.py (14); warmup/chime test plumbing only (cfg factory, `fake_play(**kwargs)`); satellite suite 286 passed; size gate green. Mutation: forcing the flag off in all three backends + http_server reds 5 tests (4 new + test_chime_aplay_backend_plays_lead_in_when_enabled); restored. Deferred: none (WARMUP_LEAD_IN_MS/DBFS and dir/device env constants intentionally untouched).

- 2026-09-27 (S4 landed): `FirstWindowFacts` now takes raw `speech_ms` / `vad_min_speech_ms` / `preroll_boundary_speech` (plus existing `input_mode`); `relaxed_gate_only` and `on_no_speech_path` are derived properties, and new pure `preroll_boundary_applies(input_mode)` (alsa-only) + `window1_min_speech_ms(...)` own the boundary gate and window-1 zeroing. `wake_turn.py` builds the facts once and uses them for the log lines and `decide_after_first_window`. Stale "run_loop in wakeword.py" docstrings fixed (turn_policy.py, test_turn_policy.py). Oracle: `_first` helper in test_turn_policy.py maps its `relaxed_gate_only` kwarg to raw facts (plumbing; assertions unchanged). Tests: 16 new rows (12-row boundary x speech_ms {249,250,251} x alsa/fixture table + 4 no-speech-path rows); suite 302 passed; size gate green. Mutation: `<` → `>=` in `relaxed_gate_only` reds 4 table rows; restored, green. Note: the table adds rows for boundary=True in fixture mode, which the driver can't produce (probe only runs in alsa); the policy gates on alsa so they come out non-relaxed. Deferred: none.

- 2026-09-27 (S5 landed): `turn_policy.plan_second_window(SecondWindowPlanFacts) -> SecondWindowPlan` owns the second-window decisions formerly inline in `windows._run_second_window`: warm-up gate wait + late-boop cue (skipped when `reprompt`), 250 ms drain (`SECOND_WINDOW_DRAIN_MS`), patience `max(vad_no_speech_ms, second_window_no_speech_ms)`, `max_frames` sizing (tuning rationale comments moved with it), and `allow_reprompt = not reprompt`. `reprompt` is now an input fact; windows.py enacts the plan in the same order (gate wait still only queries `warmup_gate_wait_ns()` when the plan asks, so no extra I/O on reprompt turns). Tests: 8-row table (reprompt x patience-dominance/floor-division/zero-budget) in test_turn_policy.py; suite 302 -> 310 passed; size gate green. Mutation: swapping the reprompt/non-reprompt cue reds 16 tests (table rows + run_loop oracles e.g. test_run_loop_cold_turn_defers_late_boop_until_gate_open); restored, green. Deferred: none.

- 2026-09-27 (S6 landed): follow-up rules are pure in `turn_policy.py` — `choose_follow_up_signal` (reprompt-before-clarification precedence + positive-int window validity; `follow_up.parse_follow_up_signal` keeps parsing), `declines_reprompt` (one-hop; `dispatch._declines_reprompt` keeps only the `is_reprompt` derivation + log line), `decide_pending_arm` → `ArmAction` (supersession beats expiry, expired dropped silently, kind picks window; `detect_loop` enacts, still evaluating supersession/clock lazily in the old order). Per-turn cleanup collapsed into `detect_loop._per_turn_cleanup(model)` (model reset → AEC residual reset → queue flush) called from both exits; the stale "consolidated" comment replaced. Tests: new `tests/test_follow_up_policy.py` (23 table rows); full satellite suite 333 passed; run_loop tests untouched. Mutation: each of the three pure functions and the helper's flush broken in turn → suite red (1–2 failures each), restored byte-identical → green. Deferred: nothing.

- 2026-09-27 (S7 landed): the follow-up window state machine is `turn_policy.follow_up_step(FollowUpState, FollowUpEvent) -> (state, actions)` (+ `follow_up_start`): phases AT_LOOP_HEAD/PREPARING/CAPTURING/DISPATCHING/RESOLVED/TIMED_OUT; events DEADLINE_CHECK/REMAINING/CAPTURED/DISPATCHED; actions RESET_VAD/CAPTURE(no_speech_ms)/DISPATCH/CANCEL_LISTEN. `windows._run_follow_up_window` is the driver, reading the clock and calling vad.reset → capture → heartbeat → warm-up/encode/dispatch → cancel in the same order as before (two clock reads per iteration, discard/timeout/resolved logs unchanged). Its `input_mode == "alsa"` branch became the `listen_window_open` fact fed to `follow_up_start`. `dispatch._execute_dispatch` no longer branches on input mode: the caller injects `wake_wav_source` (`preroll_plus_capture_wav` = async, `fixture_file_wav(cfg)` = sync), and the sync path calls `_dispatch_and_arm` instead of re-implementing it; `wake_turn.py` picks the source. Tests: new tests/test_follow_up_step.py (15-row phase×event table incl. both give-up paths with/without an open listen window, unhandled pairs raise, start sizing) + tests/test_execute_dispatch_source.py (4); run_loop oracles untouched; suite 333 → 375 passed (4 skips = handled pairs in the rejection matrix); size gate green. Mutation: flipping the resolved/discard condition reds 5 (2 table + 3 run_loop oracles); dropping the CANCEL_LISTEN enactment reds test_no_speech_times_out_and_cancels; inverting the sync flag reds 6; each restored byte-identical (cmp) → green. Note: the table tests were written after the step function, not before (pinned by the mutation runs instead). Deferred: none.

- 2026-09-27 (Maz, via Claude): **§3 knob layers — GO**, as seam **S8** in a follow-on run (decided during the 08/09 workflow; recorded here after it finished). A second knob has now diverged (detector VAD: config.py 0.0 / template `default('0')` / group_vars/all.yml 0.5), so the template's `| default(...)` layer is doing harm. Seam: remove all 24 `| default(` from `deploy/ansible/roles/env_rendering/templates/wakeword.env.j2` so a missing variable fails the render; add every now-required key to `group_vars/all.yml` with the value the template default carried (so the rendered file is byte-identical before and after — prove it with `ansible -m template --check --diff` or by rendering both against the VM and Pi inventories and diffing); leave `config.py` code defaults alone (they are the no-Ansible dev path). Verification: `make deploy-vm` + `make verify-vm`; the rendered `wakeword.env` on the VM must not change except in ordering. The confidence 0.5/0.72 and VAD 0/0.5 divergences are then visible in one file and are decisions for Maz, not for this seam.

- 2026-09-27 (S8 landed): `wakeword.env.j2` has **0** `| default(` (was 24); a missing variable now fails the render. The 12 keys the template alone carried were added to `group_vars/all.yml` as quoted strings with the old template values (`wake_fixture_path: "{{ fixture_dir }}/wake-play-radio4.wav"`, `wake_stop_fixture_path`, `wake_ack_device: ""`, `wake_chime_file`, `wake_hardware_aec: "false"`, `ack_grace_ms`, `tick_enabled`, `tick_volume_db`, `wake_clips_max_mb`, `warmup_enabled: "false"`, `warmup_lead_in_ms`, `warmup_dbfs`); host_vars / pi.yml untouched. Before/after proof: rendered with `ansible -i deploy/ansible/inventory <host> -c local -e ansible_become=false -e _radiobox_audio_out=PROBE -m template ...` (the real inventory, sops decrypted fine; become off because sudo needs a password; `_radiobox_audio_out` is a role set_fact so it was pinned to the same constant both sides) — `diff wakeword.radiobox-pi.{before,after}.env` and `diff wakeword.radiobox-vm.{before,after}.env` both **empty**. radiobox-lima does not render before or after (`'wake_chime_device' is undefined` — it had no default before either). Tests: test_satellite_defaults.py — wake_enabled test now asserts `RADIOBOX_WAKE_ENABLED={{ wake_enabled }}` + all.yml `wake_enabled: "true"`; new no-`| default(` tripwire and every-template-variable-is-in-all.yml test (regex over `{{ }}`, a flat key parser since PyYAML is absent from repo python3; exempt: `_radiobox_audio_out` set_fact and `wake_chime_device`, which is per-host by design per §6.4 assert). All three were red on the pre-change template. test_ansible_sops_setup.py's two fixture-path template assertions updated to the new lines. `python3 -m unittest discover -s deploy/_lib/tests -t .` 260 OK; `update.yml --syntax-check` OK; size gate green. Mutation: re-adding `| default('-42')` to warmup_dbfs reds the tripwire; deleting `tick_volume_db` from all.yml reds the coverage test; both restored (cmp) → green.
  - **Decisions for Maz (not changed here):** `wake_confidence` all.yml 0.72 vs old template default 0.5 vs config.py 0.5; `wake_detector_vad_threshold` all.yml 0.5 vs old template 0 vs config.py 0.0. `group_vars/pi.yml:109` `warmup_enabled: true` is an unquoted YAML bool and renders `RADIOBOX_WARMUP_ENABLED=True` on the Pi (satellite parses it case-insensitively, so it works; kept byte-identical).
  - **Deferred:** `env_rendering/tasks/main.yml:120,128` still carry `| default(fixture_dir + ...)` on the fixture copy `dest:` (now redundant); `piper.env.j2` keeps `warmup_lead_in_ms` / `warmup_dbfs` defaults (same values). Both out of this seam's template-only scope.
