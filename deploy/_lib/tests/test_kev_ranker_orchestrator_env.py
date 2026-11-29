"""Run from repo root: python3 -m unittest deploy._lib.tests.test_kev_ranker_orchestrator_env

kev-ranker task 6.3: the orchestrator env carries the ranker backend for every
group, and the RADIOBOX_KEV_* settings only where the backend is Kev. That is
the dev VM and, since the gateway let it reach the Studio's Kev port on
2026-11-29, the Pi. The CI fixtures have no Kev at all.

The render tests need jinja2 and PyYAML and skip without them (the gate's bare
python3 has neither; Ansible's own interpreter has both). The text assertions
below them always run.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

try:
    import jinja2
    import yaml
except ImportError:  # pragma: no cover - depends on the interpreter
    jinja2 = None
    yaml = None


REPO_ROOT = Path(__file__).resolve().parents[3]
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars"
TEMPLATE = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2"

KEV_KEYS = (
    "RADIOBOX_KEV_URL",
    "RADIOBOX_KEV_PLAY_AT",
    "RADIOBOX_KEV_ASK_AT",
    "RADIOBOX_KEV_TEMPERATURE",
    "RADIOBOX_KEV_TIMEOUT_MS",
)


def render_env(group: str, environ: dict[str, str] | None = None) -> dict[str, str]:
    """Render orchestrator.env.j2 with all.yml overlaid by the group's vars."""
    environ = environ or {}
    env = jinja2.Environment(trim_blocks=True, lstrip_blocks=False)
    env.filters["bool"] = lambda v: str(v).strip().lower() in ("1", "true", "yes", "on")
    env.globals["lookup"] = lambda kind, name: environ.get(name, "") if kind == "env" else ""

    vars_: dict = {}
    for name in ("all.yml", f"{group}.yml"):
        vars_.update(yaml.safe_load((GROUP_VARS / name).read_text()) or {})
    # Resolve templated group vars (e.g. the VM's lookup('env') overrides).
    for _ in range(4):
        for key, value in list(vars_.items()):
            if isinstance(value, str) and "{{" in value:
                try:
                    vars_[key] = env.from_string(value).render(**vars_)
                except Exception:
                    pass  # filters this harness does not stub; not ours

    text = env.from_string(TEMPLATE.read_text()).render(**vars_)
    out: dict[str, str] = {}
    for line in text.splitlines():
        if line and not line.startswith("#") and "=" in line:
            k, v = line.split("=", 1)
            out[k] = v
    return out


@unittest.skipIf(jinja2 is None, "jinja2/PyYAML not installed in this interpreter")
class RenderedOrchestratorEnvTests(unittest.TestCase):
    def test_laptop_vms_render_the_kev_backend_and_settings(self):
        env = render_env("laptop_vms")
        self.assertEqual(env["RADIOBOX_RANKER_BACKEND"], "kev")
        self.assertEqual(env["RADIOBOX_KEV_URL"], "http://192.168.1.117:8009")
        self.assertEqual(env["RADIOBOX_KEV_PLAY_AT"], "0.6")
        self.assertEqual(env["RADIOBOX_KEV_ASK_AT"], "0.4")
        self.assertEqual(env["RADIOBOX_KEV_TEMPERATURE"], "2.41")
        self.assertEqual(env["RADIOBOX_KEV_TIMEOUT_MS"], "1000")

    def test_laptop_vms_honour_the_kev_url_override(self):
        env = render_env("laptop_vms", {"RADIOBOX_VM_KEV_URL": "http://10.0.0.5:9009"})
        self.assertEqual(env["RADIOBOX_KEV_URL"], "http://10.0.0.5:9009")

    def test_pi_renders_the_kev_backend_and_settings(self):
        env = render_env("pi")
        self.assertEqual(env["RADIOBOX_RANKER_BACKEND"], "kev")
        self.assertEqual(env["RADIOBOX_KEV_URL"], "http://192.168.1.117:8009")
        self.assertEqual(env["RADIOBOX_KEV_PLAY_AT"], "0.6")
        self.assertEqual(env["RADIOBOX_KEV_ASK_AT"], "0.4")
        self.assertEqual(env["RADIOBOX_KEV_TEMPERATURE"], "2.41")
        self.assertEqual(env["RADIOBOX_KEV_TIMEOUT_MS"], "1000")

    def test_ci_vms_stay_on_gemma_with_no_kev_lines(self):
        env = render_env("ci_vms")
        self.assertEqual(env["RADIOBOX_RANKER_BACKEND"], "gemma")
        for key in KEV_KEYS:
            self.assertNotIn(key, env)


class KevEnvSourceTests(unittest.TestCase):
    """Dependency-free: holds even where the render tests skip."""

    @staticmethod
    def top(name: str, key: str) -> list[str]:
        return re.findall(rf"^{key}: (.+)$", (GROUP_VARS / name).read_text(), re.M)

    def test_backend_defaults_to_gemma_and_the_pi_and_laptop_vms_pick_kev(self):
        self.assertEqual(self.top("all.yml", "radiobox_ranker_backend"), ['"gemma"'])
        self.assertEqual(self.top("laptop_vms.yml", "radiobox_ranker_backend"), ['"kev"'])
        self.assertEqual(self.top("pi.yml", "radiobox_ranker_backend"), ['"kev"'])
        self.assertEqual(self.top("ci_vms.yml", "radiobox_ranker_backend"), [])

    def test_temperature_and_port_have_one_source(self):
        for key in ("radiobox_kev_temperature", "radiobox_kev_port"):
            self.assertEqual(len(self.top("all.yml", key)), 1, key)
            for path in GROUP_VARS.glob("*.yml"):
                if path.name != "all.yml":
                    self.assertEqual(self.top(path.name, key), [], f"{key} in {path.name}")

    def test_kev_lines_render_only_under_the_kev_backend(self):
        text = TEMPLATE.read_text()
        self.assertEqual(text.count("RADIOBOX_RANKER_BACKEND="), 1)
        block = re.search(
            r"\{% if radiobox_ranker_backend \| default\('gemma'\) == 'kev' %\}\n(.*?)\{% endif %\}",
            text,
            re.S,
        )
        self.assertIsNotNone(block, "Kev settings are not guarded by the backend")
        for key in KEV_KEYS:
            self.assertEqual(text.count(f"{key}="), 1, key)
            self.assertIn(f"{key}=", block.group(1))


if __name__ == "__main__":
    unittest.main()
