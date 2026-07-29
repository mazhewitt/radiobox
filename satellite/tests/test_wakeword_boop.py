"""Tests for the late-boop "still listening?" cue (unified-barge-in change).

The pre-capture boop has been removed. The boop now fires only on the
no-speech bail branch, non-blocking, after capture terminates without
speech_seen=True. The new contract:

  POST /listening/start  →  preroll-slice + open capture  →  vad endpoint
    if speech_seen:   play_tick() + schedule_deferred_ack() + dispatch (concurrent)
    if no_speech:     play_late_boop() (fire-and-forget) + re-arm
"""
from __future__ import annotations

import dataclasses
import logging
import os
import types
import wave
from pathlib import Path
from unittest import mock

import numpy as np
import pytest

import ack
import audio_playback
import canned
import capture
import config
import dispatch
import detect_loop
import vad_capture
import wakeword
import windows
from config import Config


REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


def _alsa_cfg(*, capture_ms: int = 1000, vad_no_speech_ms: int = 200) -> Config:
    return Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=capture_ms,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
        vad_no_speech_ms=vad_no_speech_ms,
    )


def _fixture_cfg(fixture_path: Path) -> Config:
    return Config(
        enabled=True,
        input_mode="fixture",
        capture_device="default",
        fixture_path=fixture_path,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=4000,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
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
    """Wake-detect model: fires on the first frame, then stays silent."""

    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _FakeOkResponse:
    status_code = 200
    text = "ok"

    def raise_for_status(self):
        return None


# --- alsa mode: capture opens immediately, no pre-capture audio (task 2.1) ---


def test_alsa_mode_does_not_play_boop_before_capture(monkeypatch):
    """Regression for unified-barge-in: alsa mode MUST NOT play any
    audio cue between /listening/start and the first capture frame.
    """
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _alsa_cfg(capture_ms=4000)

    with wave.open(str(RADIO4_WAV), "rb") as wf:
        raw = wf.readframes(wf.getnframes())
    pcm = np.frombuffer(raw, dtype=np.int16)
    frames_list: list[np.ndarray] = [
        pcm[i : i + capture.FRAME_SAMPLES].copy()
        for i in range(0, len(pcm) - capture.FRAME_SAMPLES + 1, capture.FRAME_SAMPLES)
    ]

    events: list = []

    def tracked_frames():
        for f in frames_list:
            events.append("frame")
            yield f

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _FakeOkResponse()

    def fake_play_late_boop():
        events.append("late_boop")

    def fake_play_tick(cfg_arg):
        events.append("tick")

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0, **_kw):
        events.append(("dispatch_async", len(wav_bytes)))

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: tracked_frames())
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        detect_loop.run_loop(cfg)

    # /listening/start must be POSTed, but NO boop between it and capture.
    try:
        post_idx = next(
            i for i, e in enumerate(events)
            if isinstance(e, tuple) and e[0] == "post"
        )
    except StopIteration:
        raise AssertionError(f"never saw /listening/start POST; events={events}")

    # No "late_boop" event must appear before the first frame after /listening/start.
    post_to_first_frame = events[post_idx + 1 :]
    first_frame_after_post = next(
        (i for i, e in enumerate(post_to_first_frame) if e == "frame"),
        None,
    )
    if first_frame_after_post is None:
        raise AssertionError(f"no capture frame after /listening/start; events={events}")
    boop_before_capture = "late_boop" in post_to_first_frame[:first_frame_after_post]
    assert not boop_before_capture, (
        f"unified-barge-in: NO boop must play between /listening/start "
        f"and the first capture frame; events={events}"
    )

    # On the speech-captured path, no late-boop fires at all.
    assert "late_boop" not in events, (
        f"speech-captured path must NOT play the late-boop; events={events}"
    )
    # Post-capture: tick fires immediately, deferred ack is scheduled.
    assert "tick" in events, f"speech-end tick must fire; events={events}"
    assert any(
        isinstance(e, tuple) and e[0] == "schedule" for e in events
    ), f"deferred ack must be scheduled on speech-end; events={events}"


# --- fixture mode (tasks 2.5, 3.3) ----------------------------------------


def test_fixture_mode_does_not_play_late_boop(monkeypatch, tmp_path):
    """Fixture mode is a self-contained CI/laptop path: no /listening/start,
    no boop on speech-detected or no-speech bail paths."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _fixture_cfg(RADIO4_WAV)
    events: list = []

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _FakeOkResponse()

    def fake_play_late_boop():
        events.append("late_boop")

    def fake_play_tick(cfg_arg):
        events.append("tick")

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        events.append(("dispatch", len(wav_bytes)))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert "late_boop" not in events, (
        f"fixture mode must NOT play the late-boop; events={events}"
    )
    assert not any(
        isinstance(e, tuple) and e[0] == "post" for e in events
    ), f"fixture mode must skip /listening/start; events={events}"


def test_fixture_mode_silence_does_not_play_late_boop(monkeypatch, tmp_path):
    """Fixture-mode no-speech bail also must NOT play the late-boop."""
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    cfg = _fixture_cfg(silence_wav)
    events: list = []

    def fake_play_late_boop():
        events.append("late_boop")

    def fake_play_tick(cfg_arg):
        events.append("tick")

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0):
        events.append(("dispatch", len(wav_bytes)))

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert "late_boop" not in events, (
        f"fixture-mode no-speech bail must NOT play the late-boop; events={events}"
    )


# --- alsa no-speech bail: late-boop fires (task 3.5) ----------------------


def test_alsa_no_speech_bail_plays_exactly_one_late_boop(monkeypatch, tmp_path):
    """Silence-after-wake on alsa: VAD bails on no-speech, late-boop fires
    exactly once, no dispatch, no canned ack."""
    cfg = _alsa_cfg(capture_ms=1000, vad_no_speech_ms=200)

    # Silence frames are enough to trigger the no-speech bail.
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(30)
    ]
    events: list = []

    def tracked_frames():
        for f in silence_frames:
            yield f

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _FakeOkResponse()

    def fake_play_late_boop():
        events.append("late_boop")

    def fake_play_tick(cfg_arg):
        events.append("tick")

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0, **_kw):
        events.append(("dispatch_async", len(wav_bytes)))

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: tracked_frames())
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        # Pretend the boop manifest entry is present so the playback-intent
        # branch ("late_boop_available() => False → cancel + skip second
        # window") doesn't fire here. play_late_boop itself is stubbed, so
        # the path value is just a sentinel.
        m.setattr(canned, "_CANNED_BY_ID", {"boop": Path("/tmp/fake-boop.wav")})
        detect_loop.run_loop(cfg)

    late_boops = [e for e in events if e == "late_boop"]
    assert len(late_boops) == 1, (
        f"no-speech bail must trigger exactly one late-boop; got {len(late_boops)}; "
        f"events={events}"
    )
    assert "tick" not in events, f"no tick on no-speech bail; events={events}"
    assert not any(
        isinstance(e, tuple) and e[0] == "schedule" for e in events
    ), f"no deferred ack scheduling on no-speech bail; events={events}"
    assert not any(
        isinstance(e, tuple) and e[0] == "dispatch_async" for e in events
    ), f"no dispatch on no-speech bail; events={events}"


# --- speech-captured path: zero late-boop calls (task 3.6) ----------------


def test_alsa_speech_captured_path_does_not_play_late_boop(monkeypatch):
    """When VAD captures a real utterance, the late-boop must NOT fire —
    the post-capture canned ack handles confirmation."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _alsa_cfg(capture_ms=4000)
    with wave.open(str(RADIO4_WAV), "rb") as wf:
        raw = wf.readframes(wf.getnframes())
    pcm = np.frombuffer(raw, dtype=np.int16)
    frames_list = [
        pcm[i : i + capture.FRAME_SAMPLES].copy()
        for i in range(0, len(pcm) - capture.FRAME_SAMPLES + 1, capture.FRAME_SAMPLES)
    ]
    events: list = []

    def tracked_frames():
        for f in frames_list:
            yield f

    def fake_post(url, **kwargs):
        return _FakeOkResponse()

    def fake_play_late_boop():
        events.append("late_boop")

    def fake_play_tick(cfg_arg):
        events.append("tick")

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0, **_kw):
        events.append("dispatch_async")

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: tracked_frames())
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        detect_loop.run_loop(cfg)

    assert events.count("late_boop") == 0, (
        f"speech-captured path must NOT play the late-boop; events={events}"
    )


# --- how patient the after-boop window is ---------------------------------


def test_after_boop_window_patience_is_configurable(monkeypatch):
    """`.scratch/boop-then-nothing-listens/02`: 20 of 46 second windows in a
    week of prod timed out, every one of them inside a 90 ms band at the
    ceiling — the users had not failed to speak, they had run out of clock.
    How long the box waits after saying "go ahead" is a per-host tuning
    decision, so it comes from config rather than a module constant."""
    seen: list[int] = []

    def _record(*a, **kwargs):
        seen.append(kwargs["no_speech_ms"])
        return ([np.zeros(800, dtype=np.int16)], False, 0, True, None)

    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", _record)
    monkeypatch.setattr(canned, "play_late_boop", lambda: None)
    monkeypatch.setattr(canned, "play_didnt_catch_that", lambda: None)
    monkeypatch.setattr(dispatch, "post_listening_cancel", lambda *a, **k: None)

    cfg = _alsa_cfg(vad_no_speech_ms=500)
    cfg = dataclasses.replace(cfg, second_window_no_speech_ms=5500)
    windows._run_second_window(
        cfg,
        iter([]),
        types.SimpleNamespace(reset=lambda: None),
        capture_frames=50,
        turn_id="t",
        best_score=0.9,
        wake_detect_ns=0,
        listen_token=None,
    )

    assert seen == [5500], "the second window must wait as long as it is told to"


def test_after_boop_window_frame_budget_covers_the_wait_and_the_command(monkeypatch):
    """VM test 2026-07-30: with the patience raised to 6000 ms, after-boop
    windows were still bailing at ~3.75 s. `max_frames` was `capture_ms`
    (4000 ms) worth of frames, so the CAPTURE cap — not the patience — was
    the real ceiling, and a user who started speaking at 3.5 s would have got
    0.5 s of their command recorded. The window has to hold both: the whole
    wait for speech to start, AND a full command after it."""
    seen: dict = {}

    def _record(*a, **kwargs):
        seen.update(kwargs)
        return ([np.zeros(800, dtype=np.int16)], False, 0, True, None)

    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", _record)
    monkeypatch.setattr(canned, "play_late_boop", lambda: None)
    monkeypatch.setattr(canned, "play_didnt_catch_that", lambda: None)
    monkeypatch.setattr(dispatch, "post_listening_cancel", lambda *a, **k: None)

    cfg = _alsa_cfg(capture_ms=4000, vad_no_speech_ms=500)
    cfg = dataclasses.replace(cfg, second_window_no_speech_ms=6000)
    capture_frames = 50  # what the loop derives from capture_ms=4000
    windows._run_second_window(
        cfg,
        iter([]),
        types.SimpleNamespace(reset=lambda: None),
        capture_frames=capture_frames,
        turn_id="t",
        best_score=0.9,
        wake_detect_ns=0,
        listen_token=None,
    )

    frame_ms = capture.FRAME_SAMPLES * 1000 // capture.SAMPLE_RATE
    budget_ms = seen["max_frames"] * frame_ms
    assert budget_ms >= 6000 + 4000, (
        f"the after-boop window can hold only {budget_ms} ms of audio — not "
        "enough to wait out its own 6000 ms patience AND still record a "
        "4000 ms command after it"
    )


def test_after_boop_window_patience_reads_its_env_var():
    """`RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` is named in the wake-word-loop
    spec; before this it was a bare module constant, so tuning the one number
    that decides whether a real command is heard meant rebuilding the image."""
    base = {"RADIOBOX_ORCHESTRATOR_URL": "http://127.0.0.1:9999"}
    with mock.patch.dict(
        os.environ, {**base, "RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS": "7000"}
    ):
        assert config.load_config().second_window_no_speech_ms == 7000
    with mock.patch.dict(os.environ, base):
        os.environ.pop("RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS", None)
        assert (
            config.load_config().second_window_no_speech_ms
            == config.DEFAULT_SECOND_WINDOW_NO_SPEECH_MS
        )


# --- Option 2: boop-then-listen second window -----------------------------


def test_alsa_boop_then_speech_dispatches_second_window(monkeypatch):
    """Option 2 (2026-05-12): after the late-boop, capture re-opens. If the
    user speaks then, the second-window WAV is dispatched. Models the
    "hey jarvis [pause] [boop] play radio 4" UX.
    """
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _alsa_cfg(capture_ms=4000, vad_no_speech_ms=200)

    with wave.open(str(RADIO4_WAV), "rb") as wf:
        raw = wf.readframes(wf.getnframes())
    speech_pcm = np.frombuffer(raw, dtype=np.int16)
    speech_frames = [
        speech_pcm[i : i + capture.FRAME_SAMPLES].copy()
        for i in range(
            0, len(speech_pcm) - capture.FRAME_SAMPLES + 1, capture.FRAME_SAMPLES
        )
    ]
    # Enough leading silence to trip the first window's no-speech bail, with
    # margin. The bail needs ceil(vad_no_speech_ms / VAD_CHUNK_MS) =
    # ceil(200/32) = 7 silent VAD sub-chunks (~224ms). The wake detector
    # consumes the first frame before the capture window opens, and frames are
    # 80ms (2-3 sub-chunks each), so ~3 in-window silence frames are required —
    # i.e. >=4 total. Six gives a safe margin while leaving the bulk of the
    # silence (and all the speech_frames) for the second window, which opens
    # with the patient 3000ms no-speech budget.
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(6)
    ]
    all_frames = silence_frames + speech_frames

    events: list = []

    def tracked_frames():
        yield from all_frames

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _FakeOkResponse()

    def fake_play_late_boop():
        events.append("late_boop")

    def fake_play_tick(cfg_arg):
        events.append("tick")

    def fake_schedule(grace_ms, turn_id=""):
        events.append(("schedule", grace_ms))

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0, **_kw):
        events.append(("dispatch_async", len(wav_bytes)))

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: tracked_frames())
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(canned, "play_late_boop", fake_play_late_boop)
        m.setattr(ack, "play_tick", fake_play_tick)
        m.setattr(ack, "schedule_deferred_ack", fake_schedule)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        # Skip the boop-drain sleep in tests so the second window opens fast.
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        # See sibling test: present-boop asset so the second window runs.
        m.setattr(canned, "_CANNED_BY_ID", {"boop": Path("/tmp/fake-boop.wav")})
        detect_loop.run_loop(cfg)

    assert events.count("late_boop") == 1, (
        f"first window's no-speech bail must fire exactly one late_boop; events={events}"
    )
    assert any(
        isinstance(e, tuple) and e[0] == "dispatch_async" for e in events
    ), f"second window must dispatch the captured command; events={events}"
    # defer-speech-ack-with-tick: NEITHER the speech-end tick NOR the
    # deferred-ack scheduling fires on the after-boop dispatch path — the
    # boop is the user-facing "I'm listening" feedback and the
    # orchestrator's post-action confirmation lands within a few hundred
    # ms for fast-path commands (Pi evidence 2026-05-12).
    assert "tick" not in events, (
        f"after-boop dispatch must NOT fire the speech-end tick; events={events}"
    )
    assert not any(
        isinstance(e, tuple) and e[0] == "schedule" for e in events
    ), (
        f"after-boop dispatch must NOT schedule the deferred ack; events={events}"
    )


# --- missing asset graceful degrade (task 3.4) ----------------------------


def test_play_late_boop_warns_when_asset_missing(monkeypatch, caplog):
    """If the `boop` id is absent from the canned manifest, log WARN and
    return — never raise, never crash the no-speech bail path."""
    played: list[Path] = []

    def fake_play_wav_blocking(path):
        played.append(path)

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {})  # boop missing
        m.setattr(audio_playback, "_play_wav_blocking", fake_play_wav_blocking)
        # Reset module-level once-flag so the WARN actually fires.
        m.setattr(canned, "_BOOP_MISSING_WARNED", False)
        with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
            canned.play_late_boop()

    assert played == [], "must not attempt playback when boop asset is missing"
    assert any("boop" in r.message.lower() for r in caplog.records), (
        f"expected a WARN mentioning the missing boop asset; "
        f"got {[r.message for r in caplog.records]}"
    )


def test_play_late_boop_dispatches_in_background_when_present(monkeypatch, tmp_path):
    """play_late_boop must spawn a daemon thread (non-blocking) when the
    asset exists, so re-arming the wake detector isn't gated on WAV drain.
    """
    fake_wav = tmp_path / "boop.wav"
    fake_wav.write_bytes(b"RIFF")
    started: list[Path] = []
    join_event = []

    def fake_play_wav_blocking(path):
        # If this were called synchronously the test would deadlock — we
        # never set the join event.
        started.append(path)

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {"boop": fake_wav})
        m.setattr(audio_playback, "_play_wav_blocking", fake_play_wav_blocking)
        canned.play_late_boop()

    # Give the daemon thread a moment to run.
    import time as _time
    for _ in range(20):
        if started:
            break
        _time.sleep(0.01)

    assert started == [fake_wav], (
        f"play_late_boop must dispatch _play_wav_blocking(boop_path) in a "
        f"background thread; started={started}"
    )
