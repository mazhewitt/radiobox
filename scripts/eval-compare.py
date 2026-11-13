#!/usr/bin/env python3
"""Compare two eval result files written by radiobox-voice's results writer.

    scripts/eval-compare.py a.jsonl b.jsonl

Rows are matched on (case, run), where `case` is the row's corpus position
(inputs repeat, e.g. ten "Stop." rows). Files without `case` fall back to
(input, occurrence-of-that-input-within-the-run, run). Prints pass counts for each file and every
row whose `actual` or `pass` changed (or that exists in only one file).
"""
import json
import sys


def load(path):
    rows = {}
    seen = {}
    with open(path) as f:
        for line in f:
            if line.strip():
                r = json.loads(line)
                run = r.get("run", 0)
                if "case" in r:
                    ident = r["case"]
                else:
                    n = seen.get((r["input"], run), 0)
                    seen[(r["input"], run)] = n + 1
                    ident = (r["input"], n)
                rows[(ident, run)] = r
    return rows


def _fmt(r):
    if r is None:
        return "(missing)"
    return f"{r['actual']} [{'pass' if r['pass'] else 'FAIL'}]"


def main(argv):
    if len(argv) != 2:
        print(__doc__.strip(), file=sys.stderr)
        return 2
    a, b = load(argv[0]), load(argv[1])
    for name, rows in (("a", a), ("b", b)):
        passed = sum(1 for r in rows.values() if r["pass"])
        print(f"{name}: {passed}/{len(rows)} pass  ({argv[0] if name == 'a' else argv[1]})")
    keys = list(a) + [k for k in b if k not in a]
    changed = []
    for k in keys:
        ra, rb = a.get(k), b.get(k)
        if ra is None or rb is None or (ra["actual"], ra["pass"]) != (rb["actual"], rb["pass"]):
            changed.append((k, ra, rb))
    print(f"{len(changed)} changed row(s)")
    for (ident, run), ra, rb in changed:
        r = ra or rb
        where = f"row {ident} " if isinstance(ident, int) else ""
        print(f"  {where}{json.dumps(r['input'])} run {run} (expected {r['expected']}): "
              f"{_fmt(ra)} -> {_fmt(rb)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
