"""Helpers for `multipass info` output.

Pure parsing functions are split from subprocess-driven runners so the parsing
can be unit-tested with captured fixture output.
"""

from __future__ import annotations

import subprocess


def parse_state(info_output: str) -> str | None:
    """Return the value of the `State:` line, or None."""
    for line in info_output.splitlines():
        if line.startswith("State:"):
            parts = line.split()
            return parts[1] if len(parts) >= 2 else None
    return None


def parse_ipv4(info_output: str) -> str | None:
    """Return the first IPv4 address from `multipass info`, or None."""
    for line in info_output.splitlines():
        if line.startswith("IPv4:"):
            parts = line.split()
            return parts[1] if len(parts) >= 2 else None
    return None


def info(instance_name: str) -> str:
    return subprocess.run(
        ["multipass", "info", instance_name],
        check=True,
        capture_output=True,
        text=True,
    ).stdout


def instance_exists(instance_name: str) -> bool:
    return (
        subprocess.run(
            ["multipass", "info", instance_name],
            capture_output=True,
            text=True,
        ).returncode
        == 0
    )


def instance_state(instance_name: str) -> str | None:
    if not instance_exists(instance_name):
        return None
    return parse_state(info(instance_name))


def instance_ip(instance_name: str) -> str | None:
    return parse_ipv4(info(instance_name))
