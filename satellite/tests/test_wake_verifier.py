"""Second-stage wake verifier: loading the committed weights and scoring.

The weights are the experiment-1 export (`.scratch/wake-false-activation-
reduction/04`): a StandardScaler + logistic regression flattened to plain
arrays, scored with numpy only (the Pi image has no scikit-learn).
"""
from pathlib import Path

import numpy as np
import pytest

import wake_verifier

REPO_ROOT = Path(__file__).resolve().parents[2]
WEIGHTS = REPO_ROOT / "deploy" / "satellite" / "models" / "verifier-hey_jarvis-2026-10-01.npz"


def _stored_formula(npz, window):
    """The `scorer` string stored inside the .npz, written out literally:
    p = 1/(1+exp(-(coef @ ((x.reshape(-1) - mean)/scale) + intercept)))"""
    x = np.asarray(window, dtype=np.float64)
    z = npz["coef"] @ ((x.reshape(-1) - npz["mean"]) / npz["scale"]) + npz["intercept"]
    return float(1.0 / (1.0 + np.exp(-z)))


def test_committed_weights_load_without_pickle_and_are_plain_arrays():
    with np.load(WEIGHTS, allow_pickle=False) as npz:
        for key in npz.files:
            assert npz[key].dtype.kind in "fiU", (key, npz[key].dtype)
        assert "coef @ ((x.reshape(-1) - mean)/scale) + intercept" in str(npz["scorer"])


def test_score_reproduces_the_stored_scorer_formula_on_the_real_weights():
    verifier = wake_verifier.load(str(WEIGHTS))
    assert verifier is not None
    rng = np.random.default_rng(0)
    with np.load(WEIGHTS) as npz:
        for window in (
            rng.normal(size=(16, 96)),
            rng.normal(loc=2.0, size=(16, 96)),
            np.zeros((16, 96)),
        ):
            want = _stored_formula(npz, window)
            assert verifier.score(window) == pytest.approx(want, abs=1e-12)
            # oww hands back (1, 16, 96); the leading batch axis is accepted.
            assert verifier.score(window[None]) == pytest.approx(want, abs=1e-12)


def test_score_is_a_probability():
    verifier = wake_verifier.load(str(WEIGHTS))
    p = verifier.score(np.full((16, 96), 50.0))
    assert 0.0 <= p <= 1.0


@pytest.mark.parametrize("path", ["", "   "])
def test_empty_path_means_verifier_off(path):
    assert wake_verifier.load(path) is None


def test_missing_file_means_verifier_off(tmp_path):
    assert wake_verifier.load(str(tmp_path / "nope.npz")) is None


def test_unreadable_file_means_verifier_off_not_a_crash(tmp_path):
    bad = tmp_path / "bad.npz"
    bad.write_bytes(b"not a zip")
    assert wake_verifier.load(str(bad)) is None


def test_wrong_shape_weights_mean_verifier_off(tmp_path):
    bad = tmp_path / "short.npz"
    np.savez(bad, mean=np.zeros(10), scale=np.ones(10), coef=np.zeros(10),
             intercept=np.float64(0), input_shape=np.array([16, 96]))
    assert wake_verifier.load(str(bad)) is None


def test_window_of_a_model_without_preprocessor_is_none():
    class FakeModel:
        def predict(self, frame):
            return {"hey_jarvis": 0.99}

    assert wake_verifier.window_of(FakeModel()) is None


def test_window_of_reads_the_16_frame_embedding_window():
    window = np.arange(16 * 96, dtype=np.float32).reshape(1, 16, 96)
    calls = []

    class Pre:
        def get_features(self, n):
            calls.append(n)
            return window

    class Model:
        preprocessor = Pre()

    got = wake_verifier.window_of(Model())
    assert calls == [16]
    assert got.shape == (16, 96)
    assert np.array_equal(got, window[0])


# --- env → Config ---------------------------------------------------------

import config  # noqa: E402

_VERIFIER_ENV = (
    "RADIOBOX_WAKE_VERIFIER_PATH",
    "RADIOBOX_WAKE_VERIFIER_THRESHOLD",
    "RADIOBOX_WAKE_VERIFIER_MODE",
)


def _base_env(monkeypatch):
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://127.0.0.1:9999")
    monkeypatch.setenv("RADIOBOX_WAKE_INPUT", "alsa")
    for name in _VERIFIER_ENV:
        monkeypatch.delenv(name, raising=False)


def test_load_config_verifier_defaults_off_enforce_062(monkeypatch):
    _base_env(monkeypatch)
    cfg = config.load_config()
    assert cfg.wake_verifier_path == ""
    assert cfg.wake_verifier_threshold == 0.62
    assert cfg.wake_verifier_mode == "enforce"


def test_load_config_reads_the_verifier_env(monkeypatch):
    _base_env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_WAKE_VERIFIER_PATH", "/var/lib/radiobox/models/v.npz")
    monkeypatch.setenv("RADIOBOX_WAKE_VERIFIER_THRESHOLD", "0.7")
    monkeypatch.setenv("RADIOBOX_WAKE_VERIFIER_MODE", "Shadow")
    cfg = config.load_config()
    assert cfg.wake_verifier_path == "/var/lib/radiobox/models/v.npz"
    assert cfg.wake_verifier_threshold == 0.7
    assert cfg.wake_verifier_mode == "shadow"


def test_unknown_verifier_mode_falls_back_to_shadow_with_a_warning(monkeypatch, caplog):
    # A typo must neither crash the wake service nor silently start rejecting.
    _base_env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_WAKE_VERIFIER_MODE", "enfroce")
    cfg = config.load_config()
    assert cfg.wake_verifier_mode == "shadow"
    assert any("RADIOBOX_WAKE_VERIFIER_MODE" in r.message for r in caplog.records)
