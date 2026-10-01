"""Experiment 1, step 4-6: LR variants on the cached fire-instant windows,
day-grouped CV + temporal split, winner export as a numpy-scorable .npz.

    satellite/.venv/bin/python .scratch/wake-false-activation-reduction/verifier-exp1/train_eval.py \
        ~/radiobox-wake-corpus/verifier/2026-10-01

Reads features.npz there; writes results.json, oof.npz and
verifier-hey_jarvis-2026-10-01.npz next to it.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

import numpy as np
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import roc_auc_score
from sklearn.preprocessing import StandardScaler

CS = (1e-3, 1e-2, 1e-1, 1.0)
LOSSES = (0.01, 0.02, 0.05)
N_FOLDS = 5
CUTOVER = "2026-09-20"
SEED = 0
NOISE_FALSE = 2  # ~1 pp of the 190 in-domain false wakes


# --- features ---------------------------------------------------------------

def feat_flat(W):  # A: the window exactly as oww's hook delivers it
    return W.reshape(len(W), -1)


def feat_mean(W):  # B
    return W.mean(axis=1)


def feat_meanstd(W):  # B'
    return np.concatenate([W.mean(axis=1), W.std(axis=1)], axis=1)


VARIANTS = {"A_flat1536": feat_flat, "B_mean96": feat_mean, "Bp_meanstd192": feat_meanstd}


# --- metrics ----------------------------------------------------------------

def threshold_at_loss(true_scores, loss):
    """Largest threshold rejecting (score < t) at most `loss` of true wakes."""
    s = np.sort(true_scores)
    return s[int(np.floor(loss * len(s)))]


def false_rejected(scores, y, loss):
    t = threshold_at_loss(scores[y == 1], loss)
    return float(np.mean(scores[y == 0] < t))


def summarise(scores, y):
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

def fit(X, y, C):
    sc = StandardScaler().fit(X)
    lr = LogisticRegression(C=C, class_weight="balanced", max_iter=5000, random_state=SEED)
    lr.fit(sc.transform(X), y)
    return sc, lr


def decision(model, X):
    sc, lr = model
    return lr.decision_function(sc.transform(X))


def train_rows(idx, d, aug, src_mask=None):
    """Training matrix for clip indices `idx` (+ aug windows of those clips)."""
    keep = idx if src_mask is None else idx[src_mask[idx]]
    W, y = d["W"][keep], d["y"][keep]
    if aug:
        m = np.isin(d["aug_idx"], keep)
        W = np.concatenate([W, d["aug_X"][m]])
        y = np.concatenate([y, np.ones(m.sum(), y.dtype)])
    return W, y


def cv_oof(d, feat, C, *, aug=False, src_mask=None, folds=None):
    folds = d["fold"] if folds is None else folds
    oof = np.zeros(len(d["y"]))
    per_fold = []
    for k in range(N_FOLDS):
        te = np.where(folds == k)[0]
        tr = np.where(folds != k)[0]
        W, y = train_rows(tr, d, aug, src_mask)
        m = fit(feat(W), y, C)
        oof[te] = decision(m, feat(d["W"][te]))
        per_fold.append(summarise(oof[te], d["y"][te]))
    return oof, per_fold


def temporal(d, feat, C, *, aug=False):
    tr = np.where(d["date"] < CUTOVER)[0]
    te = np.where(d["date"] >= CUTOVER)[0]
    W, y = train_rows(tr, d, aug)
    s = decision(fit(feat(W), y, C), feat(d["W"][te]))
    return summarise(s, d["y"][te])


def subset(d, idx):
    """Clip-indexed view of `d` restricted to `idx` (aug dropped; fresh folds)."""
    n = len(d["y"])
    sub = {k: (v[idx] if isinstance(v, np.ndarray) and len(v) == n else v) for k, v in d.items()}
    sub["aug_idx"] = -np.ones(0, int)
    sub["aug_X"] = d["aug_X"][:0]
    sub["fold"] = day_folds(sub["date"], sub["y"])
    return sub


def deployable_point(d, feat, C, tr, te, loss=0.02):
    """Operating point a deployment could actually set: threshold at `loss` on
    INNER day-grouped OOF scores of the training days only, then applied
    unchanged to the held-out clips. Returns (scores_te, threshold)."""
    sub = subset(d, tr)
    inner, _ = cv_oof(sub, feat, C)
    t = threshold_at_loss(inner[sub["y"] == 1], loss)
    return decision(fit(feat(d["W"][tr]), d["y"][tr], C), feat(d["W"][te])), t


def deployable_cv(d, feat, C, loss=0.02):
    y = d["y"]
    rejected = np.zeros(len(y), bool)
    per_fold = []
    for k in range(N_FOLDS):
        te = np.where(d["fold"] == k)[0]
        tr = np.where(d["fold"] != k)[0]
        s, t = deployable_point(d, feat, C, tr, te, loss)
        rejected[te] = s < t
        per_fold.append({"k": k, "true_lost": int(rejected[te][y[te] == 1].sum()), "n_true": int((y[te] == 1).sum()),
                         "false_rej": int(rejected[te][y[te] == 0].sum()), "n_false": int((y[te] == 0).sum())})
    tt = np.where(d["date"] >= CUTOVER)[0]
    trt = np.where(d["date"] < CUTOVER)[0]
    s, t = deployable_point(d, feat, C, trt, tt, loss)
    return {
        "target_loss": loss,
        "cv_true_loss": float(rejected[y == 1].mean()), "cv_true_lost": int(rejected[y == 1].sum()),
        "cv_false_rejected": float(rejected[y == 0].mean()), "cv_false_rej": int(rejected[y == 0].sum()),
        "per_fold": per_fold,
        "temporal_true_loss": float((s[d["y"][tt] == 1] < t).mean()),
        "temporal_false_rejected": float((s[d["y"][tt] == 0] < t).mean()),
        "temporal_counts": f"{int((s[d['y'][tt]==1] < t).sum())}/{int((d['y'][tt]==1).sum())} true lost, "
                           f"{int((s[d['y'][tt]==0] < t).sum())}/{int((d['y'][tt]==0).sum())} false rejected",
    }


def row(name, oof, per_fold, d, tmp):
    r = {"variant": name, **summarise(oof, d["y"])}
    r["fold_rej@2%_min"] = min(f["rej@2%"] for f in per_fold)
    r["fold_rej@2%_max"] = max(f["rej@2%"] for f in per_fold)
    r["fold_auc_min"] = min(f["auc"] for f in per_fold)
    r["temporal"] = tmp
    return r


def day_bootstrap(oof, y, dates, n=2000):
    rng = np.random.default_rng(SEED)
    days = np.array(sorted(set(dates)))
    by_day = {dd: np.where(dates == dd)[0] for dd in days}
    vals = []
    for _ in range(n):
        idx = np.concatenate([by_day[dd] for dd in rng.choice(days, len(days))])
        if y[idx].min() == y[idx].max():
            continue
        vals.append(false_rejected(oof[idx], y[idx], 0.02))
    return [float(np.percentile(vals, 2.5)), float(np.percentile(vals, 97.5))]


def main(out_dir: Path):
    raw = np.load(out_dir / "features.npz")
    fired = raw["fired"]
    d = {k: raw[k][fired] for k in ("X", "y", "date", "confidence", "label_source", "clip_id", "anchor_score")}
    d["W"] = d.pop("X")
    # aug windows index into the full 887; remap to fired-only positions
    pos = -np.ones(len(fired), int)
    pos[fired] = np.arange(fired.sum())
    d["aug_X"] = raw["aug_X"]
    d["aug_idx"] = pos[raw["aug_idx"]]
    d["fold"] = day_folds(d["date"], d["y"])
    y = d["y"]

    res = {"domain": {"n": int(len(y)), "true": int(y.sum()), "false": int((y == 0).sum()),
                      "days": int(len(set(d["date"])))}}
    res["folds"] = [{"k": k, "days": int(len(set(d["date"][d["fold"] == k]))),
                     "true": int(((d["fold"] == k) & (y == 1)).sum()),
                     "false": int(((d["fold"] == k) & (y == 0)).sum())} for k in range(N_FOLDS)]

    # Baseline: live wake_confidence alone (monotone, so no fitting needed for AUC
    # / rejection; a 1-feature LR is a monotone transform of it).
    allc = raw["confidence"]
    res["baseline"] = {
        "all_887": summarise(allc, raw["y"]),
        "refired": summarise(d["confidence"], y),
        "refired_temporal": summarise(d["confidence"][d["date"] >= CUTOVER], y[d["date"] >= CUTOVER]),
    }

    rows = []
    oofs = {}
    for name, feat in VARIANTS.items():
        for C in CS:
            oof, pf = cv_oof(d, feat, C)
            r = row(f"{name} C={C:g}", oof, pf, d, temporal(d, feat, C))
            r.update(variant_key=name, C=C, aug=False)
            rows.append(r)
            oofs[(name, C, False)] = oof
            print(f"{r['variant']:24s} auc {r['auc']:.3f}  rej@1/2/5% "
                  f"{r['rej@1%']:.2f}/{r['rej@2%']:.2f}/{r['rej@5%']:.2f}  "
                  f"fold2% {r['fold_rej@2%_min']:.2f}-{r['fold_rej@2%_max']:.2f}  "
                  f"temporal auc {r['temporal']['auc']:.3f} rej@2% {r['temporal']['rej@2%']:.2f}",
                  flush=True)
    res["cv"] = rows

    # Pick by pooled rej@2%. "Within noise" = within NOISE_FALSE false wakes of
    # the best; inside that band prefer the simpler, linearly shippable variant
    # (B mean-pool: 96 params, re-expressible as a tied flat LR), then A; B'
    # (std pooling) is non-linear in the window and needs its own scorer path.
    # Within a variant, pick C by (rej@2%, fold min, AUC).
    best = max(rows, key=lambda r: (r["rej@2%"], r["auc"]))
    band = best["rej@2%"] - NOISE_FALSE / best["n_false"]
    for vk in ("B_mean96", "A_flat1536", "Bp_meanstd192"):
        cand = [r for r in rows if r["variant_key"] == vk and r["rej@2%"] >= band]
        if cand:
            chosen = max(cand, key=lambda r: (r["rej@2%"], r["fold_rej@2%_min"], r["auc"]))
            break
    res["best_raw"] = best["variant"]
    res["selection_rule"] = (f"within {NOISE_FALSE} false wakes of best pooled rej@2% "
                             f"({best['variant']}: {best['rej@2%']:.3f}); prefer B_mean96 > A_flat1536 > Bp_meanstd192; "
                             "C by (rej@2%, fold min, AUC)")
    best = chosen

    # Nested C selection for each variant (inner day-grouped CV picks C), to
    # show how much choosing C on the outer folds flatters the table.
    nested = {}
    for name, feat in VARIANTS.items():
        oof = np.zeros(len(y))
        for k in range(N_FOLDS):
            te = np.where(d["fold"] == k)[0]
            tr = np.where(d["fold"] != k)[0]
            sub = subset(d, tr)
            inner = {C: false_rejected(cv_oof(sub, feat, C)[0], sub["y"], 0.02) for C in CS}
            Cb = max(CS, key=lambda C: (inner[C], -abs(np.log10(C) + 2)))
            oof[te] = decision(fit(feat(d["W"][tr]), y[tr], Cb), feat(d["W"][te]))
        nested[name] = summarise(oof, y)
        print(f"nested {name}: {nested[name]}", flush=True)
    res["nested"] = nested

    # Variations on the winning recipe.
    wkey, wC = best["variant_key"], best["C"]
    feat = VARIANTS[wkey]
    oof_aug, pf = cv_oof(d, feat, wC, aug=True)
    res["aug"] = row(f"{wkey} C={wC:g} +aug", oof_aug, pf, d, temporal(d, feat, wC, aug=True))
    ha = d["label_source"] == "heuristic-agree"
    oof_ha, pf = cv_oof(d, feat, wC, src_mask=ha)
    res["heuristic_agree_only"] = {
        "all": row(f"{wkey} C={wC:g} train=heuristic-agree", oof_ha, pf, d, None),
        "on_agent_rows": summarise(oof_ha[d["label_source"] == "agent"], y[d["label_source"] == "agent"])
            if len(set(y[d["label_source"] == "agent"])) == 2 else None,
        "full_on_agent_rows": summarise(oofs[(wkey, wC, False)][d["label_source"] == "agent"],
                                        y[d["label_source"] == "agent"])
            if len(set(y[d["label_source"] == "agent"])) == 2 else None,
    }
    use_aug = res["aug"]["rej@2%"] > best["rej@2%"] and res["aug"]["auc"] >= best["auc"]
    res["winner"] = {"variant": wkey, "C": wC, "aug": bool(use_aug)}
    win_oof = oof_aug if use_aug else oofs[(wkey, wC, False)]
    res["winner_deployable"] = {f"{L:.0%}": deployable_cv(d, feat, wC, L) for L in LOSSES}
    print("deployable:", json.dumps(res["winner_deployable"]["2%"]), flush=True)
    res["winner_bootstrap_rej@2%_95ci"] = day_bootstrap(win_oof, y, d["date"])
    post = d["date"] >= CUTOVER
    res["winner_oof_post_split"] = summarise(win_oof[post], y[post])

    # Final fit on ALL re-firing clips; export as plain arrays.
    W, yy = train_rows(np.arange(len(y)), d, use_aug)
    sc, lr = fit(feat(W), yy, wC)
    w = lr.coef_[0]
    if wkey == "A_flat1536":
        mean, scale, coef = sc.mean_, sc.scale_, w
    elif wkey == "B_mean96":
        # mean-pool is linear: re-express as a tied-weight flat 1536-d LR.
        mean, scale, coef = np.tile(sc.mean_, 16), np.tile(sc.scale_, 16) * 16, np.tile(w, 16)
    else:
        mean = scale = coef = None  # B' (std pooling) is not linear in the window
    ref = lr.decision_function(sc.transform(feat(d["W"])))
    if coef is not None:
        flat = d["W"].reshape(len(y), -1)
        mine = ((flat - mean) / scale) @ coef + lr.intercept_[0]
        assert np.allclose(mine, ref, atol=1e-6), "numpy scorer disagrees with sklearn"
    oof_prob = 1 / (1 + np.exp(-win_oof))
    thr = {f"{L:.0%}": float(threshold_at_loss(oof_prob[y == 1], L)) for L in LOSSES}
    res["oof_prob_thresholds_indicative"] = thr
    np.savez(
        out_dir / "verifier-hey_jarvis-2026-10-01.npz",
        mean=np.asarray(mean, np.float64), scale=np.asarray(scale, np.float64),
        coef=np.asarray(coef, np.float64), intercept=np.float64(lr.intercept_[0]),
        input_shape=np.array([16, 96]),
        recipe=np.array(json.dumps({**res["winner"], "class_weight": "balanced",
                                    "features": "oww hey_jarvis get_features(16) at replayed fire, onnx",
                                    "detector": "conf=0.72 patience=0 detector_vad=0.5",
                                    "n_train_clips": int(len(y)), "n_train_rows": int(len(yy))})),
        cv_table=np.array(json.dumps(res["cv"])),
        oof_thresholds_indicative=np.array(json.dumps(thr)),
        scorer=np.array("p = 1/(1+exp(-(coef @ ((x.reshape(-1) - mean)/scale) + intercept)))  x = get_features(16)[0]"),
    )
    np.savez(out_dir / "oof.npz", clip_id=d["clip_id"], oof=win_oof, y=y, fold=d["fold"],
             date=d["date"], confidence=d["confidence"], label_source=d["label_source"])
    (out_dir / "results.json").write_text(json.dumps(res, indent=1, default=float))
    print(json.dumps({k: res[k] for k in ("winner", "aug", "heuristic_agree_only", "winner_bootstrap_rej@2%_95ci",
                                          "winner_oof_post_split", "baseline", "folds", "oof_prob_thresholds_indicative")},
                     indent=1, default=float))


if __name__ == "__main__":
    main(Path(sys.argv[1]).expanduser())
