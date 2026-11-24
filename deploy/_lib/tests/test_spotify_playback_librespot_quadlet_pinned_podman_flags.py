"""Run from repo root: python3 -m unittest deploy._lib.tests.test_spotify_playback_librespot_quadlet_pinned_podman_flags

spotify-playback: the librespot Quadlet ships a pinned image with the
required Podman flags.

Renders radiobox-librespot.container.j2 for both topologies (the Pi's
`pipewire_enabled: true` and the `pipewire_enabled: false` rollback) and
checks the image is a pinned tag, host networking outside gluetun, the
pulseaudio backend over the shared PipeWire socket with no --ipc=host and
no /dev/snd on the Pi, and --ipc=host + an ALSA --device only on rollback.

Dependency-free: jinja2 is not in this interpreter, so the template's
`{% if pipewire_enabled ... %}` blocks, its inline `... if pipewire_enabled ...`
expressions and its `{{ var }}` substitutions are rendered by hand.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
TEMPLATE = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-librespot.container.j2"
)
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
PI_HOST_VARS = REPO_ROOT / "deploy/ansible/inventory/host_vars/radiobox-pi.yml"


def _scalar(yaml_text: str, name: str) -> str | None:
    match = re.search(
        rf"(?m)^{re.escape(name)}:\s*[\"']?([^\"'#\n]*?)[\"']?\s*(?:#.*)?$",
        yaml_text,
    )
    return match.group(1) if match else None


def _pi_var(name: str) -> str | None:
    """Ansible precedence for one top-level scalar: host_vars over group_vars."""
    host = _scalar(PI_HOST_VARS.read_text(), name)
    return host if host is not None else _scalar(GROUP_VARS.read_text(), name)


def _resolve(value: str, variables: dict) -> str:
    """Expand `{{ name }}` references inside a group_vars value."""
    return re.sub(
        r"\{\{\s*(\w+)\s*\}\}", lambda m: str(variables.get(m.group(1), "")), value
    )


def _render(template: str, pipewire: bool, variables: dict) -> str:
    out: list[str] = []
    stack: list[bool] = []
    for line in template.splitlines():
        stripped = line.strip()
        if stripped.startswith("{#"):
            continue
        block = re.match(r"\{%\s*(if|else|endif)\b(.*?)%\}", stripped)
        if block:
            kind, cond = block.group(1), block.group(2)
            if kind == "if":
                assert "pipewire_enabled" in cond, f"unexpected condition: {cond}"
                stack.append(pipewire != cond.strip().startswith("not"))
            elif kind == "else":
                stack[-1] = not stack[-1]
            else:
                stack.pop()
            continue
        if not all(stack):
            continue
        line = re.sub(
            r"\{\{\s*'([^']*)'\s+if\s+pipewire_enabled[^}]*else\s+''\s*\}\}",
            lambda m: m.group(1) if pipewire else "",
            line,
        )
        line = re.sub(
            r"\{\{\s*(\w+)(?:\s*\|[^}]*)?\s*\}\}",
            lambda m: str(variables.get(m.group(1), f"<unset:{m.group(1)}>")),
            line,
        )
        out.append(line)
    assert not stack, "unbalanced {% if %} blocks"
    return "\n".join(out)


def _directives(rendered: str) -> list[str]:
    return [l for l in rendered.splitlines() if l and not l.lstrip().startswith("#")]


def _exec_args(rendered: str) -> list[str]:
    lines = rendered.splitlines()
    start = next(i for i, l in enumerate(lines) if l.startswith("Exec="))
    collected = []
    for line in lines[start:]:
        collected.append(line)
        if not line.rstrip().endswith("\\"):
            break
    return " ".join(l.rstrip().rstrip("\\") for l in collected)[len("Exec="):].split()


def _variables() -> dict:
    names = [
        "librespot_image_tag",
        "librespot_device_name",
        "librespot_alsa_device",
        "librespot_bitrate",
        "librespot_initial_volume",
        "librespot_zeroconf_port",
        "librespot_oauth_port",
        "pipewire_runtime_dir",
        "pipewire_pulse_server",
    ]
    variables = {n: _pi_var(n) for n in names}
    variables["librespot_image"] = _resolve(_pi_var("librespot_image") or "", variables)
    variables["_audio_device_directive"] = "AddDevice=/dev/snd"
    return variables


class LibrespotQuadletPinnedWithPodmanFlagsTests(unittest.TestCase):
    # spec: spotify-playback/librespot-quadlet-ships-pinned-with-the-required-podman-flags
    def test_librespot_quadlet_is_pinned_host_networked_and_backend_per_topology(self):
        template = TEMPLATE.read_text()
        variables = _variables()
        self.assertEqual(_pi_var("pipewire_enabled"), "true", "the Pi runs PipeWire")

        pi = _render(template, pipewire=True, variables=variables)
        rollback = _render(template, pipewire=False, variables=variables)

        for name, rendered in (("pi", pi), ("rollback", rollback)):
            directives = _directives(rendered)
            # THEN Image= references a specific version tag, not latest.
            images = [d for d in directives if d.startswith("Image=")]
            self.assertEqual(len(images), 1, name)
            image = images[0][len("Image="):]
            repo, _, tag = image.rpartition(":")
            self.assertTrue(repo.endswith("giof71/librespot"), image)
            self.assertRegex(tag, r"\d{4}-\d{2}-\d{2}", image)
            self.assertNotEqual(tag, "latest", image)
            # AND --network host.
            self.assertIn("Network=host", directives, name)
            # AND NOT joined to the gluetun netns.
            self.assertNotIn("gluetun", "\n".join(directives), name)
            self.assertEqual(
                [d for d in directives if d.startswith("Network=")], ["Network=host"], name
            )

        # AND on the Pi: pulseaudio over the shared PipeWire socket volume,
        # PULSE_SERVER set, no --ipc=host and no /dev/snd.
        pi_dirs = _directives(pi)
        pi_args = _exec_args(pi)
        self.assertEqual(pi_args[pi_args.index("--backend") + 1], "pulseaudio")
        self.assertNotIn("--device", pi_args)
        self.assertIn(
            "Environment=PULSE_SERVER=" + variables["pipewire_pulse_server"], pi_dirs
        )
        self.assertTrue(
            any(d.startswith("Volume=radiobox-pipewire-socket.volume:") for d in pi_dirs),
            pi_dirs,
        )
        self.assertNotIn("--ipc=host", "\n".join(pi_dirs))
        self.assertNotIn("/dev/snd", "\n".join(pi_dirs))

        # AND only on the rollback path: --ipc=host and --backend alsa
        # --device <the baked ALSA alias used by the other sinks>.
        rb_dirs = _directives(rollback)
        rb_args = _exec_args(rollback)
        podman_args = [d for d in rb_dirs if d.startswith("PodmanArgs=")]
        self.assertEqual(len(podman_args), 1)
        self.assertIn("--ipc=host", podman_args[0].split())
        self.assertEqual(rb_args[rb_args.index("--backend") + 1], "alsa")
        self.assertEqual(rb_args[rb_args.index("--device") + 1], "plug_XVF3800")
        self.assertEqual(variables["librespot_alsa_device"], "plug_XVF3800")
        self.assertIn("Volume=/etc/radiobox/asound.conf:/etc/asound.conf:ro", rb_dirs)
        self.assertNotIn("PULSE_SERVER", "\n".join(rb_dirs))


if __name__ == "__main__":
    unittest.main()
