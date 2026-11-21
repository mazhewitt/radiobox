"""run_loop → near-miss logging (.scratch/family-voice-recognition-gap/01,
Plan A item 3): a contiguous run of detector scores at or above the floor that
never reaches the fire threshold emits ONE `wake.near_miss` span carrying the
peak and the threshold in force — rate-limited, and with no clip, verifier
call, turn or dispatch."""
from tests.test_wakeword_verifier_hook import _Preprocessor, _run, _spans

FRAME_S = 0.08


class _ScriptedModel:
    """Returns `script[i]` on frame i, 0.0 afterwards."""

    def __init__(self, script):
        self._frame = -1
        self._script = dict(script)
        self.preprocessor = _Preprocessor()
        self.resets = 0

    def predict(self, frame):
        self._frame += 1
        return {"hey_jarvis": self._script.get(self._frame, 0.0)}

    def reset(self):
        self.resets += 1


def _seq(start, values):
    return {start + i: v for i, v in enumerate(values)}


def _near(capsys):
    return [s for s in _spans(capsys) if s["stage"] == "wake.near_miss"]


def _go(monkeypatch, tmp_path, script, ms=3000, **cfg):
    import tests.test_wakeword_verifier_hook as hook

    real = hook._silence_wav
    monkeypatch.setattr(hook, "_silence_wav", lambda p, ms_=ms: real(p, ms_))
    return _run(monkeypatch, tmp_path, verifier=None, model=_ScriptedModel(script), **cfg)


def _assert_no_side_effects(r):
    assert r["turns"] == []
    assert r["dispatched"] == []
    assert r["spool"].saved == []
    assert r["model"].preprocessor.calls == 0


# spec: wake-word-loop/sub-threshold-input-is-ignored
def test_single_sub_threshold_peak_emits_one_near_miss(monkeypatch, tmp_path, capsys):
    r = _go(monkeypatch, tmp_path, {5: 0.3123456})
    spans = _spans(capsys)
    near = [s for s in spans if s["stage"] == "wake.near_miss"]
    assert len(near) == 1
    assert near[0]["attrs"]["wake_confidence"] == 0.3123
    assert near[0]["attrs"]["fire_threshold"] == 0.72
    assert not [s for s in spans if s["stage"].startswith("wake.capture")]
    _assert_no_side_effects(r)


def test_one_episode_logs_once_with_its_peak(monkeypatch, tmp_path, capsys):
    r = _go(monkeypatch, tmp_path, _seq(3, [0.3, 0.4, 0.5, 0.4] * 5))
    near = _near(capsys)
    assert len(near) == 1
    assert near[0]["attrs"]["wake_confidence"] == 0.5
    _assert_no_side_effects(r)


def test_below_floor_logs_nothing(monkeypatch, tmp_path, capsys):
    _go(monkeypatch, tmp_path, {5: 0.1, 6: 0.19})
    assert _near(capsys) == []


def test_episode_reaching_threshold_is_a_fire_not_a_near_miss(monkeypatch, tmp_path, capsys):
    r = _go(monkeypatch, tmp_path, _seq(3, [0.3, 0.5, 0.72, 0.4]))
    assert _near(capsys) == []
    assert len(r["turns"]) == 1


def test_floor_zero_disables(monkeypatch, tmp_path, capsys):
    # Separate sub-threshold runs (with 0.0 frames between them) that would
    # each log at any positive floor: floor 0 must log none of them.
    script = {5: 0.5, 40: 0.4, 80: 0.3}
    _go(monkeypatch, tmp_path, script, ms=8000, wake_near_miss_floor=0.0,
        wake_near_miss_interval_s=0.0)
    assert _near(capsys) == []
    # Control: the same script at a tiny positive floor logs all three, so
    # the empty result above is the floor's doing, not the script's.
    _go(monkeypatch, tmp_path, script, ms=8000, wake_near_miss_floor=0.01,
        wake_near_miss_interval_s=0.0)
    assert [s["attrs"]["wake_confidence"] for s in _near(capsys)] == [0.5, 0.4, 0.3]


def test_patience_still_resets_on_a_below_gate_frame(monkeypatch, tmp_path, capsys):
    # 0.9, 0.5 (below gate: logs nothing as the run reached 0.9, resets
    # streak), 0.9 → with patience 2 no fire ever happens.
    r = _go(monkeypatch, tmp_path, _seq(3, [0.9, 0.5, 0.9]), wake_patience=2)
    assert r["turns"] == []
    # A pure sub-threshold run under patience still logs.
    r = _go(monkeypatch, tmp_path, {20: 0.4}, wake_patience=2)
    assert len(_near(capsys)) == 1


def test_rate_limit_suppresses_then_allows_after_interval(monkeypatch, tmp_path, capsys):
    # interval 1 s = 12.5 frames. Episodes at frames 2, 6 (suppressed), 30.
    _go(monkeypatch, tmp_path, {2: 0.3, 6: 0.4, 30: 0.35},
        wake_near_miss_interval_s=1.0)
    peaks = [s["attrs"]["wake_confidence"] for s in _near(capsys)]
    assert peaks == [0.3, 0.35]


def test_default_interval_is_thirty_seconds(monkeypatch, tmp_path, capsys):
    _go(monkeypatch, tmp_path, {2: 0.3, 30: 0.4})
    assert len(_near(capsys)) == 1


def test_near_miss_after_a_turn_carries_no_turn_id(monkeypatch, tmp_path, capsys):
    # A fire at frame 3 sets a turn_id; a later near-miss must not inherit it,
    # or turn-audit would join it to that turn.
    r = _go(monkeypatch, tmp_path, {3: 0.99, 60: 0.4}, ms=8000)
    assert len(r["turns"]) == 1
    near = _near(capsys)
    assert len(near) == 1
    assert near[0]["turn_id"] == ""
