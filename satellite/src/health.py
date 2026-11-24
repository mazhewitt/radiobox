"""Health snapshot and audio-loop liveness for the wake-word service.

The detect loop stamps a liveness heartbeat here once per consumed frame; the
loopback ``/health`` endpoint and ``health-check.sh`` read the snapshot. Split
out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import json
import logging
import time

import requests

import config

LOG = logging.getLogger("radiobox.wakeword")


# Audio-loop liveness: the loop is considered stalled (→ /health 503) once it
# has started ticking and then goes silent for longer than this. 30 s ≈ 3× the
# ~10 s AEC residual heartbeat cadence, so a single slow iteration never trips
# a false 503 while a real freeze still surfaces within ~30–45 s end to end.
FREEZE_THRESHOLD_MS = 30000

# Monotonic timestamp of the last detect-loop iteration that consumed a chunk,
# written on the frame-consuming thread (run_loop), never in the PortAudio
# callback. `_audio_loop_started` gates the staleness check so a service that
# has not yet entered the loop (warmup, disabled, fixture-in-test) reports
# alive rather than a spurious stall.
_last_audio_loop_ns: int = time.monotonic_ns()
_audio_loop_started: bool = False


def note_audio_loop_tick() -> None:
    """Record that the detect loop just consumed a frame (liveness heartbeat).

    Called once per detect-loop iteration on the frame-consuming thread. A
    single atomic write of a module global; no lock needed (CPython GIL makes
    the int rebind atomic, and the reader tolerates a one-iteration skew).
    """
    global _last_audio_loop_ns, _audio_loop_started
    _last_audio_loop_ns = time.monotonic_ns()
    _audio_loop_started = True


def audio_loop_liveness(enabled: bool) -> tuple[bool, int]:
    """Return (audio_loop_alive, last_tick_ms_ago) for the health snapshot.

    A stalled audio loop is the service failing its core function and is the
    one condition that drives /health to 503. It is deliberately distinct from
    a degraded dependency: when the service is disabled, or the loop has not
    started ticking yet, the loop is reported alive (HTTP 200) regardless of
    elapsed time.
    """
    age_ms = int((time.monotonic_ns() - _last_audio_loop_ns) / 1e6)
    if not enabled or not _audio_loop_started:
        return True, age_ms
    return age_ms <= FREEZE_THRESHOLD_MS, age_ms


def get_health_snapshot(cfg: config.Config) -> dict:
    """Return a runtime health snapshot for the wakeword service.
    
    This is a shared snapshot used by both the loopback /health endpoint
    and the health-check.sh checker. The payload matches the
    wake-word-loop spec contract with a nested orchestrator object.
    """
    orchestrator = {
        "reachable": False,
        "base_url": cfg.orchestrator_url,
    }
    
    result = {
        "running": True,
        "enabled": cfg.enabled,
        "input_mode": cfg.input_mode,
        "model": cfg.model_name,
        "confidence": cfg.confidence,
        "capture_ms": cfg.capture_ms,
        "vad_tail_ms": cfg.vad_tail_ms,
        "vad_no_speech_ms": cfg.vad_no_speech_ms,
        "ack_grace_ms": cfg.ack_grace_ms,
        "tick_enabled": cfg.tick_enabled,
        "tick_volume_db": cfg.tick_volume_db,
        "capture_device": cfg.capture_device,
        "capture_device_visible": False,
        "playback_device_visible": False,
        "orchestrator": orchestrator,
        "last_check": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }

    # Audio-loop liveness. A stalled capture loop is the one condition that
    # drives /health to 503 (see do_GET); dependency degradations below
    # (orchestrator unreachable / disabled / fixture) stay HTTP 200.
    audio_loop_alive, last_tick_ms_ago = audio_loop_liveness(cfg.enabled)
    result["audio_loop_alive"] = audio_loop_alive
    result["audio_loop_last_tick_ms_ago"] = last_tick_ms_ago
    if not audio_loop_alive:
        result["reason"] = "audio_loop_stalled"
    
    # Query the device list once and derive both visibility flags from it. This
    # runs on every /health probe (which now gates container restarts), so a
    # single enumeration avoids cost and avoids two calls disagreeing if the
    # device list changes mid-probe.
    try:
        import sounddevice as sd
        devices = sd.query_devices()
    except Exception as err:
        LOG.debug("failed to query audio devices: %s", err)
        devices = []

    if cfg.input_mode == "alsa":
        result["capture_device_visible"] = any(
            dev.get("max_input_channels", 0) > 0 for dev in devices
        )
    result["playback_device_visible"] = any(
        dev.get("max_output_channels", 0) > 0 for dev in devices
    )
    
    # Check orchestrator reachability
    try:
        resp = requests.get(f"{cfg.orchestrator_url}/health", timeout=2)
        orchestrator["reachable"] = resp.status_code == 200
        if not orchestrator["reachable"]:
            orchestrator["error"] = f"HTTP {resp.status_code}"
    except requests.RequestException as err:
        LOG.debug("orchestrator health check failed: %s", err)
        # Degraded-dependency diagnostic; nested so it never collides with
        # the top-level `reason` (audio_loop_stalled).
        orchestrator["error"] = type(err).__name__
    
    return result


def health_handler(cfg: config.Config):
    """Handle loopback /health requests."""
    snapshot = get_health_snapshot(cfg)
    return json.dumps(snapshot, indent=2)
