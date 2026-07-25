"""Radiobox on-device wake-word service.

Captures audio from ALSA (or a fixture WAV), runs OpenWakeWord against the
stream, and on detection POSTs a fixed-window utterance WAV to the orchestrator
``/listen`` endpoint. Configuration is read from the environment; see the
``wakeword-packaging`` spec for the canonical variable list.

This module is the process entry point; the detect loop lives in
``detect_loop`` and the rest of the stack in the sibling modules it imports.
"""
from __future__ import annotations

import logging
import os
import sys
import threading
import time

import chime
import config
import detect_loop
import http_server

LOG = logging.getLogger("radiobox.wakeword")


def idle_forever() -> None:
    LOG.info("RADIOBOX_WAKE_ENABLED=false; idling without opening capture or detector")
    while True:
        time.sleep(3600)


def main() -> int:
    logging.basicConfig(
        level=os.environ.get("RADIOBOX_WAKE_LOG_LEVEL", "INFO").upper(),
        format="%(asctime)s %(levelname)s %(name)s %(message)s",
    )
    try:
        cfg = config.load_config()
    except RuntimeError as err:
        LOG.error("config error: %s", err)
        return 2

    LOG.info(
        "radiobox-wakeword starting input=%s source=%s model=%s capture_ms=%d enabled=%s",
        cfg.input_mode,
        cfg.capture_device if cfg.input_mode == "alsa" else cfg.fixture_path,
        cfg.model_name,
        cfg.capture_ms,
        cfg.enabled,
    )

    # voice-timers §5.4 — runtime check that the configured default chime
    # file actually exists in the image. Image build also checks (in the
    # Containerfile) but operators can override RADIOBOX_CHIME_FILE to a
    # name that isn't shipped — this catches that misconfig at startup.
    default_chime = os.environ.get("RADIOBOX_CHIME_FILE", "timer-fire.wav")
    chime_path = chime.CHIME_DIR / default_chime
    if not chime_path.exists():
        LOG.warning(
            "voice-timers §5.4: configured chime %r not found at %s; "
            "/chime/start will return chime_wav_not_found until fixed",
            default_chime, chime.CHIME_DIR,
        )

    # Start the health server in ALL modes (including disabled) so the
    # container healthcheck always has an endpoint to probe. In disabled mode
    # audio_loop_liveness() reports alive (enabled=False), so /health returns
    # 200 and HealthOnFailure=kill does not thrash a deliberately-disabled
    # deployment. Must be started before the disabled idle path below.
    health_thread = threading.Thread(
        target=http_server.run_health_server,
        args=(cfg,),
        daemon=True,
        name="wakeword-health-server"
    )
    health_thread.start()

    if not cfg.enabled:
        idle_forever()
        return 0

    try:
        detect_loop.run_loop(cfg)
    except KeyboardInterrupt:
        LOG.info("interrupted, exiting")
        return 0
    except Exception:
        LOG.exception("fatal error in run loop")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
