"""Run from repo root: python3 -m unittest deploy._lib.tests.test_librespot_driftwatch

librespot-drift-auto-recovery: coverage for the host-side drift watcher.

Behavioural: the matcher (`librespot-driftwatch.sh --check`, journal lines with
epoch-second first fields on stdin) must

- FIRE on the 2026-07-11 Loki capture of the wedged reconnect loop
  (re-`Authenticated` every ~6s co-occurring with dealer channel-closed),
- NOT fire on the healthy fresh-session/track-load portion of the same
  incident,
- FIRE on a stranded session — `Connection to server closed` with no
  reconnect before the threshold (signature C).

On signature C and the tick stream
----------------------------------
A stranded librespot emits **nothing at all** while it is off the Connect
session, so a pure `journalctl -f` matcher can never see it: there is no line
to trigger on. The production stream therefore interleaves a periodic
`<epoch> DRIFTWATCH_TICK` line, which gives the matcher a clock. Fixtures
carry synthesised tick lines at the production cadence (the ticker did not
exist when the journal captures were taken), so the stranded case is testable
offline.

The deleted `sparse-reconnects.log` fixture
-------------------------------------------
That fixture held three `Connection to server closed` events — 2026-07-09
15:57:00Z, 2026-07-10 05:09:00Z and 2026-07-11 01:06:00Z — each followed by a
re-auth ~0.8 s later, and a test pinned the matcher to stay silent on it. It
was hand-authored, not captured: it logs the close at `WARN` where librespot
emits `ERROR`, and it rounds every timestamp to :00.

Production Loki for those same three closes (real times 15:57:10Z, 05:09:34Z
and 01:06:10Z) puts the next re-auth at **+62 min, +5.4 h and +8.9 h** — no
0.8 s recovery on any of them. Across 2026-07-02..07-31, 34 of 34 closes went
over 120 s without a reconnect (median ~1.8 h, worst 2.8 days), and the
shortest gap of any kind was 190 s. The fixture encoded the inverse of the
real behaviour, and the driftwatch header comment repeated the same claim —
which is why signature C was never written.

Replaced by `stranded-session.log` (the real 2026-07-09 capture) and
`prompt-reconnect.log`, which is openly SYNTHETIC: no fast recovery exists in
production to capture, so the near side of the threshold is guarded by
construction rather than observation. Every fixture in this directory now
carries a provenance header stating which lines are real and which are
synthesised.

Structural: the script/unit/env plumbing exists, is gated on
librespot_enabled like the other librespot trigger units, and a change to the
script restarts the long-running watcher.
"""

from __future__ import annotations

import subprocess
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

DRIFTWATCH_SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-driftwatch.sh"
)
DRIFTWATCH_SERVICE = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-librespot-driftwatch.service.j2"
)
QUADLET_TASKS = REPO_ROOT / "deploy/ansible/roles/quadlet_install/tasks/main.yml"
ENV_RENDERING_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
FIXTURES = REPO_ROOT / "deploy/_lib/tests/fixtures/librespot"

# The tuned production defaults (also asserted present in the env template).
CHECK_ENV = {
    "DRIFTWATCH_REAUTH_THRESHOLD": "3",
    "DRIFTWATCH_WINDOW_SECS": "90",
    # Signature C. 300s sits far above the fastest recovery ever observed in
    # 30 days of production Loki (190s) while keeping the outage window short
    # enough that a stranded receiver is almost never reached by a user turn.
    "DRIFTWATCH_STRANDED_SECS": "300",
}


def run_check(fixture: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        ["bash", str(DRIFTWATCH_SCRIPT), "--check"],
        stdin=fixture.open("rb"),
        capture_output=True,
        text=True,
        env={"PATH": "/usr/bin:/bin", **CHECK_ENV},
        timeout=30,
    )


class DriftwatchMatcherTests(unittest.TestCase):
    def test_fires_on_the_2026_07_11_reconnect_loop_capture(self):
        result = run_check(FIXTURES / "drift-reconnect-loop.log")
        self.assertEqual(
            result.returncode,
            0,
            f"matcher must fire on the wedged reconnect loop; "
            f"stdout={result.stdout!r} stderr={result.stderr!r}",
        )
        self.assertIn("drift signature", result.stdout)

    def test_does_not_fire_on_healthy_track_load(self):
        result = run_check(FIXTURES / "healthy-track-load.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire on a healthy fresh session; "
            f"stdout={result.stdout!r}",
        )

    def test_does_not_fire_at_the_reauth_threshold_minus_one(self):
        # Wedge portion truncated to two in-window re-auths (the third is cut):
        # below N=3, even with dealer noise present.
        result = run_check(FIXTURES / "two-reauths-below-threshold.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire below the re-auth threshold; "
            f"stdout={result.stdout!r}",
        )

    def test_does_not_fire_without_dealer_channel_closed(self):
        # Same re-auth cadence but every dealer channel-closed line removed
        # (clean reconnects, e.g. a flaky AP): both halves of the signature
        # are required.
        result = run_check(FIXTURES / "reauth-loop-no-dealer.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire without the dealer channel-closed half; "
            f"stdout={result.stdout!r}",
        )

    def test_fires_on_a_stranded_session(self):
        # Signature C, from the real 2026-07-09 Loki capture: the session
        # closes at 15:57:10 UTC and librespot then emits NOTHING — it does not
        # reconnect, and `Radiobox` silently leaves the Connect device list.
        # Production stranding ran 62 minutes here; the fixture carries the
        # tick stream up to the 300s threshold, where the matcher must fire.
        # This is the dominant presentation (34/34 closes over 30 days) and the
        # one that produced "The kitchen speaker isn't online for Spotify."
        result = run_check(FIXTURES / "stranded-session.log")
        self.assertEqual(
            result.returncode,
            0,
            f"matcher must fire on a session stranded past the threshold; "
            f"stdout={result.stdout!r} stderr={result.stderr!r}",
        )
        self.assertIn("drift signature", result.stdout)

    def test_does_not_fire_when_the_session_reconnects_before_the_threshold(self):
        # The case the deleted sparse-reconnects fixture *claimed* to cover.
        # Openly synthetic — production has no recovery faster than 190s to
        # capture — and placed at +290s so it brackets the 300s threshold
        # against stranded-session.log rather than sitting far from it.
        # Restarting here would interrupt a receiver that healed itself.
        result = run_check(FIXTURES / "prompt-reconnect.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire when the session recovers in time; "
            f"stdout={result.stdout!r}",
        )

    def test_does_not_fire_on_a_forward_clock_step(self):
        # Both clocks are CLOCK_REALTIME and the unit is not ordered after
        # time-sync.target, so an NTP step between a close and the next tick
        # presents as an implausibly old close. Verified load-bearing: with the
        # upper bound removed from the tick arm, this fixture fires.
        result = run_check(FIXTURES / "clock-step.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"a forward clock step must not fire; stdout={result.stdout!r}",
        )

    def test_does_not_fire_on_a_prefixless_continuation_line(self):
        # journalctl -o short-unix prefixes only the first line of a multi-line
        # MESSAGE, so a continuation mentioning the close phrase has no epoch;
        # int($1) reads 0. Verified load-bearing: with the numeric-field guard
        # removed, this fixture fires on a receiver that never closed.
        result = run_check(FIXTURES / "prefixless-continuation.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"an unprefixed journal line must not fire; stdout={result.stdout!r}",
        )

    def test_does_not_fire_on_ticks_without_a_session_close(self):
        # The tick stream runs forever; on its own it must never fire. Guards
        # against signature C degenerating into a periodic restart.
        result = run_check(FIXTURES / "healthy-idle-with-ticks.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"ticks alone must never fire; stdout={result.stdout!r}",
        )

    def test_fires_on_the_2026_07_28_key_starvation_capture(self):
        # Second field presentation of the same wedge (captured live on the Pi
        # 2026-07-28): the session drops mid-load ("Spirc shut down
        # unexpectedly" / "Broken pipe") and the audio-key request issued on the
        # dead channel times out, so the track decodes to nothing
        # ("end of stream") and playback is silently broken. Only ONE re-auth
        # per play attempt, so the re-auth-loop half of the signature never
        # reaches its threshold and the watcher stayed silent through two
        # failed user turns.
        result = run_check(FIXTURES / "drift-key-starvation.log")
        self.assertEqual(
            result.returncode,
            0,
            f"matcher must fire on the key-starvation wedge; "
            f"stdout={result.stdout!r} stderr={result.stderr!r}",
        )
        self.assertIn("drift signature", result.stdout)

    def test_does_not_fire_on_an_unplayable_track_skip(self):
        # A single track that cannot be loaded (region lock, bad master) also
        # ends in "end of stream" + "Skipping to next track", but WITHOUT a
        # session drop or a key timeout — the receiver is healthy and moves on
        # to the next track. Restarting here would interrupt working playback.
        result = run_check(FIXTURES / "unavailable-track-skip.log")
        self.assertNotEqual(
            result.returncode,
            0,
            f"matcher must NOT fire on a lone unplayable track; "
            f"stdout={result.stdout!r}",
        )


class DriftwatchStructureTests(unittest.TestCase):
    def test_artifacts_exist(self):
        for p in (DRIFTWATCH_SCRIPT, DRIFTWATCH_SERVICE):
            self.assertTrue(p.exists(), f"missing driftwatch artifact: {p}")

    def test_script_restarts_with_cooldown_guard(self):
        script = DRIFTWATCH_SCRIPT.read_text()
        self.assertIn("systemctl restart radiobox-librespot.service", script)
        self.assertIn("DRIFTWATCH_COOLDOWN_SECS", script)
        # Restart-only: never touches credentials (that is reclaim's job).
        for forbidden in ("credentials.json", "librespot-kitchen-credentials"):
            self.assertNotIn(forbidden, script)

    def test_unit_is_installed_and_gated_on_librespot_enabled(self):
        tasks = QUADLET_TASKS.read_text()
        for marker in (
            "Install librespot driftwatch service",
            "Enable + start librespot driftwatch service",
            "Stop + disable librespot driftwatch service when disabled",
            "Remove librespot driftwatch unit when disabled",
        ):
            self.assertIn(marker, tasks, f"missing quadlet task: {marker!r}")
        self.assertIn("/etc/systemd/system/radiobox-librespot-driftwatch.service", tasks)

    def test_env_rendering_installs_script_and_env_file(self):
        tasks = ENV_RENDERING_TASKS.read_text()
        self.assertIn("install librespot driftwatch script", tasks)
        self.assertIn("render librespot driftwatch env", tasks)

    def test_script_feeds_a_tick_stream_into_the_matcher(self):
        # Without an external clock the matcher cannot see a stranded session:
        # librespot emits nothing at all while off the Connect session.
        script = DRIFTWATCH_SCRIPT.read_text()
        self.assertIn("DRIFTWATCH_TICK", script)
        self.assertIn("DRIFTWATCH_STRANDED_SECS", script)
        self.assertIn("DRIFTWATCH_TICK_SECS", script)

    def test_script_exits_when_its_input_stream_dies(self):
        # A `journalctl -f` that dies used to leave the unit "active (running)"
        # forever with nothing watching. Exit non-zero so Restart=on-failure
        # brings it back.
        #
        # NOTE: this is a source-text assertion, not a behavioural one, and it
        # only covers the journalctl half. If the *matcher* dies while the
        # journal is idle, bash still waits on the whole pipeline and the
        # script hangs rather than exiting — see the deferred critic finding
        # recorded in .scratch/librespot-connect-session-drift.
        script = DRIFTWATCH_SCRIPT.read_text()
        self.assertIn("input stream ended", script)

    def test_replays_enough_history_to_see_a_stranding_already_in_progress(self):
        # `-n 0` was wrong: `closed` starts unset and a stranded librespot
        # emits nothing, so a watcher restarted mid-stranding could not fire
        # until the next close — median 1.8h, worst 2.8 days. Every deploy now
        # restarts this unit, and the Pi was in exactly that state when the fix
        # was deployed on 2026-07-31.
        script = DRIFTWATCH_SCRIPT.read_text()
        self.assertNotIn("-f -n 0", script)
        self.assertIn("--since", script)

    def test_driftwatch_script_change_restarts_the_long_running_watcher(self):
        # The watcher holds its matcher in memory for the life of the process,
        # so a deploy that rewrites the script WITHOUT restarting the unit
        # leaves the old code running. That is exactly how signature B (shipped
        # 2026-07-28) was still not live on 2026-07-31: the unit had been up
        # since 07-27 with the pre-B awk, and the Pi kept failing plays.
        tasks = ENV_RENDERING_TASKS.read_text()
        handlers = (
            REPO_ROOT / "deploy/ansible/roles/env_rendering/handlers/main.yml"
        ).read_text()
        self.assertIn("restart driftwatch", handlers)
        # Both the script and its env file must notify.
        script_task = tasks.split("install librespot driftwatch script", 1)[1]
        script_task = script_task.split("- name:", 1)[0]
        self.assertIn("notify: restart driftwatch", script_task)
        env_task = tasks.split("render librespot driftwatch env", 1)[1]
        env_task = env_task.split("- name:", 1)[0]
        self.assertIn("notify: restart driftwatch", env_task)


if __name__ == "__main__":
    unittest.main()
