"""The OpenWakeWord detect loop.

Owns the detector, the shared VAD instances and the frame source, and drives
one iteration per captured frame: follow-up window, liveness heartbeat, AEC
residual cadence, wake detection, then the per-turn cleanup. Split out of
``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import time

import numpy as np
from openwakeword.model import Model
from pysilero_vad import SileroVoiceActivityDetector

import audio_playback
import capture
import config
import follow_up
import health
import turn_policy
import vad_capture
import wake_clips
import wake_turn
import wake_verifier
import windows

try:
    from span import new_turn_id, set_turn_id, span as trace_span, with_turn_id
except ImportError:
    from src.span import new_turn_id, set_turn_id, span as trace_span, with_turn_id

LOG = logging.getLogger("radiobox.wakeword")


def _per_turn_cleanup(model, clip_spool=None) -> None:
    """Uniform per-turn cleanup, shared by the wake-turn exit and the
    follow-up window exit (the caller also zeroes its AEC frame counter and
    wake-patience streak).

    Reset the wake model so the captured tail doesn't immediately re-trigger,
    drop the in-capture R-channel residual so the next idle 10 s window is
    clean, then flush any audio that buffered in the capture queue DURING the
    turn (e.g. an impatient re-ask) so it cannot drain into the detector as a
    spurious second wake (ghost-wake guard). A genuine new wake spoken after
    this point fills the queue afresh and still triggers.

    While a wake clip's tail is still filling (`clip_spool`,
    .scratch/satellite-post-wake-endpointing/01), the audio the flush drops
    is handed to that tail in capture order, so the clip stays continuous;
    the detector still never sees it.
    """
    if hasattr(model, "reset"):
        model.reset()
    capture._aec_residual.reset()
    sink = clip_spool.pending_tail_sink() if clip_spool is not None else None
    if sink is None:
        capture.flush_capture_queue()
    else:
        capture.flush_capture_queue(sink=sink)


def _reject_wake(
    cfg: config.Config,
    *,
    preroll: vad_capture.PrerollBuffer,
    clip_spool,
    best_score: float,
    verifier_score: float,
    wake_detect_ns: int,
) -> None:
    """A fire the verifier scored below threshold: no turn (no cue, capture
    or dispatch), but its own turn_id, a `wake.verifier_rejected` span and the
    preroll clip -- the clip is how a real wake lost here surfaces (the
    labelling pipeline turns a rejected clip with the phrase in it into a
    transcript disagreement), so neither is optional."""
    turn_id = new_turn_id()
    set_turn_id(turn_id)
    LOG.info(
        "wake rejected by verifier confidence=%.3f verifier_score=%.3f threshold=%.2f",
        best_score,
        verifier_score,
        cfg.wake_verifier_threshold,
    )
    with trace_span(
        "wake.verifier_rejected",
        {
            "wake_confidence": round(float(best_score), 4),
            "verifier_score": round(float(verifier_score), 4),
            "verifier_threshold": float(cfg.wake_verifier_threshold),
        },
    ):
        pass
    if clip_spool is not None:
        # The 2 s preroll IS the verifier's whole window, so the clip replays
        # and relabels like any other.
        clip_spool.save_async(
            preroll=preroll.slice_from(
                wake_detect_ns - cfg.wake_clip_preroll_ms * 1_000_000
            ),
            captured=[],
            turn_id=turn_id,
            confidence=best_score,
        )


class _NearMissTracker:
    """Detector near-misses (.scratch/family-voice-recognition-gap/01, A.3).

    An episode is a contiguous run of frames scoring >= floor. If it never
    reaches the fire threshold, its end emits one `wake.near_miss` span with
    the peak -- at most one per interval, counted in frames (deterministic,
    no wall clock). Log-only: no turn_id, clip, verifier call or dispatch."""

    def __init__(self, cfg: config.Config) -> None:
        self._floor = cfg.wake_near_miss_floor
        self._threshold = cfg.confidence
        self._interval_frames = int(
            cfg.wake_near_miss_interval_s * 1000 / capture.FRAME_MS
        )
        self._frame = 0
        self._last_emit_frame: int | None = None
        self._peak = 0.0
        self._fired = False

    def observe(self, score: float) -> None:
        self._frame += 1
        # No separate "off" branch: with floor 0 every score is >= floor, so
        # an episode never ends and nothing is ever emitted.
        if score >= self._floor:
            self._peak = max(self._peak, score)
            if score >= self._threshold:
                self._fired = True
            return
        if self._peak > 0 and not self._fired:
            self._emit()
        self._peak = 0.0
        self._fired = False

    def _emit(self) -> None:
        if (
            self._last_emit_frame is not None
            and self._frame - self._last_emit_frame < self._interval_frames
        ):
            return
        self._last_emit_frame = self._frame
        LOG.info(
            "wake near-miss peak=%.3f threshold=%.2f", self._peak, self._threshold
        )
        # Explicitly turn-less: the context still holds the last turn's id,
        # and turn-audit must not join a near-miss to that turn.
        with with_turn_id(""), trace_span(
            "wake.near_miss",
            {
                "wake_confidence": round(float(self._peak), 4),
                "fire_threshold": float(self._threshold),
            },
        ):
            pass


def run_loop(cfg: config.Config) -> None:
    LOG.info(
        "starting detector model=%s confidence=%.2f capture_ms=%d "
        "vad_tail_ms=%d vad_no_speech_ms=%d input=%s",
        cfg.model_name,
        cfg.confidence,
        cfg.capture_ms,
        cfg.vad_tail_ms,
        cfg.vad_no_speech_ms,
        cfg.input_mode,
    )
    # detector-config-hardening: only pass the extra constructor kwargs when
    # the corresponding knob is set, so the default call stays byte-identical
    # to today's bare `Model(wakeword_models=[cfg.model_name])`.
    _model_kwargs: dict = {"wakeword_models": [cfg.model_name]}
    if cfg.wake_detector_vad_threshold > 0:
        _model_kwargs["vad_threshold"] = cfg.wake_detector_vad_threshold
    if cfg.wake_speex_ns:
        _model_kwargs["enable_speex_noise_suppression"] = True
    try:
        model = Model(**_model_kwargs)
    except Exception as err:
        # Enable-before-image-rebuild guard: RADIOBOX_WAKE_SPEEX_NS can be
        # flipped on per-host before the satellite image actually ships
        # speexdsp-ns (see pyproject.toml's Linux-only marker). Rather than
        # crash-loop the container, fall back to construction without the
        # speex kwarg and keep detecting wakes.
        if "enable_speex_noise_suppression" in _model_kwargs:
            LOG.warning(
                "speex noise suppression unavailable — image missing "
                "speexdsp-ns; continuing without it (err=%s)",
                err,
            )
            del _model_kwargs["enable_speex_noise_suppression"]
            model = Model(**_model_kwargs)
        else:
            raise
    # wake-clip-corpus: spool every wake's audio locally and ship it to the
    # NAS receiver, building the labelled corpus for wake-model evaluation.
    # None when RADIOBOX_WAKE_CLIPS_DIR is unset (dev VMs, no NAS).
    clip_spool = wake_clips.from_env()
    # Second-stage verifier; None = off (empty path, or an unloadable file,
    # which load() logs: a broken file must never take wake detection down).
    verifier = wake_verifier.load(cfg.wake_verifier_path)
    vad = SileroVoiceActivityDetector()
    # Warm the ONNX session so the first wake event isn't penalised by cold load.
    vad.process_array(np.zeros(capture.VAD_CHUNK_SAMPLES, dtype=np.float32))
    vad.reset()
    # voice-reliability/02-vad-short-command-endpointing: a SEPARATE,
    # reused probe instance for `preroll_tail_has_speech` — constructing a
    # fresh SileroVoiceActivityDetector (a new ONNX session) on every wake
    # event just to run the boundary check would add avoidable per-wake
    # inference-session overhead; `.reset()` between calls is cheap.
    boundary_probe_vad = SileroVoiceActivityDetector()
    boundary_probe_vad.process_array(np.zeros(capture.VAD_CHUNK_SAMPLES, dtype=np.float32))
    boundary_probe_vad.reset()

    if cfg.input_mode == "alsa":
        frames = capture.alsa_frames(cfg.capture_device, hardware_aec=cfg.hardware_aec)
    else:
        assert cfg.fixture_path is not None
        frames = capture.fixture_frames(cfg.fixture_path)
    if clip_spool is not None:
        # Clip tail (.scratch/satellite-post-wake-endpointing/01): every frame
        # consumed from here on -- detect loop, window 2, follow-up -- also
        # feeds the pending wake clip's post-window-1 tail. Same frames, no
        # second ALSA read, nothing waits on it.
        frames = clip_spool.tee_frames(frames)

    capture_frames = max(
        1, (cfg.capture_ms * capture.SAMPLE_RATE) // (capture.FRAME_SAMPLES * 1000)
    )
    # Sized for the LONGER of the two consumers: the ASR dispatch slice
    # (cfg.preroll_ms) and the wake-clip corpus slice
    # (cfg.wake_clip_preroll_ms, which must span the detector's own ~1.4 s
    # context window — see DEFAULT_CLIP_PREROLL_MS). slice_from() filters on
    # timestamp, so a wider buffer leaves the ASR slice byte-identical.
    preroll = vad_capture.PrerollBuffer(max(cfg.preroll_ms, cfg.wake_clip_preroll_ms))
    # Frame counter for the ~10 s AEC residual logging cadence (125 × 80 ms = 10 s).
    _aec_frame_counter = 0
    _AEC_LOG_INTERVAL = 125
    # detector-config-hardening: count of consecutive raw frames scoring at
    # or above cfg.confidence, tracked in-loop (see the predict() call below
    # for why this is NOT delegated to openwakeword's own patience kwarg).
    _wake_patience_streak = 0
    near_miss = _NearMissTracker(cfg)

    # Arm the liveness clock before the first frame. If the capture device is
    # absent at startup, alsa_frames blocks in its reopen loop and no frame
    # ever arrives — without this, `_audio_loop_started` would stay false and
    # /health would report a permanent false 200, so the watchdog could never
    # restart a stuck-from-boot container. Stamping here makes the age grow
    # from loop entry so a never-ticking loop trips 503 after the threshold.
    health.note_audio_loop_tick()

    while True:
        # No-wake follow-up window. A prior turn's `/listen` response asked us
        # to re-arm capture WITHOUT OpenWakeWord until a deadline (the BBC
        # "what would you like to play?" prompt, etc.). Driven on the loop
        # thread (it consumes `frames`); armed off-thread by the alsa dispatch,
        # synchronously by the fixture dispatch. One hop: the window itself
        # never arms another.
        arm = follow_up.take_pending_follow_up()
        # A superseding wake (a barge-in during the orchestrator's response)
        # advances the active epoch past the arm's originating turn. Such an
        # arm is stale: the newer turn now owns the listen window + duck, so
        # driving the window — and especially its timeout `/listening/cancel`
        # — would target the WRONG token. Drop it (the orchestrator's epoch
        # gate already supersedes the stale turn). `epoch == 0` is
        # unstamped/back-compat: not checkable. The rule itself (supersession
        # beats expiry; kind picks the window) is `turn_policy.decide_pending_arm`.
        superseded = arm is not None and follow_up.follow_up_arm_superseded(arm)
        expired = (
            arm is not None
            and not superseded
            and time.monotonic_ns() >= arm.deadline_ns
        )
        arm_action = turn_policy.decide_pending_arm(
            armed=arm is not None,
            superseded=superseded,
            expired=expired,
            is_reprompt=arm is not None and arm.kind == follow_up.KIND_REPROMPT,
        )
        if arm_action is turn_policy.ArmAction.DROP_SUPERSEDED:
            LOG.info(
                "follow_up.superseded epoch=%d active=%d — dropping stale arm",
                arm.epoch,
                audio_playback.get_active_epoch(),
            )
        elif arm_action is not turn_policy.ArmAction.NONE:
            # Two kinds of armed window. A REPROMPT is the after-boop window
            # for a turn the orchestrator short-circuited (it played the boop
            # for a wake-phrase-only transcript, `.scratch/boop-then-nothing-
            # listens/01`); a CLARIFICATION answers a skill's outstanding
            # question. Same arm mechanism, different window behind it.
            if arm_action is turn_policy.ArmAction.RUN_REPROMPT_WINDOW:
                windows._run_reprompt_window(
                    cfg,
                    frames,
                    vad,
                    capture_frames=capture_frames,
                    arm=arm,
                    listen_token=follow_up.get_current_listen_token(),
                )
            else:
                windows._run_follow_up_window(
                    cfg,
                    frames,
                    vad,
                    capture_frames=capture_frames,
                    arm=arm,
                    listen_token=follow_up.get_current_listen_token(),
                )
            # Per-turn cleanup, mirroring the wake-turn exit.
            _per_turn_cleanup(model, clip_spool)
            _aec_frame_counter = 0
            _wake_patience_streak = 0
            continue

        try:
            frame = next(frames)
        except StopIteration:
            LOG.info("input stream ended")
            return
        # Audio-loop liveness heartbeat: stamp once per consumed frame on this
        # (frame-consuming) thread so /health can distinguish a live loop from
        # one that has wedged while the unit still reports active. Never stamped
        # in the PortAudio callback — that would keep ticking even if the
        # detect loop itself were starved.
        health.note_audio_loop_tick()
        # Stamp each frame as it arrives so slice_from(T - PREROLL_MS) is precise.
        preroll.append(frame.copy(), time.monotonic_ns())

        # Periodic AEC residual emission: every 125 frames (~10 s), call
        # residual_rms_dbfs() and log iff residual data is available (stereo path).
        _aec_frame_counter += 1
        if _aec_frame_counter >= _AEC_LOG_INTERVAL:
            _aec_frame_counter = 0
            rms_db = capture.residual_rms_dbfs()
            if rms_db is not None:
                LOG.info("aec.residual rms_db=%.1f", rms_db)

        # detector-config-hardening: patience is deliberately NOT implemented
        # via openwakeword's own `predict(patience=..., threshold=...)`
        # kwargs — in the installed 0.6.0, that mechanism reads
        # `self.prediction_buffer` (the PREVIOUS frames' post-patience,
        # already-zeroed scores) rather than raw scores, so the very first
        # high frame zeroes itself into history and every subsequent frame
        # sees only zeros in its lookback window: it can never fire again
        # (confirmed both by tracing model.py's predict() and empirically
        # against the installed Model — a sustained high score never returns
        # non-zero once patience is passed). We therefore track
        # N-consecutive-raw-scores-above-gate ourselves and call predict()
        # exactly as before.
        scores = model.predict(frame)
        best_score = max(scores.values()) if scores else 0.0
        near_miss.observe(best_score)
        if best_score < cfg.confidence:
            _wake_patience_streak = 0
            continue
        if cfg.wake_patience > 0:
            _wake_patience_streak += 1
            if _wake_patience_streak < cfg.wake_patience:
                continue
            _wake_patience_streak = 0

        wake_detect_ns = time.monotonic_ns()
        # Score the window the detector fired on. Read it BEFORE anything
        # else touches the model: _per_turn_cleanup resets the embedding
        # buffer.
        verifier_score = wake_verifier.safe_score(verifier, model)
        if (
            verifier_score is not None
            and cfg.wake_verifier_mode == "enforce"
            and verifier_score < cfg.wake_verifier_threshold
        ):
            _reject_wake(
                cfg,
                preroll=preroll,
                clip_spool=clip_spool,
                best_score=best_score,
                verifier_score=verifier_score,
                wake_detect_ns=wake_detect_ns,
            )
            # Same cleanup as a completed turn, so the phrase tail cannot
            # re-fire into a second rejection.
            _per_turn_cleanup(model, clip_spool)
            _aec_frame_counter = 0
            _wake_patience_streak = 0
            continue

        # Discard the partial pre-wake AEC residual window: it's <10 s and
        # the post-capture window will be contaminated by in-capture speech
        # unless we drop both the accumulator and the counter here, then
        # again at each exit path of the wake branch below.
        _aec_frame_counter = 0
        capture._aec_residual.reset()
        wake_turn.handle_wake_turn(
            cfg,
            frames,
            vad,
            boundary_probe_vad=boundary_probe_vad,
            preroll=preroll,
            capture_frames=capture_frames,
            best_score=best_score,
            wake_detect_ns=wake_detect_ns,
            clip_spool=clip_spool,
            verifier_score=verifier_score,
        )

        # Per-turn cleanup — the same helper the follow-up window exit uses.
        _per_turn_cleanup(model, clip_spool)
        _aec_frame_counter = 0
        _wake_patience_streak = 0
