"""Run from repo root: python3 -m unittest deploy._lib.tests.test_shelly_credentials_env

.scratch/shelly-basic-auth/01: the orchestrator env carries the Shelly Gen1
Basic-auth login from SOPS `shelly_username` / `shelly_password`, and renders
nothing when either is absent/empty so a deploy without the secret never fails.
"""

from __future__ import annotations

import unittest
from pathlib import Path

try:  # not in the repo's bare python3; present in Ansible's interpreter
    import jinja2
except ImportError:  # pragma: no cover
    jinja2 = None


REPO_ROOT = Path(__file__).resolve().parents[3]
TEMPLATE = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2"

GUARD = "{% if shelly_username | default('') and shelly_password | default('') %}\n"
USER_LINE = "RADIOBOX_SHELLY_USERNAME={{ shelly_username }}\n"
PASS_LINE = "RADIOBOX_SHELLY_PASSWORD={{ shelly_password }}\n"


class ShellyCredentialsTemplateTests(unittest.TestCase):
    def test_both_lines_sit_inside_the_guard(self):
        text = TEMPLATE.read_text()
        start = text.index(GUARD)
        end = text.index("{% endif %}", start)
        block = text[start:end]
        self.assertIn(USER_LINE, block)
        self.assertIn(PASS_LINE, block)
        # Nowhere outside the guard either.
        self.assertEqual(text.count("RADIOBOX_SHELLY_USERNAME="), 1)
        self.assertEqual(text.count("RADIOBOX_SHELLY_PASSWORD="), 1)

    @unittest.skipIf(jinja2 is None, "jinja2 not installed in this interpreter")
    def test_render_emits_vars_only_when_both_defined_and_non_empty(self):
        env = jinja2.Environment(
            trim_blocks=True, undefined=jinja2.StrictUndefined
        )
        text = TEMPLATE.read_text()
        start = text.index(GUARD)
        end = text.index("{% endif %}", start) + len("{% endif %}\n")
        tpl = env.from_string(text[start:end])

        self.assertEqual(
            tpl.render(shelly_username="admin", shelly_password="s3cret"),
            "RADIOBOX_SHELLY_USERNAME=admin\nRADIOBOX_SHELLY_PASSWORD=s3cret\n",
        )
        for vars_ in (
            {},
            {"shelly_username": "admin"},
            {"shelly_password": "s3cret"},
            {"shelly_username": "", "shelly_password": ""},
            {"shelly_username": "admin", "shelly_password": ""},
        ):
            with self.subTest(vars_=vars_):
                self.assertEqual(tpl.render(**vars_), "")


if __name__ == "__main__":
    unittest.main()
