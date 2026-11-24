"""wake-word-loop: the speech-end tick, the deferred speech ack, fixture-mode
capture, and the committed canned phrase set.

Playback is replaced by a fake `_play_wav_blocking` that records what it was
asked to play and, for the ack, blocks until the test releases it, so "the
ack is still playing" is an observable state rather than a timing guess.
Every wait polls its condition against a bounded deadline.
"""
from __future__ import annotations

import logging
import re
import socket
import subprocess
import sys
import threading
import time
import tomllib
import urllib.request
from pathlib import Path

import numpy as np
import pytest
import sounddevice

import ack
import audio_playback
import canned
import capture
import config
import detect_loop
import dispatch
import http_server
import vad_capture
import wake_turn
from tests.conftest import build_cfg
from turn_policy import ActionKind, TurnAction, WavSource

REPO_ROOT = Path(__file__).resolve().parents[2]
CANNED_DIR = REPO_ROOT / "sounds" / "canned"
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"
DEADLINE_S = 10.0


def _wait_until(predicate, what: str) -> None:
    deadline = time.monotonic() + DEADLINE_S
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.01)
    raise AssertionError(f"timed out waiting for {what}")


def _messages(caplog, level: int) -> list[str]:
    return [r.getMessage() for r in caplog.records if r.levelno == level]


class _FakeResp:
    status_code = 200
    text = ""

    def json(self):
        return {}


class _Player:
    """`_play_wav_blocking` double on the canned-ack sink.

    Records (event, path, monotonic time) and the call's kwargs. An ack WAV
    blocks until `release_ack` is set, so "the ack is mid-playback" is an
    observable state. The one production stop mechanism,
    `audio_playback.stop_result_playback`, is routed to `stop`, which cuts a
    playing ack short and records it as "interrupted"."""

    def __init__(self, ack_paths: list[Path]):
        self.ack_paths = set(ack_paths)
        self.release_ack = threading.Event()
        self.stopped = threading.Event()
        self.events: list[tuple[str, Path, float]] = []
        self.kwargs: dict[Path, dict] = {}
        self._lock = threading.Lock()

    def _record(self, event: str, path: Path) -> None:
        with self._lock:
            self.events.append((event, path, time.monotonic()))

    def __call__(self, path, **kwargs):
        path = Path(path)
        with self._lock:
            self.kwargs[path] = kwargs
        self._record("start", path)
        if path in self.ack_paths:
            deadline = time.monotonic() + DEADLINE_S
            while not (self.release_ack.is_set() or self.stopped.is_set()):
                assert time.monotonic() < deadline, "ack never released"
                self.release_ack.wait(0.01)
            if self.stopped.is_set():
                self._record("interrupted", path)
                return
        self._record("end", path)

    def stop(self) -> bool:
        self.stopped.set()
        return True

    def snapshot(self) -> list[tuple[str, Path, float]]:
        with self._lock:
            return list(self.events)

    def at(self, event: str, path: Path) -> float | None:
        return next((t for e, p, t in self.snapshot() if (e, p) == (event, path)), None)

    def started(self, path: Path) -> bool:
        return self.at("start", path) is not None

    def ended(self, path: Path) -> bool:
        return self.at("end", path) is not None


@pytest.fixture
def canned_set(monkeypatch, tmp_path):
    """A loaded manifest: one ack WAV, one result WAV, the tick cue."""
    paths = {}
    for phrase_id in ("right_you_are", "playing_radio_4", "tick"):
        path = tmp_path / f"{phrase_id}.wav"
        path.write_bytes(b"RIFF" + b"\x00" * 40)
        paths[phrase_id] = path
    monkeypatch.setattr(canned, "_CANNED_BY_ID", dict(paths))
    monkeypatch.setattr(canned, "_ACK_PATHS", [paths["right_you_are"]])
    return paths


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _serve(cfg) -> str:
    """Start the real loopback HTTP server; return its base URL once up."""
    port = _free_port()
    threading.Thread(
        target=http_server.run_health_server, args=(cfg,), kwargs={"port": port}, daemon=True
    ).start()
    base = f"http://127.0.0.1:{port}"
    deadline = time.monotonic() + DEADLINE_S
    while True:
        try:
            with urllib.request.urlopen(f"{base}/health", timeout=1) as resp:
                if resp.status == 200:
                    return base
        except OSError:
            pass
        assert time.monotonic() < deadline, "satellite HTTP server never came up"
        time.sleep(0.02)


def _post_play_canned(base: str, phrase_id: str) -> int:
    """The orchestrator's result-bearing dispatch. urllib, not requests: the
    dispatch helper below patches `requests.post` for the /listen upload."""
    req = urllib.request.Request(f"{base}/play-canned/{phrase_id}", data=b"", method="POST")
    with urllib.request.urlopen(req, timeout=5) as resp:
        return resp.status


# spec: wake-word-loop/slow-llm-turn-fires-the-deferred-ack-then-the-result
def test_slow_turn_fires_the_deferred_ack_at_the_grace_window_and_a_late_result_leaves_it_playing(
    monkeypatch, canned_set, tmp_path, caplog
):
    monkeypatch.delenv("RADIOBOX_ACK_GRACE_MS", raising=False)
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://127.0.0.1:9999")
    grace_ms = config.load_config().ack_grace_ms
    assert grace_ms == 1500, "RADIOBOX_ACK_GRACE_MS defaults to 1500 ms"
    cfg = build_cfg(
        tick_enabled=True,
        tick_volume_db=0.0,
        ack_grace_ms=grace_ms,
        warmup_enabled=False,
        a10_gate_nudge_enabled=False,
    )
    ack_wav, result_wav = canned_set["right_you_are"], canned_set["playing_radio_4"]
    tick_wav = canned_set["tick"]
    player = _Player([ack_wav])
    monkeypatch.setattr(audio_playback, "_play_wav_blocking", player)
    monkeypatch.setattr(audio_playback, "stop_result_playback", player.stop)
    caplog.set_level(logging.INFO, logger="radiobox.wakeword")
    base = _serve(cfg)

    # Speech end: the main-branch dispatch plays the tick and schedules the
    # deferred ack on cfg.ack_grace_ms. No result-bearing dispatch arrives.
    t_end = time.monotonic()
    listen, _, _ = _dispatch_main_branch(
        monkeypatch, cfg, tmp_path, spy_ack=False, turn_id="t-slow"
    )
    assert len(listen) == 1

    _wait_until(lambda: player.started(ack_wav), "the deferred ack to fire")
    assert player.started(tick_wav), "the tick played at speech end"
    assert player.at("start", tick_wav) < player.at("start", ack_wav)
    assert player.at("start", ack_wav) - t_end >= grace_ms / 1000.0, (
        "the ack fired before T_end + grace"
    )
    assert any(
        m.startswith("ack.fired_deferred") and "right_you_are.wav" in m
        for m in _messages(caplog, logging.INFO)
    ), caplog.text

    # The result arrives while the ack is still playing.
    assert _post_play_canned(base, "playing_radio_4") == 202

    player.release_ack.set()
    _wait_until(
        lambda: player.ended(ack_wav) or player.at("interrupted", ack_wav) is not None,
        "the ack to finish",
    )
    assert player.at("interrupted", ack_wav) is None, "the ack was stopped mid-play"
    assert player.ended(ack_wav), "the ack plays to completion"
    _wait_until(lambda: player.ended(result_wav), "the result WAV to play")
    assert player.kwargs[result_wav].get("track_result") is True
    assert player.at("start", result_wav) >= player.at("end", ack_wav), (
        "the result plays after the ack, not over it"
    )
    assert not player.kwargs[ack_wav].get("track_result"), (
        "the ack must not sit in the killable result slot"
    )
    assert not any("cancelled_by_result" in m for m in _messages(caplog, logging.INFO))


# ── tick on the main wake-capture branch ────────────────────────────────────

_MAIN_BRANCH = TurnAction(
    ActionKind.DISPATCH,
    wav_source=WavSource.PREROLL_PLUS_CAPTURE,
    play_tick=True,
    schedule_ack=True,
)


def _dispatch_main_branch(
    monkeypatch, cfg, tmp_path, *, spy_ack: bool = True, turn_id: str = "t-tick"
) -> tuple[list, list, bytes]:
    """Run the main-branch dispatch step; return (/listen POSTs, schedules, wav).

    With `spy_ack` the deferred-ack scheduler is replaced by a recorder;
    without it the real timer is armed."""
    wav = tmp_path / "capture.wav"
    wav.write_bytes(b"RIFF-captured-wav")
    cfg = cfg.__class__(**{**cfg.__dict__, "fixture_path": wav})
    posts: list = []
    schedules: list = []

    def fake_post(url, files=None, headers=None, timeout=None, **kwargs):
        posts.append((url, files))
        return _FakeResp()

    def record_schedule(grace_ms, turn_id=""):
        schedules.append((grace_ms, turn_id))

    monkeypatch.setattr(dispatch.requests, "post", fake_post)
    if spy_ack:
        monkeypatch.setattr(ack, "schedule_deferred_ack", record_schedule)
    dispatch._execute_dispatch(
        cfg,
        _MAIN_BRANCH,
        turn_id=turn_id,
        best_score=0.9,
        captured=[np.zeros(capture.FRAME_SAMPLES, dtype=np.int16)],
        wake_wav_source=dispatch.fixture_file_wav(cfg),
    )
    listen = [files for url, files in posts if url.endswith("/listen")]
    return listen, schedules, wav.read_bytes()


def _uploaded_wav(files) -> bytes:
    return next(part[1] for name, part in files if name == "file")


# spec: wake-word-loop/tick-can-be-disabled-by-configuration
def test_tick_disabled_by_configuration_skips_the_tick_but_still_schedules_the_ack(
    monkeypatch, canned_set, tmp_path
):
    monkeypatch.setenv("RADIOBOX_TICK_ENABLED", "false")
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://127.0.0.1:9999")
    loaded = config.load_config()
    assert loaded.tick_enabled is False
    cfg = build_cfg(tick_enabled=loaded.tick_enabled)
    cues: list = []
    real_play_cue = canned.play_cue

    def spy_play_cue(phrase_id, **kwargs):
        cues.append(phrase_id)
        return real_play_cue(phrase_id, **kwargs)

    played: list = []
    monkeypatch.setattr(canned, "play_cue", spy_play_cue)
    monkeypatch.setattr(
        audio_playback, "_play_wav_blocking", lambda path, **kw: played.append(path)
    )

    listen, schedules, _ = _dispatch_main_branch(monkeypatch, cfg, tmp_path)

    assert "tick" not in cues, "no tick is played"
    assert canned_set["tick"] not in played
    assert schedules == [(cfg.ack_grace_ms, "t-tick")], (
        "the deferred ack is still scheduled on the standard timer"
    )
    assert len(listen) == 1


# spec: wake-word-loop/tick-playback-failure-does-not-block-dispatch-or-ack-scheduling
def test_tick_playback_failure_warns_and_still_dispatches_and_schedules_the_ack(
    monkeypatch, canned_set, tmp_path, caplog
):
    cfg = build_cfg(tick_enabled=True)
    attempted = threading.Event()

    def broken_sink(path, **kwargs):
        attempted.set()
        raise OSError("ALSA: no such device /dev/snd")

    monkeypatch.setattr(audio_playback, "_play_wav_blocking", broken_sink)
    caplog.set_level(logging.WARNING, logger="radiobox.wakeword")

    listen, schedules, wav_bytes = _dispatch_main_branch(monkeypatch, cfg, tmp_path)

    assert attempted.wait(DEADLINE_S), "the tick was attempted"
    _wait_until(
        lambda: any(
            m.startswith("tick.playback_failed")
            for m in _messages(caplog, logging.WARNING)
        ),
        "the tick-playback WARN",
    )
    assert len(listen) == 1, "the captured WAV is still dispatched to /listen"
    assert _uploaded_wav(listen[0]) == wav_bytes
    assert schedules == [(cfg.ack_grace_ms, "t-tick")], (
        "the deferred ack is still scheduled on the standard timer"
    )


# ── fixture mode ────────────────────────────────────────────────────────────


class _WakeOnce:
    def __init__(self):
        self.frames = 0

    def predict(self, frame, **kwargs):
        self.frames += 1
        return {"hey_jarvis": 0.99 if self.frames == 1 else 0.0}

    def reset(self):
        pass


# spec: wake-word-loop/fixture-mode-does-not-require-a-mic-device
def test_fixture_mode_runs_the_wake_pipeline_and_dispatches_without_a_capture_device(
    monkeypatch,
):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    def no_device(*args, **kwargs):
        raise AssertionError("a capture device was opened in fixture mode")

    monkeypatch.setattr(capture, "alsa_frames", no_device)
    monkeypatch.setattr(sounddevice, "InputStream", no_device)
    monkeypatch.setattr(ack, "play_tick", lambda cfg_arg: None)
    monkeypatch.setattr(ack, "schedule_deferred_ack", lambda grace_ms, turn_id="": None)
    model = _WakeOnce()
    monkeypatch.setattr(detect_loop, "Model", lambda **kwargs: model)
    posts: list = []

    def fake_post(url, files=None, headers=None, timeout=None, **kwargs):
        posts.append((url, files))
        return _FakeResp()

    monkeypatch.setattr(dispatch.requests, "post", fake_post)
    cfg = build_cfg(
        input_mode="fixture",
        fixture_path=RADIO4_WAV,
        capture_device="hw:CARD=Absent,DEV=0",
        capture_ms=4000,
        vad_no_speech_ms=200,
    )

    detect_loop.run_loop(cfg)

    assert model.frames > 0, "the fixture frames ran through the wake model"
    listen = [files for url, files in posts if url.endswith("/listen")]
    assert len(listen) == 1
    assert _uploaded_wav(listen[0]) == RADIO4_WAV.read_bytes()


# ── committed canned phrase set ─────────────────────────────────────────────

_REQUIRED_IDS = (
    "right_you_are", "aye_alright", "will_do", "searching", "stopped", "paused",
    "resumed", "playing_radio_1", "playing_radio_2", "playing_radio_3",
    "playing_radio_4", "playing_radio_4_extra", "playing_radio_5_live",
    "playing_radio_5_live_sports_extra", "playing_radio_6_music",
    "playing_asian_network", "playing_1xtra",
)


def _bake_phrase_list(manifest: Path) -> list[str]:
    """Run bake-canned.sh's own phrase-listing step (the embedded Python that
    decides which manifest ids Piper renders) against `manifest`; return the
    ids it would bake. Podman and Piper are not involved."""
    bake = (REPO_ROOT / "scripts" / "bake-canned.sh").read_text()
    found = re.search(
        r'python3 - "\$MANIFEST" > "\$PHRASES_TSV" <<\'PY\'\n(.*?)\nPY\n', bake, re.S
    )
    assert found, "bake-canned.sh phrase-listing step not found"
    out = subprocess.run(
        [sys.executable, "-", str(manifest)],
        input=found.group(1),
        capture_output=True,
        text=True,
        check=True,
        timeout=60,
    )
    return [line.split("\t", 1)[0] for line in out.stdout.splitlines() if line]


# spec: wake-word-loop/initial-phrase-set-covers-acks-markers-playback-verbs-live-station-confirms-and-the-tick-cue
def test_initial_manifest_bakes_every_required_phrase_and_leaves_the_cues_untouched():
    manifest_path = CANNED_DIR / "manifest.toml"
    with open(manifest_path, "rb") as f:
        manifest = tomllib.load(f)
    baked = _bake_phrase_list(manifest_path)
    sections, by_id = canned._load_manifest_views(CANNED_DIR)

    for phrase_id in _REQUIRED_IDS:
        assert phrase_id in baked, f"the bake does not render {phrase_id}"
        assert by_id.get(phrase_id) == CANNED_DIR / f"{phrase_id}.wav", (
            f"no WAV for {phrase_id}"
        )
    assert {"boop", "tick"} <= set(manifest["cues"])
    assert not set(manifest["cues"]) & set(baked), "the bake renders a [cues] entry"
    assert {p.name for p in sections["cues"]} >= {"boop.wav", "tick.wav"}


# ── alsa mode: tick, deferred ack and /listen dispatch at speech end ────────


class _ListeningStartResp(_FakeResp):
    def raise_for_status(self):
        pass


class _AmplitudeVad:
    """Fake Silero VAD for the REAL `vad_endpointed_capture`: a chunk is
    speech (0.99) when its peak is loud, silence (0.0) otherwise. Judging the
    audio, not the call count, keeps it correct however many chunks the
    preroll priming or the boundary probe feed it first."""

    def process_array(self, chunk):
        return 0.99 if float(np.abs(chunk).max()) > 0.01 else 0.0

    def reset(self):
        pass


# spec: wake-word-loop/tick-plays-on-speech-end-and-deferred-ack-is-scheduled-alsa-mode
def test_alsa_speech_end_plays_tick_without_blocking_schedules_a_random_ack_and_dispatches_in_parallel(
    monkeypatch, tmp_path
):
    """The real wake turn in alsa mode: the VAD endpoints the utterance with
    speech_seen=true, then the tick plays on the canned-ack sink without
    holding the /listen dispatch, and one of the three acks is picked
    uniformly and fires no earlier than T_end + RADIOBOX_ACK_GRACE_MS."""
    ack_ids = ("aye_alright", "right_you_are", "will_do")
    paths = {}
    for phrase_id in ack_ids + ("tick",):
        path = tmp_path / f"{phrase_id}.wav"
        path.write_bytes(b"RIFF" + b"\x00" * 40)
        paths[phrase_id] = path
    monkeypatch.setattr(canned, "_CANNED_BY_ID", dict(paths))
    monkeypatch.setattr(canned, "_ACK_PATHS", [paths[i] for i in ack_ids])
    tick_wav = paths["tick"]

    # The tick blocks on the sink until released, so "dispatch does not
    # wait for the tick" is observable.
    release_tick = threading.Event()
    tick_finished = threading.Event()
    played: list[tuple[Path, float]] = []

    def sink(path, **kwargs):
        path = Path(path)
        played.append((path, time.monotonic()))
        if path == tick_wav:
            try:
                assert release_tick.wait(DEADLINE_S), "tick never released"
            finally:
                tick_finished.set()

    monkeypatch.setattr(audio_playback, "_play_wav_blocking", sink)

    # Uniform random pick: record the population random.choice is offered.
    choices: list[list[Path]] = []

    def recording_choice(population):
        choices.append(list(population))
        return population[2]

    monkeypatch.setattr(canned.random, "choice", recording_choice)

    posts: list = []

    def fake_post(url, files=None, headers=None, timeout=None, **kwargs):
        posts.append((url, files, tick_finished.is_set()))
        return _ListeningStartResp()

    monkeypatch.setattr(dispatch.requests, "post", fake_post)

    # Observe (not replace) the VAD endpointing: its facts and the moment
    # it reports speech-end are T_end.
    real_capture = vad_capture.vad_endpointed_capture
    endpoint: dict = {}

    def endpointing_spy(*args, **kwargs):
        result = real_capture(*args, **kwargs)
        endpoint["t_end"] = time.monotonic()
        endpoint["result"] = result
        return result

    monkeypatch.setattr(vad_capture, "vad_endpointed_capture", endpointing_spy)

    cfg = build_cfg(
        input_mode="alsa",
        tick_enabled=True,
        tick_volume_db=0.0,
        ack_grace_ms=300,
        warmup_enabled=False,
        a10_gate_nudge_enabled=False,
    )
    # Wake phrase in the preroll (quiet, so the boundary probe sees no
    # speech and the normal min-speech gate applies), then S = 1600 ms of
    # command, then silence past the VAD tail.
    frame_ns = capture.FRAME_SAMPLES * 1_000_000_000 // capture.SAMPLE_RATE
    wake_detect_ns = time.monotonic_ns()
    preroll = vad_capture.PrerollBuffer(cfg.preroll_ms)
    preroll_frames = [np.full(capture.FRAME_SAMPLES, v, dtype=np.int16) for v in (3, 4, 5)]
    for i, frame in enumerate(preroll_frames):
        preroll.append(frame, wake_detect_ns - (len(preroll_frames) - i) * frame_ns)
    speech = [np.full(capture.FRAME_SAMPLES, 4000, dtype=np.int16) for _ in range(20)]
    silence = [np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(40)]
    supplied = speech + silence

    wake_turn.handle_wake_turn(
        cfg,
        iter(supplied),
        _AmplitudeVad(),
        boundary_probe_vad=_AmplitudeVad(),
        preroll=preroll,
        capture_frames=len(supplied),
        best_score=0.9,
        wake_detect_ns=wake_detect_ns,
        clip_spool=None,
    )
    assert not tick_finished.is_set(), "the wake turn waited for the tick"

    # The VAD reported speech-end (speech_seen=true, no bail) at the tail,
    # before the hard cap.
    captured, speech_seen, speech_ms, no_speech_bailed, _ = endpoint["result"]
    assert speech_seen is True and no_speech_bailed is False
    assert speech_ms >= cfg.vad_onset_min_speech_ms
    assert len(speech) < len(captured) < len(supplied), "capture did not endpoint on the VAD tail"
    t_end = endpoint["t_end"]

    # The tick is on the canned-ack sink and still playing, yet the WAV
    # reaches /listen.
    _wait_until(lambda: any(p == tick_wav for p, _ in played), "the tick to start")
    _wait_until(
        lambda: any(url.endswith("/listen") for url, _, _ in posts), "the /listen POST"
    )
    listen = [(files, tick_done) for url, files, tick_done in posts if url.endswith("/listen")]
    assert len(listen) == 1
    files, tick_done = listen[0]
    assert tick_done is False, "dispatch waited for the tick to finish"
    assert _uploaded_wav(files) == dispatch.encode_wav(np.concatenate(preroll_frames + captured))
    release_tick.set()

    # The deferred ack fires at T_end + grace, picked uniformly from the three.
    will_do = paths["will_do"]
    _wait_until(lambda: any(p == will_do for p, _ in played), "the deferred ack")
    assert choices and sorted(choices[0]) == sorted(paths[i] for i in ack_ids)
    fired_at = next(t for p, t in played if p == will_do)
    assert fired_at - t_end >= cfg.ack_grace_ms / 1000.0, "ack fired before T_end + grace"
    acks_played = [p for p, _ in played if p in {paths[i] for i in ack_ids}]
    assert acks_played == [will_do], "exactly one ack is played for the turn"
