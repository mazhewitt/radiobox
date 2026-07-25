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

    def log_message(self, fmt, *args):  # silence request logs
        pass

    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length", 0))
        body = self.rfile.read(length) if length else b""
        _RecordingHandler.recorded.append(
            {"path": self.path, "headers": dict(self.headers), "body": body}
        )
        self.send_response(200)
        self.end_headers()
        self.wfile.write(b'{"ok":true}')


class StubServer:
    def __init__(self):
        _RecordingHandler.recorded = []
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
            import wakeword as ww_mod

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


if __name__ == "__main__":
    unittest.main()
