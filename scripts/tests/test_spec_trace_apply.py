"""Tests for scripts/spec_trace.py apply (unit 2).

Contract: .scratch/spec-traceability/03-spec-trace-tool-interface.md.
"""
import json
import os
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

RUST = """\
fn helper() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays() {
        helper();
    }

    #[tokio::test]
    async fn streams() {}

    pub fn generic<T>() {}
}
"""

PY = """\
import pytest


def test_plain():
    pass


@pytest.mark.slow
@pytest.mark.other
def test_decorated():
    pass


class TestThing:
    @pytest.fixture
    def fx(self):
        pass

    async def test_method(self):
        pass
"""

TS = """\
import { describe, it, test } from 'vitest';

describe('outer', () => {
  it('single quoted', () => {});
  describe('inner', () => {
    test("double quoted", () => {});
    it.only(`backtick name`, () => {});
  });
});
"""

SH = """\
#!/usr/bin/env bash
# Leading comment.
# More comment.

set -euo pipefail

test_fn() {
  :
}

function other_fn {
  :
}
"""

DUP = """\
class TestA:
    def test_dup(self):
        pass


class TestB:
    def test_dup(self):
        pass
"""


def entry(file, name, line=0):
    return {"file": file, "test_name": name, "line": line}


def linked(sid, *tests, verdict="linked"):
    return {"scenario_id": sid, "verdict": verdict, "tests": list(tests), "reason": "r"}


class ApplyBase(FixtureRoot):
    def setUp(self):
        super().setUp()
        self.spec("cap", SPEC)
        self.h = {s.id: s.hash for s in core.parse_spec_text("cap", SPEC).scenarios}
        self.file("src/lib.rs", RUST)
        self.file("tests/test_x.py", PY)
        self.file("web/x.test.ts", TS)
        self.file("scripts/t.sh", SH)
        self.file("tests/test_dup.py", DUP)

    def links(self, *rows, name="links.json"):
        p = self.root / "run" / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps({"capability": "cap", "chunk": 1, "rows": list(rows)}))
        return str(p)

    def apply(self, *argv):
        code, out, err = run(self.root, "apply", "--by", "tester", "--date", "2026-11-21",
                             *argv)
        summary = json.loads(out) if out.strip() else None
        return code, summary, err

    def read(self, rel):
        return (self.root / rel).read_text()

    def ledger(self):
        return {(r.scenario_id, r.proof): r for r in core.read_ledger(self.root)}

    def snapshot(self):
        out = {}
        for dp, _, fns in os.walk(self.root):
            for fn in fns:
                p = os.path.join(dp, fn)
                with open(p, "rb") as f:
                    out[p] = f.read()
        return out


class RustPlacement(ApplyBase):
    def test_test_attribute(self):
        code, s, err = self.apply(self.links(linked("cap/one", entry("src/lib.rs", "plays", 8))))
        self.assertEqual(code, 0, err)
        self.assertEqual(s["applied"], 1)
        self.assertIn("    // spec: cap/one\n    #[test]\n    fn plays() {", self.read("src/lib.rs"))
        r = self.ledger()[("cap/one", "test:src/lib.rs::plays")]
        self.assertEqual((r.status, r.method, r.by, r.date, r.hash),
                         ("claimed", "-", "tester", "2026-11-21", self.h["cap/one"]))

    def test_tokio_test_async_fn(self):
        code, s, err = self.apply(self.links(linked("cap/two", entry("src/lib.rs", "streams"))))
        self.assertEqual(code, 0, err)
        self.assertIn("    // spec: cap/two\n    #[tokio::test]\n    async fn streams()",
                      self.read("src/lib.rs"))

    def test_pub_generic_fn(self):
        code, _, err = self.apply(self.links(linked("cap/two", entry("src/lib.rs", "generic"))))
        self.assertEqual(code, 0, err)
        self.assertIn("    // spec: cap/two\n    pub fn generic<T>()", self.read("src/lib.rs"))

    def test_name_prefix_does_not_match(self):
        code, s, _ = self.apply(self.links(linked("cap/one", entry("src/lib.rs", "play"))))
        self.assertEqual(code, 1)
        self.assertEqual(self.read("src/lib.rs"), RUST)


class PythonPlacement(ApplyBase):
    def test_plain_def(self):
        code, _, err = self.apply(self.links(linked("cap/one", entry("tests/test_x.py",
                                                                     "test_plain"))))
        self.assertEqual(code, 0, err)
        self.assertIn("\n\n# spec: cap/one\ndef test_plain():", self.read("tests/test_x.py"))

    def test_decorators_skipped(self):
        code, _, err = self.apply(self.links(linked("cap/one", entry("tests/test_x.py",
                                                                     "test_decorated"))))
        self.assertEqual(code, 0, err)
        self.assertIn("# spec: cap/one\n@pytest.mark.slow\n@pytest.mark.other\n"
                      "def test_decorated", self.read("tests/test_x.py"))

    def test_async_method_in_class(self):
        code, _, err = self.apply(self.links(linked("cap/one", entry("tests/test_x.py",
                                                                     "test_method"))))
        self.assertEqual(code, 0, err)
        self.assertIn("        pass\n\n    # spec: cap/one\n    async def test_method",
                      self.read("tests/test_x.py"))

    def test_same_name_disambiguated_by_line(self):
        code, _, err = self.apply(self.links(linked("cap/one", entry("tests/test_dup.py",
                                                                     "test_dup", 7))))
        self.assertEqual(code, 0, err)
        self.assertEqual(self.read("tests/test_dup.py"),
                         DUP.replace("class TestB:\n", "class TestB:\n    # spec: cap/one\n"))
        code, _, err = self.apply(self.links(linked("cap/two", entry("tests/test_dup.py",
                                                                     "test_dup", 1))))
        self.assertEqual(code, 0, err)
        self.assertTrue(self.read("tests/test_dup.py").startswith(
            "class TestA:\n    # spec: cap/two\n    def test_dup"))


class TsAndShellPlacement(ApplyBase):
    def test_each_quote_style_nested_in_describe(self):
        code, s, err = self.apply(self.links(
            linked("cap/one", entry("web/x.test.ts", "single quoted")),
            linked("cap/two", entry("web/x.test.ts", "double quoted")),
            linked("cap/three", entry("web/x.test.ts", "backtick name"))))
        self.assertEqual(code, 0, err)
        self.assertEqual(s["applied"], 3)
        text = self.read("web/x.test.ts")
        self.assertIn("  // spec: cap/one\n  it('single quoted'", text)
        self.assertIn("    // spec: cap/two\n    test(\"double quoted\"", text)
        self.assertIn("    // spec: cap/three\n    it.only(`backtick name`", text)

    def test_prettier_wrapped_title(self):
        self.file("web/w.test.ts", "describe('d', () => {\n  it(\n    'a long name',\n"
                                   "    async () => {},\n  );\n});\n")
        code, _, err = self.apply(self.links(linked("cap/one", entry("web/w.test.ts",
                                                                     "a long name"))))
        self.assertEqual(code, 0, err)
        self.assertIn("  // spec: cap/one\n  it(\n    'a long name'", self.read("web/w.test.ts"))

    def test_title_with_an_escaped_quote(self):
        # it('the episode\'s first attempt', ...): the vitest title is the
        # unescaped text, which is what a links file names.
        self.file("web/q.test.ts", "describe('d', () => {\n"
                                   "  it('the episode\\'s first attempt', () => {});\n});\n")
        code, _, err = self.apply(self.links(linked("cap/one", entry(
            "web/q.test.ts", "the episode's first attempt"))))
        self.assertEqual(code, 0, err)
        self.assertIn("  // spec: cap/one\n  it('the episode\\'s first attempt'",
                      self.read("web/q.test.ts"))

    def test_each_with_type_argument_and_wrapped_title(self):
        # The form the vitest suites use: it.each<T>([...])(\n  'title %s',
        self.file("web/e.test.ts", "describe('d', () => {\n"
                                   "  it.each<Kind>(['exit', 'eof'])(\n"
                                   "    '%s while paused keeps state',\n"
                                   "    async (kind) => {},\n  );\n});\n")
        code, _, err = self.apply(self.links(linked("cap/one", entry(
            "web/e.test.ts", "%s while paused keeps state"))))
        self.assertEqual(code, 0, err)
        self.assertIn("  // spec: cap/one\n  it.each<Kind>(['exit', 'eof'])(\n"
                      "    '%s while paused keeps state'", self.read("web/e.test.ts"))

    def test_each_with_title_on_the_same_line(self):
        self.file("web/e.test.ts", "test.each([[1, 'a'], [2, 'b']])('row %s is %s', (n, s) => {});\n"
                                   "it.skip.each([1])(\"skipped %s\", () => {});\n")
        code, s, err = self.apply(self.links(
            linked("cap/one", entry("web/e.test.ts", "row %s is %s")),
            linked("cap/two", entry("web/e.test.ts", "skipped %s"))))
        self.assertEqual(code, 0, err)
        self.assertEqual(s["applied"], 2)
        text = self.read("web/e.test.ts")
        self.assertIn("// spec: cap/one\ntest.each([[1, 'a'], [2, 'b']])('row %s is %s'", text)
        self.assertIn("// spec: cap/two\nit.skip.each([1])(\"skipped %s\"", text)

    def test_each_table_string_is_not_the_title(self):
        # 'a' is a table cell, not the test's name.
        self.file("web/e.test.ts", "test.each([['a']])('named %s', (s) => {});\n")
        code, _, _ = self.apply(self.links(linked("cap/one", entry("web/e.test.ts", "a"))))
        self.assertEqual(code, 1)

    def test_describe_name_is_not_a_test(self):
        code, _, _ = self.apply(self.links(linked("cap/one", entry("web/x.test.ts", "outer"))))
        self.assertEqual(code, 1)

    def test_shell_functions(self):
        code, _, err = self.apply(self.links(
            linked("cap/one", entry("scripts/t.sh", "test_fn")),
            linked("cap/two", entry("scripts/t.sh", "other_fn"))))
        self.assertEqual(code, 0, err)
        text = self.read("scripts/t.sh")
        self.assertIn("# spec: cap/one\ntest_fn() {", text)
        self.assertIn("# spec: cap/two\nfunction other_fn {", text)

    def test_shell_file_level(self):
        code, _, err = self.apply(self.links(linked("cap/one", entry("scripts/t.sh", ""))))
        self.assertEqual(code, 0, err)
        self.assertTrue(self.read("scripts/t.sh").startswith(
            "#!/usr/bin/env bash\n# Leading comment.\n# More comment.\n\n"
            "# spec: cap/one\nset -euo pipefail\n"))
        self.assertIn(("cap/one", "test:scripts/t.sh::"), self.ledger())

    def test_executable_bit_kept(self):
        p = self.root / "scripts" / "t.sh"
        os.chmod(p, 0o755)
        self.apply(self.links(linked("cap/one", entry("scripts/t.sh", ""))))
        self.assertEqual(os.stat(p).st_mode & 0o777, 0o755)


class Behaviour(ApplyBase):
    def test_not_found_rejected_others_applied(self):
        code, s, _ = self.apply(self.links(
            linked("cap/one", entry("src/lib.rs", "nope", 3)),
            linked("cap/two", entry("src/lib.rs", "plays"))))
        self.assertEqual(code, 1)
        self.assertEqual(s["applied"], 1)
        self.assertEqual(len(s["rejected"]), 1)
        rej = s["rejected"][0]
        self.assertEqual((rej["scenario_id"], rej["file"], rej["test_name"]),
                         ("cap/one", "src/lib.rs", "nope"))
        self.assertTrue(rej["why"])
        self.assertIn("// spec: cap/two", self.read("src/lib.rs"))
        self.assertNotIn(("cap/one", "test:src/lib.rs::nope"), self.ledger())

    def test_missing_file_rejected(self):
        code, s, _ = self.apply(self.links(linked("cap/one", entry("src/gone.rs", "x"))))
        self.assertEqual(code, 1)
        self.assertEqual(s["rejected"][0]["file"], "src/gone.rs")

    def test_unknown_scenario_rejected(self):
        code, s, _ = self.apply(self.links(linked("cap/nine", entry("src/lib.rs", "plays")),
                                           linked("cap/one", entry("src/lib.rs", "streams"))))
        self.assertEqual(code, 1)
        self.assertEqual([r["scenario_id"] for r in s["rejected"]], ["cap/nine"])
        self.assertNotIn("cap/nine", self.read("src/lib.rs"))
        self.assertIn("// spec: cap/one", self.read("src/lib.rs"))

    def test_idempotent_second_run(self):
        f = self.links(linked("cap/one", entry("src/lib.rs", "plays")),
                       linked("cap/two", entry("scripts/t.sh", "")))
        self.assertEqual(self.apply(f)[0], 0)
        before = self.snapshot()
        code, s, _ = self.apply(f)
        self.assertEqual(code, 0)
        self.assertEqual((s["applied"], s["already"]), (0, 2))
        self.assertEqual(self.snapshot(), before)

    def test_second_scenario_adds_second_tag(self):
        self.apply(self.links(linked("cap/one", entry("src/lib.rs", "plays"))))
        code, _, _ = self.apply(self.links(linked("cap/two", entry("src/lib.rs", "plays"))))
        self.assertEqual(code, 0)
        self.assertIn("    // spec: cap/two\n    // spec: cap/one\n    #[test]\n    fn plays",
                      self.read("src/lib.rs"))
        led = self.ledger()
        self.assertIn(("cap/one", "test:src/lib.rs::plays"), led)
        self.assertIn(("cap/two", "test:src/lib.rs::plays"), led)

    def test_several_tags_one_file_land_right(self):
        code, s, err = self.apply(self.links(
            linked("cap/one", entry("tests/test_x.py", "test_plain"),
                   entry("tests/test_x.py", "test_method")),
            linked("cap/two", entry("tests/test_x.py", "test_decorated"),
                   entry("tests/test_x.py", "fx", 16))))
        self.assertEqual(code, 0, err)
        self.assertEqual(s["applied"], 4)
        lines = self.read("tests/test_x.py").splitlines()
        def above(decl):
            i = next(n for n, ln in enumerate(lines) if ln.lstrip().startswith(decl))
            while lines[i - 1].lstrip().startswith("@"):
                i -= 1
            return lines[i - 1]
        self.assertEqual(above("def test_plain"), "# spec: cap/one")
        self.assertEqual(above("async def test_method"), "    # spec: cap/one")
        self.assertEqual(above("def test_decorated"), "# spec: cap/two")
        self.assertEqual(above("def fx"), "    # spec: cap/two")

    def test_verified_row_never_downgraded(self):
        row = core.LedgerRow("cap/one", "test:src/lib.rs::plays", "verified", "critic",
                             "maz", "2026-01-01", "aaaaaaaaaaaa")
        core.write_ledger(self.root, [row])
        code, s, _ = self.apply(self.links(linked("cap/one", entry("src/lib.rs", "plays"))))
        self.assertEqual(code, 0)
        self.assertEqual(self.ledger()[row.key()], row)
        self.assertIn("// spec: cap/one", self.read("src/lib.rs"))

    def test_dry_run_writes_nothing(self):
        before = self.snapshot()
        code, s, _ = self.apply("--dry-run", self.links(
            linked("cap/one", entry("src/lib.rs", "plays"))))
        self.assertEqual(code, 0)
        self.assertEqual(s["applied"], 1)
        after = self.snapshot()
        after.pop(str(self.root / "run" / "links.json"))
        self.assertEqual(after, {k: v for k, v in before.items()})
        self.assertFalse((self.root / "traceability").exists())

    def test_audit_rejected_rows_skipped(self):
        audit = self.root / "run" / "audit.json"
        audit.parent.mkdir(parents=True, exist_ok=True)
        audit.write_text(json.dumps({"capability": "cap", "chunk": 1, "rows": [
            {"scenario_id": "cap/one", "confirmed": False, "revised_verdict": "none"},
            {"scenario_id": "cap/two", "confirmed": True}]}))
        code, s, _ = self.apply("--audit", str(audit), self.links(
            linked("cap/one", entry("src/lib.rs", "plays")),
            linked("cap/two", entry("src/lib.rs", "streams"))))
        self.assertEqual(code, 0)
        self.assertEqual((s["applied"], s["skipped_audit_rejected"]), (1, 1))
        self.assertNotIn("cap/one", self.read("src/lib.rs"))
        self.assertIn("// spec: cap/two", self.read("src/lib.rs"))

    def test_non_linked_rows_ignored(self):
        before = self.snapshot()
        code, s, _ = self.apply(self.links(
            linked("cap/one", entry("src/lib.rs", "plays"), verdict="partial"),
            linked("cap/two", entry("src/lib.rs", "nope"), verdict="contradicts")))
        self.assertEqual(code, 0)
        self.assertEqual((s["applied"], s["already"], s["rejected"]), (0, 0, []))
        before.update({k: v for k, v in self.snapshot().items() if k.endswith("links.json")})
        self.assertEqual(self.snapshot(), before)

    def test_crlf_and_no_trailing_newline_preserved(self):
        p = self.root / "src" / "crlf.rs"
        p.write_bytes(b"#[test]\r\nfn a() {}\r\n\r\n#[test]\r\nfn b() {}")
        code, _, err = self.apply(self.links(linked("cap/one", entry("src/crlf.rs", "a"),
                                                    entry("src/crlf.rs", "b"))))
        self.assertEqual(code, 0, err)
        self.assertEqual(p.read_bytes(), b"// spec: cap/one\r\n#[test]\r\nfn a() {}\r\n\r\n"
                                         b"// spec: cap/one\r\n#[test]\r\nfn b() {}")

    def test_bad_input_exits_2(self):
        p = self.root / "bad.json"
        p.write_text("not json")
        self.assertEqual(self.apply(str(p))[0], 2)

    def test_scan_clean_after_apply(self):
        self.apply(self.links(linked("cap/one", entry("src/lib.rs", "plays"),
                                     entry("scripts/t.sh", "")),
                              linked("cap/two", entry("web/x.test.ts", "single quoted"))))
        code, out, _ = run(self.root, "scan", "--json")
        report = json.loads(out)
        self.assertEqual(report["untracked_tags"], [])
        self.assertEqual(report["orphan_rows"], [])
        self.assertEqual(report["dangling_tags"], [])
        self.assertEqual(report["total"]["claimed"], 2)


if __name__ == "__main__":
    unittest.main()
