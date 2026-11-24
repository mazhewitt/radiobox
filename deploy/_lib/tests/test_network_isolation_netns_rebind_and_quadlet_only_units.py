"""Run from repo root: python3 -m unittest deploy._lib.tests.test_network_isolation_netns_rebind_and_quadlet_only_units

Offline guards for two network-isolation behaviours:

- after a gluetun restart, radiobox-bbc-netns.service re-binds /var/run/netns/bbc
  to the new container's namespace before it reports active. The bind helper is
  cut out of the gluetun_netns role and run under bash with podman / stat / ip /
  umount stubbed and /proc and /var/run/netns redirected into a temp dir.
- gluetun and bbc-chromium are defined only by Quadlet sources (textual, nothing
  offline runs a playbook, see deploy/TESTING.md).
"""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"
TEMPLATES = ANSIBLE / "roles/quadlet_install/templates"
QUADLET_TASKS = ANSIBLE / "roles/quadlet_install/tasks/main.yml"
NETNS_TASKS = ANSIBLE / "roles/gluetun_netns/tasks/main.yml"
GLUETUN_QUADLET = TEMPLATES / "radiobox-gluetun.container.j2"

NEW_PID = "4242"
NEW_INODE = "4026532999"
STALE_INODE = "4026530111"


def copy_task_content(dest_suffix: str) -> str:
    """The dedented `content: |` block of the copy task whose dest ends with dest_suffix."""
    parts = re.split(r"(?m)^- name: ", NETNS_TASKS.read_text())[1:]
    for part in parts:
        if re.search(r"(?m)^\s+dest: .*" + re.escape(dest_suffix) + r"\"?\s*$", part):
            lines = part.split("\n")
            start = next(i for i, l in enumerate(lines) if l.strip() == "content: |") + 1
            body = []
            for line in lines[start:]:
                if line.strip() and not line.startswith("      "):
                    break
                body.append(line[6:])
            return "\n".join(body)
    raise AssertionError(f"no copy task with dest ending {dest_suffix}")


def unit_directives(text: str) -> list[str]:
    return [l.strip() for l in text.splitlines() if l.strip() and not l.strip().startswith("#")]


STUBS = {
    "podman": f'#!/bin/bash\n[ "$1" = inspect ] && echo "$GLUETUN_PID"\n',
    # stat -Lc '%i' <path>: the stub "inode" of a path is the file's content.
    "stat": '#!/bin/bash\nf="${@: -1}"\n[ -f "$f" ] || exit 1\ncat "$f"\n',
    # ip netns attach bbc <pid>: bind the netns file to that pid's namespace.
    "ip": '#!/bin/bash\n[ "$1 $2 $3" = "netns attach bbc" ] || exit 1\n'
          '[ "$ATTACH_WORKS" = 1 ] || exit 1\n'
          'cat "$FAKE_PROC/$4/ns/net" > "$FAKE_NETNS/bbc"\n',
    "umount": "#!/bin/bash\nexit 0\n",
    "sleep": "#!/bin/bash\nexit 0\n",
}


class BindMountSurvivesGluetunRestartTests(unittest.TestCase):
    def run_helper(self, attach_works: bool) -> tuple[subprocess.CompletedProcess, Path]:
        tmp = Path(tempfile.mkdtemp())
        proc = tmp / "proc"
        netns = tmp / "netns"
        bindir = tmp / "bin"
        (proc / NEW_PID / "ns").mkdir(parents=True)
        (proc / NEW_PID / "ns" / "net").write_text(NEW_INODE + "\n")
        netns.mkdir()
        # The old gluetun container's namespace is still bound before the restart.
        (netns / "bbc").write_text(STALE_INODE + "\n")
        bindir.mkdir()
        for name, body in STUBS.items():
            (bindir / name).write_text(body)
            (bindir / name).chmod(0o755)

        script = copy_task_content("/bind-bbc-netns.sh")
        script = script.replace("{% raw %}", "").replace("{% endraw %}", "")
        script = script.replace("/proc/", f"{proc}/").replace("/var/run/netns", str(netns))
        path = tmp / "bind-bbc-netns.sh"
        path.write_text(script)

        env = dict(os.environ)
        env.update(
            PATH=f"{bindir}:{env['PATH']}",
            GLUETUN_PID=NEW_PID,
            FAKE_PROC=str(proc),
            FAKE_NETNS=str(netns),
            ATTACH_WORKS="1" if attach_works else "0",
        )
        result = subprocess.run(["bash", str(path)], env=env, capture_output=True, text=True, timeout=60)
        return result, netns / "bbc"

    # spec: network-isolation/bind-mount-survives-a-gluetun-container-restart
    def test_gluetun_restart_starts_netns_unit_without_blocking_and_it_is_active_only_once_rebound_to_new_namespace(self):
        # Once gluetun is up its ExecStartPost queues radiobox-bbc-netns.service with --no-block.
        posts = [d for d in unit_directives(GLUETUN_QUADLET.read_text()) if d.startswith("ExecStartPost=")]
        starters = [d for d in posts if "systemctl start" in d and "radiobox-bbc-netns.service" in d]
        self.assertEqual(len(starters), 1, posts)
        self.assertIn("--no-block", starters[0].split())

        # The netns unit is a oneshot whose ExecStart is the bind helper, so it reports
        # active only after the helper has exited 0; it is ordered after gluetun.
        unit = unit_directives(copy_task_content("/etc/systemd/system/radiobox-bbc-netns.service"))
        self.assertIn("Type=oneshot", unit)
        self.assertIn("RemainAfterExit=yes", unit)
        self.assertIn("After=radiobox-gluetun.service", unit)
        # BindsTo/PartOf stop the oneshot when gluetun stops, so after a restart the
        # --no-block start really re-runs the helper instead of finding it still active.
        self.assertIn("BindsTo=radiobox-gluetun.service", unit)
        self.assertIn("PartOf=radiobox-gluetun.service", unit)
        self.assertIn("ExecStart={{ bbc_netns_helper_dir }}/bind-bbc-netns.sh", unit)
        self.assertIn(
            'dest: "{{ bbc_netns_helper_dir }}/bind-bbc-netns.sh"', NETNS_TASKS.read_text()
        )

        # The helper re-binds the stale netns to the new container and exits 0 only
        # when the bind's inode matches /proc/<podman inspect pid>/ns/net.
        result, bbc = self.run_helper(attach_works=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(bbc.read_text().strip(), NEW_INODE)

        # If the rebind never takes, the helper fails, so the unit never reports active.
        result, bbc = self.run_helper(attach_works=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("did not rebind", result.stderr)


class OnlyQuadletSourcesDefineBbcServicesTests(unittest.TestCase):
    def ansible_text(self) -> dict[Path, str]:
        return {
            p: p.read_text()
            for p in ANSIBLE.rglob("*")
            if p.is_file() and p.suffix in (".yml", ".yaml", ".j2")
        }

    # spec: network-isolation/only-quadlet-sources-define-the-gluetun-and-bbc-chromium-services
    def test_gluetun_and_bbc_chromium_installed_only_as_quadlets_with_no_vm_service_and_no_legacy_cleanup(self):
        install = QUADLET_TASKS.read_text()
        for unit in ("radiobox-gluetun", "radiobox-bbc-chromium"):
            with self.subTest(unit=unit):
                self.assertTrue((TEMPLATES / f"{unit}.container.j2").is_file())
                self.assertIn(f'dest: "{{{{ quadlet_dest_dir }}}}/{unit}.container"', install)

        hand_authored = re.compile(
            r"/etc/systemd/system/(radiobox-gluetun|radiobox-bbc-chromium)\.service"
        )
        for path, text in self.ansible_text().items():
            with self.subTest(path=str(path.relative_to(REPO_ROOT))):
                # No task writes, or removes, a hand-authored unit for either service:
                # the pre-Quadlet migration cleanup is retired.
                self.assertIsNone(hand_authored.search(text))
                self.assertNotIn("radiobox-vm-service", text)

        self.assertEqual(list(TEMPLATES.glob("radiobox-vm-service*")), [])


if __name__ == "__main__":
    unittest.main()
