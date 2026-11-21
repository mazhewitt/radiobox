# Spec-trace pilot report: `live-radio` (51 scenarios)

Date: 2026-11-22
Run files: `.scratch/spec-traceability/runs/pilot-live-radio/`
Plan: `02-workflow-plan.md`. Rules for verdicts: `01-out-trade-adjudication.md`.

## Result

| | Scenarios |
|---|---|
| Linked to a test and confirmed by the audit (`verified`) | 11 |
| Linked to a test, not audited (`claimed`) | 12 |
| Test gap: the code does it, no test proves all of it | 18 (3 major) |
| Out-trade: spec and code disagree | 6 |
| Cannot be checked from the repo | 3 |
| Already covered by an open change | 1 |

Of the 6 out-trades: 4 were wrong specs, now corrected (commit `46402ad4`);
1 is a minor defect (`.scratch/spec-trace-followups/01`); 1 is a major question
for Maz, below. One of the 4 corrections is partial and carries a minor
question, also below.

## Answers from Maz (2026-11-22)

> "go back as far as it can and say so" is the right behaviour. park the minor
> questions if you cant answer them. test gaps can be ready for agent.

- **Q1:** a major defect. Specs rewritten to the decided behaviour
  (`playback` "BBC live restart routing" and `live-radio`
  "Programme-restart beyond the rewind window"); fix filed as
  `.scratch/spec-trace-followups/03-live-restart-out-of-reach-says-so.md`,
  `ready-for-agent`.
- **Q2:** parked in `PARKED.md`.
- **Test gaps:** `.scratch/spec-trace-followups/02` is `ready-for-agent`.

The sections below are the report as Maz read it.

## 1. Major defects

None decided. One candidate is question 1.

## 2. Questions for Maz

### Q1 (major). "Restart the programme" when the programme started longer ago than the rewind window

Scenario: `live-radio/programme-restart-beyond-the-rewind-window`.

- **The spec says:** refuse, with "can't rewind that far on live radio".
- **The code does:** from live, the resolver starts the rewind stream at its
  oldest point (about 6 hours back) and answers ok, reporting how far it
  really went (`rewound_s`). The orchestrator ignores that number and says
  "going back to the start of <title>"
  (`crates/radiobox-orchestrator/src/playback_ops/restart.rs:189`,
  `skills/playback_control/restart.rs:60`). So the listener is told they are
  at the start of the programme when they are an hour or more into it.
- **Why I can't decide:** landing on the oldest point is written into the open
  change `live-rewind-lands-on-target` (its `playback` delta: "a `position_s`
  beyond the snapshot lands on its oldest point"), so the resolver's behaviour
  is deliberate. That change did not touch this scenario or the spoken
  confirmation, and nothing records a decision to stop refusing. The refusal
  still works when the listener is already rewound.
- **How often:** only for a programme that has been on air for more than
  about 6 hours (long sport, overnight strands).
- **My lean:** a defect, in the orchestrator. It already receives the real
  distance; when that is short of the programme start it should not claim to
  be at the start.
- **What I need from you:** when the start is out of reach, should it
  (a) refuse, as the spec says, or (b) go back as far as it can and say so?
  Either answer becomes a small bug issue; (b) also needs the scenario
  rewritten.

### Q2 (minor, shown once so you can see what I would normally park)

Scenario: `live-radio/restart-the-programme-after-recent-tune-in-succeeds`.

The spec says the confirmation is spoken in parallel with the stream restart,
so there is no silent gap. The code speaks it after the restart has finished;
only "back to live" and relative seeks speak in parallel. The design for the
rewind shim wanted parallel speech for restart too, and no decision drops it.
I lean towards accepting the code (the phrase includes the programme title,
which needs the schedule lookup first, and nobody has reported the gap).

Under the default I proposed, a minor question like this is parked and you are
not asked. Tell me if you would rather I default these to "align the spec to
the code".

## 3. Test gaps

18 in `live-radio`, listed with code locations and target test files in
`TEST-GAPS.md`. Work order: `.scratch/spec-trace-followups/02-live-radio-test-gaps.md`.

The 3 major ones:

- **UK session stays on the UK feed when rewinding.** The swap back to the UK
  master URL is tested; that the rewind stream itself is fetched from the UK
  base is not. A regression would put the international feed on air.
- **Auto-swap back to live fails twice.** The first retry is tested; the
  second failure ending in the "stalled repeatedly" error is not.
- **Plain "play Radio 4".** The stream URL choice is tested; that `/play` ends
  in `playing` with no duration is not asserted.

Most of the 15 minor gaps are a single unasserted clause in a scenario whose
other clauses are tested.

## 4. Counts

- **Spec corrections made: 4**, commit `46402ad4`. The Tier 3 browser fallback
  for live radio (removed on purpose in May; this one is major), the removed
  laptop-local playback target, a deleted document the spec still cited, and
  the restart confirmation wording.
- **Minor defects: 1** (an unknown station no longer lists the valid names;
  CLI only).
- **Covered by an open change: 1** (`live-resume-where-paused`).
- **Cannot be checked from the repo: 3.** One is major: that the UK feed
  really carries UK-broadcast content can only be heard on the Pi. The other
  two are statements about process, not behaviour.

## What the pilot changed in the method

- **Sonnet links, not Haiku.** Haiku missed a whole test suite (5 false gaps)
  and made 2 false links in 25; Sonnet made 1 in 27. Detail in
  `02-workflow-plan.md`, Comments.
- **Every link is now audited, not every fourth.** The audit rejected 4 of the
  15 links it sampled. All four were the right test with one clause of the
  scenario unasserted. At that rate about 3 of the 12 unaudited links in this
  pilot are also incomplete; they stay `claimed` in the ledger until checked.
- **"Covered by an open change" is now stricter.** The classifier filed Q1
  under an open change because the change explains the code. But that change
  edits a different capability's spec, so archiving it would have left this
  scenario wrong. An open change now only counts when it rewrites the scenario
  itself or still has the code to write.
- **Tool fix.** `apply` did not recognise vitest's `it.each(...)('name')`
  form; fixed with tests.
- **Agent-reported counts are not trusted.** One agent miscounted its own
  file. Totals come from the run files.

## Cost and scale

- Link comparison (both models): 6 agents, 2 minutes, 624k tokens.
- Audit, classify, adjudicate, refute: 9 agents, 5 minutes, 673k tokens.
- Linking on one model, that is roughly 1M tokens for 51 scenarios, about 20k
  per scenario. Scaled to 1,670 scenarios: in the region of 30M to 40M tokens,
  a little more now that every link is audited. This is an extrapolation from
  one capability.

## Still to decide

1. Q1 above.
2. The major/minor line (`01`, Step 2). The pilot graded as major: the Tier 3
   fallback, Q1, the three test gaps above, and the UK-content check. Minor:
   wording, the CLI error text, timing clauses, log and state details.
3. Whether minor questions like Q2 are parked or default to the code.
4. Whether to set `.scratch/spec-trace-followups/02` to `ready-for-agent`.

The gate (`spec_trace.py scan --gate`) is not wired into `make test-local`
yet. The plan puts that last, after the full pass.
