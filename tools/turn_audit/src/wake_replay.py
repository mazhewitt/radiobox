"""Offline replay of wake clips through an OpenWakeWord detector.

Purpose: answer "of the fires we actually had, which would config X have
kept?" by streaming each corpus clip back through the detector in the same
80 ms frames production uses.

**Read this before trusting any sweep built on top of it.** A replay is only
meaningful if the clip contains the audio the detector originally fired on.
It does not automatically: a clip starts `wake_clip_preroll_ms` before the
detection instant, while OpenWakeWord classifies a ~1.4 s context window and
fires 96-700 ms *after* the phrase ends. When that preroll is too short the
saved phrase is truncated and the clip cannot reproduce its own detection.
Measured 2026-08-09 on the 486-clip labelled corpus collected at 600 ms of
preroll: replaying at the production config reproduced only 36 % of true
fires (median peak 0.35 against the 0.72 gate) and 3 % of false ones.

So `reproduction_report` is the gate: run it at the production config first
and require a high true-fire reproduction rate. Only then is a config sweep
measuring detector behaviour rather than clip truncation.

Everything here is pure and takes an injected `predict_fn`, so the unit
tests never load openwakeword (an optional, platform-heavy dependency).
"""
from __future__ import annotations

import io
import wave
from dataclasses import dataclass
from typing import Callable, Iterable, Sequence

from clips import window1_wav

SAMPLE_RATE = 16000
# Production's frame size: satellite/src/capture.py FRAME_SAMPLES (80 ms).
FRAME_SAMPLES = 1280
FRAME_MS = FRAME_SAMPLES * 1000 // SAMPLE_RATE

# Per-frame scorer: takes one frame of int16 samples, returns the best score.
PredictFn = Callable[[Sequence[int]], float]


def clip_samples(wav_bytes: bytes, *, include_tail: bool = False) -> list[int]:
    """A wake clip's int16 samples for replay. By default the clip is cut
    where capture window 1 ended: since .scratch/satellite-post-wake-
    endpointing/01 clips carry ~1500 ms of later audio (boop, window 2, room)
    and a fire there is not a reproduction of the saved detection, so the
    replay-fidelity gate and any knob sweep must not count it."""
    raw_wav = wav_bytes if include_tail else window1_wav(wav_bytes)
    with wave.open(io.BytesIO(raw_wav)) as w:
        raw = w.readframes(w.getnframes())
    return [
        int.from_bytes(raw[i : i + 2], "little", signed=True)
        for i in range(0, len(raw), 2)
    ]


def fires(scores: Iterable[float], *, confidence: float, patience: int = 0) -> int | None:
    """Index of the frame at which production would have fired, else None.

    Mirrors the gate in ``satellite/src/detect_loop.py``: a frame at or above
    `confidence` extends a streak, anything below resets it, and with
    `patience > 0` the fire needs `patience` consecutive qualifying frames.
    Patience is deliberately reimplemented rather than delegated to
    openwakeword's own ``predict(patience=...)``, which is broken in 0.6.0
    (it reads back its own zeroed prediction buffer and can never re-fire).

    KEEP IN SYNC with detect_loop.run_loop -- a sweep whose gate differs
    from production's measures the wrong thing.
    """
    streak = 0
    for i, score in enumerate(scores):
        if score < confidence:
            streak = 0
            continue
        streak += 1
        if patience <= 0 or streak >= patience:
            return i
    return None


def score_frames(
    samples: Sequence[int],
    predict_fn: PredictFn,
    *,
    prime_ms: int = 0,
) -> list[float]:
    """Score `samples` frame by frame, optionally after `prime_ms` of leading
    silence to fill the detector's internal mel/embedding buffers.

    Priming does NOT recover a truncated wake phrase -- it only removes the
    cold-buffer artefact at clip start (measured: 0/1000/2000 ms of priming
    gave the same reproduction rate on the 600 ms-preroll corpus).
    """
    pad = [0] * (SAMPLE_RATE * prime_ms // 1000)
    audio = list(pad) + list(samples)
    out = []
    for start in range(0, len(audio) - FRAME_SAMPLES + 1, FRAME_SAMPLES):
        out.append(float(predict_fn(audio[start : start + FRAME_SAMPLES])))
    return out


@dataclass(frozen=True)
class ReplayResult:
    clip_id: str
    label: str
    fired: bool
    peak_score: float
    peak_offset_ms: int


def replay_clip(
    clip_id: str,
    label: str,
    samples: Sequence[int],
    predict_fn: PredictFn,
    *,
    confidence: float,
    patience: int = 0,
    prime_ms: int = 0,
) -> ReplayResult:
    scores = score_frames(samples, predict_fn, prime_ms=prime_ms)
    primed_frames = (SAMPLE_RATE * prime_ms // 1000) // FRAME_SAMPLES
    if not scores:
        return ReplayResult(clip_id, label, False, 0.0, 0)
    peak_i = max(range(len(scores)), key=lambda i: scores[i])
    return ReplayResult(
        clip_id=clip_id,
        label=label,
        fired=fires(scores, confidence=confidence, patience=patience) is not None,
        peak_score=scores[peak_i],
        # Offset into the CLIP (priming frames removed); may be negative if
        # the peak lands inside the primed silence.
        peak_offset_ms=(peak_i - primed_frames) * FRAME_MS,
    )


def reproduction_report(results: Sequence[ReplayResult]) -> dict:
    """Per-label fire counts. At the production config the `true_wake` rate
    is the corpus's replay-fidelity gate (see module docstring)."""
    report: dict = {}
    for label in sorted({r.label for r in results}):
        rows = [r for r in results if r.label == label]
        fired = sum(1 for r in rows if r.fired)
        peaks = sorted(r.peak_score for r in rows)
        report[label] = {
            "n": len(rows),
            "fired": fired,
            "rate": fired / len(rows) if rows else 0.0,
            "median_peak": peaks[len(peaks) // 2] if peaks else 0.0,
        }
    return report
