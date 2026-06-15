"""Pure decision logic for a wake-triggered turn (the "turn policy").

A wake event runs through up to two VAD-endpointed capture windows. After
each window, the loop must decide what to do next given the facts of that
window. Those decisions — preroll-rescue, late-boop second window, the
tick/ack suppression rules, and when to cancel the orchestrator listen
window — are the most behaviour-critical and historically bug-prone part of
the wake loop (see the long-form rationale in the `wake-word-loop` spec).

This module isolates them as two pure functions over plain facts, returning
a ``TurnAction`` that names *what* to do (which WAV to dispatch, whether to
play the speech-end tick, whether to schedule the deferred ack, whether to
cancel the listen window). ``run_loop`` in ``wakeword.py`` is the driver: it
gathers the facts, calls these functions, and executes the action's effects
(WAV assembly, HTTP, audio cues, trace spans, log lines).

Keeping the decision pure means the whole tree is testable as an
input->action table with no audio device, no orchestrator, and no fixtures.
"""
from __future__ import annotations

from dataclasses import dataclass
from enum import Enum, auto


class ActionKind(Enum):
    """What the driver should do next for this capture window."""

    DISPATCH = auto()            # build the WAV named by ``wav_source`` and POST /listen
    OPEN_SECOND_WINDOW = auto()  # play the late-boop, then open a second capture window
    GIVE_UP = auto()             # return to wake-listening (cancel the listen window if armed)
    NOTHING = auto()             # return to wake-listening without cancelling


class WavSource(Enum):
    """Which audio the driver assembles into the dispatched WAV."""

    NONE = auto()
    PREROLL_PLUS_CAPTURE = auto()  # main branch: preroll ring buffer + captured frames
    PREROLL_ONLY = auto()          # preroll-rescue: the short one-shot lives in the preroll
    CAPTURE_ONLY = auto()          # after-boop second window: no preroll, wake phrase is long past


@dataclass(frozen=True)
class TurnAction:
    """The decision for one capture window.

    ``play_tick`` / ``schedule_ack`` carry the cue-suppression rules so they
    are part of the tested policy rather than driver lore:
    - main branch dispatch: tick + ack
    - preroll-rescue dispatch: no tick (no user-anchored speech-end), ack scheduled
    - second-window dispatch: neither (the boop already gave "I'm listening")
    """

    kind: ActionKind
    wav_source: WavSource = WavSource.NONE
    play_tick: bool = False
    schedule_ack: bool = False
    cancel_listen: bool = False


@dataclass(frozen=True)
class FirstWindowFacts:
    """Everything the first-window decision depends on.

    ``post_wake_speech_ms`` is the offline-VAD voiced-speech count over the
    POST-wake portion of the preroll (0 when not computed / not applicable).
    ``dispatch_speech_threshold_ms`` is the rescue gate threshold
    (``DEFAULT_PREROLL_DISPATCH_SPEECH_MS``).
    """

    input_mode: str
    speech_seen: bool
    no_speech_bailed: bool
    captured: bool
    preroll_has_data: bool
    post_wake_speech_ms: int
    was_playing: bool
    hardware_aec: bool
    late_boop_available: bool
    dispatch_speech_threshold_ms: int


@dataclass(frozen=True)
class SecondWindowFacts:
    """Everything the after-boop second-window decision depends on."""

    speech_seen: bool
    no_speech_bailed: bool
    captured: bool


def decide_after_first_window(f: FirstWindowFacts) -> TurnAction:
    """Decide what to do after the first VAD-endpointed capture window."""
    # Main branch: speech was observed and the window did not bail.
    if not f.no_speech_bailed and f.speech_seen:
        if not f.captured:
            return TurnAction(ActionKind.NOTHING)
        return TurnAction(
            ActionKind.DISPATCH,
            wav_source=WavSource.PREROLL_PLUS_CAPTURE,
            play_tick=True,
            schedule_ack=True,
        )

    # No-speech bail path (alsa-only effects below; fixture has no listen
    # window to cancel and no boop).
    # Preroll-rescue: a short one-shot command ("hey jarvis stop") that lives
    # entirely in the preroll because the wake fired late. Suppressed under
    # playback unless hardware AEC has already cleaned the captured preroll.
    allow_rescue_during_playback = f.hardware_aec
    if (
        f.input_mode == "alsa"
        and f.preroll_has_data
        and (allow_rescue_during_playback or not f.was_playing)
        and f.post_wake_speech_ms >= f.dispatch_speech_threshold_ms
    ):
        return TurnAction(
            ActionKind.DISPATCH,
            wav_source=WavSource.PREROLL_ONLY,
            play_tick=False,
            schedule_ack=True,
        )

    # Late-boop suppressed (missing boop asset) in alsa mode: terminal give-up,
    # release the listen window now.
    if f.input_mode == "alsa" and not f.late_boop_available:
        return TurnAction(ActionKind.GIVE_UP, cancel_listen=True)

    # Boop available in alsa mode: play it and open a second window.
    if f.input_mode == "alsa":
        return TurnAction(ActionKind.OPEN_SECOND_WINDOW)

    # Fixture mode no-speech (no listen window was opened, no boop): just
    # return to listening.
    return TurnAction(ActionKind.NOTHING)


def decide_after_second_window(f: SecondWindowFacts) -> TurnAction:
    """Decide what to do after the after-boop second capture window."""
    if f.speech_seen and not f.no_speech_bailed and f.captured:
        # No preroll (wake phrase long past), and neither cue (the boop already
        # provided the "I'm listening" feedback for this window).
        return TurnAction(
            ActionKind.DISPATCH,
            wav_source=WavSource.CAPTURE_ONLY,
            play_tick=False,
            schedule_ack=False,
        )
    # Terminal "we gave up" branch for this wake event: release the listen window.
    return TurnAction(ActionKind.GIVE_UP, cancel_listen=True)
