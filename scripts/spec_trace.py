#!/usr/bin/env python3
"""spec_trace — link OpenSpec scenarios to the tests that prove them.

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
Exit codes: 0 ok, 1 check failed, 2 bad input / unparseable specs.

Subcommands register through COMMANDS: add a (name, configure, run) entry.
"""
import argparse
import datetime
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from spec_trace_core import (  # noqa: E402
    METHODS, STATUSES, LedgerRow, SpecTraceError, build_chunks, chunk_ids, load_specs,
    proof_file, read_baseline, read_ledger, scan_tags, scenario_index,
    write_baseline, write_ledger,
)
import spec_trace_apply  # noqa: E402
import spec_trace_rows  # noqa: E402

DEFAULT_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SIZE = 25


def _today():
    return datetime.date.today().isoformat()


def _emit(obj, out):
    out.write(json.dumps(obj, indent=2) + "\n")


def _select_caps(caps, names):
    if not names:
        return list(caps.values())
    missing = [n for n in names if n not in caps]
    if missing:
        raise SpecTraceError(2, f"unknown capability: {', '.join(missing)}")
    return [caps[n] for n in names]


# ---------------------------------------------------------------- list / chunks

def chunk_records(caps, size):
    out = []
    for cap in caps:
        for n, ids in enumerate(build_chunks(cap, size), start=1):
            out.append({"capability": cap.name, "chunk": n, "size": size,
                        "scenario_ids": ids})
    return out


def cmd_list(args, out):
    caps = load_specs(args.root)
    if args.chunk is not None:
        if len(args.capability or []) != 1:
            raise SpecTraceError(2, "--chunk needs exactly one --capability")
        wanted = chunk_ids(caps, args.capability[0], args.chunk, args.size)
    else:
        wanted = [s.id for c in _select_caps(caps, args.capability) for s in c.scenarios]
    if args.ids:
        ids = [i for i in args.ids.split(",") if i]
        idx = scenario_index(caps)
        unknown = [i for i in ids if i not in idx]
        if unknown:
            raise SpecTraceError(2, f"unknown scenario id: {', '.join(unknown)}")
        keep = set(ids)
        wanted = [i for i in wanted if i in keep]
    idx = scenario_index(caps)
    scen = [idx[i] for i in wanted]
    reqs = {}
    for cap in caps.values():
        for r in cap.requirements:
            if any(s.id in set(wanted) for s in r.scenarios) and r.name:
                reqs[r.key] = r.prose
    _emit({"scenarios": [s.as_json() for s in scen], "requirements": reqs}, out)
    return 0


def cmd_chunks(args, out):
    caps = load_specs(args.root)
    _emit(chunk_records(_select_caps(caps, args.capability), args.size), out)
    return 0


# ---------------------------------------------------------------- scan

def analyse(root, exclude=()):
    """Compute the scan report as a plain dict (also the --json output)."""
    caps = load_specs(root)
    idx = scenario_index(caps)
    rows = read_ledger(root)
    tags = scan_tags(root, exclude)
    baseline = read_baseline(root)

    tag_keys = {(t.scenario_id, t.file) for t in tags}
    rows_by_id = {}
    for r in rows:
        rows_by_id.setdefault(r.scenario_id, []).append(r)

    suspect, orphan = [], []
    for r in rows:
        sc = idx.get(r.scenario_id)
        if sc is None:
            orphan.append({**_row_json(r), "why": "scenario does not exist"})
            continue
        if r.hash != sc.hash:
            suspect.append({**_row_json(r), "current_hash": sc.hash})
        f = proof_file(r.proof)
        if f is not None:
            if not (Path(root) / f).is_file():
                orphan.append({**_row_json(r), "why": "file is missing"})
            elif (r.scenario_id, f) not in tag_keys:
                orphan.append({**_row_json(r), "why": "file carries no tag for the scenario"})

    row_files = {(r.scenario_id, proof_file(r.proof)) for r in rows}
    dangling, untracked = [], []
    for t in tags:
        tj = {"scenario_id": t.scenario_id, "file": t.file, "line": t.line}
        if t.scenario_id not in idx:
            dangling.append(tj)
        elif (t.scenario_id, t.file) not in row_files:
            untracked.append(tj)

    status = {}
    for sid, sc in idx.items():
        rs = rows_by_id.get(sid, [])
        if any(r.status == "verified" and r.hash == sc.hash for r in rs):
            status[sid] = "verified"
        elif rs:
            status[sid] = "claimed"
        else:
            status[sid] = "unlinked"

    per_cap = {}
    for name, cap in caps.items():
        c = {"scenarios": len(cap.scenarios), "verified": 0, "claimed": 0, "unlinked": 0}
        for s in cap.scenarios:
            c[status[s.id]] += 1
        per_cap[name] = c
    total = {k: sum(c[k] for c in per_cap.values())
             for k in ("scenarios", "verified", "claimed", "unlinked")}
    unlinked = sorted(s for s, v in status.items() if v == "unlinked")
    return {
        "capabilities": per_cap,
        "total": total,
        "suspect": suspect,
        "dangling_tags": dangling,
        "orphan_rows": orphan,
        "untracked_tags": untracked,
        "unlinked": unlinked,
        "unlinked_not_in_baseline": [s for s in unlinked if s not in baseline],
        "baseline_linked": sorted(b for b in baseline if b in idx and status[b] != "unlinked"),
        "baseline_missing": sorted(b for b in baseline if b not in idx),
        "baseline": sorted(baseline),
    }


def _row_json(r):
    return {"scenario_id": r.scenario_id, "proof": r.proof, "status": r.status,
            "hash": r.hash}


GATE_KEYS = ("unlinked_not_in_baseline", "baseline_linked", "baseline_missing",
             "suspect", "dangling_tags", "orphan_rows", "untracked_tags")


# What to do about each --gate category. Printed once per failing category.
_T = "python3 scripts/spec_trace.py"
GATE_HINTS = {
    "unlinked_not_in_baseline": (
        "a scenario has no test linked to it. Link it (write a links file and run "
        f"`{_T} apply --by <who> <links.json>`, see "
        ".scratch/spec-traceability/03-spec-trace-tool-interface.md), or accept it as "
        f"unproven for now with `{_T} scan --update-baseline --accept-new`."),
    "baseline_linked": (
        "a scenario listed as unproven is now linked. Tighten the baseline with "
        f"`{_T} scan --update-baseline` and commit traceability/baseline.txt."),
    "baseline_missing": (
        "the baseline names a scenario that no longer exists (renamed or removed). "
        f"Run `{_T} scan --update-baseline`; add `--accept-new` if a rename left the "
        "new name unlinked."),
    "suspect": (
        "a scenario's text changed after a test was linked to it. Re-read the linked "
        "test against the new text; if it still proves the scenario run "
        f"`{_T} promote --method human --by <who> <scenario id>`, otherwise fix the test first."),
    "dangling_tags": (
        "a `spec:` tag names a scenario that does not exist (renamed or removed). "
        "Update the tag comment in the test file to the new scenario id, or delete it."),
    "orphan_rows": (
        "traceability/ledger.tsv has a row whose scenario is gone, or whose test file no "
        "longer carries the tag. Restore the tag above the test, or delete the row."),
    "untracked_tags": (
        "a `spec:` tag has no ledger row. Record it with "
        f"`{_T} apply --by <who> <links.json>`, or remove the tag."),
}


def gate_failures(report):
    """[(category, item)] for every --gate offender."""
    return [(k, item) for k in GATE_KEYS for item in report[k]]


def _fmt_item(item):
    if isinstance(item, str):
        return item
    return " ".join(f"{k}={v}" for k, v in item.items())


def _print_report(report, out):
    out.write(f"{'capability':40} {'scen':>5} {'verif':>5} {'claim':>5} {'unlnk':>5}\n")
    rows = list(report["capabilities"].items()) + [("TOTAL", report["total"])]
    for name, c in rows:
        out.write(f"{name:40} {c['scenarios']:>5} {c['verified']:>5} "
                  f"{c['claimed']:>5} {c['unlinked']:>5}\n")
    for k in ("suspect", "dangling_tags", "orphan_rows", "untracked_tags"):
        out.write(f"{k}: {len(report[k])}\n")
        for item in report[k]:
            out.write(f"  {_fmt_item(item)}\n")


def cmd_scan(args, out):
    if args.accept_new and not args.update_baseline:
        raise SpecTraceError(2, "--accept-new needs --update-baseline")
    report = analyse(args.root, args.exclude or ())
    if args.update_baseline:
        old = set(report["baseline"])
        new = set(report["unlinked"])
        added = sorted(new - old)
        if added and not args.accept_new:
            sys.stderr.write("refusing to add to the baseline without --accept-new:\n")
            for a in added:
                sys.stderr.write(f"  {a}\n")
            return 1
        write_baseline(args.root, new)
        report = analyse(args.root, args.exclude or ())
    if args.json:
        _emit(report, out)
    else:
        _print_report(report, out)
    if args.gate:
        fails = gate_failures(report)
        for k, item in fails:
            sys.stderr.write(f"gate: {k}: {_fmt_item(item)}\n")
        for k in GATE_KEYS:
            if any(fk == k for fk, _ in fails):
                sys.stderr.write(f"fix: {k}: {GATE_HINTS[k]}\n")
        return 1 if fails else 0
    return 0


# ---------------------------------------------------------------- add / promote

def _check_ids(ids, idx):
    unknown = [i for i in ids if i not in idx]
    if unknown:
        raise SpecTraceError(2, f"unknown scenario id: {', '.join(unknown)}")


def cmd_add(args, out):
    if not (args.proof.startswith("verify-pi:") or args.proof.startswith("manual:")):
        raise SpecTraceError(2, "add takes only verify-pi: or manual: proofs")
    if args.status == "verified" and args.method not in METHODS:
        raise SpecTraceError(2, f"--status verified needs --method {'|'.join(METHODS)}")
    if args.status == "claimed" and args.method not in (None, "-"):
        raise SpecTraceError(2, "--status claimed takes no --method")
    method = args.method if args.status == "verified" else "-"
    idx = scenario_index(load_specs(args.root))
    _check_ids(args.ids, idx)
    rows = {r.key(): r for r in read_ledger(args.root)}
    for sid in args.ids:
        r = LedgerRow(sid, args.proof, args.status, method, args.by,
                      args.date or _today(), idx[sid].hash)
        rows[r.key()] = r
    write_ledger(args.root, list(rows.values()))
    return 0


def _audit_confirmed(path):
    try:
        data = json.loads(Path(path).read_text(encoding="utf-8"))
        return [r["scenario_id"] for r in data["rows"] if r.get("confirmed") is True]
    except (OSError, ValueError, KeyError, TypeError) as e:
        raise SpecTraceError(2, f"cannot read audit file {path}: {e}")


def cmd_promote(args, out):
    if bool(args.ids) == bool(args.from_file):
        raise SpecTraceError(2, "promote takes scenario IDs or --from, not both/neither")
    ids = args.ids or _audit_confirmed(args.from_file)
    idx = scenario_index(load_specs(args.root))
    _check_ids(ids, idx)
    rows = read_ledger(args.root)
    missing = []
    for sid in ids:
        hits = [r for r in rows if r.scenario_id == sid
                and (args.proof is None or r.proof == args.proof)]
        if not hits:
            missing.append(sid)
    if missing:
        sys.stderr.write("no ledger row to promote:\n")
        for m in missing:
            sys.stderr.write(f"  {m}\n")
        return 1
    wanted = set(ids)
    date = args.date or _today()
    for r in rows:
        if r.scenario_id in wanted and (args.proof is None or r.proof == args.proof):
            r.status, r.method, r.by, r.date = "verified", args.method, args.by, date
            r.hash = idx[r.scenario_id].hash
    write_ledger(args.root, rows)
    return 0


# ---------------------------------------------------------------- CLI

def _cfg_list(p):
    p.add_argument("--capability", action="append")
    p.add_argument("--ids")
    p.add_argument("--chunk", type=int)
    p.add_argument("--size", type=int, default=DEFAULT_SIZE)


def _cfg_chunks(p):
    p.add_argument("--capability", action="append")
    p.add_argument("--size", type=int, default=DEFAULT_SIZE)


def _cfg_scan(p):
    p.add_argument("--json", action="store_true")
    p.add_argument("--gate", action="store_true")
    p.add_argument("--update-baseline", action="store_true")
    p.add_argument("--accept-new", action="store_true")
    p.add_argument("--exclude", action="append")


def _cfg_add(p):
    p.add_argument("--proof", required=True)
    p.add_argument("--status", required=True, choices=STATUSES)
    p.add_argument("--method")
    p.add_argument("--by", required=True)
    p.add_argument("--date")
    p.add_argument("ids", nargs="+")


def _cfg_promote(p):
    p.add_argument("--method", required=True, choices=METHODS)
    p.add_argument("--by", required=True)
    p.add_argument("--date")
    p.add_argument("--proof")
    p.add_argument("--from", dest="from_file")
    p.add_argument("ids", nargs="*")


# (name, configure(parser), run(args, out) -> exit code)
COMMANDS = [
    ("list", _cfg_list, cmd_list),
    ("chunks", _cfg_chunks, cmd_chunks),
    ("scan", _cfg_scan, cmd_scan),
    ("add", _cfg_add, cmd_add),
    ("promote", _cfg_promote, cmd_promote),
    ("validate-rows", lambda p: spec_trace_rows.configure(p, DEFAULT_SIZE),
     spec_trace_rows.cmd_validate_rows),
    ("apply", spec_trace_apply.configure, spec_trace_apply.cmd_apply),
]


class _Parser(argparse.ArgumentParser):
    def error(self, message):
        raise SpecTraceError(2, message)


def build_parser(commands=None):
    parser = _Parser(prog="spec_trace.py", description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True, parser_class=_Parser)
    for name, configure, run in (commands or COMMANDS):
        p = sub.add_parser(name)
        p.add_argument("--root", type=Path, default=DEFAULT_ROOT)
        configure(p)
        p.set_defaults(run=run)
    return parser


def main(argv=None, out=None, commands=None):
    out = out or sys.stdout
    try:
        args = build_parser(commands).parse_args(argv)
        return args.run(args, out)
    except SpecTraceError as e:
        sys.stderr.write(f"spec_trace: {e.message}\n")
        return e.code


if __name__ == "__main__":
    sys.exit(main())
