"""Train + export the second-stage wake verifier (`radiobox-wake-verifier train`).

Ported from the winning path of experiment 1
(`.scratch/wake-false-activation-reduction/verifier-exp1/train_eval.py`):
a class-balanced logistic regression on the mean-pooled (96-d) oww window,
C=0.1, day-grouped 5-fold CV plus a temporal split at the detector-VAD
cutover. The fit is exported as a tied-weight flat 1536-d LR -- the array
layout `satellite/src/wake_verifier.py::load` reads -- so the Pi needs
neither scikit-learn nor pickle.

scikit-learn is a training-only dependency (the `[train]` extra); it is
imported lazily so the rest of the package installs without it.
"""
from __future__ import annotations

import json
from datetime import date as _date
from pathlib import Path

import numpy as np

C = 0.1
LOSSES = (0.01, 0.02, 0.05)
DEPLOY_LOSS = 0.012  # true-wake loss the shipped threshold is set at
N_FOLDS = 5
CUTOVER = "2026-09-20"  # detector VAD 0.5 deployed; temporal split point
SEED = 0
WINDOW_SHAPE = (16, 96)


def feat_mean(W: np.ndarray) -> np.ndarray:
    return W.mean(axis=1)


# --- metrics ----------------------------------------------------------------

def threshold_at_loss(true_scores, loss):
    """Largest threshold rejecting (score < t) at most `loss` of true wakes."""
    s = np.sort(true_scores)
    return s[int(np.floor(loss * len(s)))]


def false_rejected(scores, y, loss):
    t = threshold_at_loss(scores[y == 1], loss)
    return float(np.mean(scores[y == 0] < t))


def summarise(scores, y):
    from sklearn.metrics import roc_auc_score

    out = {"auc": float(roc_auc_score(y, scores)), "n_true": int(y.sum()), "n_false": int((y == 0).sum())}
    for L in LOSSES:
        out[f"rej@{L:.0%}"] = false_rejected(scores, y, L)
    return out


# --- splits -----------------------------------------------------------------

def day_folds(dates, y, n_folds=N_FOLDS):
    """Whole days to folds, greedily balancing false count (then true count)."""
    days = sorted(set(dates))
    nf = {d: int(((dates == d) & (y == 0)).sum()) for d in days}
    nt = {d: int(((dates == d) & (y == 1)).sum()) for d in days}
    load = [[0, 0] for _ in range(n_folds)]
    fold_of = {}
    for d in sorted(days, key=lambda d: (-nf[d], -nt[d], d)):
        k = min(range(n_folds), key=lambda k: (load[k][0], load[k][1], k))
        fold_of[d] = k
        load[k][0] += nf[d]
        load[k][1] += nt[d]
    return np.array([fold_of[d] for d in dates])


# --- model ------------------------------------------------------------------

def fit(W, y, c=C):
    from sklearn.linear_model import LogisticRegression
    from sklearn.preprocessing import StandardScaler

    X = feat_mean(W)
    sc = StandardScaler().fit(X)
    lr = LogisticRegression(C=c, class_weight="balanced", max_iter=5000, random_state=SEED)
    lr.fit(sc.transform(X), y)
    return sc, lr


def decision(model, W):
    sc, lr = model
    return lr.decision_function(sc.transform(feat_mean(W)))


def cv_oof(W, y, folds, c=C):
    oof = np.zeros(len(y))
    per_fold = []
    for k in range(N_FOLDS):
        te, tr = np.where(folds == k)[0], np.where(folds != k)[0]
        oof[te] = decision(fit(W[tr], y[tr], c), W[te])
        per_fold.append(summarise(oof[te], y[te]))
    return oof, per_fold


def temporal(W, y, dates, c=C):
    tr, te = np.where(dates < CUTOVER)[0], np.where(dates >= CUTOVER)[0]
    return summarise(decision(fit(W[tr], y[tr], c), W[te]), y[te])


def export_arrays(model) -> dict:
    """Mean-pool is linear: re-express the 96-d LR as a tied-weight flat
    1536-d LR in the satellite scorer's layout."""
    sc, lr = model
    n = WINDOW_SHAPE[0]
    return {
        "mean": np.tile(sc.mean_, n).astype(np.float64),
        "scale": (np.tile(sc.scale_, n) * n).astype(np.float64),
        "coef": np.tile(lr.coef_[0], n).astype(np.float64),
        "intercept": np.float64(lr.intercept_[0]),
        "input_shape": np.array(WINDOW_SHAPE),
    }


def sigmoid(z):
    return 1 / (1 + np.exp(-z))


# --- pipeline ---------------------------------------------------------------

def load_features(path: Path) -> dict:
    """The re-firing clips of a `features.npz` (from `features`)."""
    raw = np.load(path)
    fired = raw["fired"]
    return {
        "W": raw["X"][fired], "y": raw["y"][fired], "date": raw["date"][fired],
        "clip_id": raw["clip_id"][fired],
    }


def train(features: Path, out_dir: Path, *, stamp: str | None = None) -> dict:
    """Fit, evaluate and export. Writes `verifier-hey_jarvis-<stamp>.npz`,
    `results.json` and `heldout.json`; returns the results dict."""
    stamp = stamp or _date.today().isoformat()
    d = load_features(Path(features))
    W, y, dates = d["W"], d["y"], d["date"]
    folds = day_folds(dates, y)

    oof, per_fold = cv_oof(W, y, folds)
    cv = {**summarise(oof, y),
          "fold_rej@2%_min": min(f["rej@2%"] for f in per_fold),
          "fold_rej@2%_max": max(f["rej@2%"] for f in per_fold),
          "fold_auc_min": min(f["auc"] for f in per_fold)}

    oof_prob = sigmoid(oof)
    t = float(threshold_at_loss(oof_prob[y == 1], DEPLOY_LOSS))
    operating = {
        "target_loss": DEPLOY_LOSS, "threshold": t,
        "true_loss": float(np.mean(oof_prob[y == 1] < t)),
        "false_rejected": float(np.mean(oof_prob[y == 0] < t)),
    }

    model = fit(W, y)
    arrays = export_arrays(model)
    flat = W.reshape(len(y), -1).astype(np.float64)
    mine = ((flat - arrays["mean"]) / arrays["scale"]) @ arrays["coef"] + arrays["intercept"]
    assert np.allclose(mine, decision(model, W), atol=1e-6), "numpy scorer disagrees with sklearn"

    held = dates >= CUTOVER
    res = {
        "recipe": {"variant": "B_mean96", "C": C, "class_weight": "balanced", "aug": False},
        "domain": {"n": int(len(y)), "true": int(y.sum()), "false": int((y == 0).sum()),
                   "days": int(len(set(dates)))},
        "cv": cv,
        "temporal": temporal(W, y, dates),
        "oof_prob_thresholds": {f"{L:.0%}": float(threshold_at_loss(oof_prob[y == 1], L)) for L in LOSSES},
        "operating_point": operating,
    }
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    weights = out_dir / f"verifier-hey_jarvis-{stamp}.npz"
    np.savez(weights, **arrays, recipe=np.array(json.dumps(res["recipe"])),
             scorer=np.array("p = 1/(1+exp(-(coef @ ((x.reshape(-1) - mean)/scale) + intercept)))"))
    (out_dir / "heldout.json").write_text(json.dumps({
        "cutover": CUTOVER,
        "temporal_test_clip_ids": [str(c) for c in d["clip_id"][held]],
        "cv_fold_of": {str(c): int(k) for c, k in zip(d["clip_id"], folds)},
    }, indent=1))
    (out_dir / "results.json").write_text(json.dumps(res, indent=1))
    res["weights"] = str(weights)
    return res
