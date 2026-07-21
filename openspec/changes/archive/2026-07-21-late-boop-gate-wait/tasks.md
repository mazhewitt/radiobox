# Tasks

## 1. Implementation

- [x] 1.1 Stamp `_warmup_started_ns` with the warm-up process (all mutations
      under `_warmup_lock`); `warmup_gate_wait_ns()` returns remaining
      lead-in while in flight, 0 on warm paths (TDD red→green)
- [x] 1.2 `_run_second_window` waits the gate remainder before
      `play_late_boop()`; after-boop window anchored to actual play
- [x] 1.3 Supersede path preserves the original start stamp while the prior
      poke is still running (retry-amplification fix, red→green)
- [x] 1.4 Satellite suite + `make test-local` green

## 2. Spec

- [x] 2.1 Delta for `wake-word-loop`: gate-wait sentence in the late-boop
      requirement + "Cold-turn boop waits" / "Warm-turn not delayed"
      scenarios
- [x] 2.2 Sync into `openspec/specs/wake-word-loop/spec.md`

## 3. Deferred (tracked in the .scratch issue)

- [ ] 3.1 Physical-Pi audibility check on a genuinely cold A10 gate
