# Waste calendar: 2027 data, and the skill keeps answering across the year change

Status: done (landed and deployed to the Pi 2026-11-30); the first real year-crossing answers come after 2026-12-03 and on 2027-01-01
Priority: high (was due before 2026-12-03)
Reported: 2026-11-30
Reporter: mazda ("we need to get the 2027 abfalkalendar from the gemeinde so the calendar skill still works")
Related: OpenSpec change `waste-schedule-year-rollover`, `docs/agents/waste-calendar-refresh.md`, `.scratch/container-clock-is-utc/01-orchestrator-local-time-is-utc.md`

## What was done

- The 2027 PDF was already on the municipality's page (linked from the refresh doc). It
  has a text layer, so the dates were read by script, each grid cell checked against the
  2027 calendar and every list cross-checked against the legend on page 1 and the table
  on page 2. The same parse of the 2026 PDF gives the dates in `kuesnacht_2026.yaml`.
  File: `crates/radiobox-orchestrator/data/waste/kuesnacht_2027.yaml`.
- Two gaps in the skill were found by reading the code and fixed (`6b155b1a`): it only
  looked inside one year's file, so after a stream's last date of the year the reply was
  "the waste calendar needs updating for 2027" even with 2027 loaded; and the year was
  chosen once at boot, so every question failed from 1 January until a restart. Now the
  year comes from the question's "today" and answers continue into the next year's file.
- The date checks (Thursdays, Wednesdays, counts, dates inside the year) run on every
  embedded year. A boot warning fires in November and December when next year's file is
  missing.
- Review: an adversarial review walked every stream on the days around the year change
  and found the arithmetic sound; five findings fixed. One was an existing test that
  read the real clock and would have gone red on 2026-12-04.

## Checked

`make test-local` green on the rebased tree; `deploy-vm` + `make test-all` green;
`make update-pi` 0 failed; `make verify-pi` green. On the Pi, 2026-11-30: "next
cardboard collection" → Thursday 3 December; "next paper collection" → Thursday 10
December (both correct for today). The year-crossing answers are proven by tests with a
pinned date, not yet by the calendar.

## Worth a look when the dates come

- From 2026-12-04: "when is the next cardboard collection" should say Thursday 14
  January.
- On 2027-01-01, without a restart: "is it rubbish today" should say no (Neujahr is
  skipped) and name Tuesday 5 January.
- November 2027: the 2028 refresh. The orchestrator logs a warning at boot from 1
  November if the 2028 file is missing.

## Comments
