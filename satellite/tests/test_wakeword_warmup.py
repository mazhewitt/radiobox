"""Wake-path speaker warm-up (openspec change `wake-speaker-warmup`).

The kitchen amplifier's line-in gate closes after sustained silence and takes
~1-2 s of signal to reopen, swallowing the head of the first spoken reply. On
wake detection the satellite plays a quiet warm-up signal into the kitchen sink
so the gate is already open when the reply arrives.

Contract under test:
- `start_warmup` spawns a killable `pw-play` (fire-and-forget) when enabled,
  the asset exists, and we're on the PipeWire path; no-op otherwise.
- `stop_warmup` kills an in-flight warm-up (result playback dispatched, or
  `/listening/start` reports audio was already playing); idempotent no-op
  otherwise.
- `run_loop` starts the warm-up at wake detection, before `/listen` dispatch,
  and never blocks on it.
- A no-speech bail leaves the warm-up to end at its natural asset length (no
  explicit stop, no lingering slot).
"""
from __future__ import annotations

import logging
import threading
import time
import wave
from pathlib import Path
from unittest import mock

import numpy as np
import pytest
import requests

import audio_playback
import canned
import chime
import capture
import vad_capture
import dispatch
import http_server
import detect_loop
import wakeword
import windows
import warmup
from config import Config
from tests.conftest import build_cfg


def _cfg(**overrides) -> Config:
    base = dict(
        vad_no_speech_ms=200,
        warmup_enabled=True,
    )
    base.update(overrides)
    return build_cfg(**base)


# ---- start_warmup primitive ----


def test_start_warmup_spawns_killable_pwplay(monkeypatch, tmp_path):
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(canned._CANNED_BY_ID, "warmup", asset)

    # The warm-up runs ~8 s; model that by blocking wait() until released, so
    # we can observe that start_warmup() returned *without* waiting for it.
    playing = threading.Event()
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = None
    fake_proc.communicate.side_effect = lambda *a, **k: (playing.wait(2.0), (b"", b""))[1]
    fake_proc.returncode = 0
    popen_args: list = []
    monkeypatch.setattr(
        warmup.subprocess, "Popen", lambda *a, **k: popen_args.append(a) or fake_proc
    )

    try:
        warmup.start_warmup(_cfg())

        assert len(popen_args) == 1, "warm-up spawns exactly one pw-play"
        cmd = popen_args[0][0]
        assert cmd[0] == "pw-play" and str(asset) in cmd, f"unexpected argv: {cmd}"
        # start_warmup returned while playback (wait) is still blocking in the
        # reaper thread → the calling thread did not block on it.
        assert warmup._warmup_process is fake_proc, "process registered in killable slot"
    finally:
        playing.set()  # let the reaper thread drain


def test_start_warmup_supersede_preserves_start_time_when_prior_still_running(
    monkeypatch, tmp_path
):
    """wake-warmup-boop-race retry-amplification fix: a rapid re-wake ("took
    a few goes") supersedes a still-running warm-up. The new pw-play process
    continues the SAME continuous poke into the kitchen sink — the gate's
    open-progress is cumulative from the FIRST start, not reset. Resetting it
    would make every retry pay a fresh full lead-in wait before its boop even
    though the amp has had signal the whole time."""
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(canned._CANNED_BY_ID, "warmup", asset)

    # Mock .wait() must actually block until released — otherwise the real
    # reaper thread races start_warmup() and clears the slot (and the
    # timestamp) the instant it's set, which is a test artifact rather than
    # the behaviour under test. Real pw-play processes block for ~8 s.
    playing1, playing2 = threading.Event(), threading.Event()
    first_proc = mock.Mock()
    first_proc.poll.return_value = None  # still running when superseded
    first_proc.communicate.side_effect = lambda *a, **k: (playing1.wait(2.0), (b"", b""))[1]
    first_proc.returncode = 0
    second_proc = mock.Mock()
    second_proc.poll.return_value = None
    second_proc.communicate.side_effect = lambda *a, **k: (playing2.wait(2.0), (b"", b""))[1]
    second_proc.returncode = 0
    procs = [first_proc, second_proc]
    monkeypatch.setattr(
        warmup.subprocess, "Popen", lambda *a, **k: procs.pop(0)
    )

    try:
        t0 = time.monotonic_ns()
        monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0)
        warmup.start_warmup(_cfg())
        assert warmup._warmup_started_ns == t0

        # A re-wake 400 ms later supersedes the still-running first poke.
        monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0 + 400_000_000)
        warmup.start_warmup(_cfg())

        assert warmup._warmup_process is second_proc, "new process registered"
        first_proc.kill.assert_called_once()
        assert warmup._warmup_started_ns == t0, (
            "superseding a STILL-RUNNING warm-up must preserve the original "
            "start time — the poke is continuous, so the gate clock is "
            "cumulative, not reset"
        )
    finally:
        playing1.set()
        playing2.set()


def test_start_warmup_supersede_restamps_when_prior_already_finished(
    monkeypatch, tmp_path
):
    """Contrast case: if the prior warm-up already ended (natural asset
    length reached, or already killed by stop_warmup), a fresh start_warmup
    is a genuinely NEW poke — stamp fresh, same as today."""
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(canned._CANNED_BY_ID, "warmup", asset)

    # first_proc has already exited (poll() -> 0) by the time it's superseded,
    # so its own (real) reaper thread races to clear the slot the instant
    # wait() returns — model that honestly with an Event so we control when
    # the reaper is allowed to observe the "natural end". second_proc must
    # stay "running" (blocking wait) so it isn't cleared before we assert.
    reaped1 = threading.Event()
    first_proc = mock.Mock()
    first_proc.poll.return_value = 0  # already exited
    first_proc.communicate.side_effect = lambda *a, **k: (reaped1.wait(2.0), (b"", b""))[1]
    first_proc.returncode = 0
    playing2 = threading.Event()
    second_proc = mock.Mock()
    second_proc.poll.return_value = None
    second_proc.communicate.side_effect = lambda *a, **k: (playing2.wait(2.0), (b"", b""))[1]
    second_proc.returncode = 0
    procs = [first_proc, second_proc]
    monkeypatch.setattr(
        warmup.subprocess, "Popen", lambda *a, **k: procs.pop(0)
    )

    try:
        t0 = time.monotonic_ns()
        monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0)
        warmup.start_warmup(_cfg())
        assert warmup._warmup_started_ns == t0

        t1 = t0 + 9_000_000_000  # long after the first poke's natural end
        monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t1)
        warmup.start_warmup(_cfg())

        assert warmup._warmup_process is second_proc
        first_proc.kill.assert_not_called(), "already-finished process isn't killed"
        assert warmup._warmup_started_ns == t1, (
            "a genuinely new poke (prior already ended) must stamp fresh"
        )
    finally:
        reaped1.set()
        playing2.set()


# spec: wake-word-loop/cold-turn-boop-waits-for-the-amplifier-gate
def test_warmup_gate_wait_after_supersede_reflects_cumulative_elapsed(
    monkeypatch, tmp_path
):
    """End-to-end of the retry-amplification fix: after a supersede of a
    still-running warm-up, `warmup_gate_wait_ns()` must account for time
    elapsed since the FIRST start, not restart the lead-in clock."""
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(canned._CANNED_BY_ID, "warmup", asset)
    monkeypatch.setattr(chime, "WARMUP_LEAD_IN_MS", 2000)

    playing1, playing2 = threading.Event(), threading.Event()
    first_proc = mock.Mock()
    first_proc.poll.return_value = None
    first_proc.communicate.side_effect = lambda *a, **k: (playing1.wait(2.0), (b"", b""))[1]
    first_proc.returncode = 0
    second_proc = mock.Mock()
    second_proc.poll.return_value = None
    second_proc.communicate.side_effect = lambda *a, **k: (playing2.wait(2.0), (b"", b""))[1]
    second_proc.returncode = 0
    procs = [first_proc, second_proc]
    monkeypatch.setattr(
        warmup.subprocess, "Popen", lambda *a, **k: procs.pop(0)
    )

    try:
        t0 = time.monotonic_ns()
        monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0)
        warmup.start_warmup(_cfg())  # first wake

        # Re-wake 1200 ms later supersedes the still-running first poke.
        monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0 + 1_200_000_000)
        warmup.start_warmup(_cfg())

        # Boop-gate check fires 100 ms after the supersede — 1300 ms have
        # elapsed since the FIRST start, so only ~700 ms of the 2000 ms
        # lead-in remains.
        monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0 + 1_300_000_000)
        wait_ns = warmup.warmup_gate_wait_ns()

        assert 600_000_000 <= wait_ns <= 800_000_000, (
            f"expected ~700 ms remaining (cumulative from first start), got {wait_ns}"
        )
    finally:
        playing1.set()
        playing2.set()


def test_start_warmup_noop_when_disabled(monkeypatch, tmp_path):
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(canned._CANNED_BY_ID, "warmup", asset)
    popen_called: list = []
    monkeypatch.setattr(warmup.subprocess, "Popen", lambda *a, **k: popen_called.append(a))

    warmup.start_warmup(_cfg(warmup_enabled=False))

    assert popen_called == [], "disabled warm-up spawns nothing"
    assert warmup._warmup_process is None


def test_start_warmup_noop_and_warns_once_when_asset_missing(monkeypatch, caplog):
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.delitem(canned._CANNED_BY_ID, "warmup", raising=False)
    popen_called: list = []
    monkeypatch.setattr(warmup.subprocess, "Popen", lambda *a, **k: popen_called.append(a))

    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        warmup.start_warmup(_cfg())

    assert popen_called == [], "missing asset spawns nothing"
    warns = [r for r in caplog.records if "warmup" in r.message.lower()]
    assert len(warns) == 1, f"expected a single warn-once, got {[r.message for r in warns]}"


def test_start_warmup_noop_off_pipewire(monkeypatch, tmp_path):
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", False)
    monkeypatch.setitem(canned._CANNED_BY_ID, "warmup", asset)
    popen_called: list = []
    monkeypatch.setattr(warmup.subprocess, "Popen", lambda *a, **k: popen_called.append(a))

    warmup.start_warmup(_cfg())

    assert popen_called == [], "warm-up is a pw-play/kitchen-sink concept; off pipewire it no-ops"


# ---- stop_warmup primitive ----


def test_stop_warmup_kills_running_process():
    proc = mock.Mock()
    proc.poll.return_value = None  # still running
    with warmup._warmup_lock:
        warmup._warmup_process = proc
    assert warmup.stop_warmup() is True
    proc.kill.assert_called_once()
    assert warmup._warmup_process is None


def test_stop_warmup_noop_when_idle():
    assert warmup.stop_warmup() is False


def test_stop_warmup_leaves_finished_process_alone():
    proc = mock.Mock()
    proc.poll.return_value = 0  # already exited at natural asset length
    with warmup._warmup_lock:
        warmup._warmup_process = proc
    assert warmup.stop_warmup() is False
    proc.kill.assert_not_called()


# ---- run_loop wiring: start before dispatch, never block ----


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


REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"


def test_run_loop_starts_warmup_at_wake_before_dispatch(monkeypatch):
    """Speech fixture → wake fires → warm-up starts, and it starts strictly
    before /listen dispatch (and dispatch still happens — warm-up never
    blocks the turn)."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    order: list[str] = []
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg: order.append("warmup"))
    monkeypatch.setattr(warmup, "stop_warmup", lambda: order.append("stop") or False)
    monkeypatch.setattr(
        dispatch, "dispatch",
        lambda cfg, wav, *, confidence, turn_id="", epoch=0: order.append("dispatch"),
    )
    monkeypatch.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())

    cfg = _cfg(input_mode="fixture", fixture_path=RADIO4_WAV)
    detect_loop.run_loop(cfg)

    assert "warmup" in order, "warm-up must start on wake"
    assert "dispatch" in order, "dispatch must still occur"
    assert order.index("warmup") < order.index("dispatch"), (
        f"warm-up must start before dispatch; order was {order}"
    )


def _silence_frames(n=3):
    return iter([np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(n)])


@pytest.mark.parametrize("field", ["paused", "chime_ducked"])
def test_run_loop_stops_warmup_when_audio_already_playing(monkeypatch, field):
    """`/listening/start` reporting paused/chime_ducked means the gate is
    already open — the warm-up is redundant and must be stopped."""
    calls: list[str] = []
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg: calls.append("start"))
    monkeypatch.setattr(warmup, "stop_warmup", lambda: calls.append("stop") or True)
    monkeypatch.setattr(capture, "alsa_frames", lambda device, **k: _silence_frames())

    class _Model:
        def predict(self, frame):
            return {"hey_jarvis": 0.9}

        def reset(self):
            pass

    class _Resp:
        status_code = 200
        text = ""

        def raise_for_status(self):
            pass

        def json(self):
            return {"ok": True, "result": {field: True, "epoch": 1}}

    monkeypatch.setattr(detect_loop, "Model", lambda wakeword_models: _Model())
    monkeypatch.setattr(dispatch.requests, "post", lambda url, **k: _Resp())

    detect_loop.run_loop(_cfg(input_mode="alsa", capture_ms=80))

    assert "start" in calls and "stop" in calls, (
        f"expected warm-up start then stop on {field}=True; got {calls}"
    )
    assert calls.index("start") < calls.index("stop")


def test_run_loop_does_not_stop_warmup_on_no_speech_bail(monkeypatch):
    """A no-speech bail (no result dispatched) leaves the warm-up to end at
    its natural asset length — no explicit stop."""
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    calls: list[str] = []
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg: calls.append("start"))
    monkeypatch.setattr(warmup, "stop_warmup", lambda: calls.append("stop") or False)
    monkeypatch.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())

    # Fixture mode + silence WAV → wake fires, VAD bails, no dispatch.
    import wave
    silence = REPO_ROOT / "satellite" / "tests" / "_tmp_silence_warmup.wav"
    samples = np.zeros(capture.SAMPLE_RATE * 2, dtype=np.int16)
    try:
        with wave.open(str(silence), "wb") as wf:
            wf.setnchannels(1)
            wf.setsampwidth(2)
            wf.setframerate(capture.SAMPLE_RATE)
            wf.writeframes(samples.tobytes())
        detect_loop.run_loop(_cfg(input_mode="fixture", fixture_path=silence))
    finally:
        silence.unlink(missing_ok=True)

    assert "start" in calls, "warm-up still starts on wake"
    assert "stop" not in calls, f"no explicit stop on no-speech bail; got {calls}"


# ---- HTTP handlers stop the warm-up when the result dispatches ----


def _start_server(cfg, port):
    t = threading.Thread(
        target=http_server.run_health_server, args=(cfg,), kwargs={"port": port}, daemon=True
    )
    t.start()
    time.sleep(0.2)
    return t


# ---- timer chime lead-in (both file-based backends) ----


def test_warmup_lead_in_pcm_is_band_limited_low_signal():
    rate = 16000
    lead = chime._warmup_lead_in_pcm(rate, lead_in_ms=2000, dbfs=-42.0)
    assert lead.dtype == np.int16
    assert len(lead) == rate * 2  # 2 s at 16 kHz
    # Energy present (not silence) but well below full scale.
    assert np.sqrt(np.mean(lead.astype(np.float64) ** 2)) > 0
    assert np.max(np.abs(lead)) < 32767 * 0.2


def test_warmup_lead_in_pcm_clamped_to_spec_ceiling():
    rate = 16000
    lead = chime._warmup_lead_in_pcm(rate, lead_in_ms=5000, dbfs=-42.0)
    # 5 s requested, but the 2.5 s spec ceiling clamps it.
    assert len(lead) <= rate * chime.WARMUP_MAX_LEAD_IN_MS // 1000


def _write_mono16_wav(path, rate, marker, n):
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(rate)
        wf.writeframes(np.full(n, marker, dtype=np.int16).tobytes())


def test_chime_aplay_backend_plays_lead_in_when_enabled(monkeypatch, tmp_path):
    """The aplay chime backend (fallback path) must play the lead-in-prefixed
    temp WAV, not the raw chime, when warm-up is enabled."""
    rate = 16000
    chime_wav = tmp_path / "timer-fire.wav"
    _write_mono16_wav(chime_wav, rate, 500, rate // 2)
    cfg = _cfg(warmup_enabled=True)

    captured = {}

    class _FakeProc:
        returncode = 0

        def poll(self):
            return None

        def wait(self, timeout=None):
            return 0

        def kill(self):
            pass

    def _fake_popen(cmd, **kwargs):
        captured["cmd"] = list(cmd)
        return _FakeProc()

    monkeypatch.setattr(warmup.subprocess, "Popen", _fake_popen)

    chime._play_chime_via_aplay(chime_wav, warmup_enabled=cfg.warmup_enabled)

    played = captured["cmd"][-1]
    assert played != str(chime_wav), "must play the lead-in-prefixed temp WAV, not the raw chime"
    assert "radiobox-chime-lead-" in played


def test_chime_aplay_backend_plays_raw_chime_when_disabled(monkeypatch, tmp_path):
    rate = 16000
    chime_wav = tmp_path / "timer-fire.wav"
    _write_mono16_wav(chime_wav, rate, 500, rate // 2)
    cfg = _cfg(warmup_enabled=False)

    captured = {}

    class _FakeProc:
        returncode = 0

        def poll(self):
            return None

        def wait(self, timeout=None):
            return 0

        def kill(self):
            pass

    def _fake_popen(cmd, **kwargs):
        captured["cmd"] = list(cmd)
        return _FakeProc()

    monkeypatch.setattr(warmup.subprocess, "Popen", _fake_popen)

    chime._play_chime_via_aplay(chime_wav, warmup_enabled=cfg.warmup_enabled)
    assert captured["cmd"][-1] == str(chime_wav), "disabled → play the raw chime unchanged"


def test_write_chime_with_lead_in_prepends_to_chime(tmp_path):
    # A 16 kHz mono chime with a recognisable tail marker.
    rate = 16000
    chime_frames = np.full(rate // 2, 999, dtype=np.int16)  # 0.5 s
    chime_wav = tmp_path / "timer-fire.wav"
    with wave.open(str(chime_wav), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(rate)
        wf.writeframes(chime_frames.tobytes())

    combined = chime._write_chime_with_lead_in(chime_wav)
    assert combined is not None
    try:
        with wave.open(str(combined)) as wf:
            assert wf.getframerate() == rate
            data = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
        lead_frames = int(rate * chime.WARMUP_LEAD_IN_MS / 1000)
        assert len(data) == lead_frames + len(chime_frames), "lead-in + chime, one stream"
        # Original chime is intact, verbatim, at the tail.
        assert data[lead_frames] == 999
    finally:
        combined.unlink(missing_ok=True)


def test_cancel_ack_handler_does_not_stop_warmup(monkeypatch):
    """`/cancel-ack` is POSTed by the orchestrator BEFORE Piper synthesis, so
    stopping the warm-up here would reopen the head-gap (synth + piper's own
    playback dispatch still take ~100-500 ms). The Piper path relies on the
    warm-up's bounded asset length instead — the handler must NOT stop it."""
    stopped: list = []
    monkeypatch.setattr(warmup, "stop_warmup", lambda: stopped.append(True) or False)
    _start_server(_cfg(), 18251)

    resp = requests.post("http://127.0.0.1:18251/cancel-ack", timeout=2)
    assert resp.status_code == 202
    assert not stopped, "cancel-ack (pre-synth) must not tear down the warm-up"


def test_follow_up_window_warms_before_its_reply(monkeypatch):
    """A follow-up (clarifying-question) answer is a fresh spoken turn with no
    preceding wake in this loop iteration — the gate may have re-armed while
    the user heard the prompt. `_run_follow_up_window` must warm the speaker
    before dispatching the reply."""
    import types

    from follow_up import FollowUpArm

    order: list[str] = []
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg: order.append("warmup"))

    def scripted_dispatch(cfg, wav_bytes, *, confidence, turn_id="", epoch=0, source="wakeword"):
        order.append("dispatch")
        return None  # resolving reply → window closes

    monkeypatch.setattr(dispatch, "dispatch", scripted_dispatch)
    # One captured utterance, then the loop ends.
    outcomes = [([np.zeros(800, dtype=np.int16)], True, 500, False, 123)]
    monkeypatch.setattr(
        vad_capture, "vad_endpointed_capture",
        lambda *a, **k: outcomes.pop(0) if outcomes else ([], False, 0, True, None),
    )

    arm = FollowUpArm(deadline_ns=wakeword.time.monotonic_ns() + 10_000_000_000, epoch=7)
    windows._run_follow_up_window(
        _cfg(input_mode="fixture"),
        iter([]),
        types.SimpleNamespace(reset=lambda: None),
        capture_frames=50,
        arm=arm,
        listen_token="tok",
    )

    assert order == ["warmup", "dispatch"], (
        f"follow-up reply must warm the speaker before dispatch; order was {order}"
    )


def test_play_canned_handler_stops_warmup(monkeypatch, tmp_path):
    stopped: list = []
    monkeypatch.setattr(warmup, "stop_warmup", lambda: stopped.append(True) or False)
    # Populate the id map so the handler passes its manifest-empty gate.
    asset = tmp_path / "playing_radio_4.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setitem(canned._CANNED_BY_ID, "playing_radio_4", asset)
    monkeypatch.setattr(canned, "play_canned_by_id", lambda phrase_id, epoch=0: True)
    _start_server(_cfg(), 18252)

    resp = requests.post("http://127.0.0.1:18252/play-canned/playing_radio_4", timeout=2)
    assert resp.status_code == 202
    assert stopped, "canned result incoming must stop the warm-up"


# ---- wake-warmup-boop-race: gate the late-boop on warm-up completion ----
#
# Bug: on the first wake after a long idle, the late-boop fired ~0.5-0.8 s
# after wake detection while the warm-up poke was still opening the A10's
# line-in gate — the boop was inaudible, the user got no cue, and the turn
# silently abandoned (turn e30056c6, 2026-07-14). Warm turns (poke completes
# in ~210 ms, or no warm-up needed) must see zero added latency.


def test_warmup_gate_wait_zero_when_no_warmup_ever_started():
    """Disabled / off-pipewire / asset-missing: nothing in the killable slot
    at all — a warm turn, zero wait."""
    assert warmup.warmup_gate_wait_ns() == 0


def test_warmup_gate_wait_zero_when_warmup_already_stopped(monkeypatch):
    """Audio was already playing → stop_warmup() cleared the slot before the
    boop path is ever reached — a warm turn, zero wait."""
    proc = mock.Mock()
    proc.poll.return_value = 0  # already exited / killed
    with warmup._warmup_lock:
        warmup._warmup_process = proc
        warmup._warmup_started_ns = time.monotonic_ns()
    assert warmup.warmup_gate_wait_ns() == 0


def test_warmup_gate_wait_positive_when_warmup_still_in_flight(monkeypatch):
    """Cold turn: the warm-up poke is still running when the boop would
    fire — must wait for the remainder of the gate-open lead-in."""
    monkeypatch.setattr(chime, "WARMUP_LEAD_IN_MS", 2000)
    proc = mock.Mock()
    proc.poll.return_value = None  # still running
    t0 = time.monotonic_ns()
    with warmup._warmup_lock:
        warmup._warmup_process = proc
        warmup._warmup_started_ns = t0

    # Simulate 600 ms having elapsed since the warm-up started (matches the
    # ~0.5-0.8 s late-boop-after-detect timing in the incident evidence).
    monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0 + 600_000_000)

    wait_ns = warmup.warmup_gate_wait_ns()
    assert wait_ns > 0, "warm-up still in flight must yield a positive wait"
    # Remaining should be ~1400 ms (2000 ms lead-in - 600 ms elapsed).
    assert 1_300_000_000 <= wait_ns <= 1_500_000_000, wait_ns


def test_warmup_gate_wait_zero_once_lead_in_has_elapsed(monkeypatch):
    """The warm-up process object is still technically running (hasn't hit
    its natural ~8 s asset length) but the gate-open lead-in ceiling has
    already passed — no further wait is owed."""
    monkeypatch.setattr(chime, "WARMUP_LEAD_IN_MS", 2000)
    proc = mock.Mock()
    proc.poll.return_value = None
    t0 = time.monotonic_ns()
    with warmup._warmup_lock:
        warmup._warmup_process = proc
        warmup._warmup_started_ns = t0
    monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0 + 3_000_000_000)

    assert warmup.warmup_gate_wait_ns() == 0


def test_warmup_gate_wait_clamped_to_spec_ceiling(monkeypatch):
    """Even if RADIOBOX_WARMUP_LEAD_IN_MS is misconfigured high, the wait is
    clamped to the spec's 2.5 s ceiling (WARMUP_MAX_LEAD_IN_MS)."""
    monkeypatch.setattr(chime, "WARMUP_LEAD_IN_MS", 5000)
    proc = mock.Mock()
    proc.poll.return_value = None
    t0 = time.monotonic_ns()
    with warmup._warmup_lock:
        warmup._warmup_process = proc
        warmup._warmup_started_ns = t0
    monkeypatch.setattr(wakeword.time, "monotonic_ns", lambda: t0)  # no time elapsed

    wait_ns = warmup.warmup_gate_wait_ns()
    assert wait_ns <= chime.WARMUP_MAX_LEAD_IN_MS * 1_000_000, wait_ns


# spec: wake-word-loop/cold-turn-boop-waits-for-the-amplifier-gate
def test_run_second_window_defers_boop_on_cold_turn(monkeypatch):
    """`_run_second_window` must wait out the gated remainder BEFORE playing
    the late-boop when a warm-up is still in flight, and the after-boop
    no-speech clock (the second VAD window) must only open once the boop has
    actually played."""
    order: list = []
    monkeypatch.setattr(warmup, "warmup_gate_wait_ns", lambda: 1_500_000_000)
    monkeypatch.setattr(canned, "play_late_boop", lambda: order.append("boop"))
    slept: list = []
    monkeypatch.setattr(wakeword.time, "sleep", lambda s: (slept.append(s), order.append("sleep"))[1] and None)

    def fake_vad_capture(*a, **k):
        order.append("second_window_capture")
        return ([], False, 0, True, None)

    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", fake_vad_capture)
    monkeypatch.setattr(dispatch, "post_listening_cancel", lambda cfg, token: None)

    import types

    windows._run_second_window(
        _cfg(),
        iter([]),
        types.SimpleNamespace(reset=lambda: None),
        capture_frames=50,
        turn_id="t1",
        best_score=0.9,
        wake_detect_ns=time.monotonic_ns(),
        listen_token="tok",
    )

    # "sleep" appears twice: once for the gate-wait we're adding, once for the
    # pre-existing fixed 0.25 s boop-drain grace — both must precede the
    # after-boop capture window opening.
    assert order == ["sleep", "boop", "sleep", "second_window_capture"], (
        f"gate-wait must happen before the boop, which must happen before the "
        f"after-boop capture window opens; order was {order}"
    )
    assert slept[0] == pytest.approx(1.5, abs=0.01), (
        f"must sleep for the full gated remainder before the boop; slept={slept}"
    )


# spec: wake-word-loop/warm-turn-boop-is-not-delayed
def test_run_second_window_no_extra_wait_on_warm_turn(monkeypatch):
    """When the warm-up already finished/stopped (or was never needed), the
    late-boop must fire immediately — no added latency versus current
    behaviour."""
    order: list = []
    monkeypatch.setattr(warmup, "warmup_gate_wait_ns", lambda: 0)
    monkeypatch.setattr(canned, "play_late_boop", lambda: order.append("boop"))
    monkeypatch.setattr(
        wakeword.time, "sleep", lambda s: order.append(("sleep", s))
    )

    def fake_vad_capture(*a, **k):
        order.append("second_window_capture")
        return ([], False, 0, True, None)

    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", fake_vad_capture)
    monkeypatch.setattr(dispatch, "post_listening_cancel", lambda cfg, token: None)

    import types

    windows._run_second_window(
        _cfg(),
        iter([]),
        types.SimpleNamespace(reset=lambda: None),
        capture_frames=50,
        turn_id="t1",
        best_score=0.9,
        wake_detect_ns=time.monotonic_ns(),
        listen_token="tok",
    )

    # The only sleep() call left is the existing fixed 0.25 s boop-drain
    # grace — no additional gate-wait sleep was inserted.
    sleep_calls = [e for e in order if isinstance(e, tuple) and e[0] == "sleep"]
    assert len(sleep_calls) == 1 and sleep_calls[0][1] == pytest.approx(0.25), (
        f"warm turn must add no extra wait beyond the existing boop-drain "
        f"grace; order={order}"
    )
    assert order[0] == "boop", (
        f"warm turn: boop must fire immediately, before any sleep; order={order}"
    )


# spec: wake-word-loop/cold-turn-boop-waits-for-the-amplifier-gate
def test_run_loop_cold_turn_defers_late_boop_until_gate_open(monkeypatch):
    """End-to-end (via run_loop): a wake with no speech, on a cold turn (the
    warm-up poke still running), must not play the late-boop until the
    gate-open lead-in has elapsed — reproduces turn e30056c6's silent
    abandonment if unfixed."""
    monkeypatch.setattr(chime, "WARMUP_LEAD_IN_MS", 2000)
    cfg = _cfg(input_mode="alsa", capture_ms=1000, vad_no_speech_ms=200)

    silence_frames = [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(30)
    ]

    class _Model:
        def __init__(self):
            self._fired = False

        def predict(self, frame):
            if not self._fired:
                self._fired = True
                return {"hey_jarvis": 0.99}
            return {"hey_jarvis": 0.0}

        def reset(self):
            pass

    class _Resp:
        status_code = 200
        text = ""

        def raise_for_status(self):
            pass

        def json(self):
            return {"ok": True, "result": {"epoch": 1}}

    # Fake a warm-up that is still in flight (poll() -> None, i.e. running)
    # when wake fires, so the gate-wait must kick in.
    fake_warmup_proc = mock.Mock()
    fake_warmup_proc.poll.return_value = None

    def fake_start_warmup(cfg_arg):
        with warmup._warmup_lock:
            warmup._warmup_process = fake_warmup_proc
            warmup._warmup_started_ns = time.monotonic_ns()

    order: list = []
    monkeypatch.setattr(warmup, "start_warmup", fake_start_warmup)
    monkeypatch.setattr(capture, "alsa_frames", lambda device, **k: iter(silence_frames))
    monkeypatch.setattr(detect_loop, "Model", lambda wakeword_models: _Model())
    monkeypatch.setattr(dispatch.requests, "post", lambda url, **k: _Resp())
    monkeypatch.setattr(canned, "_CANNED_BY_ID", {"boop": Path("/tmp/fake-boop.wav")})
    monkeypatch.setattr(canned, "play_late_boop", lambda: order.append("boop"))
    # Skip the fixed boop-drain grace so the test is fast; only the gate-wait
    # sleep is what we're verifying.
    real_sleep = time.sleep

    def fast_sleep(s):
        order.append(("sleep", round(s, 2)))

    monkeypatch.setattr(wakeword.time, "sleep", fast_sleep)

    detect_loop.run_loop(cfg)

    boop_idx = order.index("boop")
    gate_sleep_idx = next(
        i for i, e in enumerate(order)
        if isinstance(e, tuple) and e[0] == "sleep" and e[1] > 1.0
    )
    assert gate_sleep_idx < boop_idx, (
        f"cold turn must wait out the gate-open lead-in before the boop "
        f"fires; order={order}"
    )
