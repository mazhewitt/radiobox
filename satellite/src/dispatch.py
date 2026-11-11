"""Dispatch of captured audio to the orchestrator.

WAV assembly, the ``/listen`` POST (sync and off-thread), the ``TurnAction``
enactment shared by every capture path, and the ``/listening/cancel`` release.
Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import io
import logging
import threading
import wave
from typing import Callable, Optional

import numpy as np
import requests

import ack
import audio_playback
import canned
import capture
import config
import follow_up

try:
    from span import span as trace_span, with_turn_id
except ImportError:
    from src.span import span as trace_span, with_turn_id

try:
    from turn_policy import (
        WavSource,
        decide_ack_retraction,
        declines_reprompt,
        quiets_pending_ack,
    )
except ImportError:
    from src.turn_policy import (
        WavSource,
        decide_ack_retraction,
        declines_reprompt,
        quiets_pending_ack,
    )

LOG = logging.getLogger("radiobox.wakeword")


def encode_wav(samples_int16: np.ndarray) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(capture.SAMPLE_RATE)
        wav.writeframes(samples_int16.tobytes())
    return buf.getvalue()


# Turn ids whose `/listen` reply was a silent no-route — recorded by
# `dispatch` (whose return stays the follow-up signal), consumed straight
# after by `_dispatch_and_arm` (deferred-ack-then-silence/01).
_silent_no_route_turns: set[str] = set()
_silent_lock = threading.Lock()


def _take_silent_no_route(turn_id: str) -> bool:
    with _silent_lock:
        if turn_id in _silent_no_route_turns:
            _silent_no_route_turns.discard(turn_id)
            return True
        return False


def is_silent_no_route(payload: object) -> bool:
    """A `/listen` reply that refused the turn without speaking."""
    if not isinstance(payload, dict):
        return False
    result = payload.get("result")
    return (
        isinstance(result, dict)
        and result.get("state") == "no_speech"
        and not result.get("tts")
    )


def dispatch(
    cfg: config.Config,
    wav_bytes: bytes,
    *,
    confidence: float,
    turn_id: str = "",
    epoch: int = 0,
    source: str = "wakeword",
) -> follow_up.FollowUpSignal | None:
    """POST a captured WAV to the orchestrator. Failures are logged and dropped.

    Returns the parsed [`FollowUpSignal`] when the response asks the satellite
    to re-arm a no-wake follow-up capture, else None. ``source`` is the
    multipart discriminator: ``"wakeword"`` for a wake-initiated turn,
    ``"follow_up"`` for a no-wake reply captured in an open follow-up window
    (the orchestrator routes the latter through the follow-up resolver and
    never opens a *second* window for it — one hop).
    """
    url = f"{cfg.orchestrator_url}/listen"
    files = [
        ("file", ("capture.wav", wav_bytes, "audio/wav")),
        ("source", (None, source)),
        ("capture_ms", (None, str(cfg.capture_ms))),
        ("wake_confidence", (None, f"{confidence:.4f}")),
        ("wake_model", (None, cfg.model_name)),
    ]
    # Carry this turn's epoch so the orchestrator can stamp it on any
    # /play-canned it dispatches, letting us gate a superseded result.
    # Additive — omitted when unstamped (epoch 0), keeping the request
    # byte-identical to the pre-epoch contract for old orchestrators.
    if epoch > 0:
        files.append(("epoch", (None, str(epoch))))
    headers = {}
    if turn_id:
        headers["X-Radiobox-Turn"] = turn_id

    with trace_span("wake.dispatch", {"endpoint": "/listen"}) as span_attrs:
        try:
            resp = requests.post(
                url, files=files, headers=headers, timeout=cfg.request_timeout_s
            )
        except requests.RequestException as err:
            LOG.warning("dispatch to %s failed: %s", url, err)
            span_attrs["ok"] = False
            return None
        span_attrs["status"] = resp.status_code
        if not 200 <= resp.status_code < 300:
            # Spec (latency-observability): `ok` is true on 2xx, false otherwise.
            span_attrs["ok"] = False
            LOG.warning(
                "dispatch to %s returned HTTP %d: %s",
                url,
                resp.status_code,
                resp.text[:200],
            )
            return None
        LOG.info("dispatch to %s ok (HTTP %d)", url, resp.status_code)
        try:
            payload = resp.json()
        except ValueError:
            # Non-JSON / empty body (old orchestrator, or a non-result
            # response): no follow-up, exactly today's behaviour.
            return None
        if turn_id and is_silent_no_route(payload):
            with _silent_lock:
                _silent_no_route_turns.add(turn_id)
        return follow_up.parse_follow_up_signal(payload)


def post_listening_cancel(cfg: "config.Config", token: object | None) -> bool:
    """POST `/listening/cancel` to release the orchestrator's listen
    window when the satellite gives up without dispatching `/listen`.

    Fire-and-forget with a short timeout. `token` is the `listen_token`
    captured from the matching `/listening/start` response (or None if
    not captured). Failures (orchestrator unreachable, non-2xx) are
    logged at WARN; the caller continues the wake loop regardless. The
    orchestrator's watchdog backstops the no-cancel case.

    Returns True on 2xx, False on any failure (for tests; the wake loop
    itself never branches on the return value).
    """
    url = f"{cfg.orchestrator_url}/listening/cancel"
    body: dict = {}
    if token is not None:
        body["token"] = token
    try:
        response = requests.post(
            url, json=body, timeout=cfg.listening_cancel_timeout_s
        )
        response.raise_for_status()
        return True
    except requests.RequestException as err:
        LOG.warning("listening_cancel_failed url=%s err=%s", url, err)
        return False


def _declines_reprompt(signal, allow_reprompt: bool, *, turn_id: str) -> bool:
    """One hop: a dispatch made FROM a re-prompt window must not earn another.

    Without this, a user who says nothing but the wake phrase into the
    re-prompt window hears boop after boop. A CLARIFICATION window from the
    same response is still armed — a skill asking a question is a different
    thing from the same cue repeating. Both arming sites (the alsa daemon
    thread and the synchronous fixture path) go through here so the rule
    cannot drift between them.
    """
    is_reprompt = signal is not None and signal.kind == follow_up.KIND_REPROMPT
    if not declines_reprompt(is_reprompt, allow_reprompt):
        return False
    LOG.info("wake.reprompt_one_hop turn_id=%s — declining a second boop", turn_id)
    return True


# Upper bound on waiting for this turn's ack to finish before retracting it
# (will_do.wav is ~1 s); a wedged player must not hold the dispatch thread.
_ACK_DRAIN_TIMEOUT_S = 3.0


def _settle_unkept_ack(
    cfg: config.Config,
    *,
    turn_id: str,
    epoch: int,
    silent_no_route: bool,
    arms_follow_up: bool,
) -> None:
    """Keep the deferred ack honest on a silent no-route (deferred-ack-then-
    silence/01). Not yet fired: cancel it, so the quiet path stays quiet.
    Already fired: once it has finished, say "I didn't catch that".

    `alsa` only — in `fixture` mode the i-didnt-catch-that cue stays
    unreachable by construction (wake-word-loop).
    """
    if cfg.input_mode != "alsa" or not turn_id:
        return
    if quiets_pending_ack(
        silent_no_route=silent_no_route, arms_follow_up=arms_follow_up
    ):
        ack.cancel_pending_ack_for_turn(turn_id, "silent_no_route")
    ack_done = ack.take_ack_fired(turn_id)

    def _retract() -> bool:
        active = audio_playback.get_active_epoch()
        return decide_ack_retraction(
            ack_fired=ack_done is not None,
            silent_no_route=silent_no_route,
            arms_follow_up=arms_follow_up,
            superseded=epoch > 0 and epoch < active,
        )

    if not _retract():
        return
    # Play after the ack, never over it (the ack plays to completion), then
    # re-check: a newer wake during the ack cancels the retraction.
    ack_done.wait(timeout=_ACK_DRAIN_TIMEOUT_S)
    if not _retract():
        LOG.info("ack.retraction_superseded turn_id=%s", turn_id)
        return
    LOG.info("ack.retracted turn_id=%s", turn_id)
    canned.play_didnt_catch_that()


def _dispatch_and_arm(
    cfg: config.Config,
    wav_bytes: bytes,
    *,
    confidence: float,
    turn_id: str,
    epoch: int,
    allow_reprompt: bool = True,
) -> None:
    """Daemon-thread target: dispatch, then arm a no-wake window from the
    response. The arm is read back on the loop thread next iteration.
    ``allow_reprompt=False`` is the one-hop guard — see `_declines_reprompt`.
    The body runs inside ``with_turn_id`` because a new thread starts with an
    empty ContextVar — without it every span here carries ``turn_id=""``.
    """
    with with_turn_id(turn_id):
        signal = dispatch(
            cfg, wav_bytes, confidence=confidence, turn_id=turn_id, epoch=epoch
        )
        silent_no_route = _take_silent_no_route(turn_id)
        if _declines_reprompt(signal, allow_reprompt, turn_id=turn_id):
            return
        _settle_unkept_ack(
            cfg,
            turn_id=turn_id,
            epoch=epoch,
            silent_no_route=silent_no_route,
            arms_follow_up=signal is not None,
        )
        follow_up.arm_follow_up(
            signal, epoch=epoch, turn_id=turn_id, confidence=confidence
        )


def dispatch_async(
    cfg: config.Config,
    wav_bytes: bytes,
    *,
    confidence: float,
    turn_id: str = "",
    epoch: int = 0,
    allow_reprompt: bool = True,
) -> None:
    # Run dispatch off-thread so the capture loop is never blocked while the
    # orchestrator runs the voice pipeline (which can take several seconds).
    # The epoch is captured here as a bound kwarg (per-turn), NOT read from
    # the global inside the thread — by the time the thread runs, the loop
    # may have advanced the global to a newer turn. The thread also arms any
    # follow-up window from the response (read back on the loop thread).
    threading.Thread(
        target=_dispatch_and_arm,
        args=(cfg, wav_bytes),
        kwargs={
            "confidence": confidence,
            "turn_id": turn_id,
            "epoch": epoch,
            "allow_reprompt": allow_reprompt,
        },
        daemon=True,
    ).start()


# A wake-dispatch WAV source: given the preroll slice and captured frames,
# return ``(wav_bytes, synchronous)``. The caller picks it (alsa vs fixture),
# so ``_execute_dispatch`` has no hidden input-mode branch.
WakeWavSource = Callable[[Optional[np.ndarray], list], tuple]


def preroll_plus_capture_wav(
    preroll_slice: np.ndarray | None, captured: list[np.ndarray]
) -> tuple[bytes, bool]:
    """Live (alsa) wake source: preroll + captured frames, dispatched async."""
    # Prepend the preroll slice so the wake phrase is in the WAV.
    all_samples = (
        [preroll_slice] + captured
        if preroll_slice is not None and preroll_slice.size
        else captured
    )
    return encode_wav(np.concatenate(all_samples)), False


def fixture_file_wav(cfg: config.Config) -> WakeWavSource:
    """Fixture wake source: the fixture file's bytes, dispatched synchronously
    (no daemon thread), so any follow-up window arms from the return."""

    def _source(
        _preroll_slice: np.ndarray | None, _captured: list[np.ndarray]
    ) -> tuple[bytes, bool]:
        assert cfg.fixture_path is not None
        return cfg.fixture_path.read_bytes(), True

    return _source


def _execute_dispatch(
    cfg: config.Config,
    action,
    *,
    turn_id: str,
    best_score: float,
    captured: list[np.ndarray],
    preroll_slice: np.ndarray | None = None,
    epoch: int = 0,
    allow_reprompt: bool = True,
    wake_wav_source: WakeWavSource = preroll_plus_capture_wav,
) -> None:
    """Execute a DISPATCH ``TurnAction``: cues, WAV assembly, POST /listen.

    This is the satellite's reusable capture-and-dispatch step. The wake path,
    the after-boop second window, and the orchestrator-triggered re-prompt
    window all route their captured audio through here so the cue/dispatch
    contract lives in exactly one place. The decision of WHICH WAV to build
    and WHICH cues to fire is carried by ``action`` (from the turn policy);
    this function only enacts it. ``allow_reprompt=False`` is the re-prompt
    window's one-hop guard — see `_dispatch_and_arm`. ``wake_wav_source``
    builds the PREROLL_PLUS_CAPTURE WAV and says whether to dispatch
    synchronously (fixture) or on a daemon thread (alsa).
    """
    if action.play_tick:
        ack.play_tick(cfg)
    if action.schedule_ack:
        ack.schedule_deferred_ack(cfg.ack_grace_ms, turn_id=turn_id)

    if action.wav_source == WavSource.PREROLL_PLUS_CAPTURE:
        wav_bytes, synchronous = wake_wav_source(preroll_slice, captured)
        if synchronous:
            _dispatch_and_arm(
                cfg,
                wav_bytes,
                confidence=best_score,
                turn_id=turn_id,
                epoch=epoch,
                allow_reprompt=allow_reprompt,
            )
            return
    elif action.wav_source == WavSource.CAPTURE_ONLY:
        wav_bytes = encode_wav(np.concatenate(captured))
    else:
        return

    dispatch_async(
        cfg,
        wav_bytes,
        confidence=best_score,
        turn_id=turn_id,
        epoch=epoch,
        allow_reprompt=allow_reprompt,
    )
