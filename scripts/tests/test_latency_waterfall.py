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

    # spec: latency-observability/collector-parses-mixed-log-streams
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

    # spec: latency-observability/collector-parses-mixed-log-streams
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


# ── dispatch path (shared vectors with tools/turn_audit) ──────────────────────

_VECTORS = json.loads(
    (Path(_SCRIPTS) / "fixtures" / "dispatch_path_vectors.json").read_text()
)["vectors"]


def _vector_lines(turn_id: str, spans: list[dict]) -> list[str]:
    return [
        json.dumps({"schema": "radiobox.span/v1", "turn_id": turn_id, **s})
        for s in spans
    ]


class TestDispatchPath(unittest.TestCase):
    def test_shared_vectors_through_parse_and_group(self):
        for i, v in enumerate(_VECTORS):
            with self.subTest(v["name"]):
                spans = list(_mod._iter_spans(iter(_vector_lines(f"t{i}", v["spans"]))))
                groups = group_by_turn(spans)
                self.assertEqual(_mod.dispatch_path(groups[f"t{i}"]), v["expected"])

    def test_after_boop_turn_anchors_headline_on_after_boop_capture(self):
        v = next(v for v in _VECTORS if v["name"] == "after_boop")
        nums = headline_numbers(v["spans"])
        # confirm ends at 4.5 s, after-boop capture starts at 1.0 s
        self.assertEqual(nums["wake_to_confirm_ms"], 3500)

    def test_mixed_turn_anchors_on_earliest_wake_span(self):
        v = next(v for v in _VECTORS if v["name"].startswith("mixed"))
        self.assertEqual(headline_numbers(v["spans"])["wake_to_confirm_ms"], 4300)


class TestPathSummary(unittest.TestCase):
    def _turn(self, tid, wake_stage, confirm_ms, base):
        return [
            json.loads(_span(tid, wake_stage, base, 100)),
            json.loads(_span(tid, "orch.tts.confirm", base + (confirm_ms - 10) * 1_000_000, 10)),
        ]

    def test_path_summary_counts_and_percentiles(self):
        spans = []
        for i, ms in enumerate([500, 100, 300, 200, 400]):
            spans += self._turn(f"w{i}", "wake.capture", ms, _NOW_NS + i * 10**10)
        for i, ms in enumerate([2000, 1000, 3000]):
            spans += self._turn(f"b{i}", "wake.capture_after_boop", ms, _NOW_NS + (10 + i) * 10**10)
        # incomplete: wake but no confirm
        spans.append(json.loads(_span("x", "wake.capture", _NOW_NS, 100)))
        summary = _mod.path_summary(group_by_turn(spans))
        # nearest-rank: n=5 → p50 rank round(2.5)=2 → 200; p95 rank 5 → 500
        self.assertEqual(summary["window1"], {"n": 5, "p50": 200, "p95": 500})
        # n=3 → p50 rank round(1.5)=2 → 2000; p95 rank round(2.85)=3 → 3000
        self.assertEqual(summary["after_boop"], {"n": 3, "p50": 2000, "p95": 3000})
        self.assertEqual(summary["empty_strip"], {"n": 0, "p50": None, "p95": None})
        self.assertEqual(summary["other"], {"n": 0, "p50": None, "p95": None})
        self.assertEqual(summary["missing"], 1)

    def test_main_prints_per_path_table(self):
        import contextlib, tempfile, os
        with tempfile.NamedTemporaryFile(mode="w", suffix=".log", delete=False) as f:
            f.write("\n".join(FIXTURE_LINES))
            fname = f.name
        try:
            out = io.StringIO()
            old = sys.argv
            sys.argv = ["latency-waterfall.py", "--summary-only", fname]
            try:
                with contextlib.redirect_stdout(out):
                    rc = main()
            finally:
                sys.argv = old
            self.assertEqual(rc, 0)
            text = out.getvalue()
            self.assertIn("wake → confirm by dispatch path", text)
            self.assertIn("window1", text)
            self.assertIn("orch.tts.confirm", text)  # stage table kept
        finally:
            os.unlink(fname)


class TestWaterfallAndSummaryRows(unittest.TestCase):
    """Per-turn waterfall rows and per-stage percentile rows, value by value."""

    def _capture(self, fn, *args):
        import contextlib
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            fn(*args)
        return out.getvalue()

    # spec: latency-observability/collector-renders-per-turn-waterfall
    def test_waterfall_labels_turn_and_every_stage_with_wake_to_first_audio(self):
        from latency_waterfall import _iter_spans  # type: ignore
        spans = group_by_turn(list(_iter_spans(iter(FIXTURE_LINES))))[TURN_A]
        text = self._capture(render_waterfall, TURN_A, spans)

        lines = text.splitlines()
        self.assertIn(f"turn_id: {TURN_A}", lines)
        row_stages = [ln.split()[0] for ln in lines if ln.startswith("  ") and len(ln.split()) >= 4
                      and ln.split()[2] in ("ok", "ERR")]
        self.assertEqual(sorted(row_stages), sorted(s["stage"] for s in spans))
        # wake.capture starts at 0; mpv.first_playing ends at 1420 + 300 ms.
        self.assertIn("wake → first audio byte    : 1720 ms", text)

    # spec: latency-observability/collector-reports-per-stage-percentiles
    def test_summary_has_one_row_per_stage_with_count_p50_p95_success_in_ms(self):
        def span(turn, stage, dur_ms, ok=True):
            return {"schema": "radiobox.span/v1", "turn_id": turn, "stage": stage,
                    "t_start_unix_ns": _NOW_NS, "dur_ms": dur_ms, "ok": ok}

        all_spans = [
            span("t1", "orch.recv", 100), span("t1", "voice.intent", 1000),
            span("t2", "orch.recv", 200), span("t2", "voice.intent", 3000, ok=False),
            span("t3", "orch.recv", 300),
            span("t4", "orch.recv", 400, ok=False),
        ]
        text = self._capture(render_summary, all_spans)

        header = next(ln for ln in text.splitlines() if ln.startswith("stage"))
        self.assertEqual(header.split(), ["stage", "count", "p50", "ms", "p95", "ms", "success"])
        rows = {ln.split()[0]: ln.split()[1:] for ln in text.splitlines()
                if ln.startswith("  ") and ln.split()}
        self.assertEqual(set(rows), {"orch.recv", "voice.intent"})
        # Nearest-rank: n=4 -> p50 rank 2, p95 rank 4; n=2 -> p50 rank 1, p95 rank 2.
        self.assertEqual(rows["orch.recv"], ["4", "200", "400", "75%"])
        self.assertEqual(rows["voice.intent"], ["2", "1000", "3000", "50%"])


if __name__ == "__main__":
    unittest.main()
