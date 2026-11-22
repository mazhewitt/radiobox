# Run 4 capabilities: write the missing tests (160 gaps across 10 keep-alive and infrastructure capabilities)

Status: ready-for-human (escalated 2026-11-22, scratch-loop: two attempts failed) — was: unit U04 landed 2026-11-22; ready-for-agent, remaining units per TEST-GAPS.md — was: ready-for-agent (2026-11-22 — Maz: "test gaps can be ready for agent". Multi-unit: one group of gaps per iteration, see "Unit size and landing", in the order below. Offline-verifiable, clear test surface, no design decisions)
Priority: medium (the 5 major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 4)

The list, with the code location and the target test file for each gap, is in
`.scratch/spec-traceability/TEST-GAPS.md`, one section per capability. That
file is generated; this ticket is the work order for the 10 capabilities run 4
covered.

Many of these scenarios are about rendered deployment files (Quadlet units, env
files, Ansible tasks). The usual test is a render-and-assert against the
template, in the style of the existing tests under `deploy/` and
`scripts/tests/` (see `deploy/TESTING.md`). Never run a playbook against the Pi
or the NAS from this ticket. Do not render with `ansible -c local -m template`
against a real inventory host: it poisons the facts cache for the next
`make deploy-vm` (clear `/tmp/ansible-facts` if you must).

## Order

Work the gaps. First every major gap, taking the
capabilities in this order and, within a capability, the order `TEST-GAPS.md`
lists them. Then the minor gaps, in the same capability order.

1. `container-self-healing` — 8 gaps, 3 major, of which 3 have no test at all
2. `content-resolution-service` — 22 gaps, 1 major, of which 0 have no test at all
3. `pi-deployment` — 30 gaps, 1 major, of which 1 have no test at all
4. `latency-observability` — 28 gaps, 0 major, of which 0 have no test at all
5. `browser-control` — 35 gaps, 0 major, of which 0 have no test at all
6. `device-health` — 10 gaps, 0 major, of which 0 have no test at all
7. `network-isolation` — 11 gaps, 0 major, of which 0 have no test at all
8. `resolver-packaging` — 8 gaps, 0 major, of which 0 have no test at all
9. `vm-service-health` — 4 gaps, 0 major, of which 0 have no test at all
10. `inference-warmth` — 4 gaps, 0 major, of which 0 have no test at all

Skip a gap whose scenario can only be proven on real hardware or a running
systemd; note it under Comments.

## Rules for every unit

- **Mutation-test the new test.** Break the code path it claims to cover,
  confirm it goes red, restore the code byte-for-byte, confirm green. A test
  that has not been seen to fail does not count.
- **A new test that fails on unchanged code is not a test gap.** "The code
  implements it" was a judgement from reading the code. If the honest test is
  red, stop, do not adjust the test to pass, set this unit aside with a note
  under Comments, and report it: the scenario goes back to adjudication as an
  out-trade.
- **Link it.** Put `// spec: <scenario id>` above the test and add the ledger
  row as verified by mutation:
  `python3 scripts/spec_trace.py apply --by <who> <links file>` then
  `python3 scripts/spec_trace.py promote --method mutation --by <who> <scenario id>`.
  A links file is `{"capability": ..., "chunk": ..., "rows": [{"scenario_id",
  "verdict": "linked", "tests": [{"file", "test_name", "line"}], "reason"}]}`
  (`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).
- Regenerate the list afterwards:
  `python3 .scratch/spec-traceability/tools/gen_test_gaps.py`.
- Do not edit `openspec/specs/` from this ticket. If a scenario turns out to be
  wrong, that is an out-trade for the main session.

## Unit size and landing (changed 2026-11-22)

A unit is a group of gaps for one capability that go in the same test file,
not a single gap; the run that works this ticket lists its units. One gap per
iteration would take the loop hundreds of hours.

When a unit lands, do not change the Status line and do not mark this ticket
done: it stays `ready-for-agent` until its part of `TEST-GAPS.md` is empty. Add
one Comments entry per unit naming the scenarios linked and the scenarios set
aside (red on unchanged code, or provable only on hardware), with the reason.
Regenerate `TEST-GAPS.md` and commit it with the unit.

## Comments

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): unit U04, container-self-healing

Linked and promoted as mutation-tested:
- container-self-healing/a-hung-health-handler-does-not-freeze-the-probe: two tests in deploy/_lib/tests/test_quadlet_healthcheck_stanza.py. `test_template_curl_aborts_with_failure_against_a_hung_handler` runs each template's own HealthCmd curl (orchestrator, resolver, piper) against a local socket that accepts and never replies, and asserts curl exits 28 before HealthInterval. Mutation: removing `--max-time 10` from radiobox-resolver.container.j2 turned it red ("probe still blocked after HealthInterval=15s"). `test_probe_is_time_bounded_within_interval_and_kills_on_failure` is the text check. Limit: "health timer continues to fire" is proven as "probe ends before next interval", not via a real Podman timer.
- container-self-healing/vpn-degraded-resolver-is-not-restarted: resolver/tests/unit/healthDegradedStays200.test.ts (real /health via Fastify inject, VPN down + browser crashed, asserts 200, HealthCmd probes /health not /status, HealthOnFailure=kill).

Test seam (no behaviour change): GET /health moved from resolver/src/index.ts into exported registerHealthRoute(app) in resolver/src/health.ts.
Critic finding (hung-handler linked on text-only test) fixed with the socket test. Traceability applied, baseline updated, TEST-GAPS.md regenerated; scan --gate and make test-local exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop escalation)

Two attempts failed. The implementer returned blocked: "Set aside: hardware/live-only. Three of the four clauses (units return to active, /health vpn.connected=true and detected_country=GB, restart counter goes up by exactly one) and the WHEN (a runtime healthcheck kill and recreate) cannot be asserted offline. The implementation evidence is radiobox-gluetun.container.j2:107 (ExecStartPost) and :102 (Upholds appears only in a comment)." No code changes were left in the tree (jj diff was empty).

### 2026-11-22 — scratch-loop escalation (two attempts failed)

Attempt 1: confirmed critic finding (major). Scenario tagged as fully linked, but the test proves only part of its THEN clause ('orchestrator starts with Hue control available') in deploy/_lib/tests/test_hue_app_key_provisioning.py. Scenario openspec/specs/pi-deployment/spec.md:464 has THEN 'Ansible renders the app_key JSON to the configured mount path with mode 0640 AND the orchestrator starts with Hue control available, no manual file copy required'. The tagged test (lines 33-63) only greps the Jinja source (env_rendering/tasks/main.yml:593-605, orchestrator.env.j2:104, the Quadlet Volume line). Nothing renders the payload and checks it against the orchestrator reader HueAppKey::load (crates/radiobox-orchestrator/src/skills/control_lights/hue.rs:49-65: app_key String, bridge_ip IpAddr, empty app_key bails), and nothing checks Hue control comes up. A Rust struct rename or bridge_ip type change would leave the test green while Hue degrades to 'app_key missing/unparseable' (init.rs:124-125) on a fresh Pi. The ledger row and baseline removal still claimed full proof.
Suggested: Option 1: render the copy task's `content` expression with fake key and IP (jinja2 plus json.dumps, matching Ansible's to_json; no playbook or inventory), write to a fixture, and add a Rust test (pattern: init_tests.rs:56 unreachable_bridge_no_cache_degrades_and_registers_zone) asserting HueAppKey::load accepts that shape; tag both tests, keep ledger/baseline entries. Option 2: remove the `# spec:` tag, ledger row and baseline deletion, and set the scenario aside as live-only.

Attempt 2: blocked on the same confirmed critic finding (identical to attempt 1).

The working tree was clean at escalation; nothing to revert.
