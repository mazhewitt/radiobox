#!/usr/bin/env python3
"""Show or apply the `spec-wrong` corrections of a spec-trace run.

Part C helper (02-workflow-plan.md); not part of scripts/spec_trace.py, no tests.
Run from the repo root:

    apply_spec_corrections.py <run dir> diff  [--skip ID,ID] [--defer-changes NAME,NAME]
    apply_spec_corrections.py <run dir> apply [--skip ID,ID] [--defer-changes NAME,NAME]

For every verdicts.json row with verdict `spec-wrong` (and no confident
disagreement from the refuter) it replaces the scenario's block in
openspec/specs/<capability>/spec.md with the row's `proposed_spec_text`.

`openspec archive` replaces a MODIFIED requirement wholesale, so an open change
whose delta carries the same scenario would undo the correction. The same block
is therefore replaced in every open delta that has it, EXCEPT changes named in
--defer-changes: a correction that touches one of those is not applied anywhere
and is reported as deferred (fix it inside that change).

The main session reads the diff first. Nothing here judges the text.
"""
import argparse
import difflib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
HEADING = re.compile(r"^#{1,6}\s")
SCEN = re.compile(r"^####\s+Scenario:\s*(.*?)\s*$")


def slug(name):
    return re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")


def find_block(lines, scenario_slug):
    """(start, end) line indexes of the scenario's block, trailing blank lines excluded."""
    in_fence = False
    start = None
    for i, ln in enumerate(lines):
        if ln.lstrip().startswith(("```", "~~~")):
            in_fence = not in_fence
        if in_fence:
            continue
        if start is None:
            m = SCEN.match(ln)
            if m and slug(m.group(1)) == scenario_slug:
                start = i
        elif HEADING.match(ln):
            end = i
            break
    else:
        end = len(lines)
    if start is None:
        return None
    while end > start + 1 and not lines[end - 1].strip():
        end -= 1
    return start, end


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run")
    ap.add_argument("mode", choices=["diff", "apply"])
    ap.add_argument("--skip", default="")
    ap.add_argument("--defer-changes", default="")
    a = ap.parse_args()
    skip = {s for s in a.skip.split(",") if s}
    defer = {s for s in a.defer_changes.split(",") if s}

    rows = []
    for vf in sorted(Path(a.run).glob("*/chunk-*/verdicts.json")):
        for v in json.loads(vf.read_text())["rows"]:
            ref = v.get("refutation") or {}
            if v["verdict"] != "spec-wrong":
                continue
            if ref.get("stance") == "disagrees" and ref.get("confident"):
                print(f"REFUTED (not applied): {v['scenario_id']}")
                continue
            if v["scenario_id"] in skip:
                print(f"SKIPPED: {v['scenario_id']}")
                continue
            rows.append(v)

    applied = deferred = 0
    for v in rows:
        cap, sslug = v["scenario_id"].split("/", 1)
        new = v["proposed_spec_text"].strip("\n").split("\n")
        heads = [ln for ln in new if HEADING.match(ln)]
        if len(heads) != 1 or not SCEN.match(new[0]):
            print(f"BAD PROPOSAL (not applied): {v['scenario_id']}: must be exactly one scenario block")
            continue
        targets = [ROOT / "openspec" / "specs" / cap / "spec.md"]
        deltas = [p for p in sorted((ROOT / "openspec" / "changes").glob(f"*/specs/{cap}/spec.md"))
                  if find_block(p.read_text().split("\n"), sslug)]
        blocked = [p.parts[-4] for p in deltas if p.parts[-4] in defer]
        if blocked:
            print(f"DEFERRED (open change {', '.join(blocked)} carries it): {v['scenario_id']}")
            deferred += 1
            continue
        targets += deltas
        new_name = SCEN.match(new[0]).group(1)
        for t in targets:
            lines = t.read_text().split("\n")
            blk = find_block(lines, sslug)
            if blk is None:
                print(f"NOT FOUND in {t.relative_to(ROOT)}: {v['scenario_id']}")
                continue
            s, e = blk
            old = lines[s:e]
            if a.mode == "diff":
                rel = t.relative_to(ROOT)
                tag = "" if slug(new_name) == sslug else f"   RENAME -> {slug(new_name)}"
                print(f"\n=== {v['scenario_id']} [{v['grade']}] in {rel}{tag}")
                for d in difflib.unified_diff(old, new, lineterm="", n=0):
                    if not d.startswith(("---", "+++", "@@")):
                        print("  " + d[:400])
            else:
                lines[s:e] = new
                t.write_text("\n".join(lines))
        applied += 1
    print(f"\n{a.mode}: {applied} corrections, {deferred} deferred, {len(rows)} spec-wrong rows considered", file=sys.stderr)


if __name__ == "__main__":
    main()
