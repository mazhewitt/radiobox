"""VAD-endpointed capture and the pre-wake ring buffer.

Holds the preroll ring buffer, the preroll boundary/priming helpers that make
a boundary-straddling command survive the wake→capture handoff, and the
VAD-endpointed capture loop. Split out of ``wakeword.py``; behaviour is
unchanged.
"""
from __future__ import annotations

import logging
import time
from collections import deque
from typing import Iterator

import numpy as np
from pysilero_vad import SileroVoiceActivityDetector

import capture

LOG = logging.getLogger("radiobox.wakeword")


class PrerollBuffer:
    """Rolling ring buffer of recent mic frames stamped with monotonic_ns.

    Holds at least ``preroll_ms`` worth of audio plus a small safety margin
    so a slice from ``T - preroll_ms`` can be served without truncation.
    Unified-barge-in uses this to prepend the wake phrase to the captured
    WAV — the orchestrator strips the phrase post-ASR before invoking the LLM.
    """

    def __init__(self, preroll_ms: int, sample_rate: int = capture.SAMPLE_RATE):
        self._preroll_ms = preroll_ms
        self._sample_rate = sample_rate
        frame_ms = max(1, (capture.FRAME_SAMPLES * 1000) // sample_rate)
        # +4 frames of safety margin to absorb scheduling jitter between
        # append() and slice_from() so the oldest in-range chunk is still
        # present at slice time.
        capacity = max(1, (preroll_ms // frame_ms) + 4)
        self._chunks: deque[tuple[int, np.ndarray]] = deque(maxlen=capacity)

    def append(self, frame: np.ndarray, timestamp_ns: int) -> None:
        self._chunks.append((timestamp_ns, frame))

    def slice_from(self, timestamp_ns: int) -> np.ndarray:
        """Return concatenated int16 samples for all chunks whose timestamp
        is >= ``timestamp_ns``. Empty if the buffer holds nothing in range.
        Logs ``wake.preroll_partial`` at DEBUG when the buffer's oldest
        chunk is later than the requested timestamp (cold-start case).
        """
        chunks = list(self._chunks)
        if not chunks:
            LOG.debug("wake.preroll_partial empty_buffer requested=%d", timestamp_ns)
            return np.empty(0, dtype=np.int16)
        oldest_ts = chunks[0][0]
        if oldest_ts > timestamp_ns:
            LOG.debug(
                "wake.preroll_partial requested=%d oldest=%d gap_ms=%d",
                timestamp_ns,
                oldest_ts,
                (oldest_ts - timestamp_ns) // 1_000_000,
            )
        selected = [arr for ts, arr in chunks if ts >= timestamp_ns]
        if not selected:
            return np.empty(0, dtype=np.int16)
        return np.concatenate(selected)


def preroll_tail_has_speech(
    preroll_slice: np.ndarray,
    *,
    threshold: float,
    boundary_ms: int,
    probe_vad: SileroVoiceActivityDetector | None = None,
) -> bool:
    """True iff the last ``boundary_ms`` of ``preroll_slice`` is continuously
    at/above ``threshold`` on a fresh VAD pass — i.e. speech was still
    ongoing at the exact moment the wake→capture handoff happened.

    Used to relax window 1's ``min_speech_ms`` gate (see
    ``DEFAULT_VAD_PREROLL_BOUNDARY_MS``) for the short-command-endpointing
    fix: a command spoken promptly after the wake word can have its onset
    (and most of its energy) inside the preroll span, decaying across the
    boundary rather than starting fresh in the live capture window.

    Runs on a SEPARATE VAD instance from window 1's live capture VAD — this
    check happens BEFORE that VAD is touched, so it must not perturb its
    recurrent state. ``probe_vad``, when supplied, is that separate instance:
    reset (cheap — no new ONNX session) at the start of every call and
    reused across wake events, so this check does not construct a fresh
    ``SileroVoiceActivityDetector`` (a new ONNX session) on every single
    wake. When omitted (e.g. ad-hoc/test callers), a throwaway instance is
    constructed and warmed here, matching the cost this parameter exists to
    avoid in the hot path. Silero is a stateful (recurrent) model: probing
    only the tail chunks cold (no preceding context) yields materially
    lower, unreliable probabilities than the same audio would score
    mid-stream, so the WHOLE preroll slice is fed through in order and only
    the outputs for chunks inside the trailing ``boundary_ms`` window are
    checked against ``threshold`` — this reproduces the probabilities the
    live capture VAD would have produced had it been running continuously
    across the boundary instead of resetting at capture-open. ``boundary_ms
    <= 0`` or an empty/short preroll slice returns False (no evidence,
    falls back to the normal gate).
    """
    if boundary_ms <= 0 or preroll_slice is None or preroll_slice.size == 0:
        return False
    n = capture.VAD_CHUNK_SAMPLES
    boundary_samples = int(boundary_ms * capture.SAMPLE_RATE / 1000)
    if boundary_samples < n:
        return False
    if probe_vad is not None:
        vad = probe_vad
        vad.reset()
    else:
        vad = SileroVoiceActivityDetector()
        # Same warm+reset convention as run_loop's main `vad` instance (see
        # its construction below): settles the ONNX session's initial state
        # before any real audio hits it, matching how the live capture VAD
        # is always primed before use.
        vad.process_array(np.zeros(capture.VAD_CHUNK_SAMPLES, dtype=np.float32))
        vad.reset()
    boundary_start = preroll_slice.size - boundary_samples
    saw_chunk = False
    ok = True
    for off in range(0, preroll_slice.size - n + 1, n):
        sub = preroll_slice[off : off + n].astype(np.float32) / 32768.0
        try:
            prob = float(vad.process_array(sub))
        except Exception as err:  # pragma: no cover - defensive
            LOG.warning("preroll-tail VAD probe failed: %s", err)
            return False
        if off >= boundary_start:
            saw_chunk = True
            if prob < threshold:
                ok = False
    return ok and saw_chunk


def prime_vad_with_preroll(vad: SileroVoiceActivityDetector, preroll_slice: np.ndarray) -> None:
    """Feed ``preroll_slice`` through ``vad`` (mutating its recurrent state)
    before window 1's live capture opens.

    Root-cause half of voice-reliability/02-vad-short-command-endpointing:
    the live capture VAD is reset (cold) at window-1 start, discarding all
    acoustic momentum from any speech already in progress. Silero is a
    stateful model — probed cold, an utterance that's mid-word when capture
    opens scores substantially lower for its first several chunks than it
    would mid-stream (measured on the 2026-07-24 corpus: turn 0b112f9a's
    first three post-wake chunks score 0.94/0.83/0.56 primed vs. 0.08/0.07/
    0.02 cold on the SAME audio). Priming with the real preroll audio right
    before the live loop starts — instead of resetting — makes the VAD's
    view of a boundary-straddling utterance match what it would have scored
    had it been running continuously. Does not touch ``vad_endpointed_capture``'s
    own per-call bookkeeping (speech_chunks/consecutive_speech/chunks_seen
    all still start at 0) — only the underlying model's hidden state.
    Failures are logged and swallowed (falls back to today's cold-start
    behaviour) rather than blocking capture.
    """
    if preroll_slice is None or preroll_slice.size == 0:
        return
    n = capture.VAD_CHUNK_SAMPLES
    for off in range(0, preroll_slice.size - n + 1, n):
        sub = preroll_slice[off : off + n].astype(np.float32) / 32768.0
        try:
            vad.process_array(sub)
        except Exception as err:  # pragma: no cover - defensive
            LOG.warning("preroll VAD priming failed; window 1 opens cold: %s", err)
            return


def vad_endpointed_capture(
    frames_iter: Iterator[np.ndarray],
    vad: SileroVoiceActivityDetector,
    *,
    max_frames: int,
    tail_ms: int,
    no_speech_ms: int,
    threshold: float,
    min_speech_ms: int = 0,
    onset_threshold: float | None = None,
) -> tuple[list[np.ndarray], bool, int, bool, int | None]:
    """Capture frames from `frames_iter` until VAD endpoints, hard cap is hit, or no speech is detected.

    Returns ``(captured_frames, speech_seen, speech_ms, no_speech_bailed,
    first_speech_ns)``. Caller dispatches when ``speech_seen`` is true;
    otherwise logs a diagnostic and returns to the listening loop.

    ``first_speech_ns`` is the ``time.monotonic_ns()`` stamp of the first VAD
    sub-chunk whose probability crossed ``threshold`` in this live capture, or
    ``None`` if no chunk ever crossed it (no command spoken). The caller pairs
    it with the wake-detect stamp to compute ``wake_to_command_gap_ms``; the
    ``None`` case is what makes "no command" distinguishable from "command at
    t=0" (the attribute is then omitted rather than emitted as 0).

    ``min_speech_ms`` requires that many milliseconds of *consecutive* speech
    chunks before the silence-tail endpoint will fire. Brief blips (mic clicks,
    music fade-out leaking during the audio duck, breath noise) reset the
    consecutive counter and don't qualify as a real utterance — so the loop
    keeps listening through a natural pause between "Hey Jarvis" and the
    command. ``min_speech_ms=0`` restores the old "any chunk counts" behaviour.

    ``onset_threshold``, when set, is the probability bar a chunk must clear
    to count toward the speech *latch* (``min_speech_ms`` consecutive chunks)
    -- window 1's lower onset gate for quieter/higher voices
    (.scratch/family-voice-recognition-gap/01). Once ``speech_seen`` has
    latched, chunks are judged against ``threshold`` again, so the
    end-of-speech tail is unchanged. ``None`` uses ``threshold`` throughout.
    """
    sub_chunk = capture.VAD_CHUNK_SAMPLES
    tail_chunks = max(1, (tail_ms + capture.VAD_CHUNK_MS - 1) // capture.VAD_CHUNK_MS)
    no_speech_chunks = max(
        1, (no_speech_ms + capture.VAD_CHUNK_MS - 1) // capture.VAD_CHUNK_MS
    )
    min_speech_chunks = (
        max(1, (min_speech_ms + capture.VAD_CHUNK_MS - 1) // capture.VAD_CHUNK_MS)
        if min_speech_ms > 0
        else 0
    )

    captured: list[np.ndarray] = []
    pending = np.empty(0, dtype=np.int16)
    silence_run = 0
    speech_seen = False
    speech_chunks = 0
    consecutive_speech = 0
    chunks_seen = 0
    first_speech_ns: int | None = None

    for _ in range(max_frames):
        try:
            frame = next(frames_iter)
        except StopIteration:
            break
        captured.append(frame.copy())
        pending = np.concatenate([pending, frame]) if pending.size else frame.copy()

        while pending.size >= sub_chunk:
            sub = pending[:sub_chunk].astype(np.float32) / 32768.0
            pending = pending[sub_chunk:]
            chunks_seen += 1
            try:
                prob = float(vad.process_array(sub))
            except Exception as err:  # pragma: no cover - defensive
                LOG.warning("VAD process failed; falling back to hard-cap: %s", err)
                return (
                    captured,
                    speech_seen,
                    speech_chunks * capture.VAD_CHUNK_MS,
                    False,
                    first_speech_ns,
                )

            bar = threshold if speech_seen or onset_threshold is None else onset_threshold
            if prob >= bar:
                # Stamp the first threshold crossing. This is the VAD-*response*
                # onset (wall-clock when process_array returned a positive for
                # this sub-chunk), so it includes one VAD-chunk processing
                # latency (~1 ms on Pi) over the true acoustic onset — fine for
                # the wake-to-command gap, which is a coarse tuning signal.
                if first_speech_ns is None:
                    first_speech_ns = time.monotonic_ns()
                speech_chunks += 1
                consecutive_speech += 1
                silence_run = 0
                # speech_seen latches once the consecutive run crosses the gate.
                if consecutive_speech >= min_speech_chunks:
                    speech_seen = True
            else:
                consecutive_speech = 0
                if speech_seen:
                    silence_run += 1
                    if silence_run >= tail_chunks:
                        return (
                            captured,
                            True,
                            speech_chunks * capture.VAD_CHUNK_MS,
                            False,
                            first_speech_ns,
                        )
                else:
                    if chunks_seen >= no_speech_chunks:
                        return captured, False, 0, True, first_speech_ns

    # End-of-stream or hard cap.
    return (
        captured,
        speech_seen,
        speech_chunks * capture.VAD_CHUNK_MS,
        False,
        first_speech_ns,
    )
