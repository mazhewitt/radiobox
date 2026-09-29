"""Run from repo root: python3 -m unittest deploy._lib.tests.test_verify_manifest

11-B (.scratch/architecture-debt-survey/11-deploy-duplication.md): one
conditional unit list + the health URLs + ports + the XVF USB id live in
group_vars, `env_rendering` renders them to
`{{ radiobox_env_dir }}/verify-manifest.env`, and verify.sh / health-check.sh
fetch that file through `deploy/lib/remote.sh` (`load_verify_manifest`) and
fail loudly if it is absent — no hard-coded fallback list.

The stubbed remote dispatches on the command: only `cat
/etc/radiobox/verify-manifest.env` returns the manifest, every other call is
recorded. The canned manifest uses NON-default ports (wakeword 18081, CDP
19222, gluetun 19999) and a sentinel unit set, so a surviving literal fails.

The group_vars half evaluates the `radiobox_guarded_units` Jinja expression in
python against each host's layered flag values (all.yml -> group -> host_vars),
because a key-only read cannot observe the pipewire/airplay addition.
"""

from __future__ import annotations

import os
import re
import subprocess
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
REMOTE_SH = REPO_ROOT / "deploy/lib/remote.sh"
HEALTH_CHECK = REPO_ROOT / "deploy/satellite/health-check.sh"
VERIFY_SH = REPO_ROOT / "deploy/satellite/verify.sh"
INVENTORY = REPO_ROOT / "deploy/ansible/inventory"
ALL_YML = INVENTORY / "group_vars/all.yml"
TEMPLATE = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/verify-manifest.env.j2"
ENV_RENDERING = REPO_ROOT / "deploy/ansible/roles/env_rendering/tasks/main.yml"
VERIFICATION_ROLE = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"

MANIFEST_PATH = "/etc/radiobox/verify-manifest.env"

REQUIRED_KEYS = (
    "VERIFY_UNITS",
    "RESOLVER_PORT",
    "BBC_CDP_PORT",
    "WAKEWORD_HEALTH_PORT",
    "GLUETUN_HEALTH_PORT",
    "XVF_USB_ID",
    "GLUETUN_HEALTH_URL",
    "ORCHESTRATOR_HEALTH_URL",
    "RESOLVER_HEALTH_URL",
    "PIPER_HEALTH_URL",
    "WAKEWORD_HEALTH_URL",
    "AIRPLAY_STATUS_URL",
)

SENTINEL_MANIFEST = """\
# rendered by env_rendering
VERIFY_UNITS=radiobox-gluetun radiobox-resolver radiobox-sentinel
RESOLVER_PORT=13000
BBC_CDP_PORT=19222
WAKEWORD_HEALTH_PORT=18081
GLUETUN_HEALTH_PORT=19999
XVF_USB_ID=dead:beef
GLUETUN_HEALTH_URL=http://127.0.0.1:19999/
ORCHESTRATOR_HEALTH_URL=http://127.0.0.1:18080/health
RESOLVER_HEALTH_URL=http://127.0.0.1:13000/health
PIPER_HEALTH_URL=http://127.0.0.1:18091/health
WAKEWORD_HEALTH_URL=http://127.0.0.1:18081/health
AIRPLAY_STATUS_URL=http://127.0.0.1:18730/status
"""


def remote_stub(manifest: str | None, log: Path) -> str:
    """run_remote_root that serves the manifest only for its own cat."""
    if manifest is None:
        manifest_branch = "return 1"
    else:
        manifest_branch = f"cat <<'MANIFEST'\n{manifest}MANIFEST\nreturn 0"
    return f"""
run_remote_root() {{
  if [[ "$1" == "cat '{MANIFEST_PATH}'" ]]; then
    {manifest_branch}
  fi
  printf '%s\\n' "$1" >> {str(log)!r}
  echo active
}}
"""


def run(script: str) -> subprocess.CompletedProcess:
    env = dict(os.environ)
    return subprocess.run(
        ["bash", "-c", script],
        capture_output=True, text=True, cwd=str(REPO_ROOT), env=env, timeout=60,
    )


class LoaderTests(unittest.TestCase):
    def setUp(self):
        import tempfile
        self.tmp = Path(tempfile.mkdtemp())
        self.log = self.tmp / "calls.log"
        self.log.write_text("")

    def load(self, manifest: str | None) -> subprocess.CompletedProcess:
        return run(f"""
set -uo pipefail
source {str(REMOTE_SH)!r}
{remote_stub(manifest, self.log)}
load_verify_manifest || exit $?
for k in {' '.join(REQUIRED_KEYS)}; do printf '%s=%s\\n' "$k" "${{!k}}"; done
""")

    def test_loads_every_key_from_the_manifest(self):
        proc = self.load(SENTINEL_MANIFEST)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertIn("VERIFY_UNITS=radiobox-gluetun radiobox-resolver radiobox-sentinel", proc.stdout)
        self.assertIn("BBC_CDP_PORT=19222", proc.stdout)
        self.assertIn("WAKEWORD_HEALTH_URL=http://127.0.0.1:18081/health", proc.stdout)
        self.assertIn("XVF_USB_ID=dead:beef", proc.stdout)

    def test_absent_manifest_fails_loudly_naming_the_file(self):
        proc = self.load(None)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn(MANIFEST_PATH, proc.stderr)
        self.assertNotIn("BBC_CDP_PORT=", proc.stdout)

    def test_empty_manifest_fails_loudly(self):
        proc = self.load("")
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn(MANIFEST_PATH, proc.stderr)

    def test_missing_key_fails_naming_the_key(self):
        body = "".join(l + "\n" for l in SENTINEL_MANIFEST.splitlines()
                       if not l.startswith("BBC_CDP_PORT="))
        proc = self.load(body)
        self.assertNotEqual(proc.returncode, 0)
        self.assertIn("BBC_CDP_PORT", proc.stderr)

    def test_unknown_keys_are_not_assigned(self):
        proc = run(f"""
set -uo pipefail
source {str(REMOTE_SH)!r}
{remote_stub(SENTINEL_MANIFEST + "PATH=/nowhere\n", self.log)}
load_verify_manifest || exit $?
printf 'PATH=%s\\n' "$PATH"
""")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        self.assertNotIn("PATH=/nowhere", proc.stdout)

    def test_unit_membership_helper(self):
        proc = run(f"""
set -uo pipefail
source {str(REMOTE_SH)!r}
{remote_stub(SENTINEL_MANIFEST, self.log)}
load_verify_manifest || exit $?
verify_manifest_has_unit radiobox-sentinel && echo HAS_SENTINEL
verify_manifest_has_unit radiobox-librespot || echo NO_LIBRESPOT
verify_manifest_has_unit radiobox-gluetu || echo NO_PREFIX_MATCH
""")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        for marker in ("HAS_SENTINEL", "NO_LIBRESPOT", "NO_PREFIX_MATCH"):
            self.assertIn(marker, proc.stdout)


class HealthCheckTests(unittest.TestCase):
    def setUp(self):
        import tempfile
        self.tmp = Path(tempfile.mkdtemp())
        self.log = self.tmp / "calls.log"
        self.log.write_text("")

    def source(self, manifest: str | None, body: str) -> subprocess.CompletedProcess:
        return run(f"""
set -uo pipefail
source {str(HEALTH_CHECK)!r}
{remote_stub(manifest, self.log)}
load_vm_target() {{ VM_HOST=stub; }}
{body}
""")

    def test_main_exits_2_when_manifest_absent(self):
        proc = self.source(None, "main; echo RC=$?")
        self.assertNotIn("RC=0", proc.stdout)
        self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
        self.assertIn(MANIFEST_PATH, proc.stdout + proc.stderr)
        # Nothing but the manifest fetch reached the target.
        self.assertEqual(self.log.read_text(), "")

    def test_health_urls_come_from_the_manifest(self):
        proc = self.source(SENTINEL_MANIFEST, "main >/dev/null; true")
        calls = self.log.read_text()
        self.assertIn("http://127.0.0.1:18081/health", calls)
        self.assertIn("http://127.0.0.1:19999/", calls)
        self.assertIn("http://127.0.0.1:18080/health", calls)
        self.assertIn("http://127.0.0.1:13000/health", calls)
        self.assertIn("http://127.0.0.1:18091/health", calls)
        for literal in (":8081/", ":9999/", ":8080/", ":3000/", ":8091/"):
            self.assertNotIn(literal, calls, literal)

    def test_pipewire_and_airplay_absent_from_manifest_are_skipped_not_probed(self):
        proc = self.source(SENTINEL_MANIFEST, """
load_verify_manifest
check_pipewire; check_airplay
printf 'PW=%s/%s\\nAP=%s/%s\\n' "$PIPEWIRE_STATUS" "$PIPEWIRE_REQUIRED" "$AIRPLAY_STATUS" "$AIRPLAY_REQUIRED"
""")
        self.assertIn("PW=skipped/false", proc.stdout, proc.stderr)
        self.assertIn("AP=skipped/false", proc.stdout, proc.stderr)
        self.assertNotIn("radiobox-pipewire", self.log.read_text())
        self.assertNotIn("radiobox-airplay", self.log.read_text())

    def test_pipewire_in_manifest_is_probed_even_if_systemctl_cat_says_no(self):
        manifest = SENTINEL_MANIFEST.replace(
            "radiobox-sentinel", "radiobox-sentinel radiobox-pipewire radiobox-airplay")
        proc = self.source(manifest, """
load_verify_manifest
unit_is_installed() { echo no; }
check_pipewire
printf 'PW=%s\\n' "$PIPEWIRE_STATUS"
""")
        self.assertNotIn("PW=skipped", proc.stdout, proc.stderr)
        self.assertIn("radiobox-pipewire", self.log.read_text())


def extract_function(text: str, name: str) -> str:
    start = text.index(f"{name}() {{")
    end = text.index("\n}\n", start) + len("\n}\n")
    return text[start:end]


class VerifyShTests(unittest.TestCase):
    def setUp(self):
        import tempfile
        self.tmp = Path(tempfile.mkdtemp())
        self.log = self.tmp / "calls.log"
        self.log.write_text("")
        self.text = VERIFY_SH.read_text()

    def test_loads_manifest_right_after_target_and_exits_on_failure(self):
        self.assertRegex(
            self.text,
            r"\nload_vm_target\n(?:\n|#[^\n]*\n)*if ! load_verify_manifest; then\n\s+exit 1\nfi\n",
        )

    def test_no_literal_cdp_or_gluetun_health_ports(self):
        self.assertNotIn("9222", self.text)
        self.assertNotIn("9999", self.text)
        self.assertNotIn('GLUETUN_HEALTH_URL="http', self.text)

    def test_xvf_presence_uses_lsusb_manifest_id(self):
        self.assertNotIn("arecord -l 2>/dev/null | grep -qi 'Array'", self.text)
        self.assertGreaterEqual(self.text.count('lsusb -d ${XVF_USB_ID}'), 3)

    def test_cdp_and_gluetun_probes_use_manifest_values(self):
        funcs = extract_function(self.text, "fetch_cdp_version_json") + \
            extract_function(self.text, "gluetun_ready")
        proc = run(f"""
set -uo pipefail
source {str(REMOTE_SH)!r}
{remote_stub(SENTINEL_MANIFEST, self.log)}
GLUETUN_CONTAINER_NAME=radiobox-gluetun
{funcs}
load_verify_manifest || exit 9
fetch_cdp_version_json >/dev/null
gluetun_ready
""")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        calls = self.log.read_text()
        self.assertIn("http://127.0.0.1:19222/json/version", calls)
        self.assertIn("http://127.0.0.1:19999/", calls)

    def test_probe_n_checks_exactly_the_manifest_units(self):
        funcs = extract_function(self.text, "quadlet_generator_visible") + \
            extract_function(self.text, "manifest_units_generator_visible")
        proc = run(f"""
set -uo pipefail
source {str(REMOTE_SH)!r}
{remote_stub(SENTINEL_MANIFEST, self.log)}
{funcs}
load_verify_manifest || exit 9
manifest_units_generator_visible
""")
        self.assertEqual(proc.returncode, 0, proc.stderr)
        probed = re.findall(r"systemctl cat '([^']+)'", self.log.read_text())
        self.assertEqual(
            probed,
            ["radiobox-gluetun.service", "radiobox-resolver.service", "radiobox-sentinel.service"],
        )

    def test_probe_n_fails_when_any_manifest_unit_is_not_generated(self):
        funcs = extract_function(self.text, "quadlet_generator_visible") + \
            extract_function(self.text, "manifest_units_generator_visible")
        proc = run(f"""
set -uo pipefail
source {str(REMOTE_SH)!r}
{remote_stub(SENTINEL_MANIFEST, self.log)}
{funcs}
load_verify_manifest || exit 9
quadlet_generator_visible() {{ [[ "$1" != radiobox-sentinel.service ]]; }}
manifest_units_generator_visible && echo VISIBLE || echo NOT_VISIBLE
""")
        self.assertIn("NOT_VISIBLE", proc.stdout, proc.stderr)

    def test_probe_n_has_no_hard_coded_unit_list(self):
        self.assertIn("if manifest_units_generator_visible; then", self.text)
        self.assertNotIn("quadlet_generator_visible radiobox-", self.text)

    def test_resolver_health_probes_use_manifest_url(self):
        for name in ("resolver_health_reachable", "resolver_vpn_ready"):
            with self.subTest(name=name):
                self.assertIn("${RESOLVER_HEALTH_URL}", extract_function(self.text, name))


# ---------------------------------------------------------------------------
# group_vars + template + role
# ---------------------------------------------------------------------------

def scalar(path: Path, key: str):
    if not path.exists():
        return None
    m = re.search(rf"(?m)^{key}:\s*(.+?)\s*(?:#.*)?$", path.read_text())
    if not m:
        return None
    return m.group(1).strip().strip('"').strip("'")


def resolve(key: str, layers: list[Path]):
    value = None
    for layer in layers:
        v = scalar(layer, key)
        if v is not None:
            value = v
    return value


def truthy(v) -> bool:
    return str(v).lower() in ("true", "yes", "1")


def guarded_units_expression() -> str:
    text = ALL_YML.read_text()
    m = re.search(r"(?ms)^radiobox_guarded_units: >-\n(.*?)(?=^\S)", text)
    if not m:
        raise AssertionError("radiobox_guarded_units: >- not found in all.yml")
    return m.group(1)


def evaluate_guarded_units(layers: list[Path]) -> list[str]:
    expr = guarded_units_expression()
    base = re.search(r"\[([^\]]*)\]\s*\n\s*\+", expr)
    units = re.findall(r"'([^']+)'", base.group(1))
    for unit, flag, default in re.findall(
        r"\(\['([^']+)'\] if \((\w+) \| default\((\w+)\) \| bool\) else \[\]\)", expr
    ):
        value = resolve(flag, layers)
        if truthy(value if value is not None else default):
            units.append(unit)
    return units


BASE = [
    "radiobox-gluetun", "radiobox-resolver", "radiobox-orchestrator",
    "radiobox-piper", "radiobox-wakeword", "radiobox-bbc-chromium",
    "radiobox-whatsapp",
]

PI_LAYERS = [ALL_YML, INVENTORY / "group_vars/pi.yml", INVENTORY / "host_vars/radiobox-pi.yml"]
VM_LAYERS = [ALL_YML, INVENTORY / "group_vars/laptop_vms.yml", INVENTORY / "host_vars/radiobox-vm.yml"]


class GroupVarsUnitListTests(unittest.TestCase):
    def test_pi_resolves_base_plus_librespot_alloy_pipewire_airplay(self):
        self.assertEqual(
            evaluate_guarded_units(PI_LAYERS),
            BASE + ["radiobox-librespot", "radiobox-alloy", "radiobox-pipewire", "radiobox-airplay"],
        )

    def test_vm_resolves_base_plus_spotify_mock_pipewire_airplay(self):
        self.assertEqual(
            evaluate_guarded_units(VM_LAYERS),
            BASE + ["radiobox-spotify-mock", "radiobox-pipewire", "radiobox-airplay"],
        )

    def test_bare_all_yml_host_gets_base_plus_librespot(self):
        self.assertEqual(evaluate_guarded_units([ALL_YML]), BASE + ["radiobox-librespot"])

    def test_expression_clauses_are_all_parsed(self):
        # Guard the evaluator: every `if (` clause must be understood.
        expr = guarded_units_expression()
        self.assertEqual(expr.count(" if ("), 5, expr)
        self.assertNotIn("bbc-netns", expr)
        self.assertNotIn("driftwatch", expr)

    def test_new_ports_and_xvf_id_are_defined_once_in_all_yml(self):
        for key, value in (("wakeword_health_port", "8081"),
                           ("gluetun_health_port", "9999"),
                           ("xvf3800_init_usb_vid_pid", "2886:001a")):
            self.assertEqual(scalar(ALL_YML, key), value, key)
            for other in [*INVENTORY.glob("group_vars/*.yml"), *INVENTORY.glob("host_vars/*.yml")]:
                if other != ALL_YML:
                    self.assertIsNone(scalar(other, key), f"{key} in {other.name}")

    def test_verification_role_uses_the_shared_list(self):
        text = VERIFICATION_ROLE.read_text()
        self.assertNotIn("guarded_units:", text)
        self.assertEqual(text.count('loop: "{{ radiobox_guarded_units }}"'), 2)


class TemplateTests(unittest.TestCase):
    def test_template_renders_every_required_key(self):
        text = TEMPLATE.read_text()
        for key in REQUIRED_KEYS:
            self.assertRegex(text, rf"(?m)^{key}=\S", key)
        self.assertIn("{{ radiobox_guarded_units | join(' ') }}", text)
        self.assertIn("{{ bbc_cdp_port }}", text)
        self.assertIn("{{ wakeword_health_port }}", text)
        self.assertIn("{{ gluetun_health_port }}", text)
        self.assertIn("{{ resolver_port }}", text)
        self.assertIn("{{ xvf3800_init_usb_vid_pid }}", text)
        for literal in ("9222", "9999", "8081", "3000", "2886"):
            self.assertNotIn(literal, text, literal)

    def test_env_rendering_renders_it_into_the_env_dir(self):
        text = ENV_RENDERING.read_text()
        self.assertIn("src: verify-manifest.env.j2", text)
        self.assertIn('dest: "{{ radiobox_env_dir }}/verify-manifest.env"', text)


if __name__ == "__main__":
    unittest.main()
