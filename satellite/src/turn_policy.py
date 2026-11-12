"""Pure decision logic for a wake-triggered turn (the "turn policy").

A wake event runs through up to two VAD-endpointed capture windows. After
each window, the loop must decide what to do next given the facts of that
window. Those decisions — the late-boop second window, the tick/ack
suppression rules, and when to cancel the orchestrator listen window — are
the most behaviour-critical and historically bug-prone part of the wake loop
(see the long-form rationale in the `wake-word-loop` spec). (The old
preroll-rescue path was retired post-AEC; see the
`wake-loop-four-dispatch-paths-refactor` collapse.)

This module isolates them as two pure functions over plain facts, returning
a ``TurnAction`` that names *what* to do (which WAV to dispatch, whether to
play the speech-end tick, whether to schedule the deferred ack, whether to
cancel the listen window). ``wake_turn.py`` (first window) and ``windows.py``
(second window) are the drivers: they gather the facts, call these functions,
and execute the action's effects (WAV assembly, HTTP, audio cues, trace spans,
log lines).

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
    CAPTURE_ONLY = auto()          # after-boop second window: no preroll, wake phrase is long past


@dataclass(frozen=True)
class TurnAction:
    """The decision for one capture window.

    ``play_tick`` / ``schedule_ack`` carry the cue-suppression rules so they
    are part of the tested policy rather than driver lore:
    - main branch dispatch: tick + ack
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

    Post-AEC the decision is just: did the first window capture speech? If
    not, fall to the boop-then-listen second window (or give up when the boop
    asset is unavailable). The old preroll-rescue inputs
    (``post_wake_speech_ms`` / ``was_playing`` / ``hardware_aec`` /
    ``preroll_has_data`` / the speech threshold) are gone — see the
    ``wake-loop-four-dispatch-paths-refactor`` collapse.
    """

    input_mode: str
    speech_seen: bool
    no_speech_bailed: bool
    captured: bool
    late_boop_available: bool
    # Raw facts for the relaxed preroll-boundary gate (voice-reliability/02).
    speech_ms: int = 0
    vad_min_speech_ms: int = 0
    preroll_boundary_speech: bool = False

    @property
    def relaxed_gate_only(self) -> bool:
        """True when this window only registered speech because the preroll
        boundary vouched for it — the live audio's own speech fell short of
        the normal ``vad_min_speech_ms`` bar. Drives tick suppression only
        (see ``decide_after_first_window``); it must never change WHETHER we
        dispatch. The boundary mechanism is alsa-only."""
        return (
            preroll_boundary_applies(self.input_mode)
            and self.preroll_boundary_speech
            and self.speech_ms < self.vad_min_speech_ms
        )

    @property
    def on_no_speech_path(self) -> bool:
        """True when window 1 bailed or never saw speech."""
        return self.no_speech_bailed or not self.speech_seen


def preroll_boundary_applies(input_mode: str) -> bool:
    """Whether the preroll-boundary check / VAD priming runs for window 1.

    alsa-only: fixture mode has no real preroll ring buffer (no continuous
    mic stream, no ``/listening/start``, no boop), so the mechanism must not
    make fixture behaviour depend on incidental fixture WAV content.
    """
    return input_mode == "alsa"


def window1_min_speech_ms(
    *, input_mode: str, preroll_boundary_speech: bool, vad_min_speech_ms: int
) -> int:
    """Window 1's min-speech gate: "any chunk counts" (0) when speech was
    still ongoing at the wake->capture handoff, else the normal bar."""
    if preroll_boundary_applies(input_mode) and preroll_boundary_speech:
        return 0
    return vad_min_speech_ms


@dataclass(frozen=True)
class SecondWindowFacts:
    """Everything the after-boop second-window decision depends on."""

    speech_seen: bool
    no_speech_bailed: bool
    captured: bool


def decide_after_first_window(f: FirstWindowFacts) -> TurnAction:
    """Decide what to do after the first VAD-endpointed capture window."""
    # Main branch: speech was observed and the window did not bail.
    if not f.on_no_speech_path:
        if not f.captured:
            return TurnAction(ActionKind.NOTHING)
        # Hold the tick when the dispatch rests only on the relaxed preroll
        # gate. The tick means "got your command", and this capture might be
        # nothing but the wake word's own decay — in which case the turn ends
        # at the orchestrator's boop ("go ahead"), and the user hears two
        # cues that contradict each other 600 ms apart. The signal cannot
        # tell a bare wake word from a short command (voice-reliability/02),
        # but it does not need to: mis-holding the tick on a real short
        # command costs one cue, and the deferred ack still covers a slow
        # answer, whereas mis-playing it lies about the box's state.
        return TurnAction(
            ActionKind.DISPATCH,
            wav_source=WavSource.PREROLL_PLUS_CAPTURE,
            play_tick=not f.relaxed_gate_only,
            schedule_ack=True,
        )

    # No-speech bail path (alsa-only effects below; fixture has no listen
    # window to cancel and no boop).
    #
    # Post-AEC the preroll-rescue branch is gone: a genuine no-speech bail
    # always falls to the boop-then-listen second window (the rare
    # wake-fired-late one-shot re-states after the boop). The `was_playing`
    # gate is gone too — hardware AEC keeps the captured preroll clean.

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


LATE_BOOP_CUE = "late_boop"

# Grace after the boop before VAD starts: on hardware with a separate
# canned-ack sink this is just a courtesy delay; on UTM where mic+speaker
# share the device, it stops the boop tone polluting the capture's
# leading edge.
SECOND_WINDOW_DRAIN_MS = 250


@dataclass(frozen=True)
class SecondWindowPlanFacts:
    """Inputs to the after-boop second-window plan.

    ``reprompt`` ⇒ the ORCHESTRATOR already played the boop: skip the cue and
    the warm-up gate wait (the amp is demonstrably open), keep the drain.
    """

    reprompt: bool
    vad_no_speech_ms: int
    second_window_no_speech_ms: int
    capture_frames: int
    sample_rate: int
    frame_samples: int


@dataclass(frozen=True)
class SecondWindowPlan:
    """What the driver enacts, in order: optional warm-up gate wait, optional
    cue, drain sleep, VAD reset, then a window of ``max_frames`` /
    ``no_speech_ms``; a dispatch from it passes ``allow_reprompt``."""

    wait_for_warmup_gate: bool
    cue: str | None
    drain_ms: int
    no_speech_ms: int
    max_frames: int
    allow_reprompt: bool


def plan_second_window(f: SecondWindowPlanFacts) -> SecondWindowPlan:
    """Plan the after-boop second capture window."""
    # Second window is more patient than the first: the user heard a "go
    # ahead" prompt and now needs time to start speaking.
    no_speech_ms = max(f.vad_no_speech_ms, f.second_window_no_speech_ms)
    # `capture_frames` is sized for a command alone (RADIOBOX_WAKE_CAPTURE_MS),
    # which is the right budget for window 1 — it opens while the user is
    # already speaking. This window opens while they are still deciding to,
    # so the same cap would silently make CAPTURE_MS the real patience:
    # at 4000 ms frames with 6000 ms of patience the window died at ~3.75 s
    # having never listened as long as it was told to, and a command begun at
    # 3.5 s would have been recorded for 0.5 s (dev VM, 2026-07-30). Give it
    # the wait AND the command.
    max_frames = f.capture_frames + (no_speech_ms * f.sample_rate) // (
        f.frame_samples * 1000
    )
    return SecondWindowPlan(
        wait_for_warmup_gate=not f.reprompt,
        cue=None if f.reprompt else LATE_BOOP_CUE,
        drain_ms=SECOND_WINDOW_DRAIN_MS,
        no_speech_ms=no_speech_ms,
        max_frames=max_frames,
        # One hop: a re-prompted command that ITSELF strips to nothing
        # ("hey jarvis" again) must not earn another re-prompt. A skill's
        # own clarification window is still allowed — that's a question,
        # not a repeat of the same cue.
        allow_reprompt=not f.reprompt,
    )


# --- Follow-up (no-wake window) rules ---------------------------------------
#
# The pure halves of the follow-up machinery: which signal a `/listen`
# response carries, whether a re-prompt signal may arm (one hop), and what the
# loop does with a pending arm. ``follow_up.py`` / ``dispatch.py`` /
# ``detect_loop.py`` gather the facts and enact the answer.

SIGNAL_REPROMPT = "reprompt"
SIGNAL_CLARIFICATION = "clarification"


def choose_follow_up_signal(
    expecting_reprompt: object,
    expecting_followup: object,
    followup_window_ms: object,
) -> str | None:
    """Precedence/validity over a response's parsed ``result`` fields.

    A re-prompt wins over a clarification (checked first, no duration
    needed). A clarification needs a positive int window. Otherwise None
    (an ordinary turn).
    """
    if expecting_reprompt:
        return SIGNAL_REPROMPT
    if not expecting_followup:
        return None
    if not isinstance(followup_window_ms, int) or followup_window_ms <= 0:
        return None
    return SIGNAL_CLARIFICATION


@dataclass(frozen=True)
class FollowUpCuePlan:
    """What the follow-up window enacts BEFORE its first capture, in order:
    optional warm-up gate wait, optional cue, drain sleep."""

    wait_for_warmup_gate: bool
    cue: str | None
    drain_ms: int


def plan_follow_up_cue(*, prompt_spoken: bool) -> FollowUpCuePlan:
    """Cue for a clarification-kind follow-up window.

    A window the orchestrator armed after SPEAKING a prompt needs no cue —
    the prompt was the cue. A window armed with no ``tts`` (the continuation
    window for a truncated "put eggs on the...",
    `.scratch/satellite-post-wake-endpointing/02`) is cued by the listening
    boop, sequenced exactly like the after-boop second window: warm-up gate
    wait, boop, then the drain so the tone does not pollute the capture's
    leading edge (Whisper has transcribed it as "(beep)").
    """
    if prompt_spoken:
        return FollowUpCuePlan(wait_for_warmup_gate=False, cue=None, drain_ms=0)
    return FollowUpCuePlan(
        wait_for_warmup_gate=True, cue=LATE_BOOP_CUE, drain_ms=SECOND_WINDOW_DRAIN_MS
    )


def declines_reprompt(is_reprompt_signal: bool, allow_reprompt: bool) -> bool:
    """One hop: a dispatch made FROM a re-prompt window must not earn another
    re-prompt arm. A clarification signal is never declined here."""
    return (not allow_reprompt) and is_reprompt_signal


def decide_ack_retraction(
    *, ack_fired: bool, silent_no_route: bool, arms_follow_up: bool, superseded: bool
) -> bool:
    """Retract an unkept promise (deferred-ack-then-silence/01).

    True when this turn's deferred ack actually played ("will do") but the
    `/listen` reply is a silent no-route (no ``tts``) that arms no follow-up
    window, and no newer wake has superseded the turn: the satellite then
    says "I didn't catch that" instead of leaving the ack hanging. A weak
    accidental wake whose ack never fired stays quiet.
    """
    return ack_fired and silent_no_route and not arms_follow_up and not superseded


def quiets_pending_ack(*, silent_no_route: bool, arms_follow_up: bool) -> bool:
    """A silent no-route that arms no window cancels this turn's deferred ack
    if it has not fired yet: nothing is coming, so promise nothing."""
    return silent_no_route and not arms_follow_up


class ArmAction(Enum):
    """What the detect loop does with this iteration's pending arm."""

    NONE = auto()                      # no live arm: read a frame as usual
    DROP_SUPERSEDED = auto()           # stale arm (newer turn owns the window): log, read a frame
    RUN_REPROMPT_WINDOW = auto()       # drive the after-boop re-prompt window
    RUN_CLARIFICATION_WINDOW = auto()  # drive the clarification follow-up window


def decide_pending_arm(
    *, armed: bool, superseded: bool, expired: bool, is_reprompt: bool
) -> ArmAction:
    """Supersession beats expiry; an expired arm is dropped silently; a live
    arm runs the window matching its kind."""
    if not armed:
        return ArmAction.NONE
    if superseded:
        return ArmAction.DROP_SUPERSEDED
    if expired:
        return ArmAction.NONE
    if is_reprompt:
        return ArmAction.RUN_REPROMPT_WINDOW
    return ArmAction.RUN_CLARIFICATION_WINDOW


# --- Follow-up window state machine -----------------------------------------
#
# The no-wake follow-up window (``windows._run_follow_up_window``) is a loop of
# VAD sub-captures within ONE deadline: a resolving reply closes it, a class-4
# discard re-arms, the deadline (or input EOF) times it out. ``follow_up_step``
# is that loop's decision half as a pure transition; the driver feeds it events
# (clock readings, capture results, dispatch responses) and enacts the returned
# actions (VAD reset, capture, dispatch, listen-cancel) in the order given.


class FollowUpPhase(Enum):
    AT_LOOP_HEAD = auto()   # about to check the deadline for another sub-capture
    PREPARING = auto()      # VAD reset; waiting for the remaining-budget reading
    CAPTURING = auto()      # a sub-capture is running
    DISPATCHING = auto()    # a reply is being dispatched synchronously
    RESOLVED = auto()       # terminal: a resolving reply closed the window
    TIMED_OUT = auto()      # terminal: deadline / EOF without a resolving reply


class FollowUpEventKind(Enum):
    DEADLINE_CHECK = auto()   # ``deadline_passed``
    REMAINING = auto()        # ``remaining_ms`` after the VAD reset
    CAPTURED = auto()         # ``captured`` / ``speech_seen`` / ``no_speech_bailed``
    DISPATCHED = auto()       # ``expecting_followup`` (False when no signal)


class FollowUpActionKind(Enum):
    RESET_VAD = auto()
    CAPTURE = auto()          # ``no_speech_ms``
    DISPATCH = auto()         # warm up, encode, POST /listen source=follow_up
    CANCEL_LISTEN = auto()    # POST /listening/cancel on timeout


@dataclass(frozen=True)
class FollowUpState:
    phase: FollowUpPhase
    patience_ms: int                 # max(vad_no_speech_ms, second_window_no_speech_ms)
    cancel_listen_on_timeout: bool   # a listen window is open (alsa); fixture never opened one


@dataclass(frozen=True)
class FollowUpEvent:
    kind: FollowUpEventKind
    deadline_passed: bool = False
    remaining_ms: int = 0
    captured: bool = False
    speech_seen: bool = False
    no_speech_bailed: bool = False
    expecting_followup: bool = False


@dataclass(frozen=True)
class FollowUpAction:
    kind: FollowUpActionKind
    no_speech_ms: int = 0


def follow_up_start(
    *, vad_no_speech_ms: int, second_window_no_speech_ms: int, listen_window_open: bool
) -> FollowUpState:
    """Initial state: at the loop head. ``listen_window_open`` is the fact the
    driver used to spell ``cfg.input_mode == "alsa"``."""
    return FollowUpState(
        phase=FollowUpPhase.AT_LOOP_HEAD,
        patience_ms=max(vad_no_speech_ms, second_window_no_speech_ms),
        cancel_listen_on_timeout=listen_window_open,
    )


def _follow_up_timeout(state: FollowUpState) -> tuple[FollowUpState, tuple[FollowUpAction, ...]]:
    actions = (
        (FollowUpAction(FollowUpActionKind.CANCEL_LISTEN),)
        if state.cancel_listen_on_timeout
        else ()
    )
    return _with_phase(state, FollowUpPhase.TIMED_OUT), actions


def _with_phase(state: FollowUpState, phase: FollowUpPhase) -> FollowUpState:
    return FollowUpState(phase, state.patience_ms, state.cancel_listen_on_timeout)


def follow_up_step(
    state: FollowUpState, event: FollowUpEvent
) -> tuple[FollowUpState, tuple[FollowUpAction, ...]]:
    """One transition of the follow-up window. Raises ValueError for an event
    the current phase does not accept (a driver bug, never user input)."""
    phase, kind = state.phase, event.kind
    if phase is FollowUpPhase.AT_LOOP_HEAD and kind is FollowUpEventKind.DEADLINE_CHECK:
        if event.deadline_passed:
            return _follow_up_timeout(state)
        return _with_phase(state, FollowUpPhase.PREPARING), (
            FollowUpAction(FollowUpActionKind.RESET_VAD),
        )
    if phase is FollowUpPhase.PREPARING and kind is FollowUpEventKind.REMAINING:
        if event.remaining_ms <= 0:
            return _follow_up_timeout(state)
        # Patient like the after-boop second window (the user is mid-reply),
        # but never wait past the window deadline.
        return _with_phase(state, FollowUpPhase.CAPTURING), (
            FollowUpAction(
                FollowUpActionKind.CAPTURE,
                no_speech_ms=min(event.remaining_ms, state.patience_ms),
            ),
        )
    if phase is FollowUpPhase.CAPTURING and kind is FollowUpEventKind.CAPTURED:
        if not event.captured:
            # Input exhausted (fixture EOF): stop spinning, fall to timeout.
            return _follow_up_timeout(state)
        if not (event.speech_seen and not event.no_speech_bailed):
            # No speech this sub-capture — keep listening until the deadline.
            return _with_phase(state, FollowUpPhase.AT_LOOP_HEAD), ()
        return _with_phase(state, FollowUpPhase.DISPATCHING), (
            FollowUpAction(FollowUpActionKind.DISPATCH),
        )
    if phase is FollowUpPhase.DISPATCHING and kind is FollowUpEventKind.DISPATCHED:
        if not event.expecting_followup:
            return _with_phase(state, FollowUpPhase.RESOLVED), ()
        # Class-4 discard: re-arm within the SAME deadline.
        return _with_phase(state, FollowUpPhase.AT_LOOP_HEAD), ()
    raise ValueError(f"follow_up_step: {kind.name} not accepted in {phase.name}")
