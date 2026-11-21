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

wake_turn.py (first window) and windows.py (second window) are the
drivers: they build the facts, calls these functions, and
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
    relaxed_gate_only=False,
) -> FirstWindowFacts:
    return FirstWindowFacts(
        input_mode=input_mode,
        speech_seen=speech_seen,
        no_speech_bailed=no_speech_bailed,
        captured=captured,
        late_boop_available=late_boop_available,
        # Raw facts that make the policy derive relaxed_gate_only.
        speech_ms=0,
        vad_min_speech_ms=250 if relaxed_gate_only else 0,
        preroll_boundary_speech=relaxed_gate_only,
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


def test_dispatch_resting_only_on_the_relaxed_gate_holds_the_tick():
    """`.scratch/boop-then-nothing-listens/01`, VM test 2026-07-30: the user
    heard "hey jarvis" → tick → boop. The tick says "got your command" and the
    boop, 600 ms later, says "go ahead" — two cues that contradict each other.

    The tick fires at speech-end, before ASR, so the satellite cannot know the
    capture was wake-phrase-only. What it DOES know is whether the live window
    met the normal min-speech bar on its own or only cleared it because the
    preroll boundary vouched for it. That signal cannot separate a bare wake
    word from a short command — voice-reliability/02 proved as much — but here
    it does not have to: being wrong costs a missing tick, not a lost turn,
    and the turn still has the deferred ack behind it. So the ambiguous case
    stays silent and lets the outcome (an answer, or the boop) speak.
    """
    action = decide_after_first_window(
        _first(
            speech_seen=True,
            no_speech_bailed=False,
            captured=True,
            relaxed_gate_only=True,
        )
    )
    assert action.kind == ActionKind.DISPATCH, "still dispatches — only the cue changes"
    assert action.wav_source == WavSource.PREROLL_PLUS_CAPTURE
    assert action.play_tick is False, "no 'got it' cue for a capture that may be wake-only"
    assert action.schedule_ack is True, (
        "the deferred ack stays: on a real short command it is the feedback "
        "the tick would have given, and a re-prompt's boop cancels it anyway"
    )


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


# spec: wake-word-loop/tick-is-suppressed-on-after-boop-second-window-dispatch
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


# --- Raw first-window facts (seam S4): the policy derives the relaxed gate,
# --- the no-speech path and window 1's min-speech itself. Rows pinned from
# --- the pre-S4 driver in wake_turn.py (alsa-only boundary mechanism;
# --- relaxed = boundary speech and speech_ms < vad_min_speech_ms).

import pytest  # noqa: E402

from turn_policy import (  # noqa: E402
    preroll_boundary_applies,
    window1_min_speech_ms,
)

_MIN = 250


# spec: wake-word-loop/the-relaxed-min-speech-gate-and-priming-are-alsa-only-fixture-mode-is-unaffected
@pytest.mark.parametrize("input_mode", ["alsa", "fixture"])
@pytest.mark.parametrize("boundary", [True, False])
@pytest.mark.parametrize("speech_ms", [_MIN - 1, _MIN, _MIN + 1])
def test_first_window_raw_facts_table(input_mode, boundary, speech_ms):
    alsa = input_mode == "alsa"
    # The driver only ever runs the boundary probe in alsa mode.
    assert preroll_boundary_applies(input_mode) is alsa
    effective_boundary = boundary and alsa
    assert window1_min_speech_ms(
        input_mode=input_mode,
        preroll_boundary_speech=boundary,
        vad_min_speech_ms=_MIN,
    ) == (0 if effective_boundary else _MIN)

    facts = FirstWindowFacts(
        input_mode=input_mode,
        speech_seen=True,
        no_speech_bailed=False,
        captured=True,
        late_boop_available=True,
        speech_ms=speech_ms,
        vad_min_speech_ms=_MIN,
        preroll_boundary_speech=boundary,
    )
    expected_relaxed = effective_boundary and speech_ms < _MIN
    assert facts.relaxed_gate_only is expected_relaxed
    assert facts.on_no_speech_path is False
    action = decide_after_first_window(facts)
    assert action.kind == ActionKind.DISPATCH
    assert action.wav_source == WavSource.PREROLL_PLUS_CAPTURE
    assert action.play_tick is (not expected_relaxed)
    assert action.schedule_ack is True


@pytest.mark.parametrize(
    "speech_seen,no_speech_bailed,expected",
    [(True, False, False), (True, True, True), (False, False, True), (False, True, True)],
)
def test_first_window_on_no_speech_path(speech_seen, no_speech_bailed, expected):
    facts = FirstWindowFacts(
        input_mode="alsa",
        speech_seen=speech_seen,
        no_speech_bailed=no_speech_bailed,
        captured=True,
        late_boop_available=True,
    )
    assert facts.on_no_speech_path is expected


# ---------------------------------------------------------------------------
# plan_second_window — boop / gate-wait / drain sequencing + window sizing
# (architecture-debt-survey/09 seam S5). Values pinned from the pre-extraction
# windows.py: 250 ms drain; patience = max(vad_no_speech_ms,
# second_window_no_speech_ms); frames = capture_frames + patience worth of
# 1280-sample frames at 16 kHz (floor).
# ---------------------------------------------------------------------------
import pytest  # noqa: E402

from turn_policy import SecondWindowPlanFacts, plan_second_window  # noqa: E402


@pytest.mark.parametrize(
    "reprompt, vad_ms, second_ms, capture_frames, "
    "cue, gate_wait, no_speech_ms, max_frames, allow_reprompt",
    [
        # second-window patience dominates (prod-like 6000 vs 1500)
        (False, 1500, 6000, 50, "late_boop", True, 6000, 125, True),
        (True, 1500, 6000, 50, None, False, 6000, 125, False),
        # first-window patience dominates
        (False, 8000, 6000, 50, "late_boop", True, 8000, 150, True),
        (True, 8000, 6000, 50, None, False, 8000, 150, False),
        # floor division: 1000 ms = 12.5 frames -> 12
        (False, 1000, 1000, 10, "late_boop", True, 1000, 22, True),
        (True, 1000, 1000, 10, None, False, 1000, 22, False),
        # equal patience, zero command budget
        (False, 3000, 3000, 0, "late_boop", True, 3000, 37, True),
        (True, 3000, 3000, 0, None, False, 3000, 37, False),
    ],
)
def test_plan_second_window_table(
    reprompt, vad_ms, second_ms, capture_frames,
    cue, gate_wait, no_speech_ms, max_frames, allow_reprompt,
):
    plan = plan_second_window(
        SecondWindowPlanFacts(
            reprompt=reprompt,
            vad_no_speech_ms=vad_ms,
            second_window_no_speech_ms=second_ms,
            capture_frames=capture_frames,
            sample_rate=16000,
            frame_samples=1280,
        )
    )
    assert plan.cue == cue
    assert plan.wait_for_warmup_gate is gate_wait
    assert plan.drain_ms == 250
    assert plan.no_speech_ms == no_speech_ms
    assert plan.max_frames == max_frames
    assert plan.allow_reprompt is allow_reprompt


def test_window1_grace_800_leaves_window2_and_follow_up_patience_unchanged():
    """.scratch/satellite-post-wake-endpointing/01: only window 1 moves to
    800 ms; the after-boop window and the follow-up keep the 6000 ms
    second-window patience."""
    import config
    from turn_policy import follow_up_start

    assert config.DEFAULT_VAD_NO_SPEECH_MS == 800
    assert config.DEFAULT_SECOND_WINDOW_NO_SPEECH_MS == 6000
    import dataclasses

    defaults = {f.name: f.default for f in dataclasses.fields(config.Config)}
    vad_ms = defaults["vad_no_speech_ms"]
    second_ms = defaults["second_window_no_speech_ms"]
    assert vad_ms == 800
    plan = plan_second_window(
        SecondWindowPlanFacts(
            reprompt=False,
            vad_no_speech_ms=vad_ms,
            second_window_no_speech_ms=second_ms,
            capture_frames=50,
            sample_rate=16000,
            frame_samples=1280,
        )
    )
    assert plan.no_speech_ms == 6000
    state = follow_up_start(
        vad_no_speech_ms=vad_ms,
        second_window_no_speech_ms=second_ms,
        listen_window_open=True,
    )
    assert state.patience_ms == 6000


# --- deferred-ack-then-silence/01: retract an unkept deferred ack --------

from turn_policy import decide_ack_retraction, quiets_pending_ack


def test_retracts_when_ack_fired_and_reply_is_silent_no_route():
    assert decide_ack_retraction(
        ack_fired=True, silent_no_route=True, arms_follow_up=False, superseded=False
    )


def test_ack_did_not_fire_stays_silent():
    assert not decide_ack_retraction(
        ack_fired=False, silent_no_route=True, arms_follow_up=False, superseded=False
    )


def test_reply_with_speech_is_not_retracted():
    assert not decide_ack_retraction(
        ack_fired=True, silent_no_route=False, arms_follow_up=False, superseded=False
    )


def test_reply_arming_follow_up_is_not_retracted():
    assert not decide_ack_retraction(
        ack_fired=True, silent_no_route=True, arms_follow_up=True, superseded=False
    )


def test_newer_wake_supersedes_retraction():
    assert not decide_ack_retraction(
        ack_fired=True, silent_no_route=True, arms_follow_up=False, superseded=True
    )


def test_silent_no_route_quiets_a_pending_ack():
    assert quiets_pending_ack(silent_no_route=True, arms_follow_up=False)


def test_spoken_or_window_arming_reply_keeps_the_pending_ack():
    assert not quiets_pending_ack(silent_no_route=False, arms_follow_up=False)
    assert not quiets_pending_ack(silent_no_route=True, arms_follow_up=True)


# --- satellite-post-wake-endpointing/02: tts-less follow-up arm boops -------
#
# A continuation window (the orchestrator held a truncated "put eggs on
# the..." and armed a follow-up with NO spoken prompt) is cued by the
# satellite's listening boop, gated + drained exactly like the after-boop
# second window. A clarification whose prompt WAS spoken gets no cue.

from turn_policy import plan_follow_up_cue  # noqa: E402


def test_follow_up_without_a_spoken_prompt_boops_then_drains():
    plan = plan_follow_up_cue(prompt_spoken=False)
    assert plan.cue == "late_boop"
    assert plan.wait_for_warmup_gate is True
    assert plan.drain_ms == 250


def test_follow_up_after_a_spoken_prompt_has_no_cue_and_no_drain():
    plan = plan_follow_up_cue(prompt_spoken=True)
    assert plan.cue is None
    assert plan.wait_for_warmup_gate is False
    assert plan.drain_ms == 0
