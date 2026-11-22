from pathlib import Path

from clips import ClipInfo
from span_parse import Span
from turns import build_turn_records


def _span(turn_id, stage, component="orchestrator", t_start=1_000_000_000, dur_ms=10, ok=True, attrs=None):
    return Span(
        schema="radiobox.span/v1",
        turn_id=turn_id,
        component=component,
        stage=stage,
        t_start_unix_ns=t_start,
        dur_ms=dur_ms,
        ok=ok,
        attrs=attrs or {},
    )


# spec: turn-audit/text-log-line-attaches-to-the-nearest-turn-by-span-timestamp
def test_build_turn_records_joins_clip_spans_and_text_lines():
    clip = ClipInfo(path=Path("20260724T175646Z_911ce25a-5cbe-48e5-ad64-f5c6e0247371_c0.9868.wav"), turn_id="911ce25a-5cbe-48e5-ad64-f5c6e0247371", ts="20260724T175646Z", confidence=0.9868)
    spans = [
        _span("911ce25a-5cbe-48e5-ad64-f5c6e0247371", "wake.capture", component="satellite", t_start=1_000_000_000),
        _span("911ce25a-5cbe-48e5-ad64-f5c6e0247371", "voice.asr", t_start=1_000_500_000),
        _span("911ce25a-5cbe-48e5-ad64-f5c6e0247371", "orch.recv", t_start=1_000_600_000, attrs={"skill": "playback_control", "route_path": "regex"}),
    ]
    post_asr_lines = [(1_000_550_000, {"raw_transcript": "resume", "stripped_transcript": "resume", "stripped": "true"})]
    router_lines = []

    records = build_turn_records(
        clips=[clip],
        ground_truth={clip.path.name: "resume."},
        spans=spans,
        post_asr_lines=post_asr_lines,
        router_lines=router_lines,
    )

    assert set(records) == {"911ce25a-5cbe-48e5-ad64-f5c6e0247371"}
    rec = records["911ce25a-5cbe-48e5-ad64-f5c6e0247371"]
    assert rec.clip is clip
    assert rec.ground_truth == "resume."
    assert rec.span("orch.recv").attrs["skill"] == "playback_control"
    assert rec.post_asr is not None
    assert rec.post_asr["raw_transcript"] == "resume"


# spec: turn-audit/text-log-line-outside-every-turn-s-window-attaches-to-nothing
def test_text_line_far_outside_window_is_not_attached():
    spans = [
        _span("t1", "wake.capture", component="satellite", t_start=1_000_000_000),
        _span("t1", "voice.asr", t_start=1_000_000_000),
    ]
    far_ts = 1_000_000_000 + 60_000_000_000  # 60s away, outside the window
    records = build_turn_records(
        clips=[], ground_truth={}, spans=spans,
        post_asr_lines=[(far_ts, {"raw_transcript": "x"})], router_lines=[],
    )
    assert records["t1"].post_asr is None


# spec: turn-audit/text-log-line-attaches-to-the-nearest-turn-by-span-timestamp
def test_multiple_turns_text_line_attaches_to_nearest():
    spans = [
        _span("t1", "wake.capture", component="satellite", t_start=1_000_000_000),
        _span("t1", "voice.asr", t_start=1_000_000_000),
        _span("t2", "wake.capture", component="satellite", t_start=2_000_000_000),
        _span("t2", "voice.asr", t_start=2_000_000_000),
    ]
    post_asr_lines = [(2_000_100_000, {"raw_transcript": "for t2"})]
    records = build_turn_records(
        clips=[], ground_truth={}, spans=spans,
        post_asr_lines=post_asr_lines, router_lines=[],
    )
    assert records["t1"].post_asr is None
    assert records["t2"].post_asr["raw_transcript"] == "for t2"


def _clip(turn_id):
    return ClipInfo(path=Path(f"20260913T080000Z_{turn_id}_c0.9000.wav"), turn_id=turn_id, ts="20260913T080000Z", confidence=0.9)


def test_span_only_turn_id_without_clip_or_wake_capture_is_dropped():
    spans = [
        _span("phantom", "orch.recv", t_start=1_000_000_000),
        _span("phantom", "voice.asr", t_start=1_000_000_000),
        _span("phantom", "resolver.candidates", component="resolver", t_start=1_000_000_000),
    ]
    records = build_turn_records(
        clips=[], ground_truth={}, spans=spans, post_asr_lines=[], router_lines=[],
    )
    assert "phantom" not in records


def test_turn_id_with_wake_capture_span_but_no_clip_is_kept():
    spans = [_span("t1", "wake.capture_after_boop", component="satellite")]
    records = build_turn_records(
        clips=[], ground_truth={}, spans=spans, post_asr_lines=[], router_lines=[],
    )
    assert set(records) == {"t1"}


def test_phantom_turn_does_not_steal_text_line_by_proximity():
    # The phantom's voice.asr anchor is nearer the post-ASR line than the
    # real turn's, so if phantoms survived until the proximity join they
    # would capture the line.
    spans = [
        _span("real", "wake.capture", component="satellite", t_start=1_000_000_000),
        _span("real", "voice.asr", t_start=1_000_000_000),
        _span("phantom", "voice.asr", t_start=1_900_000_000),
    ]
    records = build_turn_records(
        clips=[], ground_truth={}, spans=spans,
        post_asr_lines=[(2_000_000_000, {"raw_transcript": "resume"})], router_lines=[],
    )
    assert set(records) == {"real"}
    assert records["real"].post_asr == {"raw_transcript": "resume"}


def test_orphan_span_turn_ids_lists_dropped_phantoms():
    from turns import orphan_span_turn_ids

    spans = [
        _span("real", "wake.capture", component="satellite"),
        _span("phantom", "orch.recv"),
        _span("phantom", "voice.asr"),
        _span("clipped", "orch.recv"),
        _span("", "orch.recv"),
    ]
    assert orphan_span_turn_ids(clips=[_clip("clipped")], spans=spans) == {"phantom"}


def test_turnless_near_miss_span_is_neither_a_turn_nor_an_orphan():
    # wake.near_miss is turn-less (turn_id "") by spec (wake-near-miss-logging).
    from turns import orphan_span_turn_ids

    spans = [
        _span("real", "wake.capture", component="satellite"),
        _span("", "wake.near_miss", component="satellite",
              attrs={"wake_confidence": 0.41, "fire_threshold": 0.72}),
    ]
    records = build_turn_records(
        clips=[], ground_truth={}, spans=spans, post_asr_lines=[], router_lines=[],
    )
    assert set(records) == {"real"}
    assert orphan_span_turn_ids(clips=[], spans=spans) == set()
