"""The Hue re-key runbook documents the full recovery recipe on its own.

An operator recovering Hue control reads docs/runbooks/hue-rekey.md; it must
name the re-pair, SOPS-update and redeploy steps as concrete commands, not
lean on prior conversation.
"""

import re
import unittest
from pathlib import Path

RUNBOOK = Path(__file__).resolve().parents[2] / "docs" / "runbooks" / "hue-rekey.md"


class HueRekeyRunbookTest(unittest.TestCase):
    def _section(self, text: str, heading: str) -> str:
        match = re.search(rf"^## {re.escape(heading)}\n(.*?)(?=^## |\Z)", text, re.S | re.M)
        self.assertIsNotNone(match, f"runbook has no '## {heading}' section")
        return match.group(1)

    # spec: pi-deployment/recovery-recipe-is-documented
    def test_hue_rekey_runbook_documents_repair_sops_update_and_redeploy(self):
        text = RUNBOOK.read_text()

        manual = self._section(text, "Manual fallback (no `make rotate-hue`)")
        repair = manual.index("make pair-hue")
        sops_key = manual.index("sops set deploy/ansible/inventory/group_vars/pi.sops.yml '[\"hue_app_key\"]'")
        sops_ip = manual.index("sops set deploy/ansible/inventory/group_vars/pi.sops.yml '[\"hue_bridge_ip\"]'")
        redeploy = manual.index("make deploy-pi")
        self.assertLess(repair, sops_key)
        self.assertLess(sops_key, redeploy)
        self.assertLess(repair, sops_ip)
        self.assertLess(sops_ip, redeploy)

        rotate = self._section(text, "Rotate the key")
        self.assertIn("link button", rotate)
        self.assertIn("sops set", rotate)
        self.assertIn("make deploy-pi", rotate)

        recovery = self._section(text, "Recovery: revoked key while running")
        self.assertIn("Rotate", recovery)
        self.assertIn("redeploy", recovery)

        self.assertIsNone(re.search(r"conversation|as discussed|see chat", text, re.I))


if __name__ == "__main__":
    unittest.main()
