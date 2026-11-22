"""Tests for scripts/spec_trace.py: scan, --gate, baseline, add, promote.

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
"""
from pathlib import Path
import json
import unittest

from scripts.tests.test_spec_trace import FixtureRoot, core, run

SPEC = """\
### Requirement: R

#### Scenario: One
- THEN one

#### Scenario: Two
- THEN two

#### Scenario: Three
- THEN three
"""


class ScanBase(FixtureRoot):
    def setUp(self):
        super().setUp()
        self.spec("cap", SPEC)
        cap = core.parse_spec_text("cap", SPEC)
        self.h = {s.id: s.hash for s in cap.scenarios}

    def row(self, sid, proof, status="claimed", method="-", hash=None):
        return core.LedgerRow(sid, proof, status, method, "t", "2026-11-21",
                              hash if hash is not None else self.h.get(sid, "000000000000"))

    def ledger(self, *rows):
        core.write_ledger(self.root, list(rows))

    def baseline(self, *ids):
        core.write_baseline(self.root, ids)

    def scan(self, *argv):
        code, out, err = run(self.root, "scan", "--json", *argv)
        return code, json.loads(out) if out else None, err

    def clean(self):
        """A fully green tree: one tagged+verified, one claimed manual, one baselined."""
        self.file("t/a_test.py", "# spec: cap/one\ndef test_a(): pass\n")
        self.ledger(self.row("cap/one", "test:t/a_test.py::test_a", "verified", "critic"),
                    self.row("cap/two", "manual:check"))
        self.baseline("cap/three")


class ScanCategories(ScanBase):
    def test_status_counts(self):
        self.clean()
        self.ledger(self.row("cap/one", "test:t/a_test.py::test_a", "verified", "critic"),
                    self.row("cap/two", "manual:check", "verified", "human", hash="stale0000000"))
        _, r, _ = self.scan()
        self.assertEqual(r["total"], {"scenarios": 3, "verified": 1, "claimed": 1, "unlinked": 1})
        self.assertEqual(r["capabilities"]["cap"], r["total"])
        self.assertEqual(r["unlinked"], ["cap/three"])

    def test_suspect(self):
        self.ledger(self.row("cap/two", "manual:m", hash="stale0000000"))
        _, r, _ = self.scan()
        self.assertEqual([(x["scenario_id"], x["current_hash"]) for x in r["suspect"]],
                         [("cap/two", self.h["cap/two"])])

    def test_dangling_tag(self):
        self.file("t/x.rs", "// spec: cap/gone\n")
        _, r, _ = self.scan()
        self.assertEqual(r["dangling_tags"], [{"scenario_id": "cap/gone", "file": "t/x.rs", "line": 1}])
        self.assertEqual(r["untracked_tags"], [])

    def test_orphan_row_missing_scenario(self):
        self.ledger(self.row("cap/gone", "manual:m"))
        _, r, _ = self.scan()
        self.assertEqual([(x["scenario_id"], x["why"]) for x in r["orphan_rows"]],
                         [("cap/gone", "scenario does not exist")])

    def test_orphan_row_file_without_tag_or_missing(self):
        self.file("t/a_test.py", "# spec: cap/two\n")
        self.ledger(self.row("cap/one", "test:t/a_test.py::test_a"),
                    self.row("cap/two", "test:t/a_test.py::"),
                    self.row("cap/three", "test:t/nope.py::x"))
        _, r, _ = self.scan()
        self.assertEqual(sorted((x["scenario_id"], x["why"]) for x in r["orphan_rows"]),
                         [("cap/one", "file carries no tag for the scenario"),
                          ("cap/three", "file is missing")])

    def test_untracked_tag(self):
        self.file("t/a_test.py", "# spec: cap/one\n")
        self.file("t/b_test.py", "# spec: cap/one\n")
        self.ledger(self.row("cap/one", "test:t/a_test.py::test_a"))
        _, r, _ = self.scan()
        self.assertEqual(r["untracked_tags"], [{"scenario_id": "cap/one", "file": "t/b_test.py", "line": 1}])

    def test_text_output(self):
        self.clean()
        code, out, _ = run(self.root, "scan")
        self.assertEqual(code, 0)
        self.assertIn("TOTAL", out)


class Gate(ScanBase):
    def assertGateFails(self, category):
        code, _, err = self.scan("--gate")
        self.assertGate(code, category, err)

    def assertGate(self, code, category, err):
        self.assertEqual(code, 1, err)
        self.assertIn(f"gate: {category}:", err)

    def test_green_gate(self):
        self.clean()
        code, _, err = self.scan("--gate")
        self.assertEqual(code, 0, err)
        self.assertEqual(err, "")

    def test_unlinked_not_in_baseline(self):
        self.clean()
        self.baseline()
        code, _, err = self.scan("--gate")
        self.assertGate(code, "unlinked_not_in_baseline", err)
        self.assertIn("cap/three", err)

    def test_red_gate_says_how_to_fix_each_category(self):
        # A red gate must tell whoever hit it what to do, once per category.
        self.clean()
        self.baseline()
        code, _, err = self.scan("--gate")
        self.assertEqual(code, 1, err)
        self.assertEqual(err.count("fix: unlinked_not_in_baseline:"), 1, err)
        self.assertIn("--update-baseline --accept-new", err)
        self.assertIn("spec_trace.py apply", err)

        self.baseline("cap/three", "cap/two")
        code, _, err = self.scan("--gate")
        self.assertIn("fix: baseline_linked:", err)
        self.assertIn("--update-baseline", err)
        self.assertNotIn("fix: unlinked_not_in_baseline:", err)

    def test_green_gate_prints_no_fix_lines(self):
        self.clean()
        code, _, err = self.scan("--gate")
        self.assertEqual(code, 0, err)
        self.assertNotIn("fix:", err)

    def test_every_gate_category_has_a_fix_hint(self):
        from scripts.tests.test_spec_trace import run as _run  # noqa: F401  (module import check)
        import importlib.util
        spec = importlib.util.spec_from_file_location(
            "spec_trace_cli_under_test", Path(__file__).parent.parent / "spec_trace.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        self.assertEqual(set(mod.GATE_HINTS), set(mod.GATE_KEYS))
        for hint in mod.GATE_HINTS.values():
            self.assertTrue(hint.strip())

    def test_baseline_entry_linked(self):
        self.clean()
        self.baseline("cap/three", "cap/two")
        code, _, err = self.scan("--gate")
        self.assertGate(code, "baseline_linked", err)

    def test_baseline_entry_missing_scenario(self):
        self.clean()
        self.baseline("cap/three", "cap/gone")
        code, _, err = self.scan("--gate")
        self.assertGate(code, "baseline_missing", err)

    def test_suspect_fails(self):
        self.clean()
        self.ledger(self.row("cap/one", "test:t/a_test.py::test_a", "verified", "critic"),
                    self.row("cap/two", "manual:check", hash="stale0000000"))
        self.assertGateFails("suspect")

    def test_dangling_fails(self):
        self.clean()
        self.file("t/x.rs", "// spec: cap/gone\n")
        self.assertGateFails("dangling_tags")

    def test_orphan_fails(self):
        self.clean()
        self.ledger(self.row("cap/one", "test:t/a_test.py::test_a", "verified", "critic"),
                    self.row("cap/two", "manual:check"), self.row("cap/gone", "manual:x"))
        self.assertGateFails("orphan_rows")

    def test_untracked_fails(self):
        self.clean()
        self.file("t/b_test.py", "# spec: cap/two\n")
        self.assertGateFails("untracked_tags")


class UpdateBaseline(ScanBase):
    def test_refuses_to_add_without_accept_new(self):
        self.baseline("cap/one")
        code, _, err = run(self.root, "scan", "--update-baseline")
        self.assertEqual(code, 1)
        self.assertIn("cap/two", err)
        self.assertEqual(core.read_baseline(self.root), {"cap/one"})

    def test_accept_new_adds(self):
        code, _, _ = run(self.root, "scan", "--update-baseline", "--accept-new")
        self.assertEqual(code, 0)
        self.assertEqual(core.baseline_path(self.root).read_text(),
                         "cap/one\ncap/three\ncap/two\n")

    def test_removing_needs_no_flag(self):
        self.baseline("cap/one", "cap/two", "cap/three", "cap/gone")
        self.ledger(self.row("cap/one", "manual:m"))
        code, _, err = run(self.root, "scan", "--update-baseline")
        self.assertEqual(code, 0, err)
        self.assertEqual(core.read_baseline(self.root), {"cap/two", "cap/three"})


class Add(ScanBase):
    def test_add_and_replace(self):
        code, _, err = run(self.root, "add", "--proof", "verify-pi:S9", "--status", "claimed",
                           "--by", "maz", "--date", "2026-01-02", "cap/one", "cap/two")
        self.assertEqual(code, 0, err)
        rows = core.read_ledger(self.root)
        self.assertEqual([(r.scenario_id, r.status, r.method, r.hash) for r in rows],
                         [("cap/one", "claimed", "-", self.h["cap/one"]),
                          ("cap/two", "claimed", "-", self.h["cap/two"])])
        run(self.root, "add", "--proof", "verify-pi:S9", "--status", "verified",
            "--method", "human", "--by", "maz", "cap/one")
        rows = core.read_ledger(self.root)
        self.assertEqual(len(rows), 2)
        self.assertEqual((rows[0].status, rows[0].method), ("verified", "human"))

    def test_add_rejects_unknown_id_and_test_proofs(self):
        self.assertEqual(run(self.root, "add", "--proof", "manual:x", "--status", "claimed",
                             "--by", "m", "cap/nope")[0], 2)
        self.assertEqual(run(self.root, "add", "--proof", "test:a.py::t", "--status", "claimed",
                             "--by", "m", "cap/one")[0], 2)
        self.assertFalse(core.ledger_path(self.root).exists())


class Promote(ScanBase):
    def setUp(self):
        super().setUp()
        self.ledger(self.row("cap/one", "test:a.py::t"),
                    self.row("cap/one", "manual:m", hash="stale0000000"),
                    self.row("cap/two", "manual:m"))

    def rows(self):
        return {(r.scenario_id, r.proof): r for r in core.read_ledger(self.root)}

    def test_promote_ids_all_rows_and_refresh_hash(self):
        code, _, err = run(self.root, "promote", "--method", "critic", "--by", "sonnet",
                           "--date", "2026-02-03", "cap/one")
        self.assertEqual(code, 0, err)
        r = self.rows()
        for p in ("test:a.py::t", "manual:m"):
            x = r[("cap/one", p)]
            self.assertEqual((x.status, x.method, x.by, x.date, x.hash),
                             ("verified", "critic", "sonnet", "2026-02-03", self.h["cap/one"]))
        self.assertEqual(r[("cap/two", "manual:m")].status, "claimed")

    def test_promote_one_proof(self):
        run(self.root, "promote", "--method", "human", "--by", "maz", "--proof", "manual:m", "cap/one")
        r = self.rows()
        self.assertEqual(r[("cap/one", "manual:m")].status, "verified")
        self.assertEqual(r[("cap/one", "test:a.py::t")].status, "claimed")

    def test_promote_from_audit(self):
        audit = self.file("audit.json", json.dumps({"capability": "cap", "chunk": 1, "rows": [
            {"scenario_id": "cap/two", "confirmed": True},
            {"scenario_id": "cap/one", "confirmed": False}]}))
        code, _, err = run(self.root, "promote", "--method", "mutation", "--by", "h", "--from", str(audit))
        self.assertEqual(code, 0, err)
        r = self.rows()
        self.assertEqual(r[("cap/two", "manual:m")].status, "verified")
        self.assertEqual(r[("cap/one", "manual:m")].status, "claimed")

    def test_no_row_is_error_and_nothing_written(self):
        before = core.ledger_path(self.root).read_bytes()
        code, _, err = run(self.root, "promote", "--method", "critic", "--by", "s", "cap/one", "cap/three")
        self.assertEqual(code, 1)
        self.assertIn("cap/three", err)
        self.assertEqual(core.ledger_path(self.root).read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
