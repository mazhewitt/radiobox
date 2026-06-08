#!/usr/bin/env python3
"""Score a 16 kHz mono WAV with the real baked wakeword model (gate 1.5).

Runs inside the radiobox-wakeword image (openwakeword + hey_jarvis baked), so
the detection it measures is the SAME model the production satellite uses — only
the capture path changed (PipeWire source vs raw ALSA), which is exactly what
gate 1.5 de-risks. Counts distinct detections (rising edges over the confidence
threshold, with a refractory gap so one utterance isn't multi-counted).

Usage: score_wakeword.py <capture.wav> [confidence=0.5]
"""
import struct
import sys

import numpy as np
from openwakeword.model import Model

FRAME = 1280  # 80 ms @ 16 kHz — matches the satellite's FRAME_SAMPLES
REFRACTORY_FRAMES = 12  # ~1s gap required between counted detections


def read_pcm_s16(path: str) -> np.ndarray:
    """Read the 'data' chunk of a RIFF/WAVE file as int16, tolerating
    WAVE_FORMAT_EXTENSIBLE (tag 65534) headers that Python's `wave` rejects.
    The capture is always 16 kHz mono S16LE (pw-record --rate 16000 -c1 -f s16).
    """
    with open(path, "rb") as f:
        buf = f.read()
    assert buf[:4] == b"RIFF" and buf[8:12] == b"WAVE", "not a RIFF/WAVE file"
    pos = 12
    while pos + 8 <= len(buf):
        cid = buf[pos : pos + 4]
        (size,) = struct.unpack("<I", buf[pos + 4 : pos + 8])
        body = pos + 8
        if cid == b"data":
            return np.frombuffer(buf[body : body + size], dtype=np.int16)
        pos = body + size + (size & 1)  # chunks are word-aligned
    raise ValueError("no data chunk found")


def main() -> None:
    path = sys.argv[1]
    conf = float(sys.argv[2]) if len(sys.argv) > 2 else 0.5

    pcm = read_pcm_s16(path)

    model = Model(wakeword_models=["hey_jarvis"])
    detections = 0
    cooldown = 0
    peak = 0.0
    above = False
    for i in range(0, len(pcm) - FRAME, FRAME):
        scores = model.predict(pcm[i : i + FRAME])
        score = max(scores.values()) if scores else 0.0
        peak = max(peak, score)
        if cooldown > 0:
            cooldown -= 1
        if score >= conf and not above and cooldown == 0:
            detections += 1
            above = True
            cooldown = REFRACTORY_FRAMES
        elif score < conf:
            above = False

    print(f"detections={detections} peak_score={peak:.3f} conf={conf}")


if __name__ == "__main__":
    main()
