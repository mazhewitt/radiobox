# Three spec/decision gaps shipped as "minor" critic findings in scratch-loop run wf_6a0ee820-7d0

Status: code landed 2026-10-03, Pi journal single-line warmup.ended check outstanding (human, after next deploy) — was: ready-for-agent
Reported: 2026-10-01
Reporter: Claude (retro of scratch-loop run `wf_6a0ee820-7d0`, Maz agreed to file)
Severity: low. Observability and test-guard gaps; no user-facing behaviour changes.

## Background

The critics found all three during the 2026-10-01 run but graded them `minor`,
and the workflow drops minors before the fix round, so they landed. Each one
contradicts a spec requirement or a recorded decision. That class is now a
`major` floor in `scratch-loop.js` `criticPrompt` (commit `767e80ce`), so new
runs get a fix round for it. These three predate the floor.

The three are independent. Each one is a few lines plus a test.

## A. `wake.dispatch` reports `ok: true` on a non-2xx, non-error response

- **Code:** `satellite/src/dispatch.py:92` sets `span_attrs["ok"] = False` only
  when `resp.status_code >= 400`.
- **Spec:** `openspec/specs/latency-observability/spec.md:118`, scenario
  "Dispatch span captures network round-trip": "`ok` is true on HTTP 2xx,
  false otherwise".
- **Decision:** match the spec. `ok` is false for any status outside 200–299.
  Whether the 1xx/3xx path should also log at warning, like ≥ 400, is up to the
  implementer; keep the existing ≥ 400 log text.
- **Test:** in `satellite/tests/test_span_propagation.py` (where the `wake.dispatch` span tests live), call `dispatch()` with a stubbed 3xx (e.g. 304)
  response asserting the emitted `wake.dispatch` span has `ok: false`. It must
  fail on today's code.
- Critic source: `agent-afa40a8f840a67907` (spec-and-tests lens, item
  `satellite-dispatch-span-turn-id/01`).

## B. Warm-up logging drops stderr when `pw-play` exits 0

- **Code:** `satellite/src/warmup.py` `_reap_warmup`. With `rc == 0` it logs
  `warmup.ended rc=0 dur_ms=…` and discards `err`. Stderr is logged only on the
  `rc != 0` branch (`warmup.failed`).
- **Decision being contradicted:** the decision table in sibling
  `.scratch/wake-warmup-boop-race/02-cold-late-boop-still-swallowed-after-long-idle.md`
  (the row "`pwplay_rc != 0` or stderr non-empty → The poke itself fails after
  idle … that's what 03's logging would show in prod") needs a non-empty stderr
  on a 0 exit to be visible.
- **Decision:** on `rc == 0` with non-empty stderr, log the same tail on the
  `warmup.ended` line (`warmup.ended rc=0 dur_ms=%d stderr=%s`). An empty stderr
  keeps today's line unchanged. In both branches, replace newlines in the tail
  with ` | ` so one log call stays one journald/Loki line: today a multi-line
  PipeWire message splits, and only the first line carries the
  `warmup.failed` prefix (second critic minor, `agent-a0b30ae1a240f5e7d`).
- **Test:** extend `satellite/tests/test_warmup_end_logging.py`. A stub process exiting 0
  with stderr `"a\nb"` logs one `warmup.ended` record containing `a | b`; one
  exiting 0 with empty stderr logs exactly today's text.
- Critic source: `agent-a0b30ae1a240f5e7d` (couplings-and-deploy lens, item
  `wake-warmup-boop-race/03`).
- Coupling: `wake-warmup-boop-race/02` (gate probe running on the Pi) reads
  these lines. Keep the `warmup.ended` / `warmup.failed` / `warmup.superseded`
  prefixes and the `rc=` / `dur_ms=` fields byte-identical.

## C. The resolver turn-header guard only scans a fixed file list

- **Code:** `crates/radiobox-orchestrator/src/resolve/mod.rs`,
  `mod resolver_request_guard`. `SOURCES` is a hard-coded list of ten
  `include_str!` entries, so a new `resolve/foo.rs` that calls
  `client.post(&url)` directly is never scanned. Its doc comment also still says
  "`search.rs` is excluded: it is being deleted by
  `.scratch/bbc-search-endpoint-missing/01`". That file is gone (`3c36ad48`).
- **Decision being contradicted:**
  `.scratch/turn-audit-orchestrator-join-gap/01-turns-with-no-orchestrator-activity.md:57-59`,
  "Fix the structure … so a new module can't forget".
- **Decision:** make the guard enumerate `src/resolve/*.rs` at test time
  (`std::fs::read_dir` from `env!("CARGO_MANIFEST_DIR")`). Exempt `mod.rs`,
  where `resolver_request` itself lives, and any file with no HTTP client use,
  by an explicit allowlist with a reason per entry. Delete the stale `search.rs`
  sentence.
- **Test:** the guard is the test. Prove it by temporarily adding a
  `resolve/zz_probe.rs` with a bare `client.get(` (not declared as a module)
  and confirming the guard goes red, then removing it.
- Critic sources: `agent-ac2ea3f2f0d7d35a4` and `agent-ad58608d8235b303a`
  (both lenses, item turn-audit Unit A); `agent-ac9f43de0a0c26564` (stale
  comment, item `bbc-search-endpoint-missing/01`).

## Out of scope

- `sounds/manifest.toml:407,413` still label two eval clips with the retired
  `search_bbc_sounds`. The voice eval needs live Ollama and is not in the gate,
  so these are graded minor and left alone. Fold them in only if you are
  already editing the manifest.
- Recording dropped minors in issue comments. Considered and declined
  2026-10-01 (Maz): minors stay dropped, and the severity floor is the fix.

## Acceptance

- A, B and C each have a test that fails on today's `main` and passes after.
- `make test-local` green.
- Pi check (human, after the next routine deploy): one `warmup.ended` line in
  the satellite journal, still single-line.

## Comments

- 2026-10-03 (scratch-loop, opus-implementer + adversarial-critic): landed.
  - A: `dispatch.py` marks `wake.dispatch` `ok=False` for any status outside
    200-299. The existing warning log text is unchanged and now also fires for 1xx/3xx.
  - B: `warmup.py` has a new `_stderr_tail` helper (last 300 chars, newlines joined
    with " | "). `warmup.ended rc=0` appends ` stderr=<tail>` only when stderr is
    non-empty; with empty stderr the line is byte-identical to before.
    `warmup.failed` is flattened to one line. Prefixes and `rc=`/`dur_ms=` unchanged.
  - C: `resolver_request_guard` enumerates `src/resolve/*.rs` via
    `read_dir(CARGO_MANIFEST_DIR)` with a reasoned ALLOWLIST (mod.rs, contracts.rs,
    envelopes.rs, errors.rs). A self-check confirms every allowlisted file exists;
    a sanity test confirms the known HTTP modules are scanned. Stale `search.rs`
    sentence deleted.
  - Files: satellite/src/dispatch.py, satellite/src/warmup.py,
    crates/radiobox-orchestrator/src/resolve/mod.rs, satellite tests.
  - Tests added: test_span_propagation.py::TestDispatchAsyncSpan::test_redirect_status_marks_span_not_ok;
    test_warmup_end_logging.py::{test_ended_with_multiline_stderr_logs_flattened_tail,
    test_ended_with_empty_stderr_is_unchanged, test_failed_multiline_stderr_is_one_line};
    resolve::resolver_request_guard::{allowlist_names_only_existing_files, scans_the_known_http_modules}.
  - Red/green: the 3 new Python tests failed first, then passed. For C, a temporary
    probe file containing `client.get(` was caught by the guard, then removed.
  - Mutation testing: 6 mutations inside the diff, all red.
  - Gate: `make test-local` exit 0.
  - Deferred: Pi journal single-line `warmup.ended` check (human tail, after the next deploy).
