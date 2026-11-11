"""Environment-driven configuration for the wake-word service.

Holds the tuning defaults, the frozen ``Config`` snapshot and the env parsing
that builds it. Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import os
from dataclasses import dataclass
from pathlib import Path

LOG = logging.getLogger("radiobox.wakeword")


DEFAULT_CONFIDENCE = 0.72
# OpenWakeWord detector-side VAD gate (RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD);
# 0.0 = off. Not DEFAULT_VAD_THRESHOLD, which is the post-wake capture VAD.
DEFAULT_WAKE_DETECTOR_VAD_THRESHOLD = 0.5
DEFAULT_CAPTURE_MS = 4000
DEFAULT_MODEL = "hey_jarvis"
DEFAULT_LISTENING_START_TIMEOUT_S = 0.5
# Same shape as /listening/start — fire-and-forget with a short timeout.
# The orchestrator's watchdog backstops failures, so retrying is wasted.
DEFAULT_LISTENING_CANCEL_TIMEOUT_S = 0.5
DEFAULT_VAD_TAIL_MS = 300
# Lowered 1500 → 1000 → 500, then raised 500 → 800
# (.scratch/satellite-post-wake-endpointing/01, option C): 500 ms closed
# window 1 on people who pause after the wake word. Verifier-rejected false
# wakes open no capture, so the longer grace only costs a ~300 ms later boop
# for someone who waits. Inventory: wake_vad_no_speech_ms in group_vars.
DEFAULT_VAD_NO_SPEECH_MS = 800
# After the late-boop fires, capture re-opens for a second window so the
# user can speak their command in response. The user is explicitly waiting
# for the boop cue here, so be far more patient than the first window's
# tighter 800 ms, which is tuned to fire the boop quickly when nothing
# follows the wake word.
#
# Raised 3000 → 6000 (.scratch/archive/boop-then-nothing-listens/02). At 3000 ms,
# 20 of 46 second windows in a week of prod timed out — every one of them
# inside a 90 ms band at the ceiling, which is the signature of a clock
# running out rather than of users who said nothing. The window is also
# ~200 ms shorter in practice than the number suggests (it opens 250 ms
# into a 400 ms cue), and the successful turns' speech onsets tail out past
# 4.6 s. Cost of the raise: a silent false wake holds the duck ~3 s longer
# before the spoken "I didn't catch that".
DEFAULT_SECOND_WINDOW_NO_SPEECH_MS = 6000
# How long an orchestrator-triggered RE-PROMPT arm stays fresh
# (`.scratch/archive/boop-then-nothing-listens/01`). The arm is written by the
# dispatch thread when the `/listen` response lands and read by the detect
# loop on its next iteration — normally one frame (~80 ms) later — so this is
# only a staleness bound for the case where the loop is busy elsewhere. It is
# NOT the window's patience: the re-prompt window is the after-boop window
# and uses DEFAULT_SECOND_WINDOW_NO_SPEECH_MS like any other.
DEFAULT_REPROMPT_ARM_MS = 2000
DEFAULT_VAD_THRESHOLD = 0.5
# Pre-capture ring buffer depth. Sized to fit the "hey jarvis" wake phrase
# (~600 ms typical) so the dispatched WAV begins right before the wake
# phrase. Trimmed from 1500 → 600 ms to reduce pre-wake radio/chime bleed
# when audio is playing (see .scratch/preroll-radio-bleed-needs-aec — the
# full fix is hardware AEC on the XVF3800). The orchestrator strips the
# wake phrase from the ASR transcript before LLM invocation.
DEFAULT_PREROLL_MS = 600

# Pre-detection audio saved into the WAKE-CLIP CORPUS (wake_clips), which is
# deliberately LONGER than the ASR preroll above. OpenWakeWord classifies a
# ~1.4 s context window and fires 96-700 ms after the phrase ends, so a clip
# that starts 600 ms before the fire has a truncated wake phrase in it.
# Measured 2026-08-09 by replaying the labelled 486-clip corpus through the
# production config: only 36 % of true fires and 3 % of false fires could be
# reproduced (median true peak 0.35 against the 0.72 gate) — the corpus could
# not reproduce the very detections it exists to explain, which blocks both
# the offline knob sweep and custom-verifier training (whose feature
# extraction only captures frames scoring >= 0.5).
# 2000 ms covers the ~1.4 s window plus the late-fire spread.
DEFAULT_CLIP_PREROLL_MS = 2000


# Require sustained continuous speech before the silence-tail endpoint can
# trigger. Filters out brief noise (music fade-out leaking through the mic
# during /listening/start audio duck, throat clearing, breath) so the loop
# doesn't endpoint on a 32-ms blip before the user has actually started
# speaking the command. Set to 0 to restore the old "any chunk counts"
# behaviour.
DEFAULT_VAD_MIN_SPEECH_MS = 200
# Window 1's onset gate (.scratch/family-voice-recognition-gap/01, Finding 4):
# a lower bar for the START of the command after the wake word, window 1
# only. Silero scores a far-field higher voice at 0.2-0.6 where a close
# lower one scores 0.85+, so at the shared 0.5 / 200 ms bar inside the
# 500 ms no-speech window, window 1 bailed (late boop over the speaker) on
# 13% of higher-voice real commands vs 2% for lower voices. 0.35 / 128 ms
# cut that to 5% / 0% in an offline replay of 1,036 prod clips. Once speech
# has latched, the end-of-speech tail still uses DEFAULT_VAD_THRESHOLD, so
# a capture doesn't run on into background audio.
DEFAULT_VAD_ONSET_THRESHOLD = 0.35
DEFAULT_VAD_ONSET_MIN_SPEECH_MS = 128
# voice-reliability/02-vad-short-command-endpointing: a short imperative
# ("stop", "resume") spoken promptly after the wake word can have its speech
# energy sitting mostly (or entirely) in the preroll span, with only a
# fast-decaying tail crossing into the live capture window — too brief to
# satisfy DEFAULT_VAD_MIN_SPEECH_MS's normal 200 ms consecutive-speech gate
# (corpus replay: 2026-07-24 turns 911ce25a "Jarvis, resume" and 0b112f9a
# "Jarvis stop" both showed continuous VAD-positive speech right up to and
# across the preroll/capture boundary, but only 32-96 ms of it landed in the
# live window). When the last `DEFAULT_VAD_PREROLL_BOUNDARY_MS` of the
# preroll was continuously above `vad_threshold` (checked once, before
# window 1 opens — see `preroll_tail_has_speech`), the first window's
# min-speech gate is relaxed to "any single chunk counts" (min_speech_ms=0)
# for that call only — the preroll already supplied the sustained-speech
# evidence min_speech_ms normally requires live. This does NOT touch the
# false-wake corpus (verified: all 6 known 2026-07-24 false-wake clips have
# ZERO post-wake VAD-positive chunks, so the relaxed gate has nothing to
# latch onto) but DOES let some wake-word-only utterances (whose trailing
# "...arvis" decay is acoustically indistinguishable from a real command's
# decay at this boundary) through to dispatch instead of the boop/second-
# window path — a disclosed, accepted trade-off, see the
# vad-short-command-endpointing change proposal for the corpus numbers.
DEFAULT_VAD_PREROLL_BOUNDARY_MS = 96

DEFAULT_WAKE_VERIFIER_THRESHOLD = 0.62
# Near-miss logging (.scratch/family-voice-recognition-gap/01, Plan A item 3).
DEFAULT_WAKE_NEAR_MISS_FLOOR = 0.2
DEFAULT_WAKE_NEAR_MISS_INTERVAL_S = 30.0
DEFAULT_WAKE_VERIFIER_MODE = "enforce"
WAKE_VERIFIER_MODES = ("enforce", "shadow")


@dataclass(frozen=True)
class Config:
    enabled: bool
    input_mode: str
    capture_device: str
    fixture_path: Path | None
    model_name: str
    confidence: float
    capture_ms: int
    orchestrator_url: str
    request_timeout_s: float
    listening_start_timeout_s: float
    listening_cancel_timeout_s: float = DEFAULT_LISTENING_CANCEL_TIMEOUT_S
    vad_tail_ms: int = DEFAULT_VAD_TAIL_MS
    vad_no_speech_ms: int = DEFAULT_VAD_NO_SPEECH_MS
    # How long the after-boop window waits for the user to START speaking.
    # Both entries into that window use it — the satellite's own no-speech
    # bail and the orchestrator's re-prompt — so this one number sets the
    # patience of every "Hey Jarvis" + pause. See
    # DEFAULT_SECOND_WINDOW_NO_SPEECH_MS for why 6000.
    second_window_no_speech_ms: int = DEFAULT_SECOND_WINDOW_NO_SPEECH_MS
    vad_threshold: float = DEFAULT_VAD_THRESHOLD
    vad_min_speech_ms: int = DEFAULT_VAD_MIN_SPEECH_MS
    # Window 1 only; see DEFAULT_VAD_ONSET_THRESHOLD.
    vad_onset_threshold: float = DEFAULT_VAD_ONSET_THRESHOLD
    vad_onset_min_speech_ms: int = DEFAULT_VAD_ONSET_MIN_SPEECH_MS
    # voice-reliability/02-vad-short-command-endpointing: see
    # DEFAULT_VAD_PREROLL_BOUNDARY_MS docstring. 0 disables the relaxed-gate
    # check entirely (window 1 always uses the full vad_min_speech_ms gate).
    vad_preroll_boundary_ms: int = DEFAULT_VAD_PREROLL_BOUNDARY_MS
    # voice-reliability/02-vad-short-command-endpointing: prime the live
    # capture VAD with the preroll audio before window 1 opens, instead of
    # starting cold. See `prime_vad_with_preroll`. Default on; the knob
    # exists as an escape hatch if priming ever proves troublesome on real
    # hardware (extra per-wake VAD inference over ~preroll_ms of audio).
    vad_prime_from_preroll: bool = True
    preroll_ms: int = DEFAULT_PREROLL_MS
    # Pre-detection audio kept for the wake-clip corpus only (never sent to
    # ASR). See DEFAULT_CLIP_PREROLL_MS for why it must exceed preroll_ms.
    wake_clip_preroll_ms: int = DEFAULT_CLIP_PREROLL_MS
    # When true, the preroll-rescue path is allowed to fire even when
    # `/listening/start` reports that audio WAS playing. Set on hardware
    # with reliable AEC (e.g. Jabra Chat 50, ReSpeaker XVF3800) where the
    # mic-captured preroll is substantially cleaner than the raw playback
    # signal — the post-wake portion can be trusted to contain only the
    # user's command. Default false preserves UTM-safe behaviour (no AEC,
    # preroll would be radio audio).
    hardware_aec: bool = False
    # defer-speech-ack-with-tick: speech-end tick + deferred speech ack.
    ack_grace_ms: int = 1500
    tick_enabled: bool = True
    tick_volume_db: float = 0.0
    # wake-speaker-warmup: play a quiet warm-up signal at wake detection so the
    # kitchen amplifier's signal-sensing input gate is open before the reply.
    warmup_enabled: bool = False
    # wake-warmup-boop-race/02: also open the A10's line-in gate over its
    # LinkPlay API (`setPlayerCmd:resume`) — works in the A10's "deaf" spells,
    # when the warm-up poke alone doesn't. Empty host = off.
    a10_gate_nudge_enabled: bool = False
    a10_host: str = ""
    # detector-config-hardening: three independent, env-gated false-wake
    # defences. Patience and speex default OFF (0 / False); the detector VAD
    # defaults to the tuned deployed value (group_vars
    # wake_detector_vad_threshold, pinned by
    # deploy/_lib/tests/test_satellite_defaults.py).
    #
    # Require N consecutive frames above `confidence` before predict() fires
    # (openwakeword's `patience` mechanism). 0 = off (today's single-frame
    # behaviour). Costs up to N * FRAME_MS of wake latency.
    wake_patience: int = 0
    # Constructs the detector Model with Silero VAD gating the trigger
    # pre-fire (`Model(vad_threshold=X)`). 0 = off — bare construction.
    # Distinct from `vad_threshold` above, which gates the POST-wake capture
    # endpoint, not the detector itself.
    wake_detector_vad_threshold: float = DEFAULT_WAKE_DETECTOR_VAD_THRESHOLD
    # Constructs the detector Model with Speex noise suppression
    # (`Model(enable_speex_noise_suppression=True)`), Linux-only.
    wake_speex_ns: bool = False
    # Second-stage verifier (.scratch/wake-false-activation-reduction/05): a
    # numpy LR over the detector's own window at the fire instant. Empty path
    # = off (today's behaviour). `enforce` drops fires scoring below the
    # threshold (no turn; clip + span still emitted); `shadow` only records
    # the score. 0.62 = the 1 %-true-loss point of experiment 1.
    wake_verifier_path: str = ""
    wake_verifier_threshold: float = DEFAULT_WAKE_VERIFIER_THRESHOLD
    wake_verifier_mode: str = DEFAULT_WAKE_VERIFIER_MODE
    # Near-miss logging: a contiguous run of detector scores >= floor that
    # never reaches `confidence` emits one `wake.near_miss` span (peak +
    # threshold), at most one per interval. Log-only: no clip, no verifier,
    # no turn. Floor 0 = off.
    wake_near_miss_floor: float = DEFAULT_WAKE_NEAR_MISS_FLOOR
    wake_near_miss_interval_s: float = DEFAULT_WAKE_NEAR_MISS_INTERVAL_S



def load_config() -> Config:
    def _bool(name: str, default: bool) -> bool:
        raw = os.environ.get(name)
        if raw is None:
            return default
        return raw.strip().lower() in {"1", "true", "yes", "on"}

    def _required(name: str) -> str:
        value = os.environ.get(name)
        if not value:
            raise RuntimeError(f"required env var {name} is unset")
        return value

    input_mode = os.environ.get("RADIOBOX_WAKE_INPUT", "alsa").strip().lower()
    if input_mode not in {"alsa", "fixture"}:
        raise RuntimeError(
            f"RADIOBOX_WAKE_INPUT must be 'alsa' or 'fixture', got {input_mode!r}"
        )

    fixture_path: Path | None = None
    if input_mode == "fixture":
        fixture_path = Path(_required("RADIOBOX_WAKE_FIXTURE_PATH"))

    return Config(
        enabled=_bool("RADIOBOX_WAKE_ENABLED", True),
        input_mode=input_mode,
        capture_device=os.environ.get("RADIOBOX_WAKE_CAPTURE_DEVICE", "default"),
        fixture_path=fixture_path,
        model_name=os.environ.get("RADIOBOX_WAKE_MODEL", DEFAULT_MODEL),
        confidence=float(
            os.environ.get("RADIOBOX_WAKE_CONFIDENCE", str(DEFAULT_CONFIDENCE))
        ),
        capture_ms=int(
            os.environ.get("RADIOBOX_WAKE_CAPTURE_MS", str(DEFAULT_CAPTURE_MS))
        ),
        orchestrator_url=_required("RADIOBOX_ORCHESTRATOR_URL").rstrip("/"),
        # INVARIANT: this read timeout must stay comfortably ABOVE the
        # orchestrator's intent-LLM deadline plus TTS-dispatch headroom
        # (RADIOBOX_INTENT_LLM_DEADLINE_SECS, default 10 — see
        # VoiceConfig::for_intent in crates/radiobox-voice/src/types.rs).
        # If this fires first, the orchestrator's spoken error goes to a
        # closed socket and the turn is silently swallowed (prod incident
        # 2026-07-08, .scratch/voice-turn-mixup/03-*).
        request_timeout_s=float(os.environ.get("RADIOBOX_WAKE_TIMEOUT_S", "30")),
        listening_start_timeout_s=float(
            os.environ.get(
                "RADIOBOX_WAKE_LISTENING_START_TIMEOUT_S",
                str(DEFAULT_LISTENING_START_TIMEOUT_S),
            )
        ),
        listening_cancel_timeout_s=float(
            os.environ.get(
                "RADIOBOX_WAKE_LISTENING_CANCEL_TIMEOUT_S",
                str(DEFAULT_LISTENING_CANCEL_TIMEOUT_S),
            )
        ),
        vad_tail_ms=int(
            os.environ.get("RADIOBOX_WAKE_VAD_TAIL_MS", str(DEFAULT_VAD_TAIL_MS))
        ),
        vad_no_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_NO_SPEECH_MS", str(DEFAULT_VAD_NO_SPEECH_MS)
            )
        ),
        second_window_no_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS",
                str(DEFAULT_SECOND_WINDOW_NO_SPEECH_MS),
            )
        ),
        vad_threshold=float(
            os.environ.get("RADIOBOX_WAKE_VAD_THRESHOLD", str(DEFAULT_VAD_THRESHOLD))
        ),
        vad_min_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_MIN_SPEECH_MS", str(DEFAULT_VAD_MIN_SPEECH_MS)
            )
        ),
        vad_onset_threshold=float(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_ONSET_THRESHOLD", str(DEFAULT_VAD_ONSET_THRESHOLD)
            )
        ),
        vad_onset_min_speech_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS",
                str(DEFAULT_VAD_ONSET_MIN_SPEECH_MS),
            )
        ),
        vad_preroll_boundary_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS",
                str(DEFAULT_VAD_PREROLL_BOUNDARY_MS),
            )
        ),
        vad_prime_from_preroll=_bool("RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL", True),
        preroll_ms=int(
            os.environ.get("RADIOBOX_WAKE_PREROLL_MS", str(DEFAULT_PREROLL_MS))
        ),
        wake_clip_preroll_ms=int(
            os.environ.get(
                "RADIOBOX_WAKE_CLIP_PREROLL_MS", str(DEFAULT_CLIP_PREROLL_MS)
            )
        ),
        hardware_aec=_bool("RADIOBOX_WAKE_HARDWARE_AEC", False),
        ack_grace_ms=int(os.environ.get("RADIOBOX_ACK_GRACE_MS", "1500")),
        tick_enabled=_bool("RADIOBOX_TICK_ENABLED", True),
        tick_volume_db=float(os.environ.get("RADIOBOX_TICK_VOLUME_DB", "0")),
        warmup_enabled=_bool("RADIOBOX_WARMUP_ENABLED", False),
        a10_gate_nudge_enabled=_bool("RADIOBOX_A10_GATE_NUDGE_ENABLED", False),
        a10_host=os.environ.get("RADIOBOX_A10_HOST", "").strip(),
        wake_patience=_non_negative_int(
            "RADIOBOX_WAKE_PATIENCE",
            int(os.environ.get("RADIOBOX_WAKE_PATIENCE", "0")),
        ),
        wake_detector_vad_threshold=_non_negative_float(
            "RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD",
            float(os.environ.get(
                "RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD",
                str(DEFAULT_WAKE_DETECTOR_VAD_THRESHOLD),
            )),
        ),
        wake_speex_ns=_bool("RADIOBOX_WAKE_SPEEX_NS", False),
        wake_verifier_path=os.environ.get("RADIOBOX_WAKE_VERIFIER_PATH", "").strip(),
        wake_verifier_threshold=float(
            os.environ.get(
                "RADIOBOX_WAKE_VERIFIER_THRESHOLD", str(DEFAULT_WAKE_VERIFIER_THRESHOLD)
            )
        ),
        wake_near_miss_floor=_non_negative_float(
            "RADIOBOX_WAKE_NEAR_MISS_FLOOR",
            float(os.environ.get(
                "RADIOBOX_WAKE_NEAR_MISS_FLOOR", str(DEFAULT_WAKE_NEAR_MISS_FLOOR)
            )),
        ),
        wake_near_miss_interval_s=_non_negative_float(
            "RADIOBOX_WAKE_NEAR_MISS_INTERVAL_S",
            float(os.environ.get(
                "RADIOBOX_WAKE_NEAR_MISS_INTERVAL_S",
                str(DEFAULT_WAKE_NEAR_MISS_INTERVAL_S),
            )),
        ),
        wake_verifier_mode=_verifier_mode(
            os.environ.get("RADIOBOX_WAKE_VERIFIER_MODE", DEFAULT_WAKE_VERIFIER_MODE)
        ),
    )


def _verifier_mode(raw: str) -> str:
    """Unknown mode -> shadow with a WARN: a typo must never silently start
    rejecting wakes, and must never crash the wake service either."""
    mode = raw.strip().lower()
    if mode not in WAKE_VERIFIER_MODES:
        LOG.warning(
            "RADIOBOX_WAKE_VERIFIER_MODE=%r unknown (expected %s); using shadow",
            raw, "|".join(WAKE_VERIFIER_MODES),
        )
        return "shadow"
    return mode


def _non_negative_int(name: str, value: int) -> int:
    """Clamp a negative detector-hardening knob to 0 (off) with a WARN,
    rather than silently propagating a nonsensical negative patience count."""
    if value < 0:
        LOG.warning(
            "%s=%d is negative; treating as disabled (0)", name, value
        )
        return 0
    return value


def _non_negative_float(name: str, value: float) -> float:
    """Float counterpart of `_non_negative_int` for the VAD-threshold knob."""
    if value < 0:
        LOG.warning(
            "%s=%s is negative; treating as disabled (0)", name, value
        )
        return 0.0
    return value
