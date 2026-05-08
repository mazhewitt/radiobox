"""Radiobox on-device wake-word service.

Captures audio from ALSA (or a fixture WAV), runs OpenWakeWord against the
stream, and on detection POSTs a fixed-window utterance WAV to the orchestrator
``/listen`` endpoint. Configuration is read from the environment; see the
``wakeword-packaging`` spec for the canonical variable list.
"""
from __future__ import annotations

import io
import json
import logging
import os
import queue
import random
import socket
import subprocess
import sys
import threading
import time
import tomllib
import wave
from collections import deque
from dataclasses import dataclass, asdict
from pathlib import Path
from typing import Iterator

import numpy as np
import requests
import sounddevice as sd
from openwakeword.model import Model
from pysilero_vad import SileroVoiceActivityDetector

try:
    from span import new_turn_id, set_turn_id, span as trace_span
except ImportError:
    from src.span import new_turn_id, set_turn_id, span as trace_span

LOG = logging.getLogger("radiobox.wakeword")

SAMPLE_RATE = 16000
# 80 ms at 16 kHz; OpenWakeWord recommends this chunk size for its predict() loop.
FRAME_SAMPLES = 1280
FRAME_BYTES = FRAME_SAMPLES * 2
DEFAULT_CONFIDENCE = 0.5
DEFAULT_CAPTURE_MS = 4000
DEFAULT_MODEL = "hey_jarvis"
DEFAULT_LISTENING_START_TIMEOUT_S = 0.5
DEFAULT_VAD_TAIL_MS = 300
DEFAULT_VAD_NO_SPEECH_MS = 1500
DEFAULT_VAD_THRESHOLD = 0.5
# Require sustained continuous speech before the silence-tail endpoint can
# trigger. Filters out brief noise (music fade-out leaking through the mic
# during /listening/start audio duck, throat clearing, breath) so the loop
# doesn't endpoint on a 32-ms blip before the user has actually started
# speaking the command. Set to 0 to restore the old "any chunk counts"
# behaviour.
DEFAULT_VAD_MIN_SPEECH_MS = 200
# silero v5 is fixed at 512 samples per chunk at 16 kHz (32 ms).
VAD_CHUNK_SAMPLES = 512
VAD_CHUNK_MS = (VAD_CHUNK_SAMPLES * 1000) // SAMPLE_RATE  # 32

CANNED_DIR = Path(os.environ.get("RADIOBOX_CANNED_DIR", "/opt/radiobox/canned"))
ACK_DEVICE = os.environ.get("RADIOBOX_ACK_DEVICE")


def load_canned_manifest(canned_dir: Path = CANNED_DIR) -> dict[str, list[Path]]:
    """Load `manifest.toml` and resolve each phrase id to its WAV path.

    Sections (e.g. ``[acks]``, ``[markers]``) become keys mapped to lists of
    existing WAV paths. Missing WAVs trigger a WARN diagnostic and are
    skipped so the loop never crashes on a half-baked image.
    """
    manifest_path = canned_dir / "manifest.toml"
    try:
        with open(manifest_path, "rb") as f:
            data = tomllib.load(f)
    except FileNotFoundError:
        LOG.warning("canned manifest missing at %s; ack disabled", manifest_path)
        return {}
    except Exception as err:  # pragma: no cover - defensive
        LOG.warning("failed to parse canned manifest %s: %s", manifest_path, err)
        return {}

    out: dict[str, list[Path]] = {}
    for section, entries in data.items():
        if not isinstance(entries, dict):
            continue
        paths: list[Path] = []
        for phrase_id in entries:
            wav = canned_dir / f"{phrase_id}.wav"
            if wav.exists():
                paths.append(wav)
            else:
                LOG.warning("canned phrase %s missing at %s", phrase_id, wav)
        out[section] = paths
    return out


_CANNED_PHRASES = load_canned_manifest()
_ACK_PATHS = _CANNED_PHRASES.get("acks", [])


@dataclass(frozen=True)
class Config:
    enabled: bool
    input_mode: str
    capture_device: str
    fixture_path: Path | None
    model_name: str
    confidence: float
    capture_ms: int
    orchestrator_url: str
    request_timeout_s: float
    listening_start_timeout_s: float
    vad_tail_ms: int = DEFAULT_VAD_TAIL_MS
    vad_no_speech_ms: int = DEFAULT_VAD_NO_SPEECH_MS
    vad_threshold: float = DEFAULT_VAD_THRESHOLD
    vad_min_speech_ms: int = DEFAULT_VAD_MIN_SPEECH_MS


def load_config() -> Config:
    def _bool(name: str, default: bool) -> bool:
        raw = os.environ.get(name)
        if raw is None:
            return default
        return raw.strip().lower() in {"1", "true", "yes", "on"}

    def _required(name: str) -> str:
        value = os.environ.get(name)
        if not value:
            raise RuntimeError(f"required env var {name} is unset")
        return value

    input_mode = os.environ.get("RADIOBOX_WAKE_INPUT", "alsa").strip().lower()
    if input_mode not in {"alsa", "fixture"}:
        raise RuntimeError(
            f"RADIOBOX_WAKE_INPUT must be 'alsa' or 'fixture', got {input_mode!r}"
        )

    fixture_path: Path | None = None
    if input_mode == "fixture":
        fixture_path = Path(_required("RADIOBOX_WAKE_FIXTURE_PATH"))

    return Config(
        enabled=_bool("RADIOBOX_WAKE_ENABLED", True),
        input_mode=input_mode,
        capture_device=os.environ.get("RADIOBOX_WAKE_CAPTURE_DEVICE", "default"),
        fixture_path=fixture_path,
        model_name=os.environ.get("RADIOBOX_WAKE_MODEL", DEFAULT_MODEL),
        confidence=float(
            os.environ.get("RADIOBOX_WAKE_CONFIDENCE", str(DEFAULT_CONFIDENCE))
        ),
        capture_ms=int(
            os.environ.get("RADIOBOX_WAKE_CAPTURE_MS", str(DEFAULT_CAPTURE_MS))
        ),
        orchestrator_url=_required("RADIOBOX_ORCHESTRATOR_URL").rstrip("/"),
        request_timeout_s=float(os.environ.get("RADIOBOX_WAKE_TIMEOUT_S", "30")),
        listening_start_timeout_s=float(
            os.environ.get(
                "RADIOBOX_WAKE_LISTENING_START_TIMEOUT_S",
                str(DEFAULT_LISTENING_START_TIMEOUT_S),
            )
        ),
        vad_tail_ms=int(
            os.environ.get("RADIOBOX_WAKE_VAD_TAIL_MS", str(DEFAULT_VAD_TAIL_MS))
        ),
        vad_no_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_NO_SPEECH_MS", str(DEFAULT_VAD_NO_SPEECH_MS)
            )
        ),
        vad_threshold=float(
            os.environ.get("RADIOBOX_WAKE_VAD_THRESHOLD", str(DEFAULT_VAD_THRESHOLD))
        ),
        vad_min_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_MIN_SPEECH_MS", str(DEFAULT_VAD_MIN_SPEECH_MS)
            )
        ),
    )


def alsa_frames(device: str) -> Iterator[np.ndarray]:
    """Yield FRAME_SAMPLES-sized int16 mono frames from the given capture device."""
    q: queue.Queue[np.ndarray] = queue.Queue(maxsize=64)

    def _callback(indata, frames, time_info, status):
        if status:
            LOG.warning("input stream status: %s", status)
        # Copy to detach from the PortAudio callback buffer, which is reused.
        samples = indata[:, 0].copy()
        try:
            q.put_nowait(samples)
        except queue.Full:
            # Drop oldest queued chunk to keep the callback non-blocking.
            try:
                q.get_nowait()
            except queue.Empty:
                pass
            q.put_nowait(samples)

    # "default" is meaningful on Linux/ALSA but unknown on macOS CoreAudio;
    # passing None lets PortAudio pick the host API's default input device.
    sd_device = None if not device or device == "default" else device
    LOG.info(
        "opening capture device %r @ %d Hz (sounddevice=%r)",
        device, SAMPLE_RATE, sd_device,
    )
    with sd.InputStream(
        device=sd_device,
        samplerate=SAMPLE_RATE,
        channels=1,
        dtype="int16",
        # Let PortAudio/ALSA choose callback block sizes and prefer higher
        # buffering to reduce overflow risk in virtualized audio paths.
        blocksize=0,
        latency="high",
        callback=_callback,
    ):
        pending = np.empty(0, dtype=np.int16)
        while True:
            chunk = q.get()
            if pending.size:
                chunk = np.concatenate((pending, chunk))
            while chunk.size >= FRAME_SAMPLES:
                yield chunk[:FRAME_SAMPLES]
                chunk = chunk[FRAME_SAMPLES:]
            pending = chunk


def fixture_frames(path: Path) -> Iterator[np.ndarray]:
    """Yield FRAME_SAMPLES-sized int16 mono frames from a 16 kHz mono WAV file."""
    LOG.info("opening fixture WAV %s", path)
    with wave.open(str(path), "rb") as wav:
        if wav.getframerate() != SAMPLE_RATE:
            raise RuntimeError(
                f"fixture sample rate {wav.getframerate()} != required {SAMPLE_RATE}"
            )
        if wav.getnchannels() != 1:
            raise RuntimeError(
                f"fixture must be mono; got {wav.getnchannels()} channels"
            )
        if wav.getsampwidth() != 2:
            raise RuntimeError(
                f"fixture must be int16; got {wav.getsampwidth() * 8}-bit"
            )
        while True:
            raw = wav.readframes(FRAME_SAMPLES)
            if len(raw) < FRAME_BYTES:
                return
            yield np.frombuffer(raw, dtype=np.int16)


def encode_wav(samples_int16: np.ndarray) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(SAMPLE_RATE)
        wav.writeframes(samples_int16.tobytes())
    return buf.getvalue()


def dispatch(cfg: Config, wav_bytes: bytes, *, confidence: float, turn_id: str = "") -> None:
    """POST a captured WAV to the orchestrator. Failures are logged and dropped."""
    url = f"{cfg.orchestrator_url}/listen"
    files = [
        ("file", ("capture.wav", wav_bytes, "audio/wav")),
        ("source", (None, "wakeword")),
        ("capture_ms", (None, str(cfg.capture_ms))),
        ("wake_confidence", (None, f"{confidence:.4f}")),
        ("wake_model", (None, cfg.model_name)),
    ]
    headers = {}
    if turn_id:
        headers["X-Radiobox-Turn"] = turn_id

    with trace_span("wake.dispatch", {"endpoint": "/listen"}):
        try:
            resp = requests.post(
                url, files=files, headers=headers, timeout=cfg.request_timeout_s
            )
        except requests.RequestException as err:
            LOG.warning("dispatch to %s failed: %s", url, err)
            return
        if resp.status_code >= 400:
            LOG.warning(
                "dispatch to %s returned HTTP %d: %s",
                url,
                resp.status_code,
                resp.text[:200],
            )
            return
        LOG.info("dispatch to %s ok (HTTP %d)", url, resp.status_code)


def _play_wav_blocking(path: Path) -> None:
    try:
        with wave.open(str(path), "rb") as wf:
            frames = wf.readframes(wf.getnframes())
            arr = np.frombuffer(frames, dtype=np.int16)
            samplerate = wf.getframerate()
        sd.play(arr, samplerate=samplerate)
        sd.wait()
        return
    except Exception as err:
        LOG.warning("canned-ack playback via sounddevice failed: %s", err)

    command = ["aplay", "-q"]
    if ACK_DEVICE:
        command.extend(["-D", ACK_DEVICE])
    command.append(str(path))

    try:
        subprocess.run(
            command,
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
    except (FileNotFoundError, subprocess.CalledProcessError) as err:
        LOG.warning("canned-ack aplay fallback failed: %s", err)


def play_canned_ack() -> None:
    """Play a random canned ack WAV in a background thread.

    Non-blocking: returns immediately so the caller can dispatch ``/listen``
    in parallel with playback. If the manifest is empty or no ack WAVs are
    available, this is a no-op.
    """
    if not _ACK_PATHS:
        return
    path = random.choice(_ACK_PATHS)
    threading.Thread(
        target=_play_wav_blocking,
        args=(path,),
        daemon=True,
        name="radiobox-canned-ack",
    ).start()


def vad_endpointed_capture(
    frames_iter: Iterator[np.ndarray],
    vad: SileroVoiceActivityDetector,
    *,
    max_frames: int,
    tail_ms: int,
    no_speech_ms: int,
    threshold: float,
    min_speech_ms: int = 0,
) -> tuple[list[np.ndarray], bool, int, bool]:
    """Capture frames from `frames_iter` until VAD endpoints, hard cap is hit, or no speech is detected.

    Returns ``(captured_frames, speech_seen, speech_ms, no_speech_bailed)``.
    Caller dispatches when ``speech_seen`` is true; otherwise logs a diagnostic
    and returns to the listening loop.

    ``min_speech_ms`` requires that many milliseconds of *consecutive* speech
    chunks before the silence-tail endpoint will fire. Brief blips (mic clicks,
    music fade-out leaking during the audio duck, breath noise) reset the
    consecutive counter and don't qualify as a real utterance — so the loop
    keeps listening through a natural pause between "Hey Jarvis" and the
    command. ``min_speech_ms=0`` restores the old "any chunk counts" behaviour.
    """
    sub_chunk = VAD_CHUNK_SAMPLES
    tail_chunks = max(1, (tail_ms + VAD_CHUNK_MS - 1) // VAD_CHUNK_MS)
    no_speech_chunks = max(1, (no_speech_ms + VAD_CHUNK_MS - 1) // VAD_CHUNK_MS)
    min_speech_chunks = (
        max(1, (min_speech_ms + VAD_CHUNK_MS - 1) // VAD_CHUNK_MS)
        if min_speech_ms > 0
        else 0
    )

    captured: list[np.ndarray] = []
    pending = np.empty(0, dtype=np.int16)
    silence_run = 0
    speech_seen = False
    speech_chunks = 0
    consecutive_speech = 0
    chunks_seen = 0

    for _ in range(max_frames):
        try:
            frame = next(frames_iter)
        except StopIteration:
            break
        captured.append(frame.copy())
        pending = np.concatenate([pending, frame]) if pending.size else frame.copy()

        while pending.size >= sub_chunk:
            sub = pending[:sub_chunk].astype(np.float32) / 32768.0
            pending = pending[sub_chunk:]
            chunks_seen += 1
            try:
                prob = float(vad.process_array(sub))
            except Exception as err:  # pragma: no cover - defensive
                LOG.warning("VAD process failed; falling back to hard-cap: %s", err)
                return captured, speech_seen, speech_chunks * VAD_CHUNK_MS, False

            if prob >= threshold:
                speech_chunks += 1
                consecutive_speech += 1
                silence_run = 0
                # speech_seen latches once the consecutive run crosses the gate.
                if consecutive_speech >= min_speech_chunks:
                    speech_seen = True
            else:
                consecutive_speech = 0
                if speech_seen:
                    silence_run += 1
                    if silence_run >= tail_chunks:
                        return captured, True, speech_chunks * VAD_CHUNK_MS, False
                else:
                    if chunks_seen >= no_speech_chunks:
                        return captured, False, 0, True

    # End-of-stream or hard cap.
    return captured, speech_seen, speech_chunks * VAD_CHUNK_MS, False


def dispatch_async(cfg: Config, wav_bytes: bytes, *, confidence: float, turn_id: str = "") -> None:
    # Run dispatch off-thread so the capture loop is never blocked while the
    # orchestrator runs the voice pipeline (which can take several seconds).
    threading.Thread(
        target=dispatch,
        args=(cfg, wav_bytes),
        kwargs={"confidence": confidence, "turn_id": turn_id},
        daemon=True,
    ).start()


def run_loop(cfg: Config) -> None:
    LOG.info(
        "starting detector model=%s confidence=%.2f capture_ms=%d "
        "vad_tail_ms=%d vad_no_speech_ms=%d input=%s",
        cfg.model_name,
        cfg.confidence,
        cfg.capture_ms,
        cfg.vad_tail_ms,
        cfg.vad_no_speech_ms,
        cfg.input_mode,
    )
    model = Model(wakeword_models=[cfg.model_name])
    vad = SileroVoiceActivityDetector()
    # Warm the ONNX session so the first wake event isn't penalised by cold load.
    vad.process_array(np.zeros(VAD_CHUNK_SAMPLES, dtype=np.float32))
    vad.reset()

    if cfg.input_mode == "alsa":
        frames = alsa_frames(cfg.capture_device)
    else:
        assert cfg.fixture_path is not None
        frames = fixture_frames(cfg.fixture_path)

    capture_frames = max(1, (cfg.capture_ms * SAMPLE_RATE) // (FRAME_SAMPLES * 1000))
    pre_roll: deque[np.ndarray] = deque(maxlen=capture_frames)

    while True:
        try:
            frame = next(frames)
        except StopIteration:
            LOG.info("input stream ended")
            return
        pre_roll.append(frame.copy())

        scores = model.predict(frame)
        best_score = max(scores.values()) if scores else 0.0
        if best_score < cfg.confidence:
            continue

        LOG.info(
            "wake detected model=%s confidence=%.3f capturing %d ms",
            cfg.model_name,
            best_score,
            cfg.capture_ms,
        )

        # Generate a fresh turn ID for this utterance.
        turn_id = new_turn_id()
        set_turn_id(turn_id)

        # Pause active audio playback (alsa mode only) so capture isn't
        # contaminated by music/speech leaking through the same device.
        if cfg.input_mode == "alsa":
            try:
                response = requests.post(
                    f"{cfg.orchestrator_url}/listening/start",
                    timeout=cfg.listening_start_timeout_s,
                )
                response.raise_for_status()
            except requests.RequestException as err:
                LOG.warning(
                    "listening/start failed; proceeding without pause: %s", err
                )

        # Start *after* the wake-word trigger, not before it.
        # Including pre-roll captures speaker audio that was playing
        # before the user spoke, which confuses STT (especially when
        # music/speech is already playing through the same device).
        with trace_span(
            "wake.capture",
            {"wake_confidence": round(float(best_score), 4), "wake_model": cfg.model_name},
        ) as span_attrs:
            captured, speech_seen, speech_ms, no_speech_bailed = vad_endpointed_capture(
                frames,
                vad,
                max_frames=capture_frames,
                tail_ms=cfg.vad_tail_ms,
                no_speech_ms=cfg.vad_no_speech_ms,
                threshold=cfg.vad_threshold,
                min_speech_ms=cfg.vad_min_speech_ms,
            )
            span_attrs["vad_endpointed"] = bool(speech_seen and not no_speech_bailed)
            span_attrs["vad_speech_ms"] = int(speech_ms)
            span_attrs["vad_no_speech_bailed"] = bool(no_speech_bailed)

        # Reset VAD state so the next utterance starts fresh.
        vad.reset()

        if no_speech_bailed or not speech_seen:
            LOG.info(
                "wake.no_speech model=%s confidence=%.3f no_speech_ms=%d",
                cfg.model_name,
                best_score,
                cfg.vad_no_speech_ms,
            )
            if hasattr(model, "reset"):
                model.reset()
            continue

        if not captured:
            continue

        # Speech was detected and we are about to dispatch — fire the canned
        # ack so the user gets local feedback within ~200 ms of speech-end.
        # Playback is non-blocking; dispatch proceeds in parallel.
        play_canned_ack()

        if cfg.input_mode == "fixture":
            assert cfg.fixture_path is not None
            wav_bytes = cfg.fixture_path.read_bytes()
            dispatch(cfg, wav_bytes, confidence=best_score, turn_id=turn_id)
        else:
            wav_bytes = encode_wav(np.concatenate(captured))
            dispatch_async(cfg, wav_bytes, confidence=best_score, turn_id=turn_id)
        # Reset model state so the captured tail doesn't immediately re-trigger.
        if hasattr(model, "reset"):
            model.reset()


def idle_forever() -> None:
    LOG.info("RADIOBOX_WAKE_ENABLED=false; idling without opening capture or detector")
    while True:
        time.sleep(3600)


def get_health_snapshot(cfg: Config) -> dict:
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
        "capture_device": cfg.capture_device,
        "capture_device_visible": False,
        "playback_device_visible": False,
        "orchestrator": orchestrator,
        "last_check": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
    }
    
    # Check capture device visibility (only for alsa mode)
    if cfg.input_mode == "alsa":
        try:
            import sounddevice as sd
            devices = sd.query_devices()
            result["capture_device_visible"] = any(
                dev.get("max_input_channels", 0) > 0 
                for dev in devices
            )
        except Exception as err:
            LOG.debug("failed to query capture devices: %s", err)
    
    # Check playback device visibility
    try:
        import sounddevice as sd
        devices = sd.query_devices()
        result["playback_device_visible"] = any(
            dev.get("max_output_channels", 0) > 0 
            for dev in devices
        )
    except Exception as err:
        LOG.debug("failed to query playback devices: %s", err)
    
    # Check orchestrator reachability
    try:
        resp = requests.get(f"{cfg.orchestrator_url}/health", timeout=2)
        orchestrator["reachable"] = resp.status_code == 200
    except requests.RequestException as err:
        LOG.debug("orchestrator health check failed: %s", err)
    
    return result


def health_handler(cfg: Config):
    """Handle loopback /health requests."""
    snapshot = get_health_snapshot(cfg)
    return json.dumps(snapshot, indent=2)


def run_health_server(cfg: Config, port: int = 8081) -> None:
    """Run a loopback-only HTTP server for health checks.
    
    This server only binds to 127.0.0.1 and exposes a single /health endpoint.
    It does not require any new runtime dependencies beyond what's already used.
    """
    import http.server
    import socketserver
    
    class HealthHandler(http.server.BaseHTTPRequestHandler):
        def log_message(self, format, *args):
            # Suppress default logging
            pass
        
        def do_GET(self):
            if self.path == "/health":
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                response = health_handler(cfg)
                self.wfile.write(response.encode("utf-8"))
            else:
                self.send_response(404)
                self.send_header("Content-Type", "text/plain")
                self.end_headers()
                self.wfile.write(b"Not Found")
    
    class LoopbackTCPServer(socketserver.TCPServer):
        allow_reuse_address = True
    
    server = LoopbackTCPServer(("127.0.0.1", port), HealthHandler)
    LOG.info("wakeword /health server listening on 127.0.0.1:%d", port)
    
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        LOG.info("health server interrupted")
    finally:
        server.shutdown()


def main() -> int:
    logging.basicConfig(
        level=os.environ.get("RADIOBOX_WAKE_LOG_LEVEL", "INFO").upper(),
        format="%(asctime)s %(levelname)s %(name)s %(message)s",
    )
    try:
        cfg = load_config()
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

    if not cfg.enabled:
        idle_forever()
        return 0

    # Start health server in a background thread
    health_thread = threading.Thread(
        target=run_health_server,
        args=(cfg,),
        daemon=True,
        name="wakeword-health-server"
    )
    health_thread.start()

    try:
        run_loop(cfg)
    except KeyboardInterrupt:
        LOG.info("interrupted, exiting")
        return 0
    except Exception:
        LOG.exception("fatal error in run loop")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
