## Context

The layered order already has the right machine for this: class 2 routes a raw
utterance through the picker + scoped dispatch and DISCARDS anything it cannot
route confidently (`decide_command_arm`), never reaching the aggregator. The
bug is purely that `unrelated` never got there.

## Decision

One-line mapping in `follow_up::classify`:
`FollowUpDecision::Unrelated => FollowUpAction::RunCommand { utterance }`.

The guardrail is reused rather than duplicated, so the cross-talk guarantees
are enforced in exactly one place.

## Why not option 2 (a deterministic known-skill-claim pre-check)

It needs a claim list kept in sync with every skill, and the class-2 arm's
phase 1 already IS the regex claim machinery — routing through it gets the same
coverage for free and stays correct as skills change.

## Cost

No extra LLM call for the decider: the fall-through reuses the verdict already
obtained. A previously-discarded capture now additionally runs
`route_picker_only`, whose phase 1 (regex claims) is free; only an unclaimed
utterance reaches the picker LLM. That cost is bounded by the window deadline
check already performed in `follow_up_keep_listening`, which closes the window
rather than re-arming for ~0 ms if resolution ate the remaining time.

## Post-review notes (2026-09-21)

- A pre-check hit whose guard fails discards explicitly; the placeholder
  verdict `resolve_decision` returns on a pre-check hit is never routed.
- The guardrail is exercised end to end with a configured picker in
  `tests/http_listen_follow_up.rs` (invalid token and aggregator-id arms);
  the picker-call counter is the assertion that distinguishes "discarded by
  the guardrail" from "discarded before the guardrail".
- Exposure sizing: phase-1 regex claims are anchored full-phrase patterns, so
  the newly reachable no-picker path only fires on verbatim commands from the
  room; the picker path is bounded by `decide_command_arm`. The live decider's
  `unrelated` verdict on "what's the weather" remains pinned only by the
  `#[ignore]`d live test in `skills/bbc_tests.rs`.

