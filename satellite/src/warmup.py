"""Amplifier input-gate warm-up (openspec change ``wake-speaker-warmup``).

Owns the killable warm-up playback slot and the gate-open wait the audible
cues honour. Split out of ``wakeword.py``; behaviour is unchanged.
"""
from __future__ import annotations

import logging
import subprocess
import threading
import time

import a10_gate
import audio_playback
import canned
import chime
import config

LOG = logging.getLogger("radiobox.wakeword")


# wake-speaker-warmup: a second killable playback slot, independent of the
# result slot. The warm-up is a quiet band-limited signal played into the
# kitchen sink at wake detection so the A10's signal-sensing line-in gate is
# open by the time the spoken reply arrives (root-caused 2026-07-10). It is a
# cue (never a "result"), but unlike boop/tick it is long-running (~8 s) and so
# must be interruptible: stopped when the result dispatches or when audio was
# already playing, and otherwise left to end at its natural asset length.
_warmup_lock = threading.Lock()
_warmup_process: subprocess.Popen | None = None
_warmup_started_ns: int | None = None
_WARMUP_MISSING_WARNED = False


def _stderr_tail(err: bytes | None) -> str:
    """Last 300 chars of stderr, newlines joined with " | " so one log call
    stays one journald/Loki line."""
    tail = (err or b"").decode("utf-8", "replace").strip()[-300:]
    return " | ".join(line for line in tail.splitlines())


def _reap_warmup(proc: subprocess.Popen) -> None:
    """Wait for a warm-up process to end at its natural asset length, then
    clear the slot iff it is still the active one (a superseding start, or a
    stop_warmup(), may already have replaced/cleared it)."""
    global _warmup_process, _warmup_started_ns
    spawned_ns = getattr(proc, "_radiobox_spawned_ns", None) or time.monotonic_ns()
    try:
        _out, err = proc.communicate()
        dur_ms = (time.monotonic_ns() - spawned_ns) // 1_000_000
        rc = proc.returncode
        with _warmup_lock:
            killed_on_purpose = getattr(proc, "_radiobox_killed", False)
        if killed_on_purpose:
            LOG.info("warmup.superseded rc=%s dur_ms=%d", rc, dur_ms)
        elif rc == 0:
            tail = _stderr_tail(err)
            if tail:
                LOG.info("warmup.ended rc=0 dur_ms=%d stderr=%s", dur_ms, tail)
            else:
                LOG.info("warmup.ended rc=0 dur_ms=%d", dur_ms)
        else:
            LOG.warning("warmup.failed rc=%s stderr=%s", rc, _stderr_tail(err))
    finally:
        with _warmup_lock:
            if _warmup_process is proc:
                _warmup_process = None
                _warmup_started_ns = None


def start_warmup(cfg: "config.Config") -> None:
    """Begin the amplifier input-gate warm-up: fire-and-forget, killable.

    No-op when disabled, off the PipeWire path (the warm-up is a pw-play /
    kitchen-sink concept; the ALSA rollback path has no shared sink to warm),
    or when the asset is missing (warned once). Spawns `pw-play` as a
    background process registered in `_warmup_process` so `stop_warmup()` can
    end it early; a reaper thread clears the slot when it ends naturally. The
    calling thread never blocks on playback.

    Also nudges the A10 over its API (`a10_gate`, own flag): in the A10's
    "deaf" spells the poke alone never opens the gate."""
    global _warmup_process, _warmup_started_ns, _WARMUP_MISSING_WARNED
    a10_gate.nudge(cfg)
    if not cfg.warmup_enabled:
        return
    if not audio_playback.PIPEWIRE_MODE:
        return
    path = canned._CANNED_BY_ID.get("warmup")
    if path is None:
        if not _WARMUP_MISSING_WARNED:
            LOG.warning("warmup cue missing from canned manifest; warm-up disabled")
            _WARMUP_MISSING_WARNED = True
        return
    # This runs on the wake hot path (`run_loop`'s bare `while True`), so it
    # must never raise: a warm-up glitch must not lose the wake turn itself.
    try:
        with _warmup_lock:
            # A superseding wake could have left a prior warm-up running; kill it.
            # wake-warmup-boop-race (retry-amplification): if that prior
            # poke was STILL RUNNING, the new process is a continuation of
            # the same continuous signal into the kitchen sink — the amp
            # gate's open-progress is cumulative from the FIRST start, so
            # `_warmup_started_ns` must be PRESERVED. Resetting it here would
            # make every rapid re-wake ("took a few goes") pay a fresh full
            # gate-open lead-in before its boop, even though the gate has
            # had signal the whole time. Only stamp fresh when there was no
            # prior warm-up in flight (already ended, or none existed).
            prior_still_running = (
                _warmup_process is not None and _warmup_process.poll() is None
            )
            if prior_still_running:
                _warmup_process._radiobox_killed = True
                _warmup_process.kill()
            proc = subprocess.Popen(
                audio_playback._pwplay_command(path),
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
            )
            proc._radiobox_spawned_ns = time.monotonic_ns()
            _warmup_process = proc
            if not prior_still_running:
                _warmup_started_ns = time.monotonic_ns()
        threading.Thread(
            target=_reap_warmup, args=(proc,), daemon=True, name="radiobox-warmup-reap"
        ).start()
        LOG.info("warmup.started asset=%s", path.name)
    except Exception as err:  # never let a warm-up failure drop the wake turn
        LOG.warning("warmup start failed: %s", err)
        with _warmup_lock:
            _warmup_process = None
            _warmup_started_ns = None


def stop_warmup() -> bool:
    """Kill an in-flight warm-up. Best-effort and idempotent — a no-op when
    nothing is warming or it already ended at its natural length. Returns True
    iff it interrupted a running process. Called when the result playback
    dispatches (canned or piper) and when `/listening/start` reports audio was
    already playing (the gate is already open)."""
    global _warmup_process, _warmup_started_ns
    with _warmup_lock:
        proc = _warmup_process
        if proc is None or proc.poll() is not None:
            return False
        proc._radiobox_killed = True
        proc.kill()
        _warmup_process = None
        _warmup_started_ns = None
    LOG.info("warmup.stopped")
    return True


def warmup_gate_wait_ns() -> int:
    """wake-warmup-boop-race: how long (monotonic ns) an audible cue that
    depends on the amp gate being open must still wait for a warm-up that is
    currently in flight.

    Returns 0 — no wait — on every "warm" path: no warm-up was started
    (disabled/off-pipewire/asset missing), it already stopped (audio was
    already playing, so the gate was already open — see `stop_warmup`), or it
    already ended at its natural asset length. Only a warm-up that is STILL
    RUNNING (a cold turn: the gate was closed at wake detection and the poke
    is still opening it) yields a positive wait, capped at the elapsed time
    since it started up to the spec's gate-open lead-in ceiling
    (`WARMUP_LEAD_IN_MS`, clamped to `WARMUP_MAX_LEAD_IN_MS`) — the same
    lead-in the speaker-warmup spec already uses to model how long the A10's
    signal-sense gate takes to open (see `_warmup_lead_in_pcm`).
    """
    with _warmup_lock:
        proc = _warmup_process
        started_ns = _warmup_started_ns
    if proc is None or proc.poll() is not None or started_ns is None:
        return 0
    lead_in_ms = min(chime.WARMUP_LEAD_IN_MS, chime.WARMUP_MAX_LEAD_IN_MS)
    deadline_ns = started_ns + lead_in_ms * 1_000_000
    remaining_ns = deadline_ns - time.monotonic_ns()
    return max(0, remaining_ns)
