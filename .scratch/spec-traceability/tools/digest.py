"""Digest a spec-trace run directory: recount from files, check consistency, print what needs reading.

usage: digest.py <run dir> [counts|outtrades|gaps|offline|audit]
"""
import collections
import json
import sys
from pathlib import Path

run = Path(sys.argv[1])
what = sys.argv[2] if len(sys.argv) > 2 else "counts"


def load(p):
    return json.loads(p.read_text())["rows"] if p.exists() else None


C = collections.Counter()
problems = []
out_trades, gaps, offline, inflight, audits = [], [], [], [], []
for d in sorted(run.glob("*/chunk-*")):
    links, audit, classify, verdicts = (load(d / f"{n}.json") for n in ("links", "audit", "classify", "verdicts"))
    if links is None:
        problems.append(f"{d}: no links.json")
        continue
    for r in links:
        C["link:" + r["verdict"]] += 1
    rejected = set()
    for r in audit or []:
        C["audit:confirmed" if r["confirmed"] else "audit:rejected"] += 1
        audits.append((d.parent.name, r))
        if not r["confirmed"]:
            rejected.add(r["scenario_id"])
    if audit is None:
        problems.append(f"{d}: no audit.json")
    need = {r["scenario_id"] for r in links if r["verdict"] != "linked"} | rejected
    have = {r["scenario_id"] for r in classify or []}
    if need - have:
        problems.append(f"{d}: {len(need - have)} unclassified: {sorted(need - have)[:3]}")
    by_id = {r["scenario_id"]: r for r in verdicts or []}
    for r in classify or []:
        C[f"class:{r['class']}:{r['grade']}"] += 1
        if r["class"] == "out-trade":
            v = by_id.get(r["scenario_id"])
            if v is None:
                problems.append(f"{d}: out-trade without verdict: {r['scenario_id']}")
            else:
                ref = v.get("refutation") or {}
                eff = v["verdict"]
                if ref.get("stance") == "disagrees" and ref.get("confident"):
                    eff = "unsure(refuted)"
                C[f"verdict:{eff}:{v['grade']}"] += 1
            out_trades.append((r, v))
        elif r["class"] == "test-gap":
            gaps.append(r)
        elif r["class"] == "offline-unverifiable":
            offline.append(r)
        else:
            inflight.append(r)

if what == "counts":
    for k in sorted(C):
        print(f"{C[k]:5}  {k}")
    print("\nPROBLEMS:" if problems else "\nno consistency problems")
    for p in problems:
        print("  ", p)
elif what == "outtrades":
    for r, v in out_trades:
        print("=" * 100)
        print(f"{r['scenario_id']}   [{r['grade']}]")
        print(f"  SPEC SAYS: {r.get('spec_says')}")
        print(f"  CODE DOES: {r.get('code_does')}")
        print(f"  code: {', '.join(f'{c['file']}:{c['line']}' for c in r.get('code', []))}")
        if not v:
            print("  NO VERDICT")
            continue
        print(f"  VERDICT: {v['verdict']} [{v['grade']}]")
        print(f"  reasoning: {v.get('reasoning')}")
        for e in v.get("evidence", []):
            print(f"    - ({e['kind']}) {e['ref']}: {e['note']}")
        for k in ("defect_summary", "question", "proposed_spec_text"):
            if v.get(k):
                print(f"  {k}: {v[k]}")
        ref = v.get("refutation")
        if ref:
            print(f"  REFUTATION: {ref['stance']} confident={ref['confident']}: {ref['argument']}")
elif what == "gaps":
    for r in sorted(gaps, key=lambda r: (r["grade"] != "major", r["scenario_id"])):
        print(f"[{r['grade']}] {r['scenario_id']}")
        print(f"    code: {', '.join(f'{c['file']}:{c['line']}' for c in r.get('code', []))}")
        print(f"    test surface: {r.get('test_surface')}")
        if r.get("unproven"):
            print(f"    unproven: {r['unproven']}")
        print(f"    reason: {r.get('reason')}")
elif what == "offline":
    for r in offline + inflight:
        print(f"[{r['class']}/{r['grade']}] {r['scenario_id']} {r.get('change', '')}\n    {r.get('reason')}")
elif what == "audit":
    for cap, r in audits:
        print(f"{'OK ' if r['confirmed'] else 'REJ'} {r['scenario_id']} {r.get('revised_verdict', '')}\n    {r.get('reason')}")
