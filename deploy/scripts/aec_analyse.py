#!/usr/bin/env python3
"""Analyse AEC measurement recordings from xvf_aec_measure.sh.

Reads pairs of recordings (_prod.wav and _raw.wav) at each volume level and
reports:
  - Residual echo energy (how much speaker signal leaks through AEC)
  - ERLE (Echo Return Loss Enhancement) in dB
  - Phone reference signal detection (if phone_ref.wav was playing)
  - Effective SNR for the wake word detector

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


def detect_chirps(signal: np.ndarray, sr: int, chirp_freq: float = 2500.0,
                  chirp_dur: float = 0.2, gap_dur: float = 0.3) -> dict:
    """Detect repeated chirp pattern from phone_ref.wav in a recording.

    Returns dict with chirp_count, mean_chirp_power_db, mean_gap_power_db, snr_db.
    """
    period_samples = int((chirp_dur + gap_dur) * sr)
    chirp_samples = int(chirp_dur * sr)

    # Bandpass around chirp frequency using DFT on windows.
    window_ms = 50
    window_samples = int(window_ms * sr / 1000)
    hop = window_samples // 2
    n_windows = max(1, (len(signal) - window_samples) // hop)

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
        return {"chirp_count": 0, "mean_chirp_power_db": -120.0,
                "mean_gap_power_db": -120.0, "snr_db": 0.0}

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

    chirp_power = np.mean(powers[above]) if np.any(above) else 1e-10
    gap_power = np.mean(powers[~above]) if np.any(~above) else 1e-10

    chirp_db = 10 * np.log10(max(chirp_power, 1e-10))
    gap_db = 10 * np.log10(max(gap_power, 1e-10))

    return {
        "chirp_count": chirp_count,
        "mean_chirp_power_db": round(chirp_db, 1),
        "mean_gap_power_db": round(gap_db, 1),
        "snr_db": round(chirp_db - gap_db, 1),
    }


def analyse_volume_level(label: str, vol: str, prod_path: Path,
                         raw_path: Path | None) -> dict:
    """Analyse a single volume level's recordings."""
    result = {"label": label, "volume": vol}

    prod_l, prod_r, sr = read_wav_channels(prod_path)
    result["aec_output_rms_db"] = round(rms_db(prod_l), 1)
    result["aec_residual_rms_db"] = round(rms_db(prod_r), 1)

    if raw_path and raw_path.exists():
        raw_l, raw_r, _ = read_wav_channels(raw_path)
        raw_mic_rms = rms(raw_l)
        aec_out_rms = rms(prod_l)
        if aec_out_rms > 1e-10 and raw_mic_rms > 1e-10:
            erle = 20 * np.log10(raw_mic_rms / aec_out_rms)
            result["erle_db"] = round(erle, 1)
        else:
            result["erle_db"] = None
        result["raw_mic_rms_db"] = round(rms_db(raw_l), 1)
        result["far_end_ref_rms_db"] = round(rms_db(raw_r), 1)
    else:
        result["erle_db"] = None

    chirp_info = detect_chirps(prod_l, sr)
    result["phone_chirps_detected"] = chirp_info["chirp_count"]
    if chirp_info["chirp_count"] > 2:
        result["phone_snr_db"] = chirp_info["snr_db"]
    else:
        result["phone_snr_db"] = None

    return result


def find_recordings(directory: Path, label: str | None) -> list[tuple[str, str, Path, Path | None]]:
    """Find recording pairs in the directory. Returns (label, vol, prod_path, raw_path)."""
    pairs = []
    for prod in sorted(directory.glob("*_prod.wav")):
        name = prod.stem.replace("_prod", "")
        parts = name.rsplit("_vol", 1)
        if len(parts) == 2:
            rec_label, vol = parts
        else:
            rec_label, vol = name, "?"

        if label and rec_label != label:
            continue

        raw = prod.parent / f"{name}_raw.wav"
        pairs.append((rec_label, vol, prod, raw if raw.exists() else None))
    return pairs


def print_report(results: list[dict]) -> None:
    print()
    print("=" * 72)
    print("AEC Effectiveness Report")
    print("=" * 72)
    print()

    header = f"{'Volume':>8}  {'AEC Out':>10}  {'Residual':>10}  {'ERLE':>8}  {'Phone SNR':>10}  {'Chirps':>6}"
    units  = f"{'':>8}  {'(dBFS)':>10}  {'(dBFS)':>10}  {'(dB)':>8}  {'(dB)':>10}  {'':>6}"
    print(header)
    print(units)
    print("-" * 72)

    for r in results:
        vol = r["volume"]
        aec_out = f"{r['aec_output_rms_db']:>7.1f}" if r["aec_output_rms_db"] > -100 else "   quiet"
        residual = f"{r['aec_residual_rms_db']:>7.1f}" if r["aec_residual_rms_db"] > -100 else "   quiet"
        erle = f"{r['erle_db']:>5.1f}" if r.get("erle_db") is not None else "    n/a"
        phone_snr = f"{r['phone_snr_db']:>7.1f}" if r.get("phone_snr_db") is not None else "      n/a"
        chirps = f"{r['phone_chirps_detected']:>4}" if r["phone_chirps_detected"] > 0 else "    -"

        print(f"{vol:>8}  {aec_out:>10}  {residual:>10}  {erle:>8}  {phone_snr:>10}  {chirps:>6}")

    print()
    print("Key:")
    print("  AEC Out   = RMS of AEC'd beamform output (what wake word sees)")
    print("  Residual  = RMS of AEC residuals (what AEC couldn't cancel)")
    print("  ERLE      = Echo Return Loss Enhancement (raw mic dB - AEC output dB)")
    print("              Higher = better cancellation. <10 dB is poor, >20 dB is good.")
    print("  Phone SNR = Ratio of phone chirp energy to background in AEC'd output")
    print("              This is what the wake word has to work with.")
    print("  Chirps    = Number of phone chirp bursts detected in AEC'd output")
    print()

    # Flag problems.
    for r in results:
        if r.get("erle_db") is not None and r["erle_db"] < 10:
            print(f"  WARNING: ERLE at {r['volume']}% is only {r['erle_db']:.1f} dB — AEC is struggling.")
        if r.get("phone_snr_db") is not None and r["phone_snr_db"] < 6:
            print(f"  WARNING: Phone SNR at {r['volume']}% is only {r['phone_snr_db']:.1f} dB — "
                  f"wake word would have trouble hearing a voice.")
        if r["phone_chirps_detected"] == 0 and r["volume"] != "0":
            pass  # Phone may not have been playing; don't warn.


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
    for rec_label, vol, prod_path, raw_path in pairs:
        print(f"Analysing: {prod_path.name} ...", file=sys.stderr)
        results.append(analyse_volume_level(rec_label, vol, prod_path, raw_path))

    print_report(results)


if __name__ == "__main__":
    main()
