"""Tests for scripts/spec_trace.py: parser, chunks, ledger, tags, list/chunks.

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
"""
import importlib.util
import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr
from pathlib import Path

_SCRIPTS = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("spec_trace", _SCRIPTS / "spec_trace.py")
st = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(st)
core = sys.modules["spec_trace_core"]

SPEC_A = """\
# Alpha

## Purpose

Prose.

## Requirements

### Requirement: Play things

The system SHALL play things.

It really SHALL.

#### Scenario: Happy path (live)

- **WHEN** the user asks
- **THEN** it plays

#### Scenario: Sad path

- **WHEN** it fails
- **THEN** it says so

### Requirement: Docs

Some prose with code:

```
#### Scenario: Not a scenario
### Requirement: Not a requirement
```

#### Scenario: Real one

- **THEN** fine
"""


def run(root, *argv):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stderr(err):
        code = st.main(_with_root(argv, root), out=out)
    return code, out.getvalue(), err.getvalue()


def _with_root(argv, root):
    argv = list(argv)
    return [argv[0], "--root", str(root)] + argv[1:]


class FixtureRoot(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def spec(self, cap, text):
        d = self.root / "openspec" / "specs" / cap
        d.mkdir(parents=True, exist_ok=True)
        (d / "spec.md").write_text(text)

    def file(self, rel, text):
        p = self.root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
        return p


class SlugAndHash(unittest.TestCase):
    def test_slug_rules(self):
        self.assertEqual(core.slugify("Happy path (live)"), "happy-path-live")
        self.assertEqual(core.slugify("  --Foo__Bar 2!! "), "foo-bar-2")
        self.assertEqual(core.slugify("It's BBC's 'Radio 4'"), "it-s-bbc-s-radio-4")

    def test_hash_ignores_trailing_ws_and_blank_runs(self):
        a = "#### Scenario: X\n\n- WHEN a\n- THEN b\n"
        b = "\n#### Scenario: X   \n\n\n\n- WHEN a\t\n- THEN b\n\n\n"
        self.assertEqual(core.scenario_hash(a), core.scenario_hash(b))
        self.assertEqual(len(core.scenario_hash(a)), 12)

    def test_hash_changes_on_a_word(self):
        a = "#### Scenario: X\n- WHEN a\n- THEN b\n"
        self.assertNotEqual(core.scenario_hash(a),
                            core.scenario_hash(a.replace("THEN b", "THEN c")))


class Parsing(FixtureRoot):
    def test_ids_names_lines_and_requirements(self):
        cap = core.parse_spec_text("alpha", SPEC_A)
        self.assertEqual([s.id for s in cap.scenarios],
                         ["alpha/happy-path-live", "alpha/sad-path", "alpha/real-one"])
        s = cap.scenarios[0]
        self.assertEqual(s.requirement, "Play things")
        self.assertEqual(s.name, "Happy path (live)")
        self.assertEqual(s.line, SPEC_A.split("\n").index("#### Scenario: Happy path (live)") + 1)
        self.assertTrue(s.text.startswith("#### Scenario: Happy path (live)"))
        self.assertTrue(s.text.endswith("- **THEN** it plays"))
        self.assertNotIn("Sad path", s.text)

    def test_requirement_prose_capture(self):
        cap = core.parse_spec_text("alpha", SPEC_A)
        self.assertEqual(cap.requirements[0].prose,
                         "The system SHALL play things.\n\nIt really SHALL.")
        self.assertIn("#### Scenario: Not a scenario", cap.requirements[1].prose)

    def test_headings_in_fenced_code_are_ignored(self):
        cap = core.parse_spec_text("alpha", SPEC_A)
        names = [s.name for s in cap.scenarios]
        self.assertNotIn("Not a scenario", names)
        self.assertEqual([r.name for r in cap.requirements], ["Play things", "Docs"])
        tilde = SPEC_A.replace("```", "~~~")
        self.assertEqual(len(core.parse_spec_text("alpha", tilde).scenarios), 3)

    def test_duplicate_slug_exits_2_naming_both_lines(self):
        self.spec("dup", "### Requirement: R\n\n#### Scenario: Foo bar\nx\n\n"
                         "#### Scenario: foo-bar!\ny\n")
        code, _, err = run(self.root, "list")
        self.assertEqual(code, 2)
        self.assertIn("dup/foo-bar", err)
        self.assertIn("3", err)
        self.assertIn("6", err)

    def test_duplicate_slug_across_capabilities_is_fine(self):
        self.spec("a", "### Requirement: R\n#### Scenario: Same\nx\n")
        self.spec("b", "### Requirement: R\n#### Scenario: Same\nx\n")
        self.assertEqual(run(self.root, "list")[0], 0)


def _big_spec(sizes):
    """One requirement per entry, each with that many scenarios."""
    parts = []
    for r, n in enumerate(sizes):
        parts.append(f"### Requirement: R{r}\n\nprose {r}\n")
        for s in range(n):
            parts.append(f"#### Scenario: r{r} s{s}\nbody\n")
    return "\n".join(parts)


class Chunks(FixtureRoot):
    def _chunks(self, *argv):
        code, out, err = run(self.root, "chunks", *argv)
        self.assertEqual(code, 0, err)
        return json.loads(out)

    def test_packs_whole_requirements(self):
        self.spec("cap", _big_spec([3, 3, 2]))
        c = self._chunks("--size", "5")
        self.assertEqual([len(x["scenario_ids"]) for x in c], [3, 5])
        self.assertEqual([x["chunk"] for x in c], [1, 2])
        self.assertEqual(c[0]["scenario_ids"], ["cap/r0-s0", "cap/r0-s1", "cap/r0-s2"])
        self.assertEqual(c[0]["size"], 5)

    def test_oversize_requirement_split_every_k(self):
        self.spec("cap", _big_spec([1, 7, 1]))
        c = self._chunks("--size", "3")
        self.assertEqual([x["scenario_ids"] for x in c], [
            ["cap/r0-s0"],
            ["cap/r1-s0", "cap/r1-s1", "cap/r1-s2"],
            ["cap/r1-s3", "cap/r1-s4", "cap/r1-s5"],
            ["cap/r1-s6"],
            ["cap/r2-s0"],
        ])

    def test_never_across_capabilities_and_deterministic(self):
        self.spec("a", _big_spec([1]))
        self.spec("b", _big_spec([1]))
        c = self._chunks()
        self.assertEqual([(x["capability"], x["chunk"]) for x in c], [("a", 1), ("b", 1)])
        self.assertEqual(c, self._chunks())
        self.assertEqual(self._chunks("--capability", "b"), c[1:])


class ListCommand(FixtureRoot):
    def setUp(self):
        super().setUp()
        self.spec("alpha", SPEC_A)
        self.spec("beta", _big_spec([2, 2]))

    def _list(self, *argv):
        code, out, err = run(self.root, "list", *argv)
        self.assertEqual(code, 0, err)
        return json.loads(out)

    def test_list_shape_and_requirements_subset(self):
        d = self._list("--ids", "alpha/sad-path")
        self.assertEqual(len(d["scenarios"]), 1)
        s = d["scenarios"][0]
        self.assertEqual(set(s), {"id", "capability", "requirement", "name", "text", "hash", "line"})
        self.assertEqual(d["requirements"],
                         {"alpha/Play things": "The system SHALL play things.\n\nIt really SHALL."})

    def test_list_chunk(self):
        d = self._list("--capability", "beta", "--chunk", "2", "--size", "2")
        self.assertEqual([s["id"] for s in d["scenarios"]], ["beta/r1-s0", "beta/r1-s1"])
        self.assertEqual(list(d["requirements"]), ["beta/R1"])

    def test_list_chunk_needs_one_capability(self):
        self.assertEqual(run(self.root, "list", "--chunk", "1")[0], 2)

    def test_unknown_id_exits_2(self):
        self.assertEqual(run(self.root, "list", "--ids", "alpha/nope")[0], 2)


class Ledger(FixtureRoot):
    def test_round_trip_and_sort_order(self):
        rows = [core.LedgerRow("b/x", "test:a.py::t", "claimed", "-", "haiku", "2026-11-21", "h1"),
                core.LedgerRow("a/y", "test:z.py::", "verified", "critic", "maz", "2026-11-21", "h2"),
                core.LedgerRow("a/y", "manual:m", "claimed", "-", "maz", "2026-11-21", "h2")]
        core.write_ledger(self.root, rows)
        raw = core.ledger_path(self.root).read_bytes()
        self.assertNotIn(b"\r", raw)
        lines = raw.decode().splitlines()
        self.assertEqual(lines[0], "scenario_id\tproof\tstatus\tmethod\tby\tdate\thash")
        self.assertEqual([ln.split("\t")[:2] for ln in lines[1:]],
                         [["a/y", "manual:m"], ["a/y", "test:z.py::"], ["b/x", "test:a.py::t"]])
        self.assertEqual(sorted(core.read_ledger(self.root), key=core.LedgerRow.key),
                         sorted(rows, key=core.LedgerRow.key))
        self.assertEqual(list(core.ledger_path(self.root).parent.iterdir()),
                         [core.ledger_path(self.root)])  # no temp file left

    def test_missing_ledger_and_baseline_are_empty(self):
        self.assertEqual(core.read_ledger(self.root), [])
        self.assertEqual(core.read_baseline(self.root), set())


class Tags(FixtureRoot):
    def test_tag_regex(self):
        m = core.match_tag
        self.assertEqual(m("// spec: a/b"), "a/b")
        self.assertEqual(m("    # spec: live-radio/play-x  "), "live-radio/play-x")
        self.assertIsNone(m("// spec: only a RESOLVED follow-up"))
        self.assertIsNone(m("    spec: &ArmPickerSpec,"))
        self.assertIsNone(m("// spec: A/b"))

    def test_walk_exclusions_and_extensions(self):
        for d in [".git", ".jj", "target", "node_modules", ".venv", "venv", "dist",
                  "build", "__pycache__", ".scratch", "openspec", "traceability", "extra"]:
            self.file(f"{d}/x.rs", "// spec: a/skipped\n")
        self.file("crates/x/deep/t.rs", "fn a() {}\n// spec: a/rs\n")
        for ext in ["ts", "js", "py", "sh", "bash", "yml"]:
            c = "//" if ext in ("ts", "js") else "#"
            self.file(f"src/f.{ext}", f"{c} spec: a/{ext}\n")
        self.file("src/f.md", "# spec: a/md\n")
        tags = core.scan_tags(self.root, exclude=["extra"])
        self.assertEqual(sorted(t.scenario_id for t in tags),
                         ["a/bash", "a/js", "a/py", "a/rs", "a/sh", "a/ts", "a/yml"])
        rs = [t for t in tags if t.scenario_id == "a/rs"][0]
        self.assertEqual((rs.file, rs.line), ("crates/x/deep/t.rs", 2))
        self.assertIn("a/skipped", [t.scenario_id for t in core.scan_tags(self.root)])


class RealTreeSmoke(unittest.TestCase):
    """Loose facts only: the real specs parse and chunk sanely."""

    def test_real_tree_list_and_chunks(self):
        root = st.DEFAULT_ROOT
        code, out, err = run(root, "list")
        self.assertEqual(code, 0, err)
        scen = json.loads(out)["scenarios"]
        self.assertEqual(len({s["capability"] for s in scen}), 49)
        self.assertGreater(len(scen), 1500)
        ids = [s["id"] for s in scen]
        self.assertEqual(len(ids), len(set(ids)))
        code, out, err = run(root, "chunks")
        self.assertEqual(code, 0, err)
        chunks = json.loads(out)
        cap_of = {s["id"]: s["capability"] for s in scen}
        for c in chunks:
            self.assertLessEqual(len(c["scenario_ids"]), 25)
            self.assertEqual({cap_of[i] for i in c["scenario_ids"]}, {c["capability"]})
        self.assertEqual(sorted(i for c in chunks for i in c["scenario_ids"]), sorted(ids))


if __name__ == "__main__":
    unittest.main()
