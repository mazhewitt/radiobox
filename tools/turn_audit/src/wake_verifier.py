"""Feature extraction for a second-stage wake verifier.

The verifier sees exactly what production's detector saw at the instant it
fired: OpenWakeWord's (16, 96) embedding window, i.e. the tensor oww's own
verifier hook passes to ``predict_proba(get_features(16))``. Anchoring on the
replayed fire (rather than on "frames that scored high") keeps training and
inference aligned by construction.

Clips that do not re-fire under the replayed config are outside the
verifier's domain -- it only ever runs on fires -- so ``extract_anchor``
returns None for them and callers must report them separately rather than
train or evaluate on them.

Pure like ``wake_replay``: the detector is an injected ``step_fn`` so unit
tests never load openwakeword or read audio. ``StepFn(frame)`` returns the
frame's (gated) best score and the detector's window right after that
predict; the window is opaque here (an ndarray in the real runner).
"""
from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Callable, Iterable, Sequence

from wake_replay import FRAME_MS, FRAME_SAMPLES, SAMPLE_RATE, fires

StepFn = Callable[[Sequence[int]], "tuple[float, Any]"]


@dataclass(frozen=True)
class Anchor:
    frame_index: int  # index into the (possibly offset) frame stream
    offset_ms: int  # start of the firing frame, relative to the clip
    score: float  # gated detector score on the firing frame
    window: Any  # detector window right after the firing predict


def extract_anchor(
    samples: Sequence[int],
    step_fn: StepFn,
    *,
    confidence: float,
    patience: int = 0,
    start_offset: int = 0,
) -> Anchor | None:
    """Stream `samples` through `step_fn` in production-sized frames and
    return the window at the frame production would fire on, else None.

    Streaming stops at the fire (production hands off to the turn there).
    `start_offset` drops leading samples -- train-only jitter, mirroring
    oww's own random-start augmentation for verifier training.
    """
    scores: list[float] = []
    windows: list[Any] = []
    for start in range(start_offset, len(samples) - FRAME_SAMPLES + 1, FRAME_SAMPLES):
        score, window = step_fn(samples[start : start + FRAME_SAMPLES])
        scores.append(float(score))
        windows.append(window)
        # Re-run the production gate on the scores so far; it fires on the
        # newest frame or not at all (earlier frames already returned None).
        if fires(scores, confidence=confidence, patience=patience) is not None:
            i = len(scores) - 1
            return Anchor(
                frame_index=i,
                offset_ms=start_offset * 1000 // SAMPLE_RATE + i * FRAME_MS,
                score=scores[i],
                window=windows[i],
            )
    return None


def refire_table(rows: Iterable[tuple[str, str, bool]]) -> dict:
    """(label, regime, fired) rows -> {(label, regime|'all'): {n, fired, rate}}.

    This is ``wake_replay.reproduction_report`` split by detector regime: at
    the production config the true-wake rate is the corpus's replay-fidelity
    gate, and must be checked before any model is trained on the windows.
    """
    counts: dict = {}
    for label, regime, fired in rows:
        for key in ((label, regime), (label, "all")):
            n, f = counts.get(key, (0, 0))
            counts[key] = (n + 1, f + int(fired))
    return {
        key: {"n": n, "fired": f, "rate": f / n} for key, (n, f) in counts.items()
    }
