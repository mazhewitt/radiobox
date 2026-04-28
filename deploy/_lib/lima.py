"""Helpers for `limactl list --json` output.

Lima returns one or more JSON objects concatenated in a single stream rather
than a JSON array. Parsing is isolated here so bootstrap/deploy scripts can
reliably discover instance state and SSH endpoints.
"""

from __future__ import annotations

import json
import subprocess
from typing import Any


def parse_instances(list_output: str) -> list[dict[str, Any]]:
    """Return all instance objects from concatenated JSON values."""
    decoder = json.JSONDecoder()
    index = 0
    length = len(list_output)
    instances: list[dict[str, Any]] = []

    while index < length:
        while index < length and list_output[index].isspace():
            index += 1
        if index >= length:
            break
        obj, next_index = decoder.raw_decode(list_output, index)
        if isinstance(obj, dict):
            instances.append(obj)
        index = next_index

    return instances


def list_instances() -> list[dict[str, Any]]:
    result = subprocess.run(
        ["limactl", "list", "--json"],
        check=True,
        capture_output=True,
        text=True,
    )
    return parse_instances(result.stdout)


def get_instance(name: str) -> dict[str, Any] | None:
    for instance in list_instances():
        if instance.get("name") == name:
            return instance
    return None


def instance_exists(name: str) -> bool:
    return get_instance(name) is not None


def instance_state(name: str) -> str | None:
    instance = get_instance(name)
    if not instance:
        return None
    state = instance.get("status")
    return str(state) if isinstance(state, str) else None


def instance_ssh_address(name: str) -> str | None:
    instance = get_instance(name)
    if not instance:
        return None
    host = instance.get("sshAddress")
    port = instance.get("sshLocalPort")
    if not isinstance(host, str):
        return None
    if isinstance(port, int) and port > 0:
        return f"{host}:{port}"
    return None