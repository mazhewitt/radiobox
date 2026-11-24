"""Loopback HTTP server for the satellite (health + chime + canned endpoints).

Bound to 127.0.0.1 only; the orchestrator and the container healthcheck are the
only callers. Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import json
import logging
import urllib.parse

import a10_gate
import ack
import audio_playback
import canned
import chime_control
import config
import health
import warmup

LOG = logging.getLogger("radiobox.wakeword")


def _stale_epoch_drop(request_epoch: int, active_epoch: int) -> bool:
    """True when a /play-canned request is for a SUPERSEDED turn and must
    be dropped. request_epoch 0 = unstamped (CLI/old-orchestrator) and is
    never dropped; a request strictly OLDER than the active epoch is."""
    return request_epoch > 0 and request_epoch < active_epoch


def run_health_server(cfg: config.Config, port: int = 8081) -> None:
    """Run a loopback-only HTTP server for health checks + the timer-chime
    endpoints (voice-timers §4.1).

    Bound to 127.0.0.1 only. Endpoints:
    - GET  /health             — existing wakeword liveness probe
    - POST /chime/start        — play `wav_file` from CHIME_DIR (blocks)
    - POST /chime/stop         — interrupt any in-flight chime
    - POST /play-canned/<id>   — dispatch baked canned WAV (fire-and-forget)
    - POST /cancel-ack         — cancel pending deferred ack (Piper-fallback)
    """
    import http.server
    import socketserver

    class Handler(http.server.BaseHTTPRequestHandler):
        # Use threading so /chime/stop can be served while /chime/start
        # is blocked playing audio in another request thread.
        def log_message(self, format, *args):  # pragma: no cover - noisy
            return

        def _send_json(self, status: int, body: dict) -> None:
            payload = json.dumps(body).encode("utf-8")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def _read_json_body(self) -> dict:
            length = int(self.headers.get("Content-Length", "0") or "0")
            if length == 0:
                return {}
            raw = self.rfile.read(length)
            try:
                return json.loads(raw.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                return {}

        def do_GET(self):
            if self.path == "/health":
                snapshot = health.get_health_snapshot(cfg)
                # Carve-out to the "always 200 when running" rule: a stalled
                # audio loop returns 503 so the container watchdog restarts it.
                # Dependency degradations keep audio_loop_alive=True → 200.
                status = 503 if snapshot.get("audio_loop_alive") is False else 200
                payload = json.dumps(snapshot, indent=2).encode("utf-8")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                return
            self.send_response(404)
            self.send_header("Content-Type", "text/plain")
            self.end_headers()
            self.wfile.write(b"Not Found")

        def do_POST(self):
            if self.path == "/chime/start":
                body = self._read_json_body()
                wav = (body.get("wav_file") or "").strip()
                if not wav:
                    self._send_json(400, {"error": "missing_wav_file"})
                    return
                # The chime's lead-in can't open a "deaf" A10 gate; the API
                # nudge can (fire-and-forget, opens in < ~1 s of the ~2 s lead-in).
                a10_gate.nudge(cfg)
                result = chime_control.play_chime_blocking(
                    wav, warmup_enabled=cfg.warmup_enabled
                )
                # 200 even if the WAV wasn't found — the orchestrator side
                # logs the error from the body. Surfacing as 4xx would
                # block the post-chime restore step in the coordinator.
                self._send_json(200, result)
                return
            if self.path == "/chime/stop":
                stopped = chime_control.stop_chime()
                self._send_json(200, {"stopped": stopped})
                return
            if self.path == "/chime/duck":
                body = self._read_json_body()
                try:
                    delta_db = float(body.get("delta_db", 20))
                except (TypeError, ValueError):
                    self._send_json(400, {"error": "invalid_delta_db"})
                    return
                ducked = chime_control.attenuate_chime(delta_db)
                self._send_json(200, {"ducked": ducked, "delta_db": delta_db})
                return
            if self.path == "/chime/restore":
                restored = chime_control.restore_chime()
                self._send_json(200, {"restored": restored})
                return
            if self.path == "/cancel-ack":
                # Orchestrator signals that the response will be Piper-
                # rendered prose (doesn't route through the satellite),
                # so the deferred speech ack must be suppressed.
                # Idempotent: a no-op when no timer is armed.
                ack.cancel_pending_ack("orchestrator_speech")
                # wake-speaker-warmup: deliberately do NOT stop the warm-up
                # here. `/cancel-ack` is POSTed by the orchestrator BEFORE it
                # invokes Piper (see confirmation.rs), so synthesis + the
                # piper container's own playback dispatch still add ~100-500 ms
                # before the first phoneme reaches the sink. Tearing the
                # warm-up down at this point would reopen exactly the head-gap
                # this feature closes. The warm-up instead ends at its bounded
                # asset length (≥ the spec's ≥6 s timeout), bridging that gap;
                # the low-level overlap under the reply is inaudible (design
                # Decision 2/Risks).
                self.send_response(202)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            if self.path.startswith("/play-canned/"):
                parsed = urllib.parse.urlsplit(self.path)
                phrase_id = parsed.path[len("/play-canned/"):]
                qs = urllib.parse.parse_qs(parsed.query)
                try:
                    request_epoch = int(qs["epoch"][0]) if "epoch" in qs else 0
                except (ValueError, IndexError):
                    request_epoch = 0
                if not canned._CANNED_BY_ID:
                    self._send_json(503, {"error": "manifest_empty"})
                    return
                active = audio_playback.get_active_epoch()
                if _stale_epoch_drop(request_epoch, active):
                    LOG.warning(
                        "play_canned dropped stale epoch: request=%d active=%d id=%s",
                        request_epoch, active, phrase_id,
                    )
                    self._send_json(202, {"id": phrase_id, "dispatched": False,
                                          "dropped": "stale_epoch",
                                          "request_epoch": request_epoch,
                                          "active_epoch": active})
                    return
                # defer-speech-ack-with-tick: any orchestrator-driven
                # canned result cancels the pending deferred speech ack
                # BEFORE the result WAV is dispatched. Idempotent and a
                # no-op when no ack is pending (after-boop / preroll-only
                # branches that suppress scheduling).
                # A deferred ack already mid-playback is not stopped: the
                # result waits for it to finish (ack plays to completion).
                playing_ack = ack.playing_ack_done()
                ack.cancel_pending_ack("play_canned")
                # wake-speaker-warmup: the canned result is the handoff — stop
                # the warm-up (the gate it opened stays open for the reply).
                warmup.stop_warmup()
                extra = {"after": playing_ack} if playing_ack else {}
                if canned.play_canned_by_id(phrase_id, request_epoch, **extra):
                    self._send_json(202, {"id": phrase_id, "dispatched": True})
                else:
                    self._send_json(404, {"error": "unknown_canned_id", "id": phrase_id})
                return
            self.send_response(404)
            self.send_header("Content-Type", "text/plain")
            self.end_headers()
            self.wfile.write(b"Not Found")

    class LoopbackThreadedServer(socketserver.ThreadingMixIn, socketserver.TCPServer):
        allow_reuse_address = True
        daemon_threads = True

    server = LoopbackThreadedServer(("127.0.0.1", port), Handler)
    LOG.info("wakeword /health + /chime server listening on 127.0.0.1:%d", port)

    try:
        server.serve_forever()
    except KeyboardInterrupt:
        LOG.info("health server interrupted")
    finally:
        server.shutdown()
