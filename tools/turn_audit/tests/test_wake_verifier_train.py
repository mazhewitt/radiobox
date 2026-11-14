"""radiobox-wake-verifier train: synthetic round trip + satellite contract.

The synthetic set is noisy, non-zero-mean, with distinct per-feature scales,
so a wrongly exported scaler/intercept changes scores (a separable,
standardised set would hide it). Scores are compared against sklearn's own
decision_function, not a re-implementation.
"""
import importlib.util
import json
import sys
from pathlib import Path

import numpy as np
import pytest

pytest.importorskip("sklearn")

import wake_verifier_cli  # noqa: E402
import wake_verifier_train as wvt  # noqa: E402

SATELLITE_SCORER = Path(__file__).resolve().parents[3] / "satellite" / "src" / "wake_verifier.py"


def _satellite_scorer():
    # Both trees have a top-level wake_verifier.py: load the satellite's by
    # path so the contract is checked against the real Pi load()/score().
    spec = importlib.util.spec_from_file_location("satellite_wake_verifier", SATELLITE_SCORER)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod  # @dataclass resolves its module
    spec.loader.exec_module(mod)
    return mod


def _features(tmp_path, n=240, seed=1):
    rng = np.random.default_rng(seed)
    y = (rng.random(n) < 0.6).astype(np.int8)
    offset = rng.normal(3.0, 2.0, 96)
    scales = rng.uniform(0.2, 5.0, 96)
    signal = np.where(rng.random(96) < 0.3, 0.6, 0.0)
    X = (offset + scales * (rng.normal(size=(n, 16, 96)) + signal * (2 * y[:, None, None] - 1))).astype(np.float32)
    days = np.array([f"2026-09-{d:02d}" for d in rng.integers(1, 30, n)])
    fired = rng.random(n) < 0.95
    path = tmp_path / "features.npz"
    np.savez(path, X=X, fired=fired, y=y, date=days, clip_id=np.array([f"c{i}.wav" for i in range(n)]))
    return path, X[fired], y[fired]


def test_train_export_reload_scores_identically_in_satellite_scorer(tmp_path):
    path, W, y = _features(tmp_path)
    res = wvt.train(path, tmp_path / "out", stamp="2026-11-14")
    weights = tmp_path / "out" / "verifier-hey_jarvis-2026-11-14.npz"
    assert res["weights"] == str(weights)

    v = _satellite_scorer().load(str(weights))
    assert v is not None, "satellite scorer refused the exported weights"
    ref = wvt.sigmoid(wvt.decision(wvt.fit(W, y), W))
    got = np.array([v.score(w) for w in W])
    assert np.max(np.abs(got - ref)) < 1e-6  # sklearn scores float32 input
    assert ref.std() > 0.05  # non-degenerate scores, so the check can see drift


def test_results_and_heldout_written(tmp_path):
    path, _, y = _features(tmp_path)
    wvt.train(path, tmp_path / "out", stamp="x")
    res = json.loads((tmp_path / "out" / "results.json").read_text())
    assert res["recipe"]["C"] == 0.1 and res["recipe"]["variant"] == "B_mean96"
    assert {"auc", "rej@1%", "rej@2%", "rej@5%"} <= res["cv"].keys()
    assert {"auc", "rej@2%"} <= res["temporal"].keys()
    op = res["operating_point"]
    assert op["target_loss"] == 0.012 and op["true_loss"] <= 0.012
    assert 0 <= op["false_rejected"] <= 1
    held = json.loads((tmp_path / "out" / "heldout.json").read_text())
    assert held["temporal_test_clip_ids"] and len(held["cv_fold_of"]) == len(y)


def test_threshold_at_loss_rejects_at_most_the_loss():
    s = np.arange(100) / 100
    t = wvt.threshold_at_loss(s, 0.012)
    assert np.mean(s < t) <= 0.012


def test_cli_train(tmp_path, capsys):
    path, _, _ = _features(tmp_path)
    assert wake_verifier_cli.main(["train", str(path), str(tmp_path / "o"), "--date", "2026-01-02"]) == 0
    assert (tmp_path / "o" / "verifier-hey_jarvis-2026-01-02.npz").exists()
    assert "operating_point" in capsys.readouterr().out
