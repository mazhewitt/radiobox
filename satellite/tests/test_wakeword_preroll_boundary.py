"""Tests for voice-reliability/02-vad-short-command-endpointing.

A short imperative ("stop", "resume") spoken promptly after the wake word
can have its speech energy sitting mostly (or entirely) in the preroll
span, with only a fast-decaying tail crossing into the live capture window.
Two independent mechanisms address this:

1. `preroll_tail_has_speech` — detects continuous speech right up to the
   wake→capture boundary and relaxes window 1's `min_speech_ms` gate.
2. `prime_vad_with_preroll` — feeds the preroll audio through the SAME VAD
   instance window 1 will use (instead of a cold reset), so a boundary-
   straddling utterance scores realistically instead of artificially low.

Both use synthetic tone/silence audio (deterministic, real speech clips
can't go in the repo — see `.scratch/voice-reliability/
02-vad-short-command-endpointing.md`), following the tone-generation
convention in `test_wakeword_vad.py`.
"""
from __future__ import annotations

import logging
import wave
from pathlib import Path

import numpy as np
import pytest

import ack
import audio_playback
import canned
import config
import capture
import vad_capture
import dispatch
import detect_loop
import wakeword
from capture import VAD_CHUNK_SAMPLES
from vad_capture import (
    SileroVoiceActivityDetector,
    preroll_tail_has_speech,
    prime_vad_with_preroll,
)


def _tone(n_samples: int, *, amplitude: float = 0.4, freq: float = 300.0) -> np.ndarray:
    """VAD-positive synthetic "speech" signal, built as independent
    VAD_CHUNK_SAMPLES-sized tone bursts concatenated together (matching the
    `_tone_chunk` convention in test_wakeword_vad.py) rather than one
    continuous phase-coherent sine — a genuinely steady tone is NOT
    speech-like to Silero past the first couple of chunks (it decays fast),
    whereas per-chunk-reset bursts keep re-triggering the onset response
    the same way a real (formant-modulated) utterance would. n_samples is
    rounded down to a whole number of VAD_CHUNK_SAMPLES chunks.
    """
    n_chunks = max(1, n_samples // VAD_CHUNK_SAMPLES)
    t = np.arange(VAD_CHUNK_SAMPLES, dtype=np.float32) / capture.SAMPLE_RATE
    chunk = (np.sin(2 * np.pi * freq * t) * (amplitude * 32767)).astype(np.int16)
    return np.concatenate([chunk] * n_chunks)


def _silence(n_samples: int) -> np.ndarray:
    return np.zeros(n_samples, dtype=np.int16)


# --- preroll_tail_has_speech -------------------------------------------


def test_preroll_tail_has_speech_true_when_tone_reaches_boundary():
    """Continuous tone (VAD-positive) right up to the end of the preroll
    slice — the boundary-straddling case (911ce25a/0b112f9a in the corpus:
    command speech decaying across the wake→capture handoff)."""
    preroll = _tone(VAD_CHUNK_SAMPLES * 20)  # 640 ms, all speech
    assert preroll_tail_has_speech(preroll, threshold=0.5, boundary_ms=96) is True


def test_preroll_tail_has_speech_false_when_silence_at_boundary():
    """Speech early in the preroll, silence at the boundary — the 4acf1229
    case (command finished well before wake-detect fired). Must NOT count
    as boundary evidence."""
    preroll = np.concatenate(
        [_tone(VAD_CHUNK_SAMPLES * 8), _silence(VAD_CHUNK_SAMPLES * 12)]
    )
    assert preroll_tail_has_speech(preroll, threshold=0.5, boundary_ms=96) is False


def test_preroll_tail_has_speech_false_on_all_silence():
    """All-silence preroll (the false-wake corpus's typical profile) never
    counts as boundary evidence, regardless of boundary_ms."""
    preroll = _silence(VAD_CHUNK_SAMPLES * 20)
    assert preroll_tail_has_speech(preroll, threshold=0.5, boundary_ms=96) is False


def test_preroll_tail_has_speech_false_when_boundary_disabled():
    """boundary_ms <= 0 disables the mechanism unconditionally, even with
    a fully-speech preroll — the escape-hatch knob."""
    preroll = _tone(VAD_CHUNK_SAMPLES * 20)
    assert preroll_tail_has_speech(preroll, threshold=0.5, boundary_ms=0) is False


def test_preroll_tail_has_speech_false_on_empty_or_short_preroll():
    assert preroll_tail_has_speech(np.empty(0, dtype=np.int16), threshold=0.5, boundary_ms=96) is False
    # Shorter than one VAD chunk — no evidence either way.
    short = _tone(VAD_CHUNK_SAMPLES // 2)
    assert preroll_tail_has_speech(short, threshold=0.5, boundary_ms=96) is False


# --- prime_vad_with_preroll ----------------------------------------------


def test_prime_vad_with_preroll_warms_state_vs_cold_start():
    """The SAME trailing audio, fed to a VAD instance primed with preceding
    context, scores higher than fed to a cold instance — this is the
    mechanism (Silero is stateful/recurrent) that rescues a boundary-
    straddling command's first few post-wake chunks from being scored too
    low to satisfy the speech gate.
    """
    preroll = _tone(VAD_CHUNK_SAMPLES * 20)
    tail_chunk = preroll[-VAD_CHUNK_SAMPLES:].astype(np.float32) / 32768.0

    cold_vad = SileroVoiceActivityDetector()
    cold_prob = float(cold_vad.process_array(tail_chunk))

    primed_vad = SileroVoiceActivityDetector()
    prime_vad_with_preroll(primed_vad, preroll[:-VAD_CHUNK_SAMPLES])
    primed_prob = float(primed_vad.process_array(tail_chunk))

    assert primed_prob > cold_prob, (
        f"priming should raise the score for continuing speech: "
        f"cold={cold_prob:.3f} primed={primed_prob:.3f}"
    )


def test_prime_vad_with_preroll_noop_on_empty_preroll():
    """An empty preroll slice (e.g. service just started) must not raise —
    priming is a best-effort optimisation, never a hard dependency."""
    vad = SileroVoiceActivityDetector()
    prime_vad_with_preroll(vad, np.empty(0, dtype=np.int16))  # must not raise


def test_prime_vad_with_preroll_swallows_process_errors(monkeypatch, caplog):
    """A VAD failure during priming logs WARN and falls back to cold-start
    rather than blocking capture-open."""
    vad = SileroVoiceActivityDetector()

    def boom(_sub):
        raise RuntimeError("boom")

    monkeypatch.setattr(vad, "process_array", boom)
    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        prime_vad_with_preroll(vad, _tone(VAD_CHUNK_SAMPLES * 4))
    assert any("priming" in r.message.lower() for r in caplog.records)


# --- load_config wiring ----------------------------------------------------


def _set_required_load_config_env(monkeypatch):
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://127.0.0.1:9999")
    monkeypatch.setenv("RADIOBOX_WAKE_INPUT", "alsa")


def test_load_config_preroll_boundary_defaults(monkeypatch):
    _set_required_load_config_env(monkeypatch)
    for name in (
        "RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS",
        "RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL",
    ):
        monkeypatch.delenv(name, raising=False)

    cfg = config.load_config()

    assert cfg.vad_preroll_boundary_ms == config.DEFAULT_VAD_PREROLL_BOUNDARY_MS
    assert cfg.vad_prime_from_preroll is True


def test_load_config_preroll_boundary_env_overrides(monkeypatch):
    _set_required_load_config_env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS", "0")
    monkeypatch.setenv("RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL", "false")

    cfg = config.load_config()

    assert cfg.vad_preroll_boundary_ms == 0
    assert cfg.vad_prime_from_preroll is False


# --- run_loop wiring: relaxed gate + priming used for window 1 only -------


class _OneShotWakeModel:
    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.9}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _FakeOkResponse:
    status_code = 200

    def raise_for_status(self):
        pass

    def json(self):
        return {"result": {}}


def _alsa_cfg(**overrides) -> config.Config:
    base = dict(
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
        vad_tail_ms=300,
        vad_no_speech_ms=500,
        vad_threshold=0.5,
        vad_min_speech_ms=200,
        vad_preroll_boundary_ms=96,
        vad_prime_from_preroll=True,
    )
    base.update(overrides)
    return config.Config(**base)


def test_window1_min_speech_relaxed_when_preroll_boundary_speech(monkeypatch):
    """When preroll_tail_has_speech is True, window 1's vad_endpointed_capture
    call must be invoked with min_speech_ms=0 (the relaxed gate) — verified
    by stubbing vad_endpointed_capture and inspecting the kwargs it receives.
    """
    cfg = _alsa_cfg()
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(50)
    ]

    calls: list[dict] = []

    def fake_vad_capture(frames_arg, vad_arg, **kwargs):
        calls.append(kwargs)
        # Terminal no-speech bail so run_loop exits after one wake turn
        # (StopIteration on the next frame read ends the loop).
        return ([], False, 0, True, None)

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(vad_capture, "vad_endpointed_capture", fake_vad_capture)
        m.setattr(vad_capture, "preroll_tail_has_speech", lambda *a, **k: True)
        m.setattr(canned, "late_boop_available", lambda: False)
        detect_loop.run_loop(cfg)

    assert calls, "expected at least one vad_endpointed_capture call"
    assert calls[0]["min_speech_ms"] == 0, (
        f"window 1 must relax the gate when preroll boundary speech is "
        f"present; got {calls[0]}"
    )


def test_window1_min_speech_unchanged_when_no_preroll_boundary_speech(monkeypatch):
    """When preroll_tail_has_speech is False, window 1 keeps the configured
    (non-relaxed) min_speech_ms — no behaviour change for the normal case."""
    cfg = _alsa_cfg(vad_min_speech_ms=200)
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(50)
    ]

    calls: list[dict] = []

    def fake_vad_capture(frames_arg, vad_arg, **kwargs):
        calls.append(kwargs)
        return ([], False, 0, True, None)

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(vad_capture, "vad_endpointed_capture", fake_vad_capture)
        m.setattr(vad_capture, "preroll_tail_has_speech", lambda *a, **k: False)
        m.setattr(canned, "late_boop_available", lambda: False)
        detect_loop.run_loop(cfg)

    assert calls and calls[0]["min_speech_ms"] == 200


def test_window1_priming_skipped_when_disabled(monkeypatch):
    """vad_prime_from_preroll=False must skip prime_vad_with_preroll
    entirely — the escape-hatch knob works."""
    cfg = _alsa_cfg(vad_prime_from_preroll=False)
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(50)
    ]

    prime_calls: list = []

    def fake_prime(vad_arg, preroll_arg):
        prime_calls.append(preroll_arg)

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(vad_capture, "prime_vad_with_preroll", fake_prime)
        m.setattr(canned, "late_boop_available", lambda: False)
        detect_loop.run_loop(cfg)

    assert prime_calls == [], "priming must be skipped when the knob is off"


def test_window1_priming_invoked_when_enabled(monkeypatch):
    """Positive-path mirror of the disabled-case test above:
    vad_prime_from_preroll=True (the default) must actually call
    prime_vad_with_preroll with the preroll slice — without this test, an
    inverted/dead condition in the driver would still pass the file."""
    cfg = _alsa_cfg(vad_prime_from_preroll=True)
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(50)
    ]

    prime_calls: list = []

    def fake_prime(vad_arg, preroll_arg):
        prime_calls.append(preroll_arg)

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(vad_capture, "prime_vad_with_preroll", fake_prime)
        m.setattr(canned, "late_boop_available", lambda: False)
        detect_loop.run_loop(cfg)

    assert len(prime_calls) == 1, (
        f"expected exactly one prime_vad_with_preroll call when the knob "
        f"is enabled; got {prime_calls}"
    )


# --- fixture-mode scoping (both mechanisms are alsa-only) ------------------


def _fixture_cfg(fixture_path: Path, **overrides) -> config.Config:
    base = dict(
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
        vad_tail_ms=300,
        vad_no_speech_ms=500,
        vad_threshold=0.5,
        vad_min_speech_ms=200,
        vad_preroll_boundary_ms=96,
        vad_prime_from_preroll=True,
    )
    base.update(overrides)
    return config.Config(**base)


def test_fixture_mode_never_invokes_preroll_boundary_check_or_priming(monkeypatch, tmp_path):
    """Both new mechanisms are alsa-only: fixture mode has no real preroll
    ring buffer (no continuous mic stream, no `/listening/start`, no boop),
    so window 1 must behave exactly as it did before this change — the
    boundary check and priming call must never fire, regardless of
    whatever incidental content happens to be in the preroll buffer built
    from fixture audio. This keeps the existing "late-boop suppressed in
    fixture mode" behaviour mode-determined, not content-dependent.
    """
    # A short WAV so fixture_frames() has at least one frame to yield.
    fixture_wav = tmp_path / "wake.wav"
    with wave.open(str(fixture_wav), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(
            np.zeros(capture.FRAME_SAMPLES * 3, dtype=np.int16).tobytes()
        )

    cfg = _fixture_cfg(fixture_wav)

    boundary_calls: list = []
    prime_calls: list = []

    def fake_boundary(*a, **k):
        boundary_calls.append((a, k))
        return False

    def fake_prime(vad_arg, preroll_arg):
        prime_calls.append(preroll_arg)

    with monkeypatch.context() as m:
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(vad_capture, "preroll_tail_has_speech", fake_boundary)
        m.setattr(vad_capture, "prime_vad_with_preroll", fake_prime)
        detect_loop.run_loop(cfg)

    assert boundary_calls == [], (
        "preroll_tail_has_speech must never be called in fixture mode"
    )
    assert prime_calls == [], (
        "prime_vad_with_preroll must never be called in fixture mode"
    )


# --- probe VAD reuse (avoid a fresh ONNX session per wake) -----------------


def test_preroll_tail_has_speech_reuses_supplied_probe_vad(monkeypatch):
    """When a probe_vad is supplied, preroll_tail_has_speech must reset and
    reuse it rather than constructing a fresh SileroVoiceActivityDetector
    (a new ONNX session) — the hot-path cost this parameter exists to
    avoid on every single wake event."""
    construct_calls = {"n": 0}
    real_ctor = vad_capture.SileroVoiceActivityDetector

    def counting_ctor(*a, **k):
        construct_calls["n"] += 1
        return real_ctor(*a, **k)

    probe = vad_capture.SileroVoiceActivityDetector()
    reset_calls: list = []
    real_reset = probe.reset

    def counting_reset():
        reset_calls.append(1)
        real_reset()

    monkeypatch.setattr(probe, "reset", counting_reset)

    preroll = _tone(VAD_CHUNK_SAMPLES * 20)

    with monkeypatch.context() as m:
        m.setattr(vad_capture, "SileroVoiceActivityDetector", counting_ctor)
        result = preroll_tail_has_speech(
            preroll, threshold=0.5, boundary_ms=96, probe_vad=probe
        )

    assert construct_calls["n"] == 0, (
        "supplying probe_vad must not construct a new SileroVoiceActivityDetector"
    )
    assert reset_calls == [1], "the supplied probe_vad must be reset exactly once"
    assert result is True


# --- double-bail spoken cue ("I didn't catch that") -----------------------


def test_play_didnt_catch_that_warns_when_asset_missing(monkeypatch, caplog):
    """Mirrors play_late_boop's failure tolerance: missing manifest entry
    logs WARN and returns — never crashes the give-up path."""
    played: list[Path] = []

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {})
        m.setattr(audio_playback, "_play_wav_blocking", lambda path: played.append(path))
        m.setattr(canned, "_DIDNT_CATCH_THAT_MISSING_WARNED", False)
        with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
            canned.play_didnt_catch_that()

    assert played == []
    assert any(
        "didn't catch that" in r.message.lower() or "didnt-catch-that" in r.message.lower()
        for r in caplog.records
    ), f"expected a WARN mentioning the missing cue; got {[r.message for r in caplog.records]}"


def test_play_didnt_catch_that_dispatches_in_background_when_present(monkeypatch, tmp_path):
    fake_wav = tmp_path / "i-didnt-catch-that.wav"
    fake_wav.write_bytes(b"RIFF")
    played: list[Path] = []

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {"i-didnt-catch-that": fake_wav})
        m.setattr(audio_playback, "_play_wav_blocking", lambda path: played.append(path))
        canned.play_didnt_catch_that()
        # Background thread — give it a moment to run.
        import time as _time

        for _ in range(50):
            if played:
                break
            _time.sleep(0.01)

    assert played == [fake_wav]


def test_double_bail_plays_didnt_catch_that(monkeypatch):
    """After both windows no-speech-bail, the give-up branch must play the
    "I didn't catch that" cue exactly once — the programme-design rule
    that a double bail ends with a spoken cue, not silence."""
    cfg = _alsa_cfg()
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(200)
    ]

    calls = {"n": 0}

    def fake_vad_capture(frames_arg, vad_arg, **kwargs):
        calls["n"] += 1
        # Both window 1 and window 2 bail with no speech.
        return ([], False, 0, True, None)

    cue_calls: list = []

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(vad_capture, "vad_endpointed_capture", fake_vad_capture)
        m.setattr(canned, "late_boop_available", lambda: True)
        m.setattr(canned, "play_late_boop", lambda: None)
        m.setattr(canned, "play_didnt_catch_that", lambda: cue_calls.append(1))
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        detect_loop.run_loop(cfg)

    assert cue_calls == [1], (
        f"expected exactly one play_didnt_catch_that call on double bail; "
        f"got {cue_calls}"
    )


def test_single_window_dispatch_does_not_play_didnt_catch_that(monkeypatch):
    """The cue must NOT fire when window 1 dispatches normally — only on
    the terminal double-bail give-up branch."""
    cfg = _alsa_cfg()
    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(50)
    ]

    def fake_vad_capture(frames_arg, vad_arg, **kwargs):
        return ([silence_frames[0]], True, 500, False, wakeword.time.monotonic_ns())

    cue_calls: list = []

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(silence_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(vad_capture, "vad_endpointed_capture", fake_vad_capture)
        m.setattr(dispatch, "dispatch_async", lambda *a, **k: None)
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda *a, **k: None)
        m.setattr(canned, "play_didnt_catch_that", lambda: cue_calls.append(1))
        detect_loop.run_loop(cfg)

    assert cue_calls == []
