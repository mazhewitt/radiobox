# Three minor defects found while writing the missing tests (lanes run 2)

Status: done (implemented 2026-11-24) — was: ready-for-agent — units 1, 2 landed 2026-11-24; remaining: unit 3 — was: ready-for-agent (2026-11-23 — three independent units, each specified and offline-verifiable; do one per iteration)
Priority: low
Reported: 2026-11-23
Reporter: claude (test-gap lanes run 2, workflow run `wf_f42de7ee-56b`; evidence per scenario in `.scratch/spec-traceability/SET-ASIDE.tsv`)

In each unit the spec is right and the code does not do it: an honest test
was red on unchanged code. Do not edit `openspec/specs/` from this ticket.

For every unit: failing test first, mutation-test it, tag the test with the
scenario id, record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`, and remove the scenario's line from
`SET-ASIDE.tsv`.

## Unit 1 — the resolver logs stream URLs at INFO

Scenario: `content-resolution-service/play-pause-stop-state-do-not-return-stream-urls`.

The spec says no resolver log line for the playback endpoints includes a
stream URL at INFO or above. `attachMpvOutputCapture`
(`resolver/src/mpvProcess.ts:102`) logs every mpv output line unredacted as
`mpv_line`, at level 30 for stdout and 40 for stderr. mpv is started with no
`--msg-level` or quiet flag, so its `Playing: <url>` line is logged for every
`/play`. The response-body clause already holds (the `onSend` hook at
`resolver/src/playRoute.ts:84` strips `stream_url`).

Build: replace any `http://` or `https://` URL in the line with a fixed marker
before it is logged. Keep the rest of the line: it is there for diagnosis. Do
not silence mpv.

Test surface: resolver vitest with the fake mpv child. Feed
` (+) Playing: https://x.invalid/r4.m3u8` on the child's stdout and on its
stderr, capture `process.stderr`, and assert the `mpv_line` is logged without
the URL. No contract change. Needs a resolver deploy to take effect.

## Unit 2 — the verify playbook does not say which side failed

Scenario: `network-isolation/verify-script-checks-source-and-generated-unit-presence`.

The spec says failures are reported with diagnostics that point to the missing
Quadlet source or to the failed generated service. In
`deploy/ansible/roles/verification/tasks/main.yml`:

- "Check Gluetun service is active" (`:18`) and "Check Chromium service is
  active" (`:30`) are a bare `failed_when` with no message. Only the resolver
  has a service-side `fail_msg` (`:42`).
- "Assert Quadlet Image= refs are present" (`:478`) is the source-side check,
  but its `fail_msg` tells the reader to inspect `journalctl -u <unit>` and
  `podman logs`, which are service-side.
- The generator-output check (Probe N, `:490`) is a bare `systemctl cat | grep`
  with no message.

Build: give gluetun and chromium the same register-then-assert shape as the
resolver; make the source-side message name the missing or wrong
`/etc/containers/systemd/<unit>.container` and the role that installs it; give
Probe N a message that says the unit is not Quadlet generator output.

Test surface: `deploy/_lib/tests/` (parse the YAML, as
`test_network_isolation_verify_role_gates.py` does). Assert on the parsed
task's `fail_msg`, not on raw file text: a comment must not satisfy the test.

## Unit 3 — the Loki delivery check is not tied to the source host

Scenario: `log-aggregation/deploy-verification-confirms-end-to-end-delivery`.

The spec says verification confirms a recent log line **from the source host**
is queryable. The query in
`deploy/ansible/roles/verification/tasks/main.yml:919` is
`{unit="radiobox-orchestrator.service"}` with no `host` matcher, although
`config.alloy.j2:49-50` promotes `__journal__hostname` to the `host` label.
Any other host shipping orchestrator lines to the same Loki satisfies it.

Build: add `host="<the target's journal hostname>"` to the query. Use the
hostname the journal reports on the target (an Ansible fact), not the
inventory name, unless they are shown to be equal for the Pi.

Not part of this unit: the scenario also says "failing the deploy otherwise",
and the verification role runs from `verify.yml`, not from `update.yml`. That
is how every verify probe works; leave it.

Test surface: `deploy/_lib/tests/`, on the parsed task's `cmd`.

## Comments

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — unit 1 landed

Unit 1 of ticket 27 is done. attachMpvOutputCapture now replaces every http:// or https:// URL in each mpv stdout and stderr line with the marker [stream-url] before logging it. The regex is /https?:\/\/[^\s'"<>]+/gi, so the URL match stops at whitespace and quote marks and keeps the surrounding quotes. The rest of the line, the log levels and the fields are unchanged, and mpv is not silenced.

TDD: test written first; it failed because the URL appeared in the captured stderr write; with the redaction it passes. That red run against the unredacted code is the mutation check (1 mutation inside the diff, all red).

Files: resolver/src/mpvProcess.ts, resolver/tests/unit/mpvOutputCapture.test.ts (new; "redacts stream URLs from mpv stdout/stderr lines but keeps the rest of the line"), traceability/ledger.tsv, traceability/baseline.txt, .scratch/spec-traceability/SET-ASIDE.tsv (row removed). The test calls the function with a fake child process and spies on process.stderr.write; covers stdout (30), stderr (40), a quoted URL, a URL split across chunks, and flush of an unterminated line on 'end'.

Gate: make test-local exit 0. No contract change, no openspec/specs edits. Deferred: the fix needs a resolver deploy to take effect (human step, not run). Units 2 and 3 remain.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — unit 2 landed

Unit 2 done. Gluetun and chromium use register-then-assert like the resolver; Probe M's fail_msg names the missing or wrong /etc/containers/systemd/<unit>.container and the quadlet_install role; Probe N says the unit is not Quadlet generator output. Critic finding fixed: the three service asserts run before Probe M, so their fail_msgs now branch on LoadState == 'not-found' (names the source path, the quadlet_install role and its template, says re-run the deploy) versus service-side advice (journalctl -u, podman logs). Pass/fail conditions unchanged.

Tests: deploy/_lib/tests/test_network_isolation_verify_script_checks_source_and_generated_unit_presence.py (ServiceSideDiagnosticsTests asserts the not-found branch for gluetun/chromium/resolver). Mutation: 4 mutants, all killed. Ledger row, baseline line dropped, SET-ASIDE row removed, TEST-GAPS regenerated. Gate: make test-local exit 0; spec_trace scan --gate clean. No playbook run. Unit 3 remains.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — unit 3 landed

Unit 3 of ticket 27 is done. Deploy verification's Loki check now only counts orchestrator log lines from the host being verified. The query in the task "Log shipping: a recent log line from this host is queryable in Loki (when enabled)" is now `{unit="radiobox-orchestrator.service",host="{{ ansible_nodename }}"}`. It used to match the orchestrator unit on any host.

I used the `ansible_nodename` fact because it is the host's `uname` name, which is the name the journal records and Alloy turns into the `host` label. I did not use the inventory name; nothing in the role shows the inventory name equals the Pi's journal hostname.

Test: deploy/_lib/tests/test_log_aggregation_deploy_verification_delivery_host_scoped.py::DeliveryQueryScopedToSourceHost::test_query_matches_orchestrator_unit_on_this_hosts_journal_hostname. It reads the task's `cmd` from the YAML, so a comment cannot satisfy it. It failed before the fix and passes after. Mutation: 1 mutation inside the diff (matcher removed, swapped to inventory_hostname, or moved to a comment), all red.

Traceability: scenario log-aggregation/deploy-verification-confirms-end-to-end-delivery linked (apply), promoted (mutation), dropped from baseline.txt and SET-ASIDE.tsv; TEST-GAPS.md regenerated (126 set aside). Gate: make test-local exit 0. Nothing deferred; no playbook run.
