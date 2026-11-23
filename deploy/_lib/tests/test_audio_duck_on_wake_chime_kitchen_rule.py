"""Run from repo root: python3 -m unittest deploy._lib.tests.test_audio_duck_on_wake_chime_kitchen_rule

audio-duck-on-wake: the timer chime's dedicated sink is the kitchen speaker.

The satellite plays the chime with `pw-play --media-role=Notification`
(satellite/tests/test_audio_duck_on_wake_chime_sink.py). This pins the other
half: the WirePlumber rule the PipeWire engine ships matches exactly that
role and targets the `kitchen` sink, so the chime rings in the kitchen even
when content plays in the living room. Dependency-free text assertions,
matching the other deploy tests.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

RULES = REPO_ROOT / "pipewire/config/wireplumber/wireplumber.conf.d/10-radiobox.conf"


def _without_comments(text: str) -> str:
    return "\n".join(line.split("#", 1)[0] for line in text.splitlines())


class ChimeKitchenRuleTests(unittest.TestCase):
    # spec: audio-duck-on-wake/chime-fires-while-live-radio-is-playing
    # spec: audio-duck-on-wake/chime-fires-while-content-plays-in-the-living-room
    def test_notification_role_streams_are_pinned_to_the_kitchen_sink(self):
        conf = _without_comments(RULES.read_text())
        node_rules = conf[conf.index("node.rules"):]
        rule = re.search(
            r'matches\s*=\s*\[\s*\{\s*media\.role\s*=\s*"Notification"\s*\}\s*\]\s*'
            r'actions\s*=\s*\{\s*update-props\s*=\s*\{\s*target\.node\s*=\s*"([^"]+)"',
            node_rules,
        )
        self.assertIsNotNone(rule, "no node rule pins media.role=Notification streams")
        self.assertEqual(rule.group(1), "kitchen")


if __name__ == "__main__":
    unittest.main()
