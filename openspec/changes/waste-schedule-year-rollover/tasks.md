## 1. Data

- [x] 1.1 Embed `kuesnacht_2027.yaml` in `load_for_year`
- [x] 1.2 Run the constraint tests against every embedded year

## 2. Behaviour

- [x] 2.1 Year-crossing tests (loader, reply rendering, `/say`) red first
- [x] 2.2 `WasteScheduleSet` + `EmbeddedYamlLoader` choose the year from `today` and continue into the next embedded year
- [x] 2.3 Boot builds the loader once with every embedded year; warn for a missing current year, and in Nov/Dec for a missing next year
- [x] 2.4 Mutation checks: removing the roll-over and reverting to a boot-time year both go red

## 3. Docs

- [x] 3.1 Update `docs/agents/waste-calendar-refresh.md` (loader snippet, year selection, delayed-PDF section, scripted transcription)

## 4. Archive

- [ ] 4.1 Archive, diff `openspec/specs/waste-collection-schedule/spec.md`, link the spec-pending tests with `spec_trace.py apply`
