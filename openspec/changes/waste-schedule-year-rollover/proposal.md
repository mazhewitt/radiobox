## Why

The waste-collection skill picks one year's calendar at orchestrator startup and only ever looks inside it. After a stream's last date of the year (Karton: 2026-12-03) every "next <stream>" question gets the freshness failure even when next year's calendar is embedded, and an orchestrator that started in December keeps answering from the old year after 1 January until it is restarted. With `kuesnacht_2027.yaml` now transcribed, both gaps are reachable in December 2026.

## What Changes

- Embed `kuesnacht_2027.yaml`; the constraint tests (Karton/Papier Thursdays ×8, Christbaum ×3, Grüngut winter Wednesdays, dates inside the declared year) run against every embedded year.
- Load every embedded year at startup; choose the year from the date each question is asked.
- When a stream has no date left in the current year, answer from the next year's file if it is embedded. The freshness failure (same wording) remains when no embedded file can answer.
- Startup warning: unchanged for a current year with no file; additionally warns on a November/December start when next year's file is missing.
- "How many <stream> days this month?" still counts only the current month; on 31 December it no longer fails for a stream whose last date has passed.
- This reverses the old "MUST NOT … roll over into the next year" wording for years that have an embedded file; for a year with no file the freshness failure still applies.
- Not in scope: Mr. Green (live API, unchanged), reply wording.

## Capabilities

### Modified Capabilities
- `waste-collection-schedule`: new requirement "Answers continue into the next embedded year"; "Schedule data is loaded per stream…" selects the year per question and warns about next year in Nov/Dec; the freshness failure applies only when no embedded year can answer.

## Impact

`crates/radiobox-orchestrator/src/waste_schedule.rs` (embedded table, `WasteScheduleSet`, `EmbeddedYamlLoader`, registry `with_today` test seam), `skills/waste_collection/dispatch.rs`, `server.rs` (boot wiring, net smaller), `docs/agents/waste-calendar-refresh.md`. No resolver contract change.
