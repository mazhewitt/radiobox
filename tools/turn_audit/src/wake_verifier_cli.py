"""`radiobox-wake-verifier`: rebuild the second-stage wake verifier.

    radiobox-wake-verifier features <corpus-dir> <features.npz>   # needs openwakeword
    radiobox-wake-verifier train <features.npz> <out-dir> [--date YYYY-MM-DD]  # needs [train]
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
    a = p.parse_args(argv)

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
