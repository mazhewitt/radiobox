# Spec traceability: summary of the first full pass

Date: 2026-11-22. Covers the pilot and runs 1 to 5, 2026-11-21 to 2026-11-22.
Per-run detail: the `REPORT-*.md` files beside this one.

## Where it stands now (2026-11-24, after lanes run 7)

The rest of this file describes the first pass as it ended on 2026-11-22.
Since then:

| | First pass | Now |
|---|---|---|
| Scenarios linked to a test | 435 | 1348 (4 of them only claimed) |
| of which the test was mutation-tested | 0 | 912 |
| Test gaps | 873 | 0 unlinked; the 4 claimed links are listed as gaps |
| Set aside (`SET-ASIDE.tsv`) | 0 | 134: 108 cannot be proven offline, 26 are ticketed or parked out-trades |

- **Defects.** Both major ones and 24 of the 26 minor ones are fixed on
  `main` (followups 03, 04, 05, 11, 17, 18, 20 units 2 to 8, 22). Left:
  followup 20 unit 1 (a resolver contract change) and followup 01. None of it
  is live until the next Pi deploy.
- **Test gaps.** Closed by writing the missing test, mutation-testing it and
  linking it: 34 scenarios by the serial scratch loop (batch 1), 220 by
  parallel run 1, 222 by parallel run 2, 174 by parallel run 3 and 118 by
  parallel run 4 (4 lanes each) and the last 4 by run 5. Every gap the
  classify stage listed is now linked or set aside.
- **148 more gaps, listed on 2026-11-24.** The 439 scenarios still unlinked
  were counted against what each pass had decided, and two groups were in no
  list: 124 scenarios whose text was corrected (first pass and lanes) and
  that no test has been checked against since, and 24 that no pass assessed
  (added or renamed afterwards). `tools/gen_test_gaps.py` now lists both in
  `TEST-GAPS.md`. The other unlinked scenarios are accounted for: 134 cannot
  be checked from the repo, 102 are set aside, 34 are parked, 8 belong to
  open changes, 9 are corrections that were refuted, parked or deferred, and
  4 are minor defects from the first pass that are still open or parked.
  Run 6 then proved 86 of the 148 and run 7 the last 30; 32 were set aside.
- **Every unlinked scenario is now in a named group** (323): 134 cannot be
  checked from the repo, 134 are set aside, 34 are parked, 9 are corrections
  that were refuted, parked or deferred, 8 belong to open changes and 4 are
  minor first-pass defects still open or parked.
- **Four links are still only `claimed`**: the three pilot links an audit
  found one clause short, and
  `latency-observability/asr-span-emitted-on-every-listen`, which nobody
  confirmed. `TEST-GAPS.md` lists them. The parallel workflow is
  `.claude/workflows/test-gap-lanes.js`: jj workspaces ("lanes") under
  `~/radiobox-lanes`, planned by `tools/make_lanes.py`, folded into `main` by
  the main session. No gap graded major is left on the work list: each is
  now linked to a mutation-tested test or set aside with a reason.
- **What the new tests found.** A test that is red on unchanged code means the
  "gap" was really an out-trade. So far: 49 more wrong specs, corrected
  (`runs/lanes-run1-outtrades/` to `runs/lanes-run6-outtrades/`); 21 defects
  (followups 24 to 32, and the aggregator seek below); 5 parked. Followup 25 is the only one that
  is major in kind: a rewind on a live station with no rewind variant reports
  success without rewinding. It is not known whether any station in use can
  hit it. Followup 28 (the wake-word pause for Spotify was not aimed at the
  Radiobox device) is fixed on `main`: Maz chose on 2026-11-23 to remember
  the device id from the last play and send it with the pause.
- **Set aside.** `SET-ASIDE.tsv` lists scenarios an attempt showed cannot be
  proven offline (they need live systemd, a live model, real audio hardware,
  or two processes running together), and the out-trades waiting on a ticket,
  each with the reason. `TEST-GAPS.md` shows
  them in a closing section.
- **A running timer is lost when the orchestrator container restarts**
  (found by run 4, followup 31, not fixed). `timer.json` is written inside
  the container, not on a mounted volume, and the unit recreates the
  container on every start. Confirmed on the dev VM. Major in kind: a timer
  someone set never fires if a deploy, crash or reboot falls inside it.
- **An aggregator seek failed with an internal error** (found by run 3,
  fixed on `main` the same day). The aggregator prompt and tool schema tell
  the model to answer "rewind", "go back a bit" and the like with
  `playback_control` action `seek_relative`, but the tool-call parser in
  `crates/radiobox-voice/src/tools.rs` had no case for it, so the turn ended
  in a 500. Forms the regex claims ("rewind five minutes") were unaffected.
  Major in kind, small in reach. The fix is
  `crates/radiobox-voice/src/seek_action.rs`; not live until a Pi deploy.
- **Three test directories were in no gate leg.** Run 3 found a third,
  `airplay/tests/` (43 tests, all passing); it has a leg now. Run 2 put tests in
  `deploy/satellite/tests/` (pytest) and found that `make test-local` never
  ran that directory: 71 existing tests, one of them failing on a stale
  assertion. Both that directory and
  `scripts/tests/test_log_aggregation_archive_health_and_bands.py` now have
  legs in `deploy/test-all.sh`.
- **Verified on the dev VM** at `e51120ff` (2026-11-23, the run 2 fold-in)
  and again at `e2b19515` (the followup 28 fix):
  `make deploy-vm` healthy, `make test-vm` 10 of 10. `make test-all` itself is red on `main` at
  the corpus-replay stamp check until `web-query` lands (Maz, 2026-11-22:
  "leave it until web-query lands").

## What was asked

Maz, 2026-11-21: a way to link the OpenSpec scenarios to the tests that prove
them; for every place the spec and the system have drifted ("out-trades"),
Claude decides whether it is a real defect or a wrong spec, fixes wrong specs
without listing them, and shows Maz only major-functionality out-trades and
the major questions it cannot decide; and a second list of test gaps, where
the behaviour exists but no test proves it.

## Where the 1,671 scenarios ended up

| | Scenarios |
|---|---|
| Linked to a test (tagged, in the ledger) | 435 |
| Test gap: the code does it, no test proves all of it | 873 |
| Out-trade: spec and code disagreed | 220 |
| Cannot be checked from the repo | 134 |
| Covered by an open change | 9 |

Of the 435 links, 432 are confirmed by an audit. The other 3 are pilot links
that a later audit found incomplete (the right test, one clause unasserted);
they stay `claimed` in the ledger and are listed in
`runs/pilot-live-radio/audit-claimed.json`:
`live-radio/mpv-exits-or-ends-while-paused-inside-a-stall-episode`,
`live-radio/playing-without-any-playback-time-is-a-stall` and
`live-radio/rewind-works-while-the-egress-is-not-uk-eligible`. They are test
gaps that `TEST-GAPS.md` does not list, because it is generated from the
classify stage and the pilot never classified them.

By area:

| Area | Scenarios | Linked | Test gap | Out-trade | Cannot check |
|---|---|---|---|---|---|
| User-facing (26 capabilities: pilot, runs 1 to 3) | 1,139 | 365 | 610 | 112 | 44 |
| Keep-alive and infrastructure (23 capabilities: runs 4 and 5) | 532 | 70 | 263 | 108 | 90 |

The infrastructure specs are far less tested and far staler: 13% linked and
20% out-trade, against 32% and 10% for the user-facing ones.

## The out-trades

| Outcome | Scenarios |
|---|---|
| Spec was wrong; corrected | 150 |
| Spec was wrong; correction deferred to the `web-query-skill` change | 3 |
| Major defect | 2 |
| Minor defect, ticketed | 26 |
| Minor, could not decide; parked | 40 |

(The total is 221, not 220, because the pilot's major question was first
classed as covered by an open change.)

### Major defects (2)

1. **Live "restart the programme" claims to be at the start when the start is
   out of reach.** Decided by Maz on 2026-11-22: go back as far as it can and
   say so. Specs rewritten; fix in
   `.scratch/spec-trace-followups/03-live-restart-out-of-reach-says-so.md`.
2. **"What's playing?" from WhatsApp gets a reaction but no text reply.**
   `.scratch/spec-trace-followups/17-whatsapp-whats-playing-gets-no-text-reply.md`.

Both were fixed on `main` on 2026-11-22 (`8582a6e5`, `9f5a90d8`), verified by
`make test-local`, mutation tests and the dev-VM end-to-end tests. Neither is
live until the next Pi deploy.

### Major out-trades that were wrong specs (4), all corrected

- Live radio has no Tier 3 browser fallback (removed on purpose in May). Found
  three times, in `live-radio`, `content-resolution` and
  `content-resolution-service`; two of the three were graded major.
- A missing Hue app key no longer stops the orchestrator starting (approved by
  Maz, 2026-06-05).
- The browser-driven `/playback/*` endpoints no longer exist.

### Spec corrections (150)

Commits `46402ad4`, `0f601f8c`, `fe4f0fcc`, `afd5d9c7`, `a7fb5bf2`, `aec89df7`;
each message lists its scenarios, and the reasoning is in the run's
`verdicts.json` files. Also `a14f9641` (four duplicated scenario names made
unique) and `c7b50375` (the live-restart decision).

The same few causes account for most of them:

- A change removed or moved something and carried no delta for the specs that
  mentioned it: the browser playback surface, the live-radio Tier 3 fallback,
  the `canned_ack` envelope field, the pre-capture boop.
- A later delta copied an old requirement forward wholesale, stale scenario
  included. `openspec archive` replaces a MODIFIED requirement as a block, so
  this is easy to do.
- Names and numbers that moved on: UTM and Lima for the dev VM, six container
  images, date-based image tags, ALSA as the only audio output.
- Scenarios that were never true as written: a threshold that could not be
  met, a response field that never existed.

### Parked (40 scenarios, 32 entries in `PARKED.md`)

Minor differences where neither side could be shown to be intended. The only
cluster is the volume scale: voice and the MCP endpoint use different
mappings, and the MCP one was tuned for hardware that has since been removed
(8 scenarios; noted on `.scratch/volume-set-perceptual-feel/01`).

## The test gaps

873, in `TEST-GAPS.md`, with the code location and target test file for each.
Work orders, all `ready-for-agent`: `.scratch/spec-trace-followups/02`, `07`
to `10`, `12` to `16`, `19`, `21`, `23`.

131 are graded major, but 88 of those are from run 1, before the grading was
tightened to "the unproven part is itself what someone would hear". Runs 2 to
5 graded 40 of 619 major. Counting only major scenarios with no test at all
gives a short list: 13 in run 1, 7 in run 2, 14 in run 3, listed in those
reports.

Most gaps are one unasserted clause in a scenario that is otherwise tested.
The audit stage produced many of them: it rejected about one link in seven (75 of 498), each
time a real test that did not assert every clause.

## What was built

- `scripts/spec_trace.py` (with `spec_trace_core.py`, `spec_trace_rows.py`,
  `spec_trace_apply.py`): parses the specs, chunks them, validates agent
  output, writes tags and the ledger, and scans for unlinked scenarios,
  suspect links (scenario text changed since linking), dangling tags and
  orphan rows. 116 unit tests, run by `make test-local`.
- `traceability/ledger.tsv`: one row per link, with status (`claimed` or
  `verified`), method, who, date and the scenario-text hash.
- Tags in the test files: `// spec: <capability>/<scenario-slug>` above each
  linked test.
- `.claude/workflows/spec-trace.js`: link (Sonnet), audit (Sonnet), classify
  (Sonnet), adjudicate (Opus), refute (Opus), per chunk of up to 25 scenarios.
- `scripts/check-source-file-size.sh` now skips tag lines (`799f0adb`). Maz
  confirmed keeping this on 2026-11-22.
- Part C helpers in `tools/` (digest, out-trade digest, spec-correction
  applier, test-gap list generator). These have no tests.

Cost: 415 workflow agents and about 32M tokens across seven workflow runs,
plus five prose-alignment agents and two implementers.

## What is not done

1. ~~The scan gate is not on.~~ **Turned on 2026-11-22** on Maz's instruction
   ("turn on the scan gate, keep the size gate change").
   `traceability/baseline.txt` lists the 1,236 scenarios with no link, and
   `spec_trace.py scan --gate` runs in `make test-local`. From now on a new
   scenario must be linked or added to the baseline, and editing a linked
   scenario turns the gate red until the link is re-confirmed. The gate
   prints a `fix:` line per category, and `CLAUDE.md` ("Spec ↔ test
   traceability") says what to do in each case. Expect it to fire when the
   19 open changes archive.
2. ~~The 26 minor defects are ticketed, not fixed.~~ **24 of 26 fixed on
   `main` on 2026-11-22**; see the top of this file. All fixes wait for a Pi
   deploy.
3. **873 test gaps are listed, not closed.** In progress since 2026-11-22;
   see the top of this file for the current count.
4. **134 scenarios cannot be checked from the repo and are not linked to
   anything.** About 90 are deployment behaviour that a `verify-pi` or
   `verify-vm` check may cover; mapping each to a named check and recording it
   as a `verify-pi:<check>` ledger row is a separate pass. The rest are
   live-model behaviour, by-ear checks and process statements.
5. **3 pilot links are known to be incomplete** (see the top of this file).
6. **Three corrections wait on `web-query-skill`**
   (`.scratch/spec-trace-followups/06`).
7. **Known residue**, listed under "Left for a later pass" in each report. The
   main items: `test-harness` mixes UTM and Fusion naming; eight
   `browser-control` scenarios now say only that a removed route is not
   registered and could be deleted; three requirement headings are false but
   were not renamed because open changes match on headings; run 1's gaps were
   graded under the looser rule.
8. **Only one direction was checked.** Behaviour the code has and no scenario
   describes was out of scope.

## How far to trust it

- A link with method `critic` means a second Sonnet agent read the test and
  agreed it asserts every clause; nobody ran a mutation. Treat it as a strong
  claim, not a proof. A link with method `mutation` (the tests written since
  2026-11-22) means the production code was broken and the test went red.
- A test gap rests on an agent reading the code and judging that it implements
  the scenario. A new test that fails on unchanged code means the gap was
  really an out-trade.
- Every spec correction had an adjudicator, a refuter and a read by the main
  session, and from run 1 a prose pass that checked statements against the
  code. That pass caught one correction that did not hold (the speaker warm-up
  window), which was reverted and parked. Others like it may remain.
- The main session read every major verdict and verified the evidence for the
  major ones itself. For the roughly 145 minor corrections it read the
  proposed text and relied on the two agents for the evidence.
