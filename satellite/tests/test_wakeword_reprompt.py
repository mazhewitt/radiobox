"""Tests for the orchestrator-triggered RE-PROMPT window.

`.scratch/boop-then-nothing-listens/01`: when window 1 dispatches the bare
wake phrase (the wake word's own trailing decay latched the VAD), the
transcript strips to empty and the orchestrator short-circuits to the
late-boop. That boop means "go ahead, I'm listening" — so the response now
carries `expecting_reprompt` and the satellite opens the SAME after-boop
capture window a no-speech window 1 would have opened. One boop, one meaning.

The contract pinned here:

- a `/listen` response carrying `expecting_reprompt` arms a REPROMPT window
  (distinct from the clarification follow-up window's `expecting_followup`)
- the re-prompt window plays NO boop of its own — the orchestrator already
  played it; a second one would double up
- what it captures dispatches `source=wakeword` (an ordinary command, routed
  exactly like a one-breath turn), carrying the ORIGINATING turn's id,
  epoch and wake confidence
- silence ends the turn the same way the after-boop window does: "I didn't
  catch that" + `/listening/cancel`
"""
from __future__ import annotations

import types
import wave
from pathlib import Path

import numpy as np
import pytest

import ack
import canned
import capture
import dispatch
import detect_loop
import follow_up
import vad_capture
import wakeword
import windows
from config import Config
from follow_up import FollowUpArm, FollowUpSignal
from tests.conftest import build_cfg


def _cfg(*, input_mode: str = "alsa", fixture_path: Path | None = None) -> Config:
    return build_cfg(
        input_mode=input_mode,
        fixture_path=fixture_path,
        vad_no_speech_ms=200,
    )


def _speech_capture(samples: int = 800):
    """A `vad_endpointed_capture` return tuple for a captured utterance."""
    return ([np.zeros(samples, dtype=np.int16)], True, 500, False, 123)


def _no_speech_capture():
    """A `vad_endpointed_capture` return tuple for a no-speech bail."""
    return ([np.zeros(800, dtype=np.int16)], False, 0, True, None)


def _dummy_vad():
    return types.SimpleNamespace(reset=lambda: None)


# --- the signal: a re-prompt response arms a re-prompt window ---------------


# spec: wake-word-loop/a-wake-word-only-utterance-whose-trailing-decay-crosses-the-boundary-dispatches-and-the-orchestrator-s-boop-re-prompts-for-the-command
def test_reprompt_response_arms_a_reprompt_window():
    follow_up.take_pending_follow_up()  # clear any prior state
    signal = follow_up.parse_follow_up_signal(
        {"ok": True, "result": {"stripped_empty": True, "expecting_reprompt": True}}
    )
    assert signal is not None, "the short-circuit's re-prompt must be recognised"
    assert signal.kind == follow_up.KIND_REPROMPT

    # The originating turn's identity rides the arm: the re-prompt window is a
    # continuation of THIS wake turn, not a new one, so its dispatch carries
    # the same turn_id (one Loki trace) and the same wake confidence.
    follow_up.arm_follow_up(signal, epoch=4, turn_id="turn-1", confidence=0.991)
    arm = follow_up.take_pending_follow_up()
    assert arm is not None
    assert arm.kind == follow_up.KIND_REPROMPT
    assert arm.epoch == 4
    assert arm.turn_id == "turn-1"
    assert arm.confidence == pytest.approx(0.991)
    assert arm.deadline_ns > wakeword.time.monotonic_ns()


def _reprompt_arm(epoch: int = 4, turn_id: str = "turn-1", confidence: float = 0.991):
    return FollowUpArm(
        deadline_ns=wakeword.time.monotonic_ns() + 2_000_000_000,
        epoch=epoch,
        kind=follow_up.KIND_REPROMPT,
        turn_id=turn_id,
        confidence=confidence,
    )


# --- the window: no second boop, and the command routes as a wake turn ------


def test_reprompt_window_plays_no_boop_and_dispatches_as_a_wake_turn(monkeypatch):
    boops: list[int] = []
    monkeypatch.setattr(canned, "play_late_boop", lambda: boops.append(1))
    monkeypatch.setattr(
        vad_capture, "vad_endpointed_capture", lambda *a, **k: _speech_capture()
    )
    calls: list[dict] = []
    monkeypatch.setattr(
        dispatch,
        "dispatch_async",
        lambda cfg, wav, **kw: calls.append(kw),
    )
    # The clarification window's synchronous, `source=follow_up` dispatch.
    # A re-prompt must NOT go through it.
    follow_up_dispatches: list[dict] = []
    monkeypatch.setattr(
        dispatch,
        "dispatch",
        lambda cfg, wav, **kw: follow_up_dispatches.append(kw),
    )

    windows._run_reprompt_window(
        _cfg(),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_reprompt_arm(),
        listen_token="tok",
    )

    assert boops == [], "the orchestrator already played the boop — never double it"
    assert follow_up_dispatches == [], (
        "a re-prompted command is an ORDINARY command: it goes down the wake "
        "dispatch path (source=wakeword), not the clarification resolver's"
    )
    assert len(calls) == 1, "the captured command must be dispatched"
    assert calls[0]["turn_id"] == "turn-1", "same turn as the wake that armed it"
    assert calls[0]["epoch"] == 4
    assert calls[0]["confidence"] == pytest.approx(0.991), (
        "the wake confidence rides along — it gates the orchestrator's "
        "no-route apology"
    )


def test_reprompt_window_silence_gives_up_out_loud_and_releases_the_window(monkeypatch):
    monkeypatch.setattr(
        vad_capture, "vad_endpointed_capture", lambda *a, **k: _no_speech_capture()
    )
    cues: list[str] = []
    monkeypatch.setattr(canned, "play_didnt_catch_that", lambda: cues.append("gave-up"))
    monkeypatch.setattr(canned, "play_late_boop", lambda: cues.append("boop"))
    cancels: list[object] = []
    monkeypatch.setattr(
        dispatch, "post_listening_cancel", lambda cfg, tok: cancels.append(tok)
    )

    windows._run_reprompt_window(
        _cfg(),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_reprompt_arm(),
        listen_token="tok",
    )

    assert cues == ["gave-up"], (
        "silence after the boop ends the turn out loud — the user was promised "
        "a window and deserves to know it closed"
    )
    assert cancels == ["tok"], (
        "the orchestrator held its listen window open for this capture — "
        "release it rather than leaving the duck to the watchdog"
    )


# --- one hop: a re-prompt can never earn another re-prompt ------------------


def test_reprompt_dispatch_declines_a_second_reprompt(monkeypatch):
    follow_up.take_pending_follow_up()  # clear any prior state
    monkeypatch.setattr(
        dispatch,
        "dispatch",
        lambda *a, **k: FollowUpSignal(
            expecting_followup=True,
            window_ms=2000,
            kind=follow_up.KIND_REPROMPT,
        ),
    )
    dispatch._dispatch_and_arm(
        _cfg(), b"wav", confidence=0.9, turn_id="t", epoch=1, allow_reprompt=False
    )
    assert follow_up.take_pending_follow_up() is None, (
        "a command captured in a re-prompt window that ITSELF strips to nothing "
        "must not earn another boop — one hop"
    )

    # ...but a skill's own question still opens its window: that's a
    # clarification, not the same cue repeating.
    monkeypatch.setattr(
        dispatch,
        "dispatch",
        lambda *a, **k: FollowUpSignal(expecting_followup=True, window_ms=8000),
    )
    dispatch._dispatch_and_arm(
        _cfg(), b"wav", confidence=0.9, turn_id="t", epoch=1, allow_reprompt=False
    )
    arm = follow_up.take_pending_follow_up()
    assert arm is not None and arm.kind == follow_up.KIND_CLARIFICATION


# --- run_loop integration: an armed re-prompt is driven, no OWW ------------


class _OneShotWakeModel:
    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


def _write_silence_wav(path: Path, duration_ms: int) -> None:
    samples = np.zeros(capture.SAMPLE_RATE * duration_ms // 1000, dtype=np.int16)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(samples.tobytes())


# spec: wake-word-loop/a-wake-word-only-utterance-whose-trailing-decay-crosses-the-boundary-dispatches-and-the-orchestrator-s-boop-re-prompts-for-the-command
def test_run_loop_drives_the_reprompt_window_when_the_turn_stripped_empty(
    monkeypatch, tmp_path
):
    """The whole path, end to end: a wake turn dispatches, the orchestrator
    answers `expecting_reprompt` (it played the boop for a wake-phrase-only
    transcript), and the NEXT loop iteration captures the command and
    dispatches it — same turn, no second boop, no OpenWakeWord re-fire."""
    wav = tmp_path / "wake.wav"
    _write_silence_wav(wav, duration_ms=2000)
    cfg = _cfg(input_mode="fixture", fixture_path=wav)

    wake_dispatches: list[dict] = []
    reprompt_dispatches: list[dict] = []
    cues: list[str] = []

    def _sync_dispatch(cfg_, wav_bytes, *, confidence, turn_id="", epoch=0, source="wakeword"):
        wake_dispatches.append({"source": source, "turn_id": turn_id})
        # The short-circuit's answer: boop played, window promised.
        return follow_up.parse_follow_up_signal(
            {"ok": True, "result": {"stripped_empty": True, "expecting_reprompt": True}}
        )

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(
            vad_capture, "vad_endpointed_capture", lambda *a, **k: _speech_capture()
        )
        m.setattr(dispatch, "dispatch", _sync_dispatch)
        m.setattr(
            dispatch,
            "dispatch_async",
            lambda cfg_, wav_bytes, **kw: reprompt_dispatches.append(kw),
        )
        m.setattr(canned, "play_late_boop", lambda: cues.append("boop"))
        m.setattr(ack, "play_tick", lambda *a, **k: None)
        m.setattr(ack, "schedule_deferred_ack", lambda *a, **k: None)
        follow_up.take_pending_follow_up()  # clear any leaked arm
        detect_loop.run_loop(cfg)

    assert len(wake_dispatches) == 1, "one wake turn"
    assert len(reprompt_dispatches) == 1, (
        "the re-prompt window must capture and dispatch the command the user "
        "spoke after the boop"
    )
    assert reprompt_dispatches[0]["turn_id"] == wake_dispatches[0]["turn_id"], (
        "the re-prompt is a continuation of the same turn, not a new one"
    )
    assert cues == [], "the orchestrator played the boop — the satellite must not"


def test_ordinary_follow_up_response_still_arms_a_clarification_window():
    follow_up.take_pending_follow_up()
    signal = follow_up.parse_follow_up_signal(
        {"ok": True, "result": {"expecting_followup": True, "followup_window_ms": 8000}}
    )
    assert signal is not None and signal.kind == follow_up.KIND_CLARIFICATION
    follow_up.arm_follow_up(signal, epoch=2)
    arm = follow_up.take_pending_follow_up()
    assert arm is not None and arm.kind == follow_up.KIND_CLARIFICATION
