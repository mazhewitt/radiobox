"""run_loop → wake_clips integration: every wake detection spools a clip.

The clip (preroll + first capture window) must be saved on BOTH turn shapes:
speech-detected AND no-speech bail — the no-speech bails are exactly the
false-wake corpus the clips exist to collect.
"""
import wave
from pathlib import Path

import numpy as np
import pytest

import capture
import ack
import dispatch
import detect_loop
import wake_turn
from config import Config, DEFAULT_CLIP_PREROLL_MS
from vad_capture import PrerollBuffer
from tests.conftest import build_cfg

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


def _fixture_cfg(fixture_path: Path) -> Config:
    return build_cfg(
        input_mode="fixture",
        fixture_path=fixture_path,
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
    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


def _run(cfg, monkeypatch, clips_dir: Path):
    monkeypatch.setenv("RADIOBOX_WAKE_CLIPS_DIR", str(clips_dir))
    monkeypatch.delenv("RADIOBOX_WAKE_CLIPS_URL", raising=False)
    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda g, turn_id="": None)
        m.setattr(
            dispatch,
            "dispatch",
            lambda cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0: None,
        )
        detect_loop.run_loop(cfg)


def test_clip_saved_on_speech_turn(monkeypatch, tmp_path):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    clips_dir = tmp_path / "clips"
    _run(_fixture_cfg(RADIO4_WAV), monkeypatch, clips_dir)
    clips = list(clips_dir.glob("*.wav"))
    assert len(clips) == 1, f"expected one spooled clip, got {clips}"
    assert "c0.99" in clips[0].name


def test_clip_saved_on_no_speech_bail(monkeypatch, tmp_path):
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    clips_dir = tmp_path / "clips"
    _run(_fixture_cfg(silence_wav), monkeypatch, clips_dir)
    clips = list(clips_dir.glob("*.wav"))
    assert len(clips) == 1, (
        f"no-speech bails are the false-wake corpus and MUST spool a clip, got {clips}"
    )


def test_bailed_clip_carries_a_1500ms_tail_past_window_1(monkeypatch, tmp_path):
    """.scratch/satellite-post-wake-endpointing/01: the clip keeps 1500 ms of
    the mic audio the loop reads after window 1 closes, and records where
    window 1 ended, so a longer grace can be judged offline."""
    from tests.test_wake_clips import _window1_end

    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=4000)
    clips_dir = tmp_path / "clips"
    _run(_fixture_cfg(silence_wav), monkeypatch, clips_dir)
    (clip,) = list(clips_dir.glob("*.wav"))
    with wave.open(str(clip), "rb") as wf:
        n = wf.getnframes()
    end = _window1_end(clip)
    assert end is not None and 0 < end < capture.SAMPLE_RATE // 2
    assert n == end + capture.SAMPLE_RATE * 1500 // 1000


class _StubVad:
    """Never reports speech: drives the no-speech bail, which still spools."""

    def process_array(self, chunk):
        return 0.0

    def reset(self):
        pass


class _CapturingSpool:
    def __init__(self):
        self.preroll = None

    def begin_tail_clip(self, *, preroll, captured, turn_id, confidence):
        self.preroll = np.array(preroll, copy=True)
        self.captured = [np.array(c, copy=True) for c in captured]


def _fill_preroll(buf: PrerollBuffer, *, span_ms: int, wake_detect_ns: int) -> None:
    """Stamp `span_ms` of frames ending exactly at wake_detect_ns."""
    n = span_ms // capture.FRAME_MS
    for i in range(n):
        ts = wake_detect_ns - (n - i) * capture.FRAME_MS * 1_000_000
        buf.append(np.full(capture.FRAME_SAMPLES, i + 1, dtype=np.int16), ts)


def test_clip_preroll_spans_clip_preroll_ms_not_asr_preroll_ms(monkeypatch, tmp_path):
    """The corpus clip must carry `wake_clip_preroll_ms` of pre-detection
    audio, independently of the (shorter) ASR preroll.

    OpenWakeWord scores a ~1.4 s context window, and the detector fires
    96-700 ms AFTER the phrase ends. A 600 ms clip preroll therefore saves
    audio whose wake phrase is truncated: measured 2026-08-09 over the
    labelled 486-clip corpus, replaying it at the production config
    reproduced only 36 % of the true fires (median peak score 0.35 vs the
    0.72 gate) and 3 % of the false ones -- i.e. the corpus could not
    reproduce the detections it was collected to explain.
    """
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    cfg = _fixture_cfg(silence_wav)
    assert cfg.preroll_ms < cfg.wake_clip_preroll_ms, "fixture must exercise the split"

    wake_detect_ns = 10_000_000_000
    buf = PrerollBuffer(max(cfg.preroll_ms, cfg.wake_clip_preroll_ms))
    _fill_preroll(buf, span_ms=3000, wake_detect_ns=wake_detect_ns)
    spool = _CapturingSpool()

    with monkeypatch.context() as m:
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda g, turn_id="": None)
        m.setattr(
            dispatch,
            "dispatch",
            lambda cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0: None,
        )
        wake_turn.handle_wake_turn(
            cfg,
            iter([]),
            _StubVad(),
            boundary_probe_vad=_StubVad(),
            preroll=buf,
            capture_frames=1,
            best_score=0.99,
            wake_detect_ns=wake_detect_ns,
            clip_spool=spool,
        )

    assert spool.preroll is not None, "every wake must spool a clip"
    got_ms = spool.preroll.size * 1000 // capture.SAMPLE_RATE
    assert got_ms >= cfg.wake_clip_preroll_ms - capture.FRAME_MS, (
        f"clip preroll only {got_ms} ms; needs ~{cfg.wake_clip_preroll_ms} ms "
        "to contain the whole wake phrase (see docstring)"
    )
    assert got_ms > cfg.preroll_ms, "clip preroll must exceed the ASR preroll"


def test_asr_preroll_unchanged_by_the_longer_clip_buffer():
    """Widening the ring buffer for the corpus must not lengthen the audio
    the ASR sees -- slice_from filters on timestamp, so the 600 ms dispatch
    slice stays 600 ms."""
    wake_detect_ns = 10_000_000_000
    narrow = PrerollBuffer(600)
    wide = PrerollBuffer(DEFAULT_CLIP_PREROLL_MS)
    for buf in (narrow, wide):
        _fill_preroll(buf, span_ms=3000, wake_detect_ns=wake_detect_ns)

    cutoff = wake_detect_ns - 600 * 1_000_000
    assert np.array_equal(wide.slice_from(cutoff), narrow.slice_from(cutoff)), (
        "widening the ring buffer changed the audio the ASR receives"
    )


def test_no_clips_dir_means_disabled(monkeypatch, tmp_path):
    silence_wav = tmp_path / "silence.wav"
    _write_silence_wav(silence_wav, duration_ms=2000)
    monkeypatch.delenv("RADIOBOX_WAKE_CLIPS_DIR", raising=False)
    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(
            dispatch,
            "dispatch",
            lambda cfg_arg, wav_bytes, *, confidence, turn_id="", epoch=0: None,
        )
        detect_loop.run_loop(_fixture_cfg(silence_wav))
    # nothing to assert beyond "did not crash": disabled is the default


# ---- the clip tail never delays the turn ------------------------------------
#
# .scratch/satellite-post-wake-endpointing/01 scope 3: dispatch / late boop /
# window 2 must start exactly when they did before the tail existed. Asserted
# on CALL ORDER against a real ClipSpool, not on wall time: the clip write
# must come after the turn's next action, never before or instead of it.


def _order_harness(monkeypatch, tmp_path, *, bailed: bool):
    import requests

    import vad_capture
    import warmup
    import windows
    import wake_clips

    events: list = []
    spool = wake_clips.ClipSpool(spool_dir=tmp_path / "clips")
    real_save = spool.save

    def recording_save(**kw):
        events.append("clip")
        return real_save(**kw)

    spool.save = recording_save

    F = capture.FRAME_SAMPLES
    window1 = [np.full(F, 3, dtype=np.int16)] * 5

    def fake_capture(frames, vad, **kw):
        if bailed:
            return [], False, 0, True, None
        return list(window1), True, 1000, False, 1

    dispatched: dict = {}

    def fake_execute_dispatch(cfg, action, *, captured, **kw):
        events.append("dispatch")
        dispatched["captured"] = [np.array(c, copy=True) for c in captured]

    def fake_second_window(cfg, frames, vad, **kw):
        events.append("window2_open")
        for _ in range(25):  # window 2 reads the mic as usual
            next(frames)
        events.append("window2_done")

    def no_post(*a, **kw):
        raise requests.RequestException("offline")

    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", fake_capture)
    monkeypatch.setattr(vad_capture, "preroll_tail_has_speech", lambda *a, **k: False)
    monkeypatch.setattr(vad_capture, "prime_vad_with_preroll", lambda *a, **k: None)
    monkeypatch.setattr(wake_turn.requests, "post", no_post)
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg: None)
    monkeypatch.setattr(wake_turn.canned, "late_boop_available", lambda: True)
    monkeypatch.setattr(dispatch, "_execute_dispatch", fake_execute_dispatch)
    monkeypatch.setattr(windows, "_run_second_window", fake_second_window)

    frames = spool.tee_frames(iter([np.full(F, 8, dtype=np.int16)] * 60))
    wake_detect_ns = 10_000_000_000
    buf = PrerollBuffer(2000)
    _fill_preroll(buf, span_ms=2000, wake_detect_ns=wake_detect_ns)
    wake_turn.handle_wake_turn(
        build_cfg(input_mode="alsa", vad_no_speech_ms=800),
        frames,
        _StubVad(),
        boundary_probe_vad=_StubVad(),
        preroll=buf,
        capture_frames=50,
        best_score=0.99,
        wake_detect_ns=wake_detect_ns,
        clip_spool=spool,
    )
    return events, frames, dispatched, window1, spool


def test_dispatch_runs_before_the_tail_clip_is_written(monkeypatch, tmp_path):
    events, frames, dispatched, window1, spool = _order_harness(
        monkeypatch, tmp_path, bailed=False
    )
    assert events == ["dispatch"], (
        "dispatch must not wait on the clip tail; the clip is written later "
        f"from frames the loop reads anyway (got {events})"
    )
    # ASR payload is window 1 only -- no tail audio.
    assert len(dispatched["captured"]) == len(window1)
    assert all((c == 3).all() for c in dispatched["captured"])

    for _ in frames:  # the detect loop resumes reading
        pass
    assert events == ["dispatch", "clip"]
    (clip,) = list((tmp_path / "clips").glob("*.wav"))
    with wave.open(str(clip), "rb") as wf:
        data = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
    assert (data[-capture.SAMPLE_RATE * 1500 // 1000 :] == 8).all()


def test_window2_opens_before_the_tail_clip_is_written(monkeypatch, tmp_path):
    events, *_ = _order_harness(monkeypatch, tmp_path, bailed=True)
    assert events == ["window2_open", "clip", "window2_done"], (
        "the late-boop window must open on time; the tail is filled from the "
        f"frames window 2 itself reads (got {events})"
    )
