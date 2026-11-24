"""Run from repo root: python3 -m unittest deploy._lib.tests.test_verify_invasive_flag

Guard for
`.scratch/archive/verify-pi-invasive-probes/01-gate-probe-j-and-fixture-probe-behind-a-flag.md`.

`deploy/satellite/verify.sh` was not read-only on prod: Probe J force-restarted
radiobox-gluetun (and with it bbc-netns, chromium, resolver and both relays),
and the fixture wake probe (ZW6) rewrote /etc/radiobox/wakeword.env into
fixture mode and restarted the wakeword service.

Decision: both are gated behind `RADIOBOX_VERIFY_INVASIVE=1`. A bare
`make verify-pi` / `verify-vm` is read-only and reports both as PASS-skipped;
`make verify-pi-full` / `verify-vm-full` and the post-deploy verify path in
deploy/fusion/deploy.sh pass `-e verify_invasive=true`, which the verification
role turns into the env var.

Dependency-free (textual + behavioural bash sourcing) to match the other deploy
tests run via `python3 -m unittest discover -s deploy/_lib/tests -t .`.
"""

from __future__ import annotations

import os
import re
import subprocess
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

VERIFY_SH = REPO_ROOT / "deploy/satellite/verify.sh"
MAKEFILE = REPO_ROOT / "Makefile"
DEPLOY_SH = REPO_ROOT / "deploy/fusion/deploy.sh"
VERIFICATION_ROLE = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"

SKIP_MESSAGE = "invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)"


def extract_function(text: str, name: str) -> str:
    """Pull a top-level `name() { ... }` block out of a shell script.

    verify.sh cannot be sourced (it runs every probe at import), so the
    behavioural tests source only the function under test.
    """
    start = text.index(f"{name}() {{")
    end = text.index("\n}\n", start) + len("\n}\n")
    return text[start:end]


def run_bash(script: str, *, stubs: "Stubs | None" = None,
             env: dict | None = None) -> subprocess.CompletedProcess:
    # Stubs are exported shell functions, not temp executables on PATH: macOS
    # scans a freshly created executable on its first exec (20-70 s), which
    # pushes stubbed tests past the subprocess timeout. See
    # test_env_failure_preflight.py.
    preamble = stubs.preamble if stubs else ""
    full_env = dict(os.environ)
    full_env.pop("RADIOBOX_VERIFY_INVASIVE", None)
    if env:
        full_env.update(env)
    return subprocess.run(
        ["bash", "-c", preamble + script],
        capture_output=True,
        text=True,
        env=full_env,
        timeout=60,
    )


class Stubs:
    def __init__(self):
        self.preamble = ""

    def add(self, name: str, body: str) -> None:
        body = re.sub(r"\bexit\b", "return", body)
        self.preamble += f"{name}() {{ {body}; }}; export -f {name}; "


def gluetun_harness(stubs: Stubs) -> str:
    """Common preamble for run_gluetun_restart_probes: probe helpers + stubs."""
    text = VERIFY_SH.read_text()
    stubs.add("probe_pass", 'echo "PASS: $1"')
    stubs.add("probe_fail", 'echo "FAIL: $1"; failures=$((failures+1))')
    stubs.add("run_remote_root", 'echo "REMOTE: $1"; return 0')
    stubs.add("wait_for_bbc_rebind", "return 0")
    stubs.add("wait_for_cdp_recovery", 'echo "{}"; return 0')
    stubs.add("wait_for_gluetun_ready", "return 0")
    stubs.add("chromium_container_count", "echo 1")
    return "failures=0; VM_PROVIDER=ssh; " + extract_function(
        text, "run_gluetun_restart_probes"
    )


class GluetunRestartGateTests(unittest.TestCase):
    def test_flag_unset_skips_jkl_without_restarting_gluetun(self):
        stubs = Stubs()
        script = gluetun_harness(stubs) + "\nrun_gluetun_restart_probes\n"
        result = run_bash(script, stubs=stubs)
        out = result.stdout + result.stderr
        self.assertNotIn("systemctl restart radiobox-gluetun", out, out)
        for probe in ("Probe J", "Probe K", "Probe L"):
            self.assertIn(f"PASS: {probe}: skipped — {SKIP_MESSAGE}", out, out)
        self.assertNotIn("FAIL:", out, out)

    def test_flag_set_restarts_gluetun_and_runs_jkl(self):
        stubs = Stubs()
        script = gluetun_harness(stubs) + "\nrun_gluetun_restart_probes\n"
        result = run_bash(script, stubs=stubs,
                          env={"RADIOBOX_VERIFY_INVASIVE": "1"})
        out = result.stdout + result.stderr
        self.assertIn("systemctl restart radiobox-gluetun", out, out)
        self.assertIn("Probe J: bbc netns helper recovered", out, out)
        self.assertIn("Probe K: CDP became reachable", out, out)
        self.assertIn("Probe L: forced restart left exactly one", out, out)
        self.assertNotIn(SKIP_MESSAGE, out, out)


class WakewordFixtureGateTests(unittest.TestCase):
    def harness(self, stubs: Stubs) -> str:
        text = VERIFY_SH.read_text()
        stubs.add("probe_pass", 'echo "PASS: $1"')
        stubs.add("probe_fail", 'echo "FAIL: $1"; failures=$((failures+1))')
        stubs.add("wakeword_fixture_roundtrip_probe",
                  'echo "FIXTURE PROBE RAN"; return 0')
        return "failures=0; " + extract_function(
            text, "run_wakeword_fixture_probe"
        )

    def test_flag_unset_never_invokes_the_fixture_probe(self):
        stubs = Stubs()
        result = run_bash(
            self.harness(stubs) + "\nrun_wakeword_fixture_probe\n", stubs=stubs
        )
        out = result.stdout + result.stderr
        self.assertNotIn("FIXTURE PROBE RAN", out, out)
        self.assertIn(f"PASS: Probe ZW6: skipped — {SKIP_MESSAGE}", out, out)

    def test_flag_set_invokes_the_fixture_probe(self):
        stubs = Stubs()
        result = run_bash(
            self.harness(stubs) + "\nrun_wakeword_fixture_probe\n",
            stubs=stubs,
            env={"RADIOBOX_VERIFY_INVASIVE": "1"},
        )
        out = result.stdout + result.stderr
        self.assertIn("FIXTURE PROBE RAN", out, out)
        self.assertIn("Probe ZW6: fixture-mode wakeword round-trip", out, out)
        self.assertNotIn(SKIP_MESSAGE, out, out)

    def test_verify_sh_calls_the_gated_wrappers_not_the_raw_block(self):
        text = VERIFY_SH.read_text()
        self.assertIn("\nrun_gluetun_restart_probes\n", text)
        self.assertIn("\nrun_wakeword_fixture_probe\n", text)
        # the resolver VPN settle stays after the (possibly no-op) restart;
        # ⚑5: on timeout it WARNs (naming what it waited for), never fails.
        self.assertNotIn("wait_for_resolver_vpn_ready || true", text)
        m = re.search(
            r"\nif ! wait_for_resolver_vpn_ready; then\n(.*?)\nfi\n", text, re.S
        )
        self.assertIsNotNone(m, "the post-restart VPN settle must be an if/WARN")
        self.assertIn("WARN", m.group(1))
        self.assertIn("vpn.connected", m.group(1))
        self.assertIn("detected_country", m.group(1))
        self.assertNotIn("probe_fail", m.group(1))


class WiringTests(unittest.TestCase):
    def test_verification_role_derives_the_env_var_from_verify_invasive(self):
        text = VERIFICATION_ROLE.read_text()
        self.assertIn("RADIOBOX_VERIFY_INVASIVE", text)
        self.assertIn("verify_invasive", text)
        self.assertIn("default(false)", text)

    def test_makefile_has_full_targets_and_plain_targets_stay_read_only(self):
        text = MAKEFILE.read_text()
        lines = text.splitlines()

        def recipe_for(target: str) -> str:
            for i, line in enumerate(lines):
                if line.startswith(f"{target}:"):
                    body = [line]
                    for nxt in lines[i + 1:]:
                        if nxt.startswith("\t"):
                            body.append(nxt)
                        else:
                            break
                    return "\n".join(body)
            raise AssertionError(f"no target {target} in Makefile")

        for target in ("verify-pi-full", "verify-vm-full"):
            recipe = recipe_for(target)
            self.assertIn("verify_invasive=true", recipe, recipe)
            self.assertIn("INVASIVE", recipe, recipe)

        for target in ("verify-pi", "verify-vm"):
            recipe = recipe_for(target)
            self.assertNotIn("verify_invasive", recipe, recipe)
            self.assertNotIn("INVASIVE", recipe, recipe)
            self.assertIn("read-only", recipe, recipe)
            self.assertIn(".PHONY", text)
            self.assertIn(f"{target}-full", text)

    def test_deploy_sh_verify_paths_are_invasive(self):
        text = DEPLOY_SH.read_text()
        self.assertEqual(
            text.count("verify_invasive=true"),
            2,
            "both the post-deploy verify and the explicit `verify` mode must "
            "run verify.yml invasively",
        )
        # the deploy/bootstrap/update invocations stay untouched
        for call in ("run_playbook bootstrap.yml", "run_playbook update.yml",
                     'run_playbook "$selected_playbook"'):
            self.assertIn(call, text, call)



class SideEffectProbeGateTests(unittest.TestCase):
    """⚑1b (11-C): every probe that plays, speaks, pauses, restarts a unit or
    writes mixer state runs only under RADIOBOX_VERIFY_INVASIVE=1.

    Every remote-exec path (run_remote_root, run_remote, ssh, curl, and the
    side-effect binaries themselves) is a catch-all stub that appends to a
    calls log, so a bare run is proven to touch NOTHING on the target — not
    merely to skip the one call a narrower stub happened to watch.
    """

    # wrapper, probe id, remote-call marker proving the side effect ran
    PROBES = (
        ("run_play_smoke_probe", "S9", "/play"),
        ("run_pause_stop_probe", "S11", "/pause"),
        ("run_listening_start_probe", "ZW4", "/listening/start"),
        ("run_piper_speak_probe", "Z7", "/speak"),
        ("run_xvf_replug_probe", "XVF2", "udevadm trigger --action=add"),
        ("run_xvf_pcm_restore_probe", "XVF3", "amixer -c Array cset numid=5"),
    )

    def run_wrapper(self, wrapper: str, invasive: bool) -> tuple[str, str]:
        import tempfile
        calls = Path(tempfile.mkdtemp()) / "calls.log"
        calls.write_text("")
        text = VERIFY_SH.read_text()
        stubs = Stubs()
        stubs.add("probe_pass", 'echo "PASS: $1"')
        stubs.add("probe_fail", 'echo "FAIL: $1"; failures=$((failures+1))')
        # Each endpoint answers with the body a healthy target returns, so
        # the invasive run must reach PASS — a probe whose own parsing is
        # broken goes red here instead of hiding behind the marker check.
        reply = (
            'case "$*" in '
            '*/play*) echo \'{"state":"playing"}\' ;; '
            '*/state*) echo \'{"state":"idle"}\' ;; '
            '*/listening/start*) echo \'{"paused":true,"state":"paused"}\' ;; '
            '*/speak*) printf \'%s\\n%s\\n\' \'{"success":true,"duration_ms":120}\' 0.4 ;; '
            '*) echo \'{}\' ;; esac'
        )
        for name in ("run_remote_root", "run_remote", "ssh", "curl",
                     "udevadm", "amixer", "systemctl"):
            stubs.add(name, f'echo "{name}: $*" >> "$CALLS"; {reply}')
        stubs.add("sleep", ":")
        # read helpers the XVF probes need to reach their trigger
        stubs.add("xvf_present", 'echo "xvf_present" >> "$CALLS"; return 0')
        stubs.add("pipewire_active_enter_monotonic", "echo $RANDOM$RANDOM")
        stubs.add("xvf_pcm_restore_target", "echo 42")
        stubs.add("xvf_pcm_value", "echo 42")
        # PW0 found no engine stall (.scratch/vm-test-suite-gaps/03).
        stubs.add("pipewire_stall_skip", "return 1")
        helpers = ""
        for helper in ("piper_speak_smoke", "orchestrator_listening_start_ready",
                       "read_remote_env_value"):
            if f"{helper}() {{" in text:
                helpers += extract_function(text, helper)
        script = (
            "failures=0; XVF_USB_ID=2886:001a; PIPER_PORT=8091; "
            "XVF_PCM_RESTORE_UNIT=radiobox-xvf3800-pcm-restore.service; "
            "XVF_REPLUG_UNIT=radiobox-pipewire-replug.service; "
            + helpers + extract_function(text, wrapper) + f"\n{wrapper}\n"
        )
        env = {"CALLS": str(calls)}
        if invasive:
            env["RADIOBOX_VERIFY_INVASIVE"] = "1"
        result = run_bash(script, stubs=stubs, env=env)
        return result.stdout + result.stderr, calls.read_text()

    def test_flag_unset_skips_and_touches_nothing_on_the_target(self):
        for wrapper, probe, marker in self.PROBES:
            with self.subTest(probe=probe):
                out, calls = self.run_wrapper(wrapper, invasive=False)
                self.assertIn(f"PASS: Probe {probe}: skipped — {SKIP_MESSAGE}", out, out)
                self.assertEqual(calls, "", f"bare run touched the target: {calls}")
                self.assertNotIn("FAIL:", out, out)

    def test_flag_set_fires_the_side_effect(self):
        for wrapper, probe, marker in self.PROBES:
            with self.subTest(probe=probe):
                out, calls = self.run_wrapper(wrapper, invasive=True)
                self.assertIn(marker, calls, out + calls)
                self.assertNotIn(SKIP_MESSAGE, out, out)
                self.assertIn(f"PASS: Probe {probe}:", out, out)
                self.assertNotIn("FAIL:", out, out)
                self.assertNotIn("command not found", out, out)

    def test_verify_sh_calls_every_gated_wrapper_and_no_raw_block(self):
        text = VERIFY_SH.read_text()
        for wrapper, probe, marker in self.PROBES:
            with self.subTest(probe=probe):
                self.assertIn(f"\n{wrapper}\n", text)
        # the side-effect calls live only inside their gated wrappers (and the
        # helpers only those wrappers call)
        body = text
        for fn in [w for w, _, _ in self.PROBES] + [
            "piper_speak_smoke", "orchestrator_listening_start_ready",
        ]:
            body = body.replace(extract_function(text, fn), "")
        body = "\n".join(
            l for l in body.splitlines() if not l.lstrip().startswith("#")
        )
        for raw in ("/play ", "/pause", "/listening/start", "/speak",
                    "udevadm trigger", "cset numid="):
            self.assertNotIn(raw, body, raw)

    def test_role_no_longer_speaks(self):
        # R:493 was the role's own Pi /speak; Z7 (gated) is the kept copy.
        self.assertNotIn("/speak", VERIFICATION_ROLE.read_text())


class PiperSpeakNullAudioTests(unittest.TestCase):
    """tts-packaging: on a null-audio guest (RADIOBOX_TTS_AUDIO_OUT=null) the
    Z7 smoke still passes on a successful synthesis/null-playback, and says
    that audible validation was skipped because no ALSA backend is present."""

    NULL_NOTE = "audible validation was skipped because no ALSA backend is present"

    def run_z7(self, audio_out: str, smoke_ok: bool) -> str:
        text = VERIFY_SH.read_text()
        stubs = Stubs()
        stubs.add("probe_pass", 'echo "PASS: $1"')
        stubs.add("probe_fail", 'echo "FAIL: $1"; failures=$((failures+1))')
        stubs.add("pipewire_stall_skip", "return 1")
        # the real reader runs; only the remote exec is stubbed, answering for
        # piper.env's RADIOBOX_TTS_AUDIO_OUT key
        stubs.add(
            "run_remote_root",
            'case "$1" in *RADIOBOX_TTS_AUDIO_OUT*/etc/radiobox/piper.env*) '
            f'echo {audio_out} ;; *) return 1 ;; esac',
        )
        smoke = ('PIPER_SPEAK_LATENCY="120ms service duration"; return 0'
                 if smoke_ok else "return 1")
        stubs.add("piper_speak_smoke", smoke)
        script = (
            "set -euo pipefail; failures=0; PIPER_LOG_HINT=loghint\n"
            + extract_function(text, "read_remote_env_value")
            + extract_function(text, "run_piper_speak_probe")
            + "run_piper_speak_probe; echo failures=$failures\n"
        )
        res = run_bash(script, stubs=stubs, env={"RADIOBOX_VERIFY_INVASIVE": "1"})
        return res.stdout + res.stderr

    # spec: tts-packaging/verifier-passes-on-null-audio-guest
    def test_null_audio_guest_passes_the_smoke_and_reports_audible_skip(self):
        out = self.run_z7("null", smoke_ok=True)
        self.assertIn("PASS: Probe Z7: Piper /speak smoke completed (120ms service duration)", out, out)
        self.assertIn(self.NULL_NOTE, out, out)
        self.assertIn("failures=0", out, out)

    def test_null_audio_guest_still_fails_a_failed_smoke(self):
        out = self.run_z7("null", smoke_ok=False)
        self.assertIn("FAIL: Probe Z7: Piper /speak smoke failed", out, out)
        self.assertIn("failures=1", out, out)

    def test_alsa_guest_does_not_claim_audible_validation_was_skipped(self):
        out = self.run_z7("alsa", smoke_ok=True)
        self.assertIn("PASS: Probe Z7: Piper /speak smoke completed (120ms service duration)\n", out, out)
        self.assertNotIn(self.NULL_NOTE, out, out)


class PiperReadOnlyAndAlsaVerifyTests(unittest.TestCase):
    """tts-packaging: a bare verify runs the Piper state checks (role tasks,
    never gated on verify_invasive, failing the play when they fail) and
    reports the Z7 /speak smoke as a skipped PASS without calling /speak; an
    invasive run on an ALSA guest POSTs /speak and prints the latency."""

    PIPER_STATE_TASKS = (
        "Check Piper service is active",
        "Check Piper /health endpoint",
        "Assert Piper /health shape",
        "Piper Quadlet passes /dev/snd only for the alsa backend",
        "Check Piper env binds the service to piper_listen_addr (loopback)",
        "Piper env audio-out matches the detected backend",
        "Check the running Piper container has /dev/snd (alsa backend)",
    )

    def role_task(self, name: str) -> str:
        text = VERIFICATION_ROLE.read_text()
        start = text.index(f"- name: {name}\n")
        end = text.find("\n- name:", start + 1)
        return text[start:] if end < 0 else text[start:end]

    def run_z7(self, invasive: bool, speak_reply: str) -> tuple[str, str]:
        import tempfile
        calls = Path(tempfile.mkdtemp()) / "calls.log"
        calls.write_text("")
        text = VERIFY_SH.read_text()
        stubs = Stubs()
        stubs.add("probe_pass", 'echo "PASS: $1"')
        stubs.add("probe_fail", 'echo "FAIL: $1"; failures=$((failures+1))')
        stubs.add("pipewire_stall_skip", "return 1")
        stubs.add(
            "run_remote_root",
            'echo "run_remote_root: $1" >> "$CALLS"; case "$1" in '
            "*RADIOBOX_TTS_AUDIO_OUT*) echo alsa ;; "
            f"*/speak*) {speak_reply} ;; *) return 1 ;; esac",
        )
        for name in ("run_remote", "ssh", "curl"):
            stubs.add(name, f'echo "{name}: $*" >> "$CALLS"; return 1')
        script = (
            "set -euo pipefail; failures=0; PIPER_PORT=8091; "
            "PIPER_LOG_HINT=loghint\n"
            + extract_function(text, "read_remote_env_value")
            + extract_function(text, "piper_speak_smoke")
            + extract_function(text, "run_piper_speak_probe")
            + "run_piper_speak_probe; echo failures=$failures\n"
        )
        env = {"CALLS": str(calls)}
        if invasive:
            env["RADIOBOX_VERIFY_INVASIVE"] = "1"
        res = run_bash(script, stubs=stubs, env=env)
        return res.stdout + res.stderr, calls.read_text()

    # spec: tts-packaging/read-only-verify-does-not-speak
    def test_bare_verify_runs_piper_state_checks_and_skips_speak(self):
        # THEN the Piper state checks run (unconditionally) and must pass
        # (a failing check fails the play: none is failed_when: false).
        for name in self.PIPER_STATE_TASKS:
            with self.subTest(task=name):
                task = self.role_task(name)
                self.assertNotIn("verify_invasive", task, task)
                self.assertNotIn("failed_when: false", task, task)
                self.assertNotIn("ignore_errors", task, task)
        # AND the /speak smoke reports the skipped PASS, calling nothing.
        out, calls = self.run_z7(
            invasive=False,
            speak_reply="printf '%s\\n%s\\n' '{\"success\":true}' 0.4",
        )
        self.assertIn(
            f"PASS: Probe Z7: skipped — {SKIP_MESSAGE}; /speak plays audio aloud\n",
            out, out,
        )
        self.assertEqual(calls, "", calls)
        self.assertIn("failures=0", out, out)

    def test_alsa_guest_invasive_verify_speaks_and_prints_latency(self):
        out, calls = self.run_z7(
            invasive=True,
            speak_reply="printf '%s\\n%s\\n' "
                        "'{\"success\":true,\"duration_ms\":137}' 0.4",
        )
        self.assertIn("-X POST http://127.0.0.1:8091/speak", calls, calls)
        self.assertIn(
            "PASS: Probe Z7: Piper /speak smoke completed (137ms service duration)\n",
            out, out,
        )
        self.assertIn("failures=0", out, out)


class TestAllGateTests(unittest.TestCase):
    def test_vm_gate_runs_verify_playbook_invasively(self):
        # `make test-vm` / `test-all` is the only automated proof of recovery
        # (Probe J/K/L, ZW6). 11-C: the state checks live in the verification
        # role now, so the gate runs the playbook (= make verify-vm-full), not
        # verify.sh directly — which would silently drop every state check.
        text = (REPO_ROOT / "deploy/test-all.sh").read_text()
        self.assertNotIn('bash "$REPO_ROOT/deploy/satellite/verify.sh"', text)
        line = next(
            l for l in text.splitlines()
            if "ansible-playbook verify.yml" in l and not l.lstrip().startswith("#")
        )
        self.assertIn("-e target=laptop_vms", line)
        self.assertIn("-e verify_invasive=true", line)
        self.assertIn("--limit radiobox-vm", line)
        self.assertIn("deploy/ansible", line)



class WakewordEnvFixturePrecheckTests(unittest.TestCase):
    """.scratch/vm-test-suite-gaps/02: a leaked fixture-mode wakeword.env is one
    named failure, not a set of unrelated ZW failures; no site uses /tmp."""

    def setUp(self):
        self.text = VERIFY_SH.read_text()

    def _run(self, wake_input: str, invasive: bool = True) -> subprocess.CompletedProcess:
        stubs = Stubs()
        stubs.add("read_remote_env_value", f"echo {wake_input}")
        stubs.add("orchestrator_listening_start_ready", "return 1")
        stubs.add("wakeword_fixture_roundtrip_probe", "return 1")
        stubs.add("pipewire_stall_skip", "return 1")
        script = (
            "set -euo pipefail; failures=0; "
            "probe_pass() { printf 'PASS %s\\n' \"$1\"; }; "
            "probe_fail() { printf 'FAIL %s\\n' \"$1\"; failures=$((failures+1)); }; "
            "ORCHESTRATOR_LOG_HINT=x; WAKEWORD_LOG_HINT=x; WAKEWORD_ENV_IN_FIXTURE=0\n"
            + extract_function(self.text, "run_wakeword_env_fixture_precheck")
            + extract_function(self.text, "run_listening_start_probe")
            + extract_function(self.text, "run_wakeword_fixture_probe")
            + "run_wakeword_env_fixture_precheck; run_listening_start_probe; "
            "run_wakeword_fixture_probe; echo failures=$failures\n"
        )
        env = {"RADIOBOX_VERIFY_INVASIVE": "1"} if invasive else {}
        return run_bash(script, stubs=stubs, env=env)

    def test_fixture_env_is_one_named_failure(self):
        out = self._run("fixture").stdout
        fails = [l for l in out.splitlines() if l.startswith("FAIL")]
        self.assertEqual(len(fails), 1, out)
        self.assertIn("wakeword.env in fixture mode", fails[0])
        self.assertIn("failures=1", out)

    def test_live_env_runs_the_zw_probes(self):
        res = self._run("alsa")
        out = res.stdout + res.stderr
        self.assertNotIn("wakeword.env in fixture mode", out)
        self.assertIn("Probe ZW4", out)
        self.assertIn("Probe ZW6", out)

    def test_bare_run_keeps_the_skipped_passes_and_names_the_leak(self):
        # pi-deployment spec: a bare run reports ZW4/ZW6 as passes marked
        # skipped, naming the flag -- a leaked env must not hide them.
        out = self._run("fixture", invasive=False).stdout
        self.assertIn("PASS Probe ZW4: skipped", out)
        self.assertIn("PASS Probe ZW6: skipped", out)
        fails = [l for l in out.splitlines() if l.startswith("FAIL")]
        self.assertEqual(len(fails), 1, out)
        self.assertIn("wakeword.env in fixture mode", fails[0])

    def test_zw6_surfaces_the_helpers_restore_failure(self):
        # The swap helper's loud restore/assert lines go to the remote stderr;
        # ZW6 must carry them into its failure, not a generic log hint.
        start = self.text.index("wakeword_fixture_roundtrip_probe() {")
        end = self.text.index('\n  return "$status"\n}\n', start) + len('\n  return "$status"\n}\n')
        stubs = Stubs()
        stubs.add("read_remote_env_value", "echo alsa")
        stubs.add("wait_for_resolver_vpn_ready", "return 0")
        stubs.add("asr_reachable", "return 0")
        stubs.add("best_effort_remote_stop_playback", "return 0")
        stubs.add("pipewire_stall_skip", "return 1")
        stubs.add("run_remote_root",
                  'case "$1" in "test -f"*) return 0;; esac; '
                  "echo remote-stdout; "
                  "echo '✗ wakeword.env is still in fixture mode after restore' >&2; return 1")
        script = (
            "set -euo pipefail; failures=0; "
            "probe_pass() { printf 'PASS %s\\n' \"$1\"; }; "
            "probe_fail() { printf 'FAIL %s\\n' \"$1\"; failures=$((failures+1)); }; "
            "WAKEWORD_LOG_HINT=loghint; WAKEWORD_ENV_IN_FIXTURE=0\n"
            + self.text[start:end]
            + extract_function(self.text, "run_wakeword_fixture_probe")
            + "run_wakeword_fixture_probe\n"
        )
        res = run_bash(script, stubs=stubs, env={"RADIOBOX_VERIFY_INVASIVE": "1"})
        fails = [l for l in res.stdout.splitlines() if l.startswith("FAIL")]
        self.assertEqual(len(fails), 1, res.stdout + res.stderr)
        self.assertIn("Probe ZW6", fails[0])
        self.assertIn("still in fixture mode after restore", fails[0])

    def test_precheck_runs_before_the_zw_probes(self):
        pre = self.text.index("\nrun_wakeword_env_fixture_precheck\n")
        self.assertLess(pre, self.text.index("\nrun_listening_start_probe\n"))
        self.assertLess(pre, self.text.index("\nrun_wakeword_fixture_probe\n"))

    def test_no_swap_site_uses_a_tmp_bak(self):
        # Split literal: this file must not match the acceptance grep itself.
        out = subprocess.run(["grep", "-rnI", "radiobox-wakeword" + ".env.bak",
                              str(REPO_ROOT / "deploy")], capture_output=True, text=True)
        self.assertEqual(out.stdout, "")
        self.assertIn("with_fixture_wakeword_env verify-zw6", self.text)

if __name__ == "__main__":
    unittest.main()
