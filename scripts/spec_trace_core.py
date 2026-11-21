"""Parser, ledger and tag-scan primitives for scripts/spec_trace.py.

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
Everything here is importable; the CLI lives in spec_trace.py.
"""
import hashlib
import os
import re
import tempfile
from dataclasses import dataclass, field
from pathlib import Path


class SpecTraceError(Exception):
    """An error with a process exit code (1 check failed, 2 bad input)."""

    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.message = message


# ---------------------------------------------------------------- specs

@dataclass
class Scenario:
    id: str
    capability: str
    requirement: str
    name: str
    text: str
    hash: str
    line: int

    def as_json(self):
        return {"id": self.id, "capability": self.capability,
                "requirement": self.requirement, "name": self.name,
                "text": self.text, "hash": self.hash, "line": self.line}


@dataclass
class Requirement:
    capability: str
    name: str
    prose: str
    line: int
    scenarios: list = field(default_factory=list)

    @property
    def key(self):
        return f"{self.capability}/{self.name}"


@dataclass
class Capability:
    name: str
    requirements: list = field(default_factory=list)  # Requirement, doc order
    scenarios: list = field(default_factory=list)  # Scenario, doc order


_HEADING = re.compile(r"^(#{1,6})\s+(.*?)\s*$")
_FENCE = re.compile(r"^\s*(`{3,}|~{3,})")


def slugify(name):
    return re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")


def normalise_text(text):
    lines = [ln.rstrip() for ln in text.split("\n")]
    out = []
    for ln in lines:
        if ln == "" and out and out[-1] == "":
            continue
        out.append(ln)
    while out and out[0] == "":
        out.pop(0)
    while out and out[-1] == "":
        out.pop()
    return "\n".join(out)


def scenario_hash(text):
    return hashlib.sha256(normalise_text(text).encode("utf-8")).hexdigest()[:12]


def _headings(lines):
    """Yield (index, level, title) for headings outside fenced code."""
    fence = None
    for i, ln in enumerate(lines):
        m = _FENCE.match(ln)
        if m:
            marker = m.group(1)
            if fence is None:
                fence = marker
            elif marker[0] == fence[0] and len(marker) >= len(fence):
                fence = None
            continue
        if fence is not None:
            continue
        h = _HEADING.match(ln)
        if h:
            yield i, len(h.group(1)), h.group(2)


def parse_spec_text(capability, text, source="spec.md"):
    """Parse one spec.md body into a Capability. Raises SpecTraceError(2)."""
    lines = text.split("\n")
    heads = list(_headings(lines))
    cap = Capability(capability)
    seen = {}
    req = None
    for n, (i, level, title) in enumerate(heads):
        end = heads[n + 1][0] if n + 1 < len(heads) else len(lines)
        if level <= 3:
            req = None
        if level == 3 and title.startswith("Requirement:"):
            name = title[len("Requirement:"):].strip()
            # prose: to first #### Scenario or next level<=3 heading
            stop = len(lines)
            for j, lv, t in heads[n + 1:]:
                if lv <= 3 or (lv == 4 and t.startswith("Scenario:")):
                    stop = j
                    break
            req = Requirement(capability, name,
                              normalise_text("\n".join(lines[i + 1:stop])), i + 1)
            cap.requirements.append(req)
        elif level == 4 and title.startswith("Scenario:"):
            name = title[len("Scenario:"):].strip()
            slug = slugify(name)
            if slug in seen:
                raise SpecTraceError(
                    2, f"{source}: duplicate scenario slug '{capability}/{slug}' "
                       f"at lines {seen[slug]} and {i + 1}")
            seen[slug] = i + 1
            body = "\n".join(lines[i:end])
            sc = Scenario(f"{capability}/{slug}", capability,
                          req.name if req else "", name,
                          normalise_text(body), scenario_hash(body), i + 1)
            cap.scenarios.append(sc)
            if req is not None:
                req.scenarios.append(sc)
            else:
                orphan = Requirement(capability, "", "", i + 1, [sc])
                cap.requirements.append(orphan)
    return cap


def specs_dir(root):
    return Path(root) / "openspec" / "specs"


def load_specs(root):
    """Return {capability: Capability} in sorted capability order."""
    base = specs_dir(root)
    if not base.is_dir():
        raise SpecTraceError(2, f"no specs directory at {base}")
    caps = {}
    for d in sorted(p for p in base.iterdir() if p.is_dir()):
        f = d / "spec.md"
        if not f.is_file():
            continue
        try:
            text = f.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as e:
            raise SpecTraceError(2, f"cannot read {f}: {e}")
        caps[d.name] = parse_spec_text(d.name, text, str(f.relative_to(root)))
    return caps


def scenario_index(caps):
    return {s.id: s for c in caps.values() for s in c.scenarios}


def build_chunks(cap, size):
    """Pack whole requirements into chunks of at most `size` scenarios.

    A requirement with more than `size` scenarios is flushed into its own
    chunks of `size` each (the last piece may be smaller) and never shares a
    chunk with a neighbour. Returns a list of lists of scenario IDs.
    """
    if size < 1:
        raise SpecTraceError(2, "--size must be at least 1")
    chunks, cur = [], []
    for req in cap.requirements:
        ids = [s.id for s in req.scenarios]
        if not ids:
            continue
        if len(ids) > size:
            if cur:
                chunks.append(cur)
                cur = []
            for k in range(0, len(ids), size):
                chunks.append(ids[k:k + size])
            continue
        if len(cur) + len(ids) > size:
            chunks.append(cur)
            cur = []
        cur = cur + ids
    if cur:
        chunks.append(cur)
    return chunks


def chunk_ids(caps, capability, chunk, size):
    """Scenario IDs of chunk N (1-based) of one capability. Raises 2."""
    if capability not in caps:
        raise SpecTraceError(2, f"unknown capability: {capability}")
    chunks = build_chunks(caps[capability], size)
    if not 1 <= chunk <= len(chunks):
        raise SpecTraceError(2, f"{capability} has {len(chunks)} chunks of size "
                                f"{size}; no chunk {chunk}")
    return chunks[chunk - 1]


# ---------------------------------------------------------------- ledger

LEDGER_COLUMNS = ("scenario_id", "proof", "status", "method", "by", "date", "hash")
STATUSES = ("claimed", "verified")
METHODS = ("critic", "mutation", "human")


@dataclass
class LedgerRow:
    scenario_id: str
    proof: str
    status: str
    method: str
    by: str
    date: str
    hash: str

    def key(self):
        return (self.scenario_id, self.proof)

    def fields(self):
        return [getattr(self, c) for c in LEDGER_COLUMNS]


def ledger_path(root):
    return Path(root) / "traceability" / "ledger.tsv"


def baseline_path(root):
    return Path(root) / "traceability" / "baseline.txt"


def read_ledger(root):
    p = ledger_path(root)
    if not p.exists():
        return []
    lines = p.read_text(encoding="utf-8").split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    if not lines:
        return []
    if tuple(lines[0].split("\t")) != LEDGER_COLUMNS:
        raise SpecTraceError(2, f"{p}: bad header line")
    rows, seen = [], set()
    for n, ln in enumerate(lines[1:], start=2):
        parts = ln.split("\t")
        if len(parts) != len(LEDGER_COLUMNS):
            raise SpecTraceError(2, f"{p}:{n}: expected {len(LEDGER_COLUMNS)} columns")
        row = LedgerRow(*parts)
        if row.key() in seen:
            raise SpecTraceError(2, f"{p}:{n}: duplicate row {row.scenario_id} {row.proof}")
        seen.add(row.key())
        rows.append(row)
    return rows


def _atomic_write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
        os.replace(tmp, path)
    except BaseException:
        if os.path.exists(tmp):
            os.unlink(tmp)
        raise


def write_ledger(root, rows):
    for r in rows:
        for v in r.fields():
            if "\t" in v or "\n" in v:
                raise SpecTraceError(2, f"ledger value contains tab/newline: {v!r}")
    rows = sorted(rows, key=LedgerRow.key)
    text = "\t".join(LEDGER_COLUMNS) + "\n"
    text += "".join("\t".join(r.fields()) + "\n" for r in rows)
    _atomic_write(ledger_path(root), text)


def read_baseline(root):
    p = baseline_path(root)
    if not p.exists():
        return set()
    out = set()
    for ln in p.read_text(encoding="utf-8").splitlines():
        ln = ln.strip()
        if ln and not ln.startswith("#"):
            out.add(ln)
    return out


def write_baseline(root, ids):
    _atomic_write(baseline_path(root), "".join(i + "\n" for i in sorted(ids)))


def proof_file(proof):
    """The repo-relative file of a `test:` proof, else None."""
    if not proof.startswith("test:"):
        return None
    return proof[len("test:"):].split("::", 1)[0]


# ---------------------------------------------------------------- tags

TAG_RE = re.compile(r"^\s*(//|#)\s*spec:\s*([a-z0-9-]+/[a-z0-9-]+)\s*$")
TAG_EXTENSIONS = (".rs", ".ts", ".js", ".py", ".sh", ".bash", ".yml")
SKIP_DIRS = frozenset({".git", ".jj", "target", "node_modules", ".venv", "venv",
                       "dist", "build", "__pycache__", ".scratch", "openspec",
                       "traceability"})


@dataclass(frozen=True)
class Tag:
    scenario_id: str
    file: str  # root-relative, forward slashes
    line: int


def match_tag(line):
    m = TAG_RE.match(line)
    return m.group(2) if m else None


def iter_tag_files(root, exclude=()):
    root = Path(root)
    skip = SKIP_DIRS | set(exclude)
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d not in skip)
        for fn in sorted(filenames):
            if fn.endswith(TAG_EXTENSIONS):
                yield Path(dirpath) / fn


def scan_tags(root, exclude=()):
    tags = []
    for f in iter_tag_files(root, exclude):
        try:
            text = f.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        rel = f.relative_to(root).as_posix()
        for n, ln in enumerate(text.splitlines(), start=1):
            sid = match_tag(ln)
            if sid:
                tags.append(Tag(sid, rel, n))
    return tags
