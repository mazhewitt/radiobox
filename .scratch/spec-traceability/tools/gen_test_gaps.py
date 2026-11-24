#!/usr/bin/env python3
"""Regenerate .scratch/spec-traceability/TEST-GAPS.md from every run's classify.json.

A helper for Part C of 02-workflow-plan.md, not part of scripts/spec_trace.py and
not covered by tests. Run from the repo root:

    python3 .scratch/spec-traceability/tools/gen_test_gaps.py

A gap is a `test-gap` row whose scenario still exists and is not yet proven: it
has no ledger row, or the link stage called it `partial` (a tag may exist for the
part that is tested). Later runs override earlier ones for the same scenario.

Two further kinds of scenario are listed as gaps, because nothing proves them
either (added 2026-11-24, when the classify-stage gaps ran out and these were
found to be in no list):

- **corrected**: a run's adjudicator judged the spec text wrong and the text was
  rewritten to match the code (a `spec-wrong` row in a verdicts.json, not
  confidently refuted, and not named in PARKED.md or followup 06, which hold the
  ones that were not applied). No test has been checked against the new text.
- **never assessed**: the scenario is in no run file at all (added or renamed
  after the passes).

- **claimed**: every ledger row of the scenario is still `claimed`: a link was
  written but an audit found a clause unasserted, or nobody confirmed it. The
  tests named in the ledger stay; the gap is the unasserted clause.

All three are graded minor without having been graded: the grade here only
orders the list.

Scenarios listed in SET-ASIDE.tsv (scenario id, kind, date, why; tab-separated)
are left out of the work list and shown in a closing "Set aside" section: an
attempt to write the test showed the scenario cannot be proven offline, or that
it is an out-trade.
"""
import collections
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts"))
import spec_trace_core as core  # noqa: E402

HERE = ROOT / ".scratch" / "spec-traceability"


def read_set_aside(scenarios, linked):
    """SET-ASIDE.tsv rows whose scenario still exists and is still unlinked."""
    path = HERE / "SET-ASIDE.tsv"
    rows = {}
    if not path.exists():
        return rows
    for line in path.read_text().splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        sid, kind, date, why = line.split("\t", 3)
        if sid in scenarios and sid not in linked:
            rows[sid] = (kind, date, why)
    return rows


def extra_gaps(scenarios, linked, set_aside, gaps):
    """Corrected and never-assessed scenarios that nothing proves (see the docstring)."""
    not_applied = (HERE / "PARKED.md").read_text() + (
        ROOT / ".scratch/spec-trace-followups/06-corrections-to-make-inside-web-query-skill.md"
    ).read_text()
    seen, corrected = set(), {}
    for path in sorted((HERE / "runs").glob("*/*/chunk-*/*.json")):
        run = path.parts[-4]
        try:
            rows = json.loads(path.read_text()).get("rows", [])
        except (ValueError, AttributeError):
            continue
        for row in rows:
            sid = row.get("scenario_id") if isinstance(row, dict) else None
            if not sid:
                continue
            seen.add(sid)
            if path.name != "verdicts.json":
                continue
            ref = row.get("refutation") or {}
            applied = (row.get("verdict") == "spec-wrong"
                       and not (ref.get("stance") == "disagrees" and ref.get("confident"))
                       and sid.split("/", 1)[1] not in not_applied)
            if applied:
                corrected[sid] = (run, row)
            else:
                corrected.pop(sid, None)
    out = {}
    for sid in scenarios:
        if sid in linked or sid in set_aside or sid in gaps:
            continue
        if sid in corrected:
            run, row = corrected[sid]
            out[sid] = (run, {
                "grade": "minor", "_untested": True, "code": [],
                "unproven": "Corrected scenario: no test has been checked against the corrected text",
                "test_surface": "(not assessed: a dedicated test file named for the behaviour)",
                "reason": "The spec text was corrected to match the code. The adjudicator's reasoning, "
                          "which names the code: " + " ".join(str(row.get("reasoning", "")).split()),
            })
        elif sid not in seen:
            out[sid] = ("none", {
                "grade": "minor", "_untested": True, "code": [],
                "unproven": "Never assessed: the scenario is in no run file (added or renamed after the passes)",
                "test_surface": "(not assessed: a dedicated test file named for the behaviour)",
                "reason": "Not assessed. Find the code from the scenario text; if an honest test is red "
                          "on unchanged code, it is an out-trade.",
            })
    return out


def claimed_gaps(scenarios, set_aside):
    """Scenarios whose ledger rows are all still `claimed` (see the docstring)."""
    by_sid = collections.defaultdict(list)
    for r in core.read_ledger(ROOT):
        by_sid[r.scenario_id].append(r)
    why = {}
    for path in sorted((HERE / "runs").glob("*/audit-claimed.json")):
        for row in json.loads(path.read_text()).get("rows", []):
            if not row.get("confirmed"):
                why[row["scenario_id"]] = row.get("unproven") or row.get("reason", "")
    out = {}
    for sid, rows in by_sid.items():
        if sid not in scenarios or sid in set_aside or any(r.status != "claimed" for r in rows):
            continue
        tests = "; ".join(r.proof.removeprefix("test:") for r in rows)
        out[sid] = ("ledger", {
            "grade": "minor", "_untested": False, "code": [],
            "unproven": why.get(sid) or "not confirmed: check each clause against the claimed tests",
            "test_surface": "(beside the claimed tests; add the missing assertion or a new test)",
            "reason": "The link is only claimed. Keep the claimed tests in the links file if they "
                      "prove their clauses, add what is missing, and list every test: " + tests,
        })
    return out


def main():
    scenarios = core.scenario_index(core.load_specs(ROOT))
    linked = {r.scenario_id for r in core.read_ledger(ROOT)}
    set_aside = read_set_aside(scenarios, linked)
    gaps = {}
    for classify in sorted((HERE / "runs").glob("*/*/chunk-*/classify.json")):
        run = classify.parts[-4]
        link_verdict = {r["scenario_id"]: r["verdict"]
                        for r in json.loads((classify.parent / "links.json").read_text())["rows"]}
        for row in json.loads(classify.read_text())["rows"]:
            row["_untested"] = link_verdict.get(row["scenario_id"]) == "none"
            sid = row["scenario_id"]
            if row["class"] != "test-gap":
                gaps.pop(sid, None)
                continue
            if sid not in scenarios or sid in linked or sid in set_aside:
                continue
            gaps[sid] = (run, row)

    gaps.update(extra_gaps(scenarios, linked, set_aside, gaps))
    gaps.update(claimed_gaps(scenarios, set_aside))

    by_cap = collections.defaultdict(list)
    for sid, (run, row) in gaps.items():
        # major before minor; within each, scenarios with no test at all before partly tested ones
        by_cap[sid.split("/")[0]].append(((row["grade"] != "major", not row["_untested"]), sid, run, row))

    total = len(gaps)
    majors = sum(1 for _, row in gaps.values() if row["grade"] == "major")
    out = [
        "# Test gaps: scenarios the code implements but no test proves",
        "",
        "Generated by `.scratch/spec-traceability/tools/gen_test_gaps.py` from the run",
        "files; do not edit by hand. A row leaves this list when its scenario gets a",
        "ledger row (`python3 scripts/spec_trace.py scan`).",
        "",
        "\"The code implements it\" is a judgement from reading the code. A new test that",
        "fails on unchanged code means the row was really an out-trade: stop, do not",
        "bend the test, and send the scenario back to adjudication",
        "(`01-out-trade-adjudication.md`, Step 4b).",
        "",
        f"Total: {total} gaps, {majors} major."
        + (f" Set aside: {len(set_aside)} (listed at the end)." if set_aside else ""),
        "",
    ]
    for cap in sorted(by_cap):
        rows = sorted(by_cap[cap])
        n_major = sum(1 for r in rows if not r[0][0])
        n_whole = sum(1 for r in rows if not r[0][0] and not r[0][1])
        out += [f"## {cap} ({len(rows)} gaps, {n_major} major, of which {n_whole} have no test at all)", ""]
        for _, sid, run, row in rows:
            code = ", ".join(f"`{c['file']}:{c['line']}`" for c in row.get("code", []))
            out.append(f"- **{row['grade']}** `{sid}`")
            if row["_untested"]:
                out.append("  - Unproven: the whole scenario (no test found)"
                           + (f". {row['unproven']}" if row.get("unproven") else ""))
            else:
                out.append(f"  - Unproven: {row.get('unproven') or 'see the reason below'}")
            out.append(f"  - Implemented at: {code or '(not listed: see the reason below)'}")
            out.append(f"  - Test goes in: {row.get('test_surface', '')}")
            out.append(f"  - Why it is a gap, not an out-trade: {row.get('reason', '')} (run `{run}`)")
        out.append("")
    if set_aside:
        out += [f"## Set aside ({len(set_aside)})", "",
                "Not work for the test-gap loop. `out-trade`: an honest test is red on the",
                "current code. `hardware`: needs real hardware, a live service or a live",
                "model. `partial`: some clauses cannot be asserted offline.", ""]
        for sid, (kind, date, why) in sorted(set_aside.items()):
            out.append(f"- `{sid}` ({kind}, {date}): {why}")
        out.append("")
    (HERE / "TEST-GAPS.md").write_text("\n".join(out))
    print(f"TEST-GAPS.md: {total} gaps, {majors} major, {len(by_cap)} capabilities")


if __name__ == "__main__":
    main()
