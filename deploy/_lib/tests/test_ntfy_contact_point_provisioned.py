"""Run from repo root: python3 -m unittest deploy._lib.tests.test_ntfy_contact_point_provisioned

Guards the push-delivery path for every provisioned Grafana alert rule
(`.scratch/pi-wifi-dropoff-and-silence-alert/README.md`, refined 2026-11-11):
Grafana webhook contact point -> self-hosted ntfy on the NAS, LAN-only.

A broken contact point fails SILENTLY (Grafana drops a malformed provisioning
file, an unknown receiver name routes nowhere), which reads exactly like "no
alerts firing". pyyaml is unavailable, so like the sibling tests this is a
textual parse — but indent-aware and comment-stripped, so a comment saying
`receiver: ntfy` cannot satisfy it. It cannot prove Grafana *loads* the file;
its value is the cross-file name/host matching.

Deliberately not a fixed list of rule files: any rule added to the alerting
directory (e.g. whatsapp-bridge-stability/06) must be covered by the default
policy and must not carry per-rule receiver wiring.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path
from urllib.parse import urlparse


REPO_ROOT = Path(__file__).resolve().parents[3]
STACK_DIR = REPO_ROOT / "deploy/nas/loki-grafana"
PROVISIONING_DIR = STACK_DIR / "grafana/provisioning"
ALERTING_DIR = PROVISIONING_DIR / "alerting"
COMPOSE = STACK_DIR / "compose.yml"
NTFY_SERVER = STACK_DIR / "ntfy/server.yml"


def strip_comments(text: str) -> list[str]:
    """Lines with full-line and trailing ` #` comments removed (blank kept)."""
    out: list[str] = []
    for line in text.splitlines():
        if line.lstrip().startswith("#"):
            out.append("")
            continue
        out.append(re.sub(r"\s+#.*$", "", line))
    return out


def indent_of(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def block_under(lines: list[str], key: str, indent: int = 0) -> list[str]:
    """Lines of the mapping/sequence under a `key:` found at exactly `indent`."""
    for i, line in enumerate(lines):
        if indent_of(line) == indent and line.strip() == f"{key}:":
            body: list[str] = []
            for cont in lines[i + 1:]:
                if cont.strip() and indent_of(cont) <= indent:
                    break
                body.append(cont)
            return body
    return []


def items(block: list[str]) -> list[list[str]]:
    """Split a YAML sequence block into its `- ` items (lines re-indented)."""
    nonblank = [l for l in block if l.strip()]
    if not nonblank:
        return []
    dash_indent = min(indent_of(l) for l in nonblank)
    result: list[list[str]] = []
    for line in block:
        if not line.strip():
            continue
        if indent_of(line) == dash_indent and line.strip().startswith("- "):
            # Turn "  - name: x" into "    name: x" so keys share one indent.
            result.append([" " * (dash_indent + 2) + line.strip()[2:]])
        elif result:
            result[-1].append(line)
    return result


def scalar(lines: list[str], key: str) -> str | None:
    """First `key: value` at the shallowest indent of `lines`."""
    nonblank = [l for l in lines if l.strip()]
    if not nonblank:
        return None
    top = min(indent_of(l) for l in nonblank)
    for line in nonblank:
        if indent_of(line) == top:
            m = re.match(rf"^\s*{re.escape(key)}:\s*(.*)$", line)
            if m and m.group(1):
                return m.group(1).strip().strip("'\"")
    return None


def provisioning_files() -> list[Path]:
    return sorted(
        p for p in PROVISIONING_DIR.rglob("*") if p.suffix in (".yml", ".yaml")
    )


def contact_points() -> dict[str, list[str]]:
    """name -> receiver item lines, across every provisioning file."""
    found: dict[str, list[str]] = {}
    for path in provisioning_files():
        lines = strip_comments(path.read_text())
        for cp in items(block_under(lines, "contactPoints")):
            name = scalar(cp, "name")
            if name:
                found[name] = cp
    return found


def default_policy_receivers() -> list[str]:
    receivers: list[str] = []
    for path in provisioning_files():
        lines = strip_comments(path.read_text())
        for policy in items(block_under(lines, "policies")):
            r = scalar(policy, "receiver")
            if r:
                receivers.append(r)
    return receivers


def contact_point_urls(cp: list[str]) -> list[str]:
    urls: list[str] = []
    for line in cp:
        m = re.match(r"^\s*url:\s*(\S+)", line)
        if m:
            urls.append(m.group(1).strip("'\""))
    return urls


def compose_services() -> dict[str, list[str]]:
    lines = strip_comments(COMPOSE.read_text())
    services = block_under(lines, "services")
    out: dict[str, list[str]] = {}
    current = None
    for line in services:
        if line.strip() and indent_of(line) == 2 and line.strip().endswith(":"):
            current = line.strip()[:-1]
            out[current] = []
        elif current:
            out[current].append(line)
    return out


class NtfyContactPointProvisioned(unittest.TestCase):
    def test_exactly_one_default_policy_naming_a_provisioned_contact_point(self) -> None:
        receivers = default_policy_receivers()
        self.assertEqual(
            len(receivers), 1,
            f"expected one provisioned default (root) policy, found {receivers}",
        )
        self.assertIn(
            receivers[0], contact_points(),
            f"default policy receiver {receivers[0]!r} names no provisioned "
            f"contact point ({sorted(contact_points())}) — alerts route nowhere",
        )

    def test_contact_point_is_a_webhook_to_the_compose_ntfy_service(self) -> None:
        cp = contact_points()[default_policy_receivers()[0]]
        types = [l.split(":", 1)[1].strip() for l in cp if re.match(r"^\s*type:", l)]
        self.assertIn("webhook", types)
        urls = contact_point_urls(cp)
        self.assertTrue(urls, "contact point has no url")
        services = compose_services()
        for url in urls:
            parsed = urlparse(url)
            with self.subTest(url=url):
                self.assertIn(
                    parsed.hostname, services,
                    f"contact point host {parsed.hostname!r} is not a compose service",
                )
                self.assertRegex(
                    scalar(services[parsed.hostname], "image") or "",
                    r"^binwiederhier/ntfy:",
                )
                self.assertEqual(parsed.path, "/radiobox-alerts")

    def test_ntfy_image_tag_is_pinned(self) -> None:
        image = scalar(compose_services().get("ntfy", []), "image") or ""
        m = re.match(r"^binwiederhier/ntfy:(\S+)$", image)
        self.assertIsNotNone(m, f"ntfy image {image!r} is untagged")
        self.assertNotIn(m.group(1), ("latest", ""))
        self.assertRegex(m.group(1), r"^v\d+\.\d+\.\d+$")

    def test_ntfy_tag_is_the_same_everywhere_in_the_stack(self) -> None:
        # The README's `docker run ... user hash` / `token generate` commands
        # must run the same ntfy as the service, or hashes/tokens can be minted
        # by a version whose format the server rejects. A pin bump has to move
        # every mention together.
        image = scalar(compose_services().get("ntfy", []), "image") or ""
        pinned = image.split(":", 1)[-1]
        for path in sorted(STACK_DIR.rglob("*")):
            if not path.is_file() or path.suffix not in (".yml", ".md"):
                continue
            for tag in re.findall(r"binwiederhier/ntfy:(v[\w.]+)", path.read_text()):
                with self.subTest(file=str(path.relative_to(STACK_DIR))):
                    self.assertEqual(tag, pinned)

    def test_no_rule_wires_its_own_receiver(self) -> None:
        rules = sorted(ALERTING_DIR.glob("*.yml"))
        self.assertTrue(rules)
        for path in rules:
            text = "\n".join(strip_comments(path.read_text()))
            with self.subTest(rule=path.name):
                self.assertNotIn("notification_settings:", text)

    def test_ntfy_server_is_deny_all_with_no_upstream(self) -> None:
        text = "\n".join(strip_comments(NTFY_SERVER.read_text()))
        self.assertRegex(text, r'(?m)^auth-default-access:\s*"?deny-all"?\s*$')
        self.assertRegex(text, r'(?m)^base-url:\s*"?http://192\.168\.1\.9:3300"?\s*$')
        self.assertNotIn("upstream-base-url", text)


if __name__ == "__main__":
    unittest.main()
