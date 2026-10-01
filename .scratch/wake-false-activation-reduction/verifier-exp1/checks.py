"""Experiment 1 sanity checks quoted in report.md -> checks.json.

    satellite/.venv/bin/python .scratch/wake-false-activation-reduction/verifier-exp1/checks.py \
        ~/radiobox-wake-corpus/verifier/2026-10-01 ~/radiobox-wake-corpus/training-set/wake-training-set
"""
from __future__ import annotations

import importlib.util
import json
import re
import sys
from pathlib import Path

import numpy as np
from sklearn.metrics import roc_auc_score

_spec = importlib.util.spec_from_file_location("te", Path(__file__).with_name("train_eval.py"))
te = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(te)


def main(out_dir: Path, corpus: Path):
    raw = np.load(out_dir / "features.npz")
    oof = np.load(out_dir / "oof.npz")
    f = raw["fired"]
    y = raw["y"][f]
    W = raw["X"][f]
    d = {"W": W, "y": y, "date": raw["date"][f], "aug_X": raw["aug_X"][:0], "aug_idx": np.zeros(0, int)}
    d["fold"] = te.day_folds(d["date"], y)
    out = {}

    # Replay fidelity: ONNX anchor score vs live (tflite) wake_confidence.
    a, c = raw["anchor_score"][f], raw["confidence"][f]
    diff = np.abs(a - c)
    out["parity"] = {"corr": float(np.corrcoef(a, c)[0, 1]), "median_absdiff": float(np.median(diff)),
                     "p95_absdiff": float(np.percentile(diff, 95)), "max_absdiff": float(diff.max()),
                     "share_equal_4dp": float(np.mean(diff < 5e-5))}
    out["fire_offset_ms"] = {lab: {str(k): int(v) for k, v in zip(*np.unique(raw["offset_ms"][f][y == yy], return_counts=True))}
                             for lab, yy in (("true", 1), ("false", 0))}

    # Where the signal lives: single-embedding-position LR (C=0.1), day-grouped CV.
    out["per_position"] = {}
    for t in (0, 3, 7, 11, 15):
        s, _ = te.cv_oof(d, lambda w, t=t: w[:, t, :], 0.1)
        out["per_position"][t] = {"auc": float(roc_auc_score(y, s)), "rej@2%": te.false_rejected(s, y, 0.02)}

    # Error families on the winner's OOF scores.
    feat = {}
    for ls in ("labels-2026-08-30", "labels-2026-10-01"):
        for line in open(corpus / ls / "features.jsonl"):
            j = json.loads(line)
            feat[j["clip_id"]] = j
    s, yy = oof["oof"], oof["y"]
    t = te.threshold_at_loss(s[yy == 1], 0.02)
    tr = [feat[str(cid)].get("transcript") or "" for cid in oof["clip_id"]]
    jar = np.array(["jarvis" in x.lower() for x in tr])
    stop = np.array([bool(re.search(r"\b(stop|pause|quiet|volume|turn (it )?down)\b", x, re.I)) for x in tr])
    fam = {}
    for name, m in (("jarvis_in_transcript", jar), ("no_jarvis_in_transcript", ~jar),
                    ("stop_pause_volume", stop), ("other_commands", ~stop)):
        m = m & (yy == 1)
        fam[name] = {"n_true": int(m.sum()), "rejected": int((s[m] < t).sum()), "rate": float((s[m] < t).mean())}
    out["true_families_at_pooled_2pct"] = fam
    keep = ~((yy == 1) & ~jar)
    out["rej@2%_excluding_no_jarvis_trues"] = te.false_rejected(s[keep], yy[keep], 0.02)
    (out_dir / "checks.json").write_text(json.dumps(out, indent=1))
    print(json.dumps(out, indent=1))


if __name__ == "__main__":
    main(Path(sys.argv[1]).expanduser(), Path(sys.argv[2]).expanduser())
