"""Shared satellite test fixtures.

- `make_cfg(**overrides)`: builds a `Config` with the baseline every test file
  used to hand-roll (alsa input, hey_jarvis @ 0.5, 4000 ms capture, dummy
  orchestrator); overrides win.
- `fake_wake_model(confidences)`: a detector double whose `predict` returns the
  given confidence sequence, then `default` forever.
- `_reset_module_globals` (autouse): resets every module-level mutable in
  src/*.py before AND after each test, so run_loop-driving suites cannot leak
  state into each other.
"""
from __future__ import annotations

import time

import pytest

import ack
import audio_playback
import canned
import capture
import chime
import dispatch
import follow_up
import health
import warmup
from config import Config

_CFG_BASE = dict(
    enabled=True,
    input_mode="alsa",
    capture_device="default",
    fixture_path=None,
    model_name="hey_jarvis",
    confidence=0.5,
    capture_ms=4000,
    orchestrator_url="http://127.0.0.1:9999",
    request_timeout_s=30,
    listening_start_timeout_s=0.5,
    # Fake detector models take only `wakeword_models`; pin the detector VAD
    # off so run_loop constructs them bare (the code default is the tuned 0.5).
    wake_detector_vad_threshold=0.0,
)


def build_cfg(**overrides) -> Config:
    return Config(**{**_CFG_BASE, **overrides})


@pytest.fixture
def make_cfg():
    return build_cfg


class FakeWakeModel:
    def __init__(self, confidences=(0.99,), *, default=0.0, name="hey_jarvis"):
        self._seq = list(confidences)
        self._default = default
        self._name = name

    def predict(self, frame, **kwargs):
        value = self._seq.pop(0) if self._seq else self._default
        return {self._name: value}

    def reset(self):
        pass


@pytest.fixture
def fake_wake_model():
    return FakeWakeModel


def _reset_globals() -> None:
    with ack._pending_ack_lock:
        timer = ack._pending_ack_timer
        if timer is not None:
            timer.cancel()
        ack._pending_ack_timer = None
        ack._pending_ack_fire_ts = None
        ack._pending_ack_turn_id = ""
        ack._fired_turn_ids.clear()

    with audio_playback._epoch_lock:
        audio_playback._active_epoch = 0
    with audio_playback._result_lock:
        audio_playback._result_process = None
        audio_playback._result_sd_active = False

    canned._CUE_MISSING_WARNED.clear()

    with dispatch._silent_lock:
        dispatch._silent_no_route_turns.clear()

    capture._capture_queue = None
    capture._aec_residual.reset()

    with chime._chime_lock:
        chime._chime_process = None
        chime._chime_sd_active = False
        chime._chime_sd_interrupted = False
        chime._chime_sd_arr = None
        chime._chime_sd_rate = None
        chime._chime_sd_attenuation_db = 0.0

    with follow_up._follow_up_lock:
        follow_up._pending_follow_up = None
        follow_up._current_listen_token = None

    health._last_audio_loop_ns = time.monotonic_ns()
    health._audio_loop_started = False

    with warmup._warmup_lock:
        warmup._warmup_process = None
        warmup._warmup_started_ns = None
    warmup._WARMUP_MISSING_WARNED = False


@pytest.fixture(autouse=True)
def _reset_module_globals():
    _reset_globals()
    yield
    _reset_globals()
