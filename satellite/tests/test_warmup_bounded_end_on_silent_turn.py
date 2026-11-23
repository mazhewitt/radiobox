"""speaker-warmup: a turn that produces no spoken reply leaves the warm-up to
end at its bounded asset length, after which the kitchen is silent again.

Both WHEN branches run the real Pi (`alsa`) path through `run_loop`:

- a wake capture bails with no speech: window 1 bails, the late boop plays,
  the second window bails too, the give-up cue plays and `/listening/cancel`
  is posted;
- the turn resolves without any spoken reply: the command is captured and
  dispatched to `/listen`, the orchestrator answers with a silent no-route
  and never calls `/play-canned`.

The warm-up's "bounded timeout" is the length of the shipped `warmup` canned
asset (`sounds/canned/warmup.wav`, played by a reaper-tracked pw-play). That
pw-play is replaced by a fake whose natural end the test releases; cue
playback is recorded at `audio_playback._play_wav_blocking`.
"""
from __future__ import annotations

import threading
import time
import wave
from pathlib import Path

import numpy as np

import ack
import audio_playback
import canned
import capture
import chime
import detect_loop
import dispatch
import warmup
from tests.conftest import FakeWakeModel, build_cfg

REPO_ROOT = Path(__file__).resolve().parents[2]
SHIPPED_CANNED_DIR = REPO_ROOT / "sounds" / "canned"
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"

# Spec: the bounded timeout covers ASR + intent + reply dispatch, i.e. >= 6 s.
# Upper bound: the timeout must be bounded; anything past 10 s would hold the
# kitchen out of silence well beyond what the spec asks for.
MIN_WARMUP_S = 6.0
MAX_WARMUP_S = 10.0

SILENT_NO_ROUTE = {"ok": False, "tool": None, "result": {"state": "no_speech"}, "error": None}


class _PlayingProc:
    """A pw-play that keeps playing until `natural_end` is set."""

    def __init__(self):
        self.natural_end = threading.Event()
        self.killed = False
        self.returncode = None

    def poll(self):
        return 0 if self.natural_end.is_set() else None

    def communicate(self, *a, **k):
        self.natural_end.wait(30.0)
        self.returncode = 0
        return b"", b""

    def kill(self):
        self.killed = True
        self.natural_end.set()


class _Resp:
    status_code = 200
    text = ""

    def __init__(self, body):
        self._body = body

    def raise_for_status(self):
        pass

    def json(self):
        return self._body


def _wait_until(cond, timeout_s: float = 10.0) -> bool:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if cond():
            return True
        time.sleep(0.01)
    return cond()


def _frames(samples: np.ndarray) -> list[np.ndarray]:
    n = len(samples) // capture.FRAME_SAMPLES
    return [
        samples[i * capture.FRAME_SAMPLES:(i + 1) * capture.FRAME_SAMPLES].copy()
        for i in range(n)
    ]


def _silence(seconds: float) -> np.ndarray:
    return np.zeros(int(capture.SAMPLE_RATE * seconds), dtype=np.int16)


class _Rig:
    """The shipped canned assets, a fake warm-up pw-play, recorded cues and a
    scripted orchestrator, all installed on the alsa wake path."""

    def __init__(self, monkeypatch, *, listen_body):
        sections, by_id = canned._load_manifest_views(SHIPPED_CANNED_DIR)
        self.by_id = by_id
        self.asset = by_id.get("warmup")
        assert self.asset is not None, "shipped canned manifest must carry the warmup asset"
        with wave.open(str(self.asset), "rb") as wf:
            self.asset_s = wf.getnframes() / wf.getframerate()

        monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
        monkeypatch.setattr(canned, "_CANNED_BY_ID", dict(by_id))
        monkeypatch.setattr(canned, "_ACK_PATHS", list(sections.get("acks", [])))
        # Keep the cold-turn boop gate short; the wait itself is real.
        monkeypatch.setattr(chime, "WARMUP_LEAD_IN_MS", 50)
        monkeypatch.setattr(
            detect_loop, "Model", lambda wakeword_models: FakeWakeModel((0.99,))
        )

        self.warmups: list[_PlayingProc] = []
        self.other_spawns: list[list[str]] = []

        def _fake_popen(cmd, **kwargs):
            if str(self.asset) in cmd:
                assert cmd[0] == "pw-play"
                proc = _PlayingProc()
                self.warmups.append(proc)
                return proc
            self.other_spawns.append(list(cmd))
            raise AssertionError(f"unexpected spawn {cmd}")

        monkeypatch.setattr(warmup.subprocess, "Popen", _fake_popen)

        self.cues: list[Path] = []
        monkeypatch.setattr(
            audio_playback,
            "_play_wav_blocking",
            lambda path, **k: self.cues.append(Path(path)),
        )

        self.explicit_stops: list[bool] = []
        real_stop = warmup.stop_warmup
        monkeypatch.setattr(
            warmup, "stop_warmup", lambda: self.explicit_stops.append(True) or real_stop()
        )

        self.posted: list[str] = []

        def _post(url, **kwargs):
            self.posted.append(url)
            if url.endswith("/listening/start"):
                return _Resp({"ok": True, "result": {"epoch": 1, "listen_token": 1}})
            if url.endswith("/listen"):
                return _Resp(listen_body)
            return _Resp({"ok": True})

        monkeypatch.setattr(dispatch.requests, "post", _post)

        self.dispatch_done = threading.Event()
        real_dispatch_and_arm = dispatch._dispatch_and_arm

        def _dispatch_and_arm(*a, **k):
            try:
                real_dispatch_and_arm(*a, **k)
            finally:
                self.dispatch_done.set()

        monkeypatch.setattr(dispatch, "_dispatch_and_arm", _dispatch_and_arm)

    def cue_ids(self) -> list[str]:
        names = {path: phrase_id for phrase_id, path in self.by_id.items()}
        return [names.get(p, p.name) for p in self.cues]

    def spoken_cues(self) -> list[str]:
        """Cues that are speech (everything but the boop and the tick)."""
        return [c for c in self.cue_ids() if c not in ("boop", "tick")]

    def assert_warmup_bounded_then_silence(self) -> None:
        assert MIN_WARMUP_S <= self.asset_s <= MAX_WARMUP_S, (
            f"warm-up bounded timeout is the asset length; got {self.asset_s:.2f} s"
        )
        assert len(self.warmups) == 1, f"exactly one warm-up spawned; got {self.warmups}"
        proc = self.warmups[0]
        # The turn is over without a reply; the warm-up is still sustaining
        # signal (not torn down early) and nothing stopped it explicitly.
        assert warmup._warmup_process is proc
        assert not proc.killed
        assert self.explicit_stops == []

        # THEN: the warm-up stops at its bounded timeout, the asset's natural end.
        cues_before_end = list(self.cues)
        proc.natural_end.set()
        assert _wait_until(lambda: warmup._warmup_process is None), (
            "reaper must clear the warm-up slot when the asset ends naturally"
        )
        assert not proc.killed, "the end was natural, not a kill"
        assert self.explicit_stops == []

        # AND: the kitchen returns to silence: nothing is warming or playing,
        # and nothing new was spawned or queued after the warm-up ended.
        assert warmup._warmup_started_ns is None
        assert warmup.warmup_gate_wait_ns() == 0
        assert warmup.stop_warmup() is False, "nothing left to stop"
        assert len(self.warmups) == 1
        assert self.other_spawns == []
        assert self.cues == cues_before_end
        assert audio_playback._result_process is None


# spec: speaker-warmup/warm-up-stops-when-the-turn-produces-no-spoken-output
def test_alsa_no_speech_bail_warmup_ends_at_bounded_asset_length_then_silence(
    monkeypatch,
):
    rig = _Rig(monkeypatch, listen_body=SILENT_NO_ROUTE)
    monkeypatch.setattr(capture, "alsa_frames", lambda device, **k: iter(_frames(_silence(4.0))))

    # WHEN: wake fires and the capture bails with no speech, through the
    # late-boop second window to the give-up.
    detect_loop.run_loop(
        build_cfg(
            vad_no_speech_ms=200,
            second_window_no_speech_ms=400,
            warmup_enabled=True,
            input_mode="alsa",
        )
    )

    assert _wait_until(lambda: "i-didnt-catch-that" in rig.cue_ids()), rig.cue_ids()
    assert rig.cue_ids() == ["boop", "i-didnt-catch-that"], (
        "the no-speech path must run the late boop, second window and give-up"
    )
    assert any(u.endswith("/listening/cancel") for u in rig.posted), rig.posted
    assert not any(u.endswith("/listen") for u in rig.posted), "nothing is dispatched"

    rig.assert_warmup_bounded_then_silence()


# spec: speaker-warmup/warm-up-stops-when-the-turn-produces-no-spoken-output
def test_alsa_turn_resolved_without_spoken_reply_warmup_ends_at_bounded_asset_length_then_silence(
    monkeypatch,
):
    # The deferred ack stays pending for the whole turn, so the only thing
    # that can quiet it is the turn's own reply-less resolution.
    rig = _Rig(monkeypatch, listen_body=SILENT_NO_ROUTE)
    with wave.open(str(RADIO4_WAV), "rb") as wf:
        speech = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
    samples = np.concatenate([speech, _silence(3.0)])
    monkeypatch.setattr(capture, "alsa_frames", lambda device, **k: iter(_frames(samples)))

    # WHEN: the command is captured and dispatched, and the orchestrator
    # resolves the turn with a silent no-route and no /play-canned.
    detect_loop.run_loop(
        build_cfg(warmup_enabled=True, input_mode="alsa", ack_grace_ms=30_000)
    )

    assert rig.dispatch_done.wait(10.0), "the captured command must be dispatched"
    assert [u for u in rig.posted if u.endswith("/listen")] == [
        "http://127.0.0.1:9999/listen"
    ]
    assert not any("/play-canned" in u for u in rig.posted)
    # The turn produced no spoken output: the pending ack was quieted, not
    # played, and no give-up or retraction cue spoke.
    assert rig.spoken_cues() == [], rig.cue_ids()
    assert ack._pending_ack_timer is None, "the reply-less turn quiets its deferred ack"

    rig.assert_warmup_bounded_then_silence()
    assert rig.spoken_cues() == []
