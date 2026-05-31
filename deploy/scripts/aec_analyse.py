#!/usr/bin/env python3
"""Analyse AEC measurement recordings from xvf_aec_measure.sh.

Each recording is a stereo WAV from the XVF3800's experiment mux:
  L = MUX_PROCESSED_MICS       (beamformed mic input, pre-AEC baseline)
  R = MUX_USER_CHOSEN_CHANNELS (fully processed output, post-AEC)

For each recording at volume V the script reports:
  - L RMS, R RMS in dBFS
  - ERLE = 20 * log10(rms_L / rms_R) — how much energy AEC removed
  - Phone chirp energy in L vs R — whether AEC also suppressed the
    voice signal we wanted preserved (negative = voice suppressed)

Usage:
    python3 aec_analyse.py /tmp/aec_measure/ --label mytest
    python3 aec_analyse.py /tmp/aec_measure/  # analyses all recordings found
"""
from __future__ import annotations

import argparse
import sys
import wave
from pathlib import Path

import numpy as np


def read_wav_channels(path: Path) -> tuple[np.ndarray, np.ndarray, int]:
    """Read a stereo WAV and return (left, right, sample_rate) as float64 arrays."""
    with wave.open(str(path), "rb") as wf:
        nch = wf.getnchannels()
        sr = wf.getframerate()
        frames = wf.readframes(wf.getnframes())
    raw = np.frombuffer(frames, dtype=np.int16).astype(np.float64)
    if nch == 2:
        left = raw[0::2]
        right = raw[1::2]
    else:
        left = raw
        right = np.zeros_like(raw)
    return left, right, sr


def rms(signal: np.ndarray) -> float:
    if len(signal) == 0:
        return 0.0
    return float(np.sqrt(np.mean(signal ** 2)))


def rms_db(signal: np.ndarray) -> float:
    r = rms(signal)
    if r < 1e-10:
        return -120.0
    return 20 * np.log10(r / 32768.0)


def chirp_band_energy_db(signal: np.ndarray, sr: int,
                         chirp_freq: float = 2500.0,
                         window_ms: int = 50) -> tuple[float, int]:
    """Energy in the chirp frequency band, plus a count of chirps detected.

    Returns (mean_chirp_band_db, chirp_count).
    Slides a window over the signal, computes power in a ±10% band around
    chirp_freq, and counts excursions above a noise-floor threshold.
    """
    window_samples = int(window_ms * sr / 1000)
    hop = window_samples // 2
    n_windows = max(1, (len(signal) - window_samples) // hop)
    if n_windows < 2:
        return -120.0, 0

    chirp_bin_lo = int(chirp_freq * 0.9 * window_samples / sr)
    chirp_bin_hi = int(chirp_freq * 1.1 * window_samples / sr) + 1

    powers = np.zeros(n_windows)
    for i in range(n_windows):
        start = i * hop
        chunk = signal[start:start + window_samples]
        if len(chunk) < window_samples:
            break
        spectrum = np.abs(np.fft.rfft(chunk * np.hanning(len(chunk))))
        powers[i] = np.mean(spectrum[chirp_bin_lo:chirp_bin_hi] ** 2)

    if np.max(powers) < 1e-6:
        return -120.0, 0

    threshold = np.max(powers) * 0.15
    above = powers > threshold
    chirp_count = 0
    in_chirp = False
    for v in above:
        if v and not in_chirp:
            chirp_count += 1
            in_chirp = True
        elif not v:
            in_chirp = False

    chirp_power = np.mean(powers[above]) if np.any(above) else np.mean(powers)
    return 10 * np.log10(max(chirp_power, 1e-10)), chirp_count


def analyse_recording(label: str, vol: str, path: Path) -> dict:
    """Analyse one stereo recording (L=pre-AEC, R=post-AEC)."""
    left, right, sr = read_wav_channels(path)

    l_rms_db = rms_db(left)
    r_rms_db = rms_db(right)
    l_rms_lin = rms(left)
    r_rms_lin = rms(right)

    if l_rms_lin > 1e-10 and r_rms_lin > 1e-10:
        erle = 20 * np.log10(l_rms_lin / r_rms_lin)
    else:
        erle = None

    l_chirp_db, l_chirps = chirp_band_energy_db(left, sr)
    r_chirp_db, r_chirps = chirp_band_energy_db(right, sr)

    # Voice preservation: how much of the phone chirp's energy survives the
    # AEC. 0 dB = perfectly preserved, negative = AEC ate the voice.
    if l_chirps > 2 and r_chirps > 2:
        voice_preservation_db = r_chirp_db - l_chirp_db
    else:
        voice_preservation_db = None

    return {
        "label": label,
        "volume": vol,
        "l_rms_db": round(l_rms_db, 1),
        "r_rms_db": round(r_rms_db, 1),
        "erle_db": round(erle, 1) if erle is not None else None,
        "l_chirps": l_chirps,
        "r_chirps": r_chirps,
        "l_chirp_db": round(l_chirp_db, 1) if l_chirps > 0 else None,
        "r_chirp_db": round(r_chirp_db, 1) if r_chirps > 0 else None,
        "voice_preservation_db": round(voice_preservation_db, 1)
            if voice_preservation_db is not None else None,
    }


def find_recordings(directory: Path, label: str | None) -> list[tuple[str, str, Path]]:
    """Find sweep recordings. Returns (label, volume, path) tuples."""
    pairs = []
    for path in sorted(directory.glob("*_vol*.wav")):
        # Skip the legacy _prod / _raw pair format from the old script.
        if path.stem.endswith("_prod") or path.stem.endswith("_raw"):
            continue
        name = path.stem
        parts = name.rsplit("_vol", 1)
        if len(parts) != 2:
            continue
        rec_label, vol = parts
        if label and rec_label != label:
            continue
        pairs.append((rec_label, vol, path))
    return pairs


def print_report(results: list[dict]) -> None:
    print()
    print("=" * 80)
    print("AEC Effectiveness Report")
    print("L = MUX_PROCESSED_MICS (pre-AEC)   R = MUX_USER_CHOSEN_CHANNELS (post-AEC)")
    print("=" * 80)
    print()

    header = (
        f"{'Vol':>4}  {'L (pre)':>8}  {'R (post)':>9}  {'ERLE':>7}  "
        f"{'L chirp':>9}  {'R chirp':>9}  {'Voice':>8}"
    )
    units = (
        f"{'%':>4}  {'(dBFS)':>8}  {'(dBFS)':>9}  {'(dB)':>7}  "
        f"{'(dB)':>9}  {'(dB)':>9}  {'(dB)':>8}"
    )
    print(header)
    print(units)
    print("-" * 80)

    for r in results:
        vol = r["volume"]
        l_db = f"{r['l_rms_db']:>7.1f}"
        r_db = f"{r['r_rms_db']:>8.1f}"
        erle = f"{r['erle_db']:>6.1f}" if r["erle_db"] is not None else "    n/a"
        l_chirp = f"{r['l_chirp_db']:>8.1f}" if r["l_chirp_db"] is not None else "     n/a"
        r_chirp = f"{r['r_chirp_db']:>8.1f}" if r["r_chirp_db"] is not None else "     n/a"
        voice = (f"{r['voice_preservation_db']:>7.1f}"
                 if r["voice_preservation_db"] is not None else "     n/a")

        print(f"{vol:>4}  {l_db:>8}  {r_db:>9}  {erle:>7}  "
              f"{l_chirp:>9}  {r_chirp:>9}  {voice:>8}")

    print()
    print("Key:")
    print("  L (pre)   RMS of the beamformed mic input — what the AEC sees coming in.")
    print("  R (post)  RMS of the fully processed output — what wake/ASR receive.")
    print("  ERLE      Echo Return Loss Enhancement = 20*log10(rms_L/rms_R).")
    print("            How much energy the AEC removed. >20 dB good, <10 dB poor.")
    print("  L chirp   Phone chirp band energy in pre-AEC channel (reference).")
    print("  R chirp   Phone chirp band energy in post-AEC channel.")
    print("  Voice     R_chirp − L_chirp. 0 dB = voice preserved. Negative = AEC")
    print("            also suppressed the voice we wanted to keep.")
    print()

    for r in results:
        if r["erle_db"] is not None and r["erle_db"] < 10 and r["volume"] != "0":
            print(f"  WARNING: ERLE at {r['volume']}% is only {r['erle_db']:.1f} dB — "
                  f"AEC is leaking speaker signal.")
        if (r["voice_preservation_db"] is not None
                and r["voice_preservation_db"] < -6):
            print(f"  WARNING: Voice attenuated by {-r['voice_preservation_db']:.1f} dB at "
                  f"{r['volume']}% — AEC is over-cancelling, eating the user's voice.")


def main():
    parser = argparse.ArgumentParser(description="Analyse AEC measurement recordings")
    parser.add_argument("directory", type=Path, help="Directory containing recordings")
    parser.add_argument("--label", help="Filter to recordings with this label")
    args = parser.parse_args()

    if not args.directory.is_dir():
        print(f"ERROR: {args.directory} is not a directory", file=sys.stderr)
        sys.exit(1)

    pairs = find_recordings(args.directory, args.label)
    if not pairs:
        print(f"No recordings found in {args.directory}", file=sys.stderr)
        if args.label:
            print(f"  (filtered by label '{args.label}')", file=sys.stderr)
        sys.exit(1)

    results = []
    for rec_label, vol, path in pairs:
        print(f"Analysing: {path.name} ...", file=sys.stderr)
        results.append(analyse_recording(rec_label, vol, path))

    print_report(results)


if __name__ == "__main__":
    main()
