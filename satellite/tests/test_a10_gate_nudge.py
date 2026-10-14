"""A10 line-in gate nudge over the LinkPlay API (.scratch/wake-warmup-boop-race/02).

For hours-to-days at a time the A10's signal-sense gate ignores the -42 dBFS
warm-up poke ("deaf" spells), so the first boop/reply after a quiet spell is
swallowed. `setPlayerCmd:resume`, sent while the A10 sits stopped on line-in,
opened the gate silently 3/3 by ear during a deaf spell (2026-10-18).

Contract under test:
- `a10_gate.nudge` sends `resume` only when `getPlayerStatus` says
  `status=stop` AND `mode=60` (line-in). In any other mode `resume` would
  unpause whatever the A10 last streamed by itself.
- It runs in a background thread, never raises, and logs one
  `warmup.a10_nudge result=...` line per attempt.
- It is a no-op when disabled or when no host is configured.
- Every gate-opening moment nudges: `start_warmup` (wake + follow-up windows)
  and the `/chime/start` handler.
"""
from __future__ import annotations

import logging
import threading
import time

import requests

import a10_gate
import audio_playback
import chime_control
import config
import http_server
import warmup
from tests.conftest import build_cfg


def _cfg(httpserver, **overrides):
    base = dict(
        a10_gate_nudge_enabled=True,
        a10_host=httpserver.url_for("/").rstrip("/"),
    )
    base.update(overrides)
    return build_cfg(**base)


def _a10_reports(httpserver, status: str, mode: str) -> None:
    httpserver.expect_request(
        "/httpapi.asp", query_string="command=getPlayerStatus"
    ).respond_with_json({"status": status, "mode": mode, "vol": "100"})
    httpserver.expect_request(
        "/httpapi.asp", query_string="command=setPlayerCmd:resume"
    ).respond_with_data("OK")


def _commands_sent(httpserver) -> list[str]:
    return [req.args.get("command") for req, _resp in httpserver.log]


def _nudge_and_wait(cfg) -> None:
    thread = a10_gate.nudge(cfg)
    assert thread is not None, "an enabled nudge with a host must start a thread"
    thread.join(timeout=5)
    assert not thread.is_alive()


# ---- the nudge itself ----


def test_resume_sent_when_a10_is_stopped_on_line_in(httpserver, caplog):
    _a10_reports(httpserver, "stop", "60")
    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        _nudge_and_wait(_cfg(httpserver))

    assert _commands_sent(httpserver) == ["getPlayerStatus", "setPlayerCmd:resume"]
    assert any("warmup.a10_nudge result=sent" in r.getMessage() for r in caplog.records)


def test_no_resume_while_the_a10_is_already_playing(httpserver, caplog):
    _a10_reports(httpserver, "play", "60")
    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        _nudge_and_wait(_cfg(httpserver))

    assert _commands_sent(httpserver) == ["getPlayerStatus"]
    assert any(
        "warmup.a10_nudge result=skipped status=play mode=60" in r.getMessage()
        for r in caplog.records
    )


def test_no_resume_when_the_a10_is_off_line_in(httpserver, caplog):
    # Mode 31 = the A10's own Spotify Connect: `resume` would unpause it.
    _a10_reports(httpserver, "stop", "31")
    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        _nudge_and_wait(_cfg(httpserver))

    assert _commands_sent(httpserver) == ["getPlayerStatus"]
    assert any(
        "warmup.a10_nudge result=skipped status=stop mode=31" in r.getMessage()
        for r in caplog.records
    )


def test_unreachable_a10_logs_a_warning_and_does_not_raise(caplog):
    cfg = build_cfg(a10_gate_nudge_enabled=True, a10_host="http://127.0.0.1:9")
    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        _nudge_and_wait(cfg)

    warnings = [r for r in caplog.records if r.levelno == logging.WARNING]
    assert any("warmup.a10_nudge result=error" in r.getMessage() for r in warnings)


def test_nudge_returns_before_a_slow_a10_answers(httpserver):
    released = threading.Event()

    def slow_status(_request):
        released.wait(2.0)
        from werkzeug import Response

        return Response('{"status": "play", "mode": "60"}', content_type="application/json")

    httpserver.expect_request("/httpapi.asp").respond_with_handler(slow_status)
    started = time.monotonic()
    thread = a10_gate.nudge(_cfg(httpserver))
    elapsed = time.monotonic() - started
    released.set()
    thread.join(timeout=5)

    assert elapsed < 0.2, f"nudge must not block the wake path; took {elapsed:.3f} s"


def test_nudge_is_off_when_disabled(httpserver):
    assert a10_gate.nudge(_cfg(httpserver, a10_gate_nudge_enabled=False)) is None
    assert _commands_sent(httpserver) == []


def test_nudge_is_off_without_a_host():
    assert a10_gate.nudge(build_cfg(a10_gate_nudge_enabled=True, a10_host="")) is None


def test_bare_host_is_reached_over_https():
    # The A10 runs securemode=1: HTTPS on 443 with a self-signed cert.
    assert a10_gate._base_url("audio-pro.aduki.co.uk") == "https://audio-pro.aduki.co.uk"
    assert a10_gate._base_url("http://127.0.0.1:8080/") == "http://127.0.0.1:8080"


# ---- every gate-opening moment nudges ----


def test_start_warmup_nudges_the_a10(monkeypatch):
    nudged: list = []
    monkeypatch.setattr(a10_gate, "nudge", lambda cfg: nudged.append(cfg))
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", False)  # no poke spawned
    cfg = build_cfg(warmup_enabled=True, a10_gate_nudge_enabled=True, a10_host="a10")

    warmup.start_warmup(cfg)

    assert nudged == [cfg]


def test_chime_handler_nudges_the_a10_before_playing(monkeypatch):
    order: list[str] = []
    monkeypatch.setattr(a10_gate, "nudge", lambda cfg: order.append("nudge"))
    monkeypatch.setattr(
        chime_control,
        "play_chime_blocking",
        lambda wav, **kw: order.append("chime") or {"played": True},
    )
    cfg = build_cfg(warmup_enabled=True, a10_gate_nudge_enabled=True, a10_host="a10")
    threading.Thread(
        target=http_server.run_health_server, args=(cfg,), kwargs={"port": 18253}, daemon=True
    ).start()
    time.sleep(0.2)

    resp = requests.post(
        "http://127.0.0.1:18253/chime/start", json={"wav_file": "timer-fire.wav"}, timeout=2
    )

    assert resp.status_code == 200
    assert order == ["nudge", "chime"]


# ---- env -> Config ----


def _base_env(monkeypatch):
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://127.0.0.1:9999")
    monkeypatch.setenv("RADIOBOX_WAKE_INPUT", "alsa")
    monkeypatch.delenv("RADIOBOX_A10_GATE_NUDGE_ENABLED", raising=False)
    monkeypatch.delenv("RADIOBOX_A10_HOST", raising=False)


def test_load_config_nudge_defaults_off(monkeypatch):
    _base_env(monkeypatch)
    cfg = config.load_config()
    assert cfg.a10_gate_nudge_enabled is False
    assert cfg.a10_host == ""


def test_load_config_reads_the_nudge_env(monkeypatch):
    _base_env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_A10_GATE_NUDGE_ENABLED", "true")
    monkeypatch.setenv("RADIOBOX_A10_HOST", " audio-pro.aduki.co.uk ")
    cfg = config.load_config()
    assert cfg.a10_gate_nudge_enabled is True
    assert cfg.a10_host == "audio-pro.aduki.co.uk"
