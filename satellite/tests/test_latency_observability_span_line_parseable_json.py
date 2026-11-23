"""latency-observability: the satellite's span line parses as one JSON object
carrying every radiobox.span/v1 required field with its documented type.

The span goes through the real emitter onto a captured stderr, so the
assertions are on the raw emitted line.
"""
import io
import json
import re
import sys
from contextlib import redirect_stderr

_SAT_SRC = str(__file__).split("/tests/")[0] + "/src"
sys.path.insert(0, _SAT_SRC)

import span as span_mod

_UUID_V4 = re.compile(
    r"^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$"
)


def _is_int(value):
    return isinstance(value, int) and not isinstance(value, bool)


# spec: latency-observability/span-line-is-parseable-json
def test_satellite_span_line_parses_as_json_with_every_v1_field_typed():
    turn_id = span_mod.new_turn_id()
    buf = io.StringIO()
    with redirect_stderr(buf), span_mod.with_turn_id(turn_id):
        with span_mod.span(
            "wake.capture", {"source": "mic", "frames": 3, "score": 0.5, "vad": True}
        ):
            pass

    span_lines = [
        line for line in buf.getvalue().splitlines()
        if '"schema": "radiobox.span/v1"' in line or '"schema":"radiobox.span/v1"' in line
    ]
    assert len(span_lines) == 1, buf.getvalue()
    record = json.loads(span_lines[0])
    assert isinstance(record, dict)

    assert record["schema"] == "radiobox.span/v1"
    assert isinstance(record["turn_id"], str)
    assert _UUID_V4.match(record["turn_id"]), record["turn_id"]
    assert record["turn_id"] == turn_id
    assert record["component"] in ("satellite", "orchestrator", "resolver")
    assert record["component"] == "satellite"
    assert isinstance(record["stage"], str)
    assert record["stage"] == "wake.capture"
    assert _is_int(record["t_start_unix_ns"])
    assert record["t_start_unix_ns"] > 1_600_000_000_000_000_000
    assert _is_int(record["dur_ms"])
    assert record["dur_ms"] >= 0
    assert record["ok"] is True
    assert isinstance(record["attrs"], dict)
    for key, value in record["attrs"].items():
        assert isinstance(value, (str, int, float, bool)), (key, value)
    assert record["attrs"] == {"source": "mic", "frames": 3, "score": 0.5, "vad": True}
