"""Run from repo root: python3 -m unittest deploy._lib.tests.test_pi_deployment_image_delivery_and_env_wiring

Static wiring proofs for pi-deployment scenarios that are otherwise only
observed during a live deploy: the uncached deploy epoch behind the dirty
suffix, the end-of-deploy summary block, the tarball-prune handler chain, the
pipewire_enabled=false teardown and the per-host shopping-list JID render.

Dependency-free text assertions (the gate's bare python3 has neither PyYAML
nor jinja2), matching the other deploy tests. No playbook is run.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ROLES = REPO_ROOT / "deploy/ansible/roles"
INVENTORY = REPO_ROOT / "deploy/ansible/inventory"
IMAGE_TASKS = ROLES / "image_delivery/tasks/main.yml"
IMAGE_HANDLERS = ROLES / "image_delivery/handlers/main.yml"
QUADLET_TASKS = ROLES / "quadlet_install/tasks/main.yml"
ORCH_ENV = ROLES / "env_rendering/templates/orchestrator.env.j2"
ENV_TASKS = ROLES / "env_rendering/tasks/main.yml"
GROUP_ALL = INVENTORY / "group_vars/all.yml"
PI_HOST_VARS = INVENTORY / "host_vars/radiobox-pi.yml"
VM_HOST_VARS = INVENTORY / "host_vars/radiobox-vm.yml"

SERVICES = [
    "chromium",
    "resolver",
    "orchestrator",
    "piper",
    "wakeword",
    "pipewire",
    "airplay",
    "whatsapp",
]


def task_blocks(text: str) -> dict[str, str]:
    """Map each top-level `- name:` task to its block text."""
    blocks: dict[str, str] = {}
    parts = re.split(r"^- name: ", text, flags=re.M)
    for part in parts[1:]:
        name, _, body = part.partition("\n")
        blocks[name.strip()] = body
    return blocks


def strip_comments(text: str) -> str:
    return "\n".join(
        line for line in text.splitlines() if not line.lstrip().startswith("#")
    )


class DeployEpochTests(unittest.TestCase):
    # spec: pi-deployment/cached-ansible-date-time-epoch-does-not-stale-the-dirty-tag
    def test_dirty_suffix_epoch_comes_from_a_fresh_pipe_lookup_not_cached_facts(self):
        text = IMAGE_TASKS.read_text()
        code = strip_comments(text)
        # The cached fact must never feed the tag.
        self.assertNotIn("ansible_date_time", code)
        epoch_task = task_blocks(text)[
            "Compute deploy epoch (uncached; used for per-service dirty suffix)"
        ]
        self.assertIn("_radiobox_deploy_epoch: \"{{ lookup('pipe', 'date +%s') }}\"", epoch_task)
        # Every per-service dirty suffix is built from that epoch.
        for service in SERVICES:
            if service == "whatsapp":
                line = re.search(r"^\s*whatsapp_dirty_suffix:.*$", code, re.M)
            else:
                line = re.search(rf"^\s*{service}_source_rev:.*$", code, re.M)
            self.assertIsNotNone(line, service)
            self.assertIn("'-dirty-' ~ _radiobox_deploy_epoch", line.group(0), service)

    # spec: pi-deployment/cached-ansible-date-time-epoch-does-not-stale-the-dirty-tag
    def test_each_image_tag_embeds_its_rev_and_keys_its_build_and_save_creates_guards(self):
        group_all = GROUP_ALL.read_text()
        creates = re.findall(r"(?m)^\s*creates: (.*)$", strip_comments(IMAGE_TASKS.read_text()))
        accounted = 0
        for service in SERVICES:
            # The tag carries the epoch-bearing rev, so a new epoch is a new tag.
            tag = re.search(rf'(?m)^{service}_image_tag: "(.*)"$', group_all)
            self.assertIsNotNone(tag, service)
            rev = "whatsapp_dirty_suffix" if service == "whatsapp" else f"{service}_source_rev"
            self.assertIn(f"{{{{ {rev}", tag.group(1), service)
            # Both the build and the save guard key on that tag, so a new tag
            # misses the prior tarball and the new source is built and shipped.
            name = "bbc-chromium" if service == "chromium" else service
            guards = [c for c in creates if f"/radiobox-{name}-" in c]
            self.assertEqual(len(guards), 2, service)
            for guard in guards:
                self.assertIn(f"radiobox-{name}-{{{{ {service}_image_tag }}}}.tar", guard, service)
            accounted += len(guards)
        self.assertEqual(accounted, len(creates))


class DeploySummaryTests(unittest.TestCase):
    # spec: pi-deployment/end-of-deploy-summary-lists-each-service-s-action
    def test_summary_is_one_block_with_a_tag_and_action_line_per_service(self):
        block = task_blocks(IMAGE_TASKS.read_text())["Image delivery summary"]
        self.assertIn("ansible.builtin.debug:", block)
        self.assertIn("run_once: true", block)
        lines = [l.strip() for l in block.splitlines() if re.match(r"^\s+[a-z]+\s+tag=", l)]
        self.assertEqual([l.split()[0] for l in lines], [
            "chromium", "resolver", "orchestrator", "piper",
            "wakeword", "pipewire", "airplay", "whatsapp",
        ])
        for line in lines:
            service = line.split()[0]
            self.assertRegex(
                line,
                rf"^{service}\s+tag=\{{\{{ {service}_image_tag \}}\}}\s+action=\{{\{{.*\}}\}}$",
            )
            action = line.split("action=", 1)[1]
            self.assertIn("'built' if", action)
            self.assertIn("else 'reused'", action)
            self.assertIn(f"_copy_{service}.changed", action)


class TarballPruneHandlerTests(unittest.TestCase):
    def setUp(self):
        self.text = IMAGE_HANDLERS.read_text()
        self.blocks = task_blocks(self.text)

    # spec: pi-deployment/first-deploy-after-the-change-drains-the-backlog
    def test_cache_keep_bound_is_two(self):
        self.assertRegex(GROUP_ALL.read_text(), r"(?m)^radiobox_image_cache_keep: 2$")

    # spec: pi-deployment/first-deploy-after-the-change-drains-the-backlog
    def test_each_load_handler_notifies_its_tarball_prune(self):
        for service in SERVICES:
            load = self.blocks[f"load {service} image"]
            self.assertIn(f'- "prune {service} tarballs"', load, service)

    # spec: pi-deployment/first-deploy-after-the-change-drains-the-backlog
    def test_each_service_prune_keeps_newest_n_logs_and_deletes_the_rest(self):
        pattern = "radiobox-bbc-chromium-*.tar"
        for service in SERVICES:
            listen = f'listen: "prune {service} tarballs"'
            enum = self.blocks[f"{service} tarballs — enumerate"]
            decide = self.blocks[f"{service} tarballs — decide"]
            log = self.blocks[f"{service} tarballs — log kept/removed"]
            delete = self.blocks[f"{service} tarballs — delete old"]
            for block in (enum, decide, log, delete):
                self.assertIn(listen, block, service)
            glob = pattern if service == "chromium" else f"radiobox-{service}-*.tar"
            self.assertIn(f'patterns: "{glob}"', enum)
            self.assertIn("paths: /var/cache/radiobox/images", enum)
            self.assertIn(
                f"_{service}_keep: \"{{{{ (_{service}_tarballs.files | sort(attribute='mtime', reverse=true))[:radiobox_image_cache_keep | int]",
                decide,
            )
            self.assertIn(
                f"_{service}_remove: \"{{{{ (_{service}_tarballs.files | sort(attribute='mtime', reverse=true))[radiobox_image_cache_keep | int:]",
                decide,
            )
            self.assertIn(f'msg: "{service} — kept: {{{{ _{service}_keep', log)
            self.assertIn(f"removed: {{{{ _{service}_remove", log)
            self.assertIn("state: absent", delete)
            self.assertIn(f'loop: "{{{{ _{service}_remove }}}}"', delete)


class PipewireDisabledTeardownTests(unittest.TestCase):
    # spec: pi-deployment/pipewire-container-conditional-out-on-the-utm-vm-by-default
    def test_disabled_host_stops_resets_and_removes_pipewire_units(self):
        blocks = task_blocks(QUADLET_TASKS.read_text())
        gate = "when: not (pipewire_enabled | default(false) | bool)"
        stop = blocks["Stop PipeWire + AirPlay services when disabled"]
        reset = blocks["Clear stale PipeWire + AirPlay failed state when disabled"]
        remove = blocks["Remove PipeWire + AirPlay Quadlet units when disabled"]
        for block in (stop, reset, remove):
            self.assertIn(gate, block)
        self.assertIn('"systemctl stop {{ item }}.service"', stop)
        self.assertIn("systemctl reset-failed {{ item }}.service", reset)
        for block in (stop, reset):
            self.assertIn("- radiobox-pipewire\n", block)
            self.assertIn("- radiobox-airplay\n", block)
        self.assertIn('path: "{{ quadlet_dest_dir }}/{{ item }}"', remove)
        self.assertIn("state: absent", remove)
        self.assertIn("- radiobox-pipewire.container", remove)
        self.assertIn("- radiobox-airplay.container", remove)
        self.assertIn("- reload systemd", remove)

    # spec: pi-deployment/pipewire-container-conditional-out-on-the-utm-vm-by-default
    def test_pipewire_defaults_off(self):
        self.assertRegex(GROUP_ALL.read_text(), r"(?m)^pipewire_enabled: false$")


def host_var(path: Path, name: str) -> str:
    match = re.search(rf'(?m)^{name}: "([^"]+)"$', path.read_text())
    assert match, f"{name} not in {path}"
    return match.group(1)


class ShoppingListJidRenderTests(unittest.TestCase):
    VAR = "radiobox_shopping_list_group_jid"
    LINE_RE = re.compile(
        r"(?m)^RADIOBOX_SHOPPING_LIST_GROUP_JID=\{\{ radiobox_shopping_list_group_jid \| default\(''\) \}\}$"
    )

    def render(self, host_vars: Path) -> str:
        """Render the orchestrator env's JID line the way Jinja would."""
        template = ORCH_ENV.read_text()
        self.assertEqual(len(self.LINE_RE.findall(template)), 1)
        value = host_var(host_vars, self.VAR)
        return self.LINE_RE.sub(f"RADIOBOX_SHOPPING_LIST_GROUP_JID={value}", template)

    # spec: pi-deployment/per-host-jid-values-are-rendered-into-the-orchestrator-env-file
    def test_each_host_renders_its_own_jid_and_not_the_other(self):
        template = ORCH_ENV.read_text()
        # No hostname branch can swap the value between hosts.
        self.assertNotIn("inventory_hostname", template)
        pi_jid = host_var(PI_HOST_VARS, self.VAR)
        vm_jid = host_var(VM_HOST_VARS, self.VAR)
        self.assertNotEqual(pi_jid, vm_jid)
        pi_env = self.render(PI_HOST_VARS)
        vm_env = self.render(VM_HOST_VARS)
        self.assertIn(f"\nRADIOBOX_SHOPPING_LIST_GROUP_JID={pi_jid}\n", pi_env)
        self.assertIn(f"\nRADIOBOX_SHOPPING_LIST_GROUP_JID={vm_jid}\n", vm_env)
        self.assertNotIn(vm_jid, pi_env)
        self.assertNotIn(pi_jid, vm_env)

    # spec: pi-deployment/per-host-jid-values-are-rendered-into-the-orchestrator-env-file
    def test_orchestrator_env_template_renders_to_etc_radiobox_orchestrator_env(self):
        self.assertRegex(GROUP_ALL.read_text(), r'(?m)^radiobox_env_dir: "/etc/radiobox"$')
        render = task_blocks(ENV_TASKS.read_text())["Render orchestrator env file"]
        self.assertIn("ansible.builtin.template:", render)
        self.assertIn("src: orchestrator.env.j2\n", render)
        self.assertIn('dest: "{{ radiobox_env_dir }}/orchestrator.env"\n', render)
        self.assertNotIn("when:", render)


KEEP_SLICE = "[:radiobox_image_cache_keep | int]"
REMOVE_SLICE = "[radiobox_image_cache_keep | int:]"
ROLE_DIR = ROLES / "image_delivery"


def simulate_prune(decide: str, service: str, mtimes: list[int], keep: int) -> tuple[list[int], list[int]]:
    """Apply the decide step's keep/remove slices to tarballs with these mtimes.

    The two set_fact expressions must be exactly the newest-first sort sliced
    at `radiobox_image_cache_keep | int`; the slice is then evaluated here the
    way Jinja would evaluate it.
    """
    sort = f"(_{service}_tarballs.files | sort(attribute='mtime', reverse=true))"
    assert f"_{service}_keep: \"{{{{ {sort}{KEEP_SLICE} |" in decide, service
    assert f"_{service}_remove: \"{{{{ {sort}{REMOVE_SLICE} |" in decide, service
    ordered = sorted(mtimes, reverse=True)
    return ordered[:keep], ordered[keep:]


def group_keep() -> int:
    return int(re.search(r"(?m)^radiobox_image_cache_keep: (\d+)$", GROUP_ALL.read_text()).group(1))


class TarballRetentionRecoveryTests(unittest.TestCase):
    def setUp(self):
        self.blocks = task_blocks(IMAGE_HANDLERS.read_text())

    # spec: pi-deployment/recovery-after-a-transient-load-failure
    def test_failed_load_keeps_tarballs_and_next_good_load_settles_count_to_keep(self):
        keep = group_keep()
        self.assertEqual(keep, 2)
        for service in SERVICES:
            load = self.blocks[f"load {service} image"]
            # A successful load reports changed and notifies the prune.
            self.assertIn(f"changed_when: \"'Loaded image' in {service}_load.stdout", load, service)
            self.assertIn(f'- "prune {service} tarballs"', load, service)
            self.assertIn("failed_when: false", load, service)
            # Every prune step is gated on that load's success, so a failed
            # load leaves older tarballs intact and a good one prunes.
            gate = f"when: {service}_load.rc | default(0) == 0"
            for step in ("enumerate", "decide", "log kept/removed", "delete old"):
                self.assertIn(gate, self.blocks[f"{service} tarballs — {step}"], service)
            # Inflated cache from the failed deploy plus the new tarball.
            decide = self.blocks[f"{service} tarballs — decide"]
            kept, removed = simulate_prune(decide, service, [10, 20, 30, 40, 50], keep)
            self.assertEqual(kept, [50, 40], service)
            self.assertEqual(len(removed), 3, service)
            # A second successful deploy finds nothing extra to remove.
            kept2, removed2 = simulate_prune(decide, service, kept + [60], keep)
            self.assertEqual(len(kept2), keep, service)
            self.assertEqual(len(removed2), 1, service)


class TarballRetentionHostAgnosticTests(unittest.TestCase):
    # spec: pi-deployment/retention-is-host-agnostic
    def test_bound_is_one_group_value_with_no_host_branching_in_the_role(self):
        for path in sorted(ROLE_DIR.rglob("*")):
            if path.is_file():
                code = strip_comments(path.read_text())
                branching = re.search(
                    r"inventory_hostname|ansible_hostname|group_names|\bradiobox-(?:pi|vm)\b", code
                )
                self.assertIsNone(branching, f"{path}: {branching and branching.group(0)}")
        # Defined once for every host; no group or host overrides it, so the
        # dev VM and the Pi get the same per-service bound.
        self.assertRegex(GROUP_ALL.read_text(), r"(?m)^radiobox_image_cache_keep: \d+$")
        for path in sorted((INVENTORY / "group_vars").iterdir()) + sorted((INVENTORY / "host_vars").iterdir()):
            if path != GROUP_ALL:
                self.assertNotIn("radiobox_image_cache_keep", path.read_text(), path)


class ChimeWavShippedTests(unittest.TestCase):
    # spec: pi-deployment/chime-wav-is-present-in-the-satellite-container
    def test_satellite_image_ships_the_configured_chime_wav_in_the_chime_dir(self):
        chimes = REPO_ROOT / "sounds/chimes"
        self.assertTrue(sorted(chimes.glob("*.wav")), "no .wav in sounds/chimes")
        # The image copies the chime dir to the known path and fails the
        # build if the default chime is missing.
        containerfile = strip_comments((REPO_ROOT / "satellite/Containerfile").read_text())
        self.assertRegex(
            containerfile, r"(?m)^COPY sounds/chimes/ /usr/share/radiobox/chimes/$"
        )
        self.assertIn("test -f /usr/share/radiobox/chimes/timer-fire.wav", containerfile)
        # RADIOBOX_CHIME_FILE is rendered from wake_chime_file, whose default
        # names a WAV that is shipped into that dir.
        wakeword_env = (ROLES / "env_rendering/templates/wakeword.env.j2").read_text()
        self.assertRegex(wakeword_env, r"(?m)^RADIOBOX_CHIME_FILE=\{\{ wake_chime_file \}\}$")
        default = re.search(r'(?m)^wake_chime_file: "([^"]+)"$', GROUP_ALL.read_text())
        self.assertIsNotNone(default)
        self.assertTrue(default.group(1).endswith(".wav"))
        self.assertTrue((chimes / default.group(1)).is_file(), default.group(1))
        self.assertNotIn("wake_chime_file", PI_HOST_VARS.read_text())


GROUP_PI = INVENTORY / "group_vars/pi.yml"


def pi_value(name: str) -> str | None:
    """The value Ansible gives `name` on the Pi: host_vars, then group pi, then all."""
    for path in (PI_HOST_VARS, GROUP_PI, GROUP_ALL):
        match = re.search(rf'(?m)^{name}:[ \t]*"?([^"#\n]*?)"?[ \t]*(?:#.*)?$', path.read_text())
        if match:
            return match.group(1)
    return None


class PiSkillPickerHybridTests(unittest.TestCase):
    # Each line must be exactly `KEY={{ var | default('x') }}`, so no filter
    # chain can sit between the Pi value and the rendered env.
    LINE_RE = re.compile(
        r"(?m)^(?P<key>[A-Z_]+)=\{\{ (?P<var>[a-z_]+) \| default\('(?P<default>[^']*)'\) \}\}$"
    )

    def render_pi(self, key: str) -> str:
        """Render one orchestrator env line for the Pi the way Jinja would."""
        lines = [m for m in self.LINE_RE.finditer(ORCH_ENV.read_text()) if m["key"] == key]
        self.assertEqual(len(lines), 1, f"{key} is not a plain `var | default` line")
        line = lines[0]
        value = pi_value(line["var"])
        return f"{key}={line['default'] if value is None else value}"

    # spec: pi-deployment/pi-boots-with-picker-enabled-in-hybrid-mode
    def test_pi_orchestrator_env_renders_picker_enabled_hybrid_at_0_6(self):
        self.assertEqual(self.render_pi("RADIOBOX_SKILL_PICKER"), "RADIOBOX_SKILL_PICKER=1")
        self.assertEqual(
            self.render_pi("RADIOBOX_SKILL_PICKER_KIND"), "RADIOBOX_SKILL_PICKER_KIND=hybrid"
        )
        self.assertEqual(
            self.render_pi("RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD"),
            "RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD=0.6",
        )
        # The startup line is an info! event: the Pi must log at info.
        # crates/radiobox-orchestrator/tests/pi_deployment_skill_picker_startup_log.rs
        # starts the binary with exactly these four values.
        self.assertEqual(self.render_pi("RUST_LOG"), "RUST_LOG=info")


if __name__ == "__main__":
    unittest.main()
