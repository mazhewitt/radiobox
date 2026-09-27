"""Seam S3 (.scratch/architecture-debt-survey/09): the chime warm-up flag comes
from the Config that reaches the chime path (not a second env parse in
chime.py), and canned/manifest.toml is parsed once into both views."""
from __future__ import annotations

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
import chime_control
import http_server


def _write_mono16_wav(path: Path, rate: int = 16000, n: int = 800) -> None:
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(rate)
        wf.writeframes(np.full(n, 500, dtype=np.int16).tobytes())


class _FakeProc:
    returncode = 0

    def poll(self):
        return None

    def wait(self, timeout=None):
        return 0

    def kill(self):
        pass


@pytest.fixture
def chime_wav(tmp_path, monkeypatch):
    monkeypatch.setattr(chime, "CHIME_DIR", tmp_path)
    wav = tmp_path / "timer-fire.wav"
    _write_mono16_wav(wav)
    return wav


def _capture_popen(monkeypatch):
    captured = {}

    def _fake_popen(cmd, **kwargs):
        captured["cmd"] = list(cmd)
        return _FakeProc()

    monkeypatch.setattr(chime.subprocess, "Popen", _fake_popen)
    return captured


# ---- flag plumbing: cfg.warmup_enabled reaches every chime backend ----


@pytest.mark.parametrize("enabled", [True, False])
def test_flag_reaches_aplay_backend(enabled, chime_wav, make_cfg, monkeypatch):
    # The env must not matter any more: set it to the OPPOSITE of the cfg.
    monkeypatch.setenv("RADIOBOX_WARMUP_ENABLED", "false" if enabled else "true")
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", False)
    monkeypatch.setattr(chime, "_play_chime_via_sounddevice", lambda path, **kw: None)
    captured = _capture_popen(monkeypatch)
    cfg = make_cfg(warmup_enabled=enabled)

    chime_control.play_chime_blocking("timer-fire.wav", warmup_enabled=cfg.warmup_enabled)

    played = captured["cmd"][-1]
    assert ("radiobox-chime-lead-" in played) is enabled
    assert (played == str(chime_wav)) is (not enabled)


@pytest.mark.parametrize("enabled", [True, False])
def test_flag_reaches_pwplay_backend(enabled, chime_wav, make_cfg, monkeypatch):
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    captured = {}

    def _fake_popen(cmd, **kwargs):
        captured["cmd"] = list(cmd)
        return _FakeProc()

    monkeypatch.setattr(audio_playback.subprocess, "Popen", _fake_popen)
    cfg = make_cfg(warmup_enabled=enabled)

    chime_control.play_chime_blocking("timer-fire.wav", warmup_enabled=cfg.warmup_enabled)

    played = captured["cmd"][-1]
    assert ("radiobox-chime-lead-" in played) is enabled


@pytest.mark.parametrize("enabled", [True, False])
def test_flag_reaches_sounddevice_backend(enabled, chime_wav, make_cfg, monkeypatch):
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", False)
    monkeypatch.setattr(audio_playback, "_device_default_samplerate", lambda: None)
    played = {}
    monkeypatch.setattr(chime.sd, "play", lambda arr, samplerate: played.update(n=len(arr)))
    monkeypatch.setattr(chime.sd, "wait", lambda: None)
    cfg = make_cfg(warmup_enabled=enabled)

    result = chime_control.play_chime_blocking("timer-fire.wav", warmup_enabled=cfg.warmup_enabled)

    assert result is not None and result["completed"] is True
    lead = len(chime._warmup_lead_in_pcm(16000))
    assert played["n"] == (800 + lead if enabled else 800)


@pytest.mark.parametrize("enabled", [True, False])
def test_chime_start_endpoint_passes_cfg_flag(enabled, make_cfg):
    port = 18190 + int(enabled)
    cfg = make_cfg(warmup_enabled=enabled)
    threading.Thread(
        target=http_server.run_health_server, args=(cfg,), kwargs={"port": port}, daemon=True
    ).start()
    time.sleep(0.2)
    seen = {}

    def fake_play(wav_file, **kwargs):
        seen.update(kwargs)
        return {"completed": True, "interrupted": False, "played_ms": 1}

    with mock.patch.object(chime_control, "play_chime_blocking", side_effect=fake_play):
        resp = requests.post(
            f"http://127.0.0.1:{port}/chime/start", json={"wav_file": "x.wav"}, timeout=2
        )
    assert resp.status_code == 200
    assert seen == {"warmup_enabled": enabled}


def test_chime_module_no_longer_parses_the_env_flag():
    assert not hasattr(chime, "WARMUP_ENABLED")


# ---- single manifest load ----


def _canned_dir(tmp_path: Path, manifest: bytes, wavs=()) -> Path:
    (tmp_path / "manifest.toml").write_bytes(manifest)
    for w in wavs:
        (tmp_path / f"{w}.wav").write_bytes(b"RIFF")
    return tmp_path


def test_manifest_views_agree(tmp_path):
    d = _canned_dir(
        tmp_path,
        b'[acks]\nok = "Okay."\nsure = "Sure."\n[markers]\nboop = ""\ngone = ""\n',
        wavs=("ok", "sure", "boop"),
    )
    sections, by_id = canned._load_manifest_views(d)
    assert sections == {
        "acks": [d / "ok.wav", d / "sure.wav"],
        "markers": [d / "boop.wav"],
    }
    assert by_id == {"ok": d / "ok.wav", "sure": d / "sure.wav", "boop": d / "boop.wav"}
    assert sections == canned.load_canned_manifest(d)
    assert sorted(p for ps in sections.values() for p in ps) == sorted(by_id.values())


def test_manifest_parsed_once(tmp_path, monkeypatch):
    d = _canned_dir(tmp_path, b'[acks]\nok = "Okay."\n', wavs=("ok",))
    calls = []
    real = canned.tomllib.load
    monkeypatch.setattr(canned.tomllib, "load", lambda f: calls.append(1) or real(f))
    canned._load_manifest_views(d)
    assert len(calls) == 1


@pytest.mark.parametrize(
    "manifest",
    [b"[acks\nnot toml", b"\xff\xfe not utf-8"],
    ids=["toml_decode_error", "unicode_decode_error"],
)
def test_manifest_decode_error_falls_back_to_empty(tmp_path, manifest):
    d = _canned_dir(tmp_path, manifest)
    assert canned._load_manifest_views(d) == ({}, {})
    assert canned.load_canned_manifest(d) == {}


def test_manifest_missing_falls_back_to_empty(tmp_path):
    assert canned._load_manifest_views(tmp_path / "nope") == ({}, {})
