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

import wakeword
from wakeword import Config


@pytest.fixture(autouse=True)
def _reset_warmup_state():
    """The warm-up handle is a module global; reset around every test."""
    def _clear():
        with wakeword._warmup_lock:
            wakeword._warmup_process = None
        wakeword._WARMUP_MISSING_WARNED = False

    _clear()
    yield
    _clear()


def _cfg(**overrides) -> Config:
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
        vad_no_speech_ms=200,
        warmup_enabled=True,
    )
    base.update(overrides)
    return Config(**base)


# ---- start_warmup primitive ----


def test_start_warmup_spawns_killable_pwplay(monkeypatch, tmp_path):
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(wakeword, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(wakeword._CANNED_BY_ID, "warmup", asset)

    # The warm-up runs ~8 s; model that by blocking wait() until released, so
    # we can observe that start_warmup() returned *without* waiting for it.
    playing = threading.Event()
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = None
    fake_proc.wait.side_effect = lambda: playing.wait(2.0)
    popen_args: list = []
    monkeypatch.setattr(
        wakeword.subprocess, "Popen", lambda *a, **k: popen_args.append(a) or fake_proc
    )

    try:
        wakeword.start_warmup(_cfg())

        assert len(popen_args) == 1, "warm-up spawns exactly one pw-play"
        cmd = popen_args[0][0]
        assert cmd[0] == "pw-play" and str(asset) in cmd, f"unexpected argv: {cmd}"
        # start_warmup returned while playback (wait) is still blocking in the
        # reaper thread → the calling thread did not block on it.
        assert wakeword._warmup_process is fake_proc, "process registered in killable slot"
    finally:
        playing.set()  # let the reaper thread drain


def test_start_warmup_noop_when_disabled(monkeypatch, tmp_path):
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(wakeword, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(wakeword._CANNED_BY_ID, "warmup", asset)
    popen_called: list = []
    monkeypatch.setattr(wakeword.subprocess, "Popen", lambda *a, **k: popen_called.append(a))

    wakeword.start_warmup(_cfg(warmup_enabled=False))

    assert popen_called == [], "disabled warm-up spawns nothing"
    assert wakeword._warmup_process is None


def test_start_warmup_noop_and_warns_once_when_asset_missing(monkeypatch, caplog):
    monkeypatch.setattr(wakeword, "PIPEWIRE_MODE", True)
    monkeypatch.delitem(wakeword._CANNED_BY_ID, "warmup", raising=False)
    popen_called: list = []
    monkeypatch.setattr(wakeword.subprocess, "Popen", lambda *a, **k: popen_called.append(a))

    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        wakeword.start_warmup(_cfg())
        wakeword.start_warmup(_cfg())

    assert popen_called == [], "missing asset spawns nothing"
    warns = [r for r in caplog.records if "warmup" in r.message.lower()]
    assert len(warns) == 1, f"expected a single warn-once, got {[r.message for r in warns]}"


def test_start_warmup_noop_off_pipewire(monkeypatch, tmp_path):
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(wakeword, "PIPEWIRE_MODE", False)
    monkeypatch.setitem(wakeword._CANNED_BY_ID, "warmup", asset)
    popen_called: list = []
    monkeypatch.setattr(wakeword.subprocess, "Popen", lambda *a, **k: popen_called.append(a))

    wakeword.start_warmup(_cfg())

    assert popen_called == [], "warm-up is a pw-play/kitchen-sink concept; off pipewire it no-ops"


# ---- stop_warmup primitive ----


def test_stop_warmup_kills_running_process():
    proc = mock.Mock()
    proc.poll.return_value = None  # still running
    with wakeword._warmup_lock:
        wakeword._warmup_process = proc
    assert wakeword.stop_warmup() is True
    proc.kill.assert_called_once()
    assert wakeword._warmup_process is None


def test_stop_warmup_noop_when_idle():
    assert wakeword.stop_warmup() is False


def test_stop_warmup_leaves_finished_process_alone():
    proc = mock.Mock()
    proc.poll.return_value = 0  # already exited at natural asset length
    with wakeword._warmup_lock:
        wakeword._warmup_process = proc
    assert wakeword.stop_warmup() is False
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
    monkeypatch.setattr(wakeword, "start_warmup", lambda cfg: order.append("warmup"))
    monkeypatch.setattr(wakeword, "stop_warmup", lambda: order.append("stop") or False)
    monkeypatch.setattr(
        wakeword, "dispatch",
        lambda cfg, wav, *, confidence, turn_id="", epoch=0: order.append("dispatch"),
    )
    monkeypatch.setattr(wakeword, "Model", lambda wakeword_models: _OneShotWakeModel())

    cfg = _cfg(input_mode="fixture", fixture_path=RADIO4_WAV)
    wakeword.run_loop(cfg)

    assert "warmup" in order, "warm-up must start on wake"
    assert "dispatch" in order, "dispatch must still occur"
    assert order.index("warmup") < order.index("dispatch"), (
        f"warm-up must start before dispatch; order was {order}"
    )


def _silence_frames(n=3):
    return iter([np.zeros(wakeword.FRAME_SAMPLES, dtype=np.int16) for _ in range(n)])


@pytest.mark.parametrize("field", ["paused", "chime_ducked"])
def test_run_loop_stops_warmup_when_audio_already_playing(monkeypatch, field):
    """`/listening/start` reporting paused/chime_ducked means the gate is
    already open — the warm-up is redundant and must be stopped."""
    calls: list[str] = []
    monkeypatch.setattr(wakeword, "start_warmup", lambda cfg: calls.append("start"))
    monkeypatch.setattr(wakeword, "stop_warmup", lambda: calls.append("stop") or True)
    monkeypatch.setattr(wakeword, "alsa_frames", lambda device, **k: _silence_frames())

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

    monkeypatch.setattr(wakeword, "Model", lambda wakeword_models: _Model())
    monkeypatch.setattr(wakeword.requests, "post", lambda url, **k: _Resp())

    wakeword.run_loop(_cfg(input_mode="alsa", capture_ms=80))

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
    monkeypatch.setattr(wakeword, "start_warmup", lambda cfg: calls.append("start"))
    monkeypatch.setattr(wakeword, "stop_warmup", lambda: calls.append("stop") or False)
    monkeypatch.setattr(wakeword, "Model", lambda wakeword_models: _OneShotWakeModel())

    # Fixture mode + silence WAV → wake fires, VAD bails, no dispatch.
    import wave
    silence = REPO_ROOT / "satellite" / "tests" / "_tmp_silence_warmup.wav"
    samples = np.zeros(wakeword.SAMPLE_RATE * 2, dtype=np.int16)
    try:
        with wave.open(str(silence), "wb") as wf:
            wf.setnchannels(1)
            wf.setsampwidth(2)
            wf.setframerate(wakeword.SAMPLE_RATE)
            wf.writeframes(samples.tobytes())
        wakeword.run_loop(_cfg(input_mode="fixture", fixture_path=silence))
    finally:
        silence.unlink(missing_ok=True)

    assert "start" in calls, "warm-up still starts on wake"
    assert "stop" not in calls, f"no explicit stop on no-speech bail; got {calls}"


# ---- HTTP handlers stop the warm-up when the result dispatches ----


def _start_server(cfg, port):
    t = threading.Thread(
        target=wakeword.run_health_server, args=(cfg,), kwargs={"port": port}, daemon=True
    )
    t.start()
    time.sleep(0.2)
    return t


# ---- timer chime lead-in (both file-based backends) ----


def test_warmup_lead_in_pcm_is_band_limited_low_signal():
    rate = 16000
    lead = wakeword._warmup_lead_in_pcm(rate, lead_in_ms=2000, dbfs=-42.0)
    assert lead.dtype == np.int16
    assert len(lead) == rate * 2  # 2 s at 16 kHz
    # Energy present (not silence) but well below full scale.
    assert np.sqrt(np.mean(lead.astype(np.float64) ** 2)) > 0
    assert np.max(np.abs(lead)) < 32767 * 0.2


def test_warmup_lead_in_pcm_clamped_to_spec_ceiling():
    rate = 16000
    lead = wakeword._warmup_lead_in_pcm(rate, lead_in_ms=5000, dbfs=-42.0)
    # 5 s requested, but the 2.5 s spec ceiling clamps it.
    assert len(lead) <= rate * wakeword.WARMUP_MAX_LEAD_IN_MS // 1000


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
    chime = tmp_path / "timer-fire.wav"
    _write_mono16_wav(chime, rate, 500, rate // 2)
    monkeypatch.setattr(wakeword, "WARMUP_ENABLED", True)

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

    monkeypatch.setattr(wakeword.subprocess, "Popen", _fake_popen)

    wakeword._play_chime_via_aplay(chime)

    played = captured["cmd"][-1]
    assert played != str(chime), "must play the lead-in-prefixed temp WAV, not the raw chime"
    assert "radiobox-chime-lead-" in played


def test_chime_aplay_backend_plays_raw_chime_when_disabled(monkeypatch, tmp_path):
    rate = 16000
    chime = tmp_path / "timer-fire.wav"
    _write_mono16_wav(chime, rate, 500, rate // 2)
    monkeypatch.setattr(wakeword, "WARMUP_ENABLED", False)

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

    monkeypatch.setattr(wakeword.subprocess, "Popen", _fake_popen)

    wakeword._play_chime_via_aplay(chime)
    assert captured["cmd"][-1] == str(chime), "disabled → play the raw chime unchanged"


def test_write_chime_with_lead_in_prepends_to_chime(tmp_path):
    # A 16 kHz mono chime with a recognisable tail marker.
    rate = 16000
    chime_frames = np.full(rate // 2, 999, dtype=np.int16)  # 0.5 s
    chime = tmp_path / "timer-fire.wav"
    with wave.open(str(chime), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(rate)
        wf.writeframes(chime_frames.tobytes())

    combined = wakeword._write_chime_with_lead_in(chime)
    assert combined is not None
    try:
        with wave.open(str(combined)) as wf:
            assert wf.getframerate() == rate
            data = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
        lead_frames = int(rate * wakeword.WARMUP_LEAD_IN_MS / 1000)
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
    monkeypatch.setattr(wakeword, "stop_warmup", lambda: stopped.append(True) or False)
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

    from wakeword import FollowUpArm

    order: list[str] = []
    monkeypatch.setattr(wakeword, "start_warmup", lambda cfg: order.append("warmup"))

    def scripted_dispatch(cfg, wav_bytes, *, confidence, turn_id="", epoch=0, source="wakeword"):
        order.append("dispatch")
        return None  # resolving reply → window closes

    monkeypatch.setattr(wakeword, "dispatch", scripted_dispatch)
    # One captured utterance, then the loop ends.
    outcomes = [([np.zeros(800, dtype=np.int16)], True, 500, False, 123)]
    monkeypatch.setattr(
        wakeword, "vad_endpointed_capture",
        lambda *a, **k: outcomes.pop(0) if outcomes else ([], False, 0, True, None),
    )

    arm = FollowUpArm(deadline_ns=wakeword.time.monotonic_ns() + 10_000_000_000, epoch=7)
    wakeword._run_follow_up_window(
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
    monkeypatch.setattr(wakeword, "stop_warmup", lambda: stopped.append(True) or False)
    # Populate the id map so the handler passes its manifest-empty gate.
    asset = tmp_path / "playing_radio_4.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setitem(wakeword._CANNED_BY_ID, "playing_radio_4", asset)
    monkeypatch.setattr(wakeword, "play_canned_by_id", lambda phrase_id, epoch=0: True)
    _start_server(_cfg(), 18252)

    resp = requests.post("http://127.0.0.1:18252/play-canned/playing_radio_4", timeout=2)
    assert resp.status_code == 202
    assert stopped, "canned result incoming must stop the warm-up"
