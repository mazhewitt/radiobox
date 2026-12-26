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

import os
import re
import shutil
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

# The systemd-unit parsing helpers live with the gluetun restart-storm test,
# which exists for the same class of bug (a restart policy that reads as a
# guard but can never fire). Shared deliberately: `parse_sections` keeps
# [Unit] and [Service] apart, and that separation is load-bearing here too.
from deploy._lib.tests.test_gluetun_restart_backoff import (
    directive,
    parse_sections,
    to_seconds,
)


REPO_ROOT = Path(__file__).resolve().parents[3]

DRIFTWATCH_SCRIPT = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/files/radiobox-librespot-driftwatch.sh"
)
DRIFTWATCH_SERVICE = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-librespot-driftwatch.service.j2"
)
DRIFTWATCH_ENV = (
    REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/driftwatch.env.j2"
)
QUADLET_TASKS = REPO_ROOT / "deploy/ansible/roles/quadlet_install/tasks/main.yml"
ENV_RENDERING_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
VERIFICATION_TASKS = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
FIXTURES = REPO_ROOT / "deploy/_lib/tests/fixtures/librespot"


def env_default(name: str) -> int:
    """The Jinja `default(...)` for a driftwatch env knob, e.g. the tick cadence.

    Read from the env template rather than hardcoded so the unit's WatchdogSec
    can be checked against the cadence it actually has to keep up with.
    """
    match = re.search(
        rf"^{name}=\{{\{{.*?default\((\d+)\).*?\}}\}}\s*$",
        DRIFTWATCH_ENV.read_text(),
        re.M,
    )
    if not match:
        raise AssertionError(f"no default found for {name} in {DRIFTWATCH_ENV}")
    return int(match.group(1))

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

    # spec: spotify-connect-drift-recovery/healthy-playback-does-not-trigger-a-restart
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

    # spec: spotify-connect-drift-recovery/a-session-that-recovers-on-its-own-is-left-alone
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

    # spec: spotify-connect-drift-recovery/healthy-playback-does-not-trigger-a-restart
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


KEY_REFUSED = (
    "[t WARN  librespot_playback::player] Unable to load key, continuing "
    "without decryption: Service unavailable { audio key error }"
)
TRACK_LOADED = "[t INFO  librespot_playback::player] <A Song> (1000 ms) loaded"


def refusals(stream: str | Path) -> list[int]:
    """Epochs at which the matcher reports Spotify refusing audio keys."""
    text = stream.read_text() if isinstance(stream, Path) else stream
    result = subprocess.run(
        ["bash", str(DRIFTWATCH_SCRIPT), "--check-refusals"],
        input=text,
        capture_output=True,
        text=True,
        env={"PATH": "/usr/bin:/bin", **CHECK_ENV},
        timeout=30,
    )
    if result.returncode not in (0, 1) or result.stderr:
        raise AssertionError(f"--check-refusals failed: {result}")
    epochs = [int(line) for line in result.stdout.split()]
    if bool(epochs) != (result.returncode == 0):
        raise AssertionError(f"exit code disagrees with output: {result}")
    return epochs


def journal(*events: tuple[int, str]) -> str:
    return "".join(f"{1798111000 + at}.000000 {line}\n" for at, line in events)


class DriftwatchKeyRefusalMatcherTests(unittest.TestCase):
    """Spotify refusing audio keys on a healthy session (2026-12-24 outage).

    Every track is skipped in silence. A restart did not cure it, so this must
    be reported separately from the drift signatures, which restart librespot.
    """

    # spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/every-track-is-refused
    def test_reports_the_2026_12_24_outage_once_at_the_third_refused_track(self):
        self.assertEqual(refusals(FIXTURES / "keys-refused.log"), [1798111551])

    def test_the_outage_is_not_a_drift_signature(self):
        self.assertEqual(run_check(FIXTURES / "keys-refused.log").returncode, 1)

    # spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/one-track-is-refused-among-tracks-that-load
    def test_one_refused_track_among_tracks_that_load_is_not_reported(self):
        self.assertEqual(refusals(FIXTURES / "one-key-refused-while-playing.log"), [])

    def test_an_unplayable_track_is_not_a_refusal(self):
        self.assertEqual(refusals(FIXTURES / "unavailable-track-skip.log"), [])

    def test_a_loaded_track_resets_the_count(self):
        stream = journal(
            (0, KEY_REFUSED), (10, KEY_REFUSED), (20, TRACK_LOADED),
            (30, KEY_REFUSED), (40, KEY_REFUSED),
        )
        self.assertEqual(refusals(stream), [])

    def test_refusals_far_apart_are_not_an_outage(self):
        stream = journal((0, KEY_REFUSED), (600, KEY_REFUSED), (1200, KEY_REFUSED))
        self.assertEqual(refusals(stream), [])

    def test_reports_again_after_a_track_has_loaded(self):
        stream = journal(
            *[(at, KEY_REFUSED) for at in (0, 10, 20, 30)],
            (40, TRACK_LOADED),
            *[(at, KEY_REFUSED) for at in (50, 60, 70, 80)],
        )
        self.assertEqual(refusals(stream), [1798111020, 1798111070])

    # spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/a-long-outage
    def test_a_long_outage_is_reported_every_ten_minutes(self):
        # On 2026-12-24 refusals ran 12:25-12:53 without a pause; somebody
        # asking for music at 12:50 had not heard the 12:25 announcement.
        stream = journal(*[(at, KEY_REFUSED) for at in range(0, 1500, 20)])
        self.assertEqual(
            refusals(stream), [1798111040, 1798111640, 1798112240]
        )

    def test_reports_again_when_playback_is_retried_after_a_pause(self):
        # Same outage, but somebody asked again ten minutes later: they need
        # telling too, or they get the silence this exists to explain.
        stream = journal(
            *[(at, KEY_REFUSED) for at in (0, 10, 20, 30)],
            *[(at, KEY_REFUSED) for at in (630, 640, 650, 660)],
        )
        self.assertEqual(refusals(stream), [1798111020, 1798111650])


def _write_exec(path: Path, body: str) -> None:
    path.write_text(body)
    path.chmod(0o755)


# A live journal that strands: one `Connection to server closed` stamped NOW,
# then hold the pipe open forever. The sleep is the whole point — an exiting
# fake journalctl would EOF and mask the buffering bug the live tests exist for.
JOURNAL_STRANDED = (
    "#!/bin/sh\n"
    "printf '%s.000000 pi radiobox-librespot[1]: "
    "[t ERROR librespot_core::session] Connection to server closed.\\n' "
    '"$(date +%s)"\n'
    "sleep 600\n"
)
# A healthy receiver mid-session logs NOTHING for minutes at a time, so the
# tick stream is the only input the matcher gets. That is the steady state this
# watcher spends ~all of its life in, and the state in which all three
# liveness failures were invisible.
JOURNAL_IDLE = "#!/bin/sh\nsleep 600\n"


class _LiveWatcherHarness(unittest.TestCase):
    """Runs the real script's live path in a sandbox. No tests of its own.

    Shared by the live-stream and watchdog suites: both need a `journalctl`
    that never EOFs, a `systemctl` that records instead of restarting, and a
    watcher process reaped even when a test fails mid-flight.
    """

    STRANDED_SECS = "2"
    TICK_SECS = "1"
    RESTART_DEADLINE_SECS = 25

    def _sandbox(
        self,
        awk_identity: str | None = None,
        journal: str = JOURNAL_STRANDED,
        trace_awk: bool = False,
        notify: bool = False,
    ) -> tuple[Path, dict]:
        self.assertFalse(
            awk_identity is not None and trace_awk,
            "awk_identity and trace_awk both replace the awk shim",
        )
        tmp = Path(tempfile.mkdtemp(prefix="driftwatch-live-"))
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        bin_dir = tmp / "bin"
        bin_dir.mkdir()

        _write_exec(bin_dir / "journalctl", journal)
        # Record the restart instead of performing it.
        _write_exec(
            bin_dir / "systemctl",
            f'#!/bin/sh\necho "$@" >> {tmp / "systemctl.log"}\n',
        )

        real_awk = shutil.which("awk", path="/usr/bin:/bin")
        if awk_identity is not None:
            self.assertIsNotNone(real_awk, "no system awk to delegate to")
            # Claims a chosen identity to `awk -W version`, records the argv it
            # is invoked with, then strips `-W interactive` (which the real
            # local awk may not accept) and delegates so the pipeline still runs.
            _write_exec(
                bin_dir / "awk",
                "#!/bin/sh\n"
                'if [ "$1" = "-W" ] && [ "$2" = "version" ]; then\n'
                f"  printf '%s\\n' '{awk_identity}'\n"
                "  exit 0\n"
                "fi\n"
                # Leading flags only — the awk program itself is 60 lines and
                # would bury any failure message.
                f'printf \'%s\\n\' "$1 $2" >> {tmp / "awk-argv.log"}\n'
                'if [ "$1" = "-W" ] && [ "$2" = "interactive" ]; then shift 2; fi\n'
                f'exec {real_awk} "$@"\n',
            )
        elif trace_awk:
            self.assertIsNotNone(real_awk, "no system awk to delegate to")
            # Pure pass-through — including the `-W version` identity probe, so
            # a real mawk still gets `-W interactive` — that records the PID it
            # `exec`s into. That PID *is* the matcher, so a test can kill the
            # matcher specifically without pattern-matching the process table.
            _write_exec(
                bin_dir / "awk",
                "#!/bin/sh\n"
                'if [ "$1" = "-W" ] && [ "$2" = "version" ]; then\n'
                f'  exec {real_awk} "$@"\n'
                "fi\n"
                f"echo $$ > {tmp / 'awk.pid'}\n"
                f'exec {real_awk} "$@"\n',
            )

        if notify:
            # Stand-in for systemd's notification socket. Records the assignments
            # the watcher sends so a test can watch the heartbeat's cadence.
            _write_exec(
                bin_dir / "systemd-notify",
                f'#!/bin/sh\necho "$@" >> {tmp / "notify.log"}\n',
            )

        env = {
            "PATH": f"{bin_dir}:/usr/bin:/bin",
            "DRIFTWATCH_STRANDED_SECS": self.STRANDED_SECS,
            "DRIFTWATCH_TICK_SECS": self.TICK_SECS,
            "DRIFTWATCH_COOLDOWN_MARKER": str(tmp / "cooldown"),
        }
        if notify:
            # systemd sets this for any unit with Type=notify/WatchdogSec; the
            # watcher keys off it so a hand-run outside systemd stays quiet.
            env["NOTIFY_SOCKET"] = "/run/systemd/notify"
        return tmp, env

    @staticmethod
    def _notifications(tmp: Path) -> list[str]:
        log = tmp / "notify.log"
        if not log.exists():
            return []
        return [line for line in log.read_text().splitlines() if line.strip()]

    def _start_watcher(self, tmp: Path, env: dict) -> subprocess.Popen:
        out = (tmp / "watcher.out").open("w")
        proc = subprocess.Popen(
            ["bash", str(DRIFTWATCH_SCRIPT)],
            env=env,
            stdout=out,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        self.addCleanup(out.close)
        self.addCleanup(self._kill_watcher, proc)
        return proc

    @staticmethod
    def _kill_watcher(proc: subprocess.Popen) -> None:
        try:
            os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            pass

    @staticmethod
    def _wait_for(predicate, timeout: float) -> bool:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if predicate():
                return True
            time.sleep(0.1)
        return predicate()

    def _run_watcher(self, tmp: Path, env: dict) -> str:
        """Run the watcher live until it restarts librespot, or the deadline."""
        proc = self._start_watcher(tmp, env)
        restarts = tmp / "systemctl.log"
        self._wait_for(
            lambda: (restarts.exists() and "radiobox-librespot" in restarts.read_text())
            or proc.poll() is not None,
            self.RESTART_DEADLINE_SECS,
        )
        self._kill_watcher(proc)
        return (tmp / "watcher.out").read_text()


class DriftwatchLiveStreamTests(_LiveWatcherHarness):
    """The live path — `journalctl -f | matcher | restart loop` — which never EOFs.

    Every other behavioural test in this file drives `--check`, which reads a
    fixture *file*: stdin hits EOF, and EOF flushes whatever the awk had
    buffered internally. Production never EOFs. That difference hid a matcher
    which could not fire at all in production, through three revisions and a
    full critic review, while the whole suite stayed green.

    Captured on the Pi 2026-08-01. librespot stranded at 06:02:05Z; signature C
    should have fired at 06:07:05Z; it did not, and the 07:14Z turn ("play some
    blues on spotify") got "The kitchen speaker isn't online for Spotify" — the
    exact outage this watcher exists to prevent. The watcher was healthy
    throughout: ticker alive, `journalctl -f` alive and delivering (its wchar
    matched the journal byte-for-byte, 2800 = 2800), awk alive and reading one
    27-byte tick per 30s. Replaying that same captured stream through `--check`
    fires correctly. Only the live path fails.

    Cause: Debian/Raspberry Pi OS `awk` is mawk, which does not run the program
    until its input buffer fills — measured on the Pi at >128KB (no execution
    at 128KB, execution at 256KB). Proven stdio-free, so it is input buffering
    and not a missing flush: `mawk '{system("date +%s >>f")}'` fed a line per
    second stamps every record at EOF, while `mawk -W interactive` stamps them
    as they arrive. The driftwatch stream carries ~0.9 bytes/sec, so mawk would
    need WEEKS of ticks before executing a single rule — and every deploy
    restarts the unit.

    These tests pin the live path itself, and the mawk handling that makes it
    work, WITHOUT requiring mawk to be installed on the machine running them
    (the local test leg runs on macOS, whose awk streams fine and would
    therefore pass either way).
    """

    def test_restarts_librespot_from_a_live_stream_that_never_reaches_eof(self):
        tmp, env = self._sandbox()
        watcher_log = self._run_watcher(tmp, env)
        restarts = tmp / "systemctl.log"
        self.assertTrue(
            restarts.exists(),
            "watcher never invoked systemctl on a stranded live stream; "
            f"watcher log:\n{watcher_log}",
        )
        self.assertIn("restart radiobox-librespot.service", restarts.read_text())
        self.assertIn("drift signature C", watcher_log)

    def test_gives_mawk_the_line_buffered_flag(self):
        # The decisive guard, and the one that runs everywhere: with an awk that
        # identifies as mawk, the matcher MUST be invoked `-W interactive`.
        # Without it mawk buffers >128KB of input before running the program at
        # all, so at ~0.9 bytes/sec the watcher never fires — which is exactly
        # what production did while this suite was green.
        tmp, env = self._sandbox(awk_identity="mawk 1.3.4 20250131")
        watcher_log = self._run_watcher(tmp, env)
        argv_log = tmp / "awk-argv.log"
        self.assertTrue(
            argv_log.exists(), f"matcher awk was never invoked:\n{watcher_log}"
        )
        self.assertIn(
            "-W interactive",
            argv_log.read_text(),
            "mawk must be given -W interactive for the streaming matcher; "
            f"invocations were:\n{argv_log.read_text()}",
        )

    def test_does_not_pass_the_mawk_flag_to_other_awks(self):
        # BWK awk (macOS) and gawk stream line-at-a-time already and both
        # reject `-W interactive`; passing it unconditionally would break the
        # matcher everywhere except Debian.
        tmp, env = self._sandbox(awk_identity="awk version 20240728")
        watcher_log = self._run_watcher(tmp, env)
        argv_log = tmp / "awk-argv.log"
        self.assertTrue(
            argv_log.exists(), f"matcher awk was never invoked:\n{watcher_log}"
        )
        self.assertNotIn("-W interactive", argv_log.read_text())


    # spec: spotify-connect-drift-recovery/cooldown-bounds-restart-frequency
    def test_second_detection_inside_the_cooldown_does_not_restart_again(self):
        # Three stranded episodes against a 10s cooldown. Each fires ~2-3s after
        # its close (STRANDED_SECS=2, TICK_SECS=1):
        #   close@0  -> FIRE ~2  -> restart (cooldown starts)
        #   close@4  -> FIRE ~6  -> ~4s into the cooldown: skipped
        #   close@16 -> FIRE ~18 -> ~16s after the restart: restarts again
        line = (
            "printf '%s.000000 pi radiobox-librespot[1]: "
            "[t ERROR librespot_core::session] Connection to server closed.\\n' "
            '"$(date +%s)"\n'
        )
        journal = (
            "#!/bin/sh\n" + line + "sleep 4\n" + line + "sleep 12\n" + line + "sleep 600\n"
        )
        tmp, env = self._sandbox(journal=journal)
        env["DRIFTWATCH_COOLDOWN_SECS"] = "10"
        # No-op the fire-and-forget orchestrator notify so it cannot reach
        # anything on this host or stall the loop.
        env["BASH_FUNC_curl%%"] = "() { :; }"
        proc = self._start_watcher(tmp, env)
        out = tmp / "watcher.out"
        restart_log = tmp / "systemctl.log"

        def restarts() -> list[str]:
            if not restart_log.exists():
                return []
            return [
                ln
                for ln in restart_log.read_text().splitlines()
                if "restart radiobox-librespot.service" in ln
            ]

        # The skip line and the second restart are written by the same serial
        # loop, in that order, so waiting for two restarts covers both.
        self._wait_for(
            lambda: len(restarts()) >= 2 or proc.poll() is not None,
            self.RESTART_DEADLINE_SECS + 15,
        )
        self._kill_watcher(proc)
        watcher_log = out.read_text()

        self.assertEqual(watcher_log.count("drift signature C at"), 3, watcher_log)
        # THEN: the detection inside the cooldown does not restart the unit...
        self.assertEqual(watcher_log.count("within cooldown"), 1, watcher_log)
        # ...until the cooldown elapses: the next detection restarts it again.
        self.assertEqual(len(restarts()), 2, watcher_log)
        decisions = [
            ln
            for ln in watcher_log.splitlines()
            if "drift signature C at" in ln
        ]
        self.assertIn("— restarting", decisions[0])
        self.assertIn("within cooldown", decisions[1])
        self.assertIn("— restarting", decisions[2])


class DriftwatchNotifiesOrchestratorTests(_LiveWatcherHarness):
    """After a successful restart the watcher tells the orchestrator, so it can
    resume Spotify playback the restart interrupted
    (spotify-autoresume-after-driftwatch-restart). A failed restart must not
    notify: nothing came back to resume onto.

    curl is stubbed as an exported bash function rather than a stub executable:
    a freshly written executable's first exec on macOS can stall for tens of
    seconds, and the function reaches the pipeline subshell all the same.
    """

    NOTIFY_URL = "http://127.0.0.1:8080/spotify/event"
    NOTIFY_BODY = '{"event":"restarted","cause":"driftwatch"}'

    def _sandbox_with_curl(self, restart_exit: int) -> tuple[Path, dict]:
        tmp, env = self._sandbox()
        _write_exec(
            tmp / "bin" / "systemctl",
            f'#!/bin/sh\necho "$@" >> {tmp / "systemctl.log"}\nexit {restart_exit}\n',
        )
        env["BASH_FUNC_curl%%"] = (
            f'() {{ printf \'%s\\n\' "$@" >> {tmp / "curl.log"}; echo \'--\' >> {tmp / "curl.log"}; }}'
        )
        return tmp, env

    def _run_until_restart_logged(self, tmp: Path, env: dict) -> str:
        proc = self._start_watcher(tmp, env)
        out = tmp / "watcher.out"
        self._wait_for(
            lambda: "restarted radiobox-librespot after drift detection"
            in out.read_text()
            or proc.poll() is not None,
            self.RESTART_DEADLINE_SECS,
        )
        # Grace for anything the loop does after that line.
        time.sleep(1.5)
        self._kill_watcher(proc)
        return out.read_text()

    # spec: spotify-connect-drift-recovery/the-watcher-notifies-only-after-a-successful-restart
    def test_posts_restarted_event_after_a_successful_restart(self):
        tmp, env = self._sandbox_with_curl(restart_exit=0)
        watcher_log = self._run_until_restart_logged(tmp, env)
        curl_log = tmp / "curl.log"
        self.assertTrue(
            curl_log.exists(),
            f"watcher never notified the orchestrator; watcher log:\n{watcher_log}",
        )
        calls = curl_log.read_text().split("--\n")
        calls = [c.splitlines() for c in calls if c.strip()]
        self.assertEqual(len(calls), 1, f"expected one POST, got {calls}")
        argv = calls[0]
        self.assertIn(self.NOTIFY_URL, argv)
        self.assertIn("POST", argv)
        i = argv.index("--max-time")
        self.assertEqual(argv[i + 1], "5")
        self.assertIn(self.NOTIFY_BODY, argv, f"body not sent byte-for-byte: {argv}")
        self.assertIn("notified orchestrator", watcher_log)

    # spec: spotify-connect-drift-recovery/the-watcher-notifies-only-after-a-successful-restart
    def test_posts_nothing_after_a_failed_restart(self):
        tmp, env = self._sandbox_with_curl(restart_exit=1)
        watcher_log = self._run_until_restart_logged(tmp, env)
        self.assertIn(
            "restart radiobox-librespot.service",
            (tmp / "systemctl.log").read_text(),
            f"restart never attempted; watcher log:\n{watcher_log}",
        )
        self.assertFalse(
            (tmp / "curl.log").exists(),
            "watcher notified the orchestrator after a FAILED restart",
        )


class DriftwatchReportsKeyRefusalsTests(_LiveWatcherHarness):
    """The live path for refusals: tell the orchestrator, never restart."""

    def _run(self, age_secs: int, until: str) -> tuple[Path, str]:
        lines = "".join(
            f"printf '%s.000000 pi radiobox-librespot[1]: {KEY_REFUSED}\\n' "
            f'"$(( $(date +%s) - {age_secs} ))"\n'
            for _ in range(3)
        )
        tmp, env = self._sandbox(journal=f"#!/bin/sh\n{lines}sleep 600\n")
        env["BASH_FUNC_curl%%"] = (
            f'() {{ printf \'%s\\n\' "$@" >> {tmp / "curl.log"}; }}'
        )
        proc = self._start_watcher(tmp, env)
        out = tmp / "watcher.out"
        self._wait_for(
            lambda: until in out.read_text() or proc.poll() is not None,
            self.RESTART_DEADLINE_SECS,
        )
        self._kill_watcher(proc)
        log = out.read_text()
        self.assertIn(until, log)
        self.assertFalse(
            (tmp / "systemctl.log").exists(), f"refusals restarted librespot:\n{log}"
        )
        return tmp, log

    # spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/every-track-is-refused
    def test_posts_keys_refused_and_does_not_restart(self):
        tmp, _ = self._run(0, "told the orchestrator Spotify is refusing keys")
        argv = (tmp / "curl.log").read_text().splitlines()
        self.assertIn("http://127.0.0.1:8080/spotify/event", argv)
        self.assertEqual(argv[argv.index("--max-time") + 1], "5")
        self.assertIn('{"event":"keys_refused","cause":"driftwatch"}', argv)

    # spec-pending (link on archive of announce-spotify-key-refusals): spotify-connect-drift-recovery/the-watcher-restarts-during-a-deploy
    def test_does_not_announce_refusals_replayed_from_the_past(self):
        # A deploy restarts the watcher, which replays minutes of journal.
        tmp, _ = self._run(200, "ignoring key refusals")
        self.assertFalse((tmp / "curl.log").exists())


class DriftwatchWatchdogTests(_LiveWatcherHarness):
    """The watcher must assert its own liveness — `ActiveState=active` cannot.

    Three separate failures left this unit `active (running)` with nothing
    watching, and none was caught by anything but a hand investigation during
    a user-visible outage:

      1. a deploy rewrote the script while the host kept running the old awk;
      2. mawk buffered its input and never executed the program at all;
      3. the matcher stopping while the producer keeps writing — bash waits on
         the whole pipeline, so the script blocks instead of exiting.

    The fix is a heartbeat emitted from **inside the matcher's output path**:
    the awk program prints `ALIVE` on every tick it processes, and the restart
    loop turns each one into `WATCHDOG=1`. That proves the awk program is
    *running*, not merely that the process exists — which is precisely the
    distinction #2 turned on. Silence is then a signal systemd can act on.

    These tests drive the real live path with a fake `systemd-notify`, so the
    heartbeat is observable without a running systemd. The mechanism itself was
    verified against real systemd 257 + mawk on the Fusion VM, running this
    script under the real unit template: a matcher held alive but not executing
    produced `Watchdog timeout (limit 2min)!` 120s after its last beat and a
    healthy restart 10s later, while five minutes of normal running never
    tripped it.
    """

    # Enough ticks to prove a cadence rather than a one-off.
    HEARTBEATS_WANTED = 3

    def test_pings_the_watchdog_repeatedly_on_an_idle_journal(self):
        # The steady state: librespot is healthy and silent, so ticks are the
        # ONLY input. A heartbeat here can only come from the awk program
        # having executed a tick line, which is the property #2 destroyed.
        tmp, env = self._sandbox(journal=JOURNAL_IDLE, notify=True)
        self._start_watcher(tmp, env)
        got = self._wait_for(
            lambda: len(self._notifications(tmp)) >= self.HEARTBEATS_WANTED, 20
        )
        self.assertTrue(
            got,
            "watcher must ping the systemd watchdog on every tick it processes; "
            f"got {self._notifications(tmp)!r}, watcher log:\n"
            f"{(tmp / 'watcher.out').read_text()}",
        )
        calls = self._notifications(tmp)
        self.assertTrue(
            all("WATCHDOG=1" in c for c in calls),
            f"every notification must carry the watchdog ping; got {calls!r}",
        )

    def test_declares_readiness_exactly_once(self):
        # Type=notify: the unit does not reach `active` until READY=1 arrives,
        # which is what finally makes `ActiveState=active` mean "the matcher has
        # executed". It must be sent once, on the first processed tick, and not
        # repeated on every subsequent one.
        tmp, env = self._sandbox(journal=JOURNAL_IDLE, notify=True)
        self._start_watcher(tmp, env)
        self._wait_for(
            lambda: len(self._notifications(tmp)) >= self.HEARTBEATS_WANTED, 20
        )
        calls = self._notifications(tmp)
        ready = [c for c in calls if "READY=1" in c or "--ready" in c]
        self.assertEqual(
            len(ready), 1, f"READY=1 must be sent exactly once; got {calls!r}"
        )
        self.assertEqual(
            ready[0], calls[0], f"READY=1 must be the first notification; got {calls!r}"
        )

    def test_stops_pinging_when_the_matcher_stops_executing(self):
        # SIGSTOP, deliberately, not SIGKILL: this models the failure that
        # actually caused the outage. Under mawk the matcher was ALIVE and
        # reading one tick per 30s while executing none of it, and no exit path
        # can ever catch that — the process is fine, the pipe is fine, and
        # journalctl keeps writing happily into a program nobody is running.
        # The heartbeat is the only observable that distinguishes it.
        #
        # Measured on the Fusion VM against the real unit: SIGSTOP the matcher
        # and systemd logs `Watchdog timeout (limit 2min)!` 120s after the last
        # beat, then restarts the watcher healthy 10s later.
        #
        # A hard-killed matcher is a milder case that recovers on its own,
        # because `journalctl -f` exits when its reader goes away (also
        # measured); the script then completes its pipeline and exits 1. That
        # recovery is a property of journalctl, though, not of this script —
        # bash really does wait for the whole pipeline, so any producer that
        # does NOT notice a closed reader leaves the script blocked. The
        # heartbeat covers both without depending on which.
        tmp, env = self._sandbox(journal=JOURNAL_IDLE, notify=True, trace_awk=True)
        self._start_watcher(tmp, env)
        self.assertTrue(
            self._wait_for(lambda: len(self._notifications(tmp)) >= 2, 20),
            "watcher never established a heartbeat; watcher log:\n"
            f"{(tmp / 'watcher.out').read_text()}",
        )

        os.kill(int((tmp / "awk.pid").read_text().strip()), signal.SIGSTOP)
        # Let any ping already in flight land before taking the baseline.
        time.sleep(1.0)
        settled = len(self._notifications(tmp))

        time.sleep(4 * float(self.TICK_SECS))
        self.assertEqual(
            len(self._notifications(tmp)),
            settled,
            "heartbeats must stop once the matcher stops executing — a watcher "
            "that keeps pinging while nothing is matching is exactly the silent "
            f"failure this unit kept having; got {self._notifications(tmp)!r}",
        )

    def test_does_not_notify_when_not_running_under_systemd(self):
        # `--check` runs and hand-runs have no NOTIFY_SOCKET; calling
        # systemd-notify there would fail on every tick. The stranded journal
        # drives a full detection, so the matcher demonstrably ran.
        tmp, env = self._sandbox(notify=True)
        del env["NOTIFY_SOCKET"]
        watcher_log = self._run_watcher(tmp, env)
        self.assertIn(
            "drift signature C",
            watcher_log,
            f"matcher did not run, so the check is vacuous:\n{watcher_log}",
        )
        self.assertEqual(
            self._notifications(tmp),
            [],
            "watcher must not notify when systemd did not ask it to",
        )


class DriftwatchUnitPolicyTests(unittest.TestCase):
    """The unit half of the liveness fix, plus the restart policy it lands in.

    A heartbeat is only worth emitting if systemd is configured to miss it, and
    a watchdog adds a brand new restart path — into a unit whose restart guard
    could never fire. Both are pinned here, in the same shape as
    test_gluetun_restart_backoff.py (86484c55), which fixed the identical class
    of bug: a policy that reads as a guard but is arithmetically unreachable.
    """

    def setUp(self) -> None:
        self.assertTrue(DRIFTWATCH_SERVICE.exists(), f"missing: {DRIFTWATCH_SERVICE}")
        self.sections = parse_sections(DRIFTWATCH_SERVICE.read_text())
        self.unit = self.sections.get("Unit", [])
        self.service = self.sections.get("Service", [])

    def test_the_unit_is_watchdog_supervised(self):
        # Without this, the unit's ONLY liveness signal is ActiveState=active,
        # which has been wrong three times for three unrelated reasons.
        self.assertEqual(
            directive(self.service, "Type"),
            "notify",
            "Type=notify is what makes `active` mean the matcher has actually "
            "run, rather than merely that a bash process exists",
        )
        self.assertIsNotNone(
            directive(self.service, "WatchdogSec"),
            "a watcher that cannot fail to report is indistinguishable from a "
            "healthy one with nothing to do",
        )

    def test_notifications_are_accepted_from_the_pipeline_subshell(self):
        # The heartbeat is emitted by the restart loop, which bash runs as a
        # pipeline subshell, and `systemd-notify` is a child of that. Neither is
        # the main PID, so the default (implicitly `main` once WatchdogSec is
        # set) would silently drop every ping and the unit would restart-loop.
        self.assertEqual(directive(self.service, "NotifyAccess"), "all")

    def test_the_watchdog_has_headroom_over_the_tick_cadence(self):
        # The heartbeat rides the tick stream, so the deadline must tolerate a
        # few missed ticks — not one — or a busy Pi restarts the watcher for no
        # reason. Checked against the cadence the env template actually ships.
        watchdog = to_seconds(directive(self.service, "WatchdogSec"))
        tick = env_default("DRIFTWATCH_TICK_SECS")
        self.assertGreaterEqual(
            watchdog,
            3 * tick,
            f"WatchdogSec={watchdog}s leaves no headroom over a {tick}s tick; "
            "a single delayed tick would kill a healthy watcher",
        )

    def test_start_limit_is_explicit_and_in_the_unit_section(self):
        # Measured live on the Pi: with no explicit setting the unit inherited
        # DefaultStartLimitIntervalSec=10s / Burst=5, and RestartSec=10s keeps
        # restarts at least 10s apart — so five could never land inside a 10s
        # window and the guard could never fire. Adding a watchdog adds a new
        # restart path into exactly that gap, so state the policy outright.
        interval = directive(self.unit, "StartLimitIntervalSec")
        self.assertIsNotNone(
            interval,
            "StartLimitIntervalSec must be explicit — the inherited default is "
            "unreachable here and reads as a guard that does not exist",
        )
        self.assertIsNone(
            directive(self.service, "StartLimitIntervalSec"),
            "StartLimitIntervalSec must NOT be in [Service] — silently ignored there",
        )
        self.assertIsNone(
            directive(self.service, "StartLimitBurst"),
            "StartLimitBurst must NOT be in [Service] — silently ignored there",
        )

    def test_a_disabled_start_limit_is_backed_by_restart_backoff(self):
        # This unit deliberately never latches `failed`: a watcher that needs a
        # human to `systemctl reset-failed` before it watches again is worse
        # than the outage it prevents. The cost of that choice is that nothing
        # caps the restart count, so backoff has to do the throttling.
        interval = to_seconds(directive(self.unit, "StartLimitIntervalSec"))
        if interval != 0:
            self.skipTest("start limit is enabled; backoff is not the only guard")
        for key in ("RestartSteps", "RestartMaxDelaySec"):
            self.assertIsNotNone(
                directive(self.service, key),
                f"{key} must be set: with the start limit off, a permanently "
                "broken watcher would otherwise retry forever at a fixed rate",
            )
        self.assertGreater(
            int(directive(self.service, "RestartSteps")),
            1,
            "RestartSteps must actually step (>1)",
        )

    def test_backoff_starts_fast_but_outgrows_the_watchdog_cycle(self):
        # A transient wedge must recover in seconds, exactly as it does today.
        base = to_seconds(directive(self.service, "RestartSec"))
        self.assertLessEqual(
            base, 15, "RestartSec must stay short so a transient recovers quickly"
        )
        # A permanently broken matcher fails on a WatchdogSec beat, so a ceiling
        # at or below that beat would throttle nothing.
        watchdog = to_seconds(directive(self.service, "WatchdogSec"))
        ceiling = to_seconds(directive(self.service, "RestartMaxDelaySec"))
        self.assertGreaterEqual(
            ceiling,
            2 * watchdog,
            f"RestartMaxDelaySec={ceiling}s must clear the {watchdog}s watchdog "
            "cycle, or the watchdog still sets the restart pace",
        )

    def test_the_watcher_comes_back_even_from_a_clean_exit(self):
        self.assertEqual(
            directive(self.service, "Restart"),
            "always",
            "nothing watches the watcher; it must return from any exit",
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
        # forever with nothing watching. Exit non-zero so Restart= brings it back.
        #
        # NOTE: this is a source-text assertion, not a behavioural one, and it
        # only covers the producer half. A matcher that is alive but not
        # executing produces no stream end at all, so no exit path can catch
        # it; that is covered instead by the heartbeat going silent — see
        # DriftwatchWatchdogTests.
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

    def test_verify_asserts_the_watchdog_is_actually_being_fed(self):
        # `ActiveState=active` passed during ALL THREE liveness failures,
        # including a three-day-old stale process, so the deploy gate needs
        # something a broken watcher cannot fake. A recent watchdog ping can
        # only come from the matcher having executed.
        tasks = VERIFICATION_TASKS.read_text()
        self.assertIn("WatchdogTimestamp", tasks)

    def test_verify_asserts_the_running_watcher_is_the_deployed_script(self):
        # The watchdog proves *a* matcher is running, not that it is the
        # CURRENT one — a stale process pings just as happily. Failure #1 was
        # exactly that: signature B shipped 07-28 and was still not running on
        # 07-31. The handler that restarts on change is the fix; this is the
        # assertion that the fix held.
        tasks = VERIFICATION_TASKS.read_text()
        self.assertIn("ActiveEnterTimestamp", tasks)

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
