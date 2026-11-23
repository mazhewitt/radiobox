"""speaker-zones: the wake earcon and the timer chime stay in the kitchen.

With the active content zone on the living room, voice feedback must still
play on the `kitchen` sink. Under PipeWire that is two halves: the producer
tags its pw-play stream `media.role=Notification` without naming any sink of
its own, and the WirePlumber node rule shipped with the engine pins every
Notification stream to `kitchen`. These tests drive both producers (which
never consult the zone) and check the rule text. The third half, that a
switch to the living_room zone leaves Notification streams where they are,
is in resolver/tests/unit/speakerZonesVoiceFeedbackStaysKitchen.test.ts.
"""
from __future__ import annotations

import re
import threading
import time
from pathlib import Path
from unittest import mock

import pytest

import audio_playback
import canned
import chime
import chime_control

REPO_ROOT = Path(__file__).resolve().parents[2]
RULES = REPO_ROOT / "pipewire/config/wireplumber/wireplumber.conf.d/10-radiobox.conf"


def _notification_pin_target() -> str | None:
    conf = "\n".join(line.split("#", 1)[0] for line in RULES.read_text().splitlines())
    node_rules = conf[conf.index("node.rules"):]
    rule = re.search(
        r'matches\s*=\s*\[\s*\{\s*media\.role\s*=\s*"Notification"\s*\}\s*\]\s*'
        r'actions\s*=\s*\{\s*update-props\s*=\s*\{\s*target\.node\s*=\s*"([^"]+)"',
        node_rules,
    )
    return rule.group(1) if rule else None


def _assert_kitchen_pinned_stream(argv: list[str]) -> None:
    assert argv[0] == "pw-play"
    assert "--media-role=Notification" in argv
    # No sink of its own: routing is left to the WirePlumber pin.
    assert not any(a.startswith(("--target", "-a", "--device")) for a in argv)
    assert _notification_pin_target() == "kitchen"


@pytest.fixture
def pipewire_mode(monkeypatch):
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)


# spec: speaker-zones/chime-and-earcon-stay-local-regardless-of-zone
def test_wake_earcon_plays_as_kitchen_pinned_notification_stream(
    pipewire_mode, tmp_path, monkeypatch
):
    earcon = tmp_path / "tick.wav"
    earcon.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(canned, "_CANNED_BY_ID", {"tick": earcon})
    played = threading.Event()
    calls: list[list[str]] = []

    def fake_run(argv, **_kwargs):
        calls.append(list(argv))
        played.set()
        return mock.Mock(returncode=0)

    with mock.patch.object(audio_playback.subprocess, "run", side_effect=fake_run):
        assert canned.play_cue("tick", thread_name="radiobox-tick") is True
        deadline = time.monotonic() + 10
        while not played.is_set() and time.monotonic() < deadline:
            played.wait(0.05)

    assert calls, "the earcon never reached the player"
    argv = calls[0]
    _assert_kitchen_pinned_stream(argv)
    assert argv[-1] == str(earcon)


# spec: speaker-zones/chime-and-earcon-stay-local-regardless-of-zone
def test_timer_chime_plays_as_kitchen_pinned_notification_stream(
    pipewire_mode, tmp_path, monkeypatch
):
    d = tmp_path / "chimes"
    d.mkdir()
    (d / "timer-fire.wav").write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(chime, "CHIME_DIR", d)
    monkeypatch.setattr(chime, "CHIME_AUTO_SILENCE_S", 60)
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = 0
    fake_proc.wait.return_value = 0
    fake_proc.returncode = 0
    with mock.patch.object(audio_playback.subprocess, "Popen", return_value=fake_proc) as popen:
        result = chime_control.play_chime_blocking("timer-fire.wav")

    assert result["completed"] is True
    _assert_kitchen_pinned_stream(popen.call_args.args[0])
