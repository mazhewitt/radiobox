#!/usr/bin/env python3
"""Generate sounds/canned/warmup*.wav — the amplifier input-gate warm-up signal.

The kitchen amplifier (AudioPro A10) has a signal-sensing line-in gate: after
sustained silence it closes and takes ~1-2 s of continuous analog signal to
reopen, swallowing the head of the next spoken reply (root-caused 2026-07-10,
see openspec change `wake-speaker-warmup`). The satellite plays this warm-up
signal ahead of speech so the gate is already open when the first phoneme lands.

The signal is band-limited low-frequency noise (~40-80 Hz): loud enough for the
A10's detector to register within ~1 s, but effectively inaudible as program
material in the room, and outside the wake-word / ASR feature bands. Content
below ~20 Hz is deliberately excluded — high-pass filtering in the output chain
may strip it before the detector sees it.

`--dbfs`/`--out` render a single asset (the level chosen by the detector
validation pass, committed as `warmup.wav`). With no args the script writes the
three candidate levels (-42/-36/-30 dBFS) for that validation pass.

Idempotent: same params + same numpy build → byte-identical WAV (the noise is
drawn from a fixed seed).
"""
from __future__ import annotations

import argparse
import wave
from pathlib import Path

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[1]
CANNED_DIR = REPO_ROOT / "sounds" / "canned"
DEFAULT_OUT = CANNED_DIR / "warmup.wav"

SAMPLE_RATE = 22050  # matches the Piper-baked canned WAV rate
DURATION_S = 8.0  # covers the P95 wake→reply gap with margin
BAND_LOW_HZ = 40.0  # detector-visible; survives output-chain high-pass
BAND_HIGH_HZ = 80.0  # inaudible as program material; below wake/ASR bands
FADE_MS = 100  # click-free onset/offset
DBFS = -42.0  # RMS level relative to full scale; validated candidate default
SEED = 0x5A7E  # fixed → idempotent noise

CANDIDATE_DBFS = (-42.0, -36.0, -30.0)


def render_warmup(
    sample_rate: int = SAMPLE_RATE,
    duration_s: float = DURATION_S,
    band_low_hz: float = BAND_LOW_HZ,
    band_high_hz: float = BAND_HIGH_HZ,
    fade_ms: int = FADE_MS,
    dbfs: float = DBFS,
    seed: int = SEED,
) -> np.ndarray:
    n = int(sample_rate * duration_s)
    rng = np.random.RandomState(seed)
    noise = rng.standard_normal(n)

    # Brick-wall band-pass in the frequency domain: keep only [band_low, band_high].
    spectrum = np.fft.rfft(noise)
    freqs = np.fft.rfftfreq(n, d=1.0 / sample_rate)
    band = (freqs >= band_low_hz) & (freqs <= band_high_hz)
    spectrum[~band] = 0.0
    signal = np.fft.irfft(spectrum, n=n)

    # Normalise to the requested RMS level (dBFS is RMS relative to full scale).
    rms = np.sqrt(np.mean(signal**2))
    if rms > 0:
        target_rms = 10.0 ** (dbfs / 20.0)
        signal = signal * (target_rms / rms)

    # Click-free fades at both ends.
    fade_samples = int(sample_rate * fade_ms / 1000)
    if fade_samples > 0 and fade_samples * 2 < n:
        ramp = np.linspace(0.0, 1.0, fade_samples, endpoint=False)
        signal[:fade_samples] *= ramp
        signal[-fade_samples:] *= ramp[::-1]

    return np.clip(signal * 32767.0, -32768, 32767).astype(np.int16)


def write_wav(path: Path, samples: np.ndarray, sample_rate: int) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(samples.tobytes())


def _candidate_path(dbfs: float) -> Path:
    return CANNED_DIR / f"warmup-{abs(int(round(dbfs)))}dbfs.wav"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out",
        type=Path,
        default=None,
        help="render a single asset here (default: three candidate levels)",
    )
    parser.add_argument("--sample-rate", type=int, default=SAMPLE_RATE)
    parser.add_argument("--duration-s", type=float, default=DURATION_S)
    parser.add_argument("--band-low-hz", type=float, default=BAND_LOW_HZ)
    parser.add_argument("--band-high-hz", type=float, default=BAND_HIGH_HZ)
    parser.add_argument("--fade-ms", type=int, default=FADE_MS)
    parser.add_argument(
        "--dbfs",
        type=float,
        default=None,
        help="RMS level for a single --out asset (default: %(default)s)",
    )
    parser.add_argument("--seed", type=lambda s: int(s, 0), default=SEED)
    args = parser.parse_args()

    def render(dbfs: float) -> np.ndarray:
        return render_warmup(
            sample_rate=args.sample_rate,
            duration_s=args.duration_s,
            band_low_hz=args.band_low_hz,
            band_high_hz=args.band_high_hz,
            fade_ms=args.fade_ms,
            dbfs=dbfs,
            seed=args.seed,
        )

    if args.out is not None or args.dbfs is not None:
        out = args.out if args.out is not None else DEFAULT_OUT
        dbfs = args.dbfs if args.dbfs is not None else DBFS
        samples = render(dbfs)
        write_wav(out, samples, args.sample_rate)
        print(f"wrote {out} ({len(samples)} samples @ {args.sample_rate} Hz, {dbfs:g} dBFS)")
        return 0

    # No args: render the candidate levels for the detector-validation pass.
    for dbfs in CANDIDATE_DBFS:
        out = _candidate_path(dbfs)
        samples = render(dbfs)
        write_wav(out, samples, args.sample_rate)
        print(f"wrote {out} ({len(samples)} samples @ {args.sample_rate} Hz, {dbfs:g} dBFS)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
