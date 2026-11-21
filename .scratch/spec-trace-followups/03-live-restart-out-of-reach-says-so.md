# Live "restart the programme" claims to be at the start when the start is out of reach

Status: ready-for-agent (2026-11-22 — behaviour decided by Maz, see Decision; orchestrator-only, offline-verifiable, no resolver contract change)
Priority: medium
Reported: 2026-11-22
Reporter: claude (spec-trace pilot, question Q1 in `.scratch/spec-traceability/REPORT-2026-11-22-pilot-live-radio.md`)

## Symptom

A listener on live radio says "restart the programme" for a programme that has
been on air longer than the rewind window (about 6 hours: long sport, overnight
strands). Playback jumps back about 6 hours, which is still part-way through
the programme, and the box says "going back to the start of <title>".

## Cause

- From the master live URL the resolver restarts on the rewind shim positioned
  `position_s` before its end; a position beyond the snapshot lands on its
  oldest point. It answers `{ "ok": true, "rewound_s": min(position_s, duration), "swapped": true }`.
  This is deliberate (`openspec/changes/live-rewind-lands-on-target`,
  `resolver/tests/unit/playback-behaviour/liveShim.test.ts` "clamps to the
  start of the snapshot when position_s exceeds it, reporting the real rewind").
- The orchestrator passes the real distance through but never looks at it:
  `crates/radiobox-orchestrator/src/playback_ops/restart.rs:189` returns
  `RestartOutcome::BbcLiveOk { rewound_s, programme_title }`, and
  `crates/radiobox-orchestrator/src/skills/playback_control/restart.rs:60`
  always speaks `going back to the start of {programme_title}`.

## Decision (Maz, 2026-11-22)

> "go back as far as it can and say so" is the right behaviour.

So the resolver stays as it is. The orchestrator must notice that the rewind
fell short and say so instead of claiming the start.

## What to build

In the orchestrator's live-restart path:

- The rewind **fell short** when the resolver's success response carries a
  `rewound_s` more than 1 second smaller than the `delta_s` that was requested.
  A response with no `rewound_s` is treated as having reached the start (that
  is today's `unwrap_or(delta_s)`).
- When it fell short, the spoken confirmation is
  `I can't go back to the start of {programme_title}, so I've gone back as far as I can`
  and never contains "going back to the start of". The wording is a default;
  Maz may change it.
- `result.rewound_s` in the envelope is the distance actually rewound, for the
  voice path and for the MCP path (`http/playback/mod.rs`).
- When it did not fall short, nothing changes: same envelope, same
  "going back to the start of {programme_title}".
- The already-rewound case is untouched: the resolver answers
  `seek_out_of_buffer` and the orchestrator refuses with "can't rewind that far
  on live radio".

The specs already say this (edited 2026-11-22 with the decision):

- `openspec/specs/playback/spec.md`, requirement "BBC live restart routing",
  step 5 and scenario "Restart on BBC live when the programme started before
  the rewind window".
- `openspec/specs/live-radio/spec.md`, scenario "Programme-restart beyond the
  rewind window".

Do not edit the specs from this ticket.

## Test surface

- `crates/radiobox-orchestrator/src/playback_ops/restart.rs` tests (there is
  already a case asserting `rewound_s == 600`): add a resolver answer whose
  `rewound_s` is well short of `delta_s`.
- `crates/radiobox-orchestrator/src/skills/playback_control/restart.rs` tests
  (`bbc_restart_live_spoken_confirmation_includes_programme_title`): add the
  fell-short confirmation, and assert it does not contain "going back to the
  start of".
- `crates/radiobox-orchestrator/src/http/playback/restart_mcp_tests.rs` for the
  MCP envelope.
- Resolver bodies come from the contract fixtures
  (`resolve::contracts::contract("seek/rewind-from-live").with_field("rewound_s", ...)`),
  never hand-typed (`CLAUDE.md`, "Resolver ↔ orchestrator contract").

TDD: failing tests first. Mutation-test them: make the code ignore the
shortfall again and confirm red.

## When done

Tag the tests and record the links as verified by mutation:

- `// spec: playback/restart-on-bbc-live-when-the-programme-started-before-the-rewind-window`
- `// spec: live-radio/programme-restart-beyond-the-rewind-window`

with `python3 scripts/spec_trace.py apply` and
`python3 scripts/spec_trace.py promote --method mutation`
(`.scratch/spec-traceability/03-spec-trace-tool-interface.md`). The fix needs a
Pi deploy to take effect; leave the issue open with that note.

## Comments
