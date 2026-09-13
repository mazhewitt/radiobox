## 1. Synthetic ranker liveness probe + `/health` block

- [x] 1.1 Failing tests first (unit, `src/ranker_probe.rs`): probe reports healthy against
      a stubbed Ollama that answers with a valid in-range index; degraded on a transport
      error, on malformed JSON, and on an out-of-range index — three separate tests,
      because the whole point is distinguishing "answered wrong" from "didn't answer".
      Plus degraded on an explicit `null` index (D3).
- [x] 1.2 Implement `probe_once` over the REAL `radiobox_voice::ranker::rank_candidates`
      with a fixed two-candidate list and an unambiguous query. No reimplementation of any
      part of the ranking call.
- [x] 1.3 Failing test first: the background loop does not fire its first probe at t=0
      (D5) and records an outcome after the initial delay. Implement `run_ranker_probe`
      with `RADIOBOX_RANKER_PROBE_INTERVAL_SECS` (default 900) and
      `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS` (default 60).
- [x] 1.4 Spawn the loop in `run_server`, alongside the existing warm-inference task.
- [x] 1.5 Failing test first (integration): hitting `/health` N times calls the LLM
      **zero** times. Pins D1 — must fail loudly if someone inlines the probe into the
      handler. Implement the `ranker` block as a cached in-memory read in `get_health`.
- [x] 1.6 Failing test first (integration): a degraded probe leaves `/health` returning
      its normal success response with the block reporting `degraded`. Pins D2, the
      restart-storm rule.
- [x] 1.7 Failing test first (integration): a never-run probe (`status: "unknown"`,
      `last_probe_at: null`) is distinguishable from a passed one (`status: "ok"` with a
      timestamp).
- [x] 1.8 Mutation-check both design-pinning tests: inline the probe into the handler →
      1.5 fails; let the degraded block flip the status → 1.6 fails.
- [x] 1.9 Failing test first: a boot-wiring smoke test that starts `run_server` against a
      stub Ollama and asserts `/health`'s `ranker.status` goes `unknown` → `ok` on its own.
      Every other test in this change stays green if the `tokio::spawn(run_ranker_probe(..))`
      line is deleted, which is the alive-but-dead class this change exists to close applied
      to the probe's own wiring. Lives in its own test binary because it mutates
      process-wide env and then awaits.
- [x] 1.10 Render `RADIOBOX_RANKER_PROBE_INTERVAL_SECS` and
      `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS` in `orchestrator.env.j2` with defaults
      matching the code (900 / 60). Without this the spec's "overridable by environment
      variable" is only true for someone bypassing the deployment model, since Ansible
      re-renders that file on every `update.yml` (D7).
- [x] 1.11 Failing tests first: the compiled-in cadence defaults with the vars unset, and
      `0` / non-numeric values falling back to the default rather than reaching
      `tokio::time::interval`, which panics on a zero period.
- [x] 1.12 `cargo test -p radiobox-orchestrator`, `make test-local`, and
      `npx openspec validate --strict` green. `make test-local` requires no live Ollama —
      every probe test drives a local stub.

**Pre-existing gate failure, not introduced here:** `cargo clippy --all-targets -- -D
warnings` exits 101 on three lints in files this change does not touch —
`radiobox-common/src/skill_prompts.rs:1027` (empty line after doc comment),
`radiobox-asr-client/build.rs:13` (deprecated `tonic_build::compile`), and
`radiobox-voice/spike/router_race/src/main.rs:319` (`Iterator::last` on a
`DoubleEndedIterator`). These look like clippy 1.96 lint drift against a tree last linted
on an older toolchain. Because those three crates fail to compile under `-D warnings`, a
package-scoped `cargo clippy -p radiobox-orchestrator` cannot get past them either; running
without `-D warnings` reports zero diagnostics naming any file in this change. Fixing them
is a separate change — this tree is one prod deploys ship from, so unrelated edits do not
belong in it.

## 2. Follow-ups, deliberately not in this change

**Hoisted 2026-09-13 at archive time** to `.scratch/inference-liveness-probes/01–04`
(one file each, triaged) so the change could close. Prod state at archive: Pi
`/health.ranker` = `{status: ok, last_probe_at: 2026-09-13T12:43:32Z}`, probing every 15 min.

- [x] 2.1 (→ scratch 01) Alert on a degraded probe from the Grafana stack (`log-aggregation`), which is a
      much faster signal than 24 h of fallback counting.
- [x] 2.2 (→ scratch 02) Read the `ranker` block in `deploy/satellite/health-check.sh` and check it in
      `deploy/ansible/verify.yml` post-deploy.
- [x] 2.3 (→ scratch 03) Same treatment for the scoped intent-extraction call and the picker, both of
      which can degrade silently in ways their process-liveness says nothing about.
- [x] 2.4 (→ scratch 04) `warm_inference_services`' spawn in `run_server` has the same boot-wiring blind
      spot task 1.9 closed for the probe: delete it and nothing fails. Task 1.9 established
      that `run_server` *is* testable in-process (claim a free port, hand it to the config,
      poll the real endpoint), so the pattern is now available — the warm-up spawn should
      get an equivalent smoke test.
