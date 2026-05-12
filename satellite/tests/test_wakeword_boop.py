"""Tests for the pre-capture boop cue (see openspec change add-wake-boop-cue).

The boop is the user-facing "start speaking now" signal injected between
``/listening/start`` and ``vad_endpointed_capture`` in ``alsa`` mode only.
These tests lock the ordering contract:

  POST /listening/start  →  play_boop_blocking()  →  first capture frame
                                                  →  vad endpoint  →  play_canned_ack()
                                                  →  dispatch (concurrent)

Fixture mode and the missing-asset degradation path are also covered.
"""
from __future__ import annotations

import logging
import wave
from pathlib import Path

import numpy as np
import pytest

import wakeword
from wakeword import Config


REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


# --- shared helpers --------------------------------------------------------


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


class _OneShotWakeModel:
    """Wake-detect model: fires on the first frame, then stays silent.

    Mirrors the helper from test_wakeword_dispatch — bypasses OpenWakeWord's
    tflite/onnx runtime on hosts without those wheels installed.
    """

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


# --- tests -----------------------------------------------------------------


def test_alsa_mode_plays_boop_between_listening_start_and_capture(monkeypatch):
    """In alsa mode the boop fires AFTER /listening/start POST and BEFORE
    any capture frame is consumed by ``vad_endpointed_capture``.

    Also asserts the post-capture ack is concurrent with dispatch (dispatch
    runs via ``dispatch_async`` — the loop does NOT await dispatch).
    """
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _alsa_cfg(capture_ms=4000)

    # Drive the loop with the same audio bytes the fixture path uses, but
    # presented as if it came from alsa_frames(). One wake frame + the rest
    # of the WAV's frames + a sentinel exhausts the iterator and ends the loop.
    with wave.open(str(RADIO4_WAV), "rb") as wf:
        raw = wf.readframes(wf.getnframes())
    pcm = np.frombuffer(raw, dtype=np.int16)
    frames_list: list[np.ndarray] = [
        pcm[i : i + wakeword.FRAME_SAMPLES].copy()
        for i in range(0, len(pcm) - wakeword.FRAME_SAMPLES + 1, wakeword.FRAME_SAMPLES)
    ]

    events: list = []

    def tracked_frames():
        for f in frames_list:
            events.append("frame")
            yield f

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _FakeOkResponse()

    def fake_play_boop_blocking():
        events.append("boop")

    def fake_play_canned_ack():
        events.append("ack")

    def fake_dispatch_async(cfg_arg, wav_bytes, *, confidence, turn_id=""):
        events.append(("dispatch_async", len(wav_bytes)))

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id=""):
        # Should NOT be called in alsa mode — alsa uses dispatch_async.
        events.append(("dispatch_sync_unexpected", len(wav_bytes)))

    with monkeypatch.context() as m:
        m.setattr(wakeword, "alsa_frames", lambda device: tracked_frames())
        m.setattr(wakeword, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(wakeword.requests, "post", fake_post)
        m.setattr(wakeword, "play_boop_blocking", fake_play_boop_blocking)
        m.setattr(wakeword, "play_canned_ack", fake_play_canned_ack)
        m.setattr(wakeword, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword, "dispatch", fake_dispatch)
        wakeword.run_loop(cfg)

    # The first event is the wake-detect frame pulled by run_loop itself.
    assert events[0] == "frame", f"first event must be a frame, got {events[0]!r}"
    # Then /listening/start, then boop, then more frames (the capture).
    try:
        post_idx = next(
            i for i, e in enumerate(events)
            if isinstance(e, tuple) and e[0] == "post"
        )
    except StopIteration:
        raise AssertionError(f"never saw /listening/start POST; events={events}")

    try:
        boop_idx = events.index("boop")
    except ValueError:
        raise AssertionError(
            f"boop was never played in alsa mode; events={events}. "
            f"This is the regression surface — wakeword.run_loop must call "
            f"play_boop_blocking() between /listening/start and vad_endpointed_capture."
        )

    # No additional frames may have been consumed between post and boop.
    frames_consumed_between = sum(
        1 for e in events[post_idx + 1 : boop_idx] if e == "frame"
    )
    assert frames_consumed_between == 0, (
        f"capture frames were consumed before the boop returned "
        f"({frames_consumed_between} frame(s) between post and boop); events={events}"
    )

    # At least one frame is consumed AFTER the boop returns (that's the capture).
    frames_after_boop = sum(1 for e in events[boop_idx + 1 :] if e == "frame")
    assert frames_after_boop >= 1, (
        f"capture must start after boop returns; got 0 frames after boop. events={events}"
    )

    # Ack runs and the dispatch is the async variant (i.e. concurrent with ack).
    assert "ack" in events, f"post-capture canned ack must fire; events={events}"
    assert any(
        isinstance(e, tuple) and e[0] == "dispatch_async" for e in events
    ), f"alsa mode must use dispatch_async (concurrent with ack); events={events}"
    assert not any(
        isinstance(e, tuple) and e[0] == "dispatch_sync_unexpected" for e in events
    ), f"alsa mode must NOT block on synchronous dispatch; events={events}"


def test_fixture_mode_does_not_play_boop(monkeypatch):
    """Fixture mode is a self-contained CI/laptop path: no boop, no /listening/start."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    cfg = _fixture_cfg(RADIO4_WAV)
    events: list = []

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _FakeOkResponse()

    def fake_play_boop_blocking():
        events.append("boop")

    def fake_play_canned_ack():
        events.append("ack")

    def fake_dispatch(cfg_arg, wav_bytes, *, confidence, turn_id=""):
        events.append(("dispatch", len(wav_bytes)))

    with monkeypatch.context() as m:
        m.setattr(wakeword, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(wakeword.requests, "post", fake_post)
        m.setattr(wakeword, "play_boop_blocking", fake_play_boop_blocking)
        m.setattr(wakeword, "play_canned_ack", fake_play_canned_ack)
        m.setattr(wakeword, "dispatch", fake_dispatch)
        wakeword.run_loop(cfg)

    assert "boop" not in events, (
        f"fixture mode must NOT play the boop (preserves existing contract); events={events}"
    )
    # And /listening/start is skipped in fixture mode by the existing contract.
    assert not any(
        isinstance(e, tuple) and e[0] == "post" for e in events
    ), f"fixture mode must skip /listening/start; events={events}"


def test_play_boop_blocking_warns_when_asset_missing(monkeypatch, caplog):
    """If the `boop` id is absent from the canned manifest, log a WARN
    and return — never raise. Capture proceeds without the cue.
    """
    played: list[Path] = []

    def fake_play_wav_blocking(path):
        played.append(path)

    with monkeypatch.context() as m:
        m.setattr(wakeword, "_CANNED_BY_ID", {})  # boop missing
        m.setattr(wakeword, "_play_wav_blocking", fake_play_wav_blocking)
        with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
            wakeword.play_boop_blocking()

    assert played == [], "must not attempt playback when boop asset is missing"
    assert any("boop" in r.message.lower() for r in caplog.records), (
        f"expected a WARN mentioning the missing boop asset; "
        f"got {[r.message for r in caplog.records]}"
    )


def test_play_boop_blocking_dispatches_to_play_wav_blocking_when_present(monkeypatch, tmp_path):
    """play_boop_blocking must route through _play_wav_blocking so the
    foreground waits for PortAudio to fully drain the buffer (host-passthrough
    audio has ~100-200 ms stream-open latency; returning sooner would let
    capture open before the audible tone has played).
    """
    fake_wav = tmp_path / "boop.wav"
    fake_wav.write_bytes(b"RIFF")
    played: list[Path] = []

    def fake_play_wav_blocking(path):
        played.append(path)

    with monkeypatch.context() as m:
        m.setattr(wakeword, "_CANNED_BY_ID", {"boop": fake_wav})
        m.setattr(wakeword, "_play_wav_blocking", fake_play_wav_blocking)
        wakeword.play_boop_blocking()

    assert played == [fake_wav], (
        f"play_boop_blocking must call _play_wav_blocking(boop_path); got {played}"
    )
