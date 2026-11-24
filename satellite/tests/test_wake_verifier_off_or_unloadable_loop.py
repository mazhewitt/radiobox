"""run_loop with the REAL wake_verifier.load: an empty, missing or unreadable
RADIOBOX_WAKE_VERIFIER_PATH leaves wake detection exactly as without the
verifier (normal turn, no `verifier_score` anywhere), and an unreadable file
is logged once at startup, not per fire.
"""
import logging

import pytest

import ack
import detect_loop
import dispatch
import wake_clips
import wake_turn
from tests.conftest import build_cfg
from tests.test_wakeword_verifier_hook import (
    _CapturingSpool,
    _ModelWithWindow,
    _silence_wav,
    _spans,
)


def _run_with_real_load(monkeypatch, tmp_path, verifier_path):
    # Two fires, so "logged once at startup" is distinguishable from per-fire.
    model = _ModelWithWindow(fire_at=5, also_fire=(20,))
    turns = []
    dispatched = []
    real_handle = wake_turn.handle_wake_turn

    def spy_handle(*args, **kwargs):
        turns.append(kwargs)
        return real_handle(*args, **kwargs)

    cfg = build_cfg(
        input_mode="fixture",
        fixture_path=_silence_wav(tmp_path / "silence.wav"),
        vad_no_speech_ms=200,
        confidence=0.72,
        wake_verifier_path=verifier_path,
        wake_verifier_threshold=0.62,
        wake_verifier_mode="enforce",
    )
    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda **kw: model)
        m.setattr(wake_clips, "from_env", lambda: _CapturingSpool())
        m.setattr(wake_turn, "handle_wake_turn", spy_handle)
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda g, turn_id="": None)
        m.setattr(
            dispatch, "dispatch",
            lambda cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0: dispatched.append(turn_id),
        )
        detect_loop.run_loop(cfg)
    return model, turns, dispatched


def _verifier_warnings(caplog):
    return [r for r in caplog.records
            if r.levelno == logging.WARNING and "wake verifier disabled" in r.getMessage()]


# spec: wake-word-loop/verifier-off-or-unloadable-leaves-detection-unchanged
@pytest.mark.parametrize("kind", ["empty", "missing", "unreadable"])
def test_verifier_off_or_unloadable_runs_normal_turns_without_verifier_score(
    kind, monkeypatch, tmp_path, capsys, caplog
):
    if kind == "empty":
        path = ""
    elif kind == "missing":
        path = str(tmp_path / "absent.npz")
    else:
        bad = tmp_path / "corrupt.npz"
        bad.write_bytes(b"not a zip archive")
        path = str(bad)

    caplog.set_level(logging.INFO, logger="radiobox.wakeword")
    model, turns, dispatched = _run_with_real_load(monkeypatch, tmp_path, path)

    # Wake turns run exactly as without the feature: every fire is a turn
    # (the silent fixture ends each in no_speech, so nothing is dispatched),
    # nothing rejected, the verifier never even reads the window.
    assert len(turns) == 2
    assert dispatched == []
    assert all(t.get("verifier_score") is None for t in turns)
    assert model.preprocessor.calls == 0
    spans = _spans(capsys)
    assert not [s for s in spans if s["stage"] == "wake.verifier_rejected"]
    caps = [s for s in spans if s["stage"] == "wake.capture"]
    assert len(caps) == 2
    assert all("verifier_score" not in s["attrs"] for s in caps)

    warnings = _verifier_warnings(caplog)
    if kind == "empty":
        assert warnings == []
    else:
        # An unreadable (or missing) file is logged once, at startup.
        assert len(warnings) == 1
        assert path in warnings[0].getMessage()
