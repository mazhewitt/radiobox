# Spec-vs-reality out-trades and test gaps: adjudicate the drift, list the unproven

Status: needs-triage (2026-11-21 — plan agreed with Maz in session; BLOCKED on the tooling and the `spec-trace` workflow planned in `02-workflow-plan.md`; two definitions below await Maz's confirmation. Not a scratch-loop item: the output is verdicts and a report, not code that `make test-local` can prove)
Priority: medium
Reported: 2026-11-21
Reporter: mazda

## Why

`openspec/specs/` holds 49 capabilities, 480 requirements and 1,670 scenarios
(counted 2026-11-21). Nothing machine-checkable links a scenario to the test
that proves it, so nobody knows where the specs and the running system have
drifted apart. Maz's worry is spec drift and unproven specs.

An **out-trade** is a scenario where the spec says one thing and the code or
its tests do another. This ticket is the work of looking at each out-trade and
deciding which side is wrong.

## What Maz asked for (2026-11-21, quoted)

> for the outtrades - where the spec and the reality have drifted is for you to
> take a look and decide if it is a real defect, or the spec is wrong, if you
> are not sure then make a list to ask me, I only want to see major
> functionality out-trades.

So:

- Claude decides each out-trade: **defect** (spec right, code wrong) or
  **spec-wrong** (code right, spec stale or never true).
- Where Claude cannot decide, the out-trade goes on a question list for Maz.
- Maz is shown **major-functionality out-trades only**. Minor ones are handled
  without being surfaced one by one.

Added by Maz later the same day:

> I guess the second list we need is the testing gaps - where we have a spec
> and the functionality is there but we have no test

So the work produces **two lists**: the out-trades (spec and code disagree) and
the **test gaps** (spec and code agree, but no test proves it).

And on wrong specs:

> if it is a spec outtrade where the spec is wrong and it is decided by you -
> you should just make the change, no need to list it, just do it

So a decided `spec-wrong` verdict, major or minor, is corrected by Claude
straight away and is not listed for Maz.

## Prerequisites (design agreed 2026-11-21; build plan in `02-workflow-plan.md`)

The out-trades come out of a traceability pipeline that does not exist yet.
Maz decided on 2026-11-21 that it is not an OpenSpec change (it is not
Radiobox functionality) and runs as a workflow. Where `02-workflow-plan.md`
differs from the summary below, 02 wins; it moves the ledger to
`traceability/ledger.tsv`. The agreed shape:

1. **Scanner + ledger + gate.**
   - Tag in the test file, a comment in any language:
     `// spec: <capability>/<scenario-slug>`. The tag only says a link exists.
   - Ledger file checked in under `openspec/`, one sorted line per link:
     scenario ID, test location, status, who set it, date, hash of the scenario
     text at that moment.
   - Statuses: `claimed` (a model proposed it, unchecked), `verified` (confirmed,
     with method `critic` / `mutation` / `human`). `suspect` is derived by the
     scanner when the scenario text no longer matches the stored hash; it is
     never stored.
   - Scanner reports: unlinked scenarios, claimed/verified counts per
     capability, suspects, dangling tags, ledger rows with no tag in the code.
   - Scenario ID is `capability/scenario-slug`. Four scenario names are
     duplicated within a capability today (`episode-navigation`,
     `log-aggregation`, `resolver-packaging`, `weather-forecast`); rename them
     and have the scanner reject duplicates.
   - Wired into `make test-local` as a ratchet with a grandfathered baseline,
     like the source-file-size gate.
2. **Link fleet.** One read-only cheap agent per capability proposes links as
   JSON rows; a deterministic applier writes the tags and ledger rows (no agent
   edits test files, which avoids parallel-writer collisions in jj). Pilot one
   capability with Haiku and Sonnet side by side and hand-check the
   disagreements before choosing the fleet's model.

**What this ticket needs from the fleet's row schema.** Per scenario, a verdict
of:

- `linked` — a test proves the scenario.
- `partial` — a test covers part of it; say which part is unproven.
- `none` — no test found. `none` is an expected answer; say so in the prompt or
  the agents will force a match.
- `contradicts` — a test asserts something that conflicts with the scenario.

`partial`, `none` and `contradicts` rows are this ticket's input. `suspect`
links from later scanner runs feed the same process.

## Plan

### Step 1 — Sort candidates into test gaps and out-trades

For each `partial` / `none` / `contradicts` row, read the code (not just the
tests) and classify:

| Class | Meaning | Where it goes |
|---|---|---|
| `test-gap` | The code does what the scenario says; only the test is missing or thin | The test-gap list (Step 4b). Not an out-trade |
| `out-trade` | The code does something different, or does not do it at all | Step 2 |
| `in-flight` | An open change under `openspec/changes/` already covers the difference | Dropped, with the change name noted |
| `offline-unverifiable` | Hardware, prod-only or by-ear behaviour that cannot be checked from the repo | Separate list; link as `verified-by: verify-pi <check>` or `manual` where a check exists |

Model: Sonnet, read-only, one agent per capability. Each row must cite the
code location (`file:line`) it relied on.

Check `openspec/changes/` first: 19 changes were open on 2026-11-21, and a
scenario whose delta has not been synced or archived is expected drift, not an
out-trade.

### Step 2 — Grade each out-trade major or minor

**Major** (proposed definition, awaiting Maz's confirmation): the difference
changes what someone in the house hears or whether a spoken command works, or
it would leave the box dead with no automatic recovery. Examples: the wrong
thing plays, a timer does not fire, a command is refused or misrouted, a spoken
answer is missing or wrong, wake stops working, a service stays down.

**Minor**: everything else. Log and span field names, exact spoken wording,
timing budgets, dev-VM and test-harness behaviour, packaging details, internal
tooling.

Grade by the effect of the difference, not by the capability it sits in. A
packaging scenario is minor by default, but one whose out-trade means the Pi
would not come back after a reboot is major.

### Step 3 — Adjudicate

Verdict per out-trade: `defect`, `spec-wrong` or `unsure`. Every verdict needs
evidence, taken from:

- **History.** Which side moved last and why: `jj log` / `git log` on the spec
  file and on the code, and the commit messages.
- **Intent.** The archived change that introduced the scenario
  (`openspec/changes/archive/`, 172 entries), `design/DESIGN.md`, and `.scratch`
  issues with recorded decisions.
- **Known archive damage.** `openspec archive` replaces a MODIFIED requirement
  wholesale, so a stale delta silently deletes newer spec prose (bit
  `latency-observability` on 2026-09-13). A spec that reads older than the
  change that last touched the code is a sign of this, and points to
  `spec-wrong`.
- **Prod behaviour**, read-only, where it settles the question (Loki via the
  Pi; see the `analyse-logs` skill).

Rules:

- `defect` needs a concrete code path showing the scenario does not hold.
  "No test found" is not evidence of a defect.
- `spec-wrong` needs a reason the code's behaviour is the intended one: a
  later decision, a deliberate commit, or a scenario that was never
  implementable as written.
- If neither can be shown, the verdict is `unsure`. Do not guess.
- `spec-wrong` verdicts are acted on without Maz reviewing them (Step 4), so
  hold them to the evidence rule strictly. Anything short of it is `unsure`.

Model: Opus at high effort drafts verdicts per capability, read-only. **The
main session reads every major verdict itself before it stands**; Maz asked
for Claude's judgement on these, not a subagent's. Minor `defect` verdicts
stand on the agent's draft, with a sample re-read per capability. Every
`spec-wrong` verdict, major or minor, is read by the main session, because the
main session is the one that edits the spec.

### Step 4 — Act on each verdict

| Verdict | Major | Minor |
|---|---|---|
| `defect` | One `.scratch/<slug>/` bug issue each, fixed by TDD per `CLAUDE.md`. Listed in the report | Batched into one issue per capability, `ready-for-agent` when it meets the scratch-loop criteria. Counted in the report, not listed |
| `spec-wrong` | Claude corrects the spec. Counted, not listed (Maz, 2026-11-21) | Same |
| `unsure` | On the question list for Maz | Parked in `PARKED.md`. Nothing changes (confirmed by Maz, 2026-11-22) |

For defects this ticket only files the follow-ups; it does not fix them.

**How a spec correction is made.** The main session edits
`openspec/specs/<capability>/spec.md` directly, one commit per capability. The
commit message names each corrected scenario and the evidence that settled it,
so history is the audit trail in place of a list. Before each edit:

- Check `openspec/changes/` for an open delta on the same requirement, and
  correct it in the same commit. `openspec archive` replaces a MODIFIED
  requirement wholesale, so a stale delta would silently undo the correction
  when that change is archived.
- Keep scenario names stable where possible. A renamed scenario changes its ID
  and breaks its test tags; the scanner reports those as dangling.
- Re-run the scanner afterwards. Links to an edited scenario turn `suspect`
  and need re-confirming against the new text.

(The scratch loop's rule against editing `openspec/specs/` directly is a rail
for unattended runs. This is main-session work on Maz's instruction.)

### Step 4b — The test-gap list

The second deliverable: `TEST-GAPS.md` in this directory, one section per
capability, one row per gap:

- scenario ID
- major or minor, graded as in Step 2 (by what would break if the behaviour
  regressed unnoticed)
- the code location that implements the scenario (`file:line`)
- for a `partial` row, which part of the scenario is unproven
- the suggested test surface: the existing test file to extend, or the obvious
  home for a new one

A row leaves the list when the scanner shows its scenario linked.

Closing the gaps is follow-up work, filed as one issue per capability with
major gaps first. It suits the scratch loop (offline-verifiable, clear test
surface, no design decisions), with two conditions:

- **Mutation-test every new test.** The known implementer weakness is test
  design: green tests that assert the wrong thing. Break the code path the test
  claims to cover, confirm red, restore. A test that survives this is tagged
  and entered in the ledger as `verified` with method `mutation`.
- **A new test that fails on unchanged code is an out-trade, not a gap.**
  "The functionality is there" in Step 1 is a judgement from reading the code;
  the test is the proof. When the test for a supposed gap goes red, stop, do
  not bend the test to pass, and send the scenario back to Step 3.

### Step 5 — Report to Maz

One report per batch of capabilities, `REPORT-<date>.md` in this directory:

1. **Major defects**: capability, scenario, what the spec says, what the system
   does, the one piece of evidence that settled it, the follow-up filed.
2. **Questions for Maz**: major `unsure` items only. Each one states the two
   readings, the evidence for each, which way Claude leans, and what each
   answer would trigger. Written so each can be answered in a line.
3. **Test gaps**: the major gaps listed, and a count per capability, with a
   pointer to `TEST-GAPS.md` for the full list.
4. **Counts only** for spec corrections made (with the commit hashes), minor
   defects, in-flight and offline-unverifiable rows.

Record every verdict keyed by scenario ID and scenario-text hash, so a re-run
skips settled out-trades and re-opens one only when the scenario text changes.

### Order of work

1. **Pilot on `live-radio`** (51 scenarios). It is user-facing, and two open
   changes touch it (`live-resume-where-paused`, `live-rewind-lands-on-target`),
   so it exercises the in-flight rule. Show Maz the pilot report before going
   further: it calibrates the major/minor line and the question format.
2. **User-facing capabilities**, largest first: `playback` (118),
   `speech-understanding` (114), `wake-word-loop` (89), `skill-routing` (82),
   `content-resolution` (79), `episode-navigation` (73), then the rest.
3. **Keep-alive capabilities**: `container-self-healing`, `device-health`,
   `vm-service-health`, `inference-warmth`, `network-isolation`.
4. **Infrastructure and tooling** last (packaging, deployment, observability,
   test harness). Expect these to be almost all minor.

## Out of scope

- **Behaviour with no spec at all** (code that does something no scenario
  describes). That is drift too, but finding it is a different search. Revisit
  after this pass.
- **Whether a `linked` test really proves its scenario.** That is the audit
  step of the link fleet (`claimed` → `verified`), not this ticket.
- Fixing the defects and writing the missing tests. Those are the follow-ups
  this ticket files. (Spec corrections are in scope; see Step 4.)

## Open points for Maz

Answered 2026-11-22, after the pilot report:

> "go back as far as it can and say so" is the right behaviour. park the minor
> questions if you cant answer them. test gaps can be ready for agent.

1. The major/minor line in Step 2: Maz read the pilot's examples of each and
   raised no objection, so it stands. (Claude's reading, not an explicit yes.)
2. Minor `unsure` items are parked, with no change and no question to Maz.
   They are listed in `PARKED.md`.
3. Test-gap tickets are filed as `ready-for-agent`.

Original wording of points 1 and 2:

1. Is the major/minor line in Step 2 the one you want?
2. Minor `unsure` items are parked with no change, and you are not asked about
   them. The alternative is to default them to "align the spec to the shipped
   behaviour". Which do you prefer?
3. ~~The scanner/ledger and the link fleet need their own tickets, or an
   OpenSpec change.~~ Resolved 2026-11-21: no OpenSpec change; planned in
   `02-workflow-plan.md`.

## Notes for whoever runs it

- Volume is unknown until the pilot. Do not size the full run from a guess.
- Pin every agent's model and effort per stage (Maz, 2026-11-11); never let a
  stage inherit the session model.
- All classification and adjudication agents are read-only. Only the main
  session writes issues, reports, ledger rows and spec corrections, so nothing
  collides in jj.
- This is a document unit. The scratch loop's mutation stage has falsely
  escalated and reverted document units before (2026-11-14); do not label this
  `ready-for-agent`.

## Comments
