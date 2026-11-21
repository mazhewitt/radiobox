"""validate-rows: check a spec-trace run file (link/audit/classify/verdicts).

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
Every problem is reported, one line each, naming the row and the field, so an
agent can fix its file from the message alone.
"""
import json
import sys
from pathlib import Path, PurePosixPath

from spec_trace_core import SpecTraceError, chunk_ids, load_specs

STAGES = ("link", "audit", "classify", "verdicts")
LINK_VERDICTS = ("linked", "partial", "none", "contradicts")
REVISED_VERDICTS = ("partial", "none", "contradicts")
CLASSES = ("test-gap", "out-trade", "in-flight", "offline-unverifiable")
GRADES = ("major", "minor")
VERDICTS = ("defect", "spec-wrong", "unsure")
EVIDENCE_KINDS = ("history", "intent", "code", "prod", "archive-damage")
STANCES = ("agrees", "disagrees")


def read_json(path, what):
    """Parse a JSON object file with a `rows` list. Raises SpecTraceError(2)."""
    try:
        data = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, ValueError) as e:
        raise SpecTraceError(2, f"cannot read {what} file {path}: {e}")
    if not isinstance(data, dict) or not isinstance(data.get("rows"), list):
        raise SpecTraceError(2, f"{what} file {path}: expected a JSON object with a "
                                f"'rows' list")
    return data


def _ids(data, pred=lambda r: True):
    return {r["scenario_id"] for r in data["rows"]
            if isinstance(r, dict) and isinstance(r.get("scenario_id"), str) and pred(r)}


def _nonempty(v):
    return isinstance(v, str) and v.strip() != ""


def _is_line(v):
    return isinstance(v, int) and not isinstance(v, bool) and v >= 0


class _Checker:
    def __init__(self, root, label):
        self.root = Path(root)
        self.label = label
        self.problems = []

    def add(self, who, field, msg):
        self.problems.append(f"{self.label}: {who}: {field}: {msg}")

    def required(self, who, row, field, why=""):
        if not _nonempty(row.get(field)):
            self.add(who, field, f"must be a non-empty string{why}; "
                                 f"got {json.dumps(row.get(field))}")

    def enum(self, who, row, field, values):
        v = row.get(field)
        if v not in values:
            self.add(who, field, f"must be one of {'|'.join(values)}; got {json.dumps(v)}")
        return v

    def cited_file(self, who, field, v):
        if not _nonempty(v):
            self.add(who, field, f"must be a non-empty repo-relative path; got {json.dumps(v)}")
            return
        p = PurePosixPath(v)
        if p.is_absolute() or ".." in p.parts:
            self.add(who, field, f"'{v}' must be relative to the repo root, without '..'")
        elif not (self.root / v).is_file():
            self.add(who, field, f"file '{v}' does not exist under the repo root")

    def citations(self, who, row, field, name_key=None, nonempty=False, why=""):
        items = row.get(field)
        if not isinstance(items, list):
            self.add(who, field, f"must be a list; got {json.dumps(items)}")
            return []
        if nonempty and not items:
            self.add(who, field, f"must be non-empty{why}")
        for n, it in enumerate(items):
            at = f"{field}[{n}]"
            if not isinstance(it, dict):
                self.add(who, at, f"must be an object; got {json.dumps(it)}")
                continue
            self.cited_file(who, f"{at}.file", it.get("file"))
            if name_key and not isinstance(it.get(name_key), str):
                self.add(who, f"{at}.{name_key}",
                         f"must be a string ('' for a file-level proof); got "
                         f"{json.dumps(it.get(name_key))}")
            if not _is_line(it.get("line")):
                self.add(who, f"{at}.line",
                         f"must be an integer >= 0; got {json.dumps(it.get('line'))}")
        return items


# ---------------------------------------------------------------- per stage

def _check_link(c, who, row):
    v = c.enum(who, row, "verdict", LINK_VERDICTS)
    tests = c.citations(who, row, "tests", name_key="test_name")
    if v == "none" and tests:
        c.add(who, "tests", "must be empty when verdict is 'none'")
    elif v in LINK_VERDICTS and v != "none" and isinstance(row.get("tests"), list) \
            and not tests:
        c.add(who, "tests", f"must name at least one test when verdict is '{v}'")
    c.required(who, row, "reason")
    if v == "partial":
        c.required(who, row, "unproven", " when verdict is 'partial'")


def _check_audit(c, who, row):
    conf = row.get("confirmed")
    if not isinstance(conf, bool):
        c.add(who, "confirmed", f"must be true or false; got {json.dumps(conf)}")
    if conf is False or "revised_verdict" in row:
        if conf is False and "revised_verdict" not in row:
            c.add(who, "revised_verdict", "is required when confirmed is false; one of "
                                          + "|".join(REVISED_VERDICTS))
        else:
            c.enum(who, row, "revised_verdict", REVISED_VERDICTS)
    c.required(who, row, "reason")


def _check_classify(c, who, row):
    cls = c.enum(who, row, "class", CLASSES)
    c.enum(who, row, "grade", GRADES)
    c.citations(who, row, "code", nonempty=cls in ("test-gap", "out-trade"),
                why=f" for class '{cls}'")
    c.required(who, row, "reason")
    if cls == "out-trade":
        c.required(who, row, "spec_says", " for class 'out-trade'")
        c.required(who, row, "code_does", " for class 'out-trade'")
    if cls == "test-gap":
        c.required(who, row, "test_surface", " for class 'test-gap'")
    if cls == "in-flight":
        ch = row.get("change")
        if not _nonempty(ch):
            c.required(who, row, "change", " for class 'in-flight' (an openspec/changes "
                                           "directory name)")
        elif ch == "archive" or "/" in ch or ch.startswith(".") or \
                not (c.root / "openspec" / "changes" / ch).is_dir():
            c.add(who, "change", f"'{ch}' is not an active change: it must name a "
                                 f"directory under openspec/changes/ other than 'archive'")


def _check_verdict(c, who, row):
    v = c.enum(who, row, "verdict", VERDICTS)
    c.enum(who, row, "grade", GRADES)
    ev = row.get("evidence")
    if not isinstance(ev, list):
        c.add(who, "evidence", f"must be a list; got {json.dumps(ev)}")
        ev = []
    if v in ("defect", "spec-wrong") and not ev:
        c.add(who, "evidence", f"must be non-empty for verdict '{v}'")
    for n, e in enumerate(ev):
        at = f"evidence[{n}]"
        if not isinstance(e, dict):
            c.add(who, at, f"must be an object; got {json.dumps(e)}")
            continue
        if e.get("kind") not in EVIDENCE_KINDS:
            c.add(who, f"{at}.kind", f"must be one of {'|'.join(EVIDENCE_KINDS)}; got "
                                     f"{json.dumps(e.get('kind'))}")
        if not _nonempty(e.get("ref")):
            c.add(who, f"{at}.ref", f"must be a non-empty string; got "
                                    f"{json.dumps(e.get('ref'))}")
    c.required(who, row, "reasoning")
    need = {"defect": "defect_summary", "spec-wrong": "proposed_spec_text",
            "unsure": "question"}.get(v)
    if need:
        c.required(who, row, need, f" for verdict '{v}'")
    if "refutation" in row:
        ref = row["refutation"]
        if not isinstance(ref, dict):
            c.add(who, "refutation", f"must be an object; got {json.dumps(ref)}")
            return
        if ref.get("stance") not in STANCES:
            c.add(who, "refutation.stance", f"must be one of {'|'.join(STANCES)}; got "
                                            f"{json.dumps(ref.get('stance'))}")
        if not isinstance(ref.get("confident"), bool):
            c.add(who, "refutation.confident", f"must be true or false; got "
                                               f"{json.dumps(ref.get('confident'))}")
        if not _nonempty(ref.get("argument")):
            c.add(who, "refutation.argument", f"must be a non-empty string; got "
                                              f"{json.dumps(ref.get('argument'))}")


ROW_CHECKS = {"link": _check_link, "audit": _check_audit,
              "classify": _check_classify, "verdicts": _check_verdict}


def expected_ids(args, caps):
    """(expected ID set, exact?) for the stage. exact=False means subset."""
    if args.stage == "link":
        return set(chunk_ids(caps, args.capability, args.chunk, args.size)), True
    if args.stage in ("audit", "classify"):
        if not args.links:
            raise SpecTraceError(2, f"--stage {args.stage} needs --links <links.json>")
        links = read_json(args.links, "links")
        if args.stage == "audit":
            return _ids(links, lambda r: r.get("verdict") == "linked"), False
        want = _ids(links, lambda r: r.get("verdict") != "linked")
        if args.audit:
            want |= _ids(read_json(args.audit, "audit"), lambda r: r.get("confirmed") is False)
        return want, True
    if not args.classify:
        raise SpecTraceError(2, "--stage verdicts needs --classify <classify.json>")
    return _ids(read_json(args.classify, "classify"),
                lambda r: r.get("class") == "out-trade"), True


def validate(args):
    """Return the list of problem lines for args.file. Raises SpecTraceError(2)."""
    caps = load_specs(args.root)
    chunk_ids(caps, args.capability, args.chunk, args.size)  # chunk must exist
    data = read_json(args.file, args.stage)
    want, exact = expected_ids(args, caps)
    c = _Checker(args.root, args.file)
    if data.get("capability") != args.capability:
        c.add("file", "capability", f"must be {json.dumps(args.capability)}; got "
                                    f"{json.dumps(data.get('capability'))}")
    if data.get("chunk") != args.chunk:
        c.add("file", "chunk", f"must be {args.chunk}; got {json.dumps(data.get('chunk'))}")
    seen = set()
    for n, row in enumerate(data["rows"]):
        if not isinstance(row, dict):
            c.add(f"row {n}", "row", f"must be an object; got {json.dumps(row)}")
            continue
        sid = row.get("scenario_id")
        if not _nonempty(sid):
            c.add(f"row {n}", "scenario_id", f"must be a non-empty string; got "
                                             f"{json.dumps(sid)}")
            who = f"row {n}"
        else:
            who = f"row {n} ({sid})"
            if sid in seen:
                c.add(who, "scenario_id", f"duplicate: '{sid}' already has a row; "
                                          f"keep exactly one")
            elif sid not in want:
                c.add(who, "scenario_id", f"unexpected: '{sid}' is not in this stage's "
                                          f"input set; remove the row")
            seen.add(sid)
        ROW_CHECKS[args.stage](c, who, row)
    if exact:
        for sid in sorted(want - seen):
            c.add(f"scenario {sid}", "scenario_id", f"missing: add a row for '{sid}'")
    return c.problems


def cmd_validate_rows(args, out):
    problems = validate(args)
    for p in problems:
        sys.stderr.write(p + "\n")
    if problems:
        return 1
    out.write(f"OK: {args.file} is a valid {args.stage} file for {args.capability} "
              f"chunk {args.chunk}\n")
    return 0


def configure(p, default_size):
    p.add_argument("--stage", required=True, choices=STAGES)
    p.add_argument("--capability", required=True)
    p.add_argument("--chunk", required=True, type=int)
    p.add_argument("--size", type=int, default=default_size)
    p.add_argument("--links")
    p.add_argument("--audit")
    p.add_argument("--classify")
    p.add_argument("file")
