#!/usr/bin/env python3
"""Generate sounds/canned/boop.wav — the pre-capture "start speaking now" cue.

A short non-speech sine pip used by the wakeword satellite between
`/listening/start` and `vad_endpointed_capture`, so the user has an explicit
audible signal to begin their command. See openspec change `add-wake-boop-cue`
for the UX rationale.

Idempotent: same params + same numpy build → byte-identical WAV.
"""
from __future__ import annotations

import argparse
import wave
from pathlib import Path

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = REPO_ROOT / "sounds" / "canned" / "boop.wav"

SAMPLE_RATE = 22050  # matches the Piper-baked canned WAV rate
TONE_MS = 250
TRAILING_SILENCE_MS = 150  # let the PortAudio/CoreAudio buffer drain on UTM
FREQ_HZ = 880.0
FADE_MS = 15
AMPLITUDE = 0.8  # peak relative to int16 full scale; ~ -1.9 dBFS


def render_boop(
    sample_rate: int = SAMPLE_RATE,
    tone_ms: int = TONE_MS,
    trailing_silence_ms: int = TRAILING_SILENCE_MS,
    freq_hz: float = FREQ_HZ,
    fade_ms: int = FADE_MS,
    amplitude: float = AMPLITUDE,
) -> np.ndarray:
    n_tone = int(sample_rate * tone_ms / 1000)
    t = np.arange(n_tone, dtype=np.float64) / sample_rate
    sine = np.sin(2.0 * np.pi * freq_hz * t)

    envelope = np.ones(n_tone, dtype=np.float64)
    fade_samples = int(sample_rate * fade_ms / 1000)
    if fade_samples > 0 and fade_samples * 2 < n_tone:
        ramp = np.linspace(0.0, 1.0, fade_samples, endpoint=False)
        envelope[:fade_samples] = ramp
        envelope[-fade_samples:] = ramp[::-1]

    tone = sine * envelope * amplitude
    n_silence = int(sample_rate * trailing_silence_ms / 1000)
    signal = np.concatenate([tone, np.zeros(n_silence, dtype=np.float64)])
    return np.clip(signal * 32767.0, -32768, 32767).astype(np.int16)


def write_wav(path: Path, samples: np.ndarray, sample_rate: int) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(samples.tobytes())


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--sample-rate", type=int, default=SAMPLE_RATE)
    parser.add_argument("--tone-ms", type=int, default=TONE_MS)
    parser.add_argument("--trailing-silence-ms", type=int, default=TRAILING_SILENCE_MS)
    parser.add_argument("--freq-hz", type=float, default=FREQ_HZ)
    parser.add_argument("--fade-ms", type=int, default=FADE_MS)
    parser.add_argument("--amplitude", type=float, default=AMPLITUDE)
    args = parser.parse_args()

    samples = render_boop(
        sample_rate=args.sample_rate,
        tone_ms=args.tone_ms,
        trailing_silence_ms=args.trailing_silence_ms,
        freq_hz=args.freq_hz,
        fade_ms=args.fade_ms,
        amplitude=args.amplitude,
    )
    write_wav(args.out, samples, args.sample_rate)
    print(f"wrote {args.out} ({len(samples)} samples @ {args.sample_rate} Hz)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
