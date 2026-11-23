"""Run from repo root: python3 -m unittest deploy._lib.tests.test_pi_deployment_rotate_hue_key

`make rotate-hue` re-pairs the Hue bridge, mints a new app_key, and — after
the operator confirms — `sops set`s it into the SOPS-encrypted inventory
entry, which the next deploy renders onto the Pi. The pairing tool, sops and
cargo are stubbed as exported bash functions (no bridge, no age key, no
fresh executables for macOS to stall on); jq is the real one.
"""

from __future__ import annotations

import configparser
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT = REPO_ROOT / "deploy/scripts/rotate-hue.sh"
MAKEFILE = REPO_ROOT / "Makefile"
ANSIBLE_CFG = REPO_ROOT / "deploy/ansible/ansible.cfg"
ENV_TASKS = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
UPDATE_PLAYBOOK = REPO_ROOT / "deploy/ansible/update.yml"
HOSTS = REPO_ROOT / "deploy/ansible/inventory/hosts.yml"
PI_SOPS = REPO_ROOT / "deploy/ansible/inventory/group_vars/pi.sops.yml"

NEW_KEY = "newly-minted-app-key-abc123"
NEW_IP = "192.168.1.42"

# cargo stands in for `cargo run ... radiobox-hue-pair -- --out <file>`: it
# records its argv and writes the key file the real pairing tool would.
STUBS = r"""
cargo() {
  printf '%s\n' "$*" >> "$STUB_LOG/cargo.log"
  local out=""
  while [ $# -gt 0 ]; do
    if [ "$1" = "--out" ]; then out="$2"; fi
    shift
  done
  printf '{"app_key":"%s","bridge_ip":"%s"}\n' "$STUB_KEY" "$STUB_IP" > "$out"
}
sops() {
  printf '%s\n' "$*" >> "$STUB_LOG/sops.log"
}
export -f cargo sops
exec bash "$ROTATE_SCRIPT"
"""


class RotateHueScriptTests(unittest.TestCase):
    def setUp(self):
        if shutil.which("jq") is None:
            self.skipTest("jq not on PATH")
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        sops_dir = self.tmp / "deploy/ansible/inventory/group_vars"
        sops_dir.mkdir(parents=True)
        (sops_dir / "pi.sops.yml").write_text("hue_app_key: ENC[old]\n")
        self.log = self.tmp / "log"
        self.log.mkdir()

    def _run(self, answer: str) -> subprocess.CompletedProcess:
        env = {
            "PATH": "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin",
            "HOME": str(self.tmp),
            "STUB_LOG": str(self.log),
            "STUB_KEY": NEW_KEY,
            "STUB_IP": NEW_IP,
            "ROTATE_SCRIPT": str(SCRIPT),
        }
        return subprocess.run(
            ["bash", "-c", STUBS],
            cwd=self.tmp,
            env=env,
            input=answer + "\n",
            capture_output=True,
            text=True,
            timeout=60,
        )

    def _sops_calls(self) -> list[str]:
        f = self.log / "sops.log"
        return f.read_text().splitlines() if f.exists() else []

    # spec: pi-deployment/operator-rotates-the-hue-key-after-a-bridge-reset
    def test_rotate_hue_confirmed_writes_new_key_into_sops_inventory(self):
        proc = self._run("y")
        self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
        # the pairing tool ran and minted the key
        cargo = (self.log / "cargo.log").read_text()
        self.assertIn("radiobox-hue-pair", cargo)
        self.assertIn("--out", cargo)
        # the minted key is shown for confirmation (read -p prints no prompt
        # without a tty; the declined test proves the gate)
        self.assertIn(f"Minted app_key for bridge {NEW_IP}", proc.stdout)
        # the SOPS-encrypted inventory entry got the new key and bridge IP
        sops_file = "deploy/ansible/inventory/group_vars/pi.sops.yml"
        self.assertEqual(
            self._sops_calls(),
            [
                f'set {sops_file} ["hue_app_key"] "{NEW_KEY}"',
                f'set {sops_file} ["hue_bridge_ip"] "{NEW_IP}"',
            ],
        )

    # spec: pi-deployment/operator-rotates-the-hue-key-after-a-bridge-reset
    def test_rotate_hue_declined_leaves_sops_inventory_unchanged(self):
        proc = self._run("n")
        self.assertEqual(proc.returncode, 0, proc.stderr + proc.stdout)
        self.assertTrue((self.log / "cargo.log").exists())
        self.assertEqual(self._sops_calls(), [])
        self.assertIn("aborted", proc.stdout)

    # spec: pi-deployment/operator-rotates-the-hue-key-after-a-bridge-reset
    def test_make_rotate_hue_runs_the_script(self):
        text = MAKEFILE.read_text()
        start = text.index("\nrotate-hue:")
        recipe = text[start:].split("\n\n", 1)[0]
        self.assertIn("bash deploy/scripts/rotate-hue.sh", recipe)


class NextDeployProvisionsHueKeyTests(unittest.TestCase):
    @staticmethod
    def _recipe(target: str) -> str:
        text = MAKEFILE.read_text()
        start = text.index(f"\n{target}:")
        return text[start:].split("\n\n", 1)[0]

    # spec: pi-deployment/operator-rotates-the-hue-key-after-a-bridge-reset
    def test_pi_deploy_renders_sops_hue_key_to_the_app_key_file(self):
        # the script's default target is the inventory the Pi's group loads
        self.assertIn("pi:", HOSTS.read_text())
        self.assertIn("radiobox-pi:", HOSTS.read_text())
        self.assertIn('GROUP="${HUE_SOPS_GROUP:-pi}"', SCRIPT.read_text())
        self.assertIn("hue_app_key: ENC[", PI_SOPS.read_text())
        # ansible decrypts group_vars/pi.sops.yml at load time; without the
        # sops vars plugin hue_app_key is undefined and the task below skips
        cfg = configparser.ConfigParser(interpolation=None)
        cfg.read(ANSIBLE_CFG)
        plugins = [
            p.strip() for p in cfg["defaults"]["vars_plugins_enabled"].split(",")
        ]
        self.assertIn("host_group_vars", plugins)
        self.assertIn("community.sops.sops", plugins)
        # `make update-pi` aims the deploy playbook at the Pi group
        update = UPDATE_PLAYBOOK.read_text()
        self.assertIn("hosts: \"{{ target | default('laptop_vms') }}\"", update)
        recipe = self._recipe("update-pi")
        self.assertIn("ansible-playbook update.yml", recipe)
        self.assertIn("-e target=pi", recipe)
        self.assertIn("--limit pi", recipe)
        # the deploy playbook runs env_rendering on the target hosts
        self.assertRegex(update, r"(?m)^\s*- role: env_rendering\s*$")
        # env_rendering copies the SOPS values into the on-Pi app_key file
        tasks = ENV_TASKS.read_text()
        start = tasks.index("- name: Provision Hue app_key from SOPS")
        task = tasks[start:].split("\n\n", 1)[0]
        self.assertIn("hue/hue-app-key.json", task)
        self.assertIn("'app_key': hue_app_key", task)
        self.assertIn("'bridge_ip': hue_bridge_ip", task)
        self.assertIn('mode: "0640"', task)
        self.assertIn("hue_app_key is defined", task)


if __name__ == "__main__":
    unittest.main()
