"""Experiment 1, step 2-3: replay every labelled clip through a prod-config
detector and cache the (16, 96) oww window at the replayed fire.

Run under the satellite venv (oww 0.6.0 + onnxruntime):

    PYTHONPATH=tools/turn_audit/src satellite/.venv/bin/python \
        .scratch/wake-false-activation-reduction/verifier-exp1/extract_features.py \
        ~/radiobox-wake-corpus/training-set/wake-training-set \
        ~/radiobox-wake-corpus/verifier/2026-10-01/features.npz

Detector built like prod (group_vars/all.yml: wake_confidence 0.72,
wake_patience 0, wake_detector_vad_threshold 0.5 since 2026-09-20, speex off),
except inference_framework='onnx' (no tflite wheel on macOS; prod runs tflite).
"""
from __future__ import annotations

import csv
import sys
import wave
import zlib
from multiprocessing import Pool
from pathlib import Path

import numpy as np

import wake_verifier

CONFIDENCE = 0.72
PATIENCE = 0
DETECTOR_VAD = 0.5
LABEL_SETS = ("labels-2026-08-30", "labels-2026-10-01")
REGIME_CUTOVER = "2026-09-20"  # detector VAD 0.5 deployed
N_AUG = 4  # train-only random start offsets per positive clip
WINDOW_SHAPE = (16, 96)

_model = None


def _get_model():
    global _model
    if _model is None:
        from openwakeword.model import Model

        _model = Model(
            wakeword_models=["hey_jarvis"],
            vad_threshold=DETECTOR_VAD,
            inference_framework="onnx",
        )
    return _model


def _reset(model, seed: int) -> None:
    # model.reset() re-primes the embedding buffer with 4 s of RANDOM noise
    # (as production's per-turn cleanup does); seed it so features are
    # reproducible. The VAD buffer is not touched by reset(): clear it so no
    # clip inherits the previous clip's speech state.
    np.random.seed(seed)
    model.reset()
    model.vad.reset_states()
    model.vad.prediction_buffer.clear()


def _step(model):
    def step(frame):
        scores = model.predict(np.asarray(frame, dtype=np.int16))
        best = max(scores.values()) if scores else 0.0
        return best, model.preprocessor.get_features(16)[0].astype(np.float32).copy()

    return step


def _read_wav(path: Path) -> np.ndarray:
    with wave.open(str(path), "rb") as w:
        assert w.getframerate() == 16000 and w.getnchannels() == 1 and w.getsampwidth() == 2
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16)


def _process(job):
    idx, path, is_positive = job
    model = _get_model()
    samples = _read_wav(Path(path))
    seed = zlib.crc32(Path(path).name.encode())
    _reset(model, seed)
    anchor = wake_verifier.extract_anchor(
        samples, _step(model), confidence=CONFIDENCE, patience=PATIENCE
    )
    aug = []
    if anchor is not None and is_positive:
        rng = np.random.default_rng(seed)
        for off in rng.integers(1, wake_verifier.FRAME_SAMPLES, size=N_AUG):
            _reset(model, seed + int(off))
            a = wake_verifier.extract_anchor(
                samples, _step(model), confidence=CONFIDENCE, patience=PATIENCE,
                start_offset=int(off),
            )
            if a is not None:
                aug.append(a.window)
    return idx, anchor, aug, len(samples)


def main(corpus: Path, out: Path) -> None:
    rows = []
    for ls in LABEL_SETS:
        rows += list(csv.DictReader(open(corpus / ls / "labels.csv")))
    wavs = {p.name: p for p in corpus.glob("clips/date=*/*.wav")}
    missing = [r["clip_id"] for r in rows if r["clip_id"] not in wavs]
    assert not missing, f"{len(missing)} clip_ids do not resolve: {missing[:3]}"
    assert len({r["clip_id"] for r in rows}) == len(rows), "duplicate clip_id"

    jobs = [(i, str(wavs[r["clip_id"]]), r["label"] == "true_wake") for i, r in enumerate(rows)]
    n = len(rows)
    X = np.zeros((n, *WINDOW_SHAPE), np.float32)
    fired = np.zeros(n, bool)
    anchor_score = np.full(n, np.nan, np.float32)
    offset_ms = np.full(n, -1, np.int32)
    dur_ms = np.zeros(n, np.int32)
    aug_X, aug_idx = [], []
    with Pool(8) as pool:
        for idx, anchor, aug, ns in pool.imap_unordered(_process, jobs, chunksize=8):
            dur_ms[idx] = ns * 1000 // 16000
            if anchor is not None:
                fired[idx] = True
                X[idx] = anchor.window
                anchor_score[idx] = anchor.score
                offset_ms[idx] = anchor.offset_ms
            for w in aug:
                aug_X.append(w)
                aug_idx.append(idx)

    dates = np.array([r["ts"][:10] for r in rows])
    labels = np.array([r["label"] for r in rows])
    out.parent.mkdir(parents=True, exist_ok=True)
    np.savez_compressed(
        out,
        X=X,
        fired=fired,
        y=(labels == "true_wake").astype(np.int8),
        label=labels,
        clip_id=np.array([r["clip_id"] for r in rows]),
        date=dates,
        ts=np.array([r["ts"] for r in rows]),
        confidence=np.array([float(r["confidence"]) for r in rows], np.float32),
        label_source=np.array([r["label_source"] for r in rows]),
        anchor_score=anchor_score,
        offset_ms=offset_ms,
        dur_ms=dur_ms,
        aug_X=np.array(aug_X, np.float32).reshape(-1, *WINDOW_SHAPE),
        aug_idx=np.array(aug_idx, np.int32),
        config=np.array(
            f"hey_jarvis onnx conf={CONFIDENCE} patience={PATIENCE} detector_vad={DETECTOR_VAD}"
        ),
    )

    regime = np.where(dates >= REGIME_CUTOVER, "post", "pre")
    table = wake_verifier.refire_table(zip(labels, regime, fired))
    print(f"wrote {out}  ({n} clips, {fired.sum()} fired, {len(aug_X)} aug windows)")
    print("\n| label | regime | n | re-fired | rate |\n|---|---|---|---|---|")
    for key in sorted(table):
        t = table[key]
        print(f"| {key[0]} | {key[1]} | {t['n']} | {t['fired']} | {t['rate']:.1%} |")
    fo = offset_ms[fired & (labels == "true_wake")]
    print(f"\ntrue-wake fire offset ms: median {np.median(fo):.0f}, "
          f"p10 {np.percentile(fo, 10):.0f}, p90 {np.percentile(fo, 90):.0f}")


if __name__ == "__main__":
    main(Path(sys.argv[1]).expanduser(), Path(sys.argv[2]).expanduser())
