#!/usr/bin/env python3
"""Offline replay of `vad_endpointed_capture` over a labelled clip corpus.

Not part of the runtime image or CI — a manual investigation tool for tuning
the VAD-endpointed-capture knobs against real household audio
(`.scratch/voice-reliability/02-vad-short-command-endpointing.md`).

Each clip on disk is `preroll + first capture window` as spooled by
`wake_clips.py` (see `wake.capture`'s `preroll_bytes` span attribute — 20480
bytes = 640ms @ 16kHz s16 mono for the clips this tool was built against).
This harness skips the preroll span and replays only the post-wake audio
through the REAL `vad_endpointed_capture`, chunked exactly the way the live
capture loop chunks (`FRAME_SAMPLES`-sized frames from `wakeword.py`), against
caller-supplied VAD config. It also reports what a "count preroll-tail speech
as evidence" policy would have decided, by running the same VAD over the last
`--preroll-tail-ms` of the preroll span.

Usage:
    RADIOBOX_CLIP_CORPUS_DIR=/path/to/clips python3 satellite/tools/replay_vad.py \\
        [--preroll-bytes 20480] [--threshold 0.5] [--no-speech-ms 500] \\
        [--min-speech-ms 200] [--tail-ms 300] [--preroll-tail-ms 300]

Clips are matched by filename `<ts>_<turn_id>_c<conf>.wav`. Pass
`--turn-ids id1,id2,...` to restrict to specific turns (e.g. the 3 known
failures), otherwise every `*.wav` in the corpus dir is replayed.
"""
from __future__ import annotations

import argparse
import os
import sys
import wave
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from capture import FRAME_SAMPLES, SAMPLE_RATE  # noqa: E402
from config import DEFAULT_VAD_PREROLL_BOUNDARY_MS  # noqa: E402
from vad_capture import (  # noqa: E402
    SileroVoiceActivityDetector,
    preroll_tail_has_speech,
    prime_vad_with_preroll,
    vad_endpointed_capture,
)


def _read_wav_samples(path: Path) -> np.ndarray:
    with wave.open(str(path), "rb") as wf:
        assert wf.getframerate() == SAMPLE_RATE, f"{path}: unexpected rate {wf.getframerate()}"
        assert wf.getnchannels() == 1, f"{path}: expected mono"
        assert wf.getsampwidth() == 2, f"{path}: expected s16"
        raw = wf.readframes(wf.getnframes())
    return np.frombuffer(raw, dtype=np.int16)


def _frame_iter(samples: np.ndarray):
    n = FRAME_SAMPLES
    for off in range(0, samples.size, n):
        chunk = samples[off : off + n]
        if chunk.size < n:
            # Pad the tail frame with zeros, matching how a live capture's
            # last partial buffer would still be a fixed FRAME_SAMPLES read.
            chunk = np.pad(chunk, (0, n - chunk.size))
        yield chunk


def replay_one(
    path: Path,
    *,
    preroll_bytes: int,
    threshold: float,
    no_speech_ms: int,
    min_speech_ms: int,
    tail_ms: int,
    preroll_tail_ms: int,
    preroll_boundary_ms: int = DEFAULT_VAD_PREROLL_BOUNDARY_MS,
) -> dict:
    samples = _read_wav_samples(path)
    preroll_samples = preroll_bytes // 2  # s16 = 2 bytes/sample
    preroll = samples[:preroll_samples]
    post_wake = samples[preroll_samples:]

    # Mirror the production window-1 driver exactly:
    # 1. relax the min-speech gate to "any chunk counts" when the preroll's
    #    tail shows continuous speech right up to the wake→capture boundary
    #    (independent throwaway-VAD check);
    # 2. prime the SAME vad instance window 1 will use with the preroll
    #    audio, so it isn't cold-started right at the boundary.
    boundary_speech = preroll_tail_has_speech(
        preroll, threshold=threshold, boundary_ms=preroll_boundary_ms
    )
    effective_min_speech_ms = 0 if boundary_speech else min_speech_ms

    vad = SileroVoiceActivityDetector()
    prime_vad_with_preroll(vad, preroll)
    frames = _frame_iter(post_wake)
    captured, speech_seen, speech_ms, no_speech_bailed, first_speech_ns = (
        vad_endpointed_capture(
            frames,
            vad,
            max_frames=1_000_000,
            tail_ms=tail_ms,
            no_speech_ms=no_speech_ms,
            threshold=threshold,
            min_speech_ms=effective_min_speech_ms,
        )
    )

    return {
        "file": path.name,
        "speech_seen": speech_seen,
        "no_speech_bailed": no_speech_bailed,
        "speech_ms": speech_ms,
        "boundary_speech": boundary_speech,
        "post_wake_samples": int(post_wake.size),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--corpus-dir", default=os.environ.get("RADIOBOX_CLIP_CORPUS_DIR"))
    # 20480 bytes = 640ms @ 16kHz s16 mono = DEFAULT_PREROLL_MS (600ms, see
    # wakeword.py) rounded up to whole VAD_CHUNK_SAMPLES/PrerollBuffer
    # frames at capture time — this is the CLIP-FORMAT default (what
    # wake_clips.py actually spooled for the corpus this tool was built
    # against), not independently chosen. If RADIOBOX_WAKE_PREROLL_MS is
    # ever changed from its 600ms default, clips spooled under the new
    # value need a correspondingly different --preroll-bytes here, or the
    # preroll/post-wake split computed below will be wrong.
    ap.add_argument("--preroll-bytes", type=int, default=20480)
    ap.add_argument("--threshold", type=float, default=0.5)
    ap.add_argument("--no-speech-ms", type=int, default=500)
    ap.add_argument("--min-speech-ms", type=int, default=200)
    ap.add_argument("--tail-ms", type=int, default=300)
    ap.add_argument("--preroll-tail-ms", type=int, default=300)
    ap.add_argument("--turn-ids", default=None, help="comma-separated turn_id substrings to filter")
    args = ap.parse_args()

    if not args.corpus_dir:
        print("error: --corpus-dir or RADIOBOX_CLIP_CORPUS_DIR required", file=sys.stderr)
        return 2
    corpus_dir = Path(args.corpus_dir)
    if not corpus_dir.is_dir():
        print(f"error: {corpus_dir} is not a directory", file=sys.stderr)
        return 2

    wavs = sorted(corpus_dir.glob("*.wav"))
    if args.turn_ids:
        ids = [t.strip() for t in args.turn_ids.split(",") if t.strip()]
        wavs = [w for w in wavs if any(t in w.name for t in ids)]

    if not wavs:
        print("no matching clips found", file=sys.stderr)
        return 1

    print(
        f"{'file':<60} {'speech_seen':<12} {'no_speech_bail':<15} "
        f"{'speech_ms':<10} {'boundary_speech':<16}"
    )
    for path in wavs:
        try:
            result = replay_one(
                path,
                preroll_bytes=args.preroll_bytes,
                threshold=args.threshold,
                no_speech_ms=args.no_speech_ms,
                min_speech_ms=args.min_speech_ms,
                tail_ms=args.tail_ms,
                preroll_tail_ms=args.preroll_tail_ms,
            )
        except Exception as err:  # noqa: BLE001
            print(f"{path.name:<60} ERROR {err}")
            continue
        print(
            f"{result['file']:<60} {str(result['speech_seen']):<12} "
            f"{str(result['no_speech_bailed']):<15} {result['speech_ms']:<10} "
            f"{str(result['boundary_speech']):<16}"
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
