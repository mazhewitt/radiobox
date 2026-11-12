"""Tests for the no-wake follow-up capture path (continued-conversation
Change 2, Group 4) and its shared fixture harness (Group 8.3).

A wake turn whose `/listen` response carries `expecting_followup` arms a
follow-up window: `run_loop` then drives a VAD-endpointed capture WITHOUT
OpenWakeWord until the deadline or a resolving reply, dispatching captured
replies `source=follow_up` with the originating epoch. The behaviour pinned
here is the contract from design.md ("The satellite no-wake capture path" /
"Window lifetime"):

- the signal is a *duration* (`followup_window_ms`); the satellite localizes
  its own deadline (independent monotonic clocks)
- a reply is dispatched `source=follow_up` (NOT `wakeword`) + the epoch
- the window spans multiple captures: a discard (response still
  `expecting_followup`) re-arms within the SAME deadline
- a resolving reply (response drops `expecting_followup`) closes the window
- no speech before the deadline → timeout, `/listening/cancel` (alsa) +
  back to wake-listening
- one hop: a `source=follow_up` dispatch never itself arms a further window

The follow-up loop is exercised with `vad_endpointed_capture` and `dispatch`
mocked (TEST_STRATEGY layers 1–2) so the re-arm / close / timeout decisions
are asserted deterministically with no audio device and no orchestrator.
"""
import types
import wave
from pathlib import Path

import numpy as np
import pytest

import ack
import audio_playback
import follow_up
import capture
import vad_capture
import dispatch
import health
import detect_loop
import wakeword
import windows
from follow_up import FollowUpArm, FollowUpSignal
from config import Config
from tests.conftest import build_cfg


# --- Shared harness (Group 8.3) --------------------------------------------


def _cfg(*, input_mode: str = "fixture", fixture_path: Path | None = None) -> Config:
    return build_cfg(
        input_mode=input_mode,
        fixture_path=fixture_path,
        vad_no_speech_ms=200,
    )


def _speech_capture(samples: int = 800):
    """A `vad_endpointed_capture` return tuple for a captured utterance."""
    return ([np.zeros(samples, dtype=np.int16)], True, 500, False, 123)


def _no_speech_capture():
    """A `vad_endpointed_capture` return tuple for a no-speech bail. Frames WERE
    read (non-empty `captured`) — distinct from an exhausted stream (empty
    `captured`), which the window treats as EOF and stops on."""
    return ([np.zeros(800, dtype=np.int16)], False, 0, True, None)


def _eof_capture():
    """A `vad_endpointed_capture` return tuple for an exhausted input stream
    (fixture EOF): nothing was read."""
    return ([], False, 0, True, None)


def _dummy_vad():
    return types.SimpleNamespace(reset=lambda: None)


class _ScriptedCapture:
    """Pops successive `vad_endpointed_capture` outcomes; defaults to no-speech
    once the script is exhausted so a bounded loop still terminates."""

    def __init__(self, outcomes):
        self._outcomes = list(outcomes)
        self.calls = 0

    def __call__(self, *args, **kwargs):
        self.calls += 1
        if self._outcomes:
            return self._outcomes.pop(0)
        return _no_speech_capture()


class _ScriptedDispatch:
    """Pops successive `dispatch` return signals and records every call's
    kwargs so tests can assert `source` / `epoch`."""

    def __init__(self, signals):
        self._signals = list(signals)
        self.calls: list[dict] = []

    def __call__(self, cfg, wav_bytes, *, confidence, turn_id="", epoch=0, source="wakeword"):
        self.calls.append(
            {"source": source, "epoch": epoch, "turn_id": turn_id, "len": len(wav_bytes)}
        )
        if self._signals:
            return self._signals.pop(0)
        return None


def _far_arm(epoch: int = 7) -> FollowUpArm:
    """An arm whose deadline is comfortably in the future."""
    return FollowUpArm(
        deadline_ns=wakeword.time.monotonic_ns() + 10_000_000_000, epoch=epoch
    )


# --- parse_follow_up_signal -------------------------------------------------


def test_parse_signal_present():
    sig = follow_up.parse_follow_up_signal(
        {
            "ok": True,
            "result": {
                "expecting_followup": True,
                "followup_window_ms": 8000,
                "tts": {"success": True},
            },
        }
    )
    assert sig == FollowUpSignal(expecting_followup=True, window_ms=8000)
    assert sig.prompt_spoken is True


def test_parse_signal_without_tts_is_a_tts_less_arm():
    # satellite-post-wake-endpointing/02: a continuation window arms with no
    # spoken prompt — the satellite must cue it with the boop.
    sig = follow_up.parse_follow_up_signal(
        {"ok": True, "result": {"expecting_followup": True, "followup_window_ms": 10000}}
    )
    assert sig == FollowUpSignal(
        expecting_followup=True, window_ms=10000, prompt_spoken=False
    )


def test_arm_carries_prompt_spoken():
    follow_up.take_pending_follow_up()
    follow_up.arm_follow_up(
        FollowUpSignal(expecting_followup=True, window_ms=5000, prompt_spoken=False),
        epoch=4,
    )
    arm = follow_up.take_pending_follow_up()
    assert arm is not None and arm.prompt_spoken is False


def test_parse_signal_absent_is_none():
    assert follow_up.parse_follow_up_signal({"ok": True, "result": {}}) is None


def test_parse_signal_expecting_false_is_none():
    assert (
        follow_up.parse_follow_up_signal(
            {"result": {"expecting_followup": False, "followup_window_ms": 8000}}
        )
        is None
    )


def test_parse_signal_missing_or_bad_window_is_none():
    # expecting_followup true but no usable duration → treat as no follow-up.
    assert follow_up.parse_follow_up_signal({"result": {"expecting_followup": True}}) is None
    assert (
        follow_up.parse_follow_up_signal(
            {"result": {"expecting_followup": True, "followup_window_ms": 0}}
        )
        is None
    )


def test_parse_signal_non_object_is_none():
    assert follow_up.parse_follow_up_signal("nope") is None
    assert follow_up.parse_follow_up_signal({"result": "not-an-object"}) is None


# --- arm / take -------------------------------------------------------------


def test_arm_and_take_is_one_shot():
    follow_up.take_pending_follow_up()  # clear any prior state
    follow_up.arm_follow_up(FollowUpSignal(expecting_followup=True, window_ms=5000), epoch=4)
    arm = follow_up.take_pending_follow_up()
    assert arm is not None and arm.epoch == 4
    assert arm.deadline_ns > wakeword.time.monotonic_ns()
    # Second take is empty — the arm is consumed exactly once.
    assert follow_up.take_pending_follow_up() is None


def test_arm_none_signal_is_noop():
    follow_up.take_pending_follow_up()
    follow_up.arm_follow_up(None, epoch=4)
    assert follow_up.take_pending_follow_up() is None
    follow_up.arm_follow_up(FollowUpSignal(expecting_followup=False), epoch=4)
    assert follow_up.take_pending_follow_up() is None


# --- supersede: a newer wake epoch drops a stale arm ------------------------


def test_arm_superseded_when_active_epoch_advanced(monkeypatch):
    # A barge-in during the orchestrator's response advances the active epoch
    # past the arm's originating turn → the arm is stale.
    monkeypatch.setattr(audio_playback, "get_active_epoch", lambda: 9)
    assert follow_up.follow_up_arm_superseded(FollowUpArm(deadline_ns=0, epoch=5)) is True
    # Same epoch (the normal follow-up, no barge-in) → live.
    assert follow_up.follow_up_arm_superseded(FollowUpArm(deadline_ns=0, epoch=9)) is False


def test_unstamped_arm_is_never_superseded(monkeypatch):
    # epoch 0 is unstamped/back-compat and not checkable against the active epoch.
    monkeypatch.setattr(audio_playback, "get_active_epoch", lambda: 9)
    assert follow_up.follow_up_arm_superseded(FollowUpArm(deadline_ns=0, epoch=0)) is False


# --- _run_follow_up_window: (a) dispatch source + epoch ---------------------


def test_follow_up_dispatches_source_follow_up_and_epoch(monkeypatch):
    cap = _ScriptedCapture([_speech_capture()])
    disp = _ScriptedDispatch([None])  # resolving reply (window closes)
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)

    windows._run_follow_up_window(
        _cfg(),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_far_arm(epoch=7),
        listen_token="tok",
    )

    assert len(disp.calls) == 1
    assert disp.calls[0]["source"] == "follow_up", "reply must NOT be source=wakeword"
    assert disp.calls[0]["epoch"] == 7, "the originating epoch rides the reply"


# --- (b) multi-capture: discard re-arms within the same deadline ------------


def test_discard_keeps_window_open_then_resolves(monkeypatch):
    cap = _ScriptedCapture([_speech_capture(), _speech_capture()])
    # First reply: response still expecting_followup (class-4 discard) →
    # window stays open. Second reply: resolved → window closes.
    disp = _ScriptedDispatch(
        [FollowUpSignal(expecting_followup=True, window_ms=8000), None]
    )
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)
    cancel_calls = []
    monkeypatch.setattr(
        dispatch, "post_listening_cancel", lambda c, t: cancel_calls.append(t)
    )

    windows._run_follow_up_window(
        _cfg(),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_far_arm(epoch=3),
        listen_token="tok",
    )

    assert len(disp.calls) == 2, "discard must re-arm and dispatch a second reply"
    assert all(c["source"] == "follow_up" for c in disp.calls)
    assert cancel_calls == [], "a resolved reply closes the window — no timeout cancel"


# --- (c) resolved reply returns to wake-listening (no cancel) ---------------


def test_resolved_reply_does_not_cancel(monkeypatch):
    cap = _ScriptedCapture([_speech_capture()])
    disp = _ScriptedDispatch([None])
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)
    cancel_calls = []
    monkeypatch.setattr(
        dispatch, "post_listening_cancel", lambda c, t: cancel_calls.append(t)
    )

    windows._run_follow_up_window(
        _cfg(input_mode="alsa"),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_far_arm(),
        listen_token="tok",
    )

    assert cancel_calls == [], "resolution closes the orchestrator window itself"


# --- (d) no speech before the deadline → timeout + cancel -------------------


def test_no_speech_times_out_and_cancels(monkeypatch):
    # No speech ever; a near deadline so the loop exits promptly.
    cap = _ScriptedCapture([])  # always no-speech
    disp = _ScriptedDispatch([])
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)
    cancel_calls = []
    monkeypatch.setattr(
        dispatch, "post_listening_cancel", lambda c, t: cancel_calls.append(t)
    )

    arm = FollowUpArm(deadline_ns=wakeword.time.monotonic_ns() + 2_000_000, epoch=9)
    windows._run_follow_up_window(
        _cfg(input_mode="alsa"),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=arm,
        listen_token="tok-d",
    )

    assert disp.calls == [], "no speech → nothing dispatched"
    assert cancel_calls == ["tok-d"], "silent timeout cancels the listen window"


def test_fixture_mode_timeout_does_not_cancel(monkeypatch):
    # Fixture mode never opened a listen window — nothing to cancel.
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", _ScriptedCapture([]))
    monkeypatch.setattr(dispatch, "dispatch", _ScriptedDispatch([]))
    cancel_calls = []
    monkeypatch.setattr(
        dispatch, "post_listening_cancel", lambda c, t: cancel_calls.append(t)
    )
    arm = FollowUpArm(deadline_ns=wakeword.time.monotonic_ns() + 2_000_000, epoch=1)
    windows._run_follow_up_window(
        _cfg(input_mode="fixture"),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=arm,
        listen_token=None,
    )
    assert cancel_calls == []


# --- liveness heartbeat + EOF guard ----------------------------------------


def test_window_stamps_liveness_heartbeat(monkeypatch):
    # The window can span many seconds across discards; it must keep the
    # liveness clock fresh so /health doesn't false-trip a stall mid-window.
    cap = _ScriptedCapture([_no_speech_capture(), _speech_capture()])
    disp = _ScriptedDispatch([None])
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)
    ticks = []
    monkeypatch.setattr(health, "note_audio_loop_tick", lambda: ticks.append(1))

    windows._run_follow_up_window(
        _cfg(),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_far_arm(),
        listen_token="tok",
    )
    # One tick per capture (the no-speech one + the resolving one).
    assert len(ticks) >= 2


def test_eof_stops_window_without_hot_spin(monkeypatch):
    # An exhausted input stream (empty capture) must stop the loop rather than
    # busy-wait until a far deadline.
    cap = _ScriptedCapture([_eof_capture()])
    disp = _ScriptedDispatch([])
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)
    monkeypatch.setattr(dispatch, "post_listening_cancel", lambda c, t: None)

    windows._run_follow_up_window(
        _cfg(),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_far_arm(),  # deadline ~10s out; must NOT spin until then
        listen_token="tok",
    )
    assert cap.calls == 1, "EOF must break after one capture, not spin to the deadline"
    assert disp.calls == [], "nothing captured → nothing dispatched"


# --- (e) re-wake into the window is dispatched as source=follow_up ----------


def test_rewake_audio_dispatched_as_follow_up(monkeypatch):
    # OWW is not run in the window; whatever audio is captured (even a wake
    # phrase) is dispatched source=follow_up — the orchestrator wake-strips it.
    cap = _ScriptedCapture([_speech_capture()])
    disp = _ScriptedDispatch([None])
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)

    windows._run_follow_up_window(
        _cfg(),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_far_arm(epoch=2),
        listen_token="tok",
    )
    assert disp.calls[0]["source"] == "follow_up"


# --- duck reuse (Group 5.2, satellite half): no re-/listening/start ---------


def test_follow_up_window_does_not_restart_listening(monkeypatch):
    """The follow-up window reuses the wake turn's still-open listen window and
    duck — it must NOT POST /listening/start again (which would restore-and-
    re-duck, an audible bump mid-conversation)."""
    cap = _ScriptedCapture([_speech_capture()])
    disp = _ScriptedDispatch([None])
    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", cap)
    monkeypatch.setattr(dispatch, "dispatch", disp)

    posts: list[str] = []

    def fake_post(url, *a, **k):
        posts.append(url)
        raise AssertionError(f"unexpected HTTP POST during follow-up window: {url}")

    monkeypatch.setattr(dispatch.requests, "post", fake_post)

    windows._run_follow_up_window(
        _cfg(input_mode="alsa"),
        iter([]),
        _dummy_vad(),
        capture_frames=50,
        arm=_far_arm(),
        listen_token="tok",
    )
    assert not any("/listening/start" in u for u in posts)


# --- run_loop integration: an armed window is driven, no OWW ----------------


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


def test_run_loop_drives_follow_up_window_when_armed(monkeypatch, tmp_path):
    """A wake turn whose dispatch signals expecting_followup arms a window; the
    next loop iteration drives a no-wake follow-up capture and dispatches the
    reply source=follow_up — without OpenWakeWord re-firing."""
    wav = tmp_path / "wake.wav"
    _write_silence_wav(wav, duration_ms=2000)
    cfg = _cfg(input_mode="fixture", fixture_path=wav)

    # Wake capture sees speech, then the follow-up capture sees speech, then
    # no-speech thereafter (loop drains the fixture and returns).
    cap = _ScriptedCapture([_speech_capture(), _speech_capture()])
    # First dispatch (the wake turn) asks for a follow-up; the follow-up reply
    # resolves (no further window).
    disp = _ScriptedDispatch(
        [FollowUpSignal(expecting_followup=True, window_ms=8000), None]
    )

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(vad_capture, "vad_endpointed_capture", cap)
        m.setattr(dispatch, "dispatch", disp)
        m.setattr(ack, "play_tick", lambda *a, **k: None)
        m.setattr(ack, "schedule_deferred_ack", lambda *a, **k: None)
        follow_up.take_pending_follow_up()  # clear any leaked arm
        detect_loop.run_loop(cfg)

    assert len(disp.calls) == 2, f"expected wake + follow-up dispatch, got {disp.calls}"
    assert disp.calls[0]["source"] == "wakeword"
    assert disp.calls[1]["source"] == "follow_up", "the second dispatch is the no-wake reply"


# --- satellite-post-wake-endpointing/02: tts-less arm is cued by the boop ---


def _window_with_cue_recording(monkeypatch, arm):
    events: list[str] = []
    monkeypatch.setattr(windows.canned, "play_late_boop", lambda: events.append("boop"))
    monkeypatch.setattr(windows.warmup, "warmup_gate_wait_ns", lambda: 0)
    monkeypatch.setattr(
        windows.time, "sleep", lambda s: events.append(f"sleep:{round(s * 1000)}")
    )

    def capture(*args, **kwargs):
        events.append("capture")
        return _speech_capture()

    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", capture)
    monkeypatch.setattr(dispatch, "dispatch", _ScriptedDispatch([None]))
    windows._run_follow_up_window(
        _cfg(), iter([]), _dummy_vad(), capture_frames=50, arm=arm, listen_token="tok"
    )
    return events


def test_tts_less_follow_up_window_boops_and_drains_before_capturing(monkeypatch):
    arm = FollowUpArm(
        deadline_ns=wakeword.time.monotonic_ns() + 10_000_000_000,
        epoch=7,
        prompt_spoken=False,
    )
    events = _window_with_cue_recording(monkeypatch, arm)
    assert events[:3] == ["boop", "sleep:250", "capture"], events


def test_spoken_prompt_follow_up_window_plays_no_cue(monkeypatch):
    events = _window_with_cue_recording(monkeypatch, _far_arm(epoch=7))
    assert "boop" not in events
    assert events[0] == "capture", events
