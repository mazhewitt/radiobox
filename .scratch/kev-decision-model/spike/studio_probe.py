#!/usr/bin/env python3
"""Studio (M5 Ultra) prod-hardware probes for kev-decision-model/01 "Refined 2026-11-11".

    python3 studio_probe.py baseline   --out results/studio-baseline     # Gemma ranker replica only, NO Kev process
    python3 studio_probe.py contention --out results/studio-kev-4b       # 20 Kev ranker calls, each while a Gemma call is in flight

Stdlib only; reuses run_spike.py's request replicas so the numbers are comparable.
"""
import argparse
import json
import os
import statistics
import threading
import time

import cases
import run_spike as rs


def pctl(xs, q):
    xs = sorted(xs)
    if not xs:
        return None
    k = (len(xs) - 1) * q
    lo, hi = int(k), min(int(k) + 1, len(xs) - 1)
    return round(xs[lo] + (xs[hi] - xs[lo]) * (k - lo), 1)


def stats(xs):
    return {"n": len(xs), "p50": pctl(xs, 0.5), "p90": pctl(xs, 0.9), "p95": pctl(xs, 0.95), "max": round(max(xs), 1)}


def ranker_inputs(n_orders):
    for ci, case in enumerate(cases.RANKER):
        for oi, order in enumerate(rs.orders(case["cands"], n_orders, ci)):
            yield ci, oi, case, order


def baseline(args):
    rows = []
    for ci, oi, case, order in ranker_inputs(args.orders):
        g, wall = rs.gemma_rank(args, case["q"], order)
        rows.append({"case": ci, "order": oi, "q": case["q"], "gemma": g, "gemma_wall_ms": round(wall, 1),
                     "right": g in case["accept"]})
    return rows, {"gemma_wall_ms": stats([r["gemma_wall_ms"] for r in rows]),
                  "gemma_right": f'{sum(r["right"] for r in rows)}/{len(rows)}'}


def contention(args):
    rows = []
    inputs = list(ranker_inputs(args.orders))[: args.n]
    for ci, oi, case, order in inputs:
        g_box = {}

        def gemma_call():
            g_box["res"] = rs.gemma_rank(args, case["q"], order)

        t = threading.Thread(target=gemma_call)
        t.start()
        time.sleep(0.15)  # let the Gemma request reach Ollama and start prefill
        kc, probs, wall, model_ms = rs.kev_rank_choice(args, case["q"], order)
        t.join()
        g, g_wall = g_box["res"]
        rows.append({"case": ci, "order": oi, "q": case["q"], "kev_choice": kc, "kev_wall_ms": round(wall, 1),
                     "kev_model_ms": model_ms, "gemma_wall_ms": round(g_wall, 1)})
    return rows, {"kev_wall_ms_under_overlap": stats([r["kev_wall_ms"] for r in rows]),
                  "gemma_wall_ms_under_overlap": stats([r["gemma_wall_ms"] for r in rows])}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("mode", choices=["baseline", "contention"])
    ap.add_argument("--kev", default="http://127.0.0.1:8009")
    ap.add_argument("--ollama", default="http://127.0.0.1:11434")
    ap.add_argument("--gemma", default="gemma4:e4b-nvfp4")
    ap.add_argument("--orders", type=int, default=4)
    ap.add_argument("--n", type=int, default=20, help="contention: number of overlapped calls")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    rows, summary = (baseline if args.mode == "baseline" else contention)(args)
    with open(os.path.join(args.out, f"{args.mode}.jsonl"), "w") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")
    with open(os.path.join(args.out, f"summary-{args.mode}.json"), "w") as f:
        json.dump(summary, f, indent=2)
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
