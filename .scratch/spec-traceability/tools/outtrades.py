#!/usr/bin/env python3
"""Compact digest of a run's adjudicated out-trades, in-flight rows and major offline rows.

Part C helper: `python3 .scratch/spec-traceability/tools/outtrades.py <run dir>`.
"""
import json
import sys
from pathlib import Path

R = Path(sys.argv[1])
W = int(sys.argv[2]) if len(sys.argv) > 2 else 430
for d in sorted(R.glob("*/chunk-*")):
    if not (d / "verdicts.json").exists():
        continue
    cl = {r["scenario_id"]: r for r in json.loads((d / "classify.json").read_text())["rows"]}
    for v in json.loads((d / "verdicts.json").read_text())["rows"]:
        c = cl[v["scenario_id"]]
        ref = v.get("refutation") or {}
        regrade = f" (classifier: {c['grade']})" if c["grade"] != v["grade"] else ""
        print(f"\n## {v['scenario_id']}  [{d.name}] {v['verdict'].upper()} {v['grade']}{regrade}")
        print(f"  SPEC: {c.get('spec_says', '')[:260]}")
        print(f"  CODE: {c.get('code_does', '')[:260]}")
        print(f"  WHY: {v.get('reasoning', '')[:W]}")
        print("  EV: " + " | ".join(f"({e['kind']}) {e['ref'][:64]}" for e in v.get("evidence", [])[:4]))
        if v.get("question"):
            print(f"  Q: {v['question'][:W]}")
        if v.get("defect_summary"):
            print(f"  DEFECT: {v['defect_summary'][:W]}")
        if ref:
            print(f"  REFUTER: {ref['stance']} confident={ref['confident']}: {ref['argument'][:320]}")
print("\n\n#### IN-FLIGHT and MAJOR OFFLINE / MAJOR GAPS WITH NO TEST")
for d in sorted(R.glob("*/chunk-*")):
    if not (d / "classify.json").exists():
        continue
    lv = {r["scenario_id"]: r["verdict"] for r in json.loads((d / "links.json").read_text())["rows"]}
    for r in json.loads((d / "classify.json").read_text())["rows"]:
        if r["class"] == "in-flight" or (r["class"] == "offline-unverifiable" and r["grade"] == "major"):
            print(f"[{r['class']}/{r['grade']}] {r['scenario_id']} {r.get('change', '')}\n    {r.get('reason', '')[:300]}")
        if r["class"] == "test-gap" and r["grade"] == "major":
            kind = "NO TEST" if lv.get(r["scenario_id"]) == "none" else "partial"
            print(f"[major gap/{kind}] {r['scenario_id']}\n    {(r.get('unproven') or r.get('reason', ''))[:220]}")
