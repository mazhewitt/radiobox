# `warm_inference_services` has the boot-wiring blind spot task 1.9 closed for the probe

Status: ready-for-agent (hoisted 2026-09-13 from `ranker-liveness-probe` task 2.4)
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
