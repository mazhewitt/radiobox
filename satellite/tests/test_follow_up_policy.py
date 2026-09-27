"""Table tests for the pure follow-up rules in turn_policy.py."""
import pytest

from turn_policy import (
    SIGNAL_CLARIFICATION,
    SIGNAL_REPROMPT,
    ArmAction,
    choose_follow_up_signal,
    declines_reprompt,
    decide_pending_arm,
)


@pytest.mark.parametrize(
    "reprompt, followup, window, expected",
    [
        (True, False, None, SIGNAL_REPROMPT),
        (True, True, 5000, SIGNAL_REPROMPT),  # reprompt checked first
        (True, True, None, SIGNAL_REPROMPT),
        (None, True, 5000, SIGNAL_CLARIFICATION),
        (False, True, 1, SIGNAL_CLARIFICATION),
        (False, True, 0, None),
        (False, True, -5, None),
        (False, True, "5000", None),
        (False, True, 5000.0, None),
        (False, True, None, None),
        (False, False, 5000, None),
        (None, None, None, None),
    ],
)
def test_choose_follow_up_signal(reprompt, followup, window, expected):
    assert choose_follow_up_signal(reprompt, followup, window) == expected


@pytest.mark.parametrize(
    "is_reprompt, allow, expected",
    [
        (True, False, True),
        (True, True, False),
        (False, False, False),
        (False, True, False),
    ],
)
def test_declines_reprompt(is_reprompt, allow, expected):
    assert declines_reprompt(is_reprompt, allow) is expected


@pytest.mark.parametrize(
    "armed, superseded, expired, is_reprompt, expected",
    [
        (False, False, False, False, ArmAction.NONE),
        (True, True, False, True, ArmAction.DROP_SUPERSEDED),
        (True, True, True, False, ArmAction.DROP_SUPERSEDED),
        (True, False, True, True, ArmAction.NONE),
        (True, False, True, False, ArmAction.NONE),
        (True, False, False, True, ArmAction.RUN_REPROMPT_WINDOW),
        (True, False, False, False, ArmAction.RUN_CLARIFICATION_WINDOW),
    ],
)
def test_decide_pending_arm(armed, superseded, expired, is_reprompt, expected):
    assert (
        decide_pending_arm(
            armed=armed, superseded=superseded, expired=expired, is_reprompt=is_reprompt
        )
        is expected
    )
