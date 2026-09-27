"""Proves the autouse global reset in conftest.py isolates tests.

`test_a_*` pollutes module-level state; `test_b_*` (collected after it, same
file, definition order) must see that state reset. If a reset line in
conftest is removed, `test_b_*` goes red.
"""
from __future__ import annotations

import chime
import follow_up

_JUNK = object()


def test_a_pollutes_module_globals():
    follow_up._pending_follow_up = _JUNK
    chime._chime_process = _JUNK
    chime._chime_sd_active = True


def test_b_sees_module_globals_reset():
    assert follow_up._pending_follow_up is None
    assert chime._chime_process is None
    assert chime._chime_sd_active is False


def test_make_cfg_applies_overrides(make_cfg):
    cfg = make_cfg(vad_no_speech_ms=200, input_mode="fixture")
    assert cfg.vad_no_speech_ms == 200
    assert cfg.input_mode == "fixture"
    assert cfg.model_name == "hey_jarvis"
    assert cfg.capture_ms == 4000


def test_fake_wake_model_plays_confidence_sequence(fake_wake_model):
    m = fake_wake_model([0.99, 0.1])
    assert [m.predict(None)["hey_jarvis"] for _ in range(3)] == [0.99, 0.1, 0.0]
