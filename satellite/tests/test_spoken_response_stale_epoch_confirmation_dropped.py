"""spoken-response: a stale-epoch canned confirmation is dropped instead of
overlapping the superseding turn's response on the speaker."""
from __future__ import annotations

import logging
import threading
import time

import pytest
import requests

import audio_playback
import canned
import http_server
from tests.conftest import build_cfg

_PORT = 18151


@pytest.fixture
def canned_ids(tmp_path, monkeypatch):
    canned_dir = tmp_path / "canned"
    canned_dir.mkdir()
    turn1 = canned_dir / "playing_radio_4.wav"
    turn1.write_bytes(b"RIFF" + b"\x00" * 40)
    turn2 = canned_dir / "stopped.wav"
    turn2.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(
        canned, "_CANNED_BY_ID", {"playing_radio_4": turn1, "stopped": turn2}
    )
    return {"turn1": turn1, "turn2": turn2}


def _wait_for_server(port: int, deadline_s: float = 10.0) -> None:
    deadline = time.monotonic() + deadline_s
    while time.monotonic() < deadline:
        try:
            requests.get(f"http://127.0.0.1:{port}/health", timeout=0.5)
            return
        except requests.RequestException:
            time.sleep(0.02)
    raise AssertionError("health server never came up")


def _poll(predicate, deadline_s: float = 5.0) -> bool:
    deadline = time.monotonic() + deadline_s
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.01)
    return predicate()


# spec: spoken-response/stale-epoch-confirmation-is-dropped-instead-of-overlapping
def test_stale_turn1_confirmation_dropped_only_turn2_reaches_speaker(
    canned_ids, monkeypatch, caplog
):
    played: list = []
    lock = threading.Lock()

    def fake_play(path, **kwargs):
        with lock:
            played.append(path)

    monkeypatch.setattr(audio_playback, "_play_wav_blocking", fake_play)
    threading.Thread(
        target=http_server.run_health_server,
        args=(build_cfg(),),
        kwargs={"port": _PORT},
        daemon=True,
    ).start()
    _wait_for_server(_PORT)

    # Turn 1 minted epoch E1; the user re-asked, minting turn 2 (E2 > E1),
    # so the satellite's active epoch is already E2.
    e1, e2 = 1, 2
    audio_playback.set_active_epoch(e2)

    # Turn 2's response arrives and plays.
    turn2 = requests.post(
        f"http://127.0.0.1:{_PORT}/play-canned/stopped?epoch={e2}", timeout=2
    )
    assert turn2.json() == {"id": "stopped", "dispatched": True}
    assert _poll(lambda: len(played) == 1)

    # Turn 1's slow resolve finally completes, stamped with E1.
    caplog.set_level(logging.WARNING, logger="radiobox.wakeword")
    turn1 = requests.post(
        f"http://127.0.0.1:{_PORT}/play-canned/playing_radio_4?epoch={e1}",
        timeout=2,
    )
    body = turn1.json()
    assert body["dispatched"] is False
    assert body["dropped"] == "stale_epoch"

    # Only turn 2's response ever reaches the speaker (bounded settle wait
    # for any stray playback thread).
    assert not _poll(lambda: len(played) > 1, deadline_s=0.5)
    assert played == [canned_ids["turn2"]]

    # The dropped-stale-response diagnostic names both epochs.
    drops = [
        r.getMessage()
        for r in caplog.records
        if "dropped stale epoch" in r.getMessage()
    ]
    assert drops == [
        f"play_canned dropped stale epoch: request={e1} active={e2} id=playing_radio_4"
    ]
