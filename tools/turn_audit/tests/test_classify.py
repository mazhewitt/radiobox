from classify import classify_turn
from span_parse import Span
from turns import TurnRecord


def _span(stage, component="orchestrator", ok=True, attrs=None, turn_id="t1"):
    return Span(
        schema="radiobox.span/v1", turn_id=turn_id, component=component,
        stage=stage, t_start_unix_ns=1, dur_ms=1, ok=ok, attrs=attrs or {},
    )


def _record(**kw):
    rec = TurnRecord(turn_id="t1")
    rec.ground_truth = kw.get("ground_truth", "")
    rec.spans = kw.get("spans", [])
    rec.post_asr = kw.get("post_asr")
    rec.router = kw.get("router")
    return rec


def test_courtesy_phrase_is_non_command():
    rec = _record(ground_truth="Thank you.")
    result = classify_turn(rec)
    assert result.bucket == "non_command"


def test_wake_phrase_only_is_non_command():
    rec = _record(
        ground_truth="Jarvis.",
        spans=[_span("orch.recv", attrs={"skill": None})],
        post_asr={"raw_transcript": "jarvis.", "stripped_transcript": ""},
    )
    result = classify_turn(rec)
    assert result.bucket == "non_command"


def test_no_orchestrator_activity_and_no_bail_is_non_command():
    rec = _record(ground_truth="and put")
    result = classify_turn(rec)
    assert result.bucket == "non_command"


# spec: turn-audit/vad-bail-failure-requires-audible-speech-in-the-clip
def test_vad_bail_both_windows_with_audible_speech_is_failure():
    rec = _record(
        ground_truth="this regime.",  # garbled "jarvis resume", real speech
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": True}),
            _span("wake.capture_after_boop", component="satellite", attrs={"vad_no_speech_bailed": True}),
        ],
    )
    result = classify_turn(rec)
    assert result.bucket == "failure:vad-bail"


# spec: turn-audit/both-windows-bail-with-no-audible-speech-is-a-non-command
def test_vad_bail_both_windows_but_no_audible_speech_is_non_command():
    rec = _record(
        ground_truth="",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": True}),
            _span("wake.capture_after_boop", component="satellite", attrs={"vad_no_speech_bailed": True}),
        ],
    )
    result = classify_turn(rec)
    assert result.bucket == "non_command"


def test_asr_divergence_when_window1_not_bailed_and_transcripts_diverge():
    # No command keyword in either transcript, so the misroute check can't
    # preempt this -- content genuinely disagrees between ground truth and
    # prod ASR.
    rec = _record(
        ground_truth="play music fashion film by charli xcx",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", attrs={"skill": "spotify", "outcome": "unknown_entity"}),
        ],
        post_asr={"raw_transcript": "totally unrelated garbled nonsense words", "stripped_transcript": "totally unrelated garbled nonsense words"},
    )
    result = classify_turn(rec)
    assert result.bucket == "failure:asr-divergence"


def test_asr_divergence_tolerates_minor_word_form_variance():
    rec = _record(
        ground_truth="Jarvis increase volume.",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", attrs={"skill": "playback-control"}),
        ],
        post_asr={"raw_transcript": "great jarvis, increased volume.", "stripped_transcript": "great jarvis, increased volume."},
    )
    result = classify_turn(rec)
    assert result.bucket != "failure:asr-divergence"


def test_asr_divergence_not_checked_when_window1_bailed():
    # window1 bailed -> prod ASR ran on window2 audio the clip doesn't
    # contain, so a clip-vs-prod mismatch here is meaningless and must not
    # be flagged as asr-divergence.
    rec = _record(
        ground_truth="Thank you, Jarvis.",  # clip audio unrelated to window2
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": True}),
            _span("wake.capture_after_boop", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", attrs={"skill": "timer"}),
        ],
        post_asr={"raw_transcript": "forward wine, 25 minutes.", "stripped_transcript": "forward wine, 25 minutes."},
    )
    result = classify_turn(rec)
    assert result.bucket != "failure:asr-divergence"


# spec: turn-audit/a-clean-routed-outcome-overrides-an-asr-divergence-signal
def test_asr_divergence_not_flagged_when_turn_cleanly_succeeded():
    # Clip ground truth can diverge sharply from prod's own transcript of
    # the same audio (large-v3 vs small.en word-level variance) even when
    # the turn routed and completed cleanly -- a clean ok=True/no-outcome
    # recv is the stronger signal that it actually worked.
    rec = _record(
        ground_truth="job is playing with your phone.",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", ok=True, attrs={"skill": "bbc", "route_path": "picker_routed"}),
        ],
        post_asr={"raw_transcript": "good job, it was a play radio 4.", "stripped_transcript": "good job, it was a play radio 4."},
    )
    result = classify_turn(rec)
    assert result.bucket == "success"


# spec: turn-audit/misroute-flags-a-keyword-skill-mismatch
def test_misroute_keyword_mismatch():
    rec = _record(
        ground_truth="Jarvis increase volume.",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", attrs={"skill": "bbc", "route_path": "picker_routed"}),
        ],
        post_asr={"raw_transcript": "great jarvis, increased volume.", "stripped_transcript": "great jarvis, increased volume."},
    )
    result = classify_turn(rec)
    assert result.bucket == "failure:misroute"
    assert "volume" in result.reason


def test_misroute_seek_routed_to_timer():
    rec = _record(
        ground_truth="",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": True}),
            _span("wake.capture_after_boop", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", attrs={"skill": "timer", "route_path": "picker_routed"}),
        ],
        post_asr={"raw_transcript": "forward wine, 25 minutes.", "stripped_transcript": "forward wine, 25 minutes."},
    )
    result = classify_turn(rec)
    assert result.bucket == "failure:misroute"


def test_skill_error_outcome():
    rec = _record(
        ground_truth="play music fashion film on spotify",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", ok=False, attrs={"skill": "spotify", "outcome": "unknown_entity"}),
            _span("orch.tts.error", ok=True),
        ],
        post_asr={"raw_transcript": "play music fashion film on spotify", "stripped_transcript": "play music fashion film on spotify"},
    )
    result = classify_turn(rec)
    assert result.bucket == "failure:skill-error"
    assert "unknown_entity" in result.reason


def test_tts_error_when_no_clearer_cause():
    rec = _record(
        ground_truth="play radio 4",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", ok=False, attrs={"skill": "bbc", "route_path": "regex"}),
            _span("orch.tts.error", ok=False),
        ],
        post_asr={"raw_transcript": "play radio 4", "stripped_transcript": "play radio 4"},
    )
    result = classify_turn(rec)
    assert result.bucket == "failure:tts-error"


def test_success():
    rec = _record(
        ground_truth="play radio 4",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("orch.recv", ok=True, attrs={"skill": "bbc", "route_path": "regex"}),
        ],
        post_asr={"raw_transcript": "play radio 4", "stripped_transcript": "play radio 4"},
    )
    result = classify_turn(rec)
    assert result.bucket == "success"


def test_state_change_salvaged_span_visible_on_record():
    rec = _record(
        ground_truth="start a 5 minute timer",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("voice.intent", attrs={"state_change.salvaged": True}),
            _span("orch.recv", ok=True, attrs={"skill": "timer"}),
        ],
        post_asr={"raw_transcript": "start a 5 minute timer", "stripped_transcript": "start a 5 minute timer"},
    )
    assert rec.span("voice.intent").attrs["state_change.salvaged"] is True
    result = classify_turn(rec)
    assert result.bucket == "success"


def test_salvaged_but_misrouted_turn_still_buckets_as_misroute():
    # Taxonomy decision (classify.py module docstring): the classifier
    # scores intent fulfilment, not "did the orchestrator recover
    # gracefully". A salvaged prose-salvage action that landed on the
    # wrong skill is still a misroute failure -- state_change.salvaged
    # does not launder it into a success.
    rec = _record(
        ground_truth="forward 25 minutes",
        spans=[
            _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": False}),
            _span("voice.intent", attrs={"state_change.salvaged": True}),
            _span("orch.recv", ok=True, attrs={"skill": "timer", "route_path": "picker_routed"}),
        ],
        post_asr={"raw_transcript": "forward 25 minutes", "stripped_transcript": "forward 25 minutes"},
    )
    assert rec.span("voice.intent").attrs["state_change.salvaged"] is True
    result = classify_turn(rec)
    assert result.bucket == "failure:misroute"


# spec: turn-audit/a-courtesy-outcome-is-a-non-command-even-when-the-text-heuristic-misses
def test_courtesy_outcome_on_recv_is_non_command_by_the_pre_claim():
    # The orchestrator now terminates a courtesy turn in the claim phase and
    # stamps `outcome=courtesy` on orch.recv (.scratch/archive/courtesy-phrase-turns/
    # 01). That attribute -- not a text heuristic -- classifies the turn, and
    # it must not be read as a skill error by the error-outcome check.
    rec = _record(
        # "cheers" is in the orchestrator's closed set but NOT in this
        # module's text heuristic (COURTESY_PREFIXES) -- so only the span
        # attribute can classify this turn.
        ground_truth="Cheers.",
        spans=[_span("orch.recv", attrs={"skill": "courtesy", "outcome": "courtesy"})],
        post_asr={"raw_transcript": "cheers", "stripped_transcript": "cheers"},
    )
    result = classify_turn(rec)
    assert result.bucket == "non_command"
    assert "pre-claim" in result.reason


def test_clip_with_zero_spans_is_unobserved_not_non_command():
    from pathlib import Path
    from clips import ClipInfo

    rec = _record(ground_truth="play radio four")
    rec.clip = ClipInfo(path=Path("20260913T080000Z_t1_c0.9000.wav"), turn_id="t1", ts="20260913T080000Z", confidence=0.9)
    result = classify_turn(rec)
    assert result.bucket == "unobserved"
    assert result.reason == "no logs shipped for this turn (Loki gap)"


def test_clip_with_only_wake_capture_span_is_still_non_command():
    from pathlib import Path
    from clips import ClipInfo

    rec = _record(ground_truth="and put", spans=[_span("wake.capture", component="satellite")])
    rec.clip = ClipInfo(path=Path("20260913T080000Z_t1_c0.9000.wav"), turn_id="t1", ts="20260913T080000Z", confidence=0.9)
    result = classify_turn(rec)
    assert result.bucket == "non_command"
    assert result.reason == "no orchestrator activity recorded for this turn_id"


def test_real_turn_with_resolver_spans_classifies_as_before():
    base = [
        _span("wake.capture", component="satellite"),
        _span("orch.recv", attrs={"skill": "bbc_play", "route_path": "regex", "outcome": "ok"}),
    ]
    with_resolver = base + [_span("resolver.candidates", component="resolver"), _span("resolver.play_chosen", component="resolver", ok=False)]
    a = classify_turn(_record(ground_truth="play radio four", spans=base))
    b = classify_turn(_record(ground_truth="play radio four", spans=with_resolver))
    assert a == b
