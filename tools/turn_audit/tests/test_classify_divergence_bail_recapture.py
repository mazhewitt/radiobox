from classify import classify_turn
from span_parse import Span
from turns import TurnRecord


def _span(stage, component="orchestrator", ok=True, attrs=None, turn_id="t1"):
    return Span(
        schema="radiobox.span/v1", turn_id=turn_id, component=component,
        stage=stage, t_start_unix_ns=1, dur_ms=1, ok=ok, attrs=attrs or {},
    )


def _bail_then_recapture_record(window1_bailed):
    # A non-clean recv (ok=False, no outcome) so the clean-outcome override
    # cannot be what keeps the turn out of the asr-divergence bucket.
    rec = TurnRecord(turn_id="t1")
    rec.ground_truth = "um hang on a second"  # window-1-only clip audio
    rec.spans = [
        _span("wake.capture", component="satellite", attrs={"vad_no_speech_bailed": window1_bailed}),
        _span("wake.capture_after_boop", component="satellite", attrs={"vad_no_speech_bailed": False}),
        _span("orch.recv", ok=False, attrs={"skill": "bbc"}),
    ]
    rec.post_asr = {
        "raw_transcript": "play radio four please.",
        "stripped_transcript": "play radio four please.",
    }
    rec.router = None
    return rec


# spec: turn-audit/asr-divergence-is-not-checked-across-a-bail-then-recapture-boundary
def test_divergence_not_compared_across_bail_then_recapture_with_non_clean_recv():
    result = classify_turn(_bail_then_recapture_record(window1_bailed=True))
    assert result.bucket != "failure:asr-divergence"

    # Control: the same transcripts without the window-1 bail ARE compared,
    # so the bail alone is what exempts the turn above.
    control = classify_turn(_bail_then_recapture_record(window1_bailed=False))
    assert control.bucket == "failure:asr-divergence"
