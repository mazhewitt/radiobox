"""The committed tick cue is sonically distinct from the boop cue.

Reads the committed WAV assets and measures them offline: duration,
zero-crossing pitch contour, centre frequency and amplitude envelope.
"""

from __future__ import annotations

import wave
from pathlib import Path

import numpy as np

CANNED_DIR = Path(__file__).resolve().parents[2] / "sounds" / "canned"
SEGMENTS = 4


def _load(name: str) -> tuple[np.ndarray, int]:
    with wave.open(str(CANNED_DIR / f"{name}.wav")) as w:
        assert w.getsampwidth() == 2
        assert w.getnchannels() == 1
        rate = w.getframerate()
        frames = w.readframes(w.getnframes())
    return np.frombuffer(frames, dtype="<i2").astype(np.float64), rate


def _zero_crossing_hz(samples: np.ndarray, rate: int) -> float:
    signs = np.signbit(samples)
    crossings = np.count_nonzero(signs[1:] != signs[:-1])
    return crossings * rate / (2.0 * len(samples))


def _audible(samples: np.ndarray) -> np.ndarray:
    """Trim leading/trailing near-silence so the contour sees only the tone."""
    loud = np.nonzero(np.abs(samples) > 0.05 * np.max(np.abs(samples)))[0]
    return samples[loud[0] : loud[-1] + 1]


def _contour(samples: np.ndarray, rate: int) -> list[float]:
    return [_zero_crossing_hz(seg, rate) for seg in np.array_split(_audible(samples), SEGMENTS)]


def _envelope(samples: np.ndarray, rate: int) -> np.ndarray:
    win = max(1, rate // 200)  # 5 ms windows
    n = len(samples) // win
    return np.sqrt(np.mean(samples[: n * win].reshape(n, win) ** 2, axis=1))


# spec: wake-word-loop/tick-is-sonically-distinct-from-the-boop
def test_tick_is_sonically_distinct_from_the_boop():
    tick, tick_rate = _load("tick")
    boop, boop_rate = _load("boop")

    # THEN tick duration <= 120 ms
    assert len(tick) / tick_rate <= 0.120

    # AND tick pitch contour is descending: start highest, end lower
    tick_contour = _contour(tick, tick_rate)
    assert tick_contour[0] == max(tick_contour), tick_contour
    assert tick_contour[-1] < tick_contour[0] * 0.9, tick_contour
    assert all(b <= a for a, b in zip(tick_contour, tick_contour[1:])), tick_contour

    # AND boop is a steady ~880 Hz tone: neither rises nor falls
    boop_contour = _contour(boop, boop_rate)
    for hz in boop_contour:
        assert abs(hz - 880.0) <= 880.0 * 0.03, boop_contour

    # AND centre frequencies differ by >= 200 Hz
    tick_centre = _zero_crossing_hz(_audible(tick), tick_rate)
    boop_centre = _zero_crossing_hz(_audible(boop), boop_rate)
    assert abs(tick_centre - boop_centre) >= 200.0, (tick_centre, boop_centre)

    # AND tick envelope is percussive (fast attack, fast decay); boop sustained
    tick_env = _envelope(tick, tick_rate)
    peak = int(np.argmax(tick_env))
    assert peak * 5 <= 20, f"tick attack too slow: peak at {peak * 5} ms"
    assert tick_env[-1] <= 0.2 * tick_env[peak], tick_env
    assert np.mean(tick_env[len(tick_env) // 2 :]) <= 0.5 * tick_env[peak], tick_env

    boop_env = _envelope(_audible(boop), boop_rate)
    middle = boop_env[len(boop_env) // 5 : 4 * len(boop_env) // 5]
    assert np.min(middle) >= 0.7 * np.max(boop_env), "boop is not a sustained tone"
