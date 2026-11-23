"""apply: write `spec:` tags into test files and `claimed` ledger rows.

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
`apply --by B [--date D] [--dry-run] [--audit F] <links.json>`
"""
import datetime
import json
import os
import re
import tempfile
from pathlib import Path, PurePosixPath

from spec_trace_core import (
    LedgerRow, SpecTraceError, load_specs, match_tag, read_ledger, scenario_index,
    write_ledger,
)
from spec_trace_rows import read_json

# extension -> (language, comment prefix)
LANGS = {".rs": ("rust", "//"), ".ts": ("js", "//"), ".js": ("js", "//"),
         ".py": ("python", "#"), ".sh": ("shell", "#"), ".bash": ("shell", "#"),
         ".yml": ("yaml", "#")}
# lines that may sit between a tag and its declaration
ATTRIBUTE_PREFIX = {"rust": "#[", "python": "@"}

_JS_HEAD = re.compile(r"^(\s*)(?:it|test)((?:\.\w+)*)(?=[<(])")
# A quoted JS string; a backslash escapes the next character (it('a\'b')).
_JS_STR = r"(['\"`])((?:\\.|(?!\1).)*)\1"


def _title(m, indent):
    """(indent, title) with JS backslash escapes of quotes undone."""
    return (indent, re.sub(r"\\(['\"`\\])", r"\1", m.group(2))) if m else None


def _js_test(lines, i):
    """(indent, title) when line i opens a vitest/jest test, else None.

    Handles it('t'), it.only('t'), prettier's wrapped it(\n 't', and the
    table forms it.each<T>([...])('t' and it.each<T>([...])(\n 't'.
    """
    m = _JS_HEAD.match(lines[i])
    if not m:
        return None
    rest = lines[i][m.end():].rstrip()
    wrapped = rest.endswith("(")
    if ".each" in m.group(2):
        # the title is the first argument of the call AFTER the table
        if not wrapped:
            return _title(re.search(r"\)\(\s*" + _JS_STR, rest), m.group(1))
    elif not wrapped or rest != "(":
        return _title(re.match(r"\(\s*" + _JS_STR, rest), m.group(1))
    nxt = next((x for x in lines[i + 1:] if x.strip()), "")
    return _title(re.match(r"^\s*" + _JS_STR, nxt), m.group(1))


def _decl_re(lang, name):
    n = re.escape(name)
    if lang == "rust":
        return re.compile(r"^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:const\s+)?(?:async\s+)?"
                          r"(?:unsafe\s+)?fn\s+" + n + r"\s*[(<]")
    if lang == "python":
        return re.compile(r"^(\s*)(?:async\s+)?def\s+" + n + r"\s*\(")
    if lang == "shell":
        return re.compile(r"^(\s*)(?:function\s+" + n + r"(?:\s*\(\s*\))?\s*(?:\{|$)|"
                          + n + r"\s*\(\s*\))")
    return None


def find_declarations(lines, lang, name):
    """[(index, indent)] of every declaration of test `name`."""
    out = []
    if lang == "js":
        for i in range(len(lines)):
            found = _js_test(lines, i)
            if found and found[1] == name:
                out.append((i, found[0]))
        return out
    rx = _decl_re(lang, name)
    if rx is None:
        return out
    for i, ln in enumerate(lines):
        m = rx.match(ln)
        if m:
            out.append((i, m.group(1)))
    return out


def block_start(lines, i, lang):
    """Index of the top of the tag/attribute block directly above line i."""
    attr = ATTRIBUTE_PREFIX.get(lang)
    j = i
    while j > 0:
        above = lines[j - 1].strip()
        if match_tag(lines[j - 1]) or (attr and above.startswith(attr)):
            j -= 1
        else:
            break
    return j


def header_end(lines, prefix):
    """Index of the first non-comment, non-blank line (after any shebang)."""
    i = 1 if lines and lines[0].startswith("#!") else 0
    while i < len(lines) and (not lines[i].strip() or lines[i].lstrip().startswith(prefix)):
        i += 1
    return i


# ---------------------------------------------------------------- file model

class SourceFile:
    def __init__(self, path):
        self.path = path
        raw = path.read_bytes()
        text = raw.decode("utf-8")
        self.nl = "\r\n" if "\r\n" in text else "\n"
        lines = text.split(self.nl)
        self.trailing = len(lines) > 1 and lines[-1] == ""
        if self.trailing or lines == [""]:
            lines.pop()
        self.lines = lines
        self.original = raw
        self.inserts = []  # (anchor index in original lines, order, text)

    def render(self):
        lines = list(self.lines)
        # bottom-up so earlier anchors keep their positions
        for at, _, text in sorted(self.inserts, key=lambda x: (-x[0], -x[1])):
            lines.insert(at, text)
        trailing = self.trailing or (not self.lines and bool(lines))
        return (self.nl.join(lines) + (self.nl if trailing else "")).encode("utf-8")


def _atomic_write_bytes(path, data):
    mode = os.stat(path).st_mode & 0o7777
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        if os.path.exists(tmp):
            os.unlink(tmp)
        raise


# ---------------------------------------------------------------- apply

class _Run:
    def __init__(self, root):
        self.root = Path(root)
        self.files = {}
        self.planned = {}  # (file, anchor) -> set of scenario ids queued there

    def source(self, rel):
        if rel not in self.files:
            self.files[rel] = SourceFile(self.root / rel)
        return self.files[rel]

    def place(self, sid, rel, name, line):
        """Queue a tag. Returns (added: bool, why: str|None)."""
        lang, prefix = LANGS[Path(rel).suffix]
        src = self.source(rel)
        lines = src.lines
        if name == "":
            at, indent = header_end(lines, prefix), ""
            present = {match_tag(ln) for ln in lines[:at]}
        else:
            decls = find_declarations(lines, lang, name)
            if not decls:
                return False, f"no {lang} test declaration named '{name}' in {rel}"
            i, indent = min(decls, key=lambda d: abs((d[0] + 1) - line))
            at = block_start(lines, i, lang)
            present = {match_tag(ln) for ln in lines[at:i]}
        queued = self.planned.setdefault((rel, at), set())
        if sid in present or sid in queued:
            return False, None
        queued.add(sid)
        src.inserts.append((at, len(src.inserts), f"{indent}{prefix} spec: {sid}"))
        return True, None


def _entry_problem(root, t):
    if not isinstance(t, dict):
        return "test entry must be an object"
    f, name = t.get("file"), t.get("test_name")
    if not isinstance(f, str) or not f.strip():
        return "test entry has no file"
    if not isinstance(name, str):
        return "test_name must be a string ('' for file-level)"
    p = PurePosixPath(f)
    if p.is_absolute() or ".." in p.parts:
        return "file must be relative to the repo root"
    if p.suffix not in LANGS:
        return f"unsupported file type '{p.suffix}' (supported: {' '.join(LANGS)})"
    if name and LANGS[p.suffix][0] == "yaml":
        return ".yml files take only a file-level proof (test_name \"\")"
    if not (Path(root) / f).is_file():
        return "file does not exist under the repo root"
    return None


def _rel(f):
    return PurePosixPath(f).as_posix()


def apply_links(root, links_path, by, date, dry_run=False, audit_path=None):
    """Return (summary dict, exit code)."""
    links = read_json(links_path, "links")
    rejected_by_audit = set()
    if audit_path:
        rejected_by_audit = {r.get("scenario_id") for r in read_json(audit_path, "audit")["rows"]
                             if isinstance(r, dict) and r.get("confirmed") is False}
    idx = scenario_index(load_specs(root))
    rows = {r.key(): r for r in read_ledger(root)}
    ledger_changed = False
    run = _Run(root)
    summary = {"applied": 0, "already": 0, "skipped_audit_rejected": 0, "rejected": []}

    def reject(sid, t, why):
        t = t if isinstance(t, dict) else {}
        summary["rejected"].append({"scenario_id": sid, "file": t.get("file", ""),
                                    "test_name": t.get("test_name", ""), "why": why})

    for row in links["rows"]:
        if not isinstance(row, dict) or row.get("verdict") != "linked":
            continue
        sid = row.get("scenario_id")
        if sid in rejected_by_audit:
            summary["skipped_audit_rejected"] += 1
            continue
        tests = row.get("tests")
        if not isinstance(tests, list) or not tests:
            reject(sid, {}, "a linked row needs a non-empty tests list")
            continue
        for t in tests:
            if sid not in idx:
                reject(sid, t, f"scenario '{sid}' does not exist in the specs")
                continue
            why = _entry_problem(root, t)
            if why is None:
                rel = _rel(t["file"])
                line = t.get("line")
                line = line if isinstance(line, int) and not isinstance(line, bool) else 0
                try:
                    added, why = run.place(sid, rel, t["test_name"], line)
                except UnicodeDecodeError:
                    why = "file is not UTF-8 text"
            if why is not None:
                reject(sid, t, why)
                continue
            key = (sid, f"test:{rel}::{t['test_name']}")
            if key not in rows:
                rows[key] = LedgerRow(sid, key[1], "claimed", "-", by, date, idx[sid].hash)
                ledger_changed = added = True
            summary["applied" if added else "already"] += 1

    if not dry_run:
        for src in run.files.values():
            if src.inserts:
                _atomic_write_bytes(src.path, src.render())
        if ledger_changed:
            write_ledger(root, list(rows.values()))
    return summary, (1 if summary["rejected"] else 0)


def cmd_apply(args, out):
    if "\t" in args.by or "\n" in args.by:
        raise SpecTraceError(2, "--by must not contain tabs or newlines")
    date = args.date or datetime.date.today().isoformat()
    summary, code = apply_links(args.root, args.links, args.by, date,
                                dry_run=args.dry_run, audit_path=args.audit)
    out.write(json.dumps(summary, indent=2) + "\n")
    return code


def configure(p):
    p.add_argument("--by", required=True)
    p.add_argument("--date")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--audit")
    p.add_argument("links")
