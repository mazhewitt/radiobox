"""Tests for scripts/latency-waterfall.py (task 5.6)."""
import io
import json
import sys
import time
import unittest
from pathlib import Path

# Allow importing latency_waterfall from the scripts/ directory
_SCRIPTS = str(Path(__file__).parent.parent)
if _SCRIPTS not in sys.path:
    sys.path.insert(0, _SCRIPTS)

import importlib.util
spec = importlib.util.spec_from_file_location(
    "latency_waterfall",
    Path(_SCRIPTS) / "latency-waterfall.py",
)
_mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(_mod)
sys.modules["latency_waterfall"] = _mod

group_by_turn = _mod.group_by_turn
headline_numbers = _mod.headline_numbers
render_waterfall = _mod.render_waterfall
render_summary = _mod.render_summary
main = _mod.main


# ── fixture data ──────────────────────────────────────────────────────────────

_NOW_NS = int(time.time()) * 1_000_000_000

def _span(turn_id: str, stage: str, t_start_ns: int, dur_ms: int, ok: bool = True, **attrs) -> str:
    return json.dumps({
        "schema": "radiobox.span/v1",
        "turn_id": turn_id,
        "component": "satellite",
        "stage": stage,
        "t_start_unix_ns": t_start_ns,
        "dur_ms": dur_ms,
        "ok": ok,
        "attrs": attrs,
    })


TURN_A = "aaaaaaaa-0000-4000-8000-000000000001"
TURN_B = "bbbbbbbb-0000-4000-8000-000000000002"

_T_A = _NOW_NS
_T_B = _NOW_NS + 10_000_000_000  # 10 s later

FIXTURE_LINES = [
    # Turn A — optimistic play (wake → confirm TTS)
    _span(TURN_A, "wake.capture",          _T_A +           0, 100),
    _span(TURN_A, "wake.dispatch",         _T_A +  100_000_000, 50),
    _span(TURN_A, "orch.recv",             _T_A +  200_000_000, 300),
    _span(TURN_A, "voice.intent",          _T_A +  500_000_000, 400),
    _span(TURN_A, "orch.resolve",          _T_A +  900_000_000, 200),
    _span(TURN_A, "orch.tts.confirm",      _T_A + 1_100_000_000, 150),
    _span(TURN_A, "resolver.tier1",        _T_A + 1_200_000_000, 50,  outcome="skip"),
    _span(TURN_A, "resolver.tier2",        _T_A + 1_250_000_000, 120, outcome="win"),
    _span(TURN_A, "resolver.tier3",        _T_A + 1_370_000_000, 50,  outcome="skip"),
    _span(TURN_A, "resolver.mpv.first_playing", _T_A + 1_420_000_000, 300),
    # Turn B — a second distinct turn
    _span(TURN_B, "wake.capture",          _T_B +           0, 80),
    _span(TURN_B, "wake.dispatch",         _T_B +   80_000_000, 60),
    _span(TURN_B, "orch.recv",             _T_B +  200_000_000, 250),
    _span(TURN_B, "resolver.tier1",        _T_B +  450_000_000, 40,  outcome="win"),
    _span(TURN_B, "resolver.tier2",        _T_B +  490_000_000, 50,  outcome="skip"),
    _span(TURN_B, "resolver.tier3",        _T_B +  540_000_000, 50,  outcome="skip"),
    _span(TURN_B, "resolver.mpv.first_playing", _T_B +  590_000_000, 200),
    # A malformed line that must not abort the run
    "this is not JSON {{{",
    # Another non-span JSON line (should be silently skipped)
    json.dumps({"level": 30, "msg": "startup"}),
]


# ── tests ─────────────────────────────────────────────────────────────────────

class TestGrouping(unittest.TestCase):

    def _spans(self):
        from latency_waterfall import _iter_spans  # type: ignore
        return list(_iter_spans(iter(FIXTURE_LINES)))

    def test_groups_into_two_turns(self):
        spans = self._spans()
        groups = group_by_turn(spans)
        self.assertIn(TURN_A, groups)
        self.assertIn(TURN_B, groups)
        self.assertEqual(len(groups), 2)

    def test_malformed_line_skipped_without_abort(self):
        # _iter_spans must produce spans despite the malformed line
        spans = self._spans()
        self.assertTrue(len(spans) >= 14, f"expected ≥14 spans, got {len(spans)}")


class TestHeadlineNumbers(unittest.TestCase):

    def test_wake_to_confirm_computed(self):
        from latency_waterfall import _iter_spans  # type: ignore
        spans = list(_iter_spans(iter(FIXTURE_LINES)))
        groups = group_by_turn(spans)
        nums = headline_numbers(groups[TURN_A])
        self.assertIsNotNone(nums["wake_to_confirm_ms"])
        # wake.capture starts at _T_A; orch.tts.confirm ends at _T_A + 1_100_000_000 + 150_000_000 ns
        expected = (1_100_000_000 + 150_000_000) / 1_000_000
        self.assertAlmostEqual(nums["wake_to_confirm_ms"], expected, delta=5)

    def test_wake_to_first_audio_computed(self):
        from latency_waterfall import _iter_spans  # type: ignore
        spans = list(_iter_spans(iter(FIXTURE_LINES)))
        groups = group_by_turn(spans)
        nums = headline_numbers(groups[TURN_A])
        self.assertIsNotNone(nums["wake_to_first_audio_ms"])
        expected = (1_420_000_000 + 300_000_000) / 1_000_000
        self.assertAlmostEqual(nums["wake_to_first_audio_ms"], expected, delta=5)

    def test_no_confirm_span_returns_none(self):
        from latency_waterfall import _iter_spans  # type: ignore
        spans = list(_iter_spans(iter(FIXTURE_LINES)))
        groups = group_by_turn(spans)
        # Turn B has no orch.tts.confirm
        nums = headline_numbers(groups[TURN_B])
        self.assertIsNone(nums["wake_to_confirm_ms"])


class TestRendering(unittest.TestCase):

    def _run_main(self, fixture_path: str, extra_args=()) -> tuple[str, str, int]:
        """Run main() capturing stdout/stderr. Returns (stdout, stderr, rc)."""
        old_out, old_err = sys.stdout, sys.stderr
        old_argv = sys.argv
        sys.stdout = io.StringIO()
        sys.stderr = io.StringIO()
        sys.argv = ["latency-waterfall.py", fixture_path, *extra_args]
        try:
            rc = main()
        finally:
            stdout = sys.stdout.getvalue()
            stderr = sys.stderr.getvalue()
            sys.stdout, sys.stderr = old_out, old_err
            sys.argv = old_argv
        return stdout, stderr, rc

    def test_output_contains_both_turn_ids(self):
        import tempfile, os
        with tempfile.NamedTemporaryFile(mode="w", suffix=".log", delete=False) as f:
            f.write("\n".join(FIXTURE_LINES))
            fname = f.name
        try:
            stdout, stderr, rc = self._run_main(fname)
            self.assertEqual(rc, 0, f"main() returned non-zero: {stderr}")
            self.assertIn(TURN_A[:8], stdout)
            self.assertIn(TURN_B[:8], stdout)
        finally:
            os.unlink(fname)

    def test_output_contains_headline_numbers(self):
        import tempfile, os
        with tempfile.NamedTemporaryFile(mode="w", suffix=".log", delete=False) as f:
            f.write("\n".join(FIXTURE_LINES))
            fname = f.name
        try:
            stdout, stderr, rc = self._run_main(fname)
            self.assertEqual(rc, 0)
            self.assertIn("wake → confirm TTS", stdout)
            self.assertIn("wake → first audio byte", stdout)
        finally:
            os.unlink(fname)

    def test_output_contains_summary_table(self):
        import tempfile, os
        with tempfile.NamedTemporaryFile(mode="w", suffix=".log", delete=False) as f:
            f.write("\n".join(FIXTURE_LINES))
            fname = f.name
        try:
            stdout, stderr, rc = self._run_main(fname)
            self.assertEqual(rc, 0)
            self.assertIn("Summary", stdout)
            self.assertIn("wake.capture", stdout)
        finally:
            os.unlink(fname)

    def test_malformed_line_does_not_abort(self):
        import tempfile, os
        with tempfile.NamedTemporaryFile(mode="w", suffix=".log", delete=False) as f:
            f.write("\n".join(FIXTURE_LINES))
            fname = f.name
        try:
            stdout, stderr, rc = self._run_main(fname)
            self.assertEqual(rc, 0, "malformed line must not make main() return non-zero")
        finally:
            os.unlink(fname)

    def test_summary_only_flag_skips_waterfall(self):
        import tempfile, os
        with tempfile.NamedTemporaryFile(mode="w", suffix=".log", delete=False) as f:
            f.write("\n".join(FIXTURE_LINES))
            fname = f.name
        try:
            stdout, _stderr, rc = self._run_main(fname, ("--summary-only",))
            self.assertEqual(rc, 0)
            # turn_id prefix should NOT appear in summary-only output
            self.assertNotIn(TURN_A[:8], stdout)
            self.assertIn("Summary", stdout)
        finally:
            os.unlink(fname)


if __name__ == "__main__":
    unittest.main()
