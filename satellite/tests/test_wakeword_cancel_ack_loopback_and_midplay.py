"""`POST /cancel-ack`: loopback-only binding, and no interruption of an ack
that is already playing.

The mid-playback test drives the real deferred-ack timer and the real
`_play_wav_blocking` → `_run_playback_command` path; only the player argv is
swapped for a real child process that plays until the test releases it, so a
kill of the playing ack would be visible as a dead child with no completion
marker.
"""
from __future__ import annotations

import os
import socket
import socketserver
import sys
import threading
import time

import pytest
import requests

import ack
import audio_playback
import canned
import http_server
from tests.conftest import build_cfg


def _wait_until(predicate, timeout=5.0, interval=0.02):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(interval)
    return predicate()


def _start_server(port):
    t = threading.Thread(
        target=http_server.run_health_server,
        args=(build_cfg(),),
        kwargs={"port": port},
        daemon=True,
    )
    t.start()

    def _up():
        try:
            return requests.post(
                f"http://127.0.0.1:{port}/cancel-ack", timeout=1
            ).status_code == 202
        except requests.ConnectionError:
            return False

    assert _wait_until(_up), "server never came up"
    return t


def _non_loopback_ipv4():
    """This host's LAN-facing IPv4 address (no packet is sent)."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("192.0.2.1", 9))
        addr = s.getsockname()[0]
    except OSError:
        addr = None
    finally:
        s.close()
    if addr and not addr.startswith("127."):
        return addr
    return None


def _pid_alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


# spec: wake-word-loop/cancel-ack-endpoint-is-loopback-only
def test_cancel_ack_endpoint_refuses_non_loopback_connections(monkeypatch):
    bound = []
    real_activate = socketserver.TCPServer.server_activate

    def spy_activate(self):
        bound.append(self.server_address)
        real_activate(self)

    monkeypatch.setattr(socketserver.TCPServer, "server_activate", spy_activate)
    port = 18291
    _start_server(port)

    assert (("127.0.0.1", port)) in bound, f"server bound to {bound}"

    lan_ip = _non_loopback_ipv4()
    if lan_ip is None:
        pytest.skip("host has no non-loopback IPv4 address to attack from")
    # A LAN peer reaches the box on its LAN address: the connection must be
    # refused outright, not answered.
    with pytest.raises(requests.ConnectionError):
        requests.post(f"http://{lan_ip}:{port}/cancel-ack", timeout=2)
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.settimeout(2)
        with pytest.raises(ConnectionRefusedError):
            s.connect((lan_ip, port))


_PLAYER = r"""
import os, sys, time
pid_file, release_file, done_file = sys.argv[1:4]
open(pid_file, "w").write(str(os.getpid()))
deadline = time.monotonic() + 30
while not os.path.exists(release_file) and time.monotonic() < deadline:
    time.sleep(0.01)
open(done_file, "w").write("played")
"""


# spec: wake-word-loop/cancel-ack-while-ack-is-mid-playback-does-not-interrupt
def test_cancel_ack_mid_playback_leaves_the_playing_ack_running_to_completion(
    monkeypatch, tmp_path
):
    port = 18292
    _start_server(port)

    fake_ack = tmp_path / "ack.wav"
    fake_ack.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(canned, "_ACK_PATHS", [fake_ack])

    pid_file = tmp_path / "player.pid"
    release_file = tmp_path / "release"
    done_file = tmp_path / "done"
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.setattr(
        audio_playback,
        "_pwplay_command",
        lambda path, volume=None: [
            sys.executable, "-c", _PLAYER,
            str(pid_file), str(release_file), str(done_file),
        ],
    )

    ack.schedule_deferred_ack(20, turn_id="turn-midplay-real")
    # The deferred ack has fired and its player process is running.
    assert _wait_until(
        lambda: pid_file.exists() and pid_file.read_text().strip() != ""
    ), "ack player never started"
    pid = int(pid_file.read_text())
    with ack._pending_ack_lock:
        assert ack._pending_ack_fire_ts is not None, "precondition: ack fired"

    resp = requests.post(f"http://127.0.0.1:{port}/cancel-ack", timeout=2)
    assert resp.status_code == 202

    # The cancel has been fully handled (timer slot cleared) yet the playing
    # ack is untouched.
    with ack._pending_ack_lock:
        assert ack._pending_ack_timer is None
    assert _pid_alive(pid), "cancel-ack killed the playing ack"
    assert not done_file.exists()

    # Let the ack finish: it plays to completion, not cut short.
    release_file.write_text("go")
    assert _wait_until(done_file.exists), "ack never played to completion"
    assert done_file.read_text() == "played"
    fired = ack.take_ack_fired("turn-midplay-real")
    assert fired is not None and fired.wait(timeout=5), "ack playback never ended"
