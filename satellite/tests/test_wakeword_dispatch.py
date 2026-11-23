"""Tests for the dispatch sequence in run_loop.

Per `defer-speech-ack-with-tick`: speech-detected fires the speech-end tick
AND schedules the deferred ack (in parallel with /listen dispatch); no-speech
bail fires neither cue.
"""
import dataclasses
import logging
import wave
from pathlib import Path

import numpy as np
import pytest

import config
import capture
import ack
import dispatch
import detect_loop
import vad_capture
from config import Config
from tests.conftest import build_cfg

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


def _fixture_cfg(fixture_path: Path, *, capture_ms: int = 4000) -> Config:
    return build_cfg(
        input_mode="fixture",
        fixture_path=fixture_path,
        confidence=0.5,  # _OneShotWakeModel returns 0.99 once, then 0.0
        capture_ms=capture_ms,
        vad_no_speech_ms=200,
    )


def _write_silence_wav(path: Path, duration_ms: int) -> None:
    samples = np.zeros(
        capture.SAMPLE_RATE * duration_ms // 1000, dtype=np.int16
    )
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(samples.tobytes())


class _OneShotWakeModel:
    """Fires on the first frame, then stays silent."""

    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _ScriptedScoreModel:
    """Returns each score in `scores`, in order, then 0.0 forever. Records
    every kwarg predict() is called with, so tests can assert the production
    loop never forwards `patience`/`threshold` to openwakeword's own
    predict() (see the in-loop patience implementation in `run_loop`: 0.6.0's
    own `patience` kwarg self-poisons via `prediction_buffer` feedback, so we
    track N-consecutive-raw-scores ourselves and call predict() plainly).
    """

    def __init__(self, scores, model_name: str = "hey_jarvis"):
        self._scores = list(scores)
        self._idx = 0
        self._model_name = model_name
        self.predict_kwargs_seen: list[dict] = []

    def predict(self, frame, **kwargs):
        self.predict_kwargs_seen.append(kwargs)
        raw = self._scores[self._idx] if self._idx < len(self._scores) else 0.0
        self._idx += 1
        return {self._model_name: raw}

    def reset(self):
        pass


def test_patience_blocks_single_high_frame(monkeypatch):
    """patience=2, model scores high for only 1 frame, then low → the
    in-loop consecutive-frame counter never reaches 2 → wake never fires →
    no dispatch."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = dataclasses.replace(_fixture_cfg(RADIO4_WAV), wake_patience=2)
    dispatch_calls: list = []
    model = _ScriptedScoreModel([0.99])

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda **kwargs: model)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert dispatch_calls == [], (
        "a single high-scoring frame must not satisfy patience=2"
    )


def test_patience_fires_on_consecutive_high_frames(monkeypatch):
    """patience=3 (boundary), model scores high for exactly 3 consecutive
    frames → the requirement is met on the 3rd frame → wake fires once."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = dataclasses.replace(_fixture_cfg(RADIO4_WAV), wake_patience=3)
    dispatch_calls: list = []
    model = _ScriptedScoreModel([0.99, 0.99, 0.99])

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda **kwargs: model)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert len(dispatch_calls) == 1, (
        "exactly 3 consecutive high-scoring frames must satisfy patience=3 and dispatch once"
    )


def test_patience_streak_resets_on_gap(monkeypatch):
    """patience=3: two high frames, then a low frame (reset), then two more
    high frames — the streak never reaches 3 in one unbroken run → no fire."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = dataclasses.replace(_fixture_cfg(RADIO4_WAV), wake_patience=3)
    dispatch_calls: list = []
    model = _ScriptedScoreModel([0.99, 0.99, 0.0, 0.99, 0.99])

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda **kwargs: model)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert dispatch_calls == [], (
        "a low-scoring frame must reset the consecutive-frame counter, "
        "so 2-then-2 must not satisfy patience=3"
    )


def test_patience_never_forwards_kwargs_to_model_predict(monkeypatch):
    """Even with wake_patience>0, predict() must be called exactly as it is
    today (frame only) — openwakeword 0.6.0's own patience/threshold kwargs
    self-poison via prediction_buffer feedback (a sustained high score is
    zeroed into history and can never fire again), so patience is
    implemented entirely in the loop instead."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = dataclasses.replace(_fixture_cfg(RADIO4_WAV), wake_patience=3)
    model = _ScriptedScoreModel([0.99, 0.99, 0.99])

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda **kwargs: model)
        m.setattr(dispatch, "dispatch", lambda *a, **kw: None)
        detect_loop.run_loop(cfg)

    assert model.predict_kwargs_seen, "predict() must have been called at least once"
    assert all(kwargs == {} for kwargs in model.predict_kwargs_seen), (
        f"predict() must never receive patience/threshold kwargs, got {model.predict_kwargs_seen}"
    )


def test_patience_default_zero_preserves_single_frame_fire(monkeypatch):
    """wake_patience=0 (the default) must preserve today's bare
    `model.predict(frame)` call — a single high frame fires immediately."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _fixture_cfg(RADIO4_WAV)
    assert cfg.wake_patience == 0
    dispatch_calls: list = []

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert len(dispatch_calls) == 1, (
        "patience=0 must preserve single-frame-fires-immediately behaviour"
    )


def test_model_constructed_bare_by_default(monkeypatch):
    """Default config (no VAD/speex knobs set) constructs the detector Model
    with only `wakeword_models` — byte-identical to pre-hardening behaviour."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _fixture_cfg(RADIO4_WAV)
    captured_kwargs: dict = {}

    def fake_model_ctor(**kwargs):
        captured_kwargs.update(kwargs)
        return _OneShotWakeModel()

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", fake_model_ctor)
        m.setattr(dispatch, "dispatch", lambda *a, **kw: None)
        detect_loop.run_loop(cfg)

    assert captured_kwargs == {"wakeword_models": [cfg.model_name]}


def test_model_constructed_with_vad_threshold_when_set(monkeypatch):
    """RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD set → Model(vad_threshold=X)."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = dataclasses.replace(
        _fixture_cfg(RADIO4_WAV), wake_detector_vad_threshold=0.6
    )
    captured_kwargs: dict = {}

    def fake_model_ctor(**kwargs):
        captured_kwargs.update(kwargs)
        return _OneShotWakeModel()

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", fake_model_ctor)
        m.setattr(dispatch, "dispatch", lambda *a, **kw: None)
        detect_loop.run_loop(cfg)

    assert captured_kwargs == {
        "wakeword_models": [cfg.model_name],
        "vad_threshold": 0.6,
    }


def test_model_constructed_with_speex_ns_when_enabled(monkeypatch):
    """RADIOBOX_WAKE_SPEEX_NS=true → Model(enable_speex_noise_suppression=True)."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = dataclasses.replace(_fixture_cfg(RADIO4_WAV), wake_speex_ns=True)
    captured_kwargs: dict = {}

    def fake_model_ctor(**kwargs):
        captured_kwargs.update(kwargs)
        return _OneShotWakeModel()

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", fake_model_ctor)
        m.setattr(dispatch, "dispatch", lambda *a, **kw: None)
        detect_loop.run_loop(cfg)

    assert captured_kwargs == {
        "wakeword_models": [cfg.model_name],
        "enable_speex_noise_suppression": True,
    }


def test_speex_ns_falls_back_when_image_lacks_the_dep(monkeypatch, caplog):
    """RADIOBOX_WAKE_SPEEX_NS=true on a host whose image predates the
    speexdsp-ns dependency must not crash-loop: Model(...) raising when
    `enable_speex_noise_suppression` is passed is caught, a WARN is logged,
    and construction retries without the speex kwarg so detection still
    works."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = dataclasses.replace(_fixture_cfg(RADIO4_WAV), wake_speex_ns=True)
    construct_calls: list[dict] = []

    def flaky_model_ctor(**kwargs):
        construct_calls.append(kwargs)
        if "enable_speex_noise_suppression" in kwargs:
            raise ImportError("No module named 'speexdsp_ns'")
        return _OneShotWakeModel()

    with monkeypatch.context() as m, caplog.at_level(logging.WARNING):
        m.setattr(detect_loop, "Model", flaky_model_ctor)
        m.setattr(dispatch, "dispatch", lambda *a, **kw: None)
        detect_loop.run_loop(cfg)

    assert len(construct_calls) == 2, (
        f"expected one failed attempt with speex, one retry without; got {construct_calls}"
    )
    assert "enable_speex_noise_suppression" in construct_calls[0]
    assert "enable_speex_noise_suppression" not in construct_calls[1]
    assert any(
        "speex noise suppression unavailable" in rec.message for rec in caplog.records
    ), "must WARN when falling back"


def _set_required_load_config_env(monkeypatch):
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://127.0.0.1:9999")
    monkeypatch.setenv("RADIOBOX_WAKE_INPUT", "alsa")


def test_load_config_detector_hardening_defaults_are_off(monkeypatch):
    """With none of the three knobs set, load_config() gives patience
    disabled, speex off, and the tuned detector VAD default (0.5, matching
    group_vars wake_detector_vad_threshold)."""
    _set_required_load_config_env(monkeypatch)
    for name in (
        "RADIOBOX_WAKE_PATIENCE",
        "RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD",
        "RADIOBOX_WAKE_SPEEX_NS",
    ):
        monkeypatch.delenv(name, raising=False)

    cfg = config.load_config()

    assert cfg.wake_patience == 0
    assert cfg.wake_detector_vad_threshold == 0.5
    assert cfg.wake_detector_vad_threshold == config.DEFAULT_WAKE_DETECTOR_VAD_THRESHOLD
    assert cfg.wake_speex_ns is False


def test_load_config_wake_confidence_default_is_tuned_value(monkeypatch):
    """Without RADIOBOX_WAKE_CONFIDENCE, the code default follows the tuned
    deployed value (group_vars wake_confidence 0.72)."""
    _set_required_load_config_env(monkeypatch)
    monkeypatch.delenv("RADIOBOX_WAKE_CONFIDENCE", raising=False)

    cfg = config.load_config()

    assert cfg.confidence == 0.72
    assert cfg.confidence == config.DEFAULT_CONFIDENCE


def test_load_config_reads_detector_hardening_knobs(monkeypatch):
    """Each knob, when set, parses to the expected typed value."""
    _set_required_load_config_env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_WAKE_PATIENCE", "3")
    monkeypatch.setenv("RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD", "0.5")
    monkeypatch.setenv("RADIOBOX_WAKE_SPEEX_NS", "true")

    cfg = config.load_config()

    assert cfg.wake_patience == 3
    assert cfg.wake_detector_vad_threshold == 0.5
    assert cfg.wake_speex_ns is True


def test_load_config_negative_patience_warns_and_disables(monkeypatch, caplog):
    """A negative RADIOBOX_WAKE_PATIENCE is a silent-inert misconfig if left
    as-is (the >0 gate below just never trips) — must WARN once and clamp
    to 0 (off) rather than pass through unnoticed."""
    _set_required_load_config_env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_WAKE_PATIENCE", "-2")
    monkeypatch.delenv("RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD", raising=False)
    monkeypatch.delenv("RADIOBOX_WAKE_SPEEX_NS", raising=False)

    with caplog.at_level(logging.WARNING):
        cfg = config.load_config()

    assert cfg.wake_patience == 0
    assert any(
        "RADIOBOX_WAKE_PATIENCE" in rec.message and "negative" in rec.message
        for rec in caplog.records
    )


def test_load_config_negative_vad_threshold_warns_and_disables(monkeypatch, caplog):
    """Same guard for RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD: negative is
    nonsensical (the >0 gate in run_loop would just never trip) — WARN and
    clamp to 0.0 (off)."""
    _set_required_load_config_env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD", "-0.5")
    monkeypatch.delenv("RADIOBOX_WAKE_PATIENCE", raising=False)
    monkeypatch.delenv("RADIOBOX_WAKE_SPEEX_NS", raising=False)

    with caplog.at_level(logging.WARNING):
        cfg = config.load_config()

    assert cfg.wake_detector_vad_threshold == 0.0
    assert any(
        "RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD" in rec.message and "negative" in rec.message
        for rec in caplog.records
    )


def test_tick_and_deferred_ack_fire_on_speech_detected(monkeypatch):
    """Speech fixture → wake fires → VAD sees speech → tick AND deferred-ack
    scheduling both run in parallel with dispatch."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _fixture_cfg(RADIO4_WAV)
    tick_calls: list = []
    schedule_calls: list[int] = []
    dispatch_calls: list[tuple[int, float]] = []

    def fake_play_tick(cfg_arg):
        tick_calls.append(cfg_arg)

    def fake_schedule(grace_ms, turn_id=""):
        schedule_calls.append((grace_ms, turn_id))

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append((len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert len(tick_calls) == 1, (
        f"expected exactly one tick on speech-detected, got {len(tick_calls)}"
    )
    assert len(schedule_calls) == 1, (
        f"expected exactly one deferred-ack schedule, got {schedule_calls}"
    )
    grace_ms_called, turn_id_called = schedule_calls[0]
    assert grace_ms_called == cfg.ack_grace_ms, (
        f"expected grace_ms={cfg.ack_grace_ms}, got {grace_ms_called}"
    )
    assert turn_id_called, "schedule_deferred_ack must receive a non-empty turn_id for correlation"
    assert len(dispatch_calls) == 1, (
        f"expected exactly one dispatch on speech-detected, got {len(dispatch_calls)}"
    )


def test_dispatch_forwards_epoch_field(monkeypatch):
    """The /listen POST carries the per-turn epoch as an additive multipart
    field when stamped, and omits it entirely when unstamped (epoch 0)."""
    cfg = _fixture_cfg(Path("/tmp/unused.wav"))
    captured: dict = {}

    class _FakeResp:
        status_code = 200
        text = ""

        def json(self):
            return {"ok": True, "result": {}}

    def fake_post(url, files=None, headers=None, timeout=None):
        captured["files"] = files
        return _FakeResp()

    monkeypatch.setattr(dispatch.requests, "post", fake_post)

    dispatch.dispatch(cfg, b"RIFFwav", confidence=0.9, epoch=3)
    assert ("epoch", (None, "3")) in captured["files"], "stamped epoch must ride /listen"

    captured.clear()
    dispatch.dispatch(cfg, b"RIFFwav", confidence=0.9, epoch=0)
    assert not any(f[0] == "epoch" for f in captured["files"]), (
        "unstamped (epoch 0) must omit the field — byte-identical to old contract"
    )


def test_neither_tick_nor_ack_on_no_speech_bail(monkeypatch, tmp_path):
    """Silence-only fixture → wake fires → VAD bails on no speech → no tick,
    no deferred-ack scheduling, no dispatch."""
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    cfg = _fixture_cfg(silence_wav)

    tick_calls: list = []
    schedule_calls: list[int] = []
    dispatch_calls: list = []

    def fake_play_tick(cfg_arg):
        tick_calls.append(cfg_arg)

    def fake_schedule(grace_ms, turn_id=""):
        schedule_calls.append(grace_ms)

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        dispatch_calls.append(len(wav_bytes))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert tick_calls == [], "tick must not play on no-speech bail-out"
    assert schedule_calls == [], "deferred ack must not be scheduled on no-speech bail-out"
    assert dispatch_calls == [], "dispatch must not run on no-speech bail-out"


def test_listening_start_http_error_logs_warning_and_still_proceeds(monkeypatch, caplog):
    """A non-2xx /listening/start response is logged and the capture loop proceeds."""
    cfg = build_cfg(
        capture_ms=80,
        vad_no_speech_ms=200,
    )

    frames = iter([
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16),
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16),
    ])
    events: list = []

    class FakeModel:
        def predict(self, frame):
            return {"hey_jarvis": 0.9}

        def reset(self):
            events.append("reset")

    class FakeResponse:
        status_code = 404
        text = "not found"

        def raise_for_status(self):
            raise dispatch.requests.HTTPError("404 Client Error: Not Found")

    def fake_post(url, **kwargs):
        events.append(("post", url, kwargs.get("timeout")))
        return FakeResponse()

    def fake_play_tick(cfg_arg):
        events.append(("tick",))

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0, **_kw):
        events.append(("dispatch_async", len(wav_bytes), confidence))

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: frames)
        m.setattr(detect_loop, "Model", lambda wakeword_models: FakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)

        with caplog.at_level(logging.WARNING):
            detect_loop.run_loop(cfg)

    assert "listening/start failed; proceeding without pause" in caplog.text
    assert events[0] == ("post", "http://127.0.0.1:9999/listening/start", 0.5)
    # Silence input → VAD bails → no tick, no schedule, no dispatch.
    assert ("tick",) not in events
    assert not any(isinstance(e, tuple) and e[0] == "schedule" for e in events)
    assert all(e[0] != "dispatch_async" for e in events if isinstance(e, tuple))


# spec: audio-duck-on-wake/wake-detection-when-nothing-is-playing-returns-paused-false
def test_listening_start_paused_false_still_posts_and_opens_capture_immediately(
    monkeypatch, caplog
):
    """Nothing playing: the orchestrator answers `/listening/start` with
    `paused: false` (pause is a no-op on idle). The satellite still POSTs
    and then opens the VAD-endpointed capture straight away: no mic frame
    is consumed between the reply and the capture, and the capture window
    itself reads the frames that follow."""
    cfg = build_cfg(
        capture_ms=80,
        vad_no_speech_ms=200,
    )

    events: list = []

    def frame_source():
        # Each mic frame carries its own index so the capture's output says
        # which frames the capture window read.
        for i in range(6):
            events.append(("frame", i))
            yield np.full(capture.FRAME_SAMPLES, i, dtype=np.int16)

    class FakeModel:
        def predict(self, frame):
            return {"hey_jarvis": 0.9}

        def reset(self):
            pass

    class IdleResponse:
        status_code = 200

        def raise_for_status(self):
            pass

        def json(self):
            return {"result": {"paused": False, "state": "idle", "listen_token": 1}}

    def fake_post(url, **kwargs):
        events.append(("post", url, kwargs.get("timeout")))
        return IdleResponse()

    real_capture = vad_capture.vad_endpointed_capture
    captures: list = []

    def spy_capture(frames, vad, **kwargs):
        events.append(("capture_open",))
        result = real_capture(frames, vad, **kwargs)
        captures.append(result[0])
        return result

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: frame_source())
        m.setattr(detect_loop, "Model", lambda wakeword_models: FakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(vad_capture, "vad_endpointed_capture", spy_capture)
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda grace_ms, turn_id="": None)
        m.setattr(dispatch, "dispatch_async", lambda *a, **kw: None)

        with caplog.at_level(logging.INFO):
            detect_loop.run_loop(cfg)

    posts = [e for e in events if e[0] == "post"]
    assert posts[0] == ("post", "http://127.0.0.1:9999/listening/start", 0.5)
    assert "listening/start failed" not in caplog.text

    post_index = events.index(posts[0])
    open_index = events.index(("capture_open",))
    assert open_index > post_index, "capture must open after the POST"
    between = [e for e in events[post_index + 1:open_index] if e[0] == "frame"]
    assert between == [], "capture must open without consuming frames first"
    # The capture window itself reads the mic frames that follow the wake
    # frame (index 0): its captured audio starts at frame 1.
    assert captures, "the VAD-endpointed capture ran"
    first_window = [int(frame[0]) for frame in captures[0]]
    assert first_window, "the capture window read mic frames"
    assert first_window == list(range(1, len(first_window) + 1))
