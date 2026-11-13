"""Tests for scripts/eval-compare.py (.scratch/improving-evals/01 unit 2)."""
import importlib.util
import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

_SCRIPT = Path(__file__).parent.parent / "eval-compare.py"
_spec = importlib.util.spec_from_file_location("eval_compare", _SCRIPT)
_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_mod)


def _row(inp, actual, passed, run=0, expected="play_live_radio", case=None):
    r = {
        "input": inp, "expected": expected, "actual": actual, "pass": passed,
        "latency_ms": 10, "model": "m", "digest": "d", "ollama_version": "v",
        "git_rev": "r", "run": run,
    }
    if case is not None:
        r["case"] = case
    return r


class EvalCompareTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)

    def _write(self, name, rows):
        p = Path(self.tmp.name) / name
        p.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return str(p)

    def _run(self, a_rows, b_rows):
        a = self._write("a.jsonl", a_rows)
        b = self._write("b.jsonl", b_rows)
        out = io.StringIO()
        with redirect_stdout(out):
            rc = _mod.main([a, b])
        return rc, out.getvalue()

    def test_reports_changed_rows_and_pass_counts(self):
        a = [_row("play radio 4", "play_live_radio", True),
             _row("stop", "stop", True, expected="stop"),
             _row("for ten minutes", "(no tool call)", False, expected="start_timer")]
        b = [_row("play radio 4", "play_live_radio", True),
             _row("stop", "now_playing", False, expected="stop"),
             _row("for ten minutes", "start_timer", True, expected="start_timer")]
        rc, out = self._run(a, b)
        self.assertEqual(rc, 0)
        self.assertIn("a: 2/3 pass", out)
        self.assertIn("b: 2/3 pass", out)
        self.assertIn("2 changed row(s)", out)
        self.assertIn('"stop"', out)
        self.assertIn("stop [pass] -> now_playing [FAIL]", out)
        self.assertIn("(no tool call) [FAIL] -> start_timer [pass]", out)
        self.assertNotIn('"play radio 4"', out)

    def test_identical_files_report_no_changes(self):
        rows = [_row("x", "play_live_radio", True)]
        _, out = self._run(rows, rows)
        self.assertIn("0 changed row(s)", out)

    def test_rows_only_in_one_file_count_as_changed(self):
        _, out = self._run([_row("old", "a", True)], [_row("new", "a", True)])
        self.assertIn("2 changed row(s)", out)
        self.assertIn("(missing)", out)

    def test_runs_are_matched_by_index(self):
        a = [_row("x", "a", True, run=0), _row("x", "a", True, run=1)]
        b = [_row("x", "a", True, run=0), _row("x", "b", False, run=1)]
        _, out = self._run(a, b)
        self.assertIn("1 changed row(s)", out)
        self.assertIn("run 1", out)

    def _stops(self, outcomes):
        return [_row("Stop.", "stop" if ok else "now_playing", ok,
                     expected="stop", case=i)
                for i, ok in enumerate(outcomes)]

    def test_duplicate_inputs_are_rows_not_one_key(self):
        # The replay corpus repeats "Stop." ten times; a flip on a
        # non-last duplicate must still show, and counts are per row.
        _, out = self._run(self._stops([True, False, True]),
                           self._stops([True, True, True]))
        self.assertIn("a: 2/3 pass", out)
        self.assertIn("b: 3/3 pass", out)
        self.assertIn("1 changed row(s)", out)
        self.assertIn("row 1", out)
        self.assertIn("now_playing [FAIL] -> stop [pass]", out)

    def test_files_without_case_fall_back_to_occurrence_order(self):
        a = [_row("Stop.", "stop", True), _row("Stop.", "x", False),
             _row("Stop.", "stop", True)]
        b = [_row("Stop.", "stop", True)] * 3
        _, out = self._run(a, b)
        self.assertIn("a: 2/3 pass", out)
        self.assertIn("b: 3/3 pass", out)
        self.assertIn("1 changed row(s)", out)
        self.assertIn("x [FAIL] -> stop [pass]", out)


if __name__ == "__main__":
    unittest.main()
