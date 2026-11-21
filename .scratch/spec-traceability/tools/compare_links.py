"""Compare links.haiku.json and links.sonnet.json for every chunk of a run dir."""
import collections
import json
import sys
from pathlib import Path

run = Path(sys.argv[1])
verbose = len(sys.argv) > 2
matrix = collections.Counter()
same_test = diff_test = 0
disagree = []
for d in sorted(run.glob("*/chunk-*")):
    try:
        h = {r["scenario_id"]: r for r in json.loads((d / "links.haiku.json").read_text())["rows"]}
        s = {r["scenario_id"]: r for r in json.loads((d / "links.sonnet.json").read_text())["rows"]}
    except FileNotFoundError as e:
        print("MISSING", e)
        continue
    for sid in sorted(set(h) | set(s)):
        hv = h.get(sid, {}).get("verdict", "MISSING")
        sv = s.get(sid, {}).get("verdict", "MISSING")
        matrix[(hv, sv)] += 1
        ht = {(t["file"], t["test_name"]) for t in h.get(sid, {}).get("tests", [])}
        st = {(t["file"], t["test_name"]) for t in s.get(sid, {}).get("tests", [])}
        if hv == sv == "linked":
            if ht & st:
                same_test += 1
            else:
                diff_test += 1
                disagree.append((sid, hv, sv, h[sid], s[sid]))
        elif hv != sv:
            disagree.append((sid, hv, sv, h.get(sid, {}), s.get(sid, {})))

verdicts = ["linked", "partial", "none", "contradicts", "MISSING"]
print("rows = haiku, columns = sonnet")
print(f"{'':12}" + "".join(f"{v:>12}" for v in verdicts))
for hv in verdicts:
    print(f"{hv:12}" + "".join(f"{matrix[(hv, sv)]:>12}" for sv in verdicts))
total = sum(matrix.values())
agree = sum(n for (a, b), n in matrix.items() if a == b)
print(f"\ntotal {total}, same verdict {agree} ({agree * 100 // max(total, 1)}%)")
print(f"both linked: share a test {same_test}, different tests {diff_test}")
print(f"to hand-check: {len(disagree)}")
for sid, hv, sv, hr, sr in disagree:
    print(f"\n--- {sid}\n  haiku : {hv}")
    for t in hr.get("tests", []):
        print(f"      {t['file']}::{t['test_name']} (line {t.get('line')})")
    if verbose:
        print(f"      reason: {hr.get('reason', '')}")
        if hr.get("unproven"):
            print(f"      unproven: {hr['unproven']}")
    print(f"  sonnet: {sv}")
    for t in sr.get("tests", []):
        print(f"      {t['file']}::{t['test_name']} (line {t.get('line')})")
    if verbose:
        print(f"      reason: {sr.get('reason', '')}")
        if sr.get("unproven"):
            print(f"      unproven: {sr['unproven']}")
