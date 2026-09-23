# `warm_inference_services` has the boot-wiring blind spot task 1.9 closed for the probe

Status: done (implemented 2026-09-20)
Reported: 2026-07-28
Reporter: claude (ranker-liveness-probe review)

## What

`run_server` spawns `warm_inference_services` at boot. Delete that spawn line
and no test fails — the same alive-but-dead class the ranker probe change
closed for its own `tokio::spawn(run_ranker_probe(..))` with task 1.9.

## Fix shape

Task 1.9 established that `run_server` is testable in-process: claim a free
port, hand it to the config, poll the real endpoint. Its test binary lives in
its own file because it mutates process-wide env and then awaits. Add an
equivalent smoke test: start `run_server` against a stub Ollama, assert the
stub receives the warm-up request(s) within the startup window. Mutation
check: comment out the spawn → the test must go red.

Test surface: sibling of the 1.9 boot-wiring test in
`crates/radiobox-orchestrator/tests/`.

## Comments

- 2026-09-20 (scratch-loop, opus-implementer): **done.** New own-binary test
  `crates/radiobox-orchestrator/tests/warm_inference_boot_wiring.rs`: stub Ollama
  (`/api/tags` + `/api/chat` recording bodies), ranker-probe cadence pushed to
  600 s so no probe traffic lands, `run_server` on a free port, poll ≤10 s for a
  body matching the aggregator prefix warm (system prompt + user "ping" +
  `num_predict:1` + `tools` + `stream:false`; ranker bodies use `num_predict:16`
  so they cannot match). GREEN 0.06 s. Mutant (spawn replaced by
  `let _ = (WARM_INTERVAL, warm_inference_services);`) → panics "Ollama never
  received the aggregator warm-up request at startup — is the tokio::spawn …
  still wired into run_server? Bodies seen: []"; server.rs restored (diff 0 B).
  Siblings green. `make test-local` red only on satellite pytest `Address
  already in use` (ports 18201-18205) from a concurrent run in the same tree;
  alone → passed. Clean full gate re-run by the loop before closing the batch.
