"""`radiobox-wake-verifier`: rebuild the second-stage wake verifier.

    radiobox-wake-verifier features <corpus-dir> <features.npz>   # needs openwakeword
    radiobox-wake-verifier sync <corpus-dir>   # NAS -> local, since the high-water mark
    radiobox-wake-verifier train <features.npz> <out-dir> [--date YYYY-MM-DD]  # needs [train]
    radiobox-wake-verifier compare <candidate.npz> <deployed.npz> <features.npz> <heldout.json> <out-dir>
        [--candidate-threshold T | --results results.json] [--eval-after YYYY-MM-DD]
        [--voice-session DIR] [--live-since YYYY-MM-DD] [--loki-url URL]   # needs [train]
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="radiobox-wake-verifier")
    sub = p.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("features", help="replay corpus clips, cache fire-instant windows")
    f.add_argument("corpus", type=Path)
    f.add_argument("out", type=Path)
    t = sub.add_parser("train", help="fit, evaluate and export verifier weights")
    t.add_argument("features", type=Path)
    t.add_argument("out_dir", type=Path)
    t.add_argument("--date", default=None, help="stamp for the weights filename (default: today)")
    c = sub.add_parser("compare", help="candidate vs deployed weights: markdown + JSON report")
    for name in ("candidate", "deployed", "features", "heldout", "out_dir"):
        c.add_argument(name, type=Path)
    c.add_argument("--candidate-threshold", type=float, default=None,
                   help="candidate's own 1.2%%-loss threshold (default: results.json operating_point)")
    c.add_argument("--results", type=Path, default=None,
                   help="candidate's results.json (default: next to heldout.json)")
    c.add_argument("--eval-after", default=None,
                   help="only eval held-out clips dated after this (the deployed weights' training date)")
    c.add_argument("--voice-session", type=Path, default=None,
                   help="dir with session.wav + cues.csv for the per-speaker gate (needs openwakeword)")
    c.add_argument("--live-since", default=None, help="UTC date: live verifier_score separation from Loki")
    c.add_argument("--loki-url", default=None)
    s = sub.add_parser("sync", help="pull new NAS clips + spans since the high-water mark")
    s.add_argument("corpus", type=Path)
    a = p.parse_args(argv)

    if a.cmd == "sync":
        import wake_corpus_sync

        print(wake_corpus_sync.sync(a.corpus.expanduser()).message)
        return 0

    if a.cmd == "compare":
        import wake_verifier_compare

        rep = wake_verifier_compare.compare(
            a.candidate.expanduser(), a.deployed.expanduser(), a.features.expanduser(),
            a.heldout.expanduser(), a.out_dir.expanduser(),
            candidate_threshold=a.candidate_threshold, results=a.results, eval_after=a.eval_after,
            voice_session=a.voice_session, live_since=a.live_since, loki_url=a.loki_url)
        print(rep["verdict"])
        return 0

    if a.cmd == "features":
        import wake_verifier_features

        wake_verifier_features.extract(a.corpus.expanduser(), a.out.expanduser())
        return 0
    import wake_verifier_train

    res = wake_verifier_train.train(a.features.expanduser(), a.out_dir.expanduser(), stamp=a.date)
    print(json.dumps({k: res[k] for k in ("weights", "cv", "temporal", "operating_point")}, indent=1))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
