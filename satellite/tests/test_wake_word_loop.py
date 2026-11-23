"""wake-word-loop scenarios proven at the wake-turn driver level.

Drives `wake_turn.handle_wake_turn` (and the second / re-prompt windows and
the loopback `/play-canned` route) directly, with the network, the cues and
the playback sink replaced by recorders, so each test can assert what the
satellite would have dispatched or played for one wake turn.
"""
from __future__ import annotations

import io
import logging
import socket
import threading
import time
import types
import wave
from pathlib import Path

import numpy as np
import pytest
import requests

import ack
import audio_playback
import canned
import capture
import config
import dispatch
import http_server
import vad_capture
import wake_turn
import warmup
import windows
import follow_up
from tests.conftest import build_cfg


REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"
FRAME_NS = 80_000_000
T_NS = 50_000_000_000


class _Resp:
    status_code = 200
    text = "ok"

    def __init__(self, payload):
        self._payload = payload

    def raise_for_status(self):
        return None

    def json(self):
        return self._payload


class _Recorder:
    """Patches the turn's outside world and records what it did."""

    def __init__(self, m, *, boop_available=True):
        self.events: list = []
        self.dispatched: list[tuple[bytes, dict]] = []
        self.posts: list[tuple[str, dict]] = []
        self.listen_reply: dict = {"ok": True, "result": {}}
        m.setattr(warmup, "start_warmup", lambda cfg: None)
        m.setattr(warmup, "warmup_gate_wait_ns", lambda: 0)
        m.setattr(requests, "post", self._post)
        m.setattr(ack, "play_tick", lambda cfg: self.events.append("tick"))
        m.setattr(
            ack,
            "schedule_deferred_ack",
            lambda grace_ms, turn_id="": self.events.append("schedule_ack"),
        )
        m.setattr(canned, "play_late_boop", lambda: self.events.append("boop"))
        m.setattr(
            canned, "play_didnt_catch_that", lambda: self.events.append("gave_up")
        )
        m.setattr(
            canned,
            "_CANNED_BY_ID",
            {"boop": Path("/tmp/fake-boop.wav")} if boop_available else {},
        )
        m.setattr(dispatch, "dispatch_async", self._dispatch_async)

    def _post(self, url, **kwargs):
        self.posts.append((url, kwargs))
        self.events.append(("post", url.rsplit("/", 1)[-1]))
        if url.endswith("/listening/start"):
            return _Resp({"result": {"listen_token": 7, "epoch": 3}})
        if url.endswith("/listen"):
            return _Resp(self.listen_reply)
        return _Resp({"ok": True, "result": {}})

    def _dispatch_async(self, cfg, wav_bytes, **kw):
        self.dispatched.append((wav_bytes, kw))
        self.events.append("dispatch")


def _pcm(wav_bytes: bytes) -> np.ndarray:
    with wave.open(io.BytesIO(wav_bytes), "rb") as wf:
        return np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)


def _fixture_frames() -> list[np.ndarray]:
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    with wave.open(str(RADIO4_WAV), "rb") as wf:
        pcm = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
    n = capture.FRAME_SAMPLES
    return [pcm[i : i + n].copy() for i in range(0, len(pcm) - n + 1, n)]


def _silero():
    from pysilero_vad import SileroVoiceActivityDetector

    return SileroVoiceActivityDetector()


def _drive_one_shot_utterance(
    m, *, wake_index: int, stale_frames: int, trailing_silence_frames: int = 0
):
    """One continuous utterance (the fixture), wake detected at T on frame
    `wake_index`. Frames 0..wake_index sit in the preroll ring at
    T - (wake_index - i) * 80 ms; `stale_frames` older sentinel frames sit
    before them. Everything after T (including the T..T+80 ms audio queued
    while `/listening/start` is in flight) arrives on the live iterator,
    followed by `trailing_silence_frames` digital-silence frames."""
    frames = _fixture_frames() + [
        np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)
        for _ in range(trailing_silence_frames)
    ]
    cfg = build_cfg(preroll_ms=config.DEFAULT_PREROLL_MS, capture_ms=4000)
    rec = _Recorder(m)
    preroll = vad_capture.PrerollBuffer(1500)
    oldest = wake_index + stale_frames
    for k in range(stale_frames):
        preroll.append(
            np.full(capture.FRAME_SAMPLES, -31000 + k, dtype=np.int16),
            T_NS - (oldest - k) * FRAME_NS,
        )
    for i in range(wake_index + 1):
        preroll.append(frames[i], T_NS - (wake_index - i) * FRAME_NS)
    live = iter(frames[wake_index + 1 :])
    wake_turn.handle_wake_turn(
        cfg,
        live,
        _silero(),
        boundary_probe_vad=_silero(),
        preroll=preroll,
        capture_frames=50,
        best_score=0.99,
        wake_detect_ns=T_NS,
        clip_spool=None,
    )
    return cfg, rec, frames


# spec: wake-word-loop/preroll-includes-the-wake-phrase
def test_preroll_includes_the_wake_phrase_and_starts_600ms_before_detect(monkeypatch):
    with monkeypatch.context() as m:
        cfg, rec, frames = _drive_one_shot_utterance(m, wake_index=7, stale_frames=6)

    assert config.DEFAULT_PREROLL_MS == 600 and cfg.preroll_ms == 600
    assert len(rec.dispatched) == 1, f"one dispatch expected; events={rec.events}"
    pcm = _pcm(rec.dispatched[0][0])
    n = capture.FRAME_SAMPLES
    # Begins at the first frame stamped >= T - 600 ms (T - 560 ms): within
    # one 80 ms frame of T - 600 ms, and nothing older.
    assert np.array_equal(pcm[:n], frames[0]), "WAV must begin at ~T - 600 ms"
    assert not np.isin(pcm, np.arange(-31000, -30990)).any(), (
        "audio from before T - 600 ms must not be in the WAV"
    )
    # The whole wake phrase window (T - 500 ms .. T = frames 1..7) is there.
    assert np.array_equal(pcm[: 8 * n], np.concatenate(frames[:8]))


# spec: wake-word-loop/one-shot-command-spoken-across-the-wake-word-is-captured-intact
def test_one_shot_command_across_the_wake_word_is_dispatched_intact(monkeypatch):
    with monkeypatch.context() as m:
        _cfg, rec, frames = _drive_one_shot_utterance(m, wake_index=7, stale_frames=0)

    assert len(rec.dispatched) == 1, f"one dispatch expected; events={rec.events}"
    # Capture opened right after /listening/start, with no cue before it.
    assert rec.events[0] == ("post", "start")
    assert "boop" not in rec.events
    pcm = _pcm(rec.dispatched[0][0])
    whole = np.concatenate(frames)
    n = capture.FRAME_SAMPLES
    # Preroll (wake phrase) + live capture is ONE contiguous run of the
    # utterance: nothing clipped at the handoff, nothing (no tone) inserted,
    # and the live part carries on past the wake phrase into the command.
    assert len(pcm) > 8 * n + 10 * n, "the command after the wake phrase is captured"
    assert np.array_equal(pcm, whole[: len(pcm)])


# spec: wake-word-loop/preroll-captures-barged-in-command-audio-between-wake-detect-and-capture-open
def test_preroll_preserves_audio_barged_in_between_detect_and_capture_open(monkeypatch):
    """T..T+80 ms audio (spoken while /listening/start is in flight) is the
    first live frame; it must follow the preroll with no gap."""
    with monkeypatch.context() as m:
        _cfg, rec, frames = _drive_one_shot_utterance(m, wake_index=7, stale_frames=0)

    pcm = _pcm(rec.dispatched[0][0])
    n = capture.FRAME_SAMPLES
    # Preroll T-560..T, then the barged-in T..T+80 frame, then the capture.
    assert np.array_equal(pcm[7 * n : 8 * n], frames[7]), "wake-detect frame"
    assert np.array_equal(pcm[8 * n : 9 * n], frames[8]), (
        "the T..T+80 ms command audio must not be clipped"
    )
    assert np.array_equal(pcm[9 * n : 10 * n], frames[9])


def _no_speech():
    return ([np.zeros(800, dtype=np.int16)], False, 0, True, None)


def _speech(samples: int = 800):
    return ([np.ones(samples, dtype=np.int16)], True, 500, False, 123)


def _drive_scripted(m, rec, captures, cfg=None, **wake_kwargs):
    calls: list[dict] = []
    seq = list(captures)

    def fake_capture(frames, vad, **kw):
        calls.append(kw)
        rec.events.append("capture")
        return seq.pop(0)

    m.setattr(vad_capture, "vad_endpointed_capture", fake_capture)
    cfg = cfg or build_cfg(vad_no_speech_ms=200)
    preroll = vad_capture.PrerollBuffer(600)
    for k, frame in wake_kwargs.pop("preroll_frames", []):
        preroll.append(frame, k)
    wake_turn.handle_wake_turn(
        cfg,
        iter([]),
        types.SimpleNamespace(reset=lambda: None),
        boundary_probe_vad=types.SimpleNamespace(reset=lambda: None),
        preroll=preroll,
        capture_frames=50,
        best_score=0.97,
        wake_detect_ns=T_NS,
        clip_spool=None,
    )
    return cfg, calls


# spec: wake-word-loop/no-speech-bail-out-runs-the-boop-then-listen-decision-tree
def test_no_speech_bail_boops_then_opens_the_second_window(monkeypatch, caplog):
    with monkeypatch.context() as m, caplog.at_level(
        logging.INFO, logger="radiobox.wakeword"
    ):
        rec = _Recorder(m, boop_available=True)
        cfg, calls = _drive_scripted(m, rec, [_no_speech(), _speech()])

    assert "tick" not in rec.events and "schedule_ack" not in rec.events
    assert any("wake.no_speech" in r.message and r.levelno == logging.INFO
               for r in caplog.records)
    # Window 1 bailed and was not dispatched; boop, THEN window 2, which
    # dispatched only its own capture.
    assert rec.events == [("post", "start"), "capture", "boop", "capture", "dispatch"]
    assert calls[1]["no_speech_ms"] == cfg.second_window_no_speech_ms
    assert _pcm(rec.dispatched[0][0]).tolist() == [1] * 800
    assert not any(e == ("post", "cancel") for e in rec.events)


# spec: wake-word-loop/no-speech-bail-out-runs-the-boop-then-listen-decision-tree
def test_no_speech_bail_without_boop_asset_cancels_and_returns(monkeypatch, caplog):
    with monkeypatch.context() as m, caplog.at_level(
        logging.INFO, logger="radiobox.wakeword"
    ):
        rec = _Recorder(m, boop_available=False)
        _drive_scripted(m, rec, [_no_speech()])

    assert any("wake.no_speech" in r.message and r.levelno == logging.INFO
               for r in caplog.records)
    assert rec.events == [("post", "start"), "capture", ("post", "cancel")]
    cancel = [kw for url, kw in rec.posts if url.endswith("/listening/cancel")]
    assert cancel == [cancel[0]] and cancel[0]["json"] == {"token": 7}


_REPROMPT_REPLY = {
    "ok": True,
    "result": {"stripped_empty": True, "expecting_reprompt": True},
}


def _dispatch_and_arm_inline(m, rec):
    """Run the real dispatch-then-arm body on the calling thread (instead of
    `dispatch_async`'s daemon thread), recording the kwargs the window passed."""

    def _go(c, w, **kw):
        rec.dispatched.append((w, kw))
        rec.events.append("dispatch")
        dispatch._dispatch_and_arm(c, w, **kw)

    m.setattr(dispatch, "dispatch_async", _go)


def _listen_posts(rec):
    return [kw for url, kw in rec.posts if url.endswith("/listen")]


# spec: wake-word-loop/a-wake-word-only-utterance-whose-trailing-decay-crosses-the-boundary-dispatches-and-the-orchestrator-s-boop-re-prompts-for-the-command
def test_wake_only_decay_dispatches_then_reprompt_window_routes_as_the_wake_turn(
    monkeypatch,
):
    """Window 1: the preroll boundary vouches, one live chunk crosses, the
    wake-phrase-only WAV is dispatched; the orchestrator answers
    `{stripped_empty, expecting_reprompt}` and that arms a re-prompt window
    carrying the turn's id / epoch / confidence. Re-prompt window (driven off
    THAT arm): same patience as the no-speech second window, no boop, command
    posted source=wakeword under the originating turn, and a second
    `expecting_reprompt` reply arms nothing (one hop). Silence in it takes
    the second window's give-up branch."""
    follow_up.take_pending_follow_up()  # clear any leaked arm
    with monkeypatch.context() as m:
        rec = _Recorder(m)
        rec.listen_reply = _REPROMPT_REPLY
        _dispatch_and_arm_inline(m, rec)
        m.setattr(vad_capture, "preroll_tail_has_speech", lambda *a, **k: True)
        m.setattr(vad_capture, "prime_vad_with_preroll", lambda *a, **k: None)
        wake_frame = np.full(capture.FRAME_SAMPLES, 55, dtype=np.int16)
        _cfg, calls = _drive_scripted(
            m, rec, [([np.full(512, 66, dtype=np.int16)], True, 32, False, 1)],
            preroll_frames=[(T_NS, wake_frame)],
        )
        arm = follow_up.take_pending_follow_up()
    assert calls[0]["min_speech_ms"] == 0, "relaxed gate: any chunk counts"
    assert len(rec.dispatched) == 1
    pcm = _pcm(rec.dispatched[0][0])
    assert pcm.tolist() == [55] * capture.FRAME_SAMPLES + [66] * 512
    assert "boop" not in rec.events and "tick" not in rec.events
    turn_id = rec.dispatched[0][1]["turn_id"]
    (wake_listen,) = _listen_posts(rec)
    assert wake_listen["headers"]["X-Radiobox-Turn"] == turn_id
    # The re-prompt reply armed a re-prompt window for THIS turn.
    assert arm is not None and arm.kind == follow_up.KIND_REPROMPT
    assert (arm.turn_id, arm.epoch) == (turn_id, 3)
    assert arm.confidence == pytest.approx(0.97)

    # Re-prompt window vs the satellite's own no-speech second window.
    cfg = build_cfg(vad_no_speech_ms=200)
    kwargs_seen: dict[str, dict] = {}
    for label in ("second", "reprompt"):
        with monkeypatch.context() as m:
            rec = _Recorder(m)
            rec.listen_reply = _REPROMPT_REPLY
            _dispatch_and_arm_inline(m, rec)

            def fake_capture(frames, vad, _label=label, **kw):
                kwargs_seen[_label] = kw
                return _speech()

            m.setattr(vad_capture, "vad_endpointed_capture", fake_capture)
            vad = types.SimpleNamespace(reset=lambda: None)
            if label == "second":
                windows._run_second_window(
                    cfg, iter([]), vad, capture_frames=50, turn_id="x",
                    best_score=0.5, wake_detect_ns=None, listen_token=7, epoch=3,
                )
                follow_up.take_pending_follow_up()
            else:
                windows._run_reprompt_window(
                    cfg, iter([]), vad, capture_frames=50, arm=arm, listen_token=7,
                )
                assert "boop" not in rec.events
                (kw,) = _listen_posts(rec)
                fields = {k: v[1] for k, v in kw["files"] if k != "file"}
                assert fields["source"] == "wakeword"
                assert fields["epoch"] == "3"
                assert fields["wake_confidence"] == "0.9700"
                assert kw["headers"]["X-Radiobox-Turn"] == turn_id
                assert rec.dispatched[0][1]["allow_reprompt"] is False
                assert follow_up.take_pending_follow_up() is None, (
                    "one hop: a re-prompted command that strips to nothing "
                    "must not arm another re-prompt"
                )
    assert kwargs_seen["reprompt"]["no_speech_ms"] == cfg.second_window_no_speech_ms
    assert kwargs_seen["reprompt"]["no_speech_ms"] == kwargs_seen["second"]["no_speech_ms"]
    assert kwargs_seen["reprompt"]["max_frames"] == kwargs_seen["second"]["max_frames"]

    # Silence in the re-prompt window: the second window's give-up branch.
    with monkeypatch.context() as m:
        rec = _Recorder(m)
        m.setattr(vad_capture, "vad_endpointed_capture", lambda *a, **k: _no_speech())
        windows._run_reprompt_window(
            cfg, iter([]), types.SimpleNamespace(reset=lambda: None),
            capture_frames=50, arm=arm, listen_token=7,
        )
    assert rec.events == ["gave_up", ("post", "cancel")]
    assert rec.dispatched == []
    (cancel,) = [kw for url, kw in rec.posts if url.endswith("/listening/cancel")]
    assert cancel["json"] == {"token": 7}


def _wait_until(pred, timeout_s=5.0):
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if pred():
            return True
        time.sleep(0.01)
    return pred()


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# spec: wake-word-loop/fast-canned-result-cancels-the-deferred-ack-before-it-fires
def test_fast_canned_result_cancels_the_deferred_ack(monkeypatch, tmp_path, caplog):
    port = _free_port()
    ack_paths = [tmp_path / f"{n}.wav" for n in ("aye_alright", "right_you_are", "will_do")]
    radio4 = tmp_path / "playing_radio_4.wav"
    for p in ack_paths + [radio4]:
        p.write_bytes(b"RIFF" + b"\x00" * 40)
    played: list[Path] = []
    monkeypatch.setattr(canned, "_ACK_PATHS", ack_paths)
    monkeypatch.setattr(canned, "_CANNED_BY_ID", {"playing_radio_4": radio4})
    monkeypatch.setattr(
        audio_playback, "_play_wav_blocking", lambda path, **kw: played.append(path)
    )
    threading.Thread(
        target=http_server.run_health_server,
        args=(build_cfg(),),
        kwargs={"port": port},
        daemon=True,
    ).start()

    def _up():
        try:
            return requests.get(f"http://127.0.0.1:{port}/health", timeout=0.5).ok
        except requests.RequestException:
            return False

    assert _wait_until(_up), "health server did not start"

    ack.schedule_deferred_ack(1500, turn_id="turn-fast")
    timer = ack._pending_ack_timer
    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        resp = requests.post(f"http://127.0.0.1:{port}/play-canned/playing_radio_4", timeout=2)
    assert resp.status_code == 202
    # Cancelled inside the request, before the 202 — not left to fire later.
    assert timer.finished.is_set(), "the pending ack timer must be cancelled"
    timer.join(timeout=5)
    assert not timer.is_alive() and ack._pending_ack_timer is None
    assert _wait_until(lambda: radio4 in played)
    assert not any(p in ack_paths for p in played), f"no ack may play; played={played}"
    assert any(
        "ack.cancelled_by_result" in r.message and r.levelno == logging.INFO
        for r in caplog.records
    )


# spec: wake-word-loop/wake-captures-speech-and-endpoints-on-trailing-silence-alsa-mode
def test_alsa_wake_captures_endpoints_and_dispatches_with_tick_and_ack(monkeypatch):
    """ALSA wake: /listening/start with the 500 ms default timeout, capture
    opened with no cue, preroll from T - 600 ms prepended, the utterance
    endpointed on its trailing silence (well before the hard cap), the WAV
    dispatched on the async path, tick and deferred ack fired beside it."""
    assert config.DEFAULT_LISTENING_START_TIMEOUT_S == 0.5
    utterance = _fixture_frames()
    rms = [float(np.sqrt(np.mean(f.astype(np.float64) ** 2))) for f in utterance]
    # The fixture's speech runs through its last loud frame (RMS ~544, frame
    # 21); after that it is room noise (RMS ~100).
    last_speech = max(i for i, r in enumerate(rms) if r > 300)
    assert last_speech < len(utterance) - 4, "fixture must end in silence"
    # 40 silence frames after the fixture: the 50-frame cap would end the
    # live capture at frame 7 + 50 = 57, the iterator runs out at frame 70.
    # Only endpointing on the trailing silence ends it near last_speech.
    with monkeypatch.context() as m:
        cfg, rec, frames = _drive_one_shot_utterance(
            m, wake_index=7, stale_frames=0, trailing_silence_frames=40
        )

    (start_kw,) = [kw for url, kw in rec.posts if url.endswith("/listening/start")]
    assert start_kw["timeout"] == cfg.listening_start_timeout_s == 0.5
    # Start resolved, then capture with no cue, then the cues and the async
    # dispatch together.
    assert rec.events == [("post", "start"), "tick", "schedule_ack", "dispatch"]
    pcm = _pcm(rec.dispatched[0][0])
    n = capture.FRAME_SAMPLES
    whole = np.concatenate(frames)
    # Preroll (wake phrase, from T - 560 ms) then the utterance, contiguous.
    assert np.array_equal(pcm, whole[: len(pcm)])
    assert np.array_equal(pcm[: 8 * n], np.concatenate(frames[:8]))
    # The whole utterance is in (through its last speech frame), and the
    # capture ended about VAD_TAIL_MS after it: tail_ms / 80 ms frames, plus
    # up to two frames of VAD sub-chunk granularity and onset latency.
    assert len(pcm) % n == 0
    end_frame = len(pcm) // n  # index of the first frame NOT captured
    tail_frames = -(-cfg.vad_tail_ms // (FRAME_NS // 1_000_000))
    assert end_frame > last_speech, (
        f"capture cut mid-utterance: ended at frame {end_frame}, "
        f"speech runs through frame {last_speech}"
    )
    assert end_frame <= last_speech + 1 + tail_frames + 2, (
        f"capture ran on past the trailing-silence tail: ended at frame "
        f"{end_frame}, speech ended at frame {last_speech}, tail {tail_frames}"
    )


# spec: wake-word-loop/after-boop-no-speech-posts-listening-cancel
def test_after_boop_no_speech_logs_and_posts_cancel_with_token(monkeypatch, caplog):
    assert config.DEFAULT_LISTENING_CANCEL_TIMEOUT_S <= 0.5
    with monkeypatch.context() as m, caplog.at_level(
        logging.INFO, logger="radiobox.wakeword"
    ):
        rec = _Recorder(m, boop_available=True)
        cfg, calls = _drive_scripted(m, rec, [_no_speech(), _no_speech()])

    assert rec.events == [
        ("post", "start"), "capture", "boop", "capture", "gave_up", ("post", "cancel"),
    ]
    assert rec.dispatched == []
    assert any(
        "wake.no_speech_after_boop" in r.message and r.levelno == logging.INFO
        for r in caplog.records
    )
    (cancel,) = [kw for url, kw in rec.posts if url.endswith("/listening/cancel")]
    assert cancel["json"] == {"token": 7}
    assert cancel["timeout"] == cfg.listening_cancel_timeout_s <= 0.5

    # Returns to listening regardless of the cancel outcome.
    with monkeypatch.context() as m:
        rec = _Recorder(m, boop_available=True)

        def _refuse(url, **kwargs):
            if url.endswith("/listening/cancel"):
                rec.events.append(("post", "cancel"))
                raise requests.ConnectionError("refused")
            return rec._post(url, **kwargs)

        m.setattr(requests, "post", _refuse)
        _drive_scripted(m, rec, [_no_speech(), _no_speech()])
    assert rec.events[-1] == ("post", "cancel")


# spec: wake-word-loop/boop-then-listen-captures-the-user-s-follow-up-command
def test_boop_then_listen_drains_then_dispatches_without_tick_or_ack(
    monkeypatch, tmp_path, caplog
):
    boop = tmp_path / "boop.wav"
    boop.write_bytes(b"RIFF")
    played: list[tuple[Path, dict]] = []
    sleeps: list[float] = []
    real_boop = canned.play_late_boop
    with monkeypatch.context() as m, caplog.at_level(
        logging.INFO, logger="radiobox.wakeword"
    ):
        rec = _Recorder(m, boop_available=True)
        m.setattr(canned, "_CANNED_BY_ID", {"boop": boop})
        m.setattr(canned, "play_late_boop", real_boop)
        m.setattr(
            audio_playback,
            "_play_wav_blocking",
            lambda path, **kw: played.append((path, kw)),
        )
        m.setattr(windows.time, "sleep", lambda s: sleeps.append(s))
        cfg, calls = _drive_scripted(m, rec, [_no_speech(), _speech()])

    assert _wait_until(lambda: played)
    # The boop, on the default (canned-ack) sink: no sink override.
    assert played == [(boop, {})]
    assert sleeps == [0.25], "~250 ms boop drain before the second window"
    assert calls[1]["no_speech_ms"] == cfg.second_window_no_speech_ms
    assert config.DEFAULT_SECOND_WINDOW_NO_SPEECH_MS == 6000
    assert "tick" not in rec.events and "schedule_ack" not in rec.events
    assert len(rec.dispatched) == 1 and rec.events[-1] == "dispatch"
    assert any(
        "wake.boop_then_listen_dispatch speech_ms=500" in r.getMessage()
        and r.levelno == logging.INFO
        for r in caplog.records
    )


class _FailingPost:
    def __init__(self, outcome):
        self.calls = 0
        self.outcome = outcome

    def __call__(self, url, **kwargs):
        self.calls += 1
        if isinstance(self.outcome, Exception):
            raise self.outcome
        resp = requests.Response()
        resp.status_code = self.outcome
        resp.url = url
        return resp


@pytest.mark.parametrize(
    "outcome",
    [requests.ConnectionError("unreachable"), requests.Timeout("slow"), 500],
    ids=["unreachable", "timeout", "non_2xx"],
)
# spec: wake-word-loop/cancel-post-failure-is-logged-and-ignored
def test_cancel_post_failure_is_logged_once_and_not_retried(
    monkeypatch, caplog, outcome
):
    poster = _FailingPost(outcome)
    with monkeypatch.context() as m, caplog.at_level(
        logging.WARNING, logger="radiobox.wakeword"
    ):
        rec = _Recorder(m, boop_available=False)

        def _post(url, **kwargs):
            if url.endswith("/listening/cancel"):
                return poster(url, **kwargs)
            return rec._post(url, **kwargs)

        m.setattr(requests, "post", _post)
        # The wake turn gives up (no boop) and returns despite the failure.
        _drive_scripted(m, rec, [_no_speech()])

    assert poster.calls == 1, "no retry"
    warns = [
        r for r in caplog.records
        if "listening_cancel_failed" in r.getMessage() and r.levelno == logging.WARNING
    ]
    assert len(warns) == 1


# spec: wake-word-loop/double-bail-cue-degrades-gracefully-when-the-asset-is-missing
def test_double_bail_with_missing_cue_warns_once_and_stays_silent(
    monkeypatch, caplog
):
    played: list = []
    real_didnt = canned.play_didnt_catch_that
    with monkeypatch.context() as m, caplog.at_level(
        logging.WARNING, logger="radiobox.wakeword"
    ):
        rec = _Recorder(m, boop_available=True)  # boop present, cue absent
        m.setattr(canned, "play_didnt_catch_that", real_didnt)
        m.setattr(canned, "_CUE_MISSING_WARNED", set())
        m.setattr(
            audio_playback, "_play_wav_blocking", lambda *a, **k: played.append(a)
        )
        for _ in range(2):
            _drive_scripted(m, rec, [_no_speech(), _no_speech()])

    warns = [
        r for r in caplog.records
        if "i-didnt-catch-that" in r.getMessage() and r.levelno == logging.WARNING
    ]
    assert len(warns) == 1, "WARN once for the missing cue"
    assert played == [], "no audible cue"
    # Both turns ran to the end (released the listen window) without raising.
    assert rec.events.count(("post", "cancel")) == 2
