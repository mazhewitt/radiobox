"""Unit 2 of .scratch/wake-corpus-workflows/03: `radiobox-wake-verifier compare`."""
from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import numpy as np
import pytest

import wake_verifier_cli
import wake_verifier_compare as wvc
import wake_verifier_train as wvt
from span_parse import Span
from voice_session_replay import SpeakerRow

SATELLITE_SCORER = Path(__file__).resolve().parents[3] / "satellite" / "src" / "wake_verifier.py"


def _satellite_scorer():
    spec = importlib.util.spec_from_file_location("satellite_wake_verifier_cmp", SATELLITE_SCORER)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod


# --- held-out scores: candidate rejects more false wakes than deployed -------

Y = np.array([1] * 10 + [0] * 10, dtype=np.int8)
DEP = np.array([0.9] * 9 + [0.5] + [0.7] * 5 + [0.3] * 5)       # rejects 5/10 false @0.62
CAND = np.array([0.95] * 9 + [0.66] + [0.6] * 8 + [0.7] * 2)    # rejects 8/10 false @0.62


def _rows(**speakers):
    return {k: SpeakerRow(utterances=u, fired=u, accepted=a) for k, (a, u) in speakers.items()}


RECORDED_T = 0.65  # the candidate's OOF threshold, as results.json records it


def _core(dep_speakers, cand_speakers, cand=CAND, dep=DEP, live=None, t=RECORDED_T):
    return wvc.build_report(
        y=Y, candidate_scores=cand, deployed_scores=dep, candidate_threshold=t,
        candidate_speakers=cand_speakers, deployed_speakers=dep_speakers, live=live)


def test_better_overall_but_worse_for_minority_speaker_is_flagged():
    # Majority speaker gains a lot; minority loses 10 points. Pooled by
    # utterance the candidate still accepts more (183/200 vs 180/200).
    dep = _rows(maz=(171, 190), child=(9, 10), empty=(0, 0))
    cand = _rows(maz=(175, 190), child=(8, 10), empty=(0, 0))
    rep, md, verdict = _core(dep, cand)
    assert verdict == "FLAGGED"
    assert "FLAG: worse for child" in md
    assert rep["per_speaker"]["flagged"] == ["child"]
    assert rep["verdict"] == "FLAGGED"
    assert "FLAG: worse for maz" not in md


def test_better_overall_no_speaker_worse_is_better():
    dep = _rows(maz=(171, 190), child=(9, 10))
    cand = _rows(maz=(175, 190), child=(9, 10))
    _, md, verdict = _core(dep, cand)
    assert verdict == "candidate better"
    assert "FLAG" not in md
    assert md.rstrip().endswith("Verdict: candidate better")


def test_no_better_overall():
    dep = _rows(maz=(9, 10), child=(9, 10))
    _, _, verdict = _core(dep, dep, cand=DEP, dep=CAND)
    assert verdict == "no better"


def test_exactly_one_point_is_not_flagged_more_is():
    dep = _rows(a=(100, 100), b=(10, 10))
    one = _rows(a=(99, 100), b=(10, 10))      # exactly 1.0 point
    more = _rows(a=(98, 100), b=(10, 10))     # 2 points
    assert _core(dep, one)[2] == "candidate better"
    assert _core(dep, more)[2] == "FLAGGED"


def test_no_speaker_data_says_gate_not_evaluated():
    rep, md, verdict = _core(None, None)
    assert verdict == "candidate better (per-speaker gate not evaluated)"
    assert rep["per_speaker"] is None
    assert "not evaluated" in md


def test_offline_table_values():
    rep, md, _ = _core(None, None)
    off = rep["offline"]
    assert off["candidate_threshold"] == RECORDED_T
    assert off["at_0.62"]["candidate"] == {"false_rejected": 0.8, "true_lost": 0.0}
    assert off["at_0.62"]["deployed"] == {"false_rejected": 0.5, "true_lost": 0.1}
    # @0.65: candidate rejects the eight 0.6 false wakes, keeps every true one;
    # deployed rejects 5 false (0.3) and loses the 0.5 true wake.
    assert off["at_candidate"]["candidate"] == {"false_rejected": 0.8, "true_lost": 0.0}
    assert off["at_candidate"]["deployed"] == {"false_rejected": 0.5, "true_lost": 0.1}
    assert "0.62" in md and "0.6500" in md


def test_candidate_threshold_is_the_recorded_one_not_refit_on_heldout():
    # Training recorded 0.7; on these held-out scores that loses the 0.66 true
    # wake (10%). A threshold re-fitted on the held-out true scores would be
    # <= 0.66 and could never show more than 1.2% loss.
    rep, md, _ = _core(None, None, t=0.7)
    assert rep["offline"]["candidate_threshold"] == 0.7
    assert rep["offline"]["candidate_threshold"] != float(wvt.threshold_at_loss(CAND[Y == 1], wvt.DEPLOY_LOSS))
    assert rep["offline"]["at_candidate"]["candidate"]["true_lost"] == 0.1
    assert "| 0.7000 (candidate 1.2% loss, OOF) | candidate | 80.0% | 10.0% |" in md


def _span(stage, score, ts_ns):
    return Span(schema="radiobox.span/v1", turn_id="t", component="radiobox-wakeword",
                stage=stage, t_start_unix_ns=ts_ns, dur_ms=0, ok=True,
                attrs={} if score is None else {"verifier_score": score})


def test_live_separation_summary_and_since_filter():
    day = 86_400 * 10**9
    since = 20_000 * day
    spans = [
        _span("wake.capture", 0.9, since + 1), _span("wake.capture", 0.7, since + 2),
        _span("wake.capture", 0.1, since - 1),  # before since: dropped
        _span("wake.capture", None, since + 3),  # no score: dropped
        _span("wake.verifier_rejected", 0.2, since + 4),
        _span("wake.other", 0.5, since + 5),
    ]
    live = wvc.live_separation(spans, since_ns=since)
    assert live["wake.capture"]["n"] == 2
    assert live["wake.capture"]["median"] == 0.8
    assert live["wake.capture"]["min"] == 0.7
    assert live["wake.verifier_rejected"]["n"] == 1
    empty = wvc.live_separation([], since_ns=since)
    assert empty["wake.capture"]["n"] == 0 and empty["wake.capture"]["median"] is None
    _, md, _ = _core(None, None, live=live)
    assert "wake.verifier_rejected" in md


def test_live_spans_from_loki_uses_injected_session():
    line = json.dumps({"schema": "radiobox.span/v1", "turn_id": "x", "stage": "wake.capture",
                       "t_start_unix_ns": 5, "attrs": {"verifier_score": 0.8}})

    class Resp:
        def raise_for_status(self): pass
        def json(self): return {"data": {"result": [{"stream": {}, "values": [["5", line]]}]}}

    class Sess:
        def get(self, url, params, timeout):
            assert url.startswith("http://fake")
            return Resp()

    spans = wvc.live_spans_from_loki(since_ns=0, end_ns=10, base_url="http://fake", session=Sess())
    assert [s.stage for s in spans] == ["wake.capture"]


# --- weights / split / CLI -----------------------------------------------------

def _weights(path, direction):
    n = 16 * 96
    np.savez(path, mean=np.zeros(n), scale=np.ones(n) * 16, coef=np.full(n, direction),
             intercept=np.float64(0.0), input_shape=np.array([16, 96]))
    return path


TRAIN_IDS = [f"c{i}" for i in range(10)]
HELD_IDS = [f"c{i}" for i in range(10, 30)]


def _corpus(tmp_path, *, secret=False, threshold=0.6):
    """30 re-firing clips (+1 non-firing): c0-9 train (2026-09-10), c10-19
    held out 2026-09-25, c20-29 held out 2026-10-05. With `secret`, held-out
    clips carry a class signal in embedding dim 0 that the train clips lack
    (and the train clips carry no signal at all)."""
    rng = np.random.default_rng(0)
    m = 31
    y = (np.arange(m) % 3 != 0).astype(np.int8)
    X = rng.normal(0, 1, (m, 16, 96))
    if secret:
        X[:10, :, 0] = 0.0
        X[10:, :, 0] = np.where(y[10:], 5.0, -5.0)[:, None]
    else:
        X += np.where(y, 0.3, -0.3)[:, None, None]
    ids = np.array([f"c{i}" for i in range(m)])
    dates = np.array(["2026-09-10"] * 10 + ["2026-09-25"] * 10 + ["2026-10-05"] * 11)
    fired = np.ones(m, bool)
    fired[30] = False
    np.savez(tmp_path / "features.npz", X=X, fired=fired, y=y,
             label=np.where(y, "true_wake", "false_wake"), clip_id=ids, date=dates,
             ts=np.array(["2026-10-01T00:00"] * m))
    (tmp_path / "heldout.json").write_text(json.dumps(
        {"temporal_test_clip_ids": HELD_IDS, "cv_fold_of": {}}))
    (tmp_path / "results.json").write_text(json.dumps(
        {"operating_point": {"target_loss": 0.012, "threshold": threshold}}))
    return X, y


def test_heldout_scores_match_satellite_scorer(tmp_path):
    X, _ = _corpus(tmp_path)
    rng = np.random.default_rng(1)
    n = 16 * 96
    w = tmp_path / "c.npz"
    # Non-trivial mean/scale/intercept and small coefs: scores stay off the
    # sigmoid's flat ends, so dropping /scale, mean or intercept shows.
    np.savez(w, mean=rng.normal(0.2, 0.5, n), scale=rng.uniform(8, 40, n),
             coef=rng.normal(0, 0.4, n), intercept=np.float64(0.7), input_shape=np.array([16, 96]))
    split = wvc.load_split(tmp_path / "features.npz", tmp_path / "heldout.json")
    assert list(split["eval"]["clip_id"]) == HELD_IDS
    assert list(split["train"]["clip_id"]) == TRAIN_IDS  # non-firing c30 excluded
    got = wvc.score_weights(w, split["eval"]["W"])
    v = _satellite_scorer().load(str(w))
    ref = np.array([v.score(x) for x in X[10:30]])
    assert np.max(np.abs(got - ref)) < 1e-9
    assert ref.std() > 0.05 and 0.05 < ref.min() and ref.max() < 0.95


def test_heldout_id_missing_from_features_fails_loudly(tmp_path):
    _corpus(tmp_path)
    (tmp_path / "heldout.json").write_text(json.dumps(
        {"temporal_test_clip_ids": HELD_IDS + ["c30"], "cv_fold_of": {}}))  # c30 never re-fired
    with pytest.raises(SystemExit, match="1 of 21 held-out clip ids"):
        wvc.load_split(tmp_path / "features.npz", tmp_path / "heldout.json")


def test_eval_after_drops_clips_and_refuses_empty(tmp_path):
    _corpus(tmp_path)
    split = wvc.load_split(tmp_path / "features.npz", tmp_path / "heldout.json", eval_after="2026-10-01")
    assert list(split["eval"]["clip_id"]) == HELD_IDS[10:]
    assert sorted(split["train"]["clip_id"]) == sorted(TRAIN_IDS + HELD_IDS[:10])
    with pytest.raises(SystemExit, match="empty held-out eval set"):
        wvc.load_split(tmp_path / "features.npz", tmp_path / "heldout.json", eval_after="2026-12-01")


def _secret_candidate(path):
    """Weights reading only embedding dim 0: perfect on the `secret` held-out
    clips -- what a candidate fit on those very clips looks like in-sample."""
    n = 16 * 96
    coef = np.zeros(n)
    coef[0::96] = 1.0
    np.savez(path, mean=np.zeros(n), scale=np.ones(n), coef=coef,
             intercept=np.float64(0.0), input_shape=np.array([16, 96]))
    return path


def test_candidate_trained_on_heldout_is_not_scored_in_sample(tmp_path):
    pytest.importorskip("sklearn")
    _corpus(tmp_path, secret=True)
    cand = _secret_candidate(tmp_path / "cand.npz")
    dep = _weights(tmp_path / "dep.npz", 0.5)
    split = wvc.load_split(tmp_path / "features.npz", tmp_path / "heldout.json")
    in_sample = wvc.score_weights(cand, split["eval"]["W"])
    yy = split["eval"]["y"]
    assert np.mean(in_sample[yy == 0] < 0.62) == 1.0 and np.mean(in_sample[yy == 1] < 0.62) == 0.0

    rep = wvc.compare(cand, dep, tmp_path / "features.npz", tmp_path / "heldout.json", tmp_path / "rep")
    expected = wvt.sigmoid(wvt.decision(wvt.fit(split["train"]["W"], split["train"]["y"]), split["eval"]["W"]))
    got = rep["offline"]["at_0.62"]["candidate"]
    assert got == {"false_rejected": float(np.mean(expected[yy == 0] < 0.62)),
                   "true_lost": float(np.mean(expected[yy == 1] < 0.62))}
    assert got != {"false_rejected": 1.0, "true_lost": 0.0}
    assert "out-of-sample" in rep["offline"]["basis"]


def test_cli_compare_writes_md_and_json(tmp_path):
    pytest.importorskip("sklearn")
    _corpus(tmp_path, threshold=0.55)
    _weights(tmp_path / "cand.npz", 1.0)
    _weights(tmp_path / "dep.npz", 0.5)
    out = tmp_path / "rep"
    rc = wake_verifier_cli.main([
        "compare", str(tmp_path / "cand.npz"), str(tmp_path / "dep.npz"),
        str(tmp_path / "features.npz"), str(tmp_path / "heldout.json"), str(out)])
    assert rc == 0
    assert len(list(out.glob("*.md"))) == 1 and len(list(out.glob("*.json"))) == 1
    rep = json.loads((out / "compare.json").read_text())
    assert rep["offline"]["candidate_threshold"] == 0.55  # from results.json beside heldout.json
    assert rep["verdict"].endswith("(per-speaker gate not evaluated)")
    assert rep["live"] is None

    rc = wake_verifier_cli.main([
        "compare", str(tmp_path / "cand.npz"), str(tmp_path / "dep.npz"),
        str(tmp_path / "features.npz"), str(tmp_path / "heldout.json"), str(out),
        "--candidate-threshold", "0.8"])
    assert json.loads((out / "compare.json").read_text())["offline"]["candidate_threshold"] == 0.8


def test_voice_session_rows_reach_the_gate_by_role(tmp_path, monkeypatch):
    pytest.importorskip("sklearn")
    _corpus(tmp_path)
    cand = _weights(tmp_path / "cand.npz", 1.0)
    dep = _weights(tmp_path / "dep.npz", 0.5)
    # Candidate is worse for "child" only; "maz" improves. Swapping candidate
    # and deployed anywhere in the wiring would flag maz instead.
    rows = {cand: _rows(maz=(19, 20), child=(6, 10)), dep: _rows(maz=(15, 20), child=(9, 10))}
    seen = {}

    def fake_replayer(session_dir, threshold):
        seen["args"] = (session_dir, threshold)
        return lambda weights: rows[weights]

    monkeypatch.setattr(wvc, "_session_replayer", fake_replayer)
    vs = tmp_path / "session"
    rep = wvc.compare(cand, dep, tmp_path / "features.npz", tmp_path / "heldout.json",
                      tmp_path / "rep", voice_session=vs)
    assert seen["args"] == (vs, 0.62)
    on_disk = json.loads((tmp_path / "rep" / "compare.json").read_text())
    assert on_disk["verdict"] == rep["verdict"] == "FLAGGED"
    assert on_disk["per_speaker"]["flagged"] == ["child"]
    assert on_disk["per_speaker"]["rows"]["child"]["candidate"] == 0.6
    assert "FLAG: worse for child" in (tmp_path / "rep" / "compare.md").read_text()
