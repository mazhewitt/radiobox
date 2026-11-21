"""Tests for scripts/spec_trace.py validate-rows (unit 2).

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
"""
import json
import unittest

from scripts.tests.test_spec_trace import FixtureRoot, run

SPEC = """\
### Requirement: R

#### Scenario: One
- THEN one

#### Scenario: Two
- THEN two

#### Scenario: Three
- THEN three
"""

IDS = ["cap/one", "cap/two", "cap/three"]


def link_row(sid, verdict="linked", **kw):
    row = {"scenario_id": sid, "verdict": verdict,
           "tests": [] if verdict == "none" else
           [{"file": "src/t.rs", "test_name": "t", "line": 3}],
           "reason": "because"}
    if verdict == "partial":
        row["unproven"] = "the rest"
    row.update(kw)
    return row


def audit_row(sid, confirmed=True, **kw):
    row = {"scenario_id": sid, "confirmed": confirmed, "reason": "checked"}
    if not confirmed:
        row["revised_verdict"] = "none"
    row.update(kw)
    return row


def classify_row(sid, cls="test-gap", **kw):
    row = {"scenario_id": sid, "class": cls, "grade": "minor",
           "code": [{"file": "src/t.rs", "line": 1}], "reason": "r"}
    if cls == "test-gap":
        row["test_surface"] = "cargo test"
    if cls == "out-trade":
        row.update(spec_says="a", code_does="b")
    if cls == "in-flight":
        row["change"] = "some-change"
        row["code"] = []
    if cls == "offline-unverifiable":
        row["code"] = []
    row.update(kw)
    return row


def verdict_row(sid, verdict="defect", **kw):
    row = {"scenario_id": sid, "verdict": verdict, "grade": "major",
           "evidence": [{"kind": "code", "ref": "src/t.rs:1", "note": "n"}],
           "reasoning": "so"}
    if verdict == "defect":
        row["defect_summary"] = "broken"
    if verdict == "spec-wrong":
        row["proposed_spec_text"] = "#### Scenario: One\n- THEN other"
    if verdict == "unsure":
        row["question"] = "which?"
        row["evidence"] = []
    row.update(kw)
    return row


class RowsBase(FixtureRoot):
    def setUp(self):
        super().setUp()
        self.spec("cap", SPEC)
        self.file("src/t.rs", "fn main() {}\n")
        (self.root / "openspec" / "changes" / "some-change").mkdir(parents=True)
        (self.root / "openspec" / "changes" / "archive").mkdir(parents=True)

    def doc(self, name, rows, capability="cap", chunk=1):
        p = self.root / "run" / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps({"capability": capability, "chunk": chunk, "rows": rows}))
        return str(p)

    def validate(self, stage, path, *extra, chunk="1"):
        return run(self.root, "validate-rows", "--stage", stage, "--capability", "cap",
                   "--chunk", chunk, *extra, path)

    def assert_ok(self, result):
        code, out, err = result
        self.assertEqual(code, 0, err)
        self.assertEqual(err, "")
        self.assertEqual(len(out.strip().splitlines()), 1)
        self.assertIn("OK", out)

    def assert_problem(self, result, *fragments):
        code, out, err = result
        self.assertEqual(code, 1, f"stdout={out!r} stderr={err!r}")
        lines = err.strip().splitlines()
        hits = [ln for ln in lines if all(f in ln for f in fragments)]
        self.assertTrue(hits, f"no stderr line containing {fragments}: {lines}")
        return lines


class LinkStage(RowsBase):
    def links(self, rows):
        return self.doc("links.json", rows)

    def test_valid_file_passes(self):
        f = self.links([link_row("cap/one"), link_row("cap/two", "partial"),
                        link_row("cap/three", "none")])
        self.assert_ok(self.validate("link", f))

    def test_file_level_test_name_empty_is_allowed(self):
        rows = [link_row(i) for i in IDS]
        rows[0]["tests"][0]["test_name"] = ""
        self.assert_ok(self.validate("link", self.links(rows)))

    def test_missing_id(self):
        f = self.links([link_row("cap/one"), link_row("cap/two")])
        self.assert_problem(self.validate("link", f), "cap/three", "missing")

    def test_unexpected_id(self):
        f = self.links([link_row(i) for i in IDS] + [link_row("cap/four")])
        self.assert_problem(self.validate("link", f), "cap/four", "unexpected")

    def test_duplicate_id(self):
        f = self.links([link_row(i) for i in IDS] + [link_row("cap/two")])
        self.assert_problem(self.validate("link", f), "cap/two", "duplicate")

    def test_partial_without_unproven(self):
        rows = [link_row(i) for i in IDS]
        rows[1] = link_row("cap/two", "partial", unproven="  ")
        self.assert_problem(self.validate("link", self.links(rows)), "cap/two", "unproven")

    def test_none_with_tests(self):
        rows = [link_row(i) for i in IDS]
        rows[2] = link_row("cap/three", "none",
                           tests=[{"file": "src/t.rs", "test_name": "t", "line": 1}])
        self.assert_problem(self.validate("link", self.links(rows)), "cap/three", "tests")

    def test_linked_with_empty_tests(self):
        rows = [link_row(i) for i in IDS]
        rows[0]["tests"] = []
        self.assert_problem(self.validate("link", self.links(rows)), "cap/one", "tests")

    def test_bad_verdict_enum(self):
        rows = [link_row(i) for i in IDS]
        rows[0]["verdict"] = "maybe"
        self.assert_problem(self.validate("link", self.links(rows)), "cap/one", "verdict",
                            "maybe")

    def test_cited_file_missing(self):
        rows = [link_row(i) for i in IDS]
        rows[0]["tests"][0]["file"] = "src/nope.rs"
        self.assert_problem(self.validate("link", self.links(rows)), "cap/one",
                            "src/nope.rs")

    def test_bad_line(self):
        rows = [link_row(i) for i in IDS]
        rows[0]["tests"][0]["line"] = -1
        rows[1]["tests"][0]["line"] = "3"
        lines = self.assert_problem(self.validate("link", self.links(rows)), "cap/one", "line")
        self.assertTrue(any("cap/two" in ln and "line" in ln for ln in lines), lines)

    def test_empty_reason(self):
        rows = [link_row(i) for i in IDS]
        rows[0]["reason"] = " "
        self.assert_problem(self.validate("link", self.links(rows)), "cap/one", "reason")

    def test_row_without_id_named_by_index(self):
        rows = [link_row(i) for i in IDS] + [{"verdict": "none", "tests": [], "reason": "x"}]
        self.assert_problem(self.validate("link", self.links(rows)), "row 3", "scenario_id")

    def test_capability_and_chunk_mismatch(self):
        f = self.doc("links.json", [link_row(i) for i in IDS], capability="other", chunk=2)
        lines = self.assert_problem(self.validate("link", f), "capability", "other")
        self.assertTrue(any("chunk" in ln for ln in lines), lines)

    def test_several_problems_reported_together(self):
        rows = [link_row("cap/one", "maybe"), link_row("cap/two", "partial", unproven=""),
                link_row("cap/two")]
        lines = self.assert_problem(self.validate("link", self.links(rows)), "cap/three",
                                    "missing")
        self.assertGreaterEqual(len(lines), 4, lines)
        self.assertTrue(any("maybe" in ln for ln in lines), lines)
        self.assertTrue(any("unproven" in ln for ln in lines), lines)
        self.assertTrue(any("duplicate" in ln for ln in lines), lines)

    def test_non_json_input_exits_2(self):
        p = self.root / "bad.json"
        p.write_text("{nope")
        code, _, err = self.validate("link", str(p))
        self.assertEqual(code, 2, err)

    def test_unreadable_input_exits_2(self):
        code, _, err = self.validate("link", str(self.root / "absent.json"))
        self.assertEqual(code, 2, err)

    def test_unknown_chunk_exits_2(self):
        f = self.links([link_row(i) for i in IDS])
        code, _, err = self.validate("link", f, chunk="9")
        self.assertEqual(code, 2, err)


class AuditStage(RowsBase):
    def setUp(self):
        super().setUp()
        self.links = self.doc("links.json", [link_row("cap/one"), link_row("cap/two"),
                                             link_row("cap/three", "none")])

    def test_valid_subset_passes(self):
        f = self.doc("audit.json", [audit_row("cap/one"), audit_row("cap/two", False)])
        self.assert_ok(self.validate("audit", f, "--links", self.links))

    def test_row_for_unlinked_scenario_is_unexpected(self):
        f = self.doc("audit.json", [audit_row("cap/three")])
        self.assert_problem(self.validate("audit", f, "--links", self.links), "cap/three",
                            "unexpected")

    def test_unconfirmed_without_revised_verdict(self):
        row = audit_row("cap/one", False)
        del row["revised_verdict"]
        f = self.doc("audit.json", [row])
        self.assert_problem(self.validate("audit", f, "--links", self.links), "cap/one",
                            "revised_verdict")

    def test_confirmed_must_be_boolean(self):
        f = self.doc("audit.json", [audit_row("cap/one", confirmed="yes")])
        self.assert_problem(self.validate("audit", f, "--links", self.links), "cap/one",
                            "confirmed")

    def test_needs_links(self):
        f = self.doc("audit.json", [])
        code, _, err = self.validate("audit", f)
        self.assertEqual(code, 2, err)


class ClassifyStage(RowsBase):
    def setUp(self):
        super().setUp()
        self.links = self.doc("links.json", [link_row("cap/one"), link_row("cap/two"),
                                             link_row("cap/three", "none")])
        self.audit = self.doc("audit.json", [audit_row("cap/one"),
                                             audit_row("cap/two", False)])

    def classify(self, rows, with_audit=True):
        f = self.doc("classify.json", rows)
        extra = ["--links", self.links] + (["--audit", self.audit] if with_audit else [])
        return self.validate("classify", f, *extra)

    def test_expected_set_without_audit(self):
        self.assert_ok(self.classify([classify_row("cap/three")], with_audit=False))
        self.assert_problem(self.classify([classify_row("cap/three"), classify_row("cap/two")],
                                          with_audit=False), "cap/two", "unexpected")

    def test_expected_set_with_audit(self):
        self.assert_ok(self.classify([classify_row("cap/three"),
                                      classify_row("cap/two", "out-trade")]))
        self.assert_problem(self.classify([classify_row("cap/three")]), "cap/two", "missing")

    def test_out_trade_needs_spec_says_and_code_does(self):
        r = classify_row("cap/three", "out-trade")
        del r["spec_says"]
        r["code_does"] = ""
        lines = self.assert_problem(self.classify([r], with_audit=False), "cap/three",
                                    "spec_says")
        self.assertTrue(any("code_does" in ln for ln in lines), lines)

    def test_in_flight_change_must_exist(self):
        r = classify_row("cap/three", "in-flight", change="no-such-change")
        self.assert_problem(self.classify([r], with_audit=False), "cap/three", "change",
                            "no-such-change")

    def test_in_flight_change_must_not_be_archive(self):
        r = classify_row("cap/three", "in-flight", change="archive")
        self.assert_problem(self.classify([r], with_audit=False), "cap/three", "change",
                            "archive")

    def test_in_flight_with_real_change_passes(self):
        self.assert_ok(self.classify([classify_row("cap/three", "in-flight")],
                                     with_audit=False))

    def test_test_gap_needs_test_surface(self):
        r = classify_row("cap/three")
        del r["test_surface"]
        self.assert_problem(self.classify([r], with_audit=False), "cap/three",
                            "test_surface")

    def test_test_gap_needs_code(self):
        r = classify_row("cap/three", code=[])
        self.assert_problem(self.classify([r], with_audit=False), "cap/three", "code")

    def test_code_file_must_exist(self):
        r = classify_row("cap/three", code=[{"file": "src/gone.rs", "line": 2}])
        self.assert_problem(self.classify([r], with_audit=False), "cap/three", "src/gone.rs")

    def test_bad_class_and_grade(self):
        r = classify_row("cap/three", **{"class": "other", "grade": "huge"})
        lines = self.assert_problem(self.classify([r], with_audit=False), "cap/three",
                                    "class")
        self.assertTrue(any("grade" in ln and "huge" in ln for ln in lines), lines)


class VerdictsStage(RowsBase):
    def setUp(self):
        super().setUp()
        self.cls = self.doc("classify.json", [
            classify_row("cap/one", "out-trade"), classify_row("cap/two", "out-trade"),
            classify_row("cap/three")])

    def verdicts(self, rows):
        return self.validate("verdicts", self.doc("verdicts.json", rows),
                             "--classify", self.cls)

    def test_valid_file_passes(self):
        self.assert_ok(self.verdicts([verdict_row("cap/one"),
                                      verdict_row("cap/two", "unsure")]))

    def test_expected_set_is_out_trades(self):
        lines = self.assert_problem(
            self.verdicts([verdict_row("cap/one"), verdict_row("cap/three")]),
            "cap/three", "unexpected")
        self.assertTrue(any("cap/two" in ln and "missing" in ln for ln in lines), lines)

    def test_defect_needs_summary(self):
        r = verdict_row("cap/one")
        del r["defect_summary"]
        self.assert_problem(self.verdicts([r, verdict_row("cap/two", "unsure")]),
                            "cap/one", "defect_summary")

    def test_spec_wrong_needs_proposed_text(self):
        r = verdict_row("cap/one", "spec-wrong", proposed_spec_text="")
        self.assert_problem(self.verdicts([r, verdict_row("cap/two", "unsure")]),
                            "cap/one", "proposed_spec_text")

    def test_unsure_needs_question(self):
        r = verdict_row("cap/two", "unsure")
        del r["question"]
        self.assert_problem(self.verdicts([verdict_row("cap/one"), r]), "cap/two",
                            "question")

    def test_defect_and_spec_wrong_need_evidence(self):
        a = verdict_row("cap/one", evidence=[])
        b = verdict_row("cap/two", "spec-wrong", evidence=[])
        lines = self.assert_problem(self.verdicts([a, b]), "cap/one", "evidence")
        self.assertTrue(any("cap/two" in ln and "evidence" in ln for ln in lines), lines)

    def test_evidence_kind_enum(self):
        r = verdict_row("cap/one", evidence=[{"kind": "vibes", "ref": "x", "note": "n"}])
        self.assert_problem(self.verdicts([r, verdict_row("cap/two", "unsure")]),
                            "cap/one", "kind", "vibes")

    def test_refutation_accepted_and_stance_checked(self):
        good = verdict_row("cap/one", refutation={"stance": "agrees", "confident": True,
                                                  "argument": "tried X"})
        self.assert_ok(self.verdicts([good, verdict_row("cap/two", "unsure")]))
        bad = verdict_row("cap/one", refutation={"stance": "meh", "confident": True,
                                                 "argument": "tried X"})
        self.assert_problem(self.verdicts([bad, verdict_row("cap/two", "unsure")]),
                            "cap/one", "stance", "meh")

    def test_needs_classify(self):
        code, _, err = self.validate("verdicts", self.doc("v.json", []))
        self.assertEqual(code, 2, err)


if __name__ == "__main__":
    unittest.main()
