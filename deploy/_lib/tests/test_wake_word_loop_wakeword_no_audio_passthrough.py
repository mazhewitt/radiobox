"""Run from repo root: python3 -m unittest deploy._lib.tests.test_wake_word_loop_wakeword_no_audio_passthrough

On a guest with no /dev/snd the wakeword Quadlet carries no audio device
passthrough: the only device line in the template is the
`_audio_device_directive` fact, which image_delivery sets to a comment when
/dev/snd/controlC0 is absent, and whose template default is the same comment.
Dependency-free (no pyyaml/jinja2), per deploy/TESTING.md.
"""

from __future__ import annotations

import re
import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import REPO_ROOT

TEMPLATE = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates/radiobox-wakeword.container.j2"
IMAGE_DELIVERY = REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"
OMITTED = "# AddDevice omitted: host exposes no /dev/snd"


class WakewordNeedsNoAudioPassthroughTest(unittest.TestCase):
    # spec: wake-word-loop/fixture-mode-starts-cleanly-on-a-guest-with-no-dev-snd
    def test_wakeword_unit_has_no_device_passthrough_on_a_host_without_dev_snd(self) -> None:
        text = TEMPLATE.read_text()
        # No unconditional device passthrough anywhere in the unit.
        literal = [l for l in text.splitlines() if re.match(r"\s*(AddDevice|Device)\s*=", l)]
        self.assertEqual(literal, [], "wakeword must not hard-require a device")
        # The one device line is the fact, defaulting to the omitted comment.
        self.assertIn(
            "{{ _audio_device_directive | default('" + OMITTED + "') }}", text
        )

        tasks = IMAGE_DELIVERY.read_text()
        fact = re.search(r"_audio_device_directive:\s*\"(.+)\"", tasks)
        self.assertIsNotNone(fact, "image_delivery sets _audio_device_directive")
        expr = fact.group(1)
        # With dev_snd.stat.exists false the fact renders the comment.
        m = re.fullmatch(
            r"\{\{ '([^']*)' if dev_snd\.stat\.exists else '([^']*)' \}\}", expr
        )
        self.assertIsNotNone(m, expr)
        self.assertEqual(m.group(1), "AddDevice=/dev/snd")
        self.assertEqual(m.group(2), OMITTED)
        self.assertIn("path: /dev/snd/controlC0", tasks)


if __name__ == "__main__":
    unittest.main()
