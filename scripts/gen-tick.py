#!/usr/bin/env python3
"""Generate sounds/canned/tick.wav — the speech-end "got it" cue.

A short, percussive, falling-pitch tick played by the wakeword satellite at
speech-end on the main wake → capture branch (see openspec change
`defer-speech-ack-with-tick`). Must be sonically distinct from boop so the
"hey jarvis stop → boop → re-say stop" sequence does not confuse the user
into thinking they got re-woken.

Idempotent: same params + same numpy build → byte-identical WAV.
"""
from __future__ import annotations

import argparse
import wave
from pathlib import Path

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_OUT = REPO_ROOT / "sounds" / "canned" / "tick.wav"

SAMPLE_RATE = 22050  # matches the Piper-baked canned WAV rate
TONE_MS = 80  # ≤120 ms — short enough that even a same-instant result cannot collide
TRAILING_SILENCE_MS = 40  # short drain; tick must finish before any /play-canned arrives
FREQ_START_HZ = 660.0  # descending pitch; boop is 880 Hz rising
FREQ_END_HZ = 440.0
ATTACK_MS = 3
DECAY_TAU_MS = 25  # exponential decay time constant — percussive envelope
AMPLITUDE = 0.566  # boop baseline (0.8) − 3 dB


def render_tick(
    sample_rate: int = SAMPLE_RATE,
    tone_ms: int = TONE_MS,
    trailing_silence_ms: int = TRAILING_SILENCE_MS,
    freq_start_hz: float = FREQ_START_HZ,
    freq_end_hz: float = FREQ_END_HZ,
    attack_ms: int = ATTACK_MS,
    decay_tau_ms: float = DECAY_TAU_MS,
    amplitude: float = AMPLITUDE,
) -> np.ndarray:
    n_tone = int(sample_rate * tone_ms / 1000)
    t = np.arange(n_tone, dtype=np.float64) / sample_rate
    tone_sec = tone_ms / 1000.0

    # Linear pitch ramp from freq_start_hz → freq_end_hz over the tone.
    # Integrate instantaneous frequency to get phase so there are no clicks
    # at the pitch boundaries.
    freq = freq_start_hz + (freq_end_hz - freq_start_hz) * (t / tone_sec)
    phase = 2.0 * np.pi * np.cumsum(freq) / sample_rate
    osc = np.sin(phase)

    # Percussive envelope: fast linear attack, then exponential decay.
    envelope = np.ones(n_tone, dtype=np.float64)
    attack_samples = int(sample_rate * attack_ms / 1000)
    if attack_samples > 0 and attack_samples < n_tone:
        envelope[:attack_samples] = np.linspace(0.0, 1.0, attack_samples, endpoint=False)
    decay_tau_samples = sample_rate * decay_tau_ms / 1000.0
    decay_idx = np.arange(n_tone, dtype=np.float64)
    envelope *= np.exp(-decay_idx / decay_tau_samples)

    tone = osc * envelope * amplitude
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
    parser.add_argument("--freq-start-hz", type=float, default=FREQ_START_HZ)
    parser.add_argument("--freq-end-hz", type=float, default=FREQ_END_HZ)
    parser.add_argument("--attack-ms", type=int, default=ATTACK_MS)
    parser.add_argument("--decay-tau-ms", type=float, default=DECAY_TAU_MS)
    parser.add_argument("--amplitude", type=float, default=AMPLITUDE)
    args = parser.parse_args()

    samples = render_tick(
        sample_rate=args.sample_rate,
        tone_ms=args.tone_ms,
        trailing_silence_ms=args.trailing_silence_ms,
        freq_start_hz=args.freq_start_hz,
        freq_end_hz=args.freq_end_hz,
        attack_ms=args.attack_ms,
        decay_tau_ms=args.decay_tau_ms,
        amplitude=args.amplitude,
    )
    write_wav(args.out, samples, args.sample_rate)
    print(f"wrote {args.out} ({len(samples)} samples @ {args.sample_rate} Hz)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
