"""latency-observability: the satellite's span dur_ms comes from time.monotonic.

The wall clock is made to jump an hour backwards inside the timed block while
the monotonic clock advances 2.5 s: dur_ms must follow the monotonic clock
and ignore the wall-clock jump.
"""
import io
import json
import sys
from contextlib import redirect_stderr
from unittest.mock import patch

_SAT_SRC = str(__file__).split("/tests/")[0] + "/src"
sys.path.insert(0, _SAT_SRC)

import span as span_mod


# spec: latency-observability/dur-ms-uses-monotonic-clock
def test_span_dur_ms_follows_monotonic_clock_not_wall_clock():
    wall_ns = [1_800_000_000_000_000_000]
    mono_s = [1000.0]

    def fake_time_ns():
        return wall_ns[0]

    def fake_time():
        return wall_ns[0] / 1e9

    def fake_monotonic():
        return mono_s[0]

    buf = io.StringIO()
    with patch.object(span_mod.time, "time_ns", fake_time_ns), \
            patch.object(span_mod.time, "time", fake_time), \
            patch.object(span_mod.time, "monotonic", fake_monotonic), \
            redirect_stderr(buf):
        with span_mod.span("wake.capture"):
            mono_s[0] += 2.5
            wall_ns[0] -= 3600 * 1_000_000_000

    line = buf.getvalue().strip().splitlines()[-1]
    record = json.loads(line)
    assert record["dur_ms"] == 2500
