"""Run from repo root: python3 -m unittest deploy._lib.tests.test_resolver_packaging_image_delivery_and_audio_out_env

resolver-packaging: how the canonical deployment automation builds, caches,
loads and configures the resolver image, and how the Containerfile documents
its bundled mpv.

Static checks only (deploy/TESTING.md): no playbook, podman build or jinja2
render runs. Tag stability is exercised for real through
deploy/_lib/source_rev.py against a throwaway git repo with the production
pathspecs read from the role's vars file; everything else is asserted on the
role, inventory and template text.
"""

from __future__ import annotations

import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

from deploy._lib import source_rev


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"
DELIVERY = ANSIBLE / "roles/image_delivery"
ENV_ROLE = ANSIBLE / "roles/env_rendering"
QUADLETS = ANSIBLE / "roles/quadlet_install"
GROUP_ALL = ANSIBLE / "inventory/group_vars/all.yml"
LAPTOP_VMS = ANSIBLE / "inventory/group_vars/laptop_vms.yml"
CONTAINERFILE = REPO_ROOT / "resolver/Containerfile"

LOCAL_ARCHIVE = (
    '"{{ playbook_dir }}/../../.cache/radiobox/images/'
    'radiobox-resolver-{{ resolver_image_tag }}.tar"'
)
GUEST_ARCHIVE = "/var/cache/radiobox/images/radiobox-resolver-{{ resolver_image_tag }}.tar"
IMAGE_REF = "localhost/radiobox-resolver:{{ resolver_image_tag }}"

# mpv minor version each Debian release ships from its own apt archive.
DEBIAN_MPV = {"bookworm": "0.35", "trixie": "0.40"}


def task_blocks(text: str) -> dict[str, str]:
    """Map each top-level `- name:` task to its block text."""
    blocks: dict[str, str] = {}
    for part in re.split(r"^- name: ", text, flags=re.M)[1:]:
        name, _, body = part.partition("\n")
        blocks[name.strip()] = body
    return blocks


def resolver_pathspecs() -> list[str]:
    text = (DELIVERY / "vars/main.yml").read_text()
    block = re.search(r"^  resolver:\n((?:    - .*\n)+)", text, re.M)
    assert block, "resolver entry missing from image_service_paths"
    return re.findall(r'^    - "([^"]+)"', block.group(1), re.M)


def _git(cwd: Path, *argv: str) -> None:
    subprocess.run(["git", *argv], cwd=cwd, check=True, capture_output=True)


def audio_out(pipewire_enabled: bool, control_c0_exists: bool) -> str:
    """Evaluate env_rendering's `_radiobox_audio_out` set_fact for host facts."""
    tasks = task_blocks((ENV_ROLE / "tasks/main.yml").read_text())
    stat = tasks["Detect audio backend for rendered service envs"]
    path = re.search(r"path:\s*(\S+)", stat).group(1)
    register = re.search(r"register:\s*(\S+)", stat).group(1)
    fact = tasks["Set rendered audio output mode"]
    expr = re.search(r"_radiobox_audio_out:\s*>-\s*\{\{(.*?)\}\}", fact, re.S).group(1)
    py = " ".join(expr.split()).replace("| default(false) | bool", "")
    assert "|" not in py, f"unhandled jinja filter in {expr!r}"
    facts = {
        "pipewire_enabled": pipewire_enabled,
        register: SimpleNamespace(
            stat=SimpleNamespace(exists=control_c0_exists and path == "/dev/snd/controlC0")
        ),
    }
    return eval(py, {"__builtins__": {}}, facts)  # noqa: S307 - repo-owned expr


def rendered_resolver_env_line(mode: str) -> tuple[str, str, str]:
    """(destination, RADIOBOX_AUDIO_OUT line) as the role renders resolver.env."""
    render = task_blocks((ENV_ROLE / "tasks/main.yml").read_text())["Render resolver env file"]
    src = re.search(r"src:\s*(\S+)", render).group(1)
    dest = re.search(r'dest:\s*"([^"]+)"', render).group(1)
    env_dir = re.search(r'^radiobox_env_dir:\s*"(\S+)"', GROUP_ALL.read_text(), re.M).group(1)
    template = (ENV_ROLE / "templates" / src).read_text()
    lines = [l for l in template.splitlines() if l.startswith("RADIOBOX_AUDIO_OUT=")]
    assert len(lines) == 1, lines
    line = re.sub(r"\{\{\s*_radiobox_audio_out\s*\}\}", mode, lines[0])
    return dest.replace("{{ radiobox_env_dir }}", env_dir), line, render


class ResolverImageBuildAndCacheTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        _git(self.tmp, "init", "-q")
        _git(self.tmp, "config", "user.email", "t@example.invalid")
        _git(self.tmp, "config", "user.name", "t")

    def _commit(self, rel: str, text: str) -> str:
        path = self.tmp / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        _git(self.tmp, "add", "-A")
        _git(self.tmp, "commit", "-q", "-m", rel)
        out = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"], cwd=self.tmp,
            check=True, capture_output=True, text=True,
        )
        return out.stdout.strip()

    def _rev(self) -> dict:
        return source_rev.resolve(self.tmp, {"resolver": resolver_pathspecs()})["services"]["resolver"]

    # spec: resolver-packaging/image-build-is-skipped-if-the-tagged-image-archive-already-exists-locally
    def test_unchanged_resolver_inputs_skip_build_and_export_and_report_reused(self):
        # WHEN re-run with no resolver source change: commits elsewhere
        # (including resolver/chromium/) keep the same clean rev, so the tag
        # resolves to the same debian-trixie-<rev>.
        self._commit("resolver/src/index.ts", "a\n")
        first = self._rev()
        self._commit("resolver/chromium/Containerfile", "FROM x\n")
        self._commit("crates/main.rs", "fn main() {}\n")
        self.assertEqual(first, self._rev())
        self.assertFalse(first["dirty"])
        self.assertRegex(
            GROUP_ALL.read_text(),
            r'(?m)^resolver_image_tag: "debian-trixie-\{\{ resolver_source_rev \}\}"$',
        )
        tasks_text = (DELIVERY / "tasks/main.yml").read_text()
        rev_line = re.search(r"(?m)^\s*resolver_source_rev:.*$", tasks_text).group(0)
        self.assertIn("_service_rev_map['resolver'].commit", rev_line)

        # THEN build and export are skipped by creates: on the cached archive,
        # and podman build has no other resolver invocation.
        tasks = task_blocks(tasks_text)
        build = tasks["Build resolver image (arm64)"]
        save = tasks["Export resolver image archive"]
        self.assertIn(f'-t "{IMAGE_REF}"', build)
        for block in (build, save):
            self.assertRegex(block, rf"(?m)^\s+creates: {re.escape(LOCAL_ARCHIVE)}\s*$")
            self.assertRegex(block, r"(?m)^\s+delegate_to: localhost\s*$")
        builders = [n for n, b in tasks.items() if "podman build" in b and "resolver/Containerfile" in b]
        self.assertEqual(builders, ["Build resolver image (arm64)"])

        # AND the summary reports `resolver tag=<tag> action=reused` when the
        # guest already holds the archive (checksum copy unchanged).
        copy = tasks["Copy resolver image archive to target (skipped if unchanged)"]
        self.assertIn("ansible.builtin.copy:", copy)
        registers = re.findall(r"(?m)^\s*register:\s*(\S+)\s*$", copy)
        self.assertEqual(len(registers), 1, copy)
        summary = " ".join(tasks["Image delivery summary"].split())
        self.assertIn(
            "resolver tag={{ resolver_image_tag }} "
            f"action={{{{ 'built' if {registers[0]}.changed else 'reused' }}}}",
            summary,
        )

        # AND the guest still ends up with the image: the copy is not gated
        # on the build, and the load runs from the guest archive path.
        self.assertNotIn("when:", copy)
        self.assertIn(f"src: {LOCAL_ARCHIVE}", copy)
        self.assertIn(f'dest: "{GUEST_ARCHIVE}"', copy)
        self.assertIn('notify: "load resolver image"', copy)
        handlers = task_blocks((DELIVERY / "handlers/main.yml").read_text())
        self.assertIn(f"podman load -i {GUEST_ARCHIVE}", handlers["load resolver image"])


class ResolverAudioOutEnvOnDevVmTests(unittest.TestCase):
    # spec: resolver-packaging/provisioner-writes-the-audio-out-env-on-the-dev-vm
    def test_dev_vm_resolver_env_is_pipewire_and_restart_picks_it_up(self):
        # WHEN deploying to the Fusion dev VM (laptop_vms, pipewire_enabled: true)
        self.assertRegex(LAPTOP_VMS.read_text(), r"(?m)^pipewire_enabled: true\s*$")
        mode = audio_out(pipewire_enabled=True, control_c0_exists=False)
        # Guard the evaluator: the value comes from pipewire_enabled.
        self.assertEqual(audio_out(pipewire_enabled=False, control_c0_exists=False), "null")

        # THEN /etc/radiobox/resolver.env contains RADIOBOX_AUDIO_OUT=pipewire
        dest, line, render = rendered_resolver_env_line(mode)
        self.assertEqual(dest, "/etc/radiobox/resolver.env")
        self.assertEqual(line, "RADIOBOX_AUDIO_OUT=pipewire")

        # AND a restart picks it up without a rebuild: the env file is read
        # at container start via EnvironmentFile=, a change notifies the
        # resolver restart, and the image tag does not depend on it.
        self.assertIn('notify: "restart resolver"', render)
        quadlet = (QUADLETS / "templates/radiobox-resolver.container.j2").read_text()
        self.assertRegex(quadlet, r"(?m)^EnvironmentFile=/etc/radiobox/resolver\.env\s*$")
        handlers = task_blocks((DELIVERY / "handlers/main.yml").read_text())
        self.assertIn("name: radiobox-resolver", handlers["restart resolver"])
        self.assertIn("state: restarted", handlers["restart resolver"])
        self.assertFalse(any(p.startswith("deploy/") for p in resolver_pathspecs()))
        tag = re.search(r"(?m)^resolver_image_tag:.*$", GROUP_ALL.read_text()).group(0)
        self.assertNotIn("audio", tag)


class BundledMpvVersionDocumentedTests(unittest.TestCase):
    # spec: resolver-packaging/bundled-mpv-version-is-documented
    def test_containerfile_header_records_mpv_version_matching_runtime_base(self):
        text = CONTAINERFILE.read_text()
        header = []
        for raw in text.splitlines():
            if not raw.startswith("#"):
                break
            header.append(raw)
        # THEN the leading comment block records the bundled mpv version and source
        documented = [m for m in (re.search(r"mpv (\d+\.\d+)\.x \(Debian (\w+), apt\)", l) for l in header) if m]
        self.assertEqual(len(documented), 1, header)
        version, codename = documented[0].groups()

        # AND it matches the distribution base the runtime stage is built FROM
        runtime_from = [l for l in text.splitlines() if re.match(r"FROM .* AS runtime\s*$", l)]
        self.assertEqual(len(runtime_from), 1)
        self.assertRegex(runtime_from[0], rf"[:-]{codename}\b")
        self.assertEqual(DEBIAN_MPV[codename], version)
        self.assertRegex(text, r"apt-get install -y [^\n]*\bmpv\b")


if __name__ == "__main__":
    unittest.main()
