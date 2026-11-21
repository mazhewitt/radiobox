"""run_loop → wake verifier: a fire the verifier scores below threshold does
not start a turn, but still spools its clip and emits a span so the loss is
measurable (`.scratch/wake-false-activation-reduction/05`).
"""
import json
import wave
from pathlib import Path

import numpy as np

import ack
import capture
import detect_loop
import dispatch
import wake_clips
import wake_turn
import wake_verifier
from tests.conftest import build_cfg

WINDOW = np.full((1, 16, 96), 0.25, dtype=np.float32)


class _Preprocessor:
    def __init__(self):
        self.calls = 0

    def get_features(self, n):
        assert n == 16
        self.calls += 1
        return WINDOW


class _ModelWithWindow:
    """Fires on frame `fire_at` (0-based) and on any frame in `also_fire`."""

    def __init__(self, fire_at=10, also_fire=()):
        self._frame = -1
        self._fires = {fire_at, *also_fire}
        self.preprocessor = _Preprocessor()
        self.resets = 0

    def predict(self, frame):
        self._frame += 1
        return {"hey_jarvis": 0.99 if self._frame in self._fires else 0.0}

    def reset(self):
        self.resets += 1


class _StubVerifier:
    def __init__(self, p):
        self.p = p
        self.windows = []

    def score(self, window):
        self.windows.append(np.array(window, copy=True))
        return self.p


class _CapturingSpool:
    def __init__(self):
        self.saved = []

    def save_async(self, *, preroll, captured, turn_id, confidence):
        self.saved.append(
            dict(preroll=np.array(preroll, copy=True), captured=list(captured),
                 turn_id=turn_id, confidence=confidence)
        )

    # Accepted turns stage a tail-bearing clip; recorded like a plain save.
    def begin_tail_clip(self, *, preroll, captured, turn_id, confidence):
        self.save_async(
            preroll=preroll, captured=captured, turn_id=turn_id, confidence=confidence
        )

    def tee_frames(self, frames):
        return frames

    def pending_tail_sink(self):
        return None


def _silence_wav(path: Path, ms: int = 3000) -> Path:
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(np.zeros(capture.SAMPLE_RATE * ms // 1000, np.int16).tobytes())
    return path


def _spans(capsys):
    out = []
    for line in capsys.readouterr().err.splitlines():
        line = line.strip()
        if line.startswith("{"):
            rec = json.loads(line)
            if rec.get("schema") == "radiobox.span/v1":
                out.append(rec)
    return out


def _run(monkeypatch, tmp_path, *, verifier, model=None, **cfg_overrides):
    model = model or _ModelWithWindow()
    spool = _CapturingSpool()
    turns = []
    dispatched = []
    loaded = []
    real_handle = wake_turn.handle_wake_turn

    def spy_handle(*args, **kwargs):
        turns.append(kwargs)
        return real_handle(*args, **kwargs)

    def fake_load(path):
        loaded.append(path)
        return verifier if path else None

    cfg = build_cfg(
        input_mode="fixture",
        fixture_path=_silence_wav(tmp_path / "silence.wav"),
        vad_no_speech_ms=200,
        confidence=0.72,
        **cfg_overrides,
    )
    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda **kw: model)
        m.setattr(wake_clips, "from_env", lambda: spool)
        m.setattr(wake_verifier, "load", fake_load)
        m.setattr(wake_turn, "handle_wake_turn", spy_handle)
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda g, turn_id="": None)
        m.setattr(
            dispatch, "dispatch",
            lambda cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0: dispatched.append(turn_id),
        )
        detect_loop.run_loop(cfg)
    return dict(model=model, spool=spool, turns=turns, dispatched=dispatched,
                loaded=loaded, cfg=cfg)


ON = dict(wake_verifier_path="/models/verifier.npz", wake_verifier_threshold=0.62)


# spec: wake-word-loop/tv-speech-that-fires-the-detector-is-rejected-silently
def test_low_score_rejects_the_wake_but_spools_the_clip_and_emits_a_span(
    monkeypatch, tmp_path, capsys
):
    verifier = _StubVerifier(0.1)
    r = _run(monkeypatch, tmp_path, verifier=verifier, **ON)

    assert r["turns"] == [], "a rejected fire must not start a turn (no boop/capture)"
    assert r["dispatched"] == []
    # It scored the very window the detector fired on.
    assert len(verifier.windows) == 1
    assert np.array_equal(verifier.windows[0], WINDOW[0])

    rejected = [s for s in _spans(capsys) if s["stage"] == "wake.verifier_rejected"]
    assert len(rejected) == 1
    attrs = rejected[0]["attrs"]
    assert attrs["wake_confidence"] == 0.99
    assert attrs["verifier_score"] == 0.1
    assert attrs["verifier_threshold"] == 0.62
    assert rejected[0]["turn_id"], "rejection gets its own turn_id to join the clip"

    assert len(r["spool"].saved) == 1, "the rejected clip is how a lost real wake surfaces"
    clip = r["spool"].saved[0]
    assert clip["captured"] == []
    assert clip["turn_id"] == rejected[0]["turn_id"]
    assert clip["confidence"] == 0.99
    # Fired on frame 10: the preroll holds the 11 frames seen so far.
    assert clip["preroll"].size == 11 * capture.FRAME_SAMPLES


# spec: wake-word-loop/tv-speech-that-fires-the-detector-is-rejected-silently
def test_rejection_resets_the_detector_so_the_phrase_tail_cannot_refire(
    monkeypatch, tmp_path
):
    model = _ModelWithWindow()
    _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.1), model=model, **ON)
    assert model.resets >= 1


def test_detection_continues_after_a_rejection(monkeypatch, tmp_path, capsys):
    class _Seq(_StubVerifier):
        def __init__(self):
            super().__init__(None)
            self.ps = [0.1, 0.9]

        def score(self, window):
            super().score(window)
            return self.ps.pop(0)

    model = _ModelWithWindow(fire_at=5, also_fire=(20,))
    r = _run(monkeypatch, tmp_path, verifier=_Seq(), model=model, **ON)
    assert len(r["turns"]) == 1
    assert r["turns"][0]["verifier_score"] == 0.9


# spec: wake-word-loop/a-real-wake-proceeds-and-records-its-verifier-score
def test_high_score_runs_the_normal_turn_with_verifier_score_on_wake_capture(
    monkeypatch, tmp_path, capsys
):
    r = _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.9), **ON)
    assert len(r["turns"]) == 1
    spans = _spans(capsys)
    assert not [s for s in spans if s["stage"] == "wake.verifier_rejected"]
    cap = [s for s in spans if s["stage"] == "wake.capture"]
    assert len(cap) == 1
    assert cap[0]["attrs"]["verifier_score"] == 0.9
    assert cap[0]["attrs"]["wake_confidence"] == 0.99


def test_score_exactly_at_threshold_is_accepted(monkeypatch, tmp_path):
    r = _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.62), **ON)
    assert len(r["turns"]) == 1


# spec: wake-word-loop/a-real-wake-proceeds-and-records-its-verifier-score
def test_verifier_score_on_wake_capture_is_rounded_to_4dp(monkeypatch, tmp_path, capsys):
    _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.912345678), **ON)
    cap = [s for s in _spans(capsys) if s["stage"] == "wake.capture"]
    assert cap[0]["attrs"]["verifier_score"] == 0.9123


# spec: wake-word-loop/shadow-mode-records-without-rejecting
def test_shadow_mode_never_rejects_but_records_the_score(monkeypatch, tmp_path, capsys):
    r = _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.1),
             wake_verifier_mode="shadow", **ON)
    assert len(r["turns"]) == 1
    spans = _spans(capsys)
    assert not [s for s in spans if s["stage"] == "wake.verifier_rejected"]
    cap = [s for s in spans if s["stage"] == "wake.capture"]
    assert cap[0]["attrs"]["verifier_score"] == 0.1


def test_empty_path_is_todays_behaviour(monkeypatch, tmp_path, capsys):
    model = _ModelWithWindow()
    r = _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.1), model=model,
             wake_verifier_path="")
    assert len(r["turns"]) == 1
    assert r["turns"][0].get("verifier_score") is None
    assert model.preprocessor.calls == 0, "verifier off must not even read the window"
    cap = [s for s in _spans(capsys) if s["stage"] == "wake.capture"]
    assert "verifier_score" not in cap[0]["attrs"]


def test_model_without_preprocessor_skips_the_verifier(monkeypatch, tmp_path, capsys):
    class _Bare(_ModelWithWindow):
        def __init__(self):
            super().__init__()
            del self.preprocessor

    r = _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.1), model=_Bare(), **ON)
    assert len(r["turns"]) == 1
    cap = [s for s in _spans(capsys) if s["stage"] == "wake.capture"]
    assert "verifier_score" not in cap[0]["attrs"]


def test_verifier_is_loaded_once_per_loop_from_the_configured_path(monkeypatch, tmp_path):
    model = _ModelWithWindow(fire_at=5, also_fire=(20,))
    r = _run(monkeypatch, tmp_path, verifier=_StubVerifier(0.9), model=model, **ON)
    assert r["loaded"] == ["/models/verifier.npz"]
    assert len(r["turns"]) == 2


def test_a_verifier_that_raises_fails_open_to_a_normal_turn(monkeypatch, tmp_path, capsys):
    # The verifier must never take wake detection down (e.g. an oww upgrade
    # changing the window shape makes the matmul raise).
    class _Boom(_StubVerifier):
        def score(self, window):
            raise ValueError("matmul: size mismatch")

    model = _ModelWithWindow(fire_at=5, also_fire=(20,))
    r = _run(monkeypatch, tmp_path, verifier=_Boom(None), model=model, **ON)
    assert len(r["turns"]) == 2, "both fires run normal turns; the loop survives"
    assert all(t["verifier_score"] is None for t in r["turns"])
    cap = [s for s in _spans(capsys) if s["stage"] == "wake.capture"]
    assert all("verifier_score" not in s["attrs"] for s in cap)


def test_a_non_finite_score_fails_open_and_keeps_spans_valid_json(monkeypatch, tmp_path, capsys):
    r = _run(monkeypatch, tmp_path, verifier=_StubVerifier(float("nan")), **ON)
    assert len(r["turns"]) == 1
    cap = [s for s in _spans(capsys) if s["stage"] == "wake.capture"]  # _spans json-parses
    assert "verifier_score" not in cap[0]["attrs"]
