# The orchestrator's "local time" is UTC: the containers have no time zone

Status: ready-for-human (one small decision: set the zone for the orchestrator only, or for every container)
Priority: medium (wrong by one or two hours all day; visible mostly around midnight and in the weather skill's late-evening rule)
Reported: 2026-11-30
Reporter: claude (found by the reviewer of the waste year-rollover change; confirmed on the Pi)
Related: `openspec/changes/waste-schedule-year-rollover/`, `crates/radiobox-orchestrator/src/skills/weather/clock.rs`

## What is wrong

The code reads the local clock with `chrono::Local::now()` and assumes it is Swiss time.
`skills/weather/clock.rs:7-9` says so: "the kitchen Pi and Mac Studio both run
Europe/Zurich". The Pi host does. The containers do not.

Pi, 2026-11-30:

| Where | Clock |
|---|---|
| Host | 10:53:55 CET |
| Orchestrator container | 09:53:55 UTC (`/etc/localtime` → `Etc/UTC`, `TZ` unset) |
| Resolver, wakeword, piper containers | UTC as well |

The dev VM's orchestrator container is the same.

## What it affects (orchestrator, from the code)

`Local::now()` is used in:

- `skills/waste_collection/dispatch.rs:109` (`today_local`): "today" for every waste
  question. From midnight to 01:00 in winter (02:00 in summer) the box still thinks it
  is yesterday, so "is it rubbish today?" asked just after midnight answers for the
  wrong day.
- `skills/weather/clock.rs:41`: the current hour for the weather skill, used for the
  late-evening rule that moves a "today" question on to tomorrow. It is one hour early
  in winter and two in summer all day.
- `on_demand_plan.rs:191`: "today" for BBC episode date words ("yesterday's",
  "last Saturday's").
- `skills/spotify/episodes.rs:223`: the same for Spotify podcast episodes.
- `server.rs` (the waste schedule's boot check; only a log line after the rollover
  change).

Not checked: the resolver (Node; anything it does with "today" in BBC schedules) and
the satellite.

## Fix

The orchestrator image already has the zone data (`/usr/share/zoneinfo/Europe/Zurich`
exists; `TZ=Europe/Zurich date` inside the container prints CET). So the fix is one
line in `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2`:
`TZ={{ radiobox_timezone | default('Europe/Zurich') }}`, plus a verify check that the
container's `date +%Z` is not UTC.

Before deploying it, read each use above once with the corrected clock in mind: a test
or a threshold may have been tuned against the wrong hour (the weather late-evening
cut-off is the likely one). Log timestamps should not change (tracing writes UTC with a
`Z`; check one line after the deploy).

## Decision for Maz

Orchestrator only (recommended: it is where the clock is read for answers), or every
container (consistent, but the resolver's behaviour with a zone set has not been
looked at).

## Comments
