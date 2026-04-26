"""Run from repo root: python3 -m unittest discover -s deploy/_lib/tests -t ."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from deploy._lib import multipass  # noqa: E402


# Sample output from `multipass info`. Pulled from a real Ubuntu 24.04 instance,
# trimmed for brevity. Used as a fixture so future multipass output changes can
# be regression-tested against the parser.
SAMPLE_INFO_RUNNING = """\
Name:           radiobox-vm
State:          Running
Snapshots:      0
IPv4:           192.168.64.10
                10.13.13.2
Release:        Ubuntu 24.04.1 LTS
Image hash:     deadbeef (Ubuntu 24.04 LTS)
CPU(s):         2
Load:           0.10 0.05 0.02
Disk usage:     2.0GiB out of 18.0GiB
Memory usage:   600.0MiB out of 4.0GiB
Mounts:         --
"""

SAMPLE_INFO_STOPPED = """\
Name:           radiobox-vm
State:          Stopped
Snapshots:      0
IPv4:           --
"""


class ParseStateTests(unittest.TestCase):
    def test_running(self):
        self.assertEqual(multipass.parse_state(SAMPLE_INFO_RUNNING), "Running")

    def test_stopped(self):
        self.assertEqual(multipass.parse_state(SAMPLE_INFO_STOPPED), "Stopped")

    def test_missing_state_line(self):
        self.assertIsNone(multipass.parse_state("Name: foo\n"))

    def test_empty_input(self):
        self.assertIsNone(multipass.parse_state(""))

    def test_only_picks_state_prefix(self):
        # Should not match a "Stateful:" or similar line.
        text = "Stateful:    yes\nState:    Suspended\n"
        self.assertEqual(multipass.parse_state(text), "Suspended")


class ParseIPv4Tests(unittest.TestCase):
    def test_returns_first_ipv4_address(self):
        self.assertEqual(multipass.parse_ipv4(SAMPLE_INFO_RUNNING), "192.168.64.10")

    def test_dashes_returned_when_no_ip(self):
        # We want to return what the field literally contains; callers can
        # decide to treat "--" as missing.
        self.assertEqual(multipass.parse_ipv4(SAMPLE_INFO_STOPPED), "--")

    def test_missing_ipv4_line(self):
        self.assertIsNone(multipass.parse_ipv4("Name: foo\nState: Running\n"))

    def test_empty_input(self):
        self.assertIsNone(multipass.parse_ipv4(""))


if __name__ == "__main__":
    unittest.main()
