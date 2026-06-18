"""Unit tests for the pure wake-turn policy (turn_policy.py).

These exercise the no-speech-bail decision tree and the cue-suppression
rules as a plain input->TurnAction table, with no audio, no HTTP, and no
fixtures. The behaviour encoded here is the contract from the
`wake-word-loop` spec:

- "No-speech bail-out runs the rescue / boop-then-listen decision tree"
- "Preroll-rescue for short one-shot commands"
- "Late-boop cue and boop-then-listen second window"
- "Satellite signals orchestrator when listen window ends without dispatch"
- "Speech-end tick and deferred speech ack" (tick/ack suppression rules)

run_loop is the driver: it builds the facts, calls these functions, and
executes the returned TurnAction's effects. The effects (which WAV to
build, which log line, the trace spans) stay in the driver; the *decision*
lives here.
"""
from turn_policy import (
    ActionKind,
    FirstWindowFacts,
    SecondWindowFacts,
    WavSource,
    decide_after_first_window,
    decide_after_second_window,
)


def _first(
    *,
    input_mode="alsa",
    speech_seen=False,
    no_speech_bailed=False,
    captured=False,
    late_boop_available=True,
) -> FirstWindowFacts:
    return FirstWindowFacts(
        input_mode=input_mode,
        speech_seen=speech_seen,
        no_speech_bailed=no_speech_bailed,
        captured=captured,
        late_boop_available=late_boop_available,
    )


def _second(*, speech_seen=False, no_speech_bailed=False, captured=False) -> SecondWindowFacts:
    return SecondWindowFacts(
        speech_seen=speech_seen,
        no_speech_bailed=no_speech_bailed,
        captured=captured,
    )


# --- Main branch: speech captured ------------------------------------------


def test_speech_captured_alsa_dispatches_preroll_plus_capture_with_both_cues():
    action = decide_after_first_window(
        _first(speech_seen=True, no_speech_bailed=False, captured=True)
    )
    assert action.kind == ActionKind.DISPATCH
    assert action.wav_source == WavSource.PREROLL_PLUS_CAPTURE
    assert action.play_tick is True
    assert action.schedule_ack is True
    assert action.cancel_listen is False


def test_speech_captured_fixture_mode_same_dispatch_and_cues():
    # Per spec "Fixture mode skips /listening/start and dispatches with tick
    # attempt": the policy decision is identical; the driver handles the
    # fixture WAV assembly and the synchronous dispatch.
    action = decide_after_first_window(
        _first(input_mode="fixture", speech_seen=True, captured=True)
    )
    assert action.kind == ActionKind.DISPATCH
    assert action.wav_source == WavSource.PREROLL_PLUS_CAPTURE
    assert action.play_tick is True
    assert action.schedule_ack is True


def test_speech_seen_but_nothing_captured_is_nothing():
    action = decide_after_first_window(
        _first(speech_seen=True, no_speech_bailed=False, captured=False)
    )
    assert action.kind == ActionKind.NOTHING
    assert action.cancel_listen is False


# --- No-speech bail collapses to boop-then-listen (post-AEC) ---------------
#
# The preroll-rescue path (PREROLL_ONLY) was removed once hardware AEC
# stabilised the Pi preroll: the rare wake-fired-late short command now falls
# to the boop-then-listen second window (the user re-states after the "go
# ahead" cue), so EVERY first-window no-speech bail in alsa mode goes to the
# second window (regardless of what was in the preroll or whether playback
# was active). The deliberate 500 ms first-window bail is unchanged.


def test_no_speech_bail_always_opens_second_window_even_with_preroll_voice():
    # Formerly a preroll-rescue (voiced speech in the post-wake preroll); now
    # there is no rescue branch — it opens the second window like any bail.
    action = decide_after_first_window(_first(no_speech_bailed=True))
    assert action.kind == ActionKind.OPEN_SECOND_WINDOW
    assert action.wav_source == WavSource.NONE
    assert action.cancel_listen is False


def test_no_speech_bail_opens_second_window_regardless_of_prior_playback():
    # The `was_playing` gate is gone (AEC cleans the captured preroll).
    action = decide_after_first_window(_first(no_speech_bailed=True))
    assert action.kind == ActionKind.OPEN_SECOND_WINDOW


def test_preroll_only_wav_source_is_retired():
    # The PREROLL_ONLY rescue WAV source no longer exists.
    assert not hasattr(WavSource, "PREROLL_ONLY")


# --- Late-boop / give-up ----------------------------------------------------


def test_no_speech_with_boop_available_opens_second_window():
    action = decide_after_first_window(
        _first(no_speech_bailed=True, late_boop_available=True)
    )
    assert action.kind == ActionKind.OPEN_SECOND_WINDOW
    assert action.cancel_listen is False


def test_no_speech_with_boop_missing_gives_up_and_cancels():
    # Spec "First-window no-speech POSTs cancel when late-boop is suppressed".
    action = decide_after_first_window(
        _first(no_speech_bailed=True, late_boop_available=False)
    )
    assert action.kind == ActionKind.GIVE_UP
    assert action.cancel_listen is True


def test_no_speech_bailed_overrides_speech_seen():
    # Code condition is `no_speech_bailed or not speech_seen` -> bail path.
    action = decide_after_first_window(
        _first(speech_seen=True, no_speech_bailed=True, late_boop_available=True)
    )
    assert action.kind == ActionKind.OPEN_SECOND_WINDOW


def test_fixture_mode_no_speech_is_nothing_no_cancel():
    # Fixture mode never POSTed /listening/start, so there is nothing to
    # cancel; no rescue and no boop (both require alsa).
    action = decide_after_first_window(
        _first(input_mode="fixture", no_speech_bailed=True, late_boop_available=True)
    )
    assert action.kind == ActionKind.NOTHING
    assert action.cancel_listen is False


# --- Second window ----------------------------------------------------------


def test_second_window_speech_dispatches_capture_only_no_cues():
    # Spec "Tick is suppressed on after-boop second-window dispatch": no tick,
    # no ack, no preroll.
    action = decide_after_second_window(
        _second(speech_seen=True, no_speech_bailed=False, captured=True)
    )
    assert action.kind == ActionKind.DISPATCH
    assert action.wav_source == WavSource.CAPTURE_ONLY
    assert action.play_tick is False
    assert action.schedule_ack is False
    assert action.cancel_listen is False


def test_second_window_no_speech_gives_up_and_cancels():
    # Spec "After-boop no-speech POSTs /listening/cancel".
    action = decide_after_second_window(
        _second(speech_seen=False, no_speech_bailed=True, captured=False)
    )
    assert action.kind == ActionKind.GIVE_UP
    assert action.cancel_listen is True


def test_second_window_bailed_gives_up_even_with_speech_seen():
    action = decide_after_second_window(
        _second(speech_seen=True, no_speech_bailed=True, captured=True)
    )
    assert action.kind == ActionKind.GIVE_UP
    assert action.cancel_listen is True


def test_second_window_speech_but_no_capture_gives_up():
    action = decide_after_second_window(
        _second(speech_seen=True, no_speech_bailed=False, captured=False)
    )
    assert action.kind == ActionKind.GIVE_UP
    assert action.cancel_listen is True
