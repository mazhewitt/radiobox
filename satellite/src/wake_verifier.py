"""Second-stage wake verifier: a numpy logistic regression over the
detector's own (16, 96) embedding window at the instant it fired.

Trained offline on the household wake corpus (`.scratch/wake-false-
activation-reduction/04`, experiment 1) and exported as plain arrays, so the
Pi needs neither scikit-learn nor pickle. A broken or missing weights file
means "verifier off" -- never "wake dead": `load` logs and returns None
rather than raising into the detect loop.
"""
from __future__ import annotations

import logging
from dataclasses import dataclass
from pathlib import Path

import numpy as np

LOG = logging.getLogger("radiobox.wakeword")

WINDOW_SHAPE = (16, 96)
_N = WINDOW_SHAPE[0] * WINDOW_SHAPE[1]


@dataclass(frozen=True)
class Verifier:
    mean: np.ndarray
    scale: np.ndarray
    coef: np.ndarray
    intercept: float

    def score(self, window: np.ndarray) -> float:
        """P(real wake) for a (16, 96) or (1, 16, 96) window."""
        x = np.asarray(window, dtype=np.float64).reshape(-1)
        z = self.coef @ ((x - self.mean) / self.scale) + self.intercept
        return float(1.0 / (1.0 + np.exp(-z)))


def load(path: str) -> Verifier | None:
    if not path or not path.strip():
        return None
    try:
        with np.load(Path(path), allow_pickle=False) as npz:
            v = Verifier(
                mean=np.asarray(npz["mean"], dtype=np.float64),
                scale=np.asarray(npz["scale"], dtype=np.float64),
                coef=np.asarray(npz["coef"], dtype=np.float64),
                intercept=float(npz["intercept"]),
            )
            shape = tuple(int(n) for n in npz["input_shape"])
        if shape != WINDOW_SHAPE or any(a.shape != (_N,) for a in (v.mean, v.scale, v.coef)):
            raise ValueError(f"expected {WINDOW_SHAPE} window / ({_N},) arrays, got {shape}")
    except Exception as err:
        LOG.warning("wake verifier disabled: cannot load %s (%s)", path, err)
        return None
    LOG.info("wake verifier loaded from %s", path)
    return v


def safe_score(verifier: Verifier | None, model) -> float | None:
    """The verifier's score for the window `model` just fired on, or None
    (verifier off, a model with no oww preprocessor, or ANY failure /
    non-finite score). None means "no verdict": the fire proceeds as a normal
    turn, so a verifier fault fails open rather than killing detection."""
    if verifier is None:
        return None
    try:
        window = window_of(model)
        if window is None:
            return None
        p = verifier.score(window)
    except Exception as err:
        LOG.warning("wake verifier failed; accepting fire unscored (%s)", err)
        return None
    if not np.isfinite(p):
        LOG.warning("wake verifier returned non-finite score %r; accepting fire unscored", p)
        return None
    return float(p)


def window_of(model) -> np.ndarray | None:
    """The detector's current 16-embedding window, or None for a model with
    no oww preprocessor (test doubles) -- the verifier is then skipped."""
    pre = getattr(model, "preprocessor", None)
    if pre is None:
        return None
    return np.asarray(pre.get_features(WINDOW_SHAPE[0]))[0]
