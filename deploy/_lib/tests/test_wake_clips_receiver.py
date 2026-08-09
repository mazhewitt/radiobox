"""Run from repo root: python3 -m unittest deploy._lib.tests.test_wake_clips_receiver

Guards the file mode of clips landed by the NAS wake-clips receiver
(deploy/nas/loki-grafana/wake-clips/receiver.py).

The receiver runs as root in its container and lands each clip via
`tempfile.NamedTemporaryFile` + `os.replace`. NamedTemporaryFile creates at
0600 and os.replace preserves that mode, so every clip written since the
service went live is `-rw------- root root` — unreadable to the
`adukiman` account that tools/turn_audit's tar-over-ssh pull uses, and
`adukiman` has no passwordless sudo. Measured 2026-08-30: all 325 clips
collected after the 2000 ms-preroll fix were unpullable, silently blocking
the wake-corpus labelling and the offline knob sweep
(.scratch/wake-false-activation-reduction). The pre-2026-08-09 clips only
read because they were hand-chmod'd during the labelling session.

The clips are LAN-only, no-auth, non-sensitive household audio already
(same posture as the span archive), so world-readable is the intended
posture, not a loosening.
"""

from __future__ import annotations

import importlib.util
import shutil
import stat
import tempfile
import unittest
from http.client import HTTPConnection
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread

REPO_ROOT = Path(__file__).resolve().parents[3]
RECEIVER = REPO_ROOT / "deploy/nas/loki-grafana/wake-clips/receiver.py"

CLIP_NAME = "20260830T101500Z_11111111-2222-3333-4444-555555555555_c0.9123.wav"
# Minimal well-formed-enough body: the receiver only checks the RIFF magic.
CLIP_BODY = b"RIFF" + b"\0" * 44


def _load_receiver():
    spec = importlib.util.spec_from_file_location("wake_clips_receiver", RECEIVER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class WakeClipsReceiverModeTest(unittest.TestCase):
    def setUp(self) -> None:
        self.receiver = _load_receiver()
        self.clips_dir = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.clips_dir, True)
        self.receiver.CLIPS_DIR = self.clips_dir

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), self.receiver.Handler)
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        Thread(target=self.server.serve_forever, daemon=True).start()

    def _put(self, name: str, body: bytes) -> int:
        conn = HTTPConnection(*self.server.server_address)
        try:
            conn.request("PUT", f"/wake-clips/{name}", body=body)
            return conn.getresponse().status
        finally:
            conn.close()

    def test_landed_clip_is_readable_by_the_corpus_pull_account(self) -> None:
        self.assertEqual(201, self._put(CLIP_NAME, CLIP_BODY))

        landed = self.clips_dir / "date=2026-08-30" / CLIP_NAME
        self.assertTrue(landed.is_file(), f"{landed} was not created")

        mode = stat.S_IMODE(landed.stat().st_mode)
        self.assertTrue(
            mode & stat.S_IRGRP and mode & stat.S_IROTH,
            f"clip landed as {oct(mode)} — the tar-over-ssh corpus pull runs as a "
            "non-root account and cannot read it",
        )

    def test_landed_partition_is_traversable_by_the_corpus_pull_account(self) -> None:
        self.assertEqual(201, self._put(CLIP_NAME, CLIP_BODY))

        partition = self.clips_dir / "date=2026-08-30"
        mode = stat.S_IMODE(partition.stat().st_mode)
        self.assertTrue(
            mode & stat.S_IXGRP and mode & stat.S_IXOTH,
            f"partition landed as {oct(mode)} — not traversable by the pull account",
        )


if __name__ == "__main__":
    unittest.main()
