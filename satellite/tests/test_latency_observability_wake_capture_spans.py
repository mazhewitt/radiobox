"""latency-observability: the satellite's wake-turn spans, proven on the real
`handle_wake_turn` / `dispatch` code paths.

Every collaborator that would touch hardware, the network or audio playback is
replaced; the span helper itself is the real one writing to stderr, and each
test reads the raw stderr lines back.
"""
from __future__ import annotations

import json
import re
import uuid
from types import SimpleNamespace

import numpy as np
import requests

import ack
import canned
import capture
import dispatch
import span as span_mod
import vad_capture
import wake_turn
import warmup
import windows
from tests.conftest import build_cfg

WAKE_DETECT_NS = 50_000_000_000
ANSI_ESCAPE = re.compile(r"\x1b\[")


class _Resp:
    def __init__(self, status_code: int = 200):
        self.status_code = status_code
        self.text = ""

    def raise_for_status(self):
        pass

    def json(self):
        return {"result": {}}


class _Vad:
    def reset(self):
        pass


class _Recorder:
    """Fake `requests.post`: records every call, answers with `status`."""

    def __init__(self, status: int = 200, on_listen=None):
        self.calls: list[tuple[str, dict]] = []
        self.status = status
        self.on_listen = on_listen

    def __call__(self, url, **kwargs):
        self.calls.append((url, kwargs))
        if url.endswith("/listen") and self.on_listen is not None:
            self.on_listen()
        return _Resp(self.status)

    def listen_calls(self):
        return [(u, k) for u, k in self.calls if u.endswith("/listen")]


def _span_lines(stderr: str) -> list[str]:
    return [line for line in stderr.splitlines() if "radiobox.span/v1" in line]


def _spans(stderr: str) -> list[dict]:
    return [json.loads(line) for line in _span_lines(stderr)]


def _fixture_wav(tmp_path):
    import wave

    path = tmp_path / "wake.wav"
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(b"\x00\x00" * capture.FRAME_SAMPLES)
    return path


def _quiet_side_effects(m):
    m.setattr(warmup, "start_warmup", lambda cfg: None)
    m.setattr(warmup, "stop_warmup", lambda: None)
    m.setattr(ack, "play_tick", lambda *a, **k: None)
    m.setattr(ack, "schedule_deferred_ack", lambda *a, **k: None)


def _run_turn(cfg, *, best_score: float):
    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    wake_turn.handle_wake_turn(
        cfg,
        iter([silence.copy() for _ in range(10)]),
        _Vad(),
        boundary_probe_vad=_Vad(),
        preroll=vad_capture.PrerollBuffer(cfg.preroll_ms),
        capture_frames=10,
        best_score=best_score,
        wake_detect_ns=WAKE_DETECT_NS,
        clip_spool=None,
    )


# spec: latency-observability/satellite-generates-and-forwards-turn-id
def test_wake_turn_mints_uuid4_sends_it_on_listen_and_tags_its_spans(
    monkeypatch, capsys, tmp_path
):
    """WHEN a wake fires and the satellite POSTs /listen: the POST carries a
    fresh UUID v4 in X-Radiobox-Turn, and the satellite's spans carry it."""
    cfg = build_cfg(input_mode="fixture", fixture_path=_fixture_wav(tmp_path))
    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    post = _Recorder(200)
    turn_ids = []
    with monkeypatch.context() as m:
        _quiet_side_effects(m)
        m.setattr(requests, "post", post)
        m.setattr(
            vad_capture,
            "vad_endpointed_capture",
            lambda *a, **k: ([silence.copy()], True, 600, False,
                             WAKE_DETECT_NS + 300_000_000),
        )
        m.setattr(canned, "late_boop_available", lambda: True)
        for _ in range(2):
            _run_turn(cfg, best_score=0.91)
            turn_ids.append(
                post.listen_calls()[-1][1]["headers"]["X-Radiobox-Turn"]
            )

    assert len(post.listen_calls()) == 2
    for tid in turn_ids:
        assert uuid.UUID(tid).version == 4
        assert str(uuid.UUID(tid)) == tid
    assert turn_ids[0] != turn_ids[1], "each wake must mint a fresh turn id"

    spans = _spans(capsys.readouterr().err)
    by_turn = {tid: [s for s in spans if s["turn_id"] == tid] for tid in turn_ids}
    for tid in turn_ids:
        stages = sorted(s["stage"] for s in by_turn[tid])
        assert stages == ["wake.capture", "wake.dispatch"], (tid, spans)
    assert len(spans) == 4, spans


# spec: latency-observability/capture-span-emitted-on-every-wake
def test_wake_capture_span_emitted_once_ok_with_confidence_and_model(
    monkeypatch, capsys, tmp_path
):
    """WHEN the wake model fires and the buffer flushes cleanly: exactly one
    wake.capture span, ok=true, attrs carry wake_confidence and wake_model."""
    cfg = build_cfg(
        input_mode="fixture",
        fixture_path=_fixture_wav(tmp_path),
        model_name="hey_radiobox",
    )
    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    with monkeypatch.context() as m:
        _quiet_side_effects(m)
        m.setattr(requests, "post", _Recorder(200))
        m.setattr(
            vad_capture,
            "vad_endpointed_capture",
            lambda *a, **k: ([silence.copy()], True, 600, False,
                             WAKE_DETECT_NS + 300_000_000),
        )
        m.setattr(canned, "late_boop_available", lambda: True)
        _run_turn(cfg, best_score=0.87654)

    captures = [s for s in _spans(capsys.readouterr().err)
                if s["stage"] == "wake.capture"]
    assert len(captures) == 1, captures
    assert captures[0]["ok"] is True
    assert captures[0]["attrs"]["wake_confidence"] == 0.8765
    assert captures[0]["attrs"]["wake_model"] == "hey_radiobox"


class _ScriptedVad:
    """Fake VAD for the REAL `vad_endpointed_capture`: the n-th chunk it is
    asked about gets `prob_for(n)`, and every chunk advances a fake monotonic
    clock by one VAD chunk (32 ms), so the clock reading at any moment says
    which chunk is being processed. Records the clock at the first chunk it
    answered over `cross_at` so a test can check the stamp lands there."""

    def __init__(self, prob_for, clock, *, cross_at=0.5):
        self.prob_for = prob_for
        self.clock = clock
        self.cross_at = cross_at
        self.calls = 0
        self.first_cross_clock_ns = None

    def process_array(self, _chunk):
        self.calls += 1
        self.clock["ns"] += capture.VAD_CHUNK_MS * 1_000_000
        prob = self.prob_for(self.calls)
        if prob >= self.cross_at and self.first_cross_clock_ns is None:
            self.first_cross_clock_ns = self.clock["ns"]
        return prob

    def reset(self):
        pass


def _run_turn_with_vad(cfg, vad, *, frames: int):
    silence = np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
    wake_turn.handle_wake_turn(
        cfg,
        iter([silence.copy() for _ in range(frames)]),
        vad,
        boundary_probe_vad=_Vad(),
        preroll=vad_capture.PrerollBuffer(cfg.preroll_ms),
        capture_frames=frames,
        best_score=0.9,
        wake_detect_ns=WAKE_DETECT_NS,
        clip_spool=None,
    )


# spec: latency-observability/wake-to-command-gap-recorded-when-speech-is-captured
def test_wake_to_command_gap_is_exact_on_capture_and_capture_after_boop(
    monkeypatch, capsys, tmp_path
):
    """WHEN live capture sees a VAD chunk over threshold at a known offset
    after detect: the live-capture span's wake_to_command_gap_ms equals that
    offset in integer ms, for wake.capture AND wake.capture_after_boop.

    The real `vad_endpointed_capture` runs: it decides which chunk crossed
    threshold and stamps `time.monotonic_ns()` itself. Only the VAD model and
    the clock are scripted; the clock moves 32 ms per VAD chunk, so a stamp
    on any other chunk (a later speech chunk, the endpoint) would shift the
    gap by at least 32 ms."""
    chunk_ns = capture.VAD_CHUNK_MS * 1_000_000
    start_offset_ns = 100_000_000 + 700_000  # clock at capture open: +100.7 ms

    # (a) plain wake.capture: chunks 1..5 silent, chunk 6 is the first over
    # threshold, chunks 6..20 speech, then silence until the tail endpoints.
    # Stamp = detect + 100.7 ms + 6 * 32 ms = 292.7 ms -> 292.
    clock = {"ns": WAKE_DETECT_NS + start_offset_ns}
    vad = _ScriptedVad(lambda n: 0.99 if 6 <= n <= 20 else 0.0, clock)
    cfg = build_cfg(input_mode="fixture", fixture_path=_fixture_wav(tmp_path))
    with monkeypatch.context() as m:
        _quiet_side_effects(m)
        m.setattr(requests, "post", _Recorder(200))
        m.setattr(vad_capture, "time",
                  SimpleNamespace(monotonic_ns=lambda: clock["ns"]))
        m.setattr(canned, "late_boop_available", lambda: True)
        _run_turn_with_vad(cfg, vad, frames=200)
    assert vad.calls > 20, "capture must run past the speech to its endpoint"
    assert vad.first_cross_clock_ns == WAKE_DETECT_NS + start_offset_ns + 6 * chunk_ns
    plain = [s for s in _spans(capsys.readouterr().err)
             if s["stage"] == "wake.capture"]
    assert len(plain) == 1
    assert plain[0]["attrs"]["vad_endpointed"] is True
    assert plain[0]["attrs"]["wake_to_command_gap_ms"] == 292
    assert isinstance(plain[0]["attrs"]["wake_to_command_gap_ms"], int)

    # (b) window 1 hears nothing and bails (25 silent chunks = 800 ms) -> boop
    # -> window 2: 10 more silent chunks, then chunk 36 overall crosses.
    # Measured from the ORIGINAL detect: 100.7 ms + 36 * 32 ms = 1252.7 -> 1252.
    clock = {"ns": WAKE_DETECT_NS + start_offset_ns}
    w1_chunks = -(-build_cfg().vad_no_speech_ms // capture.VAD_CHUNK_MS)
    assert w1_chunks == 25
    vad = _ScriptedVad(lambda n: 0.99 if 36 <= n <= 50 else 0.0, clock)
    cfg = build_cfg()  # alsa: the late-boop path is live-capture only
    with monkeypatch.context() as m:
        _quiet_side_effects(m)
        m.setattr(requests, "post", _Recorder(200))
        m.setattr(vad_capture, "time",
                  SimpleNamespace(monotonic_ns=lambda: clock["ns"]))
        m.setattr(vad_capture, "preroll_tail_has_speech", lambda *a, **k: False)
        m.setattr(vad_capture, "prime_vad_with_preroll", lambda *a, **k: None)
        m.setattr(canned, "late_boop_available", lambda: True)
        m.setattr(canned, "play_late_boop", lambda: None)
        m.setattr(warmup, "warmup_gate_wait_ns", lambda: 0)
        m.setattr(windows.time, "sleep", lambda _s: None)
        m.setattr(dispatch, "dispatch_async", lambda *a, **k: None)
        _run_turn_with_vad(cfg, vad, frames=400)
    assert vad.first_cross_clock_ns == WAKE_DETECT_NS + start_offset_ns + 36 * chunk_ns
    spans = _spans(capsys.readouterr().err)
    first = [s for s in spans if s["stage"] == "wake.capture"]
    boop = [s for s in spans if s["stage"] == "wake.capture_after_boop"]
    assert len(first) == 1, spans
    assert first[0]["attrs"]["vad_no_speech_bailed"] is True
    assert "wake_to_command_gap_ms" not in first[0]["attrs"]
    assert len(boop) == 1, spans
    assert boop[0]["attrs"]["vad_endpointed"] is True
    assert boop[0]["attrs"]["wake_to_command_gap_ms"] == 1252
    assert isinstance(boop[0]["attrs"]["wake_to_command_gap_ms"], int)


# spec: latency-observability/dispatch-span-captures-network-round-trip
def test_dispatch_span_once_dur_covers_post_and_ok_tracks_2xx(monkeypatch, capsys):
    """WHEN the satellite POSTs the WAV to /listen: exactly one wake.dispatch
    span, dur_ms equals the POST round trip, ok true on 2xx and false
    otherwise."""
    clock = {"t": 1000.0}
    fake_time = SimpleNamespace(
        time_ns=span_mod.time.time_ns,
        monotonic=lambda: clock["t"],
    )

    def advance_250ms():
        clock["t"] += 0.25

    cfg = build_cfg()
    results = {}
    for status in (200, 204, 299, 300, 404, 503):
        post = _Recorder(status, on_listen=advance_250ms)
        with monkeypatch.context() as m:
            m.setattr(span_mod, "time", fake_time)
            m.setattr(dispatch.requests, "post", post)
            dispatch.dispatch(cfg, b"RIFF", confidence=0.9, turn_id=str(uuid.uuid4()))
        assert len(post.listen_calls()) == 1
        sp = [s for s in _spans(capsys.readouterr().err)
              if s["stage"] == "wake.dispatch"]
        assert len(sp) == 1, (status, sp)
        assert sp[0]["dur_ms"] == 250, (status, sp[0])
        results[status] = sp[0]["ok"]
    assert results == {200: True, 204: True, 299: True,
                       300: False, 404: False, 503: False}


# spec: latency-observability/span-line-starts-with-the-json-object-unprefixed
def test_satellite_span_line_is_bare_json_without_prefix_or_ansi(capsys):
    """WHEN the satellite emits a span: the raw stderr line begins with `{`,
    with no timestamp/level/target prefix and no ANSI escape codes."""
    with span_mod.with_turn_id(str(uuid.uuid4())):
        with span_mod.span("wake.capture", {"wake_model": "hey_jarvis"}):
            pass
    lines = [line for line in capsys.readouterr().err.splitlines() if line]
    assert len(lines) == 1, lines
    line = lines[0]
    assert line.startswith("{"), line
    assert line.endswith("}"), line
    assert not ANSI_ESCAPE.search(line) and "\x1b" not in line, line
    assert json.loads(line)["schema"] == "radiobox.span/v1"
