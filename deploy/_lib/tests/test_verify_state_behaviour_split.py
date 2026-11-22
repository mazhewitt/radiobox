"""Run from repo root: python3 -m unittest deploy._lib.tests.test_verify_state_behaviour_split

Guard for `.scratch/archive/architecture-debt-survey/11-deploy-duplication.md` unit 11-C:
verification is split by kind. The Ansible verification role owns the STATE
checks (unit active, endpoint shape, rendered file/env/Quadlet, container
config, netns); `deploy/satellite/verify.sh` owns the BEHAVIOUR probes (round
trips, restart-and-recover, /speak, /play, fixtures, synthetic udev events) plus
the vantage-point checks that must run from the control machine (I, Z3, the LAN
half of T — ⚑3).

Textual by necessity: nothing offline executes the role, so these pin WHERE a
check lives and WHICH vars/conditions it reads. Only `make verify-vm` /
`verify-vm-full` observe the role's `when:` evaluating on a real host.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
VERIFY_SH = REPO_ROOT / "deploy/satellite/verify.sh"
ROLE = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"
HEALTH_CHECK_SH = REPO_ROOT / "deploy/satellite/health-check.sh"


def role_tasks() -> dict[str, str]:
    """Task name -> task body (up to the next top-level task)."""
    text = ROLE.read_text()
    parts = re.split(r"(?m)^- name: ", text)[1:]
    tasks = {}
    for part in parts:
        name, _, body = part.partition("\n")
        tasks[name.strip().strip('"')] = body
    return tasks


def task(fragment: str) -> str:
    matches = [body for name, body in role_tasks().items() if fragment in name]
    if len(matches) != 1:
        raise AssertionError(
            f"expected exactly one role task named like {fragment!r}, "
            f"found {len(matches)}"
        )
    return matches[0]


# verify.sh probes that were state checks (moved into the role or deleted as
# duplicates / dead provider + legacy-migration guards / ⚑2 probe B).
REMOVED_FROM_VERIFY_SH = (
    "M", "N", "O", "O2", "O3", "B", "D", "E", "F", "G", "H", "P0", "P1", "P",
    "P2", "Q", "R", "S7", "S8", "S10", "S", "U", "V", "W", "X", "Y", "Z1",
    "Z2", "Z4", "Z5", "Z6", "ZW1", "ZW2", "ZW3", "ZW5", "XVF1",
)

# behaviour / vantage probes that stay in verify.sh
KEPT_IN_VERIFY_SH = (
    "A", "C", "I", "T", "R2", "R3", "S9", "S11", "J", "K", "L", "Z3", "Z7",
    "ZW4", "ZW6", "XVF2", "XVF3",
)


class VerifyShHoldsOnlyBehaviourTests(unittest.TestCase):
    def setUp(self):
        self.text = VERIFY_SH.read_text()

    def test_state_probes_are_gone(self):
        for probe in REMOVED_FROM_VERIFY_SH:
            with self.subTest(probe=probe):
                self.assertNotRegex(self.text, rf"Probe {probe}:")

    def test_behaviour_probes_remain(self):
        for probe in KEPT_IN_VERIFY_SH:
            with self.subTest(probe=probe):
                self.assertRegex(self.text, rf"Probe {probe}:")

    def test_no_loopback_skip_branches(self):
        # ⚑9: every loopback-forward skip is deleted (the removed provider's
        # own name is guarded repo-wide in test_test_harness).
        self.assertNotIn("vm_host_is_loopback", self.text)

    def test_probe_b_country_endpoints_are_gone(self):
        self.assertNotIn("ifconfig.co", self.text)
        self.assertNotIn("ipinfo.io", self.text)

    def test_probe_e_fallback_to_probe_a_is_gone(self):
        # ⚑4: the role's kill-switch check stands alone; no GB-result fallback.
        self.assertNotIn("gluetun_effective_tunnel_active", self.text)
        self.assertNotIn("bbc egress is GB, and the kill-switch", self.text)


class RoleOwnsStateTests(unittest.TestCase):
    def test_killswitch_is_an_and_of_both_firewall_keys(self):
        body = task("kill-switch")
        self.assertIn("^GLUETUN_FIREWALL=on$", body)
        self.assertIn("^FIREWALL=on$", body)
        self.assertIn("&&", body)
        self.assertIn("{{ radiobox_env_dir }}/gluetun.env", body)

    def test_quadlet_generator_loops_the_shared_unit_list(self):
        body = task("resolve to Quadlet generator output")
        self.assertIn('loop: "{{ radiobox_guarded_units }}"', body)
        self.assertIn("/run/systemd/generator/", body)

    def test_cdp_check_is_the_json_shape_on_bbc_cdp_port(self):
        body = task("CDP /json/version")
        self.assertIn("{{ bbc_cdp_port }}", body)
        self.assertIn("webSocketDebuggerUrl", body)
        self.assertIn("Browser", body)
        # C5: the ss grep it supersedes is gone
        self.assertNotIn("Verify CDP relay is listening in root netns", ROLE.read_text())

    def test_health_shapes_moved_in(self):
        resolver = task("Assert resolver /health shape")
        for field in ("resolver.running", "vpn.connected", "browser.running"):
            self.assertIn(field, resolver)
        orch = task("Assert orchestrator /health shape")
        for field in ("orchestrator.running", "ollama.reachable",
                      "resolver.reachable", "tts.reachable", "tts.base_url",
                      "tts.last_check", "tts.enabled"):
            self.assertIn(field, orch)
        piper = task("Assert Piper /health shape")
        for field in ("ready", "audio_out", "model_path", "voice"):
            self.assertIn(field, piper)

    # spec: resolver-packaging/verifier-fails-loudly-when-the-resolver-is-missing-or-unreachable
    # spec: orchestrator-packaging/verifier-fails-loudly-when-the-orchestrator-is-missing
    def test_service_active_failures_point_at_journal_and_podman_logs(self):
        # Textual: a pass proves the hint sits in the assert's fail_msg, not
        # that Ansible renders it on a real host (only `make verify-vm` does).
        for svc in ("resolver", "orchestrator"):
            with self.subTest(svc=svc):
                check = task(f"Check {svc} service is active")
                self.assertIn("failed_when: false", check)
                body = task(f"Assert {svc} unit is active")
                self.assertIn(f"{svc}_status.status.ActiveState == 'active'", body)
                _, _, fail_msg = body.partition("fail_msg:")
                self.assertIn(f"journalctl -u radiobox-{svc}.service -n 50", fail_msg)
                self.assertIn(f"podman logs radiobox-{svc}", fail_msg)

        # Probe M is the "Quadlet source is absent" branch: its per-unit
        # failure names the unit's journal and container log.
        check = task("Check Quadlet Image= refs")
        self.assertIn("failed_when: false", check)
        for svc in ("resolver", "orchestrator"):
            self.assertIn(f"- radiobox-{svc}\n", check)
        body = task("Assert Quadlet Image= refs")
        self.assertIn("quadlet_image_refs.results", body)
        self.assertIn("item.rc == 0", body)
        _, _, fail_msg = body.partition("fail_msg:")
        self.assertIn("journalctl -u {{ item.item }}.service -n 50", fail_msg)
        self.assertIn("podman logs {{ item.item }}", fail_msg)

    def test_netns_check_covers_interfaces_and_bind(self):
        body = task("bbc netns")
        self.assertIn("ip netns exec bbc ip -o link show", body)
        self.assertIn("tun0|wg0", body)
        self.assertIn("/var/run/netns/bbc", body)

    def test_ports_come_from_vars_not_literals(self):
        text = ROLE.read_text()
        for literal in ("9222", "9999", "8081", ":3000", "8091", "2886"):
            with self.subTest(literal=literal):
                self.assertNotIn(literal, text)

    def test_xvf_presence_is_lsusb_of_the_shared_id_on_every_host(self):
        body = task("Detect XVF3800 presence")
        self.assertIn("lsusb -d {{ xvf3800_init_usb_vid_pid }}", body)
        self.assertNotIn("groups['pi']", body)
        self.assertNotIn("arecord -l | grep", ROLE.read_text())

    def test_xvf_state_checks_gate_on_presence(self):
        for fragment in ("XVF live capture rate", "XVF replug recovery is installed",
                         "XVF PCM-baseline restore is configured"):
            with self.subTest(task=fragment):
                self.assertIn("xvf_lsusb.rc", task(fragment))

    def test_runtime_audio_detection_is_kept(self):
        # ⚑11: S8/Z1/Z5 keep today's runtime detection (host /dev/snd + the
        # live PipeWire engine), not a var-driven expectation.
        detect = task("Detect the host audio backend")
        self.assertIn("/dev/snd/controlC0", detect)
        self.assertIn("radiobox-pipewire.service", task("Detect whether the PipeWire engine"))
        self.assertIn("verify_host_has_snd", task("Resolver Quadlet passes /dev/snd"))
        for fragment in ("Piper Quadlet passes /dev/snd", "Piper env audio-out matches"):
            with self.subTest(task=fragment):
                self.assertIn("verify_audio_backend", task(fragment))

    def test_pipewire_and_airplay_checks_are_under_pipewire_enabled(self):
        # ⚑6: A13/A14/B11/B12
        for fragment in ("PipeWire engine service is active",
                         "PipeWire graph answers",
                         "AirPlay sidecar service is active",
                         "AirPlay sidecar /status"):
            with self.subTest(task=fragment):
                self.assertIn("pipewire_enabled | default(false) | bool", task(fragment))
        self.assertIn("podman healthcheck run radiobox-pipewire", task("PipeWire graph answers"))
        self.assertIn("{{ airplay_sidecar_port }}", task("AirPlay sidecar /status"))

    def test_wakeword_active_only_when_enabled_in_env(self):
        # ⚑7
        reader = task("Read RADIOBOX_WAKE_ENABLED")
        self.assertIn("RADIOBOX_WAKE_ENABLED=true", reader)
        self.assertIn("{{ radiobox_env_dir }}/wakeword.env", reader)
        for fragment in ("Check wakeword service is active", "wakeword /health"):
            with self.subTest(task=fragment):
                self.assertIn("wakeword_enabled_env.rc == 0", task(fragment))
        self.assertIn("{{ wakeword_health_port }}", task("wakeword /health"))

    def test_dead_and_behavioural_role_tasks_are_gone(self):
        text = ROLE.read_text()
        # ⚑8: the failed_when:false WhatsApp /api/health no-op
        self.assertNotIn("/api/health", text)
        # ⚑1b: the Pi /speak (Z7 is the kept, gated copy)
        self.assertNotIn("/speak", text)
        # ZW3's all-host capture check replaces the Pi-only arecord task
        self.assertNotIn("arecord -l inside wakeword container", text)

    def test_windowed_journal_scans_and_loki_round_trips_stay(self):
        # ⚑12 / ⚑13
        text = ROLE.read_text()
        self.assertIn("pcm_dmix.*unable to open slave", text)
        self.assertIn("radiobox.span/v1", text)
        self.assertIn("/loki/api/v1/query_range", text)

    def test_state_checks_run_before_the_verify_sh_bridge(self):
        # A broken state fails the play before verify.sh's behaviour probes run
        # against it; the ranker stays the last task.
        names = list(role_tasks())
        bridge = next(i for i, n in enumerate(names) if "verify.sh" in n and n.startswith("Run"))
        for fragment in ("Quadlet Image=", "kill-switch", "CDP /json/version",
                         "Assert resolver /health shape"):
            idx = next(i for i, n in enumerate(names) if fragment in n)
            self.assertLess(idx, bridge, fragment)
        self.assertIn("ranker probe is ok", names[-1])


class PipefailGrepTests(unittest.TestCase):
    def test_no_pipefail_task_pipes_into_grep_q(self):
        # `grep -q` exits at the first match while the writer (`systemctl cat`,
        # `podman inspect`) may still be writing; under `set -o pipefail` the
        # writer's SIGPIPE (rc 141) then fails the task exactly when the check
        # PASSED. Seen on the dev VM 2026-09-30 for every guarded unit. Drain
        # with `grep ... >/dev/null` instead.
        offenders = [
            name
            for name, body in role_tasks().items()
            if "pipefail" in body and re.search(r"\|\s*grep\s+-\w*q", body)
        ]
        self.assertEqual(offenders, [], "pipefail task pipes into grep -q")


class HealthCheckViewTests(unittest.TestCase):
    def setUp(self):
        self.text = HEALTH_CHECK_SH.read_text()

    def test_killswitch_uses_the_same_and_definition(self):
        # ⚑4: health-check.sh switches to the role's definition.
        self.assertNotIn("(GLUETUN_FIREWALL|FIREWALL)=on", self.text)
        self.assertIn("grep -q '^GLUETUN_FIREWALL=on$' /etc/radiobox/gluetun.env 2>/dev/null && grep -q '^FIREWALL=on$' /etc/radiobox/gluetun.env", self.text)

    def test_wakeword_disabled_is_informational_not_degraded(self):
        # ⚑7
        m = re.search(r'if \[\[ "\$enabled" != "True" \]\]; then\n(.*?)\n    fi\n', self.text, re.S)
        self.assertIsNotNone(m)
        self.assertNotIn('WAKEWORD_STATUS="degraded"', m.group(1))
        self.assertIn('WAKEWORD_STATUS="healthy"', m.group(1))
        self.assertIn("informational", m.group(1))


if __name__ == "__main__":
    unittest.main()


INVENTORY = REPO_ROOT / "deploy/ansible/inventory"


def _scalar(path: Path, key: str):
    if not path.exists():
        return None
    m = re.search(rf"(?m)^{key}:\s*(.+?)\s*(?:#.*)?$", path.read_text())
    return m.group(1).strip().strip('"').strip("'") if m else None


def _resolve(key: str, layers: list[Path]):
    value = None
    for layer in layers:
        v = _scalar(layer, key)
        if v is not None:
            value = v
    return value


class WhatsAppPairingGateTests(unittest.TestCase):
    """An unpaired bridge (ExecCondition refused: Result=exec-condition) is a
    deliberate skip — WARN on dev VMs, FAIL on the Pi; any other non-active
    state fails everywhere."""

    def test_active_check_distinguishes_exec_condition_and_reads_the_flag(self):
        body = task("Check WhatsApp bridge service is active")
        failed = re.search(r"(?m)^  failed_when: >-\n((?:    .*\n)+)", body)
        self.assertIsNotNone(failed, body)
        cond = failed.group(1)
        self.assertIn("ActiveState != 'active'", cond)
        self.assertIn("Result != 'exec-condition'", cond)
        self.assertIn("whatsapp_pairing_required | default(true) | bool", cond)
        # the unpaired path must not burn the retry window
        self.assertIn("Result == 'exec-condition'", body.split("failed_when")[0])

    def test_unpaired_warn_task_names_pairing_and_is_gated_on_the_flag(self):
        body = task("WARN: WhatsApp bridge unpaired")
        self.assertIn("ansible.builtin.debug", body)
        self.assertIn("deploy/whatsapp/README.md", body)
        self.assertIn("Result == 'exec-condition'", body)
        self.assertIn("not (whatsapp_pairing_required | default(true) | bool)", body)

    def test_pi_requires_pairing_and_dev_vms_do_not(self):
        all_yml = INVENTORY / "group_vars/all.yml"
        pi = [all_yml, INVENTORY / "group_vars/pi.yml", INVENTORY / "host_vars/radiobox-pi.yml"]
        vm = [all_yml, INVENTORY / "group_vars/laptop_vms.yml", INVENTORY / "host_vars/radiobox-vm.yml"]
        ci = [all_yml, INVENTORY / "group_vars/ci_vms.yml"]
        self.assertEqual(_resolve("whatsapp_pairing_required", [all_yml]), "true")
        self.assertEqual(_resolve("whatsapp_pairing_required", pi), "true")
        self.assertEqual(_resolve("whatsapp_pairing_required", vm), "false")
        self.assertEqual(_resolve("whatsapp_pairing_required", ci), "false")


class WakewordEnvFixtureModeStateCheckTests(unittest.TestCase):
    """.scratch/vm-test-suite-gaps/02: a leaked fixture-mode wakeword.env makes
    the unit play the fixture once and exit inactive, so the role's 'wakeword
    service is active' task ends the play before verify.sh runs. The named,
    read-only check must come first, ungated (it runs on the Pi too)."""

    NAME = "wakeword.env is not in fixture mode"

    def test_named_check_exists_and_reads_the_fixture_marker(self):
        body = task(self.NAME)
        self.assertIn("^RADIOBOX_WAKE_INPUT=fixture", body)
        self.assertIn("{{ radiobox_env_dir }}/wakeword.env", body)
        self.assertIn("wakeword.env in fixture mode (leaked from an earlier run)", body)
        self.assertIn("make deploy-vm", body)
        self.assertNotRegex(body, r"(?m)^  when:")

    def test_named_check_precedes_every_other_wakeword_task(self):
        names = list(role_tasks())
        first = names.index(next(n for n in names if self.NAME in n))
        for other in ("wake verifier weights", "Read RADIOBOX_WAKE_ENABLED",
                      "wakeword service is active", "wakeword /health"):
            idx = names.index(next(n for n in names if other in n))
            self.assertLess(first, idx, other)


class CaptureSourceMutedStateCheckTests(unittest.TestCase):
    """.scratch/vm-test-suite-gaps/04: test-all mutes the VM's kitchen_mic for
    its e2e block; a restore that never ran leaves the guest deaf. The guard is
    a read-only role state check (11-C), runs before the verify.sh bridge, and
    is gated on an inventory flag that is on for laptop_vms only."""

    NAME = "Check kitchen_mic capture source is not muted"

    def test_named_check_reads_wpctl_and_names_both_reds(self):
        body = task(self.NAME)
        self.assertIn("podman exec radiobox-pipewire wpctl status", body)
        self.assertIn("wpctl get-volume", body)
        self.assertIn("✗ capture source muted", body)
        self.assertIn("✗ capture source mute unreadable", body)
        self.assertIn("changed_when: false", body)
        self.assertRegex(body, r"(?m)^  when: capture_mute_guard \| default\(false\) \| bool$")

    def test_named_check_runs_before_the_verify_sh_bridge(self):
        names = list(role_tasks())
        idx = names.index(self.NAME)
        bridge = next(i for i, n in enumerate(names) if "verify.sh" in n and n.startswith("Run"))
        self.assertLess(idx, bridge)

    def test_guard_is_on_for_laptop_vms_only(self):
        all_yml = INVENTORY / "group_vars/all.yml"
        pi = [all_yml, INVENTORY / "group_vars/pi.yml", INVENTORY / "host_vars/radiobox-pi.yml"]
        vm = [all_yml, INVENTORY / "group_vars/laptop_vms.yml", INVENTORY / "host_vars/radiobox-vm.yml"]
        ci = [all_yml, INVENTORY / "group_vars/ci_vms.yml"]
        self.assertEqual(_resolve("capture_mute_guard", [all_yml]), "false")
        self.assertEqual(_resolve("capture_mute_guard", vm), "true")
        self.assertEqual(_resolve("capture_mute_guard", pi), "false")
        self.assertEqual(_resolve("capture_mute_guard", ci), "false")


def _z6_block() -> str:
    text = ROLE.read_text()
    start = text.index("# Probe Z6")
    return text[start:text.index("# Probe ZW3", start)]


def _selects(when: str | None, backend: str) -> bool:
    if when is None:
        return True
    m = re.fullmatch(r"\(verify_audio_backend \| trim\) == '(\w+)'", when.strip())
    if not m:
        raise AssertionError(f"unrecognised Z6 when clause: {when!r}")
    return m.group(1) == backend


class Z6NullAudioBackendTests(unittest.TestCase):
    # spec: tts-packaging/verifier-passes-on-null-audio-guest
    def test_every_audio_backend_selects_a_z6_task_and_null_reports_skip(self):
        tasks = re.split(r"(?m)^- name: ", _z6_block())[1:]
        for backend in ("alsa", "pipewire", "null"):
            with self.subTest(backend=backend):
                chosen = []
                for body in tasks:
                    m = re.search(r"(?m)^  when: (.+)$", body)
                    if _selects(m.group(1) if m else None, backend):
                        chosen.append(body)
                self.assertEqual(
                    len(chosen), 1,
                    f"backend {backend!r} must select exactly one Z6 task",
                )
                body = chosen[0]
                if backend == "null":
                    self.assertIn("ansible.builtin.debug", body)
                    self.assertNotIn("ansible.builtin.shell", body)
                    self.assertIn("audible validation was skipped", body)
                    self.assertIn("no ALSA backend is present", body)
                else:
                    # the skip report never stands in for a real transport check
                    self.assertNotIn("audible validation was skipped", body)
