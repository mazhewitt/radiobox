"""Table tests for ``turn_policy.follow_up_step`` — the no-wake follow-up
window state machine (``windows._run_follow_up_window`` is the driver).

Every phase x event the loop handles, including both give-up (timeout) paths
with and without an open listen window, and rejection of unhandled pairs.
"""
import pytest

from turn_policy import (
    FollowUpAction as A,
    FollowUpActionKind as K,
    FollowUpEvent as E,
    FollowUpEventKind as EK,
    FollowUpPhase as P,
    FollowUpState,
    follow_up_start,
    follow_up_step,
)

CANCEL = (A(K.CANCEL_LISTEN),)


def _state(phase, *, cancel=True, patience=4000):
    return FollowUpState(phase, patience, cancel)


# (id, phase, cancel_on_timeout, event, expected_phase, expected_actions)
CASES = [
    ("head_deadline_open", P.AT_LOOP_HEAD, True,
     E(EK.DEADLINE_CHECK, deadline_passed=False), P.PREPARING, (A(K.RESET_VAD),)),
    ("head_deadline_passed_alsa_cancels", P.AT_LOOP_HEAD, True,
     E(EK.DEADLINE_CHECK, deadline_passed=True), P.TIMED_OUT, CANCEL),
    ("head_deadline_passed_fixture_no_cancel", P.AT_LOOP_HEAD, False,
     E(EK.DEADLINE_CHECK, deadline_passed=True), P.TIMED_OUT, ()),
    ("remaining_zero_times_out", P.PREPARING, True,
     E(EK.REMAINING, remaining_ms=0), P.TIMED_OUT, CANCEL),
    ("remaining_negative_fixture", P.PREPARING, False,
     E(EK.REMAINING, remaining_ms=-5), P.TIMED_OUT, ()),
    ("remaining_below_patience_caps_capture", P.PREPARING, True,
     E(EK.REMAINING, remaining_ms=1500), P.CAPTURING,
     (A(K.CAPTURE, no_speech_ms=1500),)),
    ("remaining_above_patience_uses_patience", P.PREPARING, True,
     E(EK.REMAINING, remaining_ms=9000), P.CAPTURING,
     (A(K.CAPTURE, no_speech_ms=4000),)),
    ("remaining_equal_patience", P.PREPARING, True,
     E(EK.REMAINING, remaining_ms=4000), P.CAPTURING,
     (A(K.CAPTURE, no_speech_ms=4000),)),
    ("captured_eof_alsa_gives_up", P.CAPTURING, True,
     E(EK.CAPTURED, captured=False), P.TIMED_OUT, CANCEL),
    ("captured_eof_fixture_gives_up_silently", P.CAPTURING, False,
     E(EK.CAPTURED, captured=False, speech_seen=True), P.TIMED_OUT, ()),
    ("captured_no_speech_loops", P.CAPTURING, True,
     E(EK.CAPTURED, captured=True, speech_seen=False), P.AT_LOOP_HEAD, ()),
    ("captured_speech_but_bailed_loops", P.CAPTURING, True,
     E(EK.CAPTURED, captured=True, speech_seen=True, no_speech_bailed=True),
     P.AT_LOOP_HEAD, ()),
    ("captured_speech_dispatches", P.CAPTURING, True,
     E(EK.CAPTURED, captured=True, speech_seen=True), P.DISPATCHING,
     (A(K.DISPATCH),)),
    ("dispatched_resolving_reply_closes", P.DISPATCHING, True,
     E(EK.DISPATCHED, expecting_followup=False), P.RESOLVED, ()),
    ("dispatched_discard_rearms", P.DISPATCHING, True,
     E(EK.DISPATCHED, expecting_followup=True), P.AT_LOOP_HEAD, ()),
]


@pytest.mark.parametrize(
    "phase,cancel,event,want_phase,want_actions",
    [c[1:] for c in CASES],
    ids=[c[0] for c in CASES],
)
def test_follow_up_step_table(phase, cancel, event, want_phase, want_actions):
    state = _state(phase, cancel=cancel)
    new_state, actions = follow_up_step(state, event)
    assert new_state.phase is want_phase
    assert actions == want_actions
    # patience / cancel facts ride through unchanged
    assert (new_state.patience_ms, new_state.cancel_listen_on_timeout) == (4000, cancel)


@pytest.mark.parametrize("phase", [P.AT_LOOP_HEAD, P.PREPARING, P.CAPTURING, P.DISPATCHING, P.RESOLVED, P.TIMED_OUT])
@pytest.mark.parametrize("kind", list(EK))
def test_unhandled_phase_event_pairs_raise(phase, kind):
    handled = {
        (P.AT_LOOP_HEAD, EK.DEADLINE_CHECK),
        (P.PREPARING, EK.REMAINING),
        (P.CAPTURING, EK.CAPTURED),
        (P.DISPATCHING, EK.DISPATCHED),
    }
    if (phase, kind) in handled:
        pytest.skip("handled pair — covered by the table")
    with pytest.raises(ValueError):
        follow_up_step(_state(phase), E(kind))


@pytest.mark.parametrize(
    "vad,second,open_,want",
    [(1500, 4000, True, 4000), (5000, 4000, False, 5000), (3000, 3000, True, 3000)],
)
def test_follow_up_start(vad, second, open_, want):
    s = follow_up_start(
        vad_no_speech_ms=vad, second_window_no_speech_ms=second, listen_window_open=open_
    )
    assert s == FollowUpState(P.AT_LOOP_HEAD, want, open_)
