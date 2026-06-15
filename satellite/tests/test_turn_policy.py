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

THRESHOLD_MS = 96  # mirrors DEFAULT_PREROLL_DISPATCH_SPEECH_MS


def _first(
    *,
    input_mode="alsa",
    speech_seen=False,
    no_speech_bailed=False,
    captured=False,
    preroll_has_data=True,
    post_wake_speech_ms=0,
    was_playing=False,
    hardware_aec=False,
    late_boop_available=True,
    dispatch_speech_threshold_ms=THRESHOLD_MS,
) -> FirstWindowFacts:
    return FirstWindowFacts(
        input_mode=input_mode,
        speech_seen=speech_seen,
        no_speech_bailed=no_speech_bailed,
        captured=captured,
        preroll_has_data=preroll_has_data,
        post_wake_speech_ms=post_wake_speech_ms,
        was_playing=was_playing,
        hardware_aec=hardware_aec,
        late_boop_available=late_boop_available,
        dispatch_speech_threshold_ms=dispatch_speech_threshold_ms,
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


# --- Preroll-rescue ---------------------------------------------------------


def test_preroll_rescue_when_not_playing_and_enough_speech():
    action = decide_after_first_window(
        _first(
            no_speech_bailed=True,
            preroll_has_data=True,
            was_playing=False,
            post_wake_speech_ms=THRESHOLD_MS,
        )
    )
    assert action.kind == ActionKind.DISPATCH
    assert action.wav_source == WavSource.PREROLL_ONLY
    # No user-anchored speech-end -> no tick, but the deferred ack IS scheduled.
    assert action.play_tick is False
    assert action.schedule_ack is True
    assert action.cancel_listen is False


def test_preroll_rescue_allowed_during_playback_with_hardware_aec():
    action = decide_after_first_window(
        _first(
            no_speech_bailed=True,
            was_playing=True,
            hardware_aec=True,
            post_wake_speech_ms=THRESHOLD_MS,
        )
    )
    assert action.kind == ActionKind.DISPATCH
    assert action.wav_source == WavSource.PREROLL_ONLY


def test_preroll_rescue_suppressed_during_playback_without_hardware_aec():
    # Spec "Rescue suppressed when audio was playing": falls through to boop.
    action = decide_after_first_window(
        _first(
            no_speech_bailed=True,
            was_playing=True,
            hardware_aec=False,
            post_wake_speech_ms=THRESHOLD_MS,
            late_boop_available=True,
        )
    )
    assert action.kind == ActionKind.OPEN_SECOND_WINDOW


def test_preroll_rescue_not_fired_when_speech_below_threshold():
    action = decide_after_first_window(
        _first(
            no_speech_bailed=True,
            was_playing=False,
            post_wake_speech_ms=THRESHOLD_MS - 1,
            late_boop_available=True,
        )
    )
    assert action.kind == ActionKind.OPEN_SECOND_WINDOW


def test_preroll_rescue_not_fired_when_preroll_empty():
    action = decide_after_first_window(
        _first(
            no_speech_bailed=True,
            preroll_has_data=False,
            post_wake_speech_ms=THRESHOLD_MS,
            late_boop_available=True,
        )
    )
    assert action.kind == ActionKind.OPEN_SECOND_WINDOW


# --- Late-boop / give-up ----------------------------------------------------


def test_no_speech_with_boop_available_opens_second_window():
    action = decide_after_first_window(
        _first(no_speech_bailed=True, post_wake_speech_ms=0, late_boop_available=True)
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
