"""Run from repo root: python3 -m unittest deploy._lib.tests.test_turn_audit_plist_path

Guards the nightly turn audit's PATH under launchd.

The LaunchDaemon runs `/bin/sh -lc '… uv run radiobox-turn-audit …'`. A login
shell under launchd builds PATH from /etc/paths + /etc/paths.d (path_helper)
and the account's ~/.profile — it does NOT source ~/.zprofile, which is where
`brew shellenv` lives on the Studio. So /opt/homebrew/bin is absent, and the
CLI preflight (`shutil.which("ffmpeg")`) fails every night even though the
role installed ffmpeg there and asserted it by ABSOLUTE path
(`{{ radiobox_turn_audit_ffmpeg_bin }} -version`). Observed 2026-09-13: 30
consecutive `status="failed"` lines in Loki after the 2026-08-02 deploy that
was supposed to fix it (.scratch/turn-audit-nightly-ffmpeg-missing).

The template must therefore put the directory that holds the asserted ffmpeg
on PATH itself, inside the shell one-liner (so path_helper cannot reorder or
drop it), rather than trusting the login-shell environment.

Dependency-free text assertions, matching the other deploy tests (jinja2 is
not available to the system python that runs this suite).
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

PLIST = (
    REPO_ROOT
    / "deploy/ansible/roles/macstudio_turn_audit/templates/co.radiobox.turn-audit.plist.j2"
)
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/mac_studios.yml"


class TurnAuditPlistPathTests(unittest.TestCase):
    def setUp(self):
        self.plist = PLIST.read_text()
        m = re.search(r"<string>(/bin/sh</string>.*?)</array>", self.plist, re.S)
        self.assertIsNotNone(m, "plist ProgramArguments block not found")
        self.command = re.findall(r"<string>(.*?)</string>", m.group(1), re.S)[-1]

    def test_command_prepends_ffmpeg_dir_to_path_before_running_uv(self):
        # The exported PATH must be derived from the SAME variable the role
        # asserts ffmpeg at, so the two cannot drift apart again.
        export = re.search(r'PATH="?\{\{ radiobox_turn_audit_ffmpeg_bin \| dirname \}\}:\$PATH"?', self.command)
        self.assertIsNotNone(
            export,
            "ProgramArguments must export PATH with "
            "{{ radiobox_turn_audit_ffmpeg_bin | dirname }} prepended; got:\n"
            + self.command,
        )
        self.assertLess(
            export.start(),
            self.command.index("radiobox-turn-audit"),
            "PATH must be exported before the CLI is invoked",
        )

    def test_command_is_valid_plist_xml(self):
        # A raw `&` inside <string> is not XML; `plutil -lint` rejected the
        # deployed plist for exactly this on 2026-09-13. launchd happened to
        # tolerate it, but nothing guarantees that across macOS releases.
        self.assertNotRegex(
            self.command,
            r"&(?!amp;|lt;|gt;|quot;|apos;)",
            "ProgramArguments string must escape & as &amp; (use &amp;&amp; for a shell &&)",
        )

    def test_ffmpeg_bin_is_declared_under_homebrew(self):
        # The role installs ffmpeg via Homebrew and asserts it at this path;
        # the plist's PATH derives from it, so pin where it points.
        self.assertIsNotNone(
            re.search(
                r'^radiobox_turn_audit_ffmpeg_bin: "/opt/homebrew/bin/ffmpeg"$',
                GROUP_VARS.read_text(),
                re.M,
            ),
            "mac_studios.yml must declare radiobox_turn_audit_ffmpeg_bin under /opt/homebrew/bin",
        )


if __name__ == "__main__":
    unittest.main()
