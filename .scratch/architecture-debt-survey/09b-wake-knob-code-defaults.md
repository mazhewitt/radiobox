# Satellite: no-Ansible code defaults for the wake knobs lag the tuned deployed values

Status: done (implemented 2026-09-28) — was: ready-for-agent (decided 2026-09-28, Maz — code defaults follow the deployed tuned values)
Reported: 2026-09-28
Reporter: architecture-debt survey 09 residual (archived `.scratch/archive/architecture-debt-survey/09-*`)

## Problem

After 09 S8, `wakeword.env.j2` has no `| default(` layer, so the Pi and VM always
get the tuned values from group_vars: `wake_confidence` 0.72, detector VAD 0.5
(see memory `wake-knob-sweep-result`: VAD 0.5 = −59 % false wakes for 2.2 % true
loss). The code defaults that apply without Ansible (local runs, tests building
config from an empty env) still say 0.5 and 0.0:

- `satellite/src/config.py:210` `RADIOBOX_WAKE_CONFIDENCE` falls back to
  `DEFAULT_CONFIDENCE` (0.5)
- `satellite/src/config.py:173` `wake_detector_vad_threshold: float = 0.0` and
  `:284` env fallback `"0"`

Do not confuse with `DEFAULT_VAD_THRESHOLD = 0.5` (`:53`), a different knob
(`RADIOBOX_WAKE_VAD_THRESHOLD`) already at 0.5.

## Task

- Code defaults become 0.72 and 0.5, each defined once as a named constant.
- Tests that assert the old defaults (e.g. `test_wakeword_dispatch.py:327`
  `== 0.0`, the `-0.5` clamp case at `:369-376`) move to the new values. Tests
  that set `confidence=0.5` explicitly to drive a fake model (`conftest.py:34`,
  `test_span_propagation.py:197`, `test_wakeword_dispatch.py:31`) are fixtures,
  not default assertions: leave them.
- Add a test pinning code defaults == the group_vars values so they can't
  drift again (read `deploy/ansible/inventory/group_vars/` — `wake_confidence` is
  in `all.yml:124`; if a value differs per group, compare against the Pi's).
- Rendered Pi/VM `wakeword.env` must be byte-identical before and after.

Gate: satellite pytest, `make test-local`. No deploy needed (deployed values
unchanged).

## Comments

### 2026-09-28 — scratch-loop (opus-implementer + adversarial-critic)

Done. Code defaults now follow the deployed tuned values; each is a single named constant.

- `satellite/src/config.py`: `DEFAULT_CONFIDENCE` 0.5 → 0.72; new
  `DEFAULT_WAKE_DETECTOR_VAD_THRESHOLD = 0.5` (distinct from the capture-VAD
  `DEFAULT_VAD_THRESHOLD`); `Config.wake_detector_vad_threshold` defaults to it
  (critic finding: it was a stale 0.0 — fixed); `load_config` env fallback uses
  `str(DEFAULT_WAKE_DETECTOR_VAD_THRESHOLD)` instead of `"0"`; stale "all default
  OFF" comment corrected.
- `satellite/tests/conftest.py`: `_CFG_BASE` sets `wake_detector_vad_threshold=0.0`
  explicitly — fake `Model` constructors reject the `vad_threshold` kwarg
  `detect_loop.py` passes when > 0 (40 tests TypeError'd otherwise). Fixture, not
  a default assertion.
- `satellite/tests/test_wakeword_dispatch.py`: knobs-unset default test now
  expects 0.5; new `test_load_config_wake_confidence_default_is_tuned_value`.
- `deploy/_lib/tests/test_satellite_defaults.py`: new `WakeKnobCodeDefaultsPinTests`
  (`test_code_defaults_match_group_vars`, `test_config_dataclass_defaults_match_group_vars`)
  pinning module constants and the dataclass default to `group_vars/all.yml`.

Tests: RED first (dataclass pin `0.5 != 0.0`), then GREEN. Mutations (field
default → 0.0, `DEFAULT_CONFIDENCE` → 0.5) all went red as expected and were
restored byte-identically. Satellite pytest 376 passed / 4 skipped;
`make test-local` EXIT=0.

Rendered `wakeword.env` is byte-identical by construction — nothing under
`deploy/ansible` changed. No deploy needed.

Deliberate deviation: the `-0.5` clamp test
(`test_load_config_negative_vad_threshold_warns_and_disables`) still asserts 0.0.
`_non_negative_float` clamps negatives to "disabled (0)" — that is clamp
behaviour, not a code default, so changing it would exceed this task.

Deferred: nothing.
