# Run 5 capabilities: write the missing tests (103 gaps across the last 13 capabilities)

Status: unit U06 (content-aware-eq https-is-preferred-with-http-fallback) landed 2026-11-22; remaining: other units still in TEST-GAPS.md — was: ready-for-agent (2026-11-22 — Maz: "test gaps can be ready for agent". Multi-unit: one group of gaps per iteration, see "Unit size and landing", in the order below. Offline-verifiable, clear test surface, no design decisions)
Priority: medium (the 1 major gap), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 5)

The list, with the code location and the target test file for each gap, is in
`.scratch/spec-traceability/TEST-GAPS.md`, one section per capability. That
file is generated; this ticket is the work order for the 13 capabilities run 5
covered.

The one major gap is `content-aware-eq/https-is-preferred-with-http-fallback`:
no test covers the HTTPS-first path with a self-signed certificate, which is
the only path the production amplifier serves. Do it first.

`log-aggregation` has 27 gaps and they are nearly all about Grafana alert
rules and Loki queries shipped as YAML. The test is a parse-and-assert on the
rule files; nothing here may contact the NAS.

## Order

Work the gaps, taking the capabilities in this order and,
within a capability, the order `TEST-GAPS.md` lists them.

1. `content-aware-eq` — 9 gaps, 1 major, of which 1 have no test at all
2. `mcp-tool-surface` — 8 gaps, 0 major, of which 0 have no test at all
3. `activations-buffer` — 13 gaps, 0 major, of which 0 have no test at all
4. `turn-audit` — 12 gaps, 0 major, of which 0 have no test at all
5. `log-aggregation` — 27 gaps, 0 major, of which 0 have no test at all
6. `test-harness` — 11 gaps, 0 major, of which 0 have no test at all
7. `orchestrator-packaging` — 6 gaps, 0 major, of which 0 have no test at all
8. `tts-packaging` — 6 gaps, 0 major, of which 0 have no test at all
9. `spotify-dev-mock` — 3 gaps, 0 major, of which 0 have no test at all
10. `xvf-audio-profile` — 3 gaps, 0 major, of which 0 have no test at all
11. `asr-server` — 2 gaps, 0 major, of which 0 have no test at all
12. `wakeword-packaging` — 2 gaps, 0 major, of which 0 have no test at all
13. `vm-service-packaging` — 1 gaps, 0 major, of which 0 have no test at all

Skip a gap whose scenario can only be proven on real hardware or a running
service; note it under Comments.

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

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) unit U06: content-aware-eq

Linked: content-aware-eq/https-is-preferred-with-http-fallback by eq::tests::self_signed_https_speaker_is_used_without_http_fallback (crates/radiobox-orchestrator/src/eq.rs:544, spec tag at :542). The test starts a real self-signed TLS listener on loopback serving both schemes on one port, peeks the first byte of each connection to count plaintext ones, and asserts apply_eq returns true, zero plaintext connections, exactly two TLS requests, in order EQOn then EQLoad.
Mutation checks (0 mutations inside the diff left green): http-first scheme order turned it red; danger_accept_invalid_certs(false) turned it red; both restored, green.
Files: eq.rs, orchestrator Cargo.toml (dev-deps tokio-rustls 0.26 ring, rustls-pki-types 1), Cargo.lock, committed cert/key fixtures in crates/radiobox-orchestrator/tests/fixtures/tls/ (rcgen not in lockfile), traceability ledger (verified/mutation) + baseline, regenerated TEST-GAPS.md. No production code changed.
Gate: make test-local exit 0; all 11 eq tests pass; scan --gate exit 0.
Deferred: proves HTTPS-without-fallback against a loopback self-signed server, not the real A10.
