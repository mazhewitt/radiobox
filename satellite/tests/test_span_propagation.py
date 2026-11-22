"""Tests for turn_id propagation and span emission in the satellite (tasks 3.5).

Uses a stub HTTP server built from stdlib so no extra test deps are needed.
"""
import io
import json
import re
import sys
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from unittest.mock import MagicMock, patch

# Allow importing satellite src modules: first try as installed ("span"),
# then fall back to the src/ tree (used when running via python3 directly).
_SAT_SRC = str(__file__).split("/tests/")[0] + "/src"
sys.path.insert(0, _SAT_SRC)

import span as span_mod
from span import new_turn_id, with_turn_id


# ── stub HTTP server ──────────────────────────────────────────────────────────

class _RecordingHandler(BaseHTTPRequestHandler):
    """Records the last request headers + body for assertion."""

    recorded: list[dict] = []
    status: int = 200

    def log_message(self, fmt, *args):  # silence request logs
        pass

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length", 0))
        body = self.rfile.read(length) if length else b""
        _RecordingHandler.recorded.append(
            {"path": self.path, "headers": dict(self.headers), "body": body}
        )
        self.send_response(_RecordingHandler.status)
        self.end_headers()
        self.wfile.write(b'{"ok":true}')


class StubServer:
    def __init__(self, status: int = 200):
        _RecordingHandler.recorded = []
        _RecordingHandler.status = status
        self._server = HTTPServer(("127.0.0.1", 0), _RecordingHandler)
        self.port = self._server.server_address[1]
        self.base_url = f"http://127.0.0.1:{self.port}"
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()

    def stop(self):
        self._server.shutdown()

    def requests(self):
        return list(_RecordingHandler.recorded)


# ── helpers ───────────────────────────────────────────────────────────────────

def capture_stderr(func, *args, **kwargs):
    """Call func and return (result, stderr_text)."""
    buf = io.StringIO()
    old = sys.stderr
    sys.stderr = buf
    try:
        result = func(*args, **kwargs)
    finally:
        sys.stderr = old
    return result, buf.getvalue()


def spans_from_stderr(text: str) -> list[dict]:
    lines = []
    for line in text.splitlines():
        if '"schema":"radiobox.span/v1"' in line or '"schema": "radiobox.span/v1"' in line:
            try:
                lines.append(json.loads(line))
            except json.JSONDecodeError:
                pass
    return lines


# ── tests ─────────────────────────────────────────────────────────────────────

class TestSpanHelper(unittest.TestCase):
    """Unit tests for satellite/src/span.py."""

    def test_span_emits_valid_json_to_stderr(self):
        tid = new_turn_id()
        _, stderr = capture_stderr(
            lambda: (
                span_mod.set_turn_id(tid),
                [None for _ in [span_mod.__class__]] or _run_span(tid),
            )
        )
        # Do it properly via the context manager
        buf = io.StringIO()
        old = sys.stderr
        sys.stderr = buf
        span_mod.set_turn_id(tid)
        with span_mod.span("wake.capture", {"wake_confidence": 0.9, "wake_model": "hey_jarvis"}):
            pass
        sys.stderr = old
        text = buf.getvalue()

        spans = spans_from_stderr(text)
        self.assertEqual(len(spans), 1)
        s = spans[0]
        self.assertEqual(s["schema"], "radiobox.span/v1")
        self.assertEqual(s["component"], "satellite")
        self.assertEqual(s["stage"], "wake.capture")
        self.assertEqual(s["turn_id"], tid)
        self.assertGreaterEqual(s["dur_ms"], 0)
        self.assertTrue(s["ok"])
        self.assertIsInstance(s["t_start_unix_ns"], int)
        self.assertIsInstance(s["attrs"], dict)
        self.assertEqual(s["attrs"]["wake_confidence"], 0.9)

    def test_span_ok_false_on_exception(self):
        tid = new_turn_id()
        buf = io.StringIO()
        old = sys.stderr
        sys.stderr = buf
        span_mod.set_turn_id(tid)
        try:
            with span_mod.span("wake.dispatch", {"endpoint": "/listen"}):
                raise ValueError("simulated failure")
        except ValueError:
            pass
        sys.stderr = old

        spans = spans_from_stderr(buf.getvalue())
        self.assertEqual(len(spans), 1)
        self.assertFalse(spans[0]["ok"])

    def test_with_turn_id_context_manager(self):
        tid = new_turn_id()
        buf = io.StringIO()
        old = sys.stderr
        sys.stderr = buf
        with with_turn_id(tid):
            with span_mod.span("wake.capture"):
                pass
        sys.stderr = old

        spans = spans_from_stderr(buf.getvalue())
        self.assertEqual(spans[0]["turn_id"], tid)


class TestWakewordDispatch(unittest.TestCase):
    """Task 3.5 — dispatch sets X-Radiobox-Turn and emits wake.dispatch span."""

    # spec: latency-observability/satellite-test-asserts-outbound-header-present
    def test_dispatch_sets_turn_id_header_and_emits_span(self):
        import wave
        from pathlib import Path
        from unittest.mock import MagicMock, patch

        # Build a minimal valid WAV
        wav_buf = io.BytesIO()
        with wave.open(wav_buf, "wb") as wf:
            wf.setnchannels(1)
            wf.setsampwidth(2)
            wf.setframerate(16000)
            wf.writeframes(b"\x00\x00" * 160)
        wav_bytes = wav_buf.getvalue()

        # Import wakeword with heavy deps mocked to avoid missing packages.
        # requests is also mocked since it may not be installed in the test env;
        # we verify call args on the mock rather than using a real HTTP server.
        mock_requests = MagicMock()
        mock_resp = MagicMock()
        mock_resp.status_code = 200
        mock_requests.post.return_value = mock_resp
        mock_requests.RequestException = Exception

        sys.modules.pop("wakeword", None)
        sys.modules.pop("dispatch", None)
        with patch.dict("sys.modules", {
            "requests": mock_requests,
            "openwakeword": MagicMock(),
            "openwakeword.model": MagicMock(),
            "sounddevice": MagicMock(),
            "numpy": MagicMock(),
        }):
            import config as config_mod
            import dispatch as dispatch_mod

        cfg = config_mod.Config(
            enabled=True,
            input_mode="fixture",
            capture_device="default",
            fixture_path=Path("/dev/null"),
            model_name="hey_jarvis",
            confidence=0.5,
            capture_ms=4000,
            orchestrator_url="http://127.0.0.1:9999",
            request_timeout_s=5,
            listening_start_timeout_s=0.5,
        )
        tid = new_turn_id()

        stderr_buf = io.StringIO()
        old = sys.stderr
        sys.stderr = stderr_buf
        span_mod.set_turn_id(tid)
        dispatch_mod.dispatch(cfg, wav_bytes, confidence=0.88, turn_id=tid)
        sys.stderr = old

        # (a) outbound request carries X-Radiobox-Turn
        self.assertTrue(mock_requests.post.called, "requests.post must have been called")
        call_kwargs = mock_requests.post.call_args
        sent_url = call_kwargs.args[0] if call_kwargs.args else call_kwargs.kwargs.get("url", "")
        self.assertIn("/listen", sent_url, f"POST must target /listen; got {sent_url!r}")
        sent_headers = call_kwargs.kwargs.get("headers", {})
        self.assertEqual(
            sent_headers.get("X-Radiobox-Turn"), tid,
            f"X-Radiobox-Turn must be {tid!r}; headers={sent_headers!r}",
        )

        # (b) stderr contains at least one wake.dispatch span
        spans = spans_from_stderr(stderr_buf.getvalue())
        stages = [s["stage"] for s in spans]
        self.assertIn("wake.dispatch", stages, f"wake.dispatch span missing; got {stages}")

        # (c) all spans share the same turn_id
        for s in spans:
            self.assertEqual(
                s["turn_id"],
                tid,
                f"span {s['stage']} must carry turn_id={tid}",
            )


class TestSpanOkOverride(unittest.TestCase):
    """span() lets the caller mark a non-raising block not-ok."""

    def test_ok_override_marks_span_failed_without_raising(self):
        buf = io.StringIO()
        old = sys.stderr
        sys.stderr = buf
        try:
            with span_mod.span("wake.dispatch", {"endpoint": "/listen"}) as a:
                a["ok"] = False
        finally:
            sys.stderr = old
        spans = spans_from_stderr(buf.getvalue())
        self.assertEqual(len(spans), 1)
        self.assertIs(spans[0]["ok"], False)
        self.assertNotIn("ok", spans[0]["attrs"])
        self.assertEqual(spans[0]["attrs"], {"endpoint": "/listen"})


class TestDispatchAsyncSpan(unittest.TestCase):
    """wake.dispatch emitted on the real dispatch_async thread hop, real requests."""

    @classmethod
    def setUpClass(cls):
        import importlib
        import requests  # real library
        sys.modules.pop("dispatch", None)
        cls.dispatch_mod = importlib.import_module("dispatch")
        assert cls.dispatch_mod.requests is requests

    def _cfg(self, url):
        from pathlib import Path
        import config as config_mod
        return config_mod.Config(
            enabled=True, input_mode="fixture", capture_device="default",
            fixture_path=Path("/dev/null"), model_name="hey_jarvis",
            confidence=0.5, capture_ms=4000, orchestrator_url=url,
            request_timeout_s=5, listening_start_timeout_s=0.5,
        )

    def _run_async(self, url, tid):
        """Run dispatch_async from a main context carrying a DIFFERENT turn id;
        wait for the thread to reach arm_follow_up, return (spans, signal)."""
        done = threading.Event()
        seen = {}

        def fake_arm(signal, **kw):
            seen["signal"] = signal
            done.set()

        buf = io.StringIO()
        old = sys.stderr
        sys.stderr = buf
        try:
            with patch.object(self.dispatch_mod.follow_up, "arm_follow_up", fake_arm):
                with with_turn_id("main-thread-other-id"):
                    self.dispatch_mod.dispatch_async(
                        self._cfg(url), b"RIFF", confidence=0.9,
                        turn_id=tid, epoch=1,
                    )
                self.assertTrue(done.wait(10), "dispatch thread never finished")
        finally:
            sys.stderr = old
        spans = [s for s in spans_from_stderr(buf.getvalue())
                 if s["stage"] == "wake.dispatch"]
        self.assertEqual(len(spans), 1, buf.getvalue())
        return spans[0], seen["signal"]

    def test_success_carries_turn_id_ok_and_status(self):
        srv = StubServer(200)
        try:
            tid = new_turn_id()
            sp, signal = self._run_async(srv.base_url, tid)
            self.assertEqual(srv.requests()[0]["headers"].get("X-Radiobox-Turn"), tid)
        finally:
            srv.stop()
        self.assertEqual(sp["turn_id"], tid)
        self.assertIs(sp["ok"], True)
        self.assertEqual(sp["attrs"]["status"], 200)
        self.assertIsNone(signal)

    def test_http_error_marks_span_not_ok_with_status(self):
        srv = StubServer(500)
        try:
            tid = new_turn_id()
            sp, signal = self._run_async(srv.base_url, tid)
        finally:
            srv.stop()
        self.assertEqual(sp["turn_id"], tid)
        self.assertIs(sp["ok"], False)
        self.assertEqual(sp["attrs"]["status"], 500)
        self.assertIsNone(signal)

    def test_redirect_status_marks_span_not_ok(self):
        # 302 with no Location: requests cannot follow it, so the 3xx reaches
        # dispatch. Spec: `ok` is true on HTTP 2xx, false otherwise.
        srv = StubServer(302)
        try:
            tid = new_turn_id()
            sp, signal = self._run_async(srv.base_url, tid)
        finally:
            srv.stop()
        self.assertIs(sp["ok"], False)
        self.assertEqual(sp["attrs"]["status"], 302)
        self.assertIsNone(signal)

    def test_request_exception_marks_span_not_ok(self):
        import socket
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
        s.close()  # nothing listening -> ConnectionError
        tid = new_turn_id()
        sp, signal = self._run_async(f"http://127.0.0.1:{port}", tid)
        self.assertEqual(sp["turn_id"], tid)
        self.assertIs(sp["ok"], False)
        self.assertNotIn("status", sp["attrs"])
        self.assertIsNone(signal)


if __name__ == "__main__":
    unittest.main()
