"""`radiobox-wake-verifier compare`: candidate vs deployed verifier weights
(.scratch/wake-corpus-workflows/03, unit 2).

Pure core `build_report` takes scores and per-speaker rows and returns
(report dict, markdown, verdict). File, replay and Loki I/O live in the
thin wrappers below it.

Verdict rules:
  * better overall = at the deployed threshold (0.62) the candidate rejects
    more held-out false wakes AND loses no more held-out true wakes;
  * per-speaker gate: a candidate whose true-wake acceptance for ANY speaker
    is more than 1 point below the deployed weights' is FLAGGED, whatever
    its overall numbers (a pooled number can hide a minority-speaker loss);
  * without speaker data the gate is reported as not evaluated, never as a
    silent pass.

Held-out basis: unit 1's exported candidate is fit on ALL re-firing clips,
held-out ones included, so scoring the candidate .npz on heldout.json would
be in-sample. The offline table instead scores the candidate RECIPE refit on
every clip outside the eval set (unit 1's temporal model when no date floor
is given); the deployed weights are scored as shipped. `--eval-after DATE`
drops eval clips the deployed weights may have trained on. The candidate
.npz itself is what the per-speaker voice-session replay scores.
"""
from __future__ import annotations

import json
from pathlib import Path
from statistics import median
from typing import Iterable, Mapping

import numpy as np

import wake_verifier_train as wvt
from voice_session_replay import PROD_VERIFIER_THRESHOLD, SpeakerRow

SPEAKER_FLAG_POINTS = 1.0
LIVE_STAGES = ("wake.capture", "wake.verifier_rejected")


# --- pure core ----------------------------------------------------------------

def _at(scores: np.ndarray, y: np.ndarray, t: float) -> dict:
    return {
        "false_rejected": float(np.mean(scores[y == 0] < t)),
        "true_lost": float(np.mean(scores[y == 1] < t)),
    }


def _rate(row: SpeakerRow) -> float | None:
    return None if row.utterances == 0 else row.accepted / row.utterances


def per_speaker(candidate: Mapping[str, SpeakerRow], deployed: Mapping[str, SpeakerRow]) -> dict:
    rows, flagged = {}, []
    for spk in sorted(set(candidate) | set(deployed)):
        c, d = _rate(candidate.get(spk, SpeakerRow())), _rate(deployed.get(spk, SpeakerRow()))
        delta = None if c is None or d is None else round((c - d) * 100, 6)
        rows[spk] = {"candidate": c, "deployed": d, "delta_points": delta}
        if delta is not None and -delta > SPEAKER_FLAG_POINTS:
            flagged.append(spk)
    return {"rows": rows, "flagged": flagged}


def live_separation(spans: Iterable, *, since_ns: int) -> dict:
    by_stage: dict[str, list[float]] = {s: [] for s in LIVE_STAGES}
    for sp in spans:
        if sp.stage in by_stage and sp.t_start_unix_ns >= since_ns:
            v = sp.attrs.get("verifier_score")
            if v is not None:
                by_stage[sp.stage].append(float(v))
    out = {}
    for stage, xs in by_stage.items():
        xs.sort()
        out[stage] = {
            "n": len(xs),
            "min": xs[0] if xs else None,
            "p10": float(np.percentile(xs, 10)) if xs else None,
            "median": median(xs) if xs else None,
            "p90": float(np.percentile(xs, 90)) if xs else None,
            "max": xs[-1] if xs else None,
        }
    return out


def _pct(x: float | None) -> str:
    return "n/a" if x is None else f"{x * 100:.1f}%"


def _num(x: float | None) -> str:
    return "n/a" if x is None else f"{x:.4f}"


def build_report(*, y, candidate_scores, deployed_scores, candidate_threshold: float,
                 candidate_speakers: Mapping[str, SpeakerRow] | None,
                 deployed_speakers: Mapping[str, SpeakerRow] | None,
                 live: dict | None = None, basis: str | None = None,
                 deployed_threshold: float = PROD_VERIFIER_THRESHOLD) -> tuple[dict, str, str]:
    """`candidate_threshold` is the candidate's own 1.2 %-loss operating
    point as TRAINING recorded it (results.json `operating_point.threshold`,
    out-of-fold) -- never re-fitted on the held-out scores it is judged on."""
    y = np.asarray(y)
    cs, ds = np.asarray(candidate_scores, float), np.asarray(deployed_scores, float)
    t_own = float(candidate_threshold)
    offline = {
        "basis": basis,
        "deployed_threshold": deployed_threshold,
        "candidate_threshold": t_own,
        "n_true": int(np.sum(y == 1)), "n_false": int(np.sum(y == 0)),
        f"at_{deployed_threshold}": {"candidate": _at(cs, y, deployed_threshold),
                                      "deployed": _at(ds, y, deployed_threshold)},
        "at_candidate": {"candidate": _at(cs, y, t_own), "deployed": _at(ds, y, t_own)},
    }
    at_dep = offline[f"at_{deployed_threshold}"]
    better = (at_dep["candidate"]["false_rejected"] > at_dep["deployed"]["false_rejected"]
              and at_dep["candidate"]["true_lost"] <= at_dep["deployed"]["true_lost"])

    spk = None
    if candidate_speakers is not None and deployed_speakers is not None:
        spk = per_speaker(candidate_speakers, deployed_speakers)

    if spk is not None and spk["flagged"]:
        verdict = "FLAGGED"
    else:
        verdict = "candidate better" if better else "no better"
        if spk is None:
            verdict += " (per-speaker gate not evaluated)"

    report = {"offline": offline, "per_speaker": spk, "live": live, "verdict": verdict}

    md = ["# Wake verifier: candidate vs deployed", "",
          f"Held-out: {offline['n_true']} true, {offline['n_false']} false wakes.", ""]
    if basis:
        md += [f"Basis: {basis}", ""]
    md += ["| threshold | weights | false-wake rejection | true-wake loss |", "|---|---|---|---|"]
    for label, key, t in ((f"{deployed_threshold} (deployed)", f"at_{deployed_threshold}", deployed_threshold),
                          (f"{t_own:.4f} (candidate 1.2% loss, OOF)", "at_candidate", t_own)):
        for w in ("candidate", "deployed"):
            r = offline[key][w]
            md.append(f"| {label} | {w} | {_pct(r['false_rejected'])} | {_pct(r['true_lost'])} |")
    md += ["", "## Per speaker (true-wake acceptance)", ""]
    if spk is None:
        md.append("No speaker data: per-speaker gate not evaluated.")
    else:
        md += ["| speaker | candidate | deployed | delta (points) |", "|---|---|---|---|"]
        for name, r in spk["rows"].items():
            d = "n/a" if r["delta_points"] is None else f"{r['delta_points']:+.1f}"
            md.append(f"| {name} | {_pct(r['candidate'])} | {_pct(r['deployed'])} | {d} |")
        md.append("")
        md += [f"FLAG: worse for {name}" for name in spk["flagged"]]
    md += ["", "## Live separation (attrs.verifier_score)", ""]
    if live is None:
        md.append("Not requested.")
    else:
        md += ["| stage | n | min | p10 | median | p90 | max |", "|---|---|---|---|---|---|---|"]
        for stage, s in live.items():
            md.append(f"| {stage} | {s['n']} | " + " | ".join(
                _num(s[k]) for k in ("min", "p10", "median", "p90", "max")) + " |")
    md += ["", f"Verdict: {verdict}", ""]
    return report, "\n".join(md), verdict


# --- I/O wrappers ---------------------------------------------------------------

def load_split(features: Path, heldout: Path, *, eval_after: str | None = None) -> dict:
    """The re-firing clips of `features.npz` split into `eval` (heldout.json's
    temporal test clips, in its order, optionally only those dated after
    `eval_after`) and `train` (every other re-firing clip). A heldout id
    missing from the features file is a mismatched pair of files, not a
    smaller held-out set: it fails loudly, as does an empty eval set."""
    d = wvt.load_features(features)
    ids = [str(c) for c in json.loads(Path(heldout).read_text())["temporal_test_clip_ids"]]
    pos = {str(c): i for i, c in enumerate(d["clip_id"])}
    missing = [c for c in ids if c not in pos]
    if missing:
        raise SystemExit(f"{len(missing)} of {len(ids)} held-out clip ids from {heldout} are not "
                         f"re-firing clips in {features} (e.g. {missing[0]}): wrong features/heldout pair")
    idx = [pos[c] for c in ids]
    if eval_after is not None:
        idx = [i for i in idx if str(d["date"][i]) > eval_after]
    if not idx:
        raise SystemExit(f"empty held-out eval set ({len(ids)} held-out ids, eval_after={eval_after})")
    rest = sorted(set(range(len(d["y"]))) - set(idx))
    return {"eval": {k: v[idx] for k, v in d.items()}, "train": {k: v[rest] for k, v in d.items()}}


def recipe_scores(train: dict, W_eval: np.ndarray) -> np.ndarray:
    """The candidate recipe (unit 1's fit) refit on `train`, as probabilities
    on `W_eval` -- out-of-sample by construction. Needs the [train] extra."""
    if len(set(train["y"].tolist())) < 2:
        raise SystemExit("cannot refit the candidate recipe: train split lacks both classes")
    return wvt.sigmoid(wvt.decision(wvt.fit(train["W"], train["y"]), W_eval))


def recorded_threshold(results: Path) -> float:
    """The candidate's own 1.2 %-loss threshold as training recorded it."""
    return float(json.loads(Path(results).read_text())["operating_point"]["threshold"])


def score_weights(weights: Path, W: np.ndarray) -> np.ndarray:
    """Score (n, 16, 96) windows exactly as the satellite's numpy scorer does."""
    with np.load(weights, allow_pickle=False) as z:
        mean, scale, coef = (np.asarray(z[k], np.float64) for k in ("mean", "scale", "coef"))
        intercept = float(z["intercept"])
    X = np.asarray(W, np.float64).reshape(len(W), -1)
    return wvt.sigmoid(((X - mean) / scale) @ coef + intercept)


def live_spans_from_loki(*, since_ns: int, end_ns: int,
                         base_url: str | None = None, session=None) -> list:
    """Read-only Loki pull of the wake-verifier spans."""
    from loki_client import DEFAULT_LOKI_URL, LokiClient
    from span_parse import parse_span_line

    client = LokiClient(base_url or DEFAULT_LOKI_URL, session=session)
    lines = client.query_range('{unit="radiobox-wakeword.service"} |= "verifier_score"',
                               start_ns=since_ns, end_ns=end_ns)
    return [s for s in (parse_span_line(l.line) for l in lines) if s is not None]


def _session_replayer(session_dir: Path, threshold: float):
    """`weights path -> {speaker: SpeakerRow}` over `<dir>/session.wav` +
    `<dir>/cues.csv`, via radiobox-voice-replay's pure replay. The detector
    runs once; no window 1, no ASR (only `accepted` is used)."""
    import voice_session_replay as vsr

    with (session_dir / "cues.csv").open() as f:
        cues = vsr.read_cue_sheet(f)
    samples = vsr.read_wav(str(session_dir / "session.wav"))
    step, sat = vsr._real_step_fn("hey_jarvis", 0.5)
    n = len(samples) // vsr.FRAME_SAMPLES
    cached = [step(samples[i * vsr.FRAME_SAMPLES:(i + 1) * vsr.FRAME_SAMPLES]) for i in range(n)]

    def per_speaker_for(weights: Path) -> dict:
        v = sat.load(str(weights))
        if v is None:
            raise SystemExit(f"cannot load verifier {weights}")
        it = iter(cached)
        rep = vsr.replay_session(samples, cues, lambda _f: next(it), lambda *_a, **_k: "",
                                 verify_fn=v.score, verifier_threshold=threshold)
        return rep.per_speaker

    return per_speaker_for


def speakers_from_voice_session(session_dir: Path, *, candidate: Path, deployed: Path,
                                threshold: float = PROD_VERIFIER_THRESHOLD) -> dict:
    """Per-speaker rows for both weights, keyed by role (never positional)."""
    replay = _session_replayer(session_dir, threshold)
    return {"candidate": replay(candidate), "deployed": replay(deployed)}


def compare(candidate: Path, deployed: Path, features: Path, heldout: Path, out_dir: Path, *,
            candidate_threshold: float | None = None, results: Path | None = None,
            eval_after: str | None = None, voice_session: Path | None = None,
            live_since: str | None = None, loki_url: str | None = None) -> dict:
    if candidate_threshold is None:
        results = results or Path(heldout).parent / "results.json"
        if not results.exists():
            raise SystemExit(f"no {results}: pass --candidate-threshold or --results")
        candidate_threshold = recorded_threshold(results)
    split = load_split(features, heldout, eval_after=eval_after)
    ev = split["eval"]
    spk = None
    if voice_session is not None:
        spk = speakers_from_voice_session(voice_session, candidate=candidate, deployed=deployed)
    live = None
    if live_since is not None:
        import time
        from datetime import datetime, timezone

        since_ns = int(datetime.fromisoformat(live_since).replace(tzinfo=timezone.utc).timestamp()) * 10**9
        spans = live_spans_from_loki(since_ns=since_ns, end_ns=time.time_ns(), base_url=loki_url)
        live = live_separation(spans, since_ns=since_ns)
    basis = (f"candidate = recipe refit on the {len(split['train']['y'])} clips outside the eval set "
             f"(out-of-sample; the candidate .npz is fit on these held-out clips too); "
             f"deployed = shipped weights"
             + (f"; eval clips dated after {eval_after}" if eval_after else
                "; deployed may have trained on eval clips up to its own training date"))
    report, md, _ = build_report(
        y=ev["y"], candidate_scores=recipe_scores(split["train"], ev["W"]),
        deployed_scores=score_weights(deployed, ev["W"]), candidate_threshold=candidate_threshold,
        candidate_speakers=spk and spk["candidate"], deployed_speakers=spk and spk["deployed"],
        live=live, basis=basis)
    report["inputs"] = {"candidate": str(candidate), "deployed": str(deployed),
                        "features": str(features), "heldout": str(heldout), "eval_after": eval_after}
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "compare.md").write_text(md)
    (out_dir / "compare.json").write_text(json.dumps(report, indent=1))
    return report
