import span_parse


# spec: turn-audit/bare-json-span-line-parses
def test_parses_bare_satellite_span_json():
    line = (
        '{"ts": "2026-07-24T18:06:03.851490380Z", "schema": "radiobox.span/v1", '
        '"turn_id": "0b15e7a1-86b8-4e1d-ab50-1ab6f47e7d41", "component": "satellite", '
        '"stage": "wake.capture", "t_start_unix_ns": 1784916363851490380, '
        '"dur_ms": 895, "ok": true, "attrs": {"wake_confidence": 0.9519, '
        '"vad_no_speech_bailed": false}}'
    )
    span = span_parse.parse_span_line(line)
    assert span is not None
    assert span.stage == "wake.capture"
    assert span.component == "satellite"
    assert span.turn_id == "0b15e7a1-86b8-4e1d-ab50-1ab6f47e7d41"
    assert span.ok is True
    assert span.attrs["wake_confidence"] == 0.9519
    assert span.attrs["vad_no_speech_bailed"] is False


def test_parses_bare_orchestrator_span_json():
    # Orchestrator lines observed via Loki/journald come through as bare
    # JSON, same as satellite -- confirm the same parser handles both.
    line = (
        '{"attrs":{"model":"gemma4:e4b-nvfp4","scope":"scoped","skill":"bbc"},'
        '"component":"orchestrator","dur_ms":689,"ok":false,'
        '"schema":"radiobox.span/v1","stage":"voice.intent",'
        '"t_start_unix_ns":1784916365213574061,'
        '"ts":"2026-07-24T18:06:05.902901314Z",'
        '"turn_id":"0b15e7a1-86b8-4e1d-ab50-1ab6f47e7d41"}'
    )
    span = span_parse.parse_span_line(line)
    assert span is not None
    assert span.stage == "voice.intent"
    assert span.ok is False
    assert span.attrs["skill"] == "bbc"


# spec: turn-audit/prefixed-and-ansi-coded-span-line-parses-the-same-way
def test_parses_orchestrator_span_with_tracing_prefix_and_ansi():
    # A raw terminal capture of a tracing line: level colour codes + a
    # `target:` prefix ahead of the JSON payload.
    inner = '{"schema":"radiobox.span/v1","turn_id":"abc123","component":"orchestrator","stage":"orch.recv","t_start_unix_ns":1,"dur_ms":5,"ok":true,"attrs":{"skill":"bbc"}}'
    line = f"2026-07-24T18:06:05.213340Z \x1b[32m INFO\x1b[0m radiobox_orchestrator::http::listen: {inner}"
    span = span_parse.parse_span_line(line)
    assert span is not None
    assert span.stage == "orch.recv"
    assert span.turn_id == "abc123"
    assert span.attrs["skill"] == "bbc"


# spec: turn-audit/non-span-line-returns-no-span
def test_non_span_line_returns_none():
    assert span_parse.parse_span_line("not json at all") is None
    assert span_parse.parse_span_line('{"schema": "something.else"}') is None
    assert span_parse.parse_span_line("") is None


def test_parse_post_asr_line():
    line = (
        "2026-07-24T18:06:05.213340Z  INFO radiobox_orchestrator::http::listen: "
        "[listen] post-ASR transcript ready source=wakeword "
        "raw_transcript=great jarvis, increased volume. "
        "stripped_transcript=great jarvis, increased volume. stripped=false"
    )
    fields = span_parse.parse_post_asr_line(line)
    assert fields is not None
    assert fields["source"] == "wakeword"
    assert fields["stripped"] == "false"
    assert "increased volume" in fields["raw_transcript"]


def test_parse_post_asr_line_with_fuzzy_fields():
    line = (
        "[listen] post-ASR transcript ready source=wakeword "
        "raw_transcript=my job is resume. stripped_transcript=resume. "
        "stripped=true stripped_fuzzy=true fuzzy_removed=my job is"
    )
    fields = span_parse.parse_post_asr_line(line)
    assert fields["stripped_fuzzy"] == "true"
    assert fields["fuzzy_removed"] == "my job is"


def test_parse_post_asr_line_returns_none_for_other_lines():
    assert span_parse.parse_post_asr_line("[router] turn routed skill=\"bbc\"") is None


def test_parse_router_line():
    line = (
        '2026-07-24T18:06:05.903434Z  INFO radiobox_orchestrator::skills: '
        '[router] turn routed route_path="picker_routed" picker_pick="bbc" '
        'picker_kind="classifier" skill="bbc" latency_ms=690'
    )
    fields = span_parse.parse_router_line(line)
    assert fields is not None
    assert fields["route_path"] == "picker_routed"
    assert fields["skill"] == "bbc"
    assert fields["latency_ms"] == "690"


def test_parse_router_line_returns_none_for_other_lines():
    assert span_parse.parse_router_line("[listen] post-ASR transcript ready x=1") is None
