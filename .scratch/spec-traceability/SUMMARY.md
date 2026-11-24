# Spec traceability: summary of the first full pass

Date: 2026-11-22. Covers the pilot and runs 1 to 5, 2026-11-21 to 2026-11-22.
Per-run detail: the `REPORT-*.md` files beside this one.

## Where it stands now (2026-11-24, gap runs finished)

The rest of this file describes the first pass as it ended on 2026-11-22.
Since then the test gaps have been closed and the defects mostly fixed.

| | First pass | Now |
|---|---|---|
| Scenarios linked to a test | 435 | 1,364 of 1,671, none only claimed |
| of which at least one test was mutation-tested | 0 | 932 |
| Unlinked with no reason recorded | 873 (the test gaps) | 0 |
| Unlinked with a reason | 363 | 307 |

**The 307 unlinked scenarios**, each in exactly one group:

| Group | Scenarios | Where |
|---|---|---|
| Cannot be checked from the repo (deployment, live model, by ear) | 134 | "What is not done", item 4 |
| Set aside after an attempt: cannot be proven offline | 108 | `SET-ASIDE.tsv` (`partial`, `hardware`) |
| Set aside after an attempt: an out-trade, ticketed or parked | 10 | `SET-ASIDE.tsv` (`out-trade`) |
| Parked minor questions from the first pass | 34 | `PARKED.md` |
| Corrections that were refuted, parked or deferred | 9 | `PARKED.md`, followup 06 |
| Belong to open changes | 8 | the run files (`in-flight`) |
| Minor first-pass defects still open or parked | 4 | followups 01 and 20, `PARKED.md` |

`traceability/baseline.txt` holds exactly these 307. `TEST-GAPS.md` is empty
apart from its "Set aside" section.

**How the gaps were closed.** Each missing test was written, checked clause
by clause by a second agent, mutation-tested and linked: 34 scenarios by the
serial scratch loop, then eight parallel runs of
`.claude/workflows/test-gap-lanes.js` (220, 222, 174, 118, 4, 86 and 30
scenarios, and a last run that confirmed the 4 links that were only
claimed). The lanes are jj workspaces under `~/radiobox-lanes`, planned by
`tools/make_lanes.py` and folded into `main` by the main session. The rest of
the increase came with the defect fixes.

**Three kinds of gap, found in this order.** The classify stage listed 873.
When those ran out, counting the unlinked scenarios against each pass's
decision showed 148 more that were in no list: 124 whose text had been
corrected and never tested against the new text, and 24 that no pass had
assessed. Last came the 4 claimed links. `tools/gen_test_gaps.py` now lists
all three kinds, so an empty `TEST-GAPS.md` means what it says.

**What the new tests found.** A test that is red on unchanged code means the
"gap" was really an out-trade.

- 49 more wrong specs, corrected (`runs/lanes-run1-outtrades/` to
  `runs/lanes-run6-outtrades/`). Seven of the 124 earlier corrections were
  themselves wrong or incomplete and were corrected again.
- 21 defects. Two were fixed directly on `main`:
  - Followup 28: the wake-word pause for Spotify was not aimed at the
    Radiobox device. Maz chose on 2026-11-23 to remember the device id from
    the last play and send it with the pause.
  - An aggregator seek failed with an internal error. The prompt and tool
    schema tell the model to answer "rewind" or "go back a bit" with
    `playback_control` action `seek_relative`, and the tool-call parser had no
    case for it. Fixed in `crates/radiobox-voice/src/seek_action.rs`.
- 16 more were fixed by the scratch loop on 2026-11-24 (run
  `wf_5fb124f1-808`, one commit per unit, each with a failing test first, a
  critic review and a mutation check): followups 24, 26 (5 units), 27 (3),
  29, 30 (4) and 32 units 2 and 3. Their 16 scenarios are linked and off
  `SET-ASIDE.tsv`.
- 3 are open:
  - Followup 31: a running timer is lost when the orchestrator container
    restarts. `timer.json` is written inside the container, not on a mounted
    volume, and the unit recreates the container on every start. Confirmed on
    the dev VM. Maz, 2026-11-24: leave it ticketed.
  - Followup 25: a rewind on a live station with no rewind variant reports
    success without rewinding. It is not known whether any station in use
    can hit it. Maz, 2026-11-24: leave it ticketed.
  - Followup 32 unit 1: `/resolve/candidates` skips the VPN and browser
    readiness checks. The loop escalated it: the scenarios ask for a 503,
    and the degraded mode of 2026-08-08 asks for a fall back to tier 1; the
    route cannot do both. The ticket holds the two options. Needs a decision.
- 5 parked (`PARKED.md`, the "Lanes run" sections).

**First-pass defects.** Both major ones and 24 of the 26 minor ones are
fixed on `main` (followups 03, 04, 05, 11, 17, 18, 20 units 2 to 8, 22).
Left: followup 20 unit 1 (a resolver contract change) and followup 01.

**Three test directories were in no gate leg**, so tests in them proved
nothing in `make test-local`: `deploy/satellite/tests/` (71 tests, one
failing on a stale assertion), `airplay/tests/` (43 tests) and one file
under `scripts/tests/`. All have legs in `deploy/test-all.sh` now, and the
workflow tells agents which directories a leg picks up.

**Decided by Maz on 2026-11-24.**

- Voice "pause" and "stop" on Spotify keep acting on the account's active
  session ("Keep it: stop the phone"). `playback/spec.md` now says so and
  two tests assert that no device id is sent.
- Followups 31 and 25 stay ticketed; nothing is changed for them now.
- `skills/playback_control/mod.rs`: its inline tests moved to `tests.rs`,
  so the size-baseline entry raised during run 3 is gone.
- `main` was pushed; the Pi deploy stays with Maz.
- The lane workspaces were removed; the run records are kept under
  `~/radiobox-lanes`.
- The six ready-for-agent defect tickets (24, 26, 27, 29, 30, 32) go through
  the scratch loop. Done the same day: 16 of 17 units landed, one escalated
  (followup 32 unit 1).

**Verification.** `make test-local` was green before every commit to `main`.
The dev VM (`make deploy-vm`, `make test-vm` 10 of 10) was checked after each
fold-in that touched production code or seams, and again at `531ba218`
after the scratch loop's 16 fixes. Runs 5 to 8 added tests only. `make test-all` itself is red on `main` at the
corpus-replay stamp check until `web-query` lands (Maz, 2026-11-22: "leave it
until web-query lands"). Nothing here is live until the next Pi deploy.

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
3. ~~873 test gaps are listed, not closed.~~ **Closed 2026-11-24**; see the
   top of this file.
4. **134 scenarios cannot be checked from the repo and are not linked to
   anything.** About 90 are deployment behaviour that a `verify-pi` or
   `verify-vm` check may cover; mapping each to a named check and recording it
   as a `verify-pi:<check>` ledger row is a separate pass. The rest are
   live-model behaviour, by-ear checks and process statements.
5. ~~3 pilot links are known to be incomplete.~~ **Confirmed 2026-11-24**
   (lanes run 8): each has a test for the clause that was missing.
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
